//! **The hub, a device class module** (USB 2.0 chapter 11: sections 11.12.4, 11.23 and 11.24).
//!
//! A hub is a device of class 9 whose ports other devices plug into. A host learns how many ports
//! it has from the hub descriptor ([`HubDescriptor`]), powers and resets each port with the class
//! requests [`set_port_feature`] and [`clear_port_feature`], and reads each port's state with
//! [`get_port_status`] ([`PortStatus`]). It does not poll every port: the hub's one interrupt `IN`
//! endpoint, the status change endpoint, sends a bitmap of the ports whose state changed
//! ([`HubDescriptor::status_changes`]), and the host reads only those. Each change bit stays set
//! until the host clears it with [`clear_port_change`] or [`clear_hub_change`], so every change is
//! read once and acknowledged once.
//!
//! A device found behind a port is enumerated the way any device is: after the port is reset and
//! enabled, the device answers at address 0, and the host follows the plan of
//! [`crate::enumeration`] at the speed [`PortStatus::speed`] names. This module holds only what
//! chapter 11 adds, including the timing that brings a port to that point. [`power_on_every_port`]
//! powers the ports. [`PortConnection`] takes one port from a connection through the debounce, the
//! reset and the reset recovery, and names each request and each wait for the host to carry out.
//!
//! Every byte this module parses came from a hub a stranger plugged in, so each parser checks the
//! length before it reads and refuses with a [`HubError`] that names what was wrong. Bits the
//! specification reserves are refused too, rather than read as something they are not.
//!
//! # What this module leaves out
//!
//! The USB 3 hub descriptor (type 0x2a, USB 3.2 section 10.15.2.1) and the USB 3 port status
//! layout differ from the USB 2.0 ones: [`HubDescriptor::parse`] refuses that descriptor as
//! [`HubError::SuperSpeedHub`], and nothing here reads a USB 3 port. A high-speed hub carries a
//! full-speed or low-speed device's traffic through a transaction translator, which this module
//! names and does not drive: [`Hub::protocol`] says how many translators the hub has,
//! [`HubDescriptor::transaction_translator_think_time_bit_times`] how long each needs between
//! transactions, and [`PortStatus::speed`] which devices need one. Power budgeting is the host's,
//! and so is keeping time: [`PortConnection`] says how long to wait, and the host waits.

use core::num::NonZeroU8;

use crate::descriptor::{
    ConfigurationWalk, DescriptorError, Speed, TransferType, WalkedDescriptor,
};
use crate::request::{Direction, GET_DESCRIPTOR, Recipient, RequestKind, RequestType, SetupPacket};

/// The hub class code (USB 2.0 section 11.23.1): `bDeviceClass` of a hub's device descriptor and
/// `bInterfaceClass` of its interface.
pub const CLASS_HUB: u8 = 9;
/// The hub's interface subclass (USB 2.0 section 11.23.1). Chapter 11 defines no other.
pub const SUBCLASS_HUB: u8 = 0;
/// The protocol of a full-speed hub (USB 2.0 section 11.23.1), which has no transaction
/// translator.
pub const PROTOCOL_FULL_SPEED_HUB: u8 = 0;
/// The protocol of a high-speed hub with one transaction translator shared by all its ports (USB
/// 2.0 section 11.23.1).
#[doc(alias = "single TT")]
pub const PROTOCOL_SINGLE_TRANSACTION_TRANSLATOR: u8 = 1;
/// The protocol of a high-speed hub with one transaction translator per port (USB 2.0 section
/// 11.23.1), offered at alternate setting 1 of its interface.
#[doc(alias = "multiple TT")]
pub const PROTOCOL_MULTIPLE_TRANSACTION_TRANSLATORS: u8 = 2;

/// `bDescriptorType` of the hub descriptor (USB 2.0 Table 11-13).
pub const HUB_DESCRIPTOR_TYPE: u8 = 0x29;
/// `bDescriptorType` of the USB 3 hub descriptor (USB 3.2 section 10.15.2.1), which
/// [`HubDescriptor::parse`] refuses as [`HubError::SuperSpeedHub`].
pub const SUPER_SPEED_HUB_DESCRIPTOR_TYPE: u8 = 0x2a;
/// How many bytes of the hub descriptor come before its first bitmap (USB 2.0 Table 11-13):
/// `bDescLength`, `bDescriptorType`, `bNbrPorts`, `wHubCharacteristics`, `bPwrOn2PwrGood` and
/// `bHubContrCurrent`.
pub const HUB_DESCRIPTOR_HEADER_BYTES: usize = 7;
/// The most bytes a hub descriptor can hold (USB 2.0 Table 11-13): the header, then two bitmaps
/// of 32 bytes each for a hub of 255 ports. A host that asks for this many with
/// [`get_hub_descriptor`] gets the whole descriptor of any hub in one request.
pub const HUB_DESCRIPTOR_MAXIMUM_BYTES: u16 = 7 + 32 + 32;
/// How many bytes a hub's or a port's `GET_STATUS` reply holds (USB 2.0 sections 11.24.2.6 and
/// 11.24.2.7): the status word, then the change word.
pub const STATUS_BYTES: usize = 4;

/// The class request `GET_STATUS` (USB 2.0 Table 11-16).
pub const GET_STATUS: u8 = 0;
/// The class request `CLEAR_FEATURE` (USB 2.0 Table 11-16).
pub const CLEAR_FEATURE: u8 = 1;
/// The class request `SET_FEATURE` (USB 2.0 Table 11-16).
pub const SET_FEATURE: u8 = 3;
/// The class request `CLEAR_TT_BUFFER` (USB 2.0 Table 11-16, section 11.24.2.3), named for the
/// transaction translator step this crate leaves for later. No function here builds it.
#[doc(alias = "CLEAR_TT_BUFFER")]
pub const CLEAR_TRANSACTION_TRANSLATOR_BUFFER: u8 = 8;
/// The class request `RESET_TT` (USB 2.0 Table 11-16, section 11.24.2.9). No function here builds
/// it.
#[doc(alias = "RESET_TT")]
pub const RESET_TRANSACTION_TRANSLATOR: u8 = 9;
/// The class request `GET_TT_STATE` (USB 2.0 Table 11-16, section 11.24.2.8). No function here
/// builds it.
#[doc(alias = "GET_TT_STATE")]
pub const GET_TRANSACTION_TRANSLATOR_STATE: u8 = 10;
/// The class request `STOP_TT` (USB 2.0 Table 11-16, section 11.24.2.11). No function here builds
/// it.
#[doc(alias = "STOP_TT")]
pub const STOP_TRANSACTION_TRANSLATOR: u8 = 11;

/// `wPortStatus` bit 0, Current Connect Status (USB 2.0 Table 11-21).
const PORT_CONNECTION: u16 = 1 << 0;
/// `wPortStatus` bit 1, Port Enabled/Disabled (USB 2.0 Table 11-21).
const PORT_ENABLE: u16 = 1 << 1;
/// `wPortStatus` bit 2, Suspend (USB 2.0 Table 11-21).
const PORT_SUSPEND: u16 = 1 << 2;
/// `wPortStatus` bit 3, Over-current (USB 2.0 Table 11-21).
const PORT_OVER_CURRENT: u16 = 1 << 3;
/// `wPortStatus` bit 4, Reset (USB 2.0 Table 11-21).
const PORT_RESET: u16 = 1 << 4;
/// `wPortStatus` bit 8, Port Power (USB 2.0 Table 11-21).
const PORT_POWER: u16 = 1 << 8;
/// `wPortStatus` bit 9, Low-Speed Device Attached (USB 2.0 Table 11-21).
const PORT_LOW_SPEED: u16 = 1 << 9;
/// `wPortStatus` bit 10, High-speed Device Attached (USB 2.0 Table 11-21).
const PORT_HIGH_SPEED: u16 = 1 << 10;
/// `wPortStatus` bit 11, Port Test Mode (USB 2.0 Table 11-21).
const PORT_TEST: u16 = 1 << 11;
/// `wPortStatus` bit 12, Port Indicator Control (USB 2.0 Table 11-21).
const PORT_INDICATOR: u16 = 1 << 12;
/// The `wPortStatus` bits USB 2.0 Table 11-21 defines: 0 to 4 and 8 to 12. Bits 5 to 7 and 13 to
/// 15 are reserved.
const PORT_STATUS_DEFINED: u16 = 0x1f1f;
/// The `wPortChange` bits USB 2.0 Table 11-22 defines: 0 to 4. Bits 5 to 15 are reserved.
const PORT_CHANGE_DEFINED: u16 = 0x001f;
/// The `wHubStatus` bits USB 2.0 Table 11-19 defines, Local Power Source (bit 0) and Over-current
/// (bit 1), and the `wHubChange` bits of Table 11-20, which sit at the same places. The rest are
/// reserved.
const HUB_STATUS_DEFINED: u16 = 0x0003;

/// **Why a hub's descriptor, status reply or status change bitmap was refused.** Each names the fact
/// a person at the bench needs, because "the devices behind the hub do not work" is the report a
/// driver would otherwise produce for all of them.
///
/// A later release may add a refusal, or a field to one, so a `match` on it ends in a wildcard
/// arm and a pattern on a variant's fields ends in `..`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum HubError {
    /// The configuration, or the hub descriptor, was refused as a chapter 9 descriptor: too short
    /// for its layout ([`DescriptorError::Truncated`]), or not a hub descriptor
    /// ([`DescriptorError::NotThatDescriptor`]).
    Descriptor(DescriptorError),
    /// The descriptor is the USB 3 hub descriptor (type 0x2a), whose layout this crate does not
    /// read. Its ports report a different status layout too.
    SuperSpeedHub,
    /// The hub descriptor declares zero ports. No hub has none.
    NoPorts,
    /// A `GET_STATUS` reply shorter than its four bytes.
    StatusTruncated,
    /// A `GET_STATUS` reply sets a bit the specification reserves, in the status word, the change
    /// word or both. Both words are given as the hub sent them.
    #[non_exhaustive]
    ReservedStatusBits {
        /// The first word of the reply, `wHubStatus` or `wPortStatus`.
        status: u16,
        /// The second word of the reply, `wHubChange` or `wPortChange`.
        change: u16,
    },
    /// The status change bitmap holds fewer bytes than one bit for the hub and one for each port
    /// needs.
    #[non_exhaustive]
    BitmapTruncated {
        /// How many bytes arrived.
        received_bytes: u8,
        /// How many the hub's port count needs.
        bitmap_bytes: u8,
    },
    /// The status change bitmap sets a bit past the hub's last port, naming a port the hub does
    /// not have.
    #[non_exhaustive]
    PortPastCount {
        /// The port the bit names.
        port: u8,
        /// How many ports the hub descriptor declares.
        ports: u8,
    },
    /// The configuration has no interface of class 9, subclass 0 at alternate setting 0.
    NoHub,
    /// The hub interface has no interrupt `IN` endpoint that can carry a bitmap, so the hub
    /// cannot report a change.
    #[non_exhaustive]
    NoInterruptIn {
        /// The interface that had none.
        interface: u8,
    },
}

impl From<DescriptorError> for HubError {
    /// The chapter 9 refusal, as [`HubError::Descriptor`].
    fn from(refusal: DescriptorError) -> HubError {
        HubError::Descriptor(refusal)
    }
}

/// One line in lower case with no closing period, naming the field a variant carries, so a caller
/// can print the refusal on its own or after its own context. A chapter 9 refusal prints as its
/// [`DescriptorError`] does.
impl core::fmt::Display for HubError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Descriptor(refusal) => refusal.fmt(f),
            Self::SuperSpeedHub => f.write_str("a USB 3 hub descriptor, which is not read here"),
            Self::NoPorts => f.write_str("hub descriptor declares no ports"),
            Self::StatusTruncated => f.write_str("status reply shorter than its four bytes"),
            Self::ReservedStatusBits { status, change } => write!(
                f,
                "status reply sets reserved bits: status {status:#06x}, change {change:#06x}"
            ),
            Self::BitmapTruncated {
                received_bytes,
                bitmap_bytes,
            } => write!(
                f,
                "status change bitmap of {received_bytes} bytes is shorter than the \
                 {bitmap_bytes} bytes its ports need"
            ),
            Self::PortPastCount { port, ports } => write!(
                f,
                "status change bitmap names port {port} of a hub with {ports} ports"
            ),
            Self::NoHub => f.write_str("no hub interface in the configuration"),
            Self::NoInterruptIn { interface } => {
                write!(f, "hub interface {interface} has no interrupt in endpoint")
            }
        }
    }
}

/// A chapter 9 refusal prints as its own refusal, so `source` is `None` for every variant and the
/// message is not printed twice.
impl core::error::Error for HubError {}

/// **A hub, and where its status changes arrive.** Everything the driver needs to configure the
/// hub and the host controller's endpoint. Only [`find_hub`] builds one, so every value describes
/// an endpoint a device sent, and a later release may add a field, so a pattern on it ends in
/// `..`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct Hub {
    /// The `bConfigurationValue` to select with `SET_CONFIGURATION`.
    pub configuration: u8,
    /// The hub interface's number.
    pub interface: u8,
    /// `bInterfaceProtocol` at alternate setting 0: [`PROTOCOL_FULL_SPEED_HUB`] or
    /// [`PROTOCOL_SINGLE_TRANSACTION_TRANSLATOR`]. A hub with a translator per port offers
    /// [`PROTOCOL_MULTIPLE_TRANSACTION_TRANSLATORS`] at alternate setting 1, which this crate does
    /// not select.
    pub protocol: u8,
    /// The status change endpoint's number and direction (`0x81` for endpoint 1 `IN`). The
    /// reserved bits 6:4 of `bEndpointAddress` are cleared.
    pub endpoint: u8,
    /// The endpoint's packet size in bytes (`wMaxPacketSize` bits 10:0); at least 1.
    pub maximum_packet_bytes: u16,
    /// `bInterval` as the device sent it.
    pub interval: u8,
}

