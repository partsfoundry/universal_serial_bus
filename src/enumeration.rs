//! **Enumeration of any device, as a plan the host follows** (USB 2.0 section 9.1.2 and section
//! 9.4).
//!
//! A device that has just been reset answers at the default address 0, and the host does not yet
//! know how large a packet its control endpoint takes. Enumeration is the fixed sequence of
//! control transfers that turns it into a device with an address of its own, whose device
//! descriptor and configuration the host has read:
//!
//! 1. Read the first eight bytes of the device descriptor at address 0. Every control endpoint
//!    carries eight bytes in its first packet, and byte 7 is `bMaxPacketSize0`, the control
//!    endpoint's real packet size.
//! 2. `SET_ADDRESS`, still at address 0, or the host controller's own address step
//!    ([`Enumeration::note_bus_address_assigned`]). The device answers at its new address from then
//!    on.
//! 3. At the new address, read the whole device descriptor, then the configuration descriptor's
//!    nine-byte header, which says how long the configuration is, then the whole configuration
//!    at that length. If the caller asked for them, read the language list (string descriptor 0)
//!    and the manufacturer, product and serial number strings in the first language.
//!
//! [`Enumeration`] is that sequence as pure computation. It builds each control transfer, checks
//! each reply, and ends in an [`EnumeratedDevice`], or in an [`EnumerationError`] that names the
//! step that failed. It performs no transfer and keeps no time: the caller's host controller
//! driver carries each transfer, waits the intervals chapter 9 sets (the reset recovery, the two
//! milliseconds after `SET_ADDRESS`), and hands each reply back. Then the caller picks a class
//! module, or none, for the configuration it read ([`EnumeratedDevice`] names each module's
//! match), and selects the configuration with [`SetupPacket::set_configuration`].
//!
//! The plan reads configuration index 0, the first, and goes no further: choosing among several
//! configurations is the caller's.
//!
//! # A device behind a hub
//!
//! The plan is the same for a device on a root port and one on a hub's port. Once the hub has
//! reset the port and reported it enabled, the device answers at address 0 with the speed the
//! hub's port status names ([`PortStatus::speed`](crate::hub::PortStatus::speed)), and the caller
//! begins a new [`Enumeration`] at that speed. Routing each transfer to that port (a route
//! string, or split transactions through a hub's transaction translator) is the host controller
//! driver's, and is no part of the plan. Only one device may answer at address 0 at a time, so a
//! host enumerates one port's device to the end of `SET_ADDRESS` before it resets the next.

use crate::descriptor::{
    CONFIGURATION, CONFIGURATION_HEADER_BYTES, ConfigurationHeader, DEVICE,
    DEVICE_DESCRIPTOR_BYTES, DescriptorError, Descriptors, DeviceDescriptor, Speed,
    StringDescriptor, control_maximum_packet_bytes, control_packet_size_code,
};
use crate::device_state::MAXIMUM_BUS_ADDRESS;
use crate::request::SetupPacket;

/// The address every device answers at after a reset, before `SET_ADDRESS` (USB 2.0 section
/// 9.1.1.4).
pub const DEFAULT_BUS_ADDRESS: u8 = 0;

/// How many bytes the first request reads: the device descriptor up to and including
/// `bMaxPacketSize0`, which every control endpoint carries in one packet.
const FIRST_READ_BYTES: u16 = 8;
/// The `wLength` of a string request: the most a descriptor's one-byte `bLength` can declare.
const STRING_READ_BYTES: u16 = 255;

/// **The control endpoint's packet size before the device has said what it is**: the size every
/// device at `speed` must accept. Eight at low and full speed, where 8 is the smallest size
/// either allows (USB 2.0 section 5.5.3); 64 at high speed, the only size it allows; 512 at
/// `SuperSpeed` and above (USB 3.2 section 9.6.1).
const fn first_control_packet_bytes(speed: Speed) -> u16 {
    match speed {
        Speed::Low | Speed::Full => 8,
        Speed::High => 64,
        Speed::Super => 512,
    }
}

/// **One step of the plan**, named for what it reads or sets. An [`EnumerationError`] carries the
/// step that failed. A later release may add a step, so a `match` on it ends in a wildcard arm.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum EnumerationStep {
    /// `GET_DESCRIPTOR` of the device descriptor's first eight bytes, at address 0, for
    /// `bMaxPacketSize0` (USB 2.0 section 9.4.3, Table 9-8).
    ReadControlPacketSize,
    /// `SET_ADDRESS` to the plan's address, at address 0 (USB 2.0 section 9.4.6), or a host
    /// controller's own address step ([`Enumeration::note_bus_address_assigned`]).
    SetBusAddress,
    /// `GET_DESCRIPTOR` of the whole device descriptor, at the new address.
    ReadDeviceDescriptor,
    /// `GET_DESCRIPTOR` of configuration index 0's nine-byte header, for `wTotalLength`.
    ReadConfigurationHeader,
    /// `GET_DESCRIPTOR` of configuration index 0, all `wTotalLength` bytes.
    ReadConfiguration,
    /// `GET_DESCRIPTOR` of string descriptor 0, the languages the device offers (USB 2.0 Table
    /// 9-15).
    ReadLanguages,
    /// `GET_DESCRIPTOR` of the string `iManufacturer` names, in the first language.
    ReadManufacturerString,
    /// `GET_DESCRIPTOR` of the string `iProduct` names, in the first language.
    ReadProductString,
    /// `GET_DESCRIPTOR` of the string `iSerialNumber` names, in the first language.
    ReadSerialNumberString,
}

/// What the step was doing, in lower case with no closing period, so a refusal reads as
/// "while reading the device descriptor: ...".
impl core::fmt::Display for EnumerationStep {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(match self {
            Self::ReadControlPacketSize => "reading the first eight bytes of the device descriptor",
            Self::SetBusAddress => "setting the address",
            Self::ReadDeviceDescriptor => "reading the device descriptor",
            Self::ReadConfigurationHeader => "reading the configuration header",
            Self::ReadConfiguration => "reading the configuration",
            Self::ReadLanguages => "reading the language list",
            Self::ReadManufacturerString => "reading the manufacturer string",
            Self::ReadProductString => "reading the product string",
            Self::ReadSerialNumberString => "reading the serial number string",
        })
    }
}

/// **What was wrong with a reply.** A later release may add a kind, or a field to one, so a
/// `match` on it ends in a wildcard arm and a pattern on a variant's fields ends in `..`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum EnumerationErrorKind {
    /// The reply is not the descriptor the step asked for, or is cut short.
    Descriptor(DescriptorError),
    /// `bMaxPacketSize0` is not a size the device's speed allows
    /// ([`control_maximum_packet_bytes`]), so the host controller cannot be told a packet size
    /// for the control endpoint.
    #[non_exhaustive]
    ControlPacketSizeNotAllowed {
        /// (`control_packet_size_code`, `bMaxPacketSize0` at byte 7 of USB 2.0 Table 9-8): the
        /// code the device sent, a size or an exponent by speed and so carrying no unit.
        #[doc(alias = "bMaxPacketSize0")]
        control_packet_size_code: u8,
    },
    /// The whole device descriptor's `bMaxPacketSize0` differs from the one in its first eight
    /// bytes, on which every transfer since was sized.
    #[non_exhaustive]
    ControlPacketSizeChanged {
        /// `bMaxPacketSize0` in the first eight bytes.
        first_read_code: u8,
        /// `bMaxPacketSize0` in the whole device descriptor.
        whole_read_code: u8,
    },
    /// The device descriptor's `bNumConfigurations` is zero, so there is no configuration to read.
    NoConfiguration,
}

/// One line in lower case with no closing period. A refused descriptor prints as its
/// [`DescriptorError`] does.
impl core::fmt::Display for EnumerationErrorKind {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Descriptor(refusal) => refusal.fmt(f),
            Self::ControlPacketSizeNotAllowed {
                control_packet_size_code,
            } => write!(
                f,
                "control packet size code {control_packet_size_code} is not allowed at the \
                 device's speed"
            ),
            Self::ControlPacketSizeChanged {
                first_read_code,
                whole_read_code,
            } => write!(
                f,
                "control packet size code changed from {first_read_code} to {whole_read_code}"
            ),
            Self::NoConfiguration => f.write_str("the device offers no configuration"),
        }
    }
}

/// **Why enumeration stopped**: the step that failed, and what was wrong with its reply.
/// A later release may add a field, so a pattern on it ends in `..`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct EnumerationError {
    /// The step whose reply was refused.
    pub step: EnumerationStep,
    /// What was wrong with it.
    pub kind: EnumerationErrorKind,
}

/// "while" and the step, then the kind, in one lower-case line with no closing period.
impl core::fmt::Display for EnumerationError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "while {}: {}", self.step, self.kind)
    }
}

/// The refusal prints its kind, so `source` is `None` and the message is not printed twice.
impl core::error::Error for EnumerationError {}

/// **One control transfer the plan asks the host to carry out**: where it goes, how large a
/// packet the control endpoint takes, and the setup packet. The data stage, if any, flows device
/// to host and carries at most `setup_packet.length` bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct ControlTransfer {
    /// The device address the transfer goes to: [`DEFAULT_BUS_ADDRESS`] up to and including
    /// `SET_ADDRESS`, the plan's address after it.
    pub bus_address: u8,
    /// The control endpoint's packet size in bytes: the size every device at the speed accepts
    /// for the first read, and the device's own `bMaxPacketSize0`, interpreted, after it. A host
    /// controller that keeps this per device (an Extensible Host Controller Interface's endpoint
    /// context) is told the new value before the second transfer.
    pub maximum_packet_bytes: u16,
    /// The setup packet.
    pub setup_packet: SetupPacket,
}

/// **An enumerated device**: its address, its device descriptor, and the header of its first
/// configuration, whose whole bytes were the reply to [`EnumerationStep::ReadConfiguration`].
/// The device is in the address state; [`SetupPacket::set_configuration`] with
/// `configuration_header.value` configures it. Only [`Enumeration::advance`] builds one, and a
/// later release may add a field, so a pattern on it ends in `..`.
///
/// # Its class module
///
/// Each class module's match reads the configuration's bytes unchanged:
/// [`find_hub`](crate::hub::find_hub) for a hub, whose ports the caller then powers, resets and
/// enumerates in turn; [`find_boot_keyboard`](crate::boot_keyboard::find_boot_keyboard) and
/// [`find_boot_mouse`](crate::boot_mouse::find_boot_mouse) for the boot protocol;
/// [`find_human_interface_device`](crate::human_interface_device::find_human_interface_device)
/// for any human interface device; [`find_mass_storage`](crate::mass_storage::find_mass_storage)
/// for a disk on the bulk-only transport; and
/// [`find_abstract_control_model`](crate::communications_device::find_abstract_control_model) for
/// a serial port. A device none of them accepts is still enumerated, and the caller walks its
/// configuration with [`ConfigurationWalk`](crate::descriptor::ConfigurationWalk).
///
/// # Its state
///
/// A caller that tracks the device in [`DeviceState`](crate::device_state::DeviceState) begins
/// the plan with the device in default, after
/// [`DeviceEvent::PowerOn`](crate::device_state::DeviceEvent::PowerOn) and
/// [`DeviceEvent::Reset`](crate::device_state::DeviceEvent::Reset). It applies
/// [`DeviceEvent::SetBusAddress`](crate::device_state::DeviceEvent::SetBusAddress) with `bus_address`
/// once the device acknowledges [`EnumerationStep::SetBusAddress`], or once the host controller
/// reports its own address step done, which leaves it in the address state this value stands in,
/// and
/// [`DeviceEvent::SetConfiguration`](crate::device_state::DeviceEvent::SetConfiguration) with
/// `configuration_header.value` once the device acknowledges the request that configures it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct EnumeratedDevice {
    /// The address the device answers at: the plan's, or the one the host controller reported to
    /// [`Enumeration::note_bus_address_assigned`].
    pub bus_address: u8,
    /// The control endpoint's packet size in bytes.
    pub control_maximum_packet_bytes: u16,
    /// The whole device descriptor.
    pub device_descriptor: DeviceDescriptor,
    /// The first configuration's header. The configuration's bytes, all `total_length` of them,
    /// were checked to hold that length and that header; what lies beneath the header is the
    /// caller's to walk.
    pub configuration_header: ConfigurationHeader,
    /// The first language the device offers, when the plan read strings and the device lists
    /// one; the strings were read in it.
    pub language: Option<u16>,
}

/// **What [`Enumeration::advance`] answers**: the plan with its next step, or the enumerated
/// device.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[must_use = "the plan continues only through the value `Continue` carries"]
pub enum EnumerationProgress {
    /// The reply was accepted. Carry out the returned plan's [`Enumeration::transfer`].
    Continue(Enumeration),
    /// The reply was the last the plan needed.
    Enumerated(EnumeratedDevice),
}

/// Where the plan is, with what it has read so far.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stage {
    ReadControlPacketSize,
    SetBusAddress,
    ReadDeviceDescriptor,
    ReadConfigurationHeader {
        device: DeviceDescriptor,
    },
    ReadConfiguration {
        device: DeviceDescriptor,
        header: ConfigurationHeader,
    },
    ReadLanguages {
        device: DeviceDescriptor,
        configuration: ConfigurationHeader,
    },
    ReadString {
        device: DeviceDescriptor,
        configuration: ConfigurationHeader,
        language: u16,
        string: DeviceString,
    },
}

/// The three strings a device descriptor names, in the order the plan reads them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DeviceString {
    Manufacturer,
    Product,
    SerialNumber,
}

impl DeviceString {
    /// The string's index in `device`, zero for none.
    fn index(self, device: &DeviceDescriptor) -> u8 {
        match self {
            Self::Manufacturer => device.manufacturer_string_index,
            Self::Product => device.product_string_index,
            Self::SerialNumber => device.serial_number_string_index,
        }
    }

    /// The step that reads it.
    fn step(self) -> EnumerationStep {
        match self {
            Self::Manufacturer => EnumerationStep::ReadManufacturerString,
            Self::Product => EnumerationStep::ReadProductString,
            Self::SerialNumber => EnumerationStep::ReadSerialNumberString,
        }
    }
}

/// The strings in reading order.
const DEVICE_STRINGS: [DeviceString; 3] = [
    DeviceString::Manufacturer,
    DeviceString::Product,
    DeviceString::SerialNumber,
];

/// **Enumeration of one device**: the step to carry out next, and what earlier steps read.
/// [`Enumeration::transfer`] builds the pending step's transfer and [`Enumeration::advance`]
/// takes its reply, giving back the plan with its next step or the enumerated device. `advance`
/// takes the plan by value, so a plan that has ended cannot be driven further. No request goes to
/// any address but [`DEFAULT_BUS_ADDRESS`] before `SET_ADDRESS`, and none but the plan's address
/// after it.
///
/// # Examples
///
/// The host's loop, with the transfers carried by a stand-in that answers as QEMU's keyboard does:
///
/// ```
/// use universal_serial_bus_host::descriptor::Speed;
/// use universal_serial_bus_host::enumeration::{Enumeration, EnumerationError, EnumerationProgress};
/// use universal_serial_bus_host::request::SetupPacket;
/// # const DEVICE: [u8; 18] = [18, 1, 0, 2, 0, 0, 0, 8, 0x27, 0x06, 1, 0, 0, 0, 1, 4, 11, 1];
/// # const CONFIGURATION: [u8; 34] = [
/// #     9, 2, 34, 0, 1, 1, 6, 0xa0, 50, 9, 4, 0, 0, 1, 3, 1, 1, 0,
/// #     9, 0x21, 0x11, 1, 0, 1, 0x22, 63, 0, 7, 5, 0x81, 3, 8, 0, 7,
/// # ];
/// # fn reply(packet: &SetupPacket) -> &'static [u8] {
/// #     let all: &[u8] = match packet.value >> 8 { 1 => &DEVICE, 2 => &CONFIGURATION, _ => &[] };
/// #     &all[..all.len().min(usize::from(packet.length))]
/// # }
/// fn main() -> Result<(), EnumerationError> {
///     let mut enumeration = Enumeration::new(Speed::Full, 1).expect("1 is an address");
///     let device = loop {
///         let transfer = enumeration.transfer();
///         // The controller driver sends `transfer.setup_packet` to `transfer.bus_address`.
///         let answer = reply(&transfer.setup_packet);
///         match enumeration.advance(answer)? {
///             EnumerationProgress::Continue(next) => enumeration = next,
///             EnumerationProgress::Enumerated(device) => break device,
///         }
///     };
///     assert_eq!((device.bus_address, device.device_descriptor.vendor), (1, 0x0627));
///     assert_eq!(device.configuration_header.total_length, 34);
///     Ok(())
/// }
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Enumeration {
    stage: Stage,
    speed: Speed,
    bus_address: u8,
    read_strings: bool,
    /// The control endpoint's packet size: the speed's first size until the first reply, then
    /// the device's.
    control_maximum_packet_bytes: u16,
    /// (`control_packet_size_code`, `bMaxPacketSize0` at byte 7 of USB 2.0 Table 9-8): the code
    /// from the first reply, zero before it.
    #[doc(alias = "bMaxPacketSize0")]
    control_packet_size_code: u8,
}