/// **Find the hub's status change endpoint in a configuration** (USB 2.0 section 11.12.1): the
/// first endpoint, in the order the device sent them, that is interrupt `IN`, numbered above 0, at
/// least one byte wide, and beneath an interface of class 9, subclass 0 at alternate setting 0.
/// The walk is [`ConfigurationWalk`], and the match answers at the first such endpoint.
///
/// # Errors
///
/// [`HubError::Descriptor`] for what [`ConfigurationWalk`] refuses before the endpoint is found.
/// With none found: [`HubError::NoInterruptIn`] if a hub interface came first, else
/// [`HubError::NoHub`].
///
/// # Examples
///
/// The configuration of QEMU's `usb-hub`, as it sent it:
///
/// ```
/// use universal_serial_bus_host::hub::{HubError, find_hub};
///
/// # fn main() -> Result<(), HubError> {
/// let configuration = [
///     9, 2, 25, 0, 1, 1, 0, 0xe0, 0, // configuration 1, 25 bytes, one interface
///     9, 4, 0, 0, 1, 9, 0, 0, 0, // interface 0: hub, one endpoint
///     7, 5, 0x81, 3, 2, 0, 0xff, // endpoint 1 `IN`, interrupt, 2 bytes, every 255 frames
/// ];
/// let hub = find_hub(&configuration)?;
/// assert_eq!((hub.configuration, hub.interface, hub.endpoint), (1, 0, 0x81));
/// assert_eq!((hub.maximum_packet_bytes, hub.interval), (2, 0xff));
/// # Ok(())
/// # }
/// ```
pub fn find_hub(configuration: &[u8]) -> Result<Hub, HubError> {
    let walk = ConfigurationWalk::new(configuration)?;
    let header = walk.header();
    let mut first_hub_interface: Option<u8> = None;
    for descriptor in walk {
        match descriptor? {
            WalkedDescriptor::Interface(interface) if is_hub(&interface) => {
                first_hub_interface = first_hub_interface.or(Some(interface.number));
            }
            WalkedDescriptor::Endpoint {
                interface,
                endpoint,
                ..
            } if is_hub(&interface)
                && endpoint.transfer_type() == TransferType::Interrupt
                && endpoint.direction() == Direction::DeviceToHost
                && endpoint.number() != 0
                && endpoint.maximum_packet_bytes != 0 =>
            {
                return Ok(Hub {
                    configuration: header.value,
                    interface: interface.number,
                    protocol: interface.protocol,
                    endpoint: endpoint.number_and_direction,
                    maximum_packet_bytes: endpoint.maximum_packet_bytes,
                    interval: endpoint.interval,
                });
            }
            _ => {}
        }
    }
    match first_hub_interface {
        Some(interface) => Err(HubError::NoInterruptIn { interface }),
        None => Err(HubError::NoHub),
    }
}

/// Whether `interface` is a hub interface at alternate setting 0, the one `SET_CONFIGURATION`
/// selects.
fn is_hub(interface: &crate::descriptor::InterfaceDescriptor) -> bool {
    interface.alternate_setting == 0
        && interface.class == CLASS_HUB
        && interface.subclass == SUBCLASS_HUB
}

/// **How a hub switches its ports' power**: `wHubCharacteristics` bits 1:0 (USB 2.0 Table 11-13).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PowerSwitching {
    /// 00: all ports are powered at once.
    Ganged,
    /// 01: each port is powered on its own.
    Individual,
    /// 1X: no power switching, which only a USB 1.0 hub reports. The ports are powered whenever
    /// the hub is.
    None,
}

/// **How a hub reports an over-current condition**: `wHubCharacteristics` bits 4:3 (USB 2.0
/// Table 11-13).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OverCurrentProtection {
    /// 00: for all ports together, in the hub's own status.
    Global,
    /// 01: for each port, in that port's status.
    Individual,
    /// 1X: no over-current protection.
    None,
}

/// The longest status change bitmap, in bytes: one bit for the hub and one for each of 255 ports.
const BITMAP_MAXIMUM_BYTES: usize = 32;

/// **The hub descriptor** (USB 2.0 section 11.23.2.1, Table 11-13): how many ports the hub has, how
/// it powers them and guards them, and which hold a device that cannot be unplugged. Only
/// [`HubDescriptor::parse`] builds one, and a later release may add a field, so a pattern on it
/// ends in `..`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct HubDescriptor {
    /// `bNbrPorts`: how many downstream ports the hub has, at least 1. Ports are numbered from 1.
    #[doc(alias = "bNbrPorts")]
    pub ports: u8,
    /// `wHubCharacteristics` as the hub sent it. [`HubDescriptor::power_switching`],
    /// [`HubDescriptor::is_compound_device`], [`HubDescriptor::over_current_protection`],
    /// [`HubDescriptor::transaction_translator_think_time_bit_times`] and
    /// [`HubDescriptor::has_port_indicators`] read its fields.
    #[doc(alias = "wHubCharacteristics")]
    pub characteristics: u16,
    /// (`power_on_to_power_good_code`, `bPwrOn2PwrGood` in USB 2.0 Table 11-13): how long a port
    /// takes from the start of power-on until its power is good, in units of 2 milliseconds, so a
    /// code carrying no unit. [`HubDescriptor::power_on_to_power_good_milliseconds`] converts it.
    #[doc(alias = "bPwrOn2PwrGood")]
    pub power_on_to_power_good_code: u8,
    /// `bHubContrCurrent`: the most current the hub's controller draws, in milliamperes.
    #[doc(alias = "bHubContrCurrent")]
    pub controller_current_milliamperes: u8,
    /// `DeviceRemovable` as the hub sent it, one bit for each port, bit 0 reserved, then zero.
    /// [`HubDescriptor::is_device_removable`] reads no bit past the port count.
    removable: [u8; BITMAP_MAXIMUM_BYTES],
}

/// How many bytes a bitmap with one bit for the hub and one for each of `ports` ports holds (USB
/// 2.0 section 11.12.4 and Table 11-13): bit 0 is the hub's, bit `n` is port `n`'s, and the bitmap
/// is padded to a whole byte.
const fn bitmap_bytes(ports: u8) -> usize {
    ports as usize / 8 + 1
}

impl HubDescriptor {
    /// Parse a hub descriptor: the seven-byte header and the `DeviceRemovable` bitmap after it. The
    /// `PortPwrCtrlMask` that follows is not read: USB 2.0 Table 11-13 keeps it only for USB 1.0
    /// software and says every bit is set, and QEMU's `usb-hub` sends it one byte short for eight
    /// ports. A buffer longer than the descriptor is accepted and its tail ignored.
    ///
    /// # Errors
    ///
    /// [`HubError::Descriptor`] holding [`DescriptorError::Truncated`] when `bytes` holds fewer
    /// bytes than the header and the `DeviceRemovable` bitmap for its declared ports, or
    /// [`DescriptorError::NotThatDescriptor`] when `bDescriptorType` is not
    /// [`HUB_DESCRIPTOR_TYPE`] or `bDescLength` is shorter than that layout.
    /// [`HubError::SuperSpeedHub`] for the USB 3 hub descriptor, and [`HubError::NoPorts`] for a
    /// hub that declares zero ports.
    ///
    /// # Examples
    ///
    /// The hub descriptor of QEMU's `usb-hub`, as it sent it: eight ports, no power switching,
    /// over-current reported for each port.
    ///
    /// ```
    /// use universal_serial_bus_host::hub::{HubDescriptor, HubError, PowerSwitching};
    ///
    /// # fn main() -> Result<(), HubError> {
    /// let hub = HubDescriptor::parse(&[10, 0x29, 8, 0x0a, 0, 1, 0, 0, 0, 0xff])?;
    /// assert_eq!(hub.ports, 8);
    /// assert_eq!(hub.power_switching(), PowerSwitching::None);
    /// assert_eq!(hub.power_on_to_power_good_milliseconds(), 2);
    /// # Ok(())
    /// # }
    /// ```
    pub fn parse(bytes: &[u8]) -> Result<HubDescriptor, HubError> {
        if bytes.len() < HUB_DESCRIPTOR_HEADER_BYTES {
            return Err(DescriptorError::Truncated.into());
        }
        if bytes[1] == SUPER_SPEED_HUB_DESCRIPTOR_TYPE {
            return Err(HubError::SuperSpeedHub);
        }
        if bytes[1] != HUB_DESCRIPTOR_TYPE {
            return Err(DescriptorError::NotThatDescriptor.into());
        }
        let ports = bytes[2];
        if ports == 0 {
            return Err(HubError::NoPorts);
        }
        let end = HUB_DESCRIPTOR_HEADER_BYTES + bitmap_bytes(ports);
        if usize::from(bytes[0]) < end {
            return Err(DescriptorError::NotThatDescriptor.into());
        }
        if bytes.len() < end {
            return Err(DescriptorError::Truncated.into());
        }
        let mut removable = [0u8; BITMAP_MAXIMUM_BYTES];
        removable[..end - HUB_DESCRIPTOR_HEADER_BYTES]
            .copy_from_slice(&bytes[HUB_DESCRIPTOR_HEADER_BYTES..end]);
        Ok(HubDescriptor {
            ports,
            characteristics: u16::from_le_bytes([bytes[3], bytes[4]]),
            power_on_to_power_good_code: bytes[5],
            controller_current_milliamperes: bytes[6],
            removable,
        })
    }

    /// How the hub switches its ports' power (`wHubCharacteristics` bits 1:0).
    ///
    /// # Examples
    ///
    /// ```
    /// use universal_serial_bus_host::hub::{HubDescriptor, PowerSwitching};
    ///
    /// let hub = HubDescriptor::parse(&[9, 0x29, 4, 0x01, 0, 50, 100, 0, 0xff]).unwrap();
    /// assert_eq!(hub.power_switching(), PowerSwitching::Individual);
    /// ```
    pub const fn power_switching(&self) -> PowerSwitching {
        match self.characteristics & 0x3 {
            0 => PowerSwitching::Ganged,
            1 => PowerSwitching::Individual,
            _ => PowerSwitching::None,
        }
    }

    /// Whether the hub is part of a compound device, one whose other functions sit behind
    /// ports that cannot be unplugged (`wHubCharacteristics` bit 2).
    ///
    /// # Examples
    ///
    /// ```
    /// use universal_serial_bus_host::hub::HubDescriptor;
    ///
    /// let hub = HubDescriptor::parse(&[9, 0x29, 4, 0x04, 0, 50, 100, 0x02, 0xff]).unwrap();
    /// assert!(hub.is_compound_device());
    /// ```
    pub const fn is_compound_device(&self) -> bool {
        self.characteristics & 0x4 != 0
    }

    /// How the hub reports an over-current condition (`wHubCharacteristics` bits 4:3).
    ///
    /// # Examples
    ///
    /// ```
    /// use universal_serial_bus_host::hub::{HubDescriptor, OverCurrentProtection};
    ///
    /// let hub = HubDescriptor::parse(&[9, 0x29, 4, 0x08, 0, 50, 100, 0, 0xff]).unwrap();
    /// assert_eq!(hub.over_current_protection(), OverCurrentProtection::Individual);
    /// ```
    pub const fn over_current_protection(&self) -> OverCurrentProtection {
        match (self.characteristics >> 3) & 0x3 {
            0 => OverCurrentProtection::Global,
            1 => OverCurrentProtection::Individual,
            _ => OverCurrentProtection::None,
        }
    }

    /// The most time the hub's transaction translator needs between two transactions, in
    /// full-speed bit times: 8, 16, 24 or 32 (`wHubCharacteristics` bits 6:5, the transaction
    /// translator (TT) think time).
    /// Only a high-speed hub has a translator; a full-speed hub sends zero, which reads as 8.
    ///
    /// # Examples
    ///
    /// ```
    /// use universal_serial_bus_host::hub::HubDescriptor;
    ///
    /// let hub = HubDescriptor::parse(&[9, 0x29, 4, 0x40, 0, 50, 100, 0, 0xff]).unwrap();
    /// assert_eq!(hub.transaction_translator_think_time_bit_times(), 24);
    /// ```
    #[doc(alias = "TT Think Time")]
    pub const fn transaction_translator_think_time_bit_times(&self) -> u8 {
        (((self.characteristics >> 5) & 0x3) as u8 + 1) * 8
    }

    /// Whether the ports carry indicator lights the host may set (`wHubCharacteristics` bit 7).
    ///
    /// # Examples
    ///
    /// ```
    /// use universal_serial_bus_host::hub::HubDescriptor;
    ///
    /// let hub = HubDescriptor::parse(&[9, 0x29, 4, 0x80, 0, 50, 100, 0, 0xff]).unwrap();
    /// assert!(hub.has_port_indicators());
    /// ```
    pub const fn has_port_indicators(&self) -> bool {
        self.characteristics & 0x80 != 0
    }

    /// How long a port takes from the start of power-on until its power is good, in milliseconds:
    /// twice `bPwrOn2PwrGood`. A host waits this long after powering a port before it reads the
    /// port's status.
    ///
    /// # Examples
    ///
    /// ```
    /// use universal_serial_bus_host::hub::HubDescriptor;
    ///
    /// let hub = HubDescriptor::parse(&[9, 0x29, 4, 0, 0, 50, 100, 0, 0xff]).unwrap();
    /// assert_eq!(hub.power_on_to_power_good_milliseconds(), 100);
    /// ```
    pub const fn power_on_to_power_good_milliseconds(&self) -> u16 {
        self.power_on_to_power_good_code as u16 * 2
    }

    /// Whether the device on `port` can be unplugged (`DeviceRemovable`, where a set bit says it
    /// cannot). `None` for a port past [`HubDescriptor::ports`].
    ///
    /// # Errors
    ///
    /// `None` when `port` is above [`HubDescriptor::ports`].
    ///
    /// # Examples
    ///
    /// ```
    /// use core::num::NonZeroU8;
    /// use universal_serial_bus_host::hub::HubDescriptor;
    ///
    /// // Four ports; port 2 holds a device that cannot be unplugged (bit 2).
    /// let hub = HubDescriptor::parse(&[9, 0x29, 4, 0, 0, 50, 100, 0x04, 0xff]).unwrap();
    /// let port = |n| NonZeroU8::new(n).unwrap();
    /// assert_eq!(hub.is_device_removable(port(1)), Some(true));
    /// assert_eq!(hub.is_device_removable(port(2)), Some(false));
    /// assert_eq!(hub.is_device_removable(port(5)), None);
    /// ```
    pub const fn is_device_removable(&self, port: NonZeroU8) -> Option<bool> {
        let port = port.get();
        if port > self.ports {
            return None;
        }
        Some(self.removable[port as usize / 8] & (1 << (port % 8)) == 0)
    }

    /// How many bytes the hub's status change bitmap holds: one bit for the hub and one for each
    /// port, padded to a whole byte (USB 2.0 section 11.12.4). The status change endpoint's packet
    /// must hold at least this many.
    ///
    /// # Examples
    ///
    /// ```
    /// use universal_serial_bus_host::hub::HubDescriptor;
    ///
    /// let hub = HubDescriptor::parse(&[10, 0x29, 8, 0x0a, 0, 1, 0, 0, 0, 0xff]).unwrap();
    /// assert_eq!(hub.status_change_bytes(), 2); // bits 0 to 8
    /// ```
    pub const fn status_change_bytes(&self) -> usize {
        bitmap_bytes(self.ports)
    }