impl Enumeration {
    /// Begin enumerating a device that has just been reset at `speed`, which will be given
    /// `bus_address`. The plan does not read strings unless [`Enumeration::with_strings`] asks it
    /// to.
    ///
    /// The caller chooses the address, one no other device on the bus holds. A host controller
    /// that chooses addresses itself passes any address here and reports the one it chose with
    /// [`Enumeration::note_bus_address_assigned`].
    ///
    /// # Errors
    ///
    /// `None` when `bus_address` is [`DEFAULT_BUS_ADDRESS`] or above [`MAXIMUM_BUS_ADDRESS`].
    ///
    /// # Examples
    ///
    /// ```
    /// use universal_serial_bus_host::descriptor::Speed;
    /// use universal_serial_bus_host::enumeration::{Enumeration, EnumerationStep};
    ///
    /// let enumeration = Enumeration::new(Speed::High, 3).expect("3 is an address");
    /// assert_eq!(enumeration.step(), EnumerationStep::ReadControlPacketSize);
    /// assert_eq!(Enumeration::new(Speed::High, 0), None);
    /// assert_eq!(Enumeration::new(Speed::High, 128), None);
    /// ```
    pub const fn new(speed: Speed, bus_address: u8) -> Option<Enumeration> {
        if bus_address == DEFAULT_BUS_ADDRESS || bus_address > MAXIMUM_BUS_ADDRESS {
            return None;
        }
        Some(Enumeration {
            stage: Stage::ReadControlPacketSize,
            speed,
            bus_address,
            read_strings: false,
            control_maximum_packet_bytes: first_control_packet_bytes(speed),
            control_packet_size_code: 0,
        })
    }

    /// The same plan, which after the configuration also reads the language list and, in the
    /// first language, each of the manufacturer, product and serial number strings the device
    /// descriptor names. A device that lists no language has its strings skipped. The strings are
    /// the replies to the three string steps, and [`StringDescriptor::parse`] reads them.
    ///
    /// # Examples
    ///
    /// ```
    /// use universal_serial_bus_host::descriptor::Speed;
    /// use universal_serial_bus_host::enumeration::Enumeration;
    ///
    /// let plain = Enumeration::new(Speed::Low, 9).expect("9 is an address");
    /// assert_ne!(plain.with_strings(), plain);
    /// ```
    #[must_use]
    pub const fn with_strings(self) -> Enumeration {
        Enumeration {
            read_strings: true,
            ..self
        }
    }

    /// **The address step carried out by the host controller.** An Extensible Host Controller
    /// Interface sends `SET_ADDRESS` itself, as part of its Address Device command, with an
    /// address it chose. At [`EnumerationStep::SetBusAddress`] the caller sends that command in
    /// place of the step's transfer, and passes the address the controller reports here in place
    /// of [`Enumeration::advance`]. The plan goes on to read the device descriptor at
    /// `bus_address`, and the device it ends in carries that address.
    ///
    /// # Errors
    ///
    /// `None` when the pending step is not [`EnumerationStep::SetBusAddress`], or when
    /// `bus_address` is [`DEFAULT_BUS_ADDRESS`] or above [`MAXIMUM_BUS_ADDRESS`].
    ///
    /// # Examples
    ///
    /// ```
    /// use universal_serial_bus_host::descriptor::Speed;
    /// use universal_serial_bus_host::enumeration::{
    ///     Enumeration, EnumerationProgress, EnumerationStep,
    /// };
    ///
    /// // The address given here is replaced by the one the controller reports.
    /// let enumeration = Enumeration::new(Speed::High, 1).expect("1 is an address");
    /// assert_eq!(enumeration.note_bus_address_assigned(4), None);
    /// let Ok(EnumerationProgress::Continue(addressing)) = enumeration.advance(&[18, 1, 0, 2, 0, 0, 0, 64])
    /// else {
    ///     panic!("eight bytes of a high-speed device descriptor");
    /// };
    /// assert_eq!(addressing.step(), EnumerationStep::SetBusAddress);
    /// assert_eq!(addressing.note_bus_address_assigned(0), None);
    /// let addressed = addressing.note_bus_address_assigned(4).expect("4 is an address");
    /// assert_eq!(addressed.step(), EnumerationStep::ReadDeviceDescriptor);
    /// assert_eq!(addressed.transfer().bus_address, 4);
    /// ```
    #[doc(alias = "Address Device")]
    pub const fn note_bus_address_assigned(self, bus_address: u8) -> Option<Enumeration> {
        if !matches!(self.stage, Stage::SetBusAddress)
            || bus_address == DEFAULT_BUS_ADDRESS
            || bus_address > MAXIMUM_BUS_ADDRESS
        {
            return None;
        }
        Some(Enumeration {
            stage: Stage::ReadDeviceDescriptor,
            bus_address,
            ..self
        })
    }

    /// The step pending.
    ///
    /// # Examples
    ///
    /// ```
    /// use universal_serial_bus_host::descriptor::Speed;
    /// use universal_serial_bus_host::enumeration::{Enumeration, EnumerationStep};
    ///
    /// let enumeration = Enumeration::new(Speed::Full, 1).expect("1 is an address");
    /// assert_eq!(enumeration.step(), EnumerationStep::ReadControlPacketSize);
    /// ```
    pub fn step(&self) -> EnumerationStep {
        match self.stage {
            Stage::ReadControlPacketSize => EnumerationStep::ReadControlPacketSize,
            Stage::SetBusAddress => EnumerationStep::SetBusAddress,
            Stage::ReadDeviceDescriptor => EnumerationStep::ReadDeviceDescriptor,
            Stage::ReadConfigurationHeader { .. } => EnumerationStep::ReadConfigurationHeader,
            Stage::ReadConfiguration { .. } => EnumerationStep::ReadConfiguration,
            Stage::ReadLanguages { .. } => EnumerationStep::ReadLanguages,
            Stage::ReadString { string, .. } => string.step(),
        }
    }

    /// **The control transfer of the pending step.** It goes to [`DEFAULT_BUS_ADDRESS`] up to and
    /// including `SET_ADDRESS`, and to the plan's address after it.
    ///
    /// # Examples
    ///
    /// ```
    /// use universal_serial_bus_host::descriptor::Speed;
    /// use universal_serial_bus_host::enumeration::Enumeration;
    ///
    /// let transfer = Enumeration::new(Speed::Full, 1).expect("1 is an address").transfer();
    /// assert_eq!((transfer.bus_address, transfer.maximum_packet_bytes), (0, 8));
    /// assert_eq!(transfer.setup_packet.to_le_bytes(), [0x80, 6, 0, 1, 0, 0, 8, 0]);
    /// ```
    pub fn transfer(&self) -> ControlTransfer {
        let at_new_bus_address = |setup_packet| ControlTransfer {
            bus_address: self.bus_address,
            maximum_packet_bytes: self.control_maximum_packet_bytes,
            setup_packet,
        };
        match self.stage {
            Stage::ReadControlPacketSize => ControlTransfer {
                bus_address: DEFAULT_BUS_ADDRESS,
                maximum_packet_bytes: self.control_maximum_packet_bytes,
                setup_packet: SetupPacket::get_descriptor(DEVICE, 0, FIRST_READ_BYTES),
            },
            Stage::SetBusAddress => ControlTransfer {
                bus_address: DEFAULT_BUS_ADDRESS,
                maximum_packet_bytes: self.control_maximum_packet_bytes,
                setup_packet: SetupPacket::set_bus_address(self.bus_address),
            },
            Stage::ReadDeviceDescriptor => at_new_bus_address(SetupPacket::get_descriptor(
                DEVICE,
                0,
                DEVICE_DESCRIPTOR_BYTES as u16,
            )),
            Stage::ReadConfigurationHeader { .. } => at_new_bus_address(
                SetupPacket::get_descriptor(CONFIGURATION, 0, CONFIGURATION_HEADER_BYTES as u16),
            ),
            Stage::ReadConfiguration { header, .. } => at_new_bus_address(
                SetupPacket::get_descriptor(CONFIGURATION, 0, header.total_length),
            ),
            Stage::ReadLanguages { .. } => {
                at_new_bus_address(SetupPacket::get_string_descriptor(0, 0, STRING_READ_BYTES))
            }
            Stage::ReadString {
                device,
                language,
                string,
                ..
            } => at_new_bus_address(SetupPacket::get_string_descriptor(
                string.index(&device),
                language,
                STRING_READ_BYTES,
            )),
        }
    }