    /// **Read the status change endpoint's bitmap** (USB 2.0 section 11.12.4, Figure 11-22): bit 0
    /// says the hub's own status changed, and bit `n` that port `n`'s did. The iterator yields
    /// each change in bit order, the hub first. A buffer longer than
    /// [`HubDescriptor::status_change_bytes`] is accepted and its tail ignored.
    ///
    /// # Errors
    ///
    /// [`HubError::BitmapTruncated`] when `bitmap` holds fewer than
    /// [`HubDescriptor::status_change_bytes`] bytes, and [`HubError::PortPastCount`] when a bit
    /// past the last port is set.
    ///
    /// # Examples
    ///
    /// QEMU's eight-port `usb-hub` reporting a change on port 3:
    ///
    /// ```
    /// use core::num::NonZeroU8;
    /// use universal_serial_bus_host::hub::{HubDescriptor, HubError, StatusChange};
    ///
    /// # fn main() -> Result<(), HubError> {
    /// let hub = HubDescriptor::parse(&[10, 0x29, 8, 0x0a, 0, 1, 0, 0, 0, 0xff])?;
    /// let mut changes = hub.status_changes(&[0x08, 0x00])?;
    /// assert_eq!(changes.next(), NonZeroU8::new(3).map(StatusChange::Port));
    /// assert_eq!(changes.next(), None);
    /// # Ok(())
    /// # }
    /// ```
    pub fn status_changes<'a>(&self, bitmap: &'a [u8]) -> Result<StatusChanges<'a>, HubError> {
        let bytes = self.status_change_bytes();
        let Some(bitmap) = bitmap.get(..bytes) else {
            return Err(HubError::BitmapTruncated {
                received_bytes: bitmap.len() as u8,
                bitmap_bytes: bytes as u8,
            });
        };
        let last = bitmap[bytes - 1];
        let past = last & !((2u16 << (self.ports % 8)) - 1) as u8;
        if past != 0 {
            return Err(HubError::PortPastCount {
                port: ((bytes - 1) * 8) as u8 + past.trailing_zeros() as u8,
                ports: self.ports,
            });
        }
        Ok(StatusChanges {
            rest: &bitmap[1..],
            byte: 0,
            pending: bitmap[0],
        })
    }
}

/// **One change the status change bitmap reports.**
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatusChange {
    /// The hub's own status changed (bit 0): read it with [`get_hub_status`].
    Hub,
    /// A port's status changed: read it with [`get_port_status`].
    Port(NonZeroU8),
}

/// **The changes a status change bitmap reports**, in bit order, from
/// [`HubDescriptor::status_changes`], which has already refused a bit past the last port.
#[derive(Debug, Clone)]
pub struct StatusChanges<'a> {
    /// The bytes of the bitmap after the one being read; the bitmap is exactly as long as the
    /// hub's port count needs.
    rest: &'a [u8],
    /// The index in the bitmap of the byte being read.
    byte: usize,
    /// The bits of that byte not yet yielded.
    pending: u8,
}

impl Iterator for StatusChanges<'_> {
    type Item = StatusChange;

    fn next(&mut self) -> Option<StatusChange> {
        loop {
            if self.pending != 0 {
                let bit = self.pending.trailing_zeros() as usize;
                self.pending &= self.pending - 1;
                let number = (self.byte * 8 + bit) as u8;
                return Some(match NonZeroU8::new(number) {
                    Some(port) => StatusChange::Port(port),
                    None => StatusChange::Hub,
                });
            }
            let (&next, rest) = self.rest.split_first()?;
            self.rest = rest;
            self.byte += 1;
            self.pending = next;
        }
    }
}

impl core::iter::FusedIterator for StatusChanges<'_> {}

/// Read the two little-endian words of a `GET_STATUS` reply and refuse reserved bits.
fn status_words(
    bytes: &[u8],
    defined_status: u16,
    defined_change: u16,
) -> Result<(u16, u16), HubError> {
    if bytes.len() < STATUS_BYTES {
        return Err(HubError::StatusTruncated);
    }
    let status = u16::from_le_bytes([bytes[0], bytes[1]]);
    let change = u16::from_le_bytes([bytes[2], bytes[3]]);
    if status & !defined_status != 0 || change & !defined_change != 0 {
        return Err(HubError::ReservedStatusBits { status, change });
    }
    Ok((status, change))
}

/// **A change bit of a port** (USB 2.0 Table 11-22): each stays set until the host clears it with
/// [`clear_port_change`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PortChange {
    /// `C_PORT_CONNECTION`, bit 0: a device was plugged in or unplugged.
    Connection,
    /// `C_PORT_ENABLE`, bit 1: the hub disabled the port on an error.
    Enable,
    /// `C_PORT_SUSPEND`, bit 2: the device finished resuming.
    Suspend,
    /// `C_PORT_OVER_CURRENT`, bit 3: the port's over-current state changed.
    OverCurrent,
    /// `C_PORT_RESET`, bit 4: the port finished its reset.
    Reset,
}

impl PortChange {
    /// Every change, in bit order.
    pub const ALL: [PortChange; 5] = [
        PortChange::Connection,
        PortChange::Enable,
        PortChange::Suspend,
        PortChange::OverCurrent,
        PortChange::Reset,
    ];

    /// The change's bit in `wPortChange` (USB 2.0 Table 11-22).
    const fn bit(self) -> u16 {
        1 << self as u16
    }

    /// The feature selector that clears it (USB 2.0 Table 11-17): 16 to 20, in bit order.
    const fn selector(self) -> u16 {
        16 + self as u16
    }
}

/// **A port's status and changes**, the reply to [`get_port_status`] (USB 2.0 section 11.24.2.7,
/// Tables 11-21 and 11-22). Only [`PortStatus::parse`] builds one, so no reserved bit is set.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PortStatus {
    /// `wPortStatus`.
    status: u16,
    /// `wPortChange`.
    change: u16,
}

impl PortStatus {
    /// Parse the four bytes of a `GET_STATUS` reply for a port. A longer buffer is accepted and
    /// its tail ignored.
    ///
    /// # Errors
    ///
    /// [`HubError::StatusTruncated`] when `bytes` holds fewer than [`STATUS_BYTES`] bytes, and
    /// [`HubError::ReservedStatusBits`] when `wPortStatus` sets bit 5, 6, 7, 13, 14 or 15, or
    /// `wPortChange` sets a bit above 4.
    ///
    /// # Examples
    ///
    /// QEMU's `usb-hub` just after a keyboard was plugged into a powered port:
    ///
    /// ```
    /// use universal_serial_bus_host::hub::{HubError, PortChange, PortStatus};
    ///
    /// # fn main() -> Result<(), HubError> {
    /// let port = PortStatus::parse(&[0x01, 0x01, 0x01, 0x00])?;
    /// assert!(port.is_connected() && port.is_powered() && !port.is_enabled());
    /// assert!(port.has_changed(PortChange::Connection));
    /// # Ok(())
    /// # }
    /// ```
    pub fn parse(bytes: &[u8]) -> Result<PortStatus, HubError> {
        let (status, change) = status_words(bytes, PORT_STATUS_DEFINED, PORT_CHANGE_DEFINED)?;
        Ok(PortStatus { status, change })
    }

    /// Whether a device is plugged into the port (Current Connect Status, bit 0).
    ///
    /// # Examples
    ///
    /// ```
    /// use universal_serial_bus_host::hub::PortStatus;
    ///
    /// assert!(PortStatus::parse(&[0x01, 0x01, 0, 0]).unwrap().is_connected());
    /// ```
    pub const fn is_connected(&self) -> bool {
        self.status & PORT_CONNECTION != 0
    }

    /// Whether the port is enabled and carries traffic (bit 1). Only a reset enables a port.
    ///
    /// # Examples
    ///
    /// ```
    /// use universal_serial_bus_host::hub::PortStatus;
    ///
    /// assert!(PortStatus::parse(&[0x03, 0x01, 0, 0]).unwrap().is_enabled());
    /// ```
    pub const fn is_enabled(&self) -> bool {
        self.status & PORT_ENABLE != 0
    }

    /// Whether the port is suspended, or resuming (bit 2).
    ///
    /// # Examples
    ///
    /// ```
    /// use universal_serial_bus_host::hub::PortStatus;
    ///
    /// assert!(PortStatus::parse(&[0x07, 0x01, 0, 0]).unwrap().is_suspended());
    /// ```
    pub const fn is_suspended(&self) -> bool {
        self.status & PORT_SUSPEND != 0
    }

    /// Whether the port is over its current limit (bit 3). A hub that reports over-current only
    /// globally leaves it clear.
    ///
    /// # Examples
    ///
    /// ```
    /// use universal_serial_bus_host::hub::PortStatus;
    ///
    /// assert!(PortStatus::parse(&[0x08, 0x00, 0, 0]).unwrap().is_over_current());
    /// ```
    pub const fn is_over_current(&self) -> bool {
        self.status & PORT_OVER_CURRENT != 0
    }

    /// Whether the port is being reset (bit 4). The bit clears, and [`PortChange::Reset`] is set,
    /// when the reset finishes.
    ///
    /// # Examples
    ///
    /// ```
    /// use universal_serial_bus_host::hub::PortStatus;
    ///
    /// assert!(PortStatus::parse(&[0x11, 0x01, 0, 0]).unwrap().is_resetting());
    /// ```
    pub const fn is_resetting(&self) -> bool {
        self.status & PORT_RESET != 0
    }

    /// Whether the port is powered (Port Power, bit 8). A hub without power switching reports
    /// every port powered.
    ///
    /// # Examples
    ///
    /// ```
    /// use universal_serial_bus_host::hub::PortStatus;
    ///
    /// assert!(PortStatus::parse(&[0x00, 0x01, 0, 0]).unwrap().is_powered());
    /// ```
    pub const fn is_powered(&self) -> bool {
        self.status & PORT_POWER != 0
    }

    /// The speed of the device on the port: low speed when bit 9 is set, else high speed when bit
    /// 10 is set, else full speed (USB 2.0 Table 11-21). `None` when no device is connected, since
    /// then neither bit means anything. A low-speed or full-speed device behind a high-speed hub
    /// is reached through the hub's transaction translator.
    ///
    /// # Errors
    ///
    /// `None` when no device is connected.
    ///
    /// # Examples
    ///
    /// ```
    /// use universal_serial_bus_host::descriptor::Speed;
    /// use universal_serial_bus_host::hub::PortStatus;
    ///
    /// assert_eq!(PortStatus::parse(&[0x03, 0x01, 0, 0]).unwrap().speed(), Some(Speed::Full));
    /// assert_eq!(PortStatus::parse(&[0x03, 0x03, 0, 0]).unwrap().speed(), Some(Speed::Low));
    /// assert_eq!(PortStatus::parse(&[0x03, 0x05, 0, 0]).unwrap().speed(), Some(Speed::High));
    /// assert_eq!(PortStatus::parse(&[0x00, 0x01, 0, 0]).unwrap().speed(), None);
    /// ```
    pub const fn speed(&self) -> Option<Speed> {
        if !self.is_connected() {
            None
        } else if self.status & PORT_LOW_SPEED != 0 {
            Some(Speed::Low)
        } else if self.status & PORT_HIGH_SPEED != 0 {
            Some(Speed::High)
        } else {
            Some(Speed::Full)
        }
    }

    /// Whether the port is in a test mode (Port Test Mode, bit 11).
    ///
    /// # Examples
    ///
    /// ```
    /// use universal_serial_bus_host::hub::PortStatus;
    ///
    /// assert!(PortStatus::parse(&[0x00, 0x09, 0, 0]).unwrap().is_in_test_mode());
    /// ```
    pub const fn is_in_test_mode(&self) -> bool {
        self.status & PORT_TEST != 0
    }

    /// Whether the host sets the port's indicator light, rather than the hub showing its default
    /// colors (Port Indicator Control, bit 12).
    ///
    /// # Examples
    ///
    /// ```
    /// use universal_serial_bus_host::hub::PortStatus;
    ///
    /// assert!(PortStatus::parse(&[0x00, 0x11, 0, 0]).unwrap().is_indicator_set_by_host());
    /// ```
    pub const fn is_indicator_set_by_host(&self) -> bool {
        self.status & PORT_INDICATOR != 0
    }

    /// Whether `change` is set in `wPortChange`.
    ///
    /// # Examples
    ///
    /// ```
    /// use universal_serial_bus_host::hub::{PortChange, PortStatus};
    ///
    /// let port = PortStatus::parse(&[0x03, 0x01, 0x12, 0x00]).unwrap();
    /// assert!(port.has_changed(PortChange::Reset));
    /// assert!(!port.has_changed(PortChange::Connection));
    /// ```
    pub const fn has_changed(&self, change: PortChange) -> bool {
        self.change & change.bit() != 0
    }

    /// Every change set in `wPortChange`, in bit order. A host clears each with
    /// [`clear_port_change`] once it has acted on it.
    ///
    /// # Examples
    ///
    /// QEMU's `usb-hub` after a keyboard was unplugged from an enabled port:
    ///
    /// ```
    /// use universal_serial_bus_host::hub::{PortChange, PortStatus};
    ///
    /// let port = PortStatus::parse(&[0x00, 0x01, 0x03, 0x00]).unwrap();
    /// let mut changes = port.changes();
    /// assert_eq!(changes.next(), Some(PortChange::Connection));
    /// assert_eq!(changes.next(), Some(PortChange::Enable));
    /// assert_eq!(changes.next(), None);
    /// ```
    pub fn changes(&self) -> impl Iterator<Item = PortChange> + use<> {
        let port = *self;
        PortChange::ALL
            .into_iter()
            .filter(move |change| port.has_changed(*change))
    }
}

/// **A change bit of the hub itself** (USB 2.0 Table 11-20): each stays set until the host clears
/// it with [`clear_hub_change`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HubChange {
    /// `C_HUB_LOCAL_POWER`, bit 0: the hub's local power supply came or went.
    LocalPower,
    /// `C_HUB_OVER_CURRENT`, bit 1: the hub's over-current state changed.
    OverCurrent,
}

impl HubChange {
    /// The change's bit in `wHubChange` (USB 2.0 Table 11-20), and the feature selector that
    /// clears it (Table 11-17): 0 and 1, the same numbers.
    const fn selector(self) -> u16 {
        self as u16
    }
}

/// **The hub's own status and changes**, the reply to [`get_hub_status`] (USB 2.0 section
/// 11.24.2.6, Tables 11-19 and 11-20). Only [`HubStatus::parse`] builds one, so no reserved bit is
/// set.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HubStatus {
    /// `wHubStatus`.
    status: u16,
    /// `wHubChange`.
    change: u16,
}

impl HubStatus {
    /// Parse the four bytes of a `GET_STATUS` reply for the hub. A longer buffer is accepted and
    /// its tail ignored.
    ///
    /// # Errors
    ///
    /// [`HubError::StatusTruncated`] when `bytes` holds fewer than [`STATUS_BYTES`] bytes, and
    /// [`HubError::ReservedStatusBits`] when either word sets a bit above 1.
    ///
    /// # Examples
    ///
    /// ```
    /// use universal_serial_bus_host::hub::{HubError, HubStatus};
    ///
    /// # fn main() -> Result<(), HubError> {
    /// let hub = HubStatus::parse(&[0, 0, 0, 0])?; // QEMU's `usb-hub`, all quiet
    /// assert!(!hub.is_local_power_lost() && !hub.is_over_current());
    /// # Ok(())
    /// # }
    /// ```
    pub fn parse(bytes: &[u8]) -> Result<HubStatus, HubError> {
        let (status, change) = status_words(bytes, HUB_STATUS_DEFINED, HUB_STATUS_DEFINED)?;
        Ok(HubStatus { status, change })
    }