    /// **Take the reply to the pending step**: the bytes of its data stage, as many as the device
    /// sent, and empty for `SET_ADDRESS`, whose reply is not read.
    ///
    /// # Errors
    ///
    /// An [`EnumerationError`] whose `step` is the pending step, when the reply is not what that
    /// step asked for. Its `kind` is [`EnumerationErrorKind::Descriptor`] when the step's parser
    /// refuses the reply: [`control_packet_size_code`] for the first eight bytes,
    /// [`DeviceDescriptor::parse`], [`ConfigurationHeader::parse`] (with
    /// [`DescriptorError::Malformed`] at offset 0 for a `wTotalLength` shorter than `bLength`),
    /// [`Descriptors::new`] for the whole configuration, which is not walked further, and
    /// [`StringDescriptor::parse`] for the language list and the strings. It is
    /// [`EnumerationErrorKind::ControlPacketSizeNotAllowed`] for a `bMaxPacketSize0` the speed
    /// does not allow ([`control_maximum_packet_bytes`]),
    /// [`EnumerationErrorKind::ControlPacketSizeChanged`] for a whole device descriptor whose
    /// `bMaxPacketSize0` differs from the first read's, and
    /// [`EnumerationErrorKind::NoConfiguration`] for one that offers no configuration.
    ///
    /// # Examples
    ///
    /// ```
    /// use universal_serial_bus_host::DescriptorError;
    /// use universal_serial_bus_host::descriptor::Speed;
    /// use universal_serial_bus_host::enumeration::{
    ///     Enumeration, EnumerationErrorKind, EnumerationProgress, EnumerationStep,
    /// };
    ///
    /// let enumeration = Enumeration::new(Speed::Full, 1).expect("1 is an address");
    /// let Ok(EnumerationProgress::Continue(next)) = enumeration.advance(&[18, 1, 0, 2, 0, 0, 0, 64]) else {
    ///     panic!("eight bytes of a full-speed device descriptor");
    /// };
    /// assert_eq!(next.step(), EnumerationStep::SetBusAddress);
    /// assert_eq!(next.transfer().maximum_packet_bytes, 64);
    ///
    /// let refusal = enumeration.advance(&[18, 1, 0, 2]).unwrap_err();
    /// assert_eq!(refusal.step, EnumerationStep::ReadControlPacketSize);
    /// assert_eq!(refusal.kind, EnumerationErrorKind::Descriptor(DescriptorError::Truncated));
    /// ```
    pub fn advance(self, reply: &[u8]) -> Result<EnumerationProgress, EnumerationError> {
        let step = self.step();
        let refuse = |kind| EnumerationError { step, kind };
        let descriptor = |refusal| refuse(EnumerationErrorKind::Descriptor(refusal));
        let stage = match self.stage {
            Stage::ReadControlPacketSize => {
                let code = control_packet_size_code(reply).map_err(descriptor)?;
                let Some(bytes) = control_maximum_packet_bytes(code, self.speed) else {
                    return Err(refuse(EnumerationErrorKind::ControlPacketSizeNotAllowed {
                        control_packet_size_code: code,
                    }));
                };
                return Ok(EnumerationProgress::Continue(Enumeration {
                    stage: Stage::SetBusAddress,
                    control_maximum_packet_bytes: bytes,
                    control_packet_size_code: code,
                    ..self
                }));
            }
            Stage::SetBusAddress => Stage::ReadDeviceDescriptor,
            Stage::ReadDeviceDescriptor => {
                let device = DeviceDescriptor::parse(reply).map_err(descriptor)?;
                if device.control_packet_size_code != self.control_packet_size_code {
                    return Err(refuse(EnumerationErrorKind::ControlPacketSizeChanged {
                        first_read_code: self.control_packet_size_code,
                        whole_read_code: device.control_packet_size_code,
                    }));
                }
                if device.configurations == 0 {
                    return Err(refuse(EnumerationErrorKind::NoConfiguration));
                }
                Stage::ReadConfigurationHeader { device }
            }
            Stage::ReadConfigurationHeader { device } => {
                let header = ConfigurationHeader::parse(reply).map_err(descriptor)?;
                // A header longer than the configuration it heads would be read past its end.
                if usize::from(header.total_length) < usize::from(reply[0]) {
                    return Err(descriptor(DescriptorError::Malformed { offset: 0 }));
                }
                Stage::ReadConfiguration { device, header }
            }
            Stage::ReadConfiguration { device, .. } => {
                let configuration = Descriptors::new(reply).map_err(descriptor)?.header();
                if !self.read_strings {
                    return Ok(self.enumerated(device, configuration, None));
                }
                Stage::ReadLanguages {
                    device,
                    configuration,
                }
            }
            Stage::ReadLanguages {
                device,
                configuration,
            } => {
                let languages = StringDescriptor::parse(reply).map_err(descriptor)?;
                let Some(language) = languages.first_code_unit() else {
                    return Ok(self.enumerated(device, configuration, None));
                };
                return Ok(self.string_after(device, configuration, language, None));
            }
            Stage::ReadString {
                device,
                configuration,
                language,
                string,
            } => {
                StringDescriptor::parse(reply).map_err(descriptor)?;
                return Ok(self.string_after(device, configuration, language, Some(string)));
            }
        };
        Ok(EnumerationProgress::Continue(Enumeration { stage, ..self }))
    }

    /// The step after `previous` (or after the language list, for `None`): the next string the
    /// device names, or the end of the plan.
    fn string_after(
        self,
        device: DeviceDescriptor,
        configuration: ConfigurationHeader,
        language: u16,
        previous: Option<DeviceString>,
    ) -> EnumerationProgress {
        let first = match previous {
            None => 0,
            Some(DeviceString::Manufacturer) => 1,
            Some(DeviceString::Product) => 2,
            Some(DeviceString::SerialNumber) => 3,
        };
        for &string in &DEVICE_STRINGS[first..] {
            if string.index(&device) != 0 {
                return EnumerationProgress::Continue(Enumeration {
                    stage: Stage::ReadString {
                        device,
                        configuration,
                        language,
                        string,
                    },
                    ..self
                });
            }
        }
        self.enumerated(device, configuration, Some(language))
    }

    /// The end of the plan.
    fn enumerated(
        self,
        device: DeviceDescriptor,
        configuration: ConfigurationHeader,
        language: Option<u16>,
    ) -> EnumerationProgress {
        EnumerationProgress::Enumerated(EnumeratedDevice {
            bus_address: self.bus_address,
            control_maximum_packet_bytes: self.control_maximum_packet_bytes,
            device_descriptor: device,
            configuration_header: configuration,
            language,
        })
    }
}

/// Plan states for the Kani harnesses in `crate::verification`, which cannot reach the private
/// fields from outside this module.
#[cfg(kani)]
pub(crate) mod verification {
    use super::{DeviceString, Enumeration, Stage};
    use crate::descriptor::{ConfigurationHeader, DeviceDescriptor, Speed};

    fn any_device() -> DeviceDescriptor {
        DeviceDescriptor {
            usb_release_binary_coded_decimal: kani::any(),
            class: kani::any(),
            subclass: kani::any(),
            protocol: kani::any(),
            control_packet_size_code: kani::any(),
            vendor: kani::any(),
            product: kani::any(),
            device_release_binary_coded_decimal: kani::any(),
            manufacturer_string_index: kani::any(),
            product_string_index: kani::any(),
            serial_number_string_index: kani::any(),
            configurations: kani::any(),
        }
    }

    fn any_configuration() -> ConfigurationHeader {
        ConfigurationHeader {
            total_length: kani::any(),
            interfaces: kani::any(),
            value: kani::any(),
            attributes: kani::any(),
            maximum_power_code: kani::any(),
        }
    }

    /// Any speed.
    pub(crate) fn any_speed() -> Speed {
        match kani::any::<u8>() {
            0 => Speed::Low,
            1 => Speed::Full,
            2 => Speed::High,
            _ => Speed::Super,
        }
    }

    /// **Any plan at all**: every stage, with every value in every field, whether or not a run
    /// from [`Enumeration::new`] reaches it. A property proven of one step from here holds at
    /// every step of every run.
    pub(crate) fn any_enumeration() -> Enumeration {
        let device = any_device();
        let configuration = any_configuration();
        let stage = match kani::any::<u8>() {
            0 => Stage::ReadControlPacketSize,
            1 => Stage::SetBusAddress,
            2 => Stage::ReadDeviceDescriptor,
            3 => Stage::ReadConfigurationHeader { device },
            4 => Stage::ReadConfiguration {
                device,
                header: configuration,
            },
            5 => Stage::ReadLanguages {
                device,
                configuration,
            },
            _ => Stage::ReadString {
                device,
                configuration,
                language: kani::any(),
                string: match kani::any::<u8>() {
                    0 => DeviceString::Manufacturer,
                    1 => DeviceString::Product,
                    _ => DeviceString::SerialNumber,
                },
            },
        };
        Enumeration {
            stage,
            speed: any_speed(),
            bus_address: kani::any(),
            read_strings: kani::any(),
            control_maximum_packet_bytes: kani::any(),
            control_packet_size_code: kani::any(),
        }
    }

    impl Enumeration {
        /// The address `SET_ADDRESS` assigns.
        pub(crate) fn bus_address(&self) -> u8 {
            self.bus_address
        }

        /// Whether the plan reads strings.
        pub(crate) fn reads_strings(&self) -> bool {
            self.read_strings
        }

        /// The speed the plan began at.
        pub(crate) fn speed(&self) -> Speed {
            self.speed
        }

        /// How far the plan has gone, from 0 at the first step to 8 at the serial number string.
        /// Every step the plan takes raises it, so no run takes more than nine steps.
        pub(crate) fn rank(&self) -> u8 {
            match self.stage {
                Stage::ReadControlPacketSize => 0,
                Stage::SetBusAddress => 1,
                Stage::ReadDeviceDescriptor => 2,
                Stage::ReadConfigurationHeader { .. } => 3,
                Stage::ReadConfiguration { .. } => 4,
                Stage::ReadLanguages { .. } => 5,
                Stage::ReadString { string, .. } => match string {
                    DeviceString::Manufacturer => 6,
                    DeviceString::Product => 7,
                    DeviceString::SerialNumber => 8,
                },
            }
        }
    }
}

#[cfg(test)]
mod tests {
    extern crate std;
    use std::string::ToString;
    use std::vec::Vec;

    use core::num::NonZeroU8;