    /// Whether the hub's local power supply is lost (Local Power Source, bit 0). A hub that draws
    /// its power from the bus always reports it clear.
    ///
    /// # Examples
    ///
    /// ```
    /// use universal_serial_bus_host::hub::HubStatus;
    ///
    /// assert!(HubStatus::parse(&[0x01, 0, 0x01, 0]).unwrap().is_local_power_lost());
    /// ```
    pub const fn is_local_power_lost(&self) -> bool {
        self.status & 0x1 != 0
    }

    /// Whether the hub as a whole is over its current limit (Over-current, bit 1).
    ///
    /// # Examples
    ///
    /// ```
    /// use universal_serial_bus_host::hub::HubStatus;
    ///
    /// assert!(HubStatus::parse(&[0x02, 0, 0, 0]).unwrap().is_over_current());
    /// ```
    pub const fn is_over_current(&self) -> bool {
        self.status & 0x2 != 0
    }

    /// Whether `change` is set in `wHubChange`.
    ///
    /// # Examples
    ///
    /// ```
    /// use universal_serial_bus_host::hub::{HubChange, HubStatus};
    ///
    /// let hub = HubStatus::parse(&[0x02, 0, 0x02, 0]).unwrap();
    /// assert!(hub.has_changed(HubChange::OverCurrent));
    /// assert!(!hub.has_changed(HubChange::LocalPower));
    /// ```
    pub const fn has_changed(&self, change: HubChange) -> bool {
        self.change & (1 << change.selector()) != 0
    }
}

/// **A port feature the host sets or clears** (USB 2.0 Table 11-17), with [`set_port_feature`] and
/// [`clear_port_feature`]. A change bit is cleared with [`clear_port_change`] instead. A later
/// release may add the test and indicator features, which carry a second selector, so a `match` on
/// it ends in a wildcard arm.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum PortFeature {
    /// `PORT_ENABLE`, selector 1: cleared to disable the port. Only a reset enables one.
    Enable,
    /// `PORT_SUSPEND`, selector 2: set to suspend the port, cleared to resume it.
    Suspend,
    /// `PORT_RESET`, selector 4: set to reset the port, which enables it when it ends.
    Reset,
    /// `PORT_POWER`, selector 8: set to power the port, cleared to turn it off.
    Power,
}

impl PortFeature {
    /// The feature selector (USB 2.0 Table 11-17).
    const fn selector(self) -> u16 {
        match self {
            PortFeature::Enable => 1,
            PortFeature::Suspend => 2,
            PortFeature::Reset => 4,
            PortFeature::Power => 8,
        }
    }
}

/// The `bmRequestType` of a class request to the hub: device to host or host to device, class,
/// to the device.
const fn to_hub(direction: Direction) -> RequestType {
    RequestType::new(direction, RequestKind::Class, Recipient::Device)
}

/// The `bmRequestType` of a class request to a port: the recipient is "other", and `wIndex`
/// names the port (USB 2.0 Table 11-15).
const fn to_port(direction: Direction) -> RequestType {
    RequestType::new(direction, RequestKind::Class, Recipient::Other)
}

/// **`GetHubDescriptor`, at most `length` bytes** (USB 2.0 section 11.24.2.5): the hub class's own
/// `GET_DESCRIPTOR`, sent to the device as a class request with the hub descriptor's type in
/// `wValue`. A hub answers with fewer bytes when its descriptor is shorter, and
/// [`HUB_DESCRIPTOR_MAXIMUM_BYTES`] holds the descriptor of any hub.
///
/// # Examples
///
/// ```
/// use universal_serial_bus_host::hub::get_hub_descriptor;
///
/// assert_eq!(get_hub_descriptor(15).to_le_bytes(), [0xa0, 6, 0, 0x29, 0, 0, 15, 0]);
/// ```
#[doc(alias = "GetHubDescriptor")]
pub const fn get_hub_descriptor(length: u16) -> SetupPacket {
    SetupPacket {
        request_type: to_hub(Direction::DeviceToHost),
        request: GET_DESCRIPTOR,
        value: (HUB_DESCRIPTOR_TYPE as u16) << 8,
        index: 0,
        length,
    }
}

/// **`GetHubStatus`** (USB 2.0 section 11.24.2.6): the hub's own status and changes, four bytes
/// that [`HubStatus::parse`] reads.
///
/// # Examples
///
/// ```
/// use universal_serial_bus_host::hub::get_hub_status;
///
/// assert_eq!(get_hub_status().to_le_bytes(), [0xa0, 0, 0, 0, 0, 0, 4, 0]);
/// ```
#[doc(alias = "GetHubStatus")]
pub const fn get_hub_status() -> SetupPacket {
    SetupPacket {
        request_type: to_hub(Direction::DeviceToHost),
        request: GET_STATUS,
        value: 0,
        index: 0,
        length: STATUS_BYTES as u16,
    }
}

/// **`ClearHubFeature` of a change bit** (USB 2.0 section 11.24.2.1): acknowledges `change`, so
/// the hub stops reporting it.
///
/// # Examples
///
/// ```
/// use universal_serial_bus_host::hub::{HubChange, clear_hub_change};
///
/// assert_eq!(clear_hub_change(HubChange::OverCurrent).to_le_bytes(), [0x20, 1, 1, 0, 0, 0, 0, 0]);
/// ```
#[doc(alias = "ClearHubFeature")]
pub const fn clear_hub_change(change: HubChange) -> SetupPacket {
    SetupPacket {
        request_type: to_hub(Direction::HostToDevice),
        request: CLEAR_FEATURE,
        value: change.selector(),
        index: 0,
        length: 0,
    }
}

/// **`GetPortStatus` of `port`** (USB 2.0 section 11.24.2.7): the port's status and changes, four
/// bytes that [`PortStatus::parse`] reads.
///
/// # Examples
///
/// ```
/// use core::num::NonZeroU8;
/// use universal_serial_bus_host::hub::get_port_status;
///
/// let port = NonZeroU8::new(3).unwrap();
/// assert_eq!(get_port_status(port).to_le_bytes(), [0xa3, 0, 0, 0, 3, 0, 4, 0]);
/// ```
#[doc(alias = "GetPortStatus")]
pub const fn get_port_status(port: NonZeroU8) -> SetupPacket {
    SetupPacket {
        request_type: to_port(Direction::DeviceToHost),
        request: GET_STATUS,
        value: 0,
        index: port.get() as u16,
        length: STATUS_BYTES as u16,
    }
}

/// **`SetPortFeature` of `feature` on `port`** (USB 2.0 section 11.24.2.13): powers, resets or
/// suspends the port.
///
/// # Examples
///
/// Power port 1, then reset it:
///
/// ```
/// use core::num::NonZeroU8;
/// use universal_serial_bus_host::hub::{PortFeature, set_port_feature};
///
/// let port = NonZeroU8::new(1).unwrap();
/// assert_eq!(set_port_feature(port, PortFeature::Power).to_le_bytes(), [0x23, 3, 8, 0, 1, 0, 0, 0]);
/// assert_eq!(set_port_feature(port, PortFeature::Reset).to_le_bytes(), [0x23, 3, 4, 0, 1, 0, 0, 0]);
/// ```
#[doc(alias = "SetPortFeature")]
pub const fn set_port_feature(port: NonZeroU8, feature: PortFeature) -> SetupPacket {
    SetupPacket {
        request_type: to_port(Direction::HostToDevice),
        request: SET_FEATURE,
        value: feature.selector(),
        index: port.get() as u16,
        length: 0,
    }
}

/// **`ClearPortFeature` of `feature` on `port`** (USB 2.0 section 11.24.2.2): disables, resumes or
/// turns off the port.
///
/// # Examples
///
/// ```
/// use core::num::NonZeroU8;
/// use universal_serial_bus_host::hub::{PortFeature, clear_port_feature};
///
/// let port = NonZeroU8::new(2).unwrap();
/// assert_eq!(clear_port_feature(port, PortFeature::Enable).to_le_bytes(), [0x23, 1, 1, 0, 2, 0, 0, 0]);
/// ```
#[doc(alias = "ClearPortFeature")]
pub const fn clear_port_feature(port: NonZeroU8, feature: PortFeature) -> SetupPacket {
    SetupPacket {
        request_type: to_port(Direction::HostToDevice),
        request: CLEAR_FEATURE,
        value: feature.selector(),
        index: port.get() as u16,
        length: 0,
    }
}

/// **`ClearPortFeature` of a change bit on `port`** (USB 2.0 section 11.24.2.2): acknowledges
/// `change`, so the hub stops reporting it.
///
/// # Examples
///
/// Acknowledge port 3's connection change:
///
/// ```
/// use core::num::NonZeroU8;
/// use universal_serial_bus_host::hub::{PortChange, clear_port_change};
///
/// let port = NonZeroU8::new(3).unwrap();
/// assert_eq!(clear_port_change(port, PortChange::Connection).to_le_bytes(), [0x23, 1, 16, 0, 3, 0, 0, 0]);
/// ```
#[doc(alias = "ClearPortFeature")]
pub const fn clear_port_change(port: NonZeroU8, change: PortChange) -> SetupPacket {
    SetupPacket {
        request_type: to_port(Direction::HostToDevice),
        request: CLEAR_FEATURE,
        value: change.selector(),
        index: port.get() as u16,
        length: 0,
    }
}

/// **How long a connection must hold still before the host resets the port**: 100 milliseconds,
/// the attach debounce interval `TATTDB` (USB 2.0 section 7.1.7.3). The interval starts when the
/// host learns of the connection and starts again after a disconnect.
///
/// [`PortConnection`] reads the port's status once at each end of the interval. Nothing between
/// is missed: the hub sets `C_PORT_CONNECTION` on any change of the connection (USB 2.0 section
/// 11.24.2.7.2.1) and keeps it set until the host clears it, so one read at the end shows any
/// disconnect within the interval.
pub const CONNECTION_DEBOUNCE_MILLISECONDS: u16 = 100;
/// **How long [`PortConnection`] waits for a connection to hold still** before it gives up: one
/// second, ten debounce intervals. The specification sets no limit, and neither OpenBSD nor
/// FreeBSD bounds a debounce, since each waits once and then resets. Ten tries is the bound
/// OpenBSD's `usbd_reset_port` (`sys/dev/usb/usb_subr.c`) gives a reset.
pub const DEBOUNCE_TIMEOUT_MILLISECONDS: u16 = 1000;
/// **How often [`PortConnection`] reads a port's status while the hub resets it**: every 10
/// milliseconds, the shortest reset a hub drives (`TDRST`, USB 2.0 section 7.1.7.5), so the first
/// read comes no earlier than a reset can end.
pub const RESET_POLL_MILLISECONDS: u16 = 10;
/// **How long [`PortConnection`] waits for a hub to end a port's reset** before it gives up: 500
/// milliseconds, the ten reads 50 milliseconds apart (`USB_PORT_RESET_DELAY`, `sys/dev/usb/usb.h`)
/// of OpenBSD's `usbd_reset_port` (`sys/dev/usb/usb_subr.c`); NetBSD's is the same. A hub drives
/// the reset for 10 to 20 milliseconds (`TDRST`, USB 2.0 section 11.5.1.5 and Table 7-13), so this
/// leaves room for a slow hub and a slow host.
pub const RESET_TIMEOUT_MILLISECONDS: u16 = 500;
/// **How long a device may take to recover from a reset** before the host sends it a request:
/// 250 milliseconds, OpenBSD's `USB_PORT_RESET_RECOVERY` (`sys/dev/usb/usb.h`).
///
/// The specification asks for at least 10 milliseconds (`TRSTRCY`, USB 2.0 sections 7.1.7.5 and
/// 9.2.6.2). OpenBSD keeps that value under `#if 0` and uses 250 to allow for devices that do not
/// conform. That is the same branch of the header [`RESET_TIMEOUT_MILLISECONDS`] comes from.
/// NetBSD and FreeBSD wait 20 milliseconds.
pub const RESET_RECOVERY_MILLISECONDS: u16 = 250;

/// **Power on every port of a hub**: `SetPortFeature(PORT_POWER)` for ports 1 to
/// [`HubDescriptor::ports`], in order (USB 2.0 section 11.11). After the last, the host waits
/// [`HubDescriptor::power_on_to_power_good_milliseconds`] before it reads a port's status. A hub
/// that switches no power, or switches all its ports together, accepts the request on each port
/// all the same (USB 2.0 section 11.24.2.13), so the host sends it to every hub.
///
/// # Examples
///
/// QEMU's `usb-hub`, with eight ports:
///
/// ```
/// use universal_serial_bus_host::hub::{HubDescriptor, power_on_every_port};
///
/// let hub = HubDescriptor::parse(&[10, 0x29, 8, 0x0a, 0, 1, 0, 0, 0, 0xff]).unwrap();
/// let requests: Vec<_> = power_on_every_port(&hub).map(|p| p.to_le_bytes()).collect();
/// assert_eq!(requests.len(), 8);
/// assert_eq!(requests[7], [0x23, 3, 8, 0, 8, 0, 0, 0]);
/// ```
#[doc(alias = "PORT_POWER")]
pub fn power_on_every_port(
    descriptor: &HubDescriptor,
) -> impl Iterator<Item = SetupPacket> + use<> {
    (1..=descriptor.ports)
        .filter_map(NonZeroU8::new)
        .map(|port| set_port_feature(port, PortFeature::Power))
}

/// **What [`PortConnection::next_action`] asks the host to do.**
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PortAction {
    /// Send this request to the hub's control endpoint, then hand the data stage's bytes to
    /// [`PortConnection::consume`]: the four bytes of a [`get_port_status`], or none for the
    /// requests that carry no data stage.
    Request(SetupPacket),
    /// Wait this many milliseconds, then call [`PortConnection::consume`] with no bytes.
    Wait {
        /// How long to wait.
        milliseconds: u16,
    },
}

/// **What [`PortConnection::consume`] answers**: the plan with its next action, or how the port
/// ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[must_use = "the plan continues only through the value `Continue` carries"]
pub enum PortProgress {
    /// Carry out the returned plan's [`PortConnection::next_action`].
    Continue(PortConnection),
    /// The port is reset and enabled and the reset recovery time has passed: a device at `speed`
    /// answers at address 0, and the host enumerates it. A plan started with
    /// [`PortConnection::changed`] ends here only after a connection change, so a device the host
    /// had on this port is gone and the host tears it down first.
    Enabled {
        /// The device's speed, as the port's status reports it.
        speed: Speed,
    },
    /// Nothing is plugged into the port, or the device was unplugged before its port was enabled.
    /// Every change bit the port reported is cleared. A device the host had on this port is gone.
    Empty,
    /// A status change that was not a connection change, such as the end of a suspend or an
    /// over-current: the change bits are cleared, and the device on the port, if any, keeps its
    /// address. The status is as the hub reported it before the bits were cleared.
    Unchanged(PortStatus),
}

/// **Why a port could not be brought up.** A later release may add a refusal, so a `match` on
/// it ends in a wildcard arm.
///
/// The plan clears each change bit it reads before it decides. So after any refusal but a refused
/// status reply, the hub does not name the port again for the changes it reported.
///
/// After [`PortConnectionError::ResetTimedOut`] the port may be enabled, with a device answering
/// at address 0, or the hub may still be resetting it. Before the host resets another port, it
/// disables this one with [`clear_port_feature`] and [`PortFeature::Enable`]. To try the port
/// again, the host starts a new plan with [`PortConnection::new`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum PortConnectionError {
    /// A `GET_STATUS` reply was refused.
    Status(HubError),
    /// The port has no power. Power it with [`power_on_every_port`] first.
    NotPowered,
    /// The connection did not hold still for [`CONNECTION_DEBOUNCE_MILLISECONDS`] within
    /// [`DEBOUNCE_TIMEOUT_MILLISECONDS`].
    ConnectionUnstable,
    /// The hub did not report the end of the reset (`C_PORT_RESET`) within
    /// [`RESET_TIMEOUT_MILLISECONDS`]. It may still be resetting the port, or it may have enabled
    /// the port without setting the bit.
    ResetTimedOut,
    /// The hub ended the reset without enabling the port, which it does when the device does not
    /// answer the reset as a device of any speed should.
    NotEnabled,
}

impl From<HubError> for PortConnectionError {
    /// The refused status reply, as [`PortConnectionError::Status`].
    fn from(refusal: HubError) -> PortConnectionError {
        PortConnectionError::Status(refusal)
    }
}

/// One line in lower case with no closing period. A refused reply prints as its [`HubError`] does.
impl core::fmt::Display for PortConnectionError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Status(refusal) => refusal.fmt(f),
            Self::NotPowered => f.write_str("the port has no power"),
            Self::ConnectionUnstable => write!(
                f,
                "the connection did not hold still for {CONNECTION_DEBOUNCE_MILLISECONDS} \
                 milliseconds in {DEBOUNCE_TIMEOUT_MILLISECONDS} milliseconds"
            ),
            Self::ResetTimedOut => f.write_str("the hub did not end the port's reset in time"),
            Self::NotEnabled => f.write_str("the reset ended with the port disabled"),
        }
    }
}

/// A refused reply prints as its own refusal, so `source` is `None` and the message is not
/// printed twice.
impl core::error::Error for PortConnectionError {}

/// What the plan is doing between status reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Phase {
    /// The first read after a status change bit: a connection change starts a debounce; any
    /// other change is cleared and reported.
    Changed,
    /// Waiting for the connection to hold still for one debounce interval. `connected` is the
    /// state the read at the start of the interval showed, `None` before the first read.
    Debounce {
        elapsed: u16,
        connected: Option<bool>,
    },
    /// The hub is resetting the port.
    Resetting { elapsed: u16 },
}

/// Where the plan is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Stage {
    /// Read the port's status, then go on in `phase`.
    ReadStatus(Phase),
    /// Clear the lowest change bit in `pending`, then the rest, then decide on `status` in
    /// `phase`.
    Clear {
        pending: u16,
        status: PortStatus,
        phase: Phase,
    },
    /// Wait `milliseconds`, then read the status again in `phase`.
    Wait { milliseconds: u16, phase: Phase },
    /// Ask the hub to reset the port.
    Reset,
    /// Wait the reset recovery time, then report the port enabled at `speed`.
    Recover { speed: Speed },
}

/// **One port of a hub, from a connection to a device the host can enumerate** (USB 2.0 sections
/// 7.1.7.3, 7.1.7.5 and 11.24.2). The plan reads the port's status and clears every change bit it
/// reports. It waits for the connection to hold still for [`CONNECTION_DEBOUNCE_MILLISECONDS`],
/// resets the port and waits for the hub to end the reset. Then it checks that the port is
/// enabled and waits the reset recovery time. It ends in [`PortProgress::Enabled`] with the
/// device's speed, and the host then enumerates the device at address 0 at that speed, routed to
/// this port.
///
/// It is pure computation: it builds each request and reads each reply, and the host carries the
/// requests and keeps the time. [`PortConnection::consume`] takes the plan by value, so a plan
/// that has ended cannot be driven further. Every request it builds goes to its own port.
///
/// Start one with [`PortConnection::new`] for each port after the hub is powered on, and with
/// [`PortConnection::changed`] for each port the status change endpoint names
/// ([`HubDescriptor::status_changes`]). Only one device may answer at address 0 at a time, so a
/// host brings up one port and enumerates its device to the end of `SET_ADDRESS` before it resets
/// the next.
///
/// # Examples
///
/// The host's loop, with the hub played by a stand-in that answers as QEMU's `usb-hub` does with
/// a full-speed keyboard on port 1:
///
/// ```
/// use core::num::NonZeroU8;
/// use universal_serial_bus_host::descriptor::Speed;
/// use universal_serial_bus_host::hub::{
///     PortAction, PortConnection, PortConnectionError, PortProgress,
/// };
///
/// # fn main() -> Result<(), PortConnectionError> {
/// let mut status = [0x01, 0x01, 0x01, 0x00]; // connected and powered, connection changed
/// let mut port = PortConnection::new(NonZeroU8::new(1).unwrap());
/// let speed = loop {
///     let reply: &[u8] = match port.next_action() {
///         PortAction::Request(packet) => match (packet.request, packet.value) {
///             (0, _) => &status,                    // GET_STATUS
///             (1, 16) => { status[2] &= !1; &[] }   // clear C_PORT_CONNECTION
///             (3, 4) => { status = [0x03, 0x01, 0x10, 0x00]; &[] } // reset: enabled, C_PORT_RESET
///             (1, 20) => { status[2] &= !0x10; &[] } // clear C_PORT_RESET
///             _ => &[],
///         },
///         PortAction::Wait { milliseconds: _ } => &[], // the host sleeps here
///     };
///     match port.consume(reply)? {
///         PortProgress::Continue(next) => port = next,
///         PortProgress::Enabled { speed } => break speed,
///         other => panic!("{other:?}"),
///     }
/// };
/// assert_eq!(speed, Speed::Full);
/// # Ok(())
/// # }
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PortConnection {
    pub(crate) port: NonZeroU8,
    pub(crate) stage: Stage,
}

impl PortConnection {
    /// The plan for `port` of a hub just powered on: debounce whatever the port shows, then reset
    /// it if a device holds still on it.
    pub const fn new(port: NonZeroU8) -> PortConnection {
        PortConnection {
            port,
            stage: Stage::ReadStatus(Phase::Debounce {
                elapsed: 0,
                connected: None,
            }),
        }
    }

    /// The plan for `port` after the status change endpoint named it: read and clear its
    /// changes, then bring it up if the connection changed, or report
    /// [`PortProgress::Unchanged`] if not.
    pub const fn changed(port: NonZeroU8) -> PortConnection {
        PortConnection {
            port,
            stage: Stage::ReadStatus(Phase::Changed),
        }
    }

    /// The port this plan drives.
    pub const fn port(&self) -> NonZeroU8 {
        self.port
    }

    /// **What the host does next.**
    pub const fn next_action(&self) -> PortAction {
        match self.stage {
            Stage::ReadStatus(_) => PortAction::Request(get_port_status(self.port)),
            Stage::Clear { pending, .. } => {
                PortAction::Request(clear_port_change(self.port, lowest_change(pending)))
            }
            Stage::Wait { milliseconds, .. } => PortAction::Wait { milliseconds },
            Stage::Reset => PortAction::Request(set_port_feature(self.port, PortFeature::Reset)),
            Stage::Recover { .. } => PortAction::Wait {
                milliseconds: RESET_RECOVERY_MILLISECONDS,
            },
        }
    }

    /// **Take the reply to [`PortConnection::next_action`]**: the bytes of a `GET_STATUS` reply,
    /// or none after a request with no data stage or a wait.
    ///
    /// # Errors
    ///
    /// [`PortConnectionError::Status`] when a status reply is refused. The other variants mean
    /// the port cannot be brought up: no power, a connection that does not hold still, a reset
    /// that does not end, or one that ends with the port disabled. [`PortConnectionError`] says
    /// what state each leaves the port in.
    pub fn consume(self, reply: &[u8]) -> Result<PortProgress, PortConnectionError> {
        let port = self.port;
        let next = |stage| Ok(PortProgress::Continue(PortConnection { port, stage }));
        match self.stage {
            Stage::ReadStatus(phase) => {
                let status = PortStatus::parse(reply)?;
                let pending = status.change;
                if pending != 0 {
                    next(Stage::Clear {
                        pending,
                        status,
                        phase,
                    })
                } else {
                    decide(port, status, phase)
                }
            }
            Stage::Clear {
                pending,
                status,
                phase,
            } => {
                let pending = pending & (pending - 1);
                if pending != 0 {
                    next(Stage::Clear {
                        pending,
                        status,
                        phase,
                    })
                } else {
                    decide(port, status, phase)
                }
            }
            Stage::Wait { phase, .. } => next(Stage::ReadStatus(phase)),
            Stage::Reset => next(Stage::Wait {
                milliseconds: RESET_POLL_MILLISECONDS,
                phase: Phase::Resetting {
                    elapsed: RESET_POLL_MILLISECONDS,
                },
            }),
            Stage::Recover { speed } => Ok(PortProgress::Enabled { speed }),
        }
    }
}

/// The lowest change bit set in `pending`, which is a nonzero `wPortChange` with only the defined
/// bits 0 to 4 set.
const fn lowest_change(pending: u16) -> PortChange {
    match pending.trailing_zeros() {
        0 => PortChange::Connection,
        1 => PortChange::Enable,
        2 => PortChange::Suspend,
        3 => PortChange::OverCurrent,
        _ => PortChange::Reset,
    }
}

/// What a status read means in `phase`, once its change bits are cleared.
fn decide(
    port: NonZeroU8,
    status: PortStatus,
    phase: Phase,
) -> Result<PortProgress, PortConnectionError> {
    let next = |stage| Ok(PortProgress::Continue(PortConnection { port, stage }));
    let connection_changed = status.has_changed(PortChange::Connection);
    match phase {
        Phase::Changed if !connection_changed => Ok(PortProgress::Unchanged(status)),
        Phase::Changed => decide(
            port,
            status,
            Phase::Debounce {
                elapsed: 0,
                connected: None,
            },
        ),
        Phase::Debounce { elapsed, connected } => {
            if !status.is_powered() {
                return Err(PortConnectionError::NotPowered);
            }
            let now = status.is_connected();
            // The connection held still for the whole interval when this read shows what the
            // last one did and the hub saw no change between them.
            if connected == Some(now) && !connection_changed {
                if now {
                    next(Stage::Reset)
                } else {
                    Ok(PortProgress::Empty)
                }
            } else if elapsed >= DEBOUNCE_TIMEOUT_MILLISECONDS {
                Err(PortConnectionError::ConnectionUnstable)
            } else {
                next(Stage::Wait {
                    milliseconds: CONNECTION_DEBOUNCE_MILLISECONDS,
                    phase: Phase::Debounce {
                        elapsed: elapsed + CONNECTION_DEBOUNCE_MILLISECONDS,
                        connected: Some(now),
                    },
                })
            }
        }
        Phase::Resetting { elapsed } => {
            if !status.is_connected() {
                Ok(PortProgress::Empty)
            } else if connection_changed {
                // A device was replugged during the reset: debounce the new connection, and reset
                // the port again if it holds still.
                decide(
                    port,
                    status,
                    Phase::Debounce {
                        elapsed: 0,
                        connected: None,
                    },
                )
            } else if !status.is_resetting() && status.has_changed(PortChange::Reset) {
                // The hub sets C_PORT_RESET when the port leaves the Resetting state for Enabled
                // (USB 2.0 section 11.24.2.7.2.5), so the plan waits for that bit, as OpenBSD's
                // usbd_reset_port does. A hub that sets it with the port disabled has failed the
                // reset.
                match (status.is_enabled(), status.speed()) {
                    (true, Some(speed)) => next(Stage::Recover { speed }),
                    _ => Err(PortConnectionError::NotEnabled),
                }
            } else if elapsed >= RESET_TIMEOUT_MILLISECONDS {
                Err(PortConnectionError::ResetTimedOut)
            } else {
                next(Stage::Wait {
                    milliseconds: RESET_POLL_MILLISECONDS,
                    phase: Phase::Resetting {
                        elapsed: elapsed + RESET_POLL_MILLISECONDS,
                    },
                })
            }
        }
    }
}

#[cfg(test)]
mod tests {
    extern crate std;
    use std::string::ToString;
    use std::vec::Vec;

    use super::*;

    // The fixtures below were captured from QEMU 10.2.1's `usb-hub`, attached behind the PIIX3
    // UHCI controller of `-machine pc` and enumerated by Linux 7.0. The bytes come from a usbmon
    // text trace of that session: the hub was plugged in, then a `usb-kbd` was plugged into its
    // port 3 and unplugged again. Each fixture quotes the usbmon line it was read from, with the
    // URB tag and timestamp left out.

    /// The hub's configuration: `C Ci:1:002:0 0 25 = 09021900 010100e0 00090400 00010900
    /// 00000705 81030200 ff`.
    const QEMU_USB_HUB_CONFIGURATION: [u8; 25] = [
        9, 2, 25, 0, 1, 1, 0, 0xe0, 0, // configuration 1, self-powered and remote wakeup
        9, 4, 0, 0, 1, 9, 0, 0, 0, // interface 0: hub, full speed, one endpoint
        7, 5, 0x81, 3, 2, 0, 0xff, // endpoint 1 IN, interrupt, 2 bytes, bInterval 255
    ];

    /// The hub descriptor, asked for with `S Ci:1:002:0 s a0 06 2900 0000 000f 15 <` and
    /// answered with `C Ci:1:002:0 0 10 = 0a29080a 00010000 00ff`: eight ports, so the
    /// `PortPwrCtrlMask` that should follow `DeviceRemovable` is one byte short.
    const QEMU_USB_HUB_DESCRIPTOR: [u8; 10] = [0x0a, 0x29, 8, 0x0a, 0, 1, 0, 0, 0, 0xff];