    use super::*;
    use crate::boot_keyboard::{BootKeyboard, find_boot_keyboard};
    use crate::boot_mouse::find_boot_mouse;
    use crate::communications_device::find_abstract_control_model;
    use crate::device_state::{BusAddress, DeviceEvent, DeviceState};
    use crate::hub::{HubDescriptor, PortStatus, StatusChange, find_hub};
    use crate::human_interface_device::find_human_interface_device;
    use crate::mass_storage::find_mass_storage;
    use crate::request::SET_BUS_ADDRESS;

    /// QEMU's `usb-kbd` device descriptor, as the device sends it (`hw/usb/dev-hid.c`).
    const QEMU_KEYBOARD_DEVICE: [u8; 18] = [
        18, 1, 0x00, 0x02, 0, 0, 0, 8, 0x27, 0x06, 0x01, 0x00, 0, 0, 1, 4, 11, 1,
    ];
    /// QEMU's `usb-kbd` configuration, as the device sends it.
    const QEMU_KEYBOARD_CONFIGURATION: [u8; 34] = [
        9, 2, 34, 0, 1, 1, 6, 0xa0, 50, // configuration
        9, 4, 0, 0, 1, 3, 1, 1, 0, // interface 0, HID boot keyboard
        9, 0x21, 0x11, 1, 0, 1, 0x22, 63, 0, // HID descriptor
        7, 5, 0x81, 3, 8, 0, 7, // endpoint 1 IN, interrupt, 8 bytes, bInterval 7
    ];