    /// A usbmon setup line, `bmRequestType bRequest wValue wIndex wLength` in hexadecimal, as the
    /// eight bytes of the setup packet.
    fn usbmon_setup(line: &str) -> [u8; 8] {
        let words: Vec<u16> = line
            .split(' ')
            .map(|word| u16::from_str_radix(word, 16).unwrap())
            .collect();
        let [request_type, request, value, index, length] = words[..] else {
            panic!("{line}");
        };
        let mut bytes = [request_type as u8, request as u8, 0, 0, 0, 0, 0, 0];
        bytes[2..4].copy_from_slice(&value.to_le_bytes());
        bytes[4..6].copy_from_slice(&index.to_le_bytes());
        bytes[6..8].copy_from_slice(&length.to_le_bytes());
        bytes
    }

    fn port(number: u8) -> NonZeroU8 {
        NonZeroU8::new(number).unwrap()
    }

    fn hub_of(ports: u8) -> HubDescriptor {
        let mut bytes = [0u8; HUB_DESCRIPTOR_MAXIMUM_BYTES as usize];
        bytes[..3].copy_from_slice(&[
            HUB_DESCRIPTOR_MAXIMUM_BYTES as u8,
            HUB_DESCRIPTOR_TYPE,
            ports,
        ]);
        HubDescriptor::parse(&bytes).unwrap()
    }

    #[test]
    fn the_captured_hub_descriptor_reads_as_qemu_declares_it() {
        let hub = HubDescriptor::parse(&QEMU_USB_HUB_DESCRIPTOR).unwrap();
        assert_eq!(hub.ports, 8);
        assert_eq!(hub.characteristics, 0x000a);
        assert_eq!(hub.power_switching(), PowerSwitching::None);
        assert_eq!(
            hub.over_current_protection(),
            OverCurrentProtection::Individual
        );
        assert!(!hub.is_compound_device());
        assert!(!hub.has_port_indicators());
        assert_eq!(hub.transaction_translator_think_time_bit_times(), 8);
        assert_eq!(hub.power_on_to_power_good_code, 1);
        assert_eq!(hub.power_on_to_power_good_milliseconds(), 2);
        assert_eq!(hub.controller_current_milliamperes, 0);
        assert_eq!(hub.status_change_bytes(), 2);
        for number in 1..=8 {
            assert_eq!(hub.is_device_removable(port(number)), Some(true));
        }
        assert_eq!(hub.is_device_removable(port(9)), None);
    }

    #[test]
    fn the_captured_configuration_finds_the_status_change_endpoint() {
        let hub = find_hub(&QEMU_USB_HUB_CONFIGURATION).unwrap();
        assert_eq!(
            hub,
            Hub {
                configuration: 1,
                interface: 0,
                protocol: PROTOCOL_FULL_SPEED_HUB,
                endpoint: 0x81,
                maximum_packet_bytes: 2,
                interval: 0xff,
            }
        );
        let descriptor = HubDescriptor::parse(&QEMU_USB_HUB_DESCRIPTOR).unwrap();
        assert!(usize::from(hub.maximum_packet_bytes) >= descriptor.status_change_bytes());
    }

    #[test]
    fn the_requests_match_the_captured_setup_packets() {
        let cases: [(SetupPacket, &str); 7] = [
            (get_hub_descriptor(15), "a0 06 2900 0000 000f"),
            (get_hub_status(), "a0 00 0000 0000 0004"),
            (
                set_port_feature(port(3), PortFeature::Reset),
                "23 03 0004 0003 0000",
            ),
            (
                clear_port_change(port(3), PortChange::Connection),
                "23 01 0010 0003 0000",
            ),
            (
                clear_port_change(port(3), PortChange::Enable),
                "23 01 0011 0003 0000",
            ),
            (
                clear_port_change(port(3), PortChange::Reset),
                "23 01 0014 0003 0000",
            ),
            (get_port_status(port(3)), "a3 00 0000 0003 0004"),
        ];
        for (packet, line) in cases {
            assert_eq!(packet.to_le_bytes(), usbmon_setup(line), "{line}");
        }
        for number in 1..=8 {
            assert_eq!(
                set_port_feature(port(number), PortFeature::Power).to_le_bytes(),
                usbmon_setup(&std::format!("23 03 0008 {number:04x} 0000"))
            );
            assert_eq!(
                get_port_status(port(number)).to_le_bytes(),
                usbmon_setup(&std::format!("a3 00 0000 {number:04x} 0004"))
            );
        }
    }

    #[test]
    fn the_requests_qemu_was_not_sent_follow_the_tables() {
        let two = port(2);
        assert_eq!(
            clear_port_feature(two, PortFeature::Enable).to_le_bytes(),
            [0x23, 1, 1, 0, 2, 0, 0, 0]
        );
        assert_eq!(
            set_port_feature(two, PortFeature::Suspend).to_le_bytes(),
            [0x23, 3, 2, 0, 2, 0, 0, 0]
        );
        assert_eq!(
            clear_port_feature(two, PortFeature::Suspend).to_le_bytes(),
            [0x23, 1, 2, 0, 2, 0, 0, 0]
        );
        assert_eq!(
            clear_port_feature(two, PortFeature::Power).to_le_bytes(),
            [0x23, 1, 8, 0, 2, 0, 0, 0]
        );
        assert_eq!(
            clear_port_change(two, PortChange::Suspend).to_le_bytes(),
            [0x23, 1, 18, 0, 2, 0, 0, 0]
        );
        assert_eq!(
            clear_port_change(two, PortChange::OverCurrent).to_le_bytes(),
            [0x23, 1, 19, 0, 2, 0, 0, 0]
        );
        assert_eq!(
            clear_hub_change(HubChange::LocalPower).to_le_bytes(),
            [0x20, 1, 0, 0, 0, 0, 0, 0]
        );
        assert_eq!(
            clear_hub_change(HubChange::OverCurrent).to_le_bytes(),
            [0x20, 1, 1, 0, 0, 0, 0, 0]
        );
        assert_eq!(
            get_hub_descriptor(HUB_DESCRIPTOR_MAXIMUM_BYTES).to_le_bytes(),
            [0xa0, 6, 0, 0x29, 0, 0, 71, 0]
        );
    }

    #[test]
    fn the_captured_hub_status_is_quiet() {
        // `C Ci:1:002:0 0 4 = 00000000`
        let hub = HubStatus::parse(&[0, 0, 0, 0]).unwrap();
        assert!(!hub.is_local_power_lost());
        assert!(!hub.is_over_current());
        assert!(!hub.has_changed(HubChange::LocalPower));
        assert!(!hub.has_changed(HubChange::OverCurrent));
    }

    #[test]
    fn the_captured_session_reads_step_by_step() {
        let hub = HubDescriptor::parse(&QEMU_USB_HUB_DESCRIPTOR).unwrap();

        // After `SetPortFeature(PORT_POWER)` on every port: `C Ci:1:002:0 0 4 = 00010000`.
        let powered = PortStatus::parse(&[0x00, 0x01, 0x00, 0x00]).unwrap();
        assert!(powered.is_powered() && !powered.is_connected());
        assert_eq!(powered.speed(), None);
        assert_eq!(powered.changes().count(), 0);

        // The keyboard is plugged into port 3: `C Ii:1:002:1 0:128 2 = 0800`.
        let changes: Vec<StatusChange> = hub.status_changes(&[0x08, 0x00]).unwrap().collect();
        assert_eq!(changes, [StatusChange::Port(port(3))]);
        // `C Ci:1:002:0 0 4 = 01010100`
        let attached = PortStatus::parse(&[0x01, 0x01, 0x01, 0x00]).unwrap();
        assert!(attached.is_connected() && attached.is_powered());
        assert!(!attached.is_enabled() && !attached.is_resetting());
        assert_eq!(attached.speed(), Some(Speed::Full));
        assert_eq!(
            attached.changes().collect::<Vec<_>>(),
            [PortChange::Connection]
        );

        // After `SetPortFeature(PORT_RESET)`: `C Ci:1:002:0 0 4 = 03011200`.
        let reset = PortStatus::parse(&[0x03, 0x01, 0x12, 0x00]).unwrap();
        assert!(reset.is_connected() && reset.is_enabled() && !reset.is_resetting());
        assert_eq!(
            reset.changes().collect::<Vec<_>>(),
            [PortChange::Enable, PortChange::Reset]
        );
        // After `ClearPortFeature(C_PORT_RESET)`: `C Ci:1:002:0 0 4 = 03010200`.
        let enabled = PortStatus::parse(&[0x03, 0x01, 0x02, 0x00]).unwrap();
        assert_eq!(enabled.changes().collect::<Vec<_>>(), [PortChange::Enable]);

        // The keyboard is unplugged: `C Ii:1:002:1 0:128 2 = 0800`, then
        // `C Ci:1:002:0 0 4 = 00010300`.
        assert_eq!(
            hub.status_changes(&[0x08, 0x00])
                .unwrap()
                .collect::<Vec<_>>(),
            [StatusChange::Port(port(3))]
        );
        let detached = PortStatus::parse(&[0x00, 0x01, 0x03, 0x00]).unwrap();
        assert!(!detached.is_connected() && !detached.is_enabled() && detached.is_powered());
        assert_eq!(detached.speed(), None);
        assert_eq!(
            detached.changes().collect::<Vec<_>>(),
            [PortChange::Connection, PortChange::Enable]
        );
    }

    /// One of [`PortStatus`]'s questions.
    type Predicate = fn(&PortStatus) -> bool;

    #[test]
    fn each_port_status_bit_reads_alone() {
        let read = |status: u16| PortStatus::parse(&[status as u8, (status >> 8) as u8, 0, 0]);
        let predicates: [(u16, Predicate); 9] = [
            (PORT_CONNECTION, PortStatus::is_connected),
            (PORT_ENABLE, PortStatus::is_enabled),
            (PORT_SUSPEND, PortStatus::is_suspended),
            (PORT_OVER_CURRENT, PortStatus::is_over_current),
            (PORT_RESET, PortStatus::is_resetting),
            (PORT_POWER, PortStatus::is_powered),
            (PORT_TEST, PortStatus::is_in_test_mode),
            (PORT_INDICATOR, PortStatus::is_indicator_set_by_host),
            (0, |_| false),
        ];
        for (bit, _) in predicates {
            let status = read(bit).unwrap();
            for (other, predicate) in predicates {
                assert_eq!(
                    predicate(&status),
                    other == bit && bit != 0,
                    "{bit:#x} {other:#x}"
                );
            }
        }
        assert_eq!(read(PORT_LOW_SPEED).unwrap().speed(), None);
        assert_eq!(
            read(PORT_CONNECTION | PORT_LOW_SPEED).unwrap().speed(),
            Some(Speed::Low)
        );
        assert_eq!(
            read(PORT_CONNECTION | PORT_HIGH_SPEED).unwrap().speed(),
            Some(Speed::High)
        );
        assert_eq!(
            read(PORT_CONNECTION | PORT_LOW_SPEED | PORT_HIGH_SPEED)
                .unwrap()
                .speed(),
            Some(Speed::Low)
        );
        for change in PortChange::ALL {
            let bits = change.bit().to_le_bytes();
            let status = PortStatus::parse(&[0, 0, bits[0], bits[1]]).unwrap();
            assert_eq!(status.changes().collect::<Vec<_>>(), [change]);
        }
    }

    #[test]
    fn each_hub_status_bit_reads_alone() {
        let lost = HubStatus::parse(&[1, 0, 1, 0]).unwrap();
        assert!(lost.is_local_power_lost() && !lost.is_over_current());
        assert!(lost.has_changed(HubChange::LocalPower));
        assert!(!lost.has_changed(HubChange::OverCurrent));
        let over = HubStatus::parse(&[2, 0, 2, 0]).unwrap();
        assert!(!over.is_local_power_lost() && over.is_over_current());
        assert!(!over.has_changed(HubChange::LocalPower));
        assert!(over.has_changed(HubChange::OverCurrent));
    }

    #[test]
    fn the_status_parsers_refuse_short_replies_and_reserved_bits() {
        for length in 0..STATUS_BYTES {
            let bytes = [0x01, 0x01, 0x01, 0x00];
            assert_eq!(
                PortStatus::parse(&bytes[..length]),
                Err(HubError::StatusTruncated)
            );
            assert_eq!(
                HubStatus::parse(&bytes[..length]),
                Err(HubError::StatusTruncated)
            );
        }
        // A longer reply is read for its first four bytes.
        assert!(
            PortStatus::parse(&[0x01, 0x01, 0x01, 0x00, 0xff])
                .unwrap()
                .is_connected()
        );
        assert!(
            HubStatus::parse(&[0x02, 0, 0, 0, 0xff])
                .unwrap()
                .is_over_current()
        );

        for bit in 0..16 {
            let word = 1u16 << bit;
            let [low, high] = word.to_le_bytes();
            let port_status = PortStatus::parse(&[low, high, 0, 0]);
            let port_change = PortStatus::parse(&[0, 0, low, high]);
            let hub_status = HubStatus::parse(&[low, high, 0, 0]);
            let hub_change = HubStatus::parse(&[0, 0, low, high]);
            assert_eq!(
                port_status.is_ok(),
                PORT_STATUS_DEFINED & word != 0,
                "{bit}"
            );
            assert_eq!(
                port_change.is_ok(),
                PORT_CHANGE_DEFINED & word != 0,
                "{bit}"
            );
            assert_eq!(hub_status.is_ok(), bit < 2, "{bit}");
            assert_eq!(hub_change.is_ok(), bit < 2, "{bit}");
            if let Err(refusal) = port_change {
                assert_eq!(
                    refusal,
                    HubError::ReservedStatusBits {
                        status: 0,
                        change: word
                    }
                );
            }
            if let Err(refusal) = hub_status {
                assert_eq!(
                    refusal,
                    HubError::ReservedStatusBits {
                        status: word,
                        change: 0
                    }
                );
            }
        }
    }

    #[test]
    fn the_hub_descriptor_parser_refuses_what_is_not_one() {
        let truncated = Err(HubError::Descriptor(DescriptorError::Truncated));
        let not_that = Err(HubError::Descriptor(DescriptorError::NotThatDescriptor));
        for length in 0..QEMU_USB_HUB_DESCRIPTOR.len() - 1 {
            assert_eq!(
                HubDescriptor::parse(&QEMU_USB_HUB_DESCRIPTOR[..length]),
                truncated,
                "{length}"
            );
        }
        // The `PortPwrCtrlMask` byte is not needed.
        assert!(HubDescriptor::parse(&QEMU_USB_HUB_DESCRIPTOR[..9]).is_ok());

        let mut device = QEMU_USB_HUB_DESCRIPTOR;
        device[1] = 1;
        assert_eq!(HubDescriptor::parse(&device), not_that);
        let mut super_speed = QEMU_USB_HUB_DESCRIPTOR;
        super_speed[1] = SUPER_SPEED_HUB_DESCRIPTOR_TYPE;
        assert_eq!(
            HubDescriptor::parse(&super_speed),
            Err(HubError::SuperSpeedHub)
        );
        let mut none = QEMU_USB_HUB_DESCRIPTOR;
        none[2] = 0;
        assert_eq!(HubDescriptor::parse(&none), Err(HubError::NoPorts));
        // The seven header bytes alone are enough to read the type and the port count.
        assert_eq!(
            HubDescriptor::parse(&none[..HUB_DESCRIPTOR_HEADER_BYTES]),
            Err(HubError::NoPorts)
        );

        // Eight ports need 7 + 2 bytes; a `bDescLength` of 8 cannot hold them.
        let mut short_length = QEMU_USB_HUB_DESCRIPTOR;
        short_length[0] = 8;
        assert_eq!(HubDescriptor::parse(&short_length), not_that);
        let mut zero_length = QEMU_USB_HUB_DESCRIPTOR;
        zero_length[0] = 0;
        assert_eq!(HubDescriptor::parse(&zero_length), not_that);

        // Sixteen ports need 7 + 3 bytes: a `bDescLength` that says so, over a buffer of 9, is
        // truncated, not malformed.
        let sixteen = [10, 0x29, 16, 0, 0, 1, 0, 0, 0];
        assert_eq!(HubDescriptor::parse(&sixteen), truncated);
        assert_eq!(hub_of(16).status_change_bytes(), 3);
        assert_eq!(hub_of(255).status_change_bytes(), 32);
        assert_eq!(hub_of(7).status_change_bytes(), 1);
    }

    #[test]
    fn the_characteristics_fields_read_each_value() {
        let with = |characteristics: u16| {
            let [low, high] = characteristics.to_le_bytes();
            HubDescriptor::parse(&[9, 0x29, 4, low, high, 0, 0, 0, 0xff]).unwrap()
        };
        assert_eq!(with(0).power_switching(), PowerSwitching::Ganged);
        assert_eq!(with(1).power_switching(), PowerSwitching::Individual);
        assert_eq!(with(2).power_switching(), PowerSwitching::None);
        assert_eq!(with(3).power_switching(), PowerSwitching::None);
        assert!(with(0x4).is_compound_device());
        assert_eq!(
            with(0).over_current_protection(),
            OverCurrentProtection::Global
        );
        assert_eq!(
            with(0x08).over_current_protection(),
            OverCurrentProtection::Individual
        );
        assert_eq!(
            with(0x10).over_current_protection(),
            OverCurrentProtection::None
        );
        assert_eq!(
            with(0x18).over_current_protection(),
            OverCurrentProtection::None
        );
        for (bits, times) in [(0u16, 8u8), (1, 16), (2, 24), (3, 32)] {
            assert_eq!(
                with(bits << 5).transaction_translator_think_time_bit_times(),
                times
            );
        }
        assert!(with(0x80).has_port_indicators());
        let everything = with(0xffff);
        assert_eq!(everything.characteristics, 0xffff);
        assert_eq!(everything.transaction_translator_think_time_bit_times(), 32);
        let maximum = HubDescriptor::parse(&[9, 0x29, 4, 0, 0, 0xff, 0xff, 0, 0xff]).unwrap();
        assert_eq!(maximum.power_on_to_power_good_milliseconds(), 510);
        assert_eq!(maximum.controller_current_milliamperes, 0xff);
    }

    #[test]
    fn device_removable_reads_each_port_bit() {
        // Twelve ports; ports 1, 8 and 12 are not removable. Bit 0 is reserved and set, and the
        // bits past port 12 are set too: neither is read.
        let hub =
            HubDescriptor::parse(&[11, 0x29, 12, 0, 0, 1, 0, 0x03, 0xf1, 0xff, 0xff]).unwrap();
        for number in 1..=12 {
            let fixed = matches!(number, 1 | 8 | 12);
            assert_eq!(
                hub.is_device_removable(port(number)),
                Some(!fixed),
                "{number}"
            );
        }
        assert_eq!(hub.is_device_removable(port(13)), None);
        assert_eq!(hub.is_device_removable(port(255)), None);
        let widest = hub_of(255);
        assert_eq!(widest.is_device_removable(port(255)), Some(true));
    }

    #[test]
    fn the_bitmap_reader_names_each_set_bit_in_order() {
        let hub = HubDescriptor::parse(&QEMU_USB_HUB_DESCRIPTOR).unwrap();
        assert_eq!(hub.status_changes(&[0x00, 0x00]).unwrap().count(), 0);
        let all: Vec<StatusChange> = hub.status_changes(&[0xff, 0x01]).unwrap().collect();
        let mut expected = std::vec![StatusChange::Hub];
        expected.extend((1..=8).map(|number| StatusChange::Port(port(number))));
        assert_eq!(all, expected);
        // A tail past the bitmap is ignored, whatever it holds.
        assert_eq!(
            hub.status_changes(&[0x01, 0x01, 0xff])
                .unwrap()
                .collect::<Vec<_>>(),
            [StatusChange::Hub, StatusChange::Port(port(8))]
        );
        // Once spent, the iterator stays spent.
        let mut changes = hub.status_changes(&[0x02, 0x00]).unwrap();
        assert_eq!(changes.next(), Some(StatusChange::Port(port(1))));
        assert_eq!(changes.next(), None);
        assert_eq!(changes.next(), None);

        let widest = hub_of(255);
        let mut bitmap = [0u8; 32];
        bitmap[31] = 0x80;
        bitmap[16] = 0x01;
        assert_eq!(
            widest.status_changes(&bitmap).unwrap().collect::<Vec<_>>(),
            [StatusChange::Port(port(128)), StatusChange::Port(port(255))]
        );
    }

    #[test]
    fn the_bitmap_reader_refuses_short_bitmaps_and_ports_past_the_count() {
        let hub = HubDescriptor::parse(&QEMU_USB_HUB_DESCRIPTOR).unwrap();
        assert_eq!(
            hub.status_changes(&[0x08]).unwrap_err(),
            HubError::BitmapTruncated {
                received_bytes: 1,
                bitmap_bytes: 2
            }
        );
        assert_eq!(
            hub.status_changes(&[]).unwrap_err(),
            HubError::BitmapTruncated {
                received_bytes: 0,
                bitmap_bytes: 2
            }
        );
        for bit in 1..8 {
            assert_eq!(
                hub.status_changes(&[0x00, 1 << bit]).unwrap_err(),
                HubError::PortPastCount {
                    port: 8 + bit,
                    ports: 8
                }
            );
        }
        // The lowest bit past the count is the one named.
        assert_eq!(
            hub.status_changes(&[0x00, 0xfe]).unwrap_err(),
            HubError::PortPastCount { port: 9, ports: 8 }
        );
        // Seven ports fill one byte, so no bit names a port past the count.
        assert_eq!(hub_of(7).status_changes(&[0xff]).unwrap().count(), 8);
        for ports in 1..7u8 {
            let hub = hub_of(ports);
            assert!(hub.status_changes(&[((2u16 << ports) - 1) as u8]).is_ok());
            assert_eq!(
                hub.status_changes(&[1 << (ports + 1)]).unwrap_err(),
                HubError::PortPastCount {
                    port: ports + 1,
                    ports
                },
                "{ports}"
            );
        }
    }

    #[test]
    fn find_hub_refuses_a_configuration_without_one() {
        // QEMU's `usb-kbd`: a boot keyboard, no hub.
        let keyboard = [
            9, 2, 34, 0, 1, 1, 6, 0xa0, 50, // configuration
            9, 4, 0, 0, 1, 3, 1, 1, 0, // interface 0, HID boot keyboard
            9, 0x21, 0x11, 1, 0, 1, 0x22, 63, 0, // HID descriptor
            7, 5, 0x81, 3, 8, 0, 7, // endpoint 1 IN, interrupt
        ];
        assert_eq!(find_hub(&keyboard), Err(HubError::NoHub));

        let with_endpoint = |address: u8, attributes: u8, packet: u8| {
            let mut configuration = QEMU_USB_HUB_CONFIGURATION;
            configuration[20] = address;
            configuration[21] = attributes;
            configuration[22] = packet;
            find_hub(&configuration)
        };
        let none = Err(HubError::NoInterruptIn { interface: 0 });
        assert_eq!(with_endpoint(0x01, 3, 2), none); // OUT
        assert_eq!(with_endpoint(0x81, 2, 2), none); // bulk
        assert_eq!(with_endpoint(0x80, 3, 2), none); // endpoint 0
        assert_eq!(with_endpoint(0x81, 3, 0), none); // no room for a bitmap
        assert!(with_endpoint(0x82, 3, 1).is_ok());

        let mut alternate = QEMU_USB_HUB_CONFIGURATION;
        alternate[12] = 1;
        assert_eq!(find_hub(&alternate), Err(HubError::NoHub));
        let mut subclass = QEMU_USB_HUB_CONFIGURATION;
        subclass[15] = 1;
        assert_eq!(find_hub(&subclass), Err(HubError::NoHub));

        assert_eq!(
            find_hub(&QEMU_USB_HUB_CONFIGURATION[..8]),
            Err(HubError::Descriptor(DescriptorError::Truncated))
        );
        let mut malformed = QEMU_USB_HUB_CONFIGURATION;
        malformed[18] = 0;
        assert_eq!(
            find_hub(&malformed),
            Err(HubError::Descriptor(DescriptorError::Malformed {
                offset: 18
            }))
        );
    }

    #[test]
    fn find_hub_reads_a_high_speed_hub_with_one_translator() {
        // A high-speed hub (section 11.23.1): alternate setting 0 has protocol 1, alternate
        // setting 1 protocol 2, each with its own status change endpoint.
        let configuration = [
            9, 2, 41, 0, 1, 1, 0, 0xe0, 50, // configuration 1
            9, 4, 0, 0, 1, 9, 0, 1, 0, // interface 0, alternate 0: one translator
            7, 5, 0x81, 3, 1, 0, 12, // endpoint 1 IN, interrupt, 1 byte
            9, 4, 0, 1, 1, 9, 0, 2, 0, // interface 0, alternate 1: a translator per port
            7, 5, 0x81, 3, 1, 0, 12, // endpoint 1 IN, interrupt, 1 byte
        ];
        let hub = find_hub(&configuration).unwrap();
        assert_eq!(hub.protocol, PROTOCOL_SINGLE_TRANSACTION_TRANSLATOR);
        assert_eq!((hub.maximum_packet_bytes, hub.interval), (1, 12));
        assert_ne!(hub.protocol, PROTOCOL_MULTIPLE_TRANSACTION_TRANSLATORS);
    }

    #[test]
    fn the_refusals_name_their_fact() {
        let cases = [
            (
                HubError::Descriptor(DescriptorError::Truncated),
                DescriptorError::Truncated.to_string(),
            ),
            (
                HubError::SuperSpeedHub,
                "a USB 3 hub descriptor, which is not read here".to_string(),
            ),
            (
                HubError::NoPorts,
                "hub descriptor declares no ports".to_string(),
            ),
            (
                HubError::StatusTruncated,
                "status reply shorter than its four bytes".to_string(),
            ),
            (
                HubError::ReservedStatusBits {
                    status: 0x0020,
                    change: 0,
                },
                "status reply sets reserved bits: status 0x0020, change 0x0000".to_string(),
            ),
            (
                HubError::BitmapTruncated {
                    received_bytes: 1,
                    bitmap_bytes: 2,
                },
                "status change bitmap of 1 bytes is shorter than the 2 bytes its ports need"
                    .to_string(),
            ),
            (
                HubError::PortPastCount { port: 9, ports: 8 },
                "status change bitmap names port 9 of a hub with 8 ports".to_string(),
            ),
            (
                HubError::NoHub,
                "no hub interface in the configuration".to_string(),
            ),
            (
                HubError::NoInterruptIn { interface: 2 },
                "hub interface 2 has no interrupt in endpoint".to_string(),
            ),
        ];
        for (refusal, text) in cases {
            assert_eq!(refusal.to_string(), text);
            assert!(core::error::Error::source(&refusal).is_none());
        }
        assert_eq!(
            HubError::from(DescriptorError::NotThatDescriptor),
            HubError::Descriptor(DescriptorError::NotThatDescriptor)
        );
    }

    /// A stand-in hub port for the plan's tests: it answers each request as a USB 2.0 hub does,
    /// and counts what it was asked.
    struct FakePort {
        status: u16,
        change: u16,
        /// After a reset request, the status and change the port shows once the reset ends.
        after_reset: (u16, u16),
        /// How many status reads the reset lasts.
        reset_reads: u8,
        resets: u8,
        waited: u32,
        requests: u32,
    }

    impl FakePort {
        fn new(status: u16, change: u16) -> FakePort {
            FakePort {
                status,
                change,
                after_reset: (0x0103, 0x0010),
                reset_reads: 1,
                resets: 0,
                waited: 0,
                requests: 0,
            }
        }

        /// Drive `plan` to its end, answering as this port.
        fn run(&mut self, mut plan: PortConnection) -> Result<PortProgress, PortConnectionError> {
            for _ in 0..1000 {
                let mut reply = [0u8; 4];
                let bytes: &[u8] = match plan.next_action() {
                    PortAction::Wait { milliseconds } => {
                        self.waited += u32::from(milliseconds);
                        &[]
                    }
                    PortAction::Request(packet) => {
                        self.requests += 1;
                        assert_eq!(packet.index, u16::from(plan.port().get()));
                        match (packet.request, packet.value) {
                            (GET_STATUS, 0) => {
                                assert_eq!(packet.length, 4);
                                if self.resets > 0 && self.status & PORT_RESET != 0 {
                                    if self.reset_reads == 0 {
                                        (self.status, self.change) = self.after_reset;
                                    } else {
                                        self.reset_reads -= 1;
                                    }
                                }
                                reply[..2].copy_from_slice(&self.status.to_le_bytes());
                                reply[2..].copy_from_slice(&self.change.to_le_bytes());
                                &reply
                            }
                            (CLEAR_FEATURE, selector @ 16..=20) => {
                                let bit = 1 << (selector - 16);
                                assert!(self.change & bit != 0, "cleared a bit not set");
                                self.change &= !bit;
                                &[]
                            }
                            (SET_FEATURE, 4) => {
                                self.resets += 1;
                                self.status = (self.status | PORT_RESET) & !PORT_ENABLE;
                                &[]
                            }
                            other => panic!("unexpected request {other:?}"),
                        }
                    }
                };
                match plan.consume(bytes)? {
                    PortProgress::Continue(next) => plan = next,
                    ended => return Ok(ended),
                }
            }
            panic!("the plan did not end");
        }
    }

    const PORT_ENABLE: u16 = 1 << 1;
    const PORT_RESET: u16 = 1 << 4;

    #[test]
    fn power_on_sets_port_power_on_every_port_in_order() {
        let hub = HubDescriptor::parse(&[9, 0x29, 4, 0, 0, 50, 100, 0, 0xff]).unwrap();
        let requests: Vec<SetupPacket> = power_on_every_port(&hub).collect();
        assert_eq!(requests.len(), 4);
        for (n, request) in requests.iter().enumerate() {
            assert_eq!(
                *request,
                set_port_feature(port(n as u8 + 1), PortFeature::Power)
            );
        }
    }