    /// A device that answers each request from its descriptors, cut at the request's length, as
    /// a device does. String index 0 is the language list; the others are the strings, in order
    /// from index 1.
    struct Device<'a> {
        device: &'a [u8],
        configuration: &'a [u8],
        strings: &'a [&'a [u8]],
    }

    impl<'a> Device<'a> {
        fn answer(&self, packet: &SetupPacket) -> &'a [u8] {
            if packet.request == SET_BUS_ADDRESS {
                return &[];
            }
            let index = usize::from(packet.value & 0xff);
            let all: &'a [u8] = match (packet.value >> 8) as u8 {
                DEVICE => self.device,
                CONFIGURATION => self.configuration,
                crate::descriptor::STRING => self.strings.get(index).copied().unwrap_or(&[]),
                _ => &[],
            };
            &all[..all.len().min(usize::from(packet.length))]
        }
    }

    /// Drive a plan to its end against `device`, recording each transfer and keeping the
    /// configuration's reply.
    fn run<'a>(
        mut enumeration: Enumeration,
        device: &Device<'a>,
        transfers: &mut Vec<ControlTransfer>,
    ) -> Result<(EnumeratedDevice, &'a [u8]), EnumerationError> {
        let mut configuration: &[u8] = &[];
        // Nine steps at most: a plan that stood still would otherwise loop for ever.
        for _ in 0..9 {
            let transfer = enumeration.transfer();
            transfers.push(transfer);
            let reply = device.answer(&transfer.setup_packet);
            if enumeration.step() == EnumerationStep::ReadConfiguration {
                configuration = reply;
            }
            match enumeration.advance(reply)? {
                EnumerationProgress::Continue(next) => enumeration = next,
                EnumerationProgress::Enumerated(enumerated) => {
                    return Ok((enumerated, configuration));
                }
            }
        }
        panic!("a plan ends within nine steps");
    }

    fn qemu_keyboard() -> Device<'static> {
        Device {
            device: &QEMU_KEYBOARD_DEVICE,
            configuration: &QEMU_KEYBOARD_CONFIGURATION,
            strings: &[],
        }
    }

    fn plan(speed: Speed) -> Enumeration {
        Enumeration::new(speed, 5).unwrap()
    }

    /// **The captured QEMU keyboard, enumerated from its replies alone**, ends at the same
    /// `BootKeyboard` that `find_boot_keyboard` returns for its configuration, and every transfer
    /// is the one the plan's three phases name, in order.
    #[test]
    fn the_qemu_keyboard_enumerates_to_its_boot_keyboard() {
        let mut transfers = Vec::new();
        let (enumerated, configuration) =
            run(plan(Speed::Full), &qemu_keyboard(), &mut transfers).unwrap();
        assert_eq!(enumerated.bus_address, 5);
        assert_eq!(enumerated.control_maximum_packet_bytes, 8);
        assert_eq!(
            enumerated.device_descriptor,
            DeviceDescriptor::parse(&QEMU_KEYBOARD_DEVICE).unwrap()
        );
        assert_eq!(
            enumerated.configuration_header,
            ConfigurationHeader::parse(&QEMU_KEYBOARD_CONFIGURATION).unwrap()
        );
        assert_eq!(enumerated.language, None);
        assert_eq!(
            find_boot_keyboard(configuration),
            Ok(BootKeyboard {
                configuration: 1,
                interface: 0,
                endpoint: 0x81,
                maximum_packet_bytes: 8,
                interval: 7,
            })
        );
        assert_eq!(
            find_boot_keyboard(configuration),
            find_boot_keyboard(&QEMU_KEYBOARD_CONFIGURATION)
        );
        let seen: Vec<(u8, u16, [u8; 8])> = transfers
            .iter()
            .map(|t| {
                (
                    t.bus_address,
                    t.maximum_packet_bytes,
                    t.setup_packet.to_le_bytes(),
                )
            })
            .collect();
        assert_eq!(
            seen,
            [
                (0, 8, [0x80, 6, 0, 1, 0, 0, 8, 0]),
                (0, 8, [0, 5, 5, 0, 0, 0, 0, 0]),
                (5, 8, [0x80, 6, 0, 1, 0, 0, 18, 0]),
                (5, 8, [0x80, 6, 0, 2, 0, 0, 9, 0]),
                (5, 8, [0x80, 6, 0, 2, 0, 0, 34, 0]),
            ]
        );
    }

    /// The first transfer's packet size is the one every device at the speed accepts, and the
    /// device's own size replaces it from the second transfer on.
    #[test]
    fn the_first_packet_size_follows_the_speed() {
        for (speed, first) in [
            (Speed::Low, 8),
            (Speed::Full, 8),
            (Speed::High, 64),
            (Speed::Super, 512),
        ] {
            assert_eq!(plan(speed).transfer().maximum_packet_bytes, first);
        }
        let mut high = QEMU_KEYBOARD_DEVICE;
        high[7] = 64;
        let device = Device {
            device: &high,
            ..qemu_keyboard()
        };
        let mut transfers = Vec::new();
        let (enumerated, _) = run(plan(Speed::High), &device, &mut transfers).unwrap();
        assert_eq!(enumerated.control_maximum_packet_bytes, 64);
        assert!(transfers.iter().all(|t| t.maximum_packet_bytes == 64));
        let mut superspeed = QEMU_KEYBOARD_DEVICE;
        superspeed[7] = 9;
        let device = Device {
            device: &superspeed,
            ..qemu_keyboard()
        };
        let (enumerated, _) = run(plan(Speed::Super), &device, &mut Vec::new()).unwrap();
        assert_eq!(enumerated.control_maximum_packet_bytes, 512);
    }

    /// Only addresses 1 to 127 are accepted, and the plan's address is the one `SET_ADDRESS`
    /// carries and every later transfer goes to.
    #[test]
    fn only_an_assignable_bus_address_is_accepted() {
        assert_eq!(Enumeration::new(Speed::Full, 0), None);
        assert_eq!(Enumeration::new(Speed::Full, 128), None);
        assert_eq!(Enumeration::new(Speed::Full, 255), None);
        for bus_address in [1, 127] {
            let mut transfers = Vec::new();
            let enumeration = Enumeration::new(Speed::Full, bus_address).unwrap();
            let (enumerated, _) = run(enumeration, &qemu_keyboard(), &mut transfers).unwrap();
            assert_eq!(enumerated.bus_address, bus_address);
            assert_eq!(
                transfers[1].setup_packet,
                SetupPacket::set_bus_address(bus_address)
            );
            assert!(transfers[2..].iter().all(|t| t.bus_address == bus_address));
        }
    }

    /// Each step names itself in the refusal of a reply it cannot use.
    #[test]
    fn each_step_refuses_a_short_reply_by_name() {
        let replies: [&[u8]; 5] = [
            &QEMU_KEYBOARD_DEVICE[..8],
            &[],
            &QEMU_KEYBOARD_DEVICE,
            &QEMU_KEYBOARD_CONFIGURATION[..9],
            &QEMU_KEYBOARD_CONFIGURATION,
        ];
        let mut enumeration = plan(Speed::Full).with_strings();
        for (n, reply) in replies.iter().enumerate() {
            let step = enumeration.step();
            if step != EnumerationStep::SetBusAddress {
                let short = &reply[..reply.len() - 1];
                let refusal = enumeration.advance(short).unwrap_err();
                assert_eq!(refusal.step, step, "step {n}");
                assert!(matches!(
                    refusal.kind,
                    EnumerationErrorKind::Descriptor(
                        DescriptorError::Truncated | DescriptorError::Incomplete { .. }
                    )
                ));
            }
            let Ok(EnumerationProgress::Continue(next)) = enumeration.advance(reply) else {
                panic!("step {n} continues");
            };
            enumeration = next;
        }
        assert_eq!(enumeration.step(), EnumerationStep::ReadLanguages);
        let refusal = enumeration.advance(&[4, 3, 9]).unwrap_err();
        assert_eq!(
            refusal.kind,
            EnumerationErrorKind::Descriptor(DescriptorError::Truncated)
        );
        assert_eq!(refusal.step, EnumerationStep::ReadLanguages);
    }

    /// A reply of the wrong descriptor type is refused at every reading step.
    #[test]
    fn a_reply_of_the_wrong_type_is_refused() {
        let wrong_device = {
            let mut d = QEMU_KEYBOARD_DEVICE;
            d[1] = CONFIGURATION;
            d
        };
        assert_eq!(
            plan(Speed::Full).advance(&wrong_device),
            Err(EnumerationError {
                step: EnumerationStep::ReadControlPacketSize,
                kind: EnumerationErrorKind::Descriptor(DescriptorError::NotThatDescriptor),
            })
        );
        let device = Device {
            device: &QEMU_KEYBOARD_DEVICE,
            configuration: &QEMU_KEYBOARD_DEVICE,
            strings: &[],
        };
        let refusal = run(plan(Speed::Full), &device, &mut Vec::new()).unwrap_err();
        assert_eq!(refusal.step, EnumerationStep::ReadConfigurationHeader);
        assert_eq!(
            refusal.kind,
            EnumerationErrorKind::Descriptor(DescriptorError::NotThatDescriptor)
        );
    }

    /// A packet size the speed does not allow is refused at the first step, with the code.
    #[test]
    fn a_packet_size_the_speed_does_not_allow_is_refused() {
        let refusal = plan(Speed::Low)
            .advance(&[18, 1, 0, 2, 0, 0, 0, 64])
            .unwrap_err();
        assert_eq!(refusal.step, EnumerationStep::ReadControlPacketSize);
        assert_eq!(
            refusal.kind,
            EnumerationErrorKind::ControlPacketSizeNotAllowed {
                control_packet_size_code: 64
            }
        );
    }

    /// A device descriptor whose packet size differs from its first eight bytes', or that offers
    /// no configuration, is refused at the device descriptor step.
    #[test]
    fn a_changed_packet_size_or_no_configuration_is_refused() {
        let mut changed = QEMU_KEYBOARD_DEVICE;
        changed[7] = 16;
        let mut first = [0u8; 8];
        first.copy_from_slice(&QEMU_KEYBOARD_DEVICE[..8]);
        let device = Device {
            device: &changed,
            ..qemu_keyboard()
        };
        // The device answers its first eight bytes from `changed` too, so drive the first step
        // by hand with the original bytes.
        let Ok(EnumerationProgress::Continue(next)) = plan(Speed::Full).advance(&first) else {
            panic!("the first eight bytes are accepted");
        };
        let Ok(EnumerationProgress::Continue(next)) = next.advance(&[]) else {
            panic!("set address is accepted");
        };
        assert_eq!(
            next.advance(device.device),
            Err(EnumerationError {
                step: EnumerationStep::ReadDeviceDescriptor,
                kind: EnumerationErrorKind::ControlPacketSizeChanged {
                    first_read_code: 8,
                    whole_read_code: 16,
                },
            })
        );
        let mut none = QEMU_KEYBOARD_DEVICE;
        none[17] = 0;
        let device = Device {
            device: &none,
            ..qemu_keyboard()
        };
        assert_eq!(
            run(plan(Speed::Full), &device, &mut Vec::new()),
            Err(EnumerationError {
                step: EnumerationStep::ReadDeviceDescriptor,
                kind: EnumerationErrorKind::NoConfiguration,
            })
        );
    }

    /// A header whose `wTotalLength` is shorter than its own length is malformed at offset 0; one
    /// exactly as long as its header is a configuration with nothing beneath it.
    #[test]
    fn a_total_length_shorter_than_the_header_is_malformed() {
        let mut short = QEMU_KEYBOARD_CONFIGURATION;
        short[2] = 8;
        let device = Device {
            configuration: &short,
            ..qemu_keyboard()
        };
        assert_eq!(
            run(plan(Speed::Full), &device, &mut Vec::new()),
            Err(EnumerationError {
                step: EnumerationStep::ReadConfigurationHeader,
                kind: EnumerationErrorKind::Descriptor(DescriptorError::Malformed { offset: 0 }),
            })
        );
        let mut empty = QEMU_KEYBOARD_CONFIGURATION;
        empty[2] = 9;
        let device = Device {
            configuration: &empty,
            ..qemu_keyboard()
        };
        let (enumerated, configuration) = run(plan(Speed::Full), &device, &mut Vec::new()).unwrap();
        assert_eq!(enumerated.configuration_header.total_length, 9);
        assert_eq!(configuration.len(), 9);
    }

    /// A configuration whose second read is shorter than its `wTotalLength` is refused as
    /// incomplete; a defect beneath the header is left to the class module that walks it.
    #[test]
    fn the_configuration_is_checked_whole_but_not_walked() {
        let mut transfers = Vec::new();
        let mut longer = [0u8; 40];
        longer[..34].copy_from_slice(&QEMU_KEYBOARD_CONFIGURATION);
        longer[2] = 40;
        let device = Device {
            configuration: &longer[..34],
            ..qemu_keyboard()
        };
        // The header says 40 bytes and the device sends 34.
        let header_only = Device {
            configuration: &longer,
            ..qemu_keyboard()
        };
        let mut enumeration = plan(Speed::Full);
        for _ in 0..4 {
            let transfer = enumeration.transfer();
            let Ok(EnumerationProgress::Continue(next)) =
                enumeration.advance(header_only.answer(&transfer.setup_packet))
            else {
                panic!("the first four steps continue");
            };
            enumeration = next;
        }
        transfers.push(enumeration.transfer());
        assert_eq!(transfers[0].setup_packet.length, 40);
        assert_eq!(
            enumeration.advance(device.answer(&transfers[0].setup_packet)),
            Err(EnumerationError {
                step: EnumerationStep::ReadConfiguration,
                kind: EnumerationErrorKind::Descriptor(DescriptorError::Incomplete {
                    received_bytes: 34,
                    total_length: 40,
                }),
            })
        );
        let mut defect = QEMU_KEYBOARD_CONFIGURATION;
        defect[27] = 0;
        let device = Device {
            configuration: &defect,
            ..qemu_keyboard()
        };
        assert!(run(plan(Speed::Full), &device, &mut Vec::new()).is_ok());
    }

    /// With strings asked for, the plan reads the language list, then each string the device
    /// names in the first language, skipping an index of zero.
    #[test]
    fn the_strings_are_read_in_the_first_language() {
        let mut device_bytes = QEMU_KEYBOARD_DEVICE;
        device_bytes[14..17].copy_from_slice(&[1, 0, 2]); // a manufacturer and a serial number
        let strings: [&[u8]; 3] = [
            &[6, 3, 0x09, 0x04, 0x07, 0x04],
            &[10, 3, b'Q', 0, b'E', 0, b'M', 0, b'U', 0],
            &[4, 3, b'7', 0],
        ];
        let device = Device {
            device: &device_bytes,
            configuration: &QEMU_KEYBOARD_CONFIGURATION,
            strings: &strings,
        };
        let mut transfers = Vec::new();
        let (enumerated, _) =
            run(plan(Speed::Full).with_strings(), &device, &mut transfers).unwrap();
        assert_eq!(enumerated.language, Some(0x0409));
        let strings: Vec<[u8; 8]> = transfers[5..]
            .iter()
            .map(|t| t.setup_packet.to_le_bytes())
            .collect();
        assert_eq!(
            strings,
            [
                [0x80, 6, 0, 3, 0, 0, 255, 0],
                [0x80, 6, 1, 3, 0x09, 0x04, 255, 0],
                [0x80, 6, 2, 3, 0x09, 0x04, 255, 0],
            ]
        );

        // Each string step in turn, by its name.
        device_bytes[14..17].copy_from_slice(&[1, 1, 1]);
        let device = Device {
            device: &device_bytes,
            strings: &[strings_list(), &[2, 3]],
            ..qemu_keyboard()
        };
        let mut transfers = Vec::new();
        let (enumerated, _) =
            run(plan(Speed::Full).with_strings(), &device, &mut transfers).unwrap();
        assert_eq!(enumerated.language, Some(0x0409));
        assert_eq!(transfers.len(), 9);
        let mut enumeration = plan(Speed::Full).with_strings();
        let mut steps = Vec::new();
        for transfer in &transfers {
            steps.push(enumeration.step());
            assert_eq!(enumeration.transfer(), *transfer);
            match enumeration.advance(device.answer(&transfer.setup_packet)) {
                Ok(EnumerationProgress::Continue(next)) => enumeration = next,
                Ok(EnumerationProgress::Enumerated(_)) => break,
                Err(refusal) => panic!("{refusal}"),
            }
        }
        assert_eq!(
            steps[5..],
            [
                EnumerationStep::ReadLanguages,
                EnumerationStep::ReadManufacturerString,
                EnumerationStep::ReadProductString,
                EnumerationStep::ReadSerialNumberString,
            ]
        );
    }

    fn strings_list() -> &'static [u8] {
        &[4, 3, 0x09, 0x04]
    }

    /// A device that lists no language has its strings skipped; a malformed string ends the plan
    /// at its step; without strings asked for, none is read.
    #[test]
    fn strings_are_skipped_without_a_language_and_refused_when_malformed() {
        let empty_list: [&[u8]; 1] = [&[2, 3]];
        let device = Device {
            strings: &empty_list,
            ..qemu_keyboard()
        };
        let mut transfers = Vec::new();
        let (enumerated, _) =
            run(plan(Speed::Full).with_strings(), &device, &mut transfers).unwrap();
        assert_eq!(enumerated.language, None);
        assert_eq!(transfers.len(), 6);

        let malformed: [&[u8]; 5] = [strings_list(), &[3, 3, 0], &[], &[], &[]];
        let mut device_bytes = QEMU_KEYBOARD_DEVICE;
        device_bytes[14..17].copy_from_slice(&[0, 1, 0]);
        let device = Device {
            device: &device_bytes,
            strings: &malformed,
            ..qemu_keyboard()
        };
        assert_eq!(
            run(plan(Speed::Full).with_strings(), &device, &mut Vec::new()),
            Err(EnumerationError {
                step: EnumerationStep::ReadProductString,
                kind: EnumerationErrorKind::Descriptor(DescriptorError::NotThatDescriptor),
            })
        );
        let mut transfers = Vec::new();
        assert!(run(plan(Speed::Full), &device, &mut transfers).is_ok());
        assert_eq!(transfers.len(), 5);
    }

    /// Each refusal prints the step and what was wrong in one lower-case line, and is a
    /// `core::error::Error` with no source.
    #[test]
    fn each_refusal_prints_its_step_and_kind() {
        let cases = [
            (
                EnumerationStep::ReadControlPacketSize,
                EnumerationErrorKind::ControlPacketSizeNotAllowed {
                    control_packet_size_code: 64,
                },
                "while reading the first eight bytes of the device descriptor: control packet \
                 size code 64 is not allowed at the device's speed",
            ),
            (
                EnumerationStep::SetBusAddress,
                EnumerationErrorKind::NoConfiguration,
                "while setting the address: the device offers no configuration",
            ),
            (
                EnumerationStep::ReadDeviceDescriptor,
                EnumerationErrorKind::ControlPacketSizeChanged {
                    first_read_code: 8,
                    whole_read_code: 64,
                },
                "while reading the device descriptor: control packet size code changed from 8 \
                 to 64",
            ),
            (
                EnumerationStep::ReadConfigurationHeader,
                EnumerationErrorKind::Descriptor(DescriptorError::Truncated),
                "while reading the configuration header: descriptor shorter than its fixed header",
            ),
            (
                EnumerationStep::ReadConfiguration,
                EnumerationErrorKind::Descriptor(DescriptorError::Truncated),
                "while reading the configuration: descriptor shorter than its fixed header",
            ),
            (
                EnumerationStep::ReadLanguages,
                EnumerationErrorKind::Descriptor(DescriptorError::Truncated),
                "while reading the language list: descriptor shorter than its fixed header",
            ),
            (
                EnumerationStep::ReadManufacturerString,
                EnumerationErrorKind::Descriptor(DescriptorError::Truncated),
                "while reading the manufacturer string: descriptor shorter than its fixed header",
            ),
            (
                EnumerationStep::ReadProductString,
                EnumerationErrorKind::Descriptor(DescriptorError::Truncated),
                "while reading the product string: descriptor shorter than its fixed header",
            ),
            (
                EnumerationStep::ReadSerialNumberString,
                EnumerationErrorKind::Descriptor(DescriptorError::Truncated),
                "while reading the serial number string: descriptor shorter than its fixed \
                 header",
            ),
        ];
        for (step, kind, message) in cases {
            let refusal = EnumerationError { step, kind };
            assert_eq!(refusal.to_string(), message);
            let error: &dyn core::error::Error = &refusal;
            assert!(error.source().is_none());
        }
    }

    /// A device descriptor of `class` whose control endpoint takes `control_packet_size_code`
    /// bytes, with one configuration and no strings. The class modules match on the
    /// configuration, so the rest of the descriptor is plain.
    fn device_descriptor(class: u8, control_packet_size_code: u8) -> [u8; 18] {
        [
            18,
            1,
            0x00,
            0x02,
            class,
            0,
            0,
            control_packet_size_code,
            0x34,
            0x12,
            0x78,
            0x56,
            0x00,
            0x01,
            0,
            0,
            0,
            1,
        ]
    }

    /// QEMU's `usb-hub` configuration: one hub interface, its interrupt `IN` endpoint 2 bytes wide.
    const HUB_CONFIGURATION: [u8; 25] = [
        9, 2, 25, 0, 1, 1, 0, 0xe0, 0, // configuration 1, self-powered and remote wakeup
        9, 4, 0, 0, 1, 9, 0, 0, 0, // interface 0: hub, one endpoint
        7, 5, 0x81, 3, 2, 0, 0xff, // endpoint 1 IN, interrupt, 2 bytes, bInterval 255
    ];
    /// QEMU's `usb-mouse` configuration: a boot mouse.
    const MOUSE_CONFIGURATION: [u8; 34] = [
        9, 2, 34, 0, 1, 1, 6, 0xa0, 50, // configuration
        9, 4, 0, 0, 1, 3, 1, 2, 0, // interface 0, HID boot mouse
        9, 0x21, 1, 0, 0, 1, 0x22, 52, 0, // HID descriptor
        7, 5, 0x81, 3, 4, 0, 7, // endpoint 1 IN, interrupt, 4 bytes, bInterval 7
    ];
    /// QEMU's `usb-tablet` configuration: a human interface device with no boot protocol.
    const TABLET_CONFIGURATION: [u8; 34] = [
        9, 2, 34, 0, 1, 1, 7, 0xa0, 50, // configuration
        9, 4, 0, 0, 1, 3, 0, 0, 0, // interface 0, HID, no boot protocol
        9, 0x21, 1, 0, 0, 1, 0x22, 74, 0, // HID descriptor, a 74-byte report descriptor
        7, 5, 0x81, 3, 8, 0, 4, // endpoint 1 IN, interrupt, 8 bytes, bInterval 4
    ];
    /// QEMU's `usb-storage` configuration at high speed: SCSI on the bulk-only transport.
    const STORAGE_CONFIGURATION: [u8; 32] = [
        9, 2, 32, 0, 1, 1, 5, 0xc0, 0, // configuration
        9, 4, 0, 0, 2, 8, 6, 0x50, 0, // interface 0, mass storage, SCSI, bulk-only
        7, 5, 0x81, 2, 0, 2, 0, // endpoint 1 IN, bulk, 512 bytes
        7, 5, 0x02, 2, 0, 2, 0, // endpoint 2 OUT, bulk, 512 bytes
    ];
    /// A serial port in the layout of CDC 1.2 and PSTN 1.2: a communications interface with its
    /// functional descriptors and notification endpoint, then the data interface.
    const SERIAL_PORT_CONFIGURATION: [u8; 67] = [
        9, 2, 67, 0, 2, 1, 0, 0x80, 50, // configuration 1
        9, 4, 0, 0, 1, 2, 2, 1, 0, // interface 0: communications, abstract control model
        5, 0x24, 0, 0x20, 1, // header, CDC 1.20
        5, 0x24, 1, 0, 1, // call management, data on interface 1
        4, 0x24, 2, 6, // abstract control management: line coding and break
        5, 0x24, 6, 0, 1, // union: interface 0 controls interface 1
        7, 5, 0x83, 3, 10, 0, 32, // endpoint 3 IN, interrupt, 10 bytes
        9, 4, 1, 0, 2, 10, 0, 0, 0, // interface 1: data
        7, 5, 0x02, 2, 0, 2, 0, // endpoint 2 OUT, bulk, 512 bytes
        7, 5, 0x81, 2, 0, 2, 0, // endpoint 1 IN, bulk, 512 bytes
    ];

    /// Enumerate a device of `class` at `speed` and answer the configuration the plan read,
    /// checked to be the device's whole configuration.
    fn configuration_read(
        speed: Speed,
        class: u8,
        control_packet_size_code: u8,
        configuration: &'static [u8],
    ) -> &'static [u8] {
        let device = device_descriptor(class, control_packet_size_code);
        let device = Device {
            device: &device,
            configuration,
            strings: &[],
        };
        let (enumerated, read) = run(plan(speed), &device, &mut Vec::new()).unwrap();
        assert_eq!(enumerated.device_descriptor.class, class);
        assert_eq!(
            read, configuration,
            "the plan reads the whole configuration"
        );
        configuration
    }

    /// **Each class module's match accepts the configuration the plan read**, unchanged, for a
    /// device of that class: a hub, a boot mouse, a human interface device with no boot protocol,
    /// a disk at high speed and a serial port.
    #[test]
    fn each_class_module_matches_the_configuration_the_plan_read() {
        let hub = find_hub(configuration_read(Speed::Full, 9, 8, &HUB_CONFIGURATION)).unwrap();
        assert_eq!((hub.configuration, hub.endpoint), (1, 0x81));

        let mouse =
            find_boot_mouse(configuration_read(Speed::Full, 0, 8, &MOUSE_CONFIGURATION)).unwrap();
        assert_eq!((mouse.endpoint, mouse.maximum_packet_bytes), (0x81, 4));

        let tablet = find_human_interface_device(configuration_read(
            Speed::Full,
            0,
            8,
            &TABLET_CONFIGURATION,
        ))
        .unwrap();
        assert_eq!(
            (tablet.report_descriptor_bytes, tablet.endpoint),
            (74, 0x81)
        );

        let disk = find_mass_storage(configuration_read(
            Speed::High,
            0,
            64,
            &STORAGE_CONFIGURATION,
        ))
        .unwrap();
        assert_eq!(
            (disk.bulk_in_endpoint, disk.bulk_out_endpoint),
            (0x81, 0x02)
        );
        assert_eq!(disk.bulk_in_maximum_packet_bytes, 512);

        let serial = find_abstract_control_model(configuration_read(
            Speed::Full,
            2,
            64,
            &SERIAL_PORT_CONFIGURATION,
        ))
        .unwrap();
        assert_eq!((serial.control_interface, serial.data_interface), (0, 1));
    }

    /// **A device behind a hub is enumerated at the speed its port status names.** The hub is
    /// enumerated at address 1; its status change bitmap names port 3, whose status says a
    /// low-speed device is connected and enabled; and a plan begun at low speed takes that device
    /// from address 0 to address 2, where its boot mouse is found.
    #[test]
    fn a_device_behind_a_hub_is_enumerated_at_its_port_speed() {
        let hub_device = device_descriptor(9, 8);
        let hub_device = Device {
            device: &hub_device,
            configuration: &HUB_CONFIGURATION,
            strings: &[],
        };
        let plan_for_hub = Enumeration::new(Speed::Full, 1).unwrap();
        let (hub, configuration) = run(plan_for_hub, &hub_device, &mut Vec::new()).unwrap();
        assert_eq!(hub.bus_address, 1);
        assert!(find_hub(configuration).is_ok());

        // QEMU's eight-port hub descriptor, then a change on port 3 alone.
        let ports = HubDescriptor::parse(&[0x0a, 0x29, 8, 0x0a, 0, 1, 0, 0, 0, 0xff]).unwrap();
        let changed: Vec<StatusChange> = ports.status_changes(&[0x08, 0x00]).unwrap().collect();
        assert_eq!(changed, [StatusChange::Port(NonZeroU8::new(3).unwrap())]);
        // Connected, enabled and low speed.
        let speed = PortStatus::parse(&[0x03, 0x02, 0, 0])
            .unwrap()
            .speed()
            .unwrap();
        assert_eq!(speed, Speed::Low);

        let mouse_device = device_descriptor(0, 8);
        let mouse_device = Device {
            device: &mouse_device,
            configuration: &MOUSE_CONFIGURATION,
            strings: &[],
        };
        let mut transfers = Vec::new();
        let plan_for_mouse = Enumeration::new(speed, 2).unwrap();
        let (mouse, configuration) = run(plan_for_mouse, &mouse_device, &mut transfers).unwrap();
        assert_eq!(mouse.bus_address, 2);
        assert_eq!(mouse.control_maximum_packet_bytes, 8);
        let addresses: Vec<(u8, u16)> = transfers
            .iter()
            .map(|t| (t.bus_address, t.maximum_packet_bytes))
            .collect();
        assert_eq!(addresses, [(0, 8), (0, 8), (2, 8), (2, 8), (2, 8)]);
        assert!(find_boot_mouse(configuration).is_ok());
    }

    /// **The plan moves the device through the states of chapter 9 in the order
    /// `device_state` allows.** Powered and reset, the device is in default at address 0, which
    /// every transfer up to `SET_ADDRESS` goes to; once it acknowledges `SET_ADDRESS` it is in the
    /// address state at the plan's address, which every later transfer goes to; and the
    /// configuration the plan read configures it.
    #[test]
    fn the_plan_moves_the_device_through_the_states_of_chapter_9() {
        let device = qemu_keyboard();
        let mut state = DeviceState::Attached
            .transition(DeviceEvent::PowerOn)
            .and_then(|powered| powered.transition(DeviceEvent::Reset))
            .unwrap();
        let mut enumeration = plan(Speed::Full);
        let mut enumerated = None;
        // Nine steps at most, as in `run`: a plan that stood still would otherwise loop for ever.
        for _ in 0..9 {
            let transfer = enumeration.transfer();
            assert_eq!(state.bus_address(), Some(transfer.bus_address));
            let step = enumeration.step();
            let progress = enumeration
                .advance(device.answer(&transfer.setup_packet))
                .unwrap();
            if step == EnumerationStep::SetBusAddress {
                let bus_address = u8::try_from(transfer.setup_packet.value).unwrap();
                state = state
                    .transition(DeviceEvent::SetBusAddress { bus_address })
                    .unwrap();
            }
            match progress {
                EnumerationProgress::Continue(next) => enumeration = next,
                EnumerationProgress::Enumerated(device) => {
                    enumerated = Some(device);
                    break;
                }
            }
        }
        let enumerated = enumerated.expect("a plan ends within nine steps");
        let bus_address = BusAddress::new(enumerated.bus_address).unwrap();
        assert_eq!(state, DeviceState::Addressed { bus_address });
        let configured = state
            .transition(DeviceEvent::SetConfiguration {
                value: enumerated.configuration_header.value,
            })
            .unwrap();
        assert!(matches!(configured, DeviceState::Configured { .. }));
        assert_eq!(configured.bus_address(), Some(5));
    }

    /// **A host controller that carries out the address step itself**, as an Extensible Host
    /// Controller Interface does with its Address Device command, puts no `SET_ADDRESS` on the
    /// wire from the plan. It reports the address it chose, and every later transfer goes there,
    /// the device tracked in `device_state` takes that address, and the device the plan ends in
    /// carries it. The report is refused at every other step and for an address `SET_ADDRESS`
    /// could not carry.
    #[test]
    fn a_host_controller_may_carry_out_the_bus_address_step_itself() {
        // The controller's choice, unlike the 5 the plan was begun with.
        const CHOSEN: u8 = 9;
        let device = qemu_keyboard();
        let mut state = DeviceState::Attached
            .transition(DeviceEvent::PowerOn)
            .and_then(|powered| powered.transition(DeviceEvent::Reset))
            .unwrap();
        let mut answering_at = DEFAULT_BUS_ADDRESS;
        let mut wire = Vec::new();
        let mut enumeration = plan(Speed::Full);
        let mut enumerated = None;
        for _ in 0..9 {
            if enumeration.step() == EnumerationStep::SetBusAddress {
                for refused in [DEFAULT_BUS_ADDRESS, MAXIMUM_BUS_ADDRESS + 1, u8::MAX] {
                    assert_eq!(enumeration.note_bus_address_assigned(refused), None);
                }
                let highest = enumeration.note_bus_address_assigned(MAXIMUM_BUS_ADDRESS);
                assert_eq!(
                    highest.map(|plan| plan.bus_address),
                    Some(MAXIMUM_BUS_ADDRESS)
                );
                // Address Device: the controller sends `SET_ADDRESS` with its own choice.
                answering_at = CHOSEN;
                state = state
                    .transition(DeviceEvent::SetBusAddress {
                        bus_address: CHOSEN,
                    })
                    .unwrap();
                enumeration = enumeration.note_bus_address_assigned(CHOSEN).unwrap();
                continue;
            }
            assert_eq!(enumeration.note_bus_address_assigned(CHOSEN), None);
            let transfer = enumeration.transfer();
            assert_eq!(transfer.bus_address, answering_at);
            assert_eq!(state.bus_address(), Some(transfer.bus_address));
            wire.push((transfer.bus_address, transfer.setup_packet.request));
            match enumeration
                .advance(device.answer(&transfer.setup_packet))
                .unwrap()
            {
                EnumerationProgress::Continue(next) => enumeration = next,
                EnumerationProgress::Enumerated(device) => {
                    enumerated = Some(device);
                    break;
                }
            }
        }
        let enumerated = enumerated.expect("a plan ends within nine steps");
        assert_eq!(enumerated.bus_address, CHOSEN);
        assert_eq!(
            wire,
            [(0, 6), (CHOSEN, 6), (CHOSEN, 6), (CHOSEN, 6)],
            "only descriptor reads go on the wire, none of them SET_ADDRESS"
        );
        let configured = state
            .transition(DeviceEvent::SetConfiguration {
                value: enumerated.configuration_header.value,
            })
            .unwrap();
        assert_eq!(configured.bus_address(), Some(CHOSEN));
    }
}