    /// A full-speed keyboard plugged into a powered port: the connection change is cleared, the
    /// connection holds still for 100 ms, one reset, the reset change cleared, then the reset
    /// recovery.
    #[test]
    fn a_steady_connection_is_debounced_reset_and_enabled() {
        let mut hub = FakePort::new(0x0101, 0x0001);
        let ended = hub.run(PortConnection::new(port(3))).unwrap();
        assert_eq!(ended, PortProgress::Enabled { speed: Speed::Full });
        assert_eq!(hub.resets, 1);
        assert_eq!(hub.change, 0, "every change bit cleared");
        // Two reads one debounce interval apart, then the reset's polls and the recovery.
        assert_eq!(
            hub.waited,
            u32::from(CONNECTION_DEBOUNCE_MILLISECONDS)
                + 2 * u32::from(RESET_POLL_MILLISECONDS)
                + u32::from(RESET_RECOVERY_MILLISECONDS)
        );
    }

    /// A connection the hub saw change during the interval, though it reads the same at both
    /// ends, restarts the interval (USB 2.0 section 7.1.7.3): the plan waits a second interval
    /// before it resets.
    #[test]
    fn a_change_within_the_interval_restarts_it() {
        let mut plan = PortConnection::new(port(1));
        let mut reads = 0;
        let mut waited = 0u32;
        let ended = loop {
            let reply: &[u8] = match plan.next_action() {
                PortAction::Wait { milliseconds } => {
                    waited += u32::from(milliseconds);
                    &[]
                }
                PortAction::Request(packet) if packet.request == GET_STATUS => {
                    reads += 1;
                    // Connected and powered at every read; the second read also shows that the
                    // connection went away and came back since the first.
                    if reads == 2 {
                        &[0x01, 0x01, 0x01, 0]
                    } else {
                        &[0x01, 0x01, 0, 0]
                    }
                }
                PortAction::Request(packet) if packet.request == SET_FEATURE => break reads,
                PortAction::Request(_) => &[],
            };
            match plan.consume(reply).unwrap() {
                PortProgress::Continue(next) => plan = next,
                other => panic!("{other:?}"),
            }
        };
        assert_eq!(ended, 3, "the reset follows the third read, not the second");
        assert_eq!(waited, 2 * u32::from(CONNECTION_DEBOUNCE_MILLISECONDS));
    }

    /// The timings, written out so that a change to one is a change to this test as well:
    /// `TATTDB` (USB 2.0 section 7.1.7.3), ten debounce intervals, the ten 50 millisecond reads
    /// of OpenBSD's `usbd_reset_port`, the shortest `TDRST` (section 7.1.7.5) and OpenBSD's
    /// `USB_PORT_RESET_RECOVERY`.
    #[test]
    fn the_timings_are_those_their_sources_give() {
        assert_eq!(CONNECTION_DEBOUNCE_MILLISECONDS, 100);
        assert_eq!(DEBOUNCE_TIMEOUT_MILLISECONDS, 10 * 100);
        assert_eq!(RESET_TIMEOUT_MILLISECONDS, 10 * 50);
        assert_eq!(RESET_POLL_MILLISECONDS, 10);
        assert_eq!(RESET_RECOVERY_MILLISECONDS, 250);
    }

    #[test]
    fn the_speed_comes_from_the_status_after_the_reset() {
        for (status, speed) in [(0x0303, Speed::Low), (0x0503, Speed::High)] {
            let mut hub = FakePort::new(0x0101, 0x0001);
            hub.after_reset = (status, 0x0010);
            assert_eq!(
                hub.run(PortConnection::new(port(1))).unwrap(),
                PortProgress::Enabled { speed }
            );
        }
    }

    #[test]
    fn an_empty_port_is_debounced_and_never_reset() {
        let mut hub = FakePort::new(0x0100, 0);
        assert_eq!(
            hub.run(PortConnection::new(port(2))).unwrap(),
            PortProgress::Empty
        );
        assert_eq!(hub.resets, 0);
        assert_eq!(hub.waited, u32::from(CONNECTION_DEBOUNCE_MILLISECONDS));
    }

    #[test]
    fn an_unpowered_port_is_refused() {
        let mut hub = FakePort::new(0x0001, 0x0001);
        assert_eq!(
            hub.run(PortConnection::new(port(2))),
            Err(PortConnectionError::NotPowered)
        );
        assert_eq!(hub.resets, 0);
    }

    /// A reset that ends with the port disabled but without its change bit is waited on to the
    /// timeout, not taken as the end of the reset.
    #[test]
    fn a_reset_ending_without_its_change_bit_times_out() {
        let mut hub = FakePort::new(0x0101, 0x0001);
        hub.after_reset = (0x0101, 0);
        assert_eq!(
            hub.run(PortConnection::new(port(1))),
            Err(PortConnectionError::ResetTimedOut)
        );
        assert_eq!(hub.resets, 1);
    }

    /// A port that reads enabled before the hub sets `C_PORT_RESET` is still being reset: the plan
    /// waits for the bit, and gives up at the timeout if it never comes.
    #[test]
    fn an_enabled_port_without_its_reset_change_is_waited_on() {
        let mut hub = FakePort::new(0x0101, 0x0001);
        hub.after_reset = (0x0103, 0);
        assert_eq!(
            hub.run(PortConnection::new(port(1))),
            Err(PortConnectionError::ResetTimedOut)
        );
        assert_eq!(hub.resets, 1);
        assert_eq!(
            hub.waited,
            u32::from(CONNECTION_DEBOUNCE_MILLISECONDS) + u32::from(RESET_TIMEOUT_MILLISECONDS)
        );
    }

    /// Drive a plan from power-on against a port that is connected and powered until it is reset,
    /// then answers the status reads after reset `n` from `after_reset[n - 1]`, repeating the
    /// last reply. Returns how the plan ended, the number of resets and the total wait.
    fn scripted(
        after_reset: &[&[[u8; 4]]],
    ) -> (Result<PortProgress, PortConnectionError>, usize, u32) {
        let mut plan = PortConnection::new(port(1));
        let (mut resets, mut reads, mut waited) = (0usize, 0usize, 0u32);
        for _ in 0..1000 {
            let reply: [u8; 4];
            let bytes: &[u8] = match plan.next_action() {
                PortAction::Wait { milliseconds } => {
                    waited += u32::from(milliseconds);
                    &[]
                }
                PortAction::Request(packet) if packet.request == GET_STATUS => {
                    reply = match resets {
                        0 => [0x01, 0x01, 0, 0],
                        n => {
                            let replies = after_reset[n - 1];
                            reads += 1;
                            replies[(reads - 1).min(replies.len() - 1)]
                        }
                    };
                    &reply
                }
                PortAction::Request(packet) if packet.request == SET_FEATURE => {
                    resets += 1;
                    reads = 0;
                    &[]
                }
                PortAction::Request(_) => &[],
            };
            match plan.consume(bytes) {
                Ok(PortProgress::Continue(next)) => plan = next,
                ended => return (ended, resets, waited),
            }
        }
        panic!("the plan did not end");
    }

    /// An enabled port whose `C_PORT_RESET` arrives a few reads late is enabled once it arrives.
    #[test]
    fn a_reset_change_arriving_late_enables_the_port() {
        let enabled = [0x03, 0x01, 0, 0];
        let reset_ended = [0x03, 0x01, 0x10, 0];
        let (ended, resets, waited) = scripted(&[&[enabled, enabled, enabled, reset_ended]]);
        assert_eq!(ended, Ok(PortProgress::Enabled { speed: Speed::Full }));
        assert_eq!(resets, 1);
        assert_eq!(
            waited,
            u32::from(CONNECTION_DEBOUNCE_MILLISECONDS)
                + 4 * u32::from(RESET_POLL_MILLISECONDS)
                + u32::from(RESET_RECOVERY_MILLISECONDS)
        );
    }

    /// A connection change read during a reset starts the debounce again, whatever else the read
    /// shows: with the reset ended and the port enabled, or with the reset still running.
    #[test]
    fn a_connection_change_during_the_reset_wins_over_the_reset() {
        let enabled = [0x03, 0x01, 0x10, 0];
        for replug in [[0x03, 0x01, 0x11, 0], [0x11, 0x01, 0x01, 0]] {
            // After the replug read, the debounce reads see the reset over, then the second
            // reset ends normally.
            let (ended, resets, _) = scripted(&[&[replug, [0x01, 0x01, 0, 0]], &[enabled]]);
            assert_eq!(ended, Ok(PortProgress::Enabled { speed: Speed::Full }));
            assert_eq!(resets, 2, "{replug:?}");
        }
    }

    /// A device replugged while the hub resets its port is a new connection: the plan clears the
    /// change, debounces the connection again and resets the port a second time.
    #[test]
    fn a_device_replugged_during_the_reset_is_debounced_again() {
        let mut plan = PortConnection::new(port(1));
        let mut resets = 0;
        let mut reads_since_reset = 0;
        let mut waited = 0u32;
        let ended = loop {
            let reply: &[u8] = match plan.next_action() {
                PortAction::Wait { milliseconds } => {
                    waited += u32::from(milliseconds);
                    &[]
                }
                PortAction::Request(packet) if packet.request == GET_STATUS => {
                    reads_since_reset += 1;
                    match (resets, reads_since_reset) {
                        // Replugged during the first reset: connected, not enabled, changed.
                        (1, 1) => &[0x01, 0x01, 0x01, 0],
                        // The second reset ends with the port enabled.
                        (2, _) => &[0x03, 0x01, 0x10, 0],
                        _ => &[0x01, 0x01, 0, 0],
                    }
                }
                PortAction::Request(packet) if packet.request == SET_FEATURE => {
                    resets += 1;
                    reads_since_reset = 0;
                    &[]
                }
                PortAction::Request(_) => &[],
            };
            match plan.consume(reply).unwrap() {
                PortProgress::Continue(next) => plan = next,
                other => break other,
            }
        };
        assert_eq!(ended, PortProgress::Enabled { speed: Speed::Full });
        assert_eq!(resets, 2);
        assert_eq!(
            waited,
            2 * u32::from(CONNECTION_DEBOUNCE_MILLISECONDS)
                + 2 * u32::from(RESET_POLL_MILLISECONDS)
                + u32::from(RESET_RECOVERY_MILLISECONDS)
        );
    }

    /// A connection that changes on every read never holds still, and the plan gives up after its
    /// timeout without resetting.
    #[test]
    fn a_bouncing_connection_times_out_without_a_reset() {
        let mut plan = PortConnection::new(port(1));
        let mut waited = 0u32;
        let mut steps = 0;
        let ended = loop {
            steps += 1;
            assert!(steps < 1000, "the plan never ended");
            let reply: &[u8] = match plan.next_action() {
                PortAction::Wait { milliseconds } => {
                    waited += u32::from(milliseconds);
                    &[]
                }
                PortAction::Request(packet) if packet.request == GET_STATUS => {
                    &[0x01, 0x01, 0x01, 0]
                }
                PortAction::Request(packet) => {
                    assert_ne!(packet.request, SET_FEATURE, "never reset");
                    &[]
                }
            };
            match plan.consume(reply) {
                Ok(PortProgress::Continue(next)) => plan = next,
                other => break other,
            }
        };
        assert_eq!(ended, Err(PortConnectionError::ConnectionUnstable));
        assert_eq!(waited, u32::from(DEBOUNCE_TIMEOUT_MILLISECONDS));
    }

    #[test]
    fn a_reset_that_never_ends_times_out() {
        let mut hub = FakePort::new(0x0101, 0x0001);
        hub.reset_reads = u8::MAX;
        assert_eq!(
            hub.run(PortConnection::new(port(1))),
            Err(PortConnectionError::ResetTimedOut)
        );
        assert!(hub.waited >= u32::from(RESET_TIMEOUT_MILLISECONDS));
    }

    #[test]
    fn a_reset_that_ends_disabled_is_refused() {
        let mut hub = FakePort::new(0x0101, 0x0001);
        hub.after_reset = (0x0101, 0x0010);
        assert_eq!(
            hub.run(PortConnection::new(port(1))),
            Err(PortConnectionError::NotEnabled)
        );
    }

    #[test]
    fn a_device_unplugged_during_the_reset_leaves_the_port_empty() {
        let mut hub = FakePort::new(0x0101, 0x0001);
        hub.after_reset = (0x0100, 0x0011);
        assert_eq!(
            hub.run(PortConnection::new(port(1))).unwrap(),
            PortProgress::Empty
        );
        assert_eq!(hub.change, 0);
    }

    /// A change bit that is not a connection change is cleared, and the device keeps its port:
    /// no reset.
    #[test]
    fn a_change_without_a_connection_change_is_cleared_and_reported() {
        let mut hub = FakePort::new(0x0103, 0x0004 | 0x0008);
        let ended = hub.run(PortConnection::changed(port(5))).unwrap();
        assert!(matches!(ended, PortProgress::Unchanged(status)
            if status.has_changed(PortChange::Suspend) && status.has_changed(PortChange::OverCurrent)));
        assert_eq!((hub.change, hub.resets, hub.waited), (0, 0, 0));
    }

    #[test]
    fn a_connection_change_reported_by_the_bitmap_brings_the_port_up() {
        let mut hub = FakePort::new(0x0101, 0x0001);
        assert_eq!(
            hub.run(PortConnection::changed(port(5))).unwrap(),
            PortProgress::Enabled { speed: Speed::Full }
        );
        let mut gone = FakePort::new(0x0100, 0x0001 | 0x0002);
        assert_eq!(
            gone.run(PortConnection::changed(port(5))).unwrap(),
            PortProgress::Empty
        );
        assert_eq!(gone.change, 0);
    }

    #[test]
    fn a_refused_status_reply_ends_the_plan() {
        let plan = PortConnection::new(port(1));
        assert_eq!(
            plan.consume(&[1, 1]),
            Err(PortConnectionError::Status(HubError::StatusTruncated))
        );
        assert!(matches!(
            plan.consume(&[0x20, 0, 0, 0]),
            Err(PortConnectionError::Status(
                HubError::ReservedStatusBits { .. }
            ))
        ));
    }

    #[test]
    fn each_refusal_prints_one_line() {
        for refusal in [
            PortConnectionError::Status(HubError::StatusTruncated),
            PortConnectionError::NotPowered,
            PortConnectionError::ConnectionUnstable,
            PortConnectionError::ResetTimedOut,
            PortConnectionError::NotEnabled,
        ] {
            let line = refusal.to_string();
            assert!(!line.is_empty() && !line.contains('\n') && !line.ends_with('.'));
        }
        assert_eq!(
            PortConnectionError::from(HubError::NoPorts).to_string(),
            HubError::NoPorts.to_string()
        );
        assert_eq!(
            PortConnectionError::ConnectionUnstable.to_string(),
            "the connection did not hold still for 100 milliseconds in 1000 milliseconds"
        );
    }
}
