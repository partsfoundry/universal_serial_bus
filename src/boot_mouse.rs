//! **The boot mouse** (Human Interface Device (HID) class definition 1.11 sections 4 and 7.2 and
//! Appendix B.2).
//!
//! A boot mouse is an interface of class 3 (human interface device), subclass 1 (boot) and
//! protocol 2 (mouse). [`find_boot_mouse`] matches the interface on the chapter 9
//! [`ConfigurationWalk`], and [`BootReport`] reads what it sends. The two class requests a host
//! sends a boot mouse are the ones a boot keyboard takes, so this module does not build them again:
//! [`set_boot_protocol`] and [`set_idle_forever`] in [`boot_keyboard`](crate::boot_keyboard) build
//! them for any boot interface.
//!
//! A boot mouse report is at least three bytes (Appendix B.2): the buttons as a bitmap in byte 0,
//! then the X and Y displacements since the last report, each a signed byte. Bits 0, 1 and 2 of
//! byte 0 are buttons 1, 2 and 3; bits 3 to 7 and every byte after byte 2 are the device's own.
//! Most mice put a wheel in byte 3, and a mouse that has more than three buttons reports the
//! others in bits 3 and up, but the boot protocol promises neither, so [`BootReport`] reads the
//! three bytes the protocol promises and leaves the rest of the buffer to the caller. Unlike a
//! keyboard's report, which holds a state, a mouse report holds a motion: two reports in a row
//! that both say "five to the right" mean ten.
//!
//! [`set_boot_protocol`]: crate::boot_keyboard::set_boot_protocol
//! [`set_idle_forever`]: crate::boot_keyboard::set_idle_forever

use crate::boot_keyboard::{CLASS_HUMAN_INTERFACE_DEVICE, SUBCLASS_BOOT};
use crate::descriptor::{
    ConfigurationWalk, DescriptorError, InterfaceDescriptor, TransferType, WalkedDescriptor,
};
use crate::request::Direction;

/// The boot mouse protocol (HID 1.11 section 4.3).
pub const PROTOCOL_MOUSE: u8 = 2;

/// How many bytes a boot mouse report holds at least (HID 1.11 Appendix B.2): the buttons, X and
/// Y. A device may send more, and its endpoint must carry at least this many in one packet.
pub const MINIMUM_REPORT_BYTES: usize = 3;

/// Bit 0 of byte 0, button 1 (HID 1.11 Appendix B.2), the primary button: the left one on a mouse
/// held in the right hand.
pub const BUTTON_1: u8 = 0x01;
/// Bit 1 of byte 0, button 2 (HID 1.11 Appendix B.2), the secondary button: the right one on a
/// mouse held in the right hand.
pub const BUTTON_2: u8 = 0x02;
/// Bit 2 of byte 0, button 3 (HID 1.11 Appendix B.2), the tertiary button: the middle one, often
/// the wheel pressed down.
pub const BUTTON_3: u8 = 0x04;

/// **Why no boot mouse was found.** Each names the fact a person at the bench needs, because "the
/// mouse does not move" is the report a driver would otherwise produce for all of them.
///
/// A later release may add a refusal, or a field to one, so a `match` on it ends in a wildcard
/// arm and a pattern on a variant's fields ends in `..`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum BootMouseError {
    /// The configuration itself was refused, before a mouse endpoint was found.
    Descriptor(DescriptorError),
    /// The configuration has no interface of class 3, subclass 1, protocol 2 at alternate setting
    /// 0. The device is not a mouse, is one that does not offer the boot protocol (a tablet that
    /// reports absolute positions never does), or offers it only at another alternate setting,
    /// which `SET_CONFIGURATION` does not select.
    NoBootMouse,
    /// A boot mouse interface with no interrupt `IN` endpoint, which no conforming mouse sends.
    #[non_exhaustive]
    NoInterruptIn {
        /// The interface that had none.
        interface: u8,
    },
    /// The interrupt endpoint's packets are smaller than one three-byte boot report, so a report
    /// would arrive in pieces this driver does not reassemble.
    #[non_exhaustive]
    PacketTooSmall {
        /// What the endpoint descriptor declared.
        maximum_packet_bytes: u16,
    },
}

impl From<DescriptorError> for BootMouseError {
    /// The configuration's own refusal, as [`BootMouseError::Descriptor`].
    fn from(refusal: DescriptorError) -> BootMouseError {
        BootMouseError::Descriptor(refusal)
    }
}

/// One line in lower case with no closing period, naming the field a variant carries, so a caller
/// can print the refusal on its own or after its own context. A refused configuration prints as
/// its [`DescriptorError`] does.
impl core::fmt::Display for BootMouseError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Descriptor(refusal) => refusal.fmt(f),
            Self::NoBootMouse => f.write_str("no boot mouse interface in the configuration"),
            Self::NoInterruptIn { interface } => write!(
                f,
                "boot mouse interface {interface} has no interrupt in endpoint"
            ),
            Self::PacketTooSmall {
                maximum_packet_bytes,
            } => write!(
                f,
                "interrupt endpoint packets of {maximum_packet_bytes} bytes cannot hold a \
                 three-byte boot report"
            ),
        }
    }
}

/// A refused configuration prints as its own refusal, so `source` is `None` for every variant
/// and the message is not printed twice.
impl core::error::Error for BootMouseError {}

/// **A mouse that speaks the boot protocol, and where its reports arrive.** Everything the driver
/// needs to configure the device and the host controller's endpoint, and nothing else. Only
/// [`find_boot_mouse`] builds one, so every value describes an endpoint a device sent, and a later
/// release may add a field, so a pattern on it ends in `..`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct BootMouse {
    /// The `bConfigurationValue` to select with `SET_CONFIGURATION`.
    pub configuration: u8,
    /// The interface number, for the class requests `SET_PROTOCOL` and `SET_IDLE`.
    pub interface: u8,
    /// The interrupt `IN` endpoint's number and direction (`0x81` for endpoint 1 `IN`). The
    /// specification's reserved bits 6:4 of `bEndpointAddress` are cleared.
    pub endpoint: u8,
    /// The endpoint's packet size in bytes (`wMaxPacketSize` bits 10:0); at least 3, or the match
    /// refused it. A report may fill the whole packet, so this is also the buffer a driver reads
    /// each report into.
    pub maximum_packet_bytes: u16,
    /// `bInterval` as the device sent it. What it means depends on the speed, which is the host
    /// controller driver's business.
    pub interval: u8,
}

/// Whether `interface` is a boot mouse at alternate setting 0, the one `SET_CONFIGURATION`
/// selects.
fn is_boot_mouse(interface: &InterfaceDescriptor) -> bool {
    interface.alternate_setting == 0
        && interface.class == CLASS_HUMAN_INTERFACE_DEVICE
        && interface.subclass == SUBCLASS_BOOT
        && interface.protocol == PROTOCOL_MOUSE
}

/// **Find the boot mouse in a configuration**: the first endpoint, in the order the device sent
/// them, that is interrupt `IN`, numbered above 0, at least three bytes wide, and beneath an
/// interface of class 3, subclass 1, protocol 2 at alternate setting 0.
///
/// A boot mouse interface with no such endpoint, or only a narrower one, is passed over for a
/// later boot mouse interface that has one, and within one interface a narrow endpoint yields to a
/// wide one after it. An interface at another alternate setting is not read, since
/// `SET_CONFIGURATION` selects alternate setting 0. The walk is [`ConfigurationWalk`], which pairs
/// each endpoint with its interface. It answers at the first mouse endpoint, so a later defect is
/// never read.
///
/// # Errors
///
/// [`BootMouseError::Descriptor`] for what [`ConfigurationWalk`] refuses (`Truncated`,
/// `NotThatDescriptor`, `Incomplete`, or `Malformed` before a mouse endpoint). With none found:
/// [`BootMouseError::PacketTooSmall`] if one was too narrow, else [`BootMouseError::NoInterruptIn`]
/// if a boot mouse interface had no interrupt `IN` endpoint, else [`BootMouseError::NoBootMouse`].
///
/// # Examples
///
/// The configuration of QEMU's `usb-mouse`, as a Linux guest read it:
/// ```
/// use universal_serial_bus_host::boot_mouse::{BootMouseError, find_boot_mouse};
///
/// # fn main() -> Result<(), BootMouseError> {
/// let configuration = [
///     9, 2, 34, 0, 1, 1, 6, 0xa0, 50, // configuration 1, 34 bytes, one interface
///     9, 4, 0, 0, 1, 3, 1, 2, 0, // interface 0: HID, boot, mouse, one endpoint
///     9, 0x21, 1, 0, 0, 1, 0x22, 52, 0, // the HID descriptor, which the walk skips
///     7, 5, 0x81, 3, 4, 0, 7, // endpoint 1 `IN`, interrupt, 4 bytes
/// ];
/// let mouse = find_boot_mouse(&configuration)?;
/// assert_eq!((mouse.configuration, mouse.interface, mouse.endpoint), (1, 0, 0x81));
/// assert_eq!((mouse.maximum_packet_bytes, mouse.interval), (4, 7));
/// # Ok(())
/// # }
/// ```
pub fn find_boot_mouse(configuration: &[u8]) -> Result<BootMouse, BootMouseError> {
    let walk = ConfigurationWalk::new(configuration)?;
    let header = walk.header();

    // The interface currently being read, when it is a boot mouse: its number. `None` while the
    // walk is inside some other interface.
    let mut candidate: Option<u8> = None;
    // The last boot mouse interface that ended with no interrupt IN, for the refusal.
    let mut without_endpoint: Option<u8> = None;
    // An endpoint refused for its packet size, for the refusal, if nothing better turns up.
    let mut too_small: Option<u16> = None;

    for descriptor in walk {
        match descriptor? {
            WalkedDescriptor::Interface(interface) => {
                if let Some(number) = candidate {
                    without_endpoint = Some(number);
                }
                candidate = is_boot_mouse(&interface).then_some(interface.number);
            }
            // An interrupt `IN` endpoint, numbered above 0, of a boot mouse interface.
            WalkedDescriptor::Endpoint {
                interface_descriptor: interface,
                endpoint_descriptor: endpoint,
                ..
            } if is_boot_mouse(&interface)
                && endpoint.transfer_type() == TransferType::Interrupt
                && endpoint.direction() == Direction::DeviceToHost
                && endpoint.number() != 0 =>
            {
                if endpoint.maximum_packet_bytes < MINIMUM_REPORT_BYTES as u16 {
                    too_small = Some(endpoint.maximum_packet_bytes);
                } else {
                    return Ok(BootMouse {
                        configuration: header.value,
                        interface: interface.number,
                        endpoint: endpoint.number_and_direction,
                        maximum_packet_bytes: endpoint.maximum_packet_bytes,
                        interval: endpoint.interval,
                    });
                }
            }
            // Any other endpoint, the HID class descriptor, string and vendor descriptors,
            // interface associations, `SuperSpeed` companions: none of them changes which endpoint
            // the reports arrive on.
            _ => {}
        }
    }
    if let Some(maximum_packet_bytes) = too_small {
        return Err(BootMouseError::PacketTooSmall {
            maximum_packet_bytes,
        });
    }
    match candidate.or(without_endpoint) {
        Some(interface) => Err(BootMouseError::NoInterruptIn { interface }),
        None => Err(BootMouseError::NoBootMouse),
    }
}

/// **One boot mouse report**: the buttons held, and how far the mouse moved since the last report
/// (HID 1.11 Appendix B.2). Only [`BootReport::parse`] builds one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct BootReport {
    /// Byte 0.
    buttons: u8,
    /// Byte 1, as a signed byte.
    x_displacement: i8,
    /// Byte 2, as a signed byte.
    y_displacement: i8,
}

impl BootReport {
    /// Parse a report. `None` for fewer than [`MINIMUM_REPORT_BYTES`] bytes. A longer buffer is
    /// accepted and its tail, the device's own bytes, is not read: a caller that knows its
    /// device reads the wheel from byte 3 itself.
    ///
    /// # Errors
    ///
    /// `None` when `bytes` holds fewer than [`MINIMUM_REPORT_BYTES`] bytes.
    ///
    /// # Examples
    ///
    /// Two reports QEMU's `usb-mouse` sent a Linux guest: a move five to the right and three up,
    /// then the primary button pressed with no move.
    /// ```
    /// use universal_serial_bus_host::boot_mouse::{BUTTON_1, BootReport};
    ///
    /// # fn main() {
    /// #     assert!(example().is_some());
    /// # }
    /// # fn example() -> Option<()> {
    /// let moved = BootReport::parse(&[0x00, 0x05, 0xfd, 0x00])?;
    /// assert_eq!((moved.buttons(), moved.x_displacement(), moved.y_displacement()), (0, 5, -3));
    /// let pressed = BootReport::parse(&[0x01, 0x00, 0x00, 0x00])?;
    /// assert!(pressed.is_pressed(BUTTON_1));
    /// assert_eq!(BootReport::parse(&[0x01, 0x00]), None);
    /// # Some(())
    /// # }
    /// ```
    pub fn parse(bytes: &[u8]) -> Option<BootReport> {
        if bytes.len() < MINIMUM_REPORT_BYTES {
            return None;
        }
        Some(BootReport {
            buttons: bytes[0],
            x_displacement: i8::from_le_bytes([bytes[1]]),
            y_displacement: i8::from_le_bytes([bytes[2]]),
        })
    }

    /// Byte 0 as the device sent it: buttons 1, 2 and 3 in bits 0, 1 and 2 ([`BUTTON_1`],
    /// [`BUTTON_2`], [`BUTTON_3`]), and the device's own bits above them, which
    /// most mice with more buttons use for those.
    ///
    /// # Examples
    ///
    /// ```
    /// use universal_serial_bus_host::boot_mouse::BootReport;
    ///
    /// assert_eq!(BootReport::parse(&[0x0a, 0, 0]).map(|r| r.buttons()), Some(0x0a));
    /// ```
    pub fn buttons(&self) -> u8 {
        self.buttons
    }

    /// Whether every button `mask` names is held: [`BUTTON_1`], [`BUTTON_2`] and
    /// [`BUTTON_3`], alone or joined with `|`. An empty mask is always held.
    ///
    /// # Examples
    ///
    /// ```
    /// use universal_serial_bus_host::boot_mouse::{BUTTON_1, BUTTON_2, BootReport};
    ///
    /// let report = BootReport::parse(&[0x02, 0, 0]);
    /// assert_eq!(report.map(|r| r.is_pressed(BUTTON_2)), Some(true));
    /// assert_eq!(report.map(|r| r.is_pressed(BUTTON_1 | BUTTON_2)), Some(false));
    /// ```
    pub fn is_pressed(&self, mask: u8) -> bool {
        self.buttons & mask == mask
    }

    /// Byte 1: the move along X since the last report, positive to the right, from -127 to 127.
    /// The units are the device's own counts, not pixels. A value of -128 is outside the boot
    /// report's logical range, and a device that sends it is passed through unchanged.
    ///
    /// # Examples
    ///
    /// ```
    /// use universal_serial_bus_host::boot_mouse::BootReport;
    ///
    /// assert_eq!(BootReport::parse(&[0, 0x81, 0x7f]).map(|r| r.x_displacement()), Some(-127));
    /// ```
    pub fn x_displacement(&self) -> i8 {
        self.x_displacement
    }

    /// Byte 2: the move along Y since the last report, positive toward the user (down the
    /// screen), from -127 to 127, in the device's own counts.
    ///
    /// # Examples
    ///
    /// ```
    /// use universal_serial_bus_host::boot_mouse::BootReport;
    ///
    /// assert_eq!(BootReport::parse(&[0, 0x81, 0x7f]).map(|r| r.y_displacement()), Some(127));
    /// ```
    pub fn y_displacement(&self) -> i8 {
        self.y_displacement
    }
}

#[cfg(test)]
mod tests {
    extern crate std;
    use std::string::ToString;

    use super::*;
    use crate::boot_keyboard::{find_boot_keyboard, set_boot_protocol, set_idle_forever};
    use crate::descriptor::CONFIGURATION_HEADER_BYTES;

    /// QEMU's `usb-mouse` configuration, as a Linux guest read it from sysfs.
    const QEMU_USB_MOUSE: [u8; 34] = [
        9, 2, 34, 0, 1, 1, 6, 0xa0, 50, // configuration
        9, 4, 0, 0, 1, 3, 1, 2, 0, // interface 0, HID boot mouse
        9, 0x21, 1, 0, 0, 1, 0x22, 52, 0, // HID descriptor
        7, 5, 0x81, 3, 4, 0, 7, // endpoint 1 IN, interrupt, 4 bytes, bInterval 7
    ];

    /// QEMU's `usb-tablet` configuration: the same device, but subclass 0 and protocol 0,
    /// because a tablet reports absolute positions and has no boot report.
    const QEMU_USB_TABLET: [u8; 34] = [
        9, 2, 34, 0, 1, 1, 7, 0xa0, 50, //
        9, 4, 0, 0, 1, 3, 0, 0, 0, //
        9, 0x21, 1, 0, 0, 1, 0x22, 74, 0, //
        7, 5, 0x81, 3, 8, 0, 4, //
    ];

    /// The reports QEMU's `usb-mouse` sent a Linux guest, in order, as usbmon recorded them: a
    /// move, the primary button pressed and released, the wheel turned one notch, the secondary
    /// button pressed, a move of -127 and 127 with it held, and a move of -1.
    const QEMU_USB_MOUSE_REPORTS: [[u8; 4]; 8] = [
        [0x00, 0x05, 0xfd, 0x00],
        [0x01, 0x00, 0x00, 0x00],
        [0x00, 0x00, 0x00, 0x00],
        [0x00, 0x00, 0x00, 0xff],
        [0x00, 0x00, 0x00, 0x00],
        [0x02, 0x00, 0x00, 0x00],
        [0x02, 0x81, 0x7f, 0x00],
        [0x02, 0xff, 0x00, 0x00],
    ];

    #[test]
    fn qemus_mouse_is_found() {
        assert_eq!(
            find_boot_mouse(&QEMU_USB_MOUSE),
            Ok(BootMouse {
                configuration: 1,
                interface: 0,
                endpoint: 0x81,
                maximum_packet_bytes: 4,
                interval: 7,
            })
        );
        // And it is not a keyboard, nor a keyboard a mouse.
        assert!(find_boot_keyboard(&QEMU_USB_MOUSE).is_err());
    }

    /// The requests a host sends QEMU's mouse are the boot keyboard's builders, addressed to the
    /// mouse's interface: the `SET_IDLE` packet is the one the Linux guest sent.
    #[test]
    fn the_class_requests_come_from_the_keyboard_module() {
        let mouse = find_boot_mouse(&QEMU_USB_MOUSE).unwrap();
        assert_eq!(
            set_idle_forever(mouse.interface).to_le_bytes(),
            [0x21, 0x0a, 0, 0, 0, 0, 0, 0]
        );
        assert_eq!(
            set_boot_protocol(mouse.interface).to_le_bytes(),
            [0x21, 0x0b, 0, 0, 0, 0, 0, 0]
        );
    }

    #[test]
    fn qemus_tablet_is_not_a_boot_mouse() {
        assert_eq!(
            find_boot_mouse(&QEMU_USB_TABLET),
            Err(BootMouseError::NoBootMouse)
        );
    }

    #[test]
    fn the_refusals_name_their_fact() {
        assert_eq!(
            BootMouseError::from(DescriptorError::Truncated).to_string(),
            DescriptorError::Truncated.to_string()
        );
        assert_eq!(
            BootMouseError::NoBootMouse.to_string(),
            "no boot mouse interface in the configuration"
        );
        assert_eq!(
            BootMouseError::NoInterruptIn { interface: 2 }.to_string(),
            "boot mouse interface 2 has no interrupt in endpoint"
        );
        assert_eq!(
            BootMouseError::PacketTooSmall {
                maximum_packet_bytes: 2
            }
            .to_string(),
            "interrupt endpoint packets of 2 bytes cannot hold a three-byte boot report"
        );
    }

    /// A keyboard and a mouse in one device, the shape of a wireless receiver: the mouse is the
    /// second interface, and the keyboard's endpoint, wide enough for a mouse report, is passed
    /// over because its interface says keyboard.
    #[test]
    fn a_mouse_behind_a_keyboard_is_found() {
        let configuration = [
            9, 2, 41, 0, 2, 1, 0, 0xa0, 50, //
            9, 4, 0, 0, 1, 3, 1, 1, 0, // interface 0: boot keyboard
            7, 5, 0x81, 3, 8, 0, 10, //
            9, 4, 1, 0, 1, 3, 1, 2, 0, // interface 1: boot mouse
            7, 5, 0x82, 3, 4, 0, 10, //
        ];
        let m = find_boot_mouse(&configuration).unwrap();
        assert_eq!((m.interface, m.endpoint), (1, 0x82));
    }

    /// Each of class, subclass, protocol and alternate setting has to match. Each configuration
    /// below differs from a boot mouse in one of them, and only the last interface is the mouse.
    #[test]
    fn every_field_of_the_interface_must_match() {
        for (offset, wrong) in [(12, 1), (14, 0xff), (15, 0), (16, 1)] {
            let mut configuration = [
                9, 2, 41, 0, 2, 1, 0, 0xa0, 50, //
                9, 4, 0, 0, 1, 3, 1, 2, 0, // interface 0, made wrong below
                7, 5, 0x81, 3, 4, 0, 10, //
                9, 4, 1, 0, 1, 3, 1, 2, 0, // interface 1: boot mouse
                7, 5, 0x82, 3, 4, 0, 10, //
            ];
            configuration[offset] = wrong;
            let m = find_boot_mouse(&configuration).unwrap();
            assert_eq!((m.interface, m.endpoint), (1, 0x82), "offset {offset}");
        }
    }

    /// An endpoint in the direction `OUT`, a bulk one, and one numbered 0 under a mouse interface
    /// are not where reports arrive.
    #[test]
    fn only_an_interrupt_in_endpoint_numbered_above_zero_counts() {
        let configuration = [
            9, 2, 39, 0, 1, 1, 0, 0xa0, 50, //
            9, 4, 0, 0, 3, 3, 1, 2, 0, //
            7, 5, 0x01, 3, 4, 0, 10, // interrupt OUT
            7, 5, 0x82, 2, 4, 0, 10, // bulk IN
            7, 5, 0x80, 3, 4, 0, 10, // interrupt IN, but number 0
        ];
        assert_eq!(
            find_boot_mouse(&configuration),
            Err(BootMouseError::NoInterruptIn { interface: 0 })
        );
    }

    /// A mouse interface that ends with no endpoint is named in the refusal even when another
    /// interface follows it.
    #[test]
    fn a_mouse_interface_with_no_endpoint_is_named_after_the_walk_leaves_it() {
        let configuration = [
            9, 2, 34, 0, 2, 1, 0, 0xa0, 50, //
            9, 4, 3, 0, 0, 3, 1, 2, 0, // interface 3: boot mouse, no endpoint
            9, 4, 4, 0, 1, 8, 6, 0x50, 0, // interface 4: mass storage
            7, 5, 0x81, 2, 0, 2, 0, //
        ];
        assert_eq!(
            find_boot_mouse(&configuration),
            Err(BootMouseError::NoInterruptIn { interface: 3 })
        );
    }

    /// Three bytes is wide enough and two is not; a narrow endpoint yields to a wide one after it.
    #[test]
    fn the_packet_must_hold_three_bytes() {
        let mut configuration = QEMU_USB_MOUSE;
        configuration[31] = 3;
        assert_eq!(
            find_boot_mouse(&configuration).map(|m| m.maximum_packet_bytes),
            Ok(3)
        );
        configuration[31] = 2;
        assert_eq!(
            find_boot_mouse(&configuration),
            Err(BootMouseError::PacketTooSmall {
                maximum_packet_bytes: 2
            })
        );
        let configuration = [
            9, 2, 32, 0, 1, 1, 0, 0xa0, 50, //
            9, 4, 0, 0, 2, 3, 1, 2, 0, //
            7, 5, 0x81, 3, 2, 0, 10, // too narrow
            7, 5, 0x82, 3, 8, 0, 10, // wide enough
        ];
        assert_eq!(
            find_boot_mouse(&configuration).map(|m| m.endpoint),
            Ok(0x82)
        );
    }

    /// A refused configuration is the walk's refusal, at every length the read could be cut to.
    #[test]
    fn a_refused_configuration_is_the_walks_refusal() {
        for len in CONFIGURATION_HEADER_BYTES..QEMU_USB_MOUSE.len() {
            assert_eq!(
                find_boot_mouse(&QEMU_USB_MOUSE[..len]),
                Err(BootMouseError::Descriptor(DescriptorError::Incomplete {
                    received_bytes: len as u16,
                    total_length: 34,
                }))
            );
        }
        let mut configuration = QEMU_USB_MOUSE;
        configuration[9] = 0;
        assert_eq!(
            find_boot_mouse(&configuration),
            Err(BootMouseError::Descriptor(DescriptorError::Malformed {
                offset: 9
            }))
        );
    }

    /// Every report QEMU's mouse sent reads as what was done to it.
    #[test]
    fn qemus_reports_read_as_what_was_done() {
        let read: std::vec::Vec<(u8, i8, i8)> = QEMU_USB_MOUSE_REPORTS
            .iter()
            .map(|bytes| BootReport::parse(bytes).unwrap())
            .map(|r| (r.buttons(), r.x_displacement(), r.y_displacement()))
            .collect();
        assert_eq!(
            read,
            [
                (0, 5, -3),
                (BUTTON_1, 0, 0),
                (0, 0, 0),
                (0, 0, 0), // the wheel is byte 3, the device's own
                (0, 0, 0),
                (BUTTON_2, 0, 0),
                (BUTTON_2, -127, 127),
                (BUTTON_2, -1, 0),
            ]
        );
    }

    #[test]
    fn a_report_is_three_bytes_or_more() {
        assert_eq!(BootReport::parse(&[]), None);
        assert_eq!(BootReport::parse(&[1, 2]), None);
        assert_eq!(
            BootReport::parse(&[1, 2, 3]).map(|r| (
                r.buttons(),
                r.x_displacement(),
                r.y_displacement()
            )),
            Some((1, 2, 3))
        );
        assert_eq!(
            BootReport::parse(&[0x07, 0x80, 0xff, 0x01, 0x02])
                .map(|r| (r.x_displacement(), r.y_displacement())),
            Some((-128, -1))
        );
    }

    #[test]
    fn a_button_is_pressed_only_when_every_bit_of_its_mask_is_set() {
        let report = BootReport::parse(&[BUTTON_1 | BUTTON_3, 0, 0]).unwrap();
        assert!(report.is_pressed(BUTTON_1));
        assert!(report.is_pressed(BUTTON_3));
        assert!(report.is_pressed(BUTTON_1 | BUTTON_3));
        assert!(!report.is_pressed(BUTTON_2));
        assert!(!report.is_pressed(BUTTON_1 | BUTTON_2));
        assert!(report.is_pressed(0));
        assert_eq!((BUTTON_1, BUTTON_2, BUTTON_3), (1, 2, 4));
    }
}

#[cfg(kani)]
mod verification {
    use super::{BootReport, MINIMUM_REPORT_BYTES, find_boot_mouse};

    /// Falsification: replayable `falsifications/boot_mouse.verification.the_boot_mouse_match_is_total_and_accepts_only_an_interrupt_in.patch`
    /// **The boot mouse match never panics, and anything it accepts is a real interrupt `IN`
    /// endpoint wide enough for a boot report**, for every configuration of up to 25 bytes the
    /// solver can choose. 25 bytes is the shortest configuration that holds an endpoint after an
    /// interface (a 9-byte header, a 9-byte interface and a 7-byte endpoint), so the assertions
    /// are reached; the unwind bound of 11 is the boot keyboard harness's, for the same reason.
    #[kani::proof]
    #[kani::unwind(11)]
    fn the_boot_mouse_match_is_total_and_accepts_only_an_interrupt_in() {
        let bytes: [u8; 25] = kani::any();
        let len: usize = kani::any();
        kani::assume(len <= bytes.len());
        let found = find_boot_mouse(&bytes[..len]);
        if let Ok(m) = found {
            assert!(m.endpoint & 0x80 != 0, "an IN endpoint");
            assert!(m.endpoint & 0x0f != 0, "never endpoint zero");
            assert!(
                usize::from(m.maximum_packet_bytes) >= MINIMUM_REPORT_BYTES,
                "a whole boot report fits one packet"
            );
        }
        // Not vacuous: some 25-byte configuration is accepted.
        kani::cover!(found.is_ok());
    }

    /// Falsification: replayable `falsifications/boot_mouse.verification.the_mouse_report_parser_is_total_and_reads_the_first_three_bytes.patch`
    /// **The report parser never panics, accepts exactly the buffers of three bytes or more, and
    /// reads bytes 0, 1 and 2 as they are**, for every buffer of up to 8 bytes, the widest report
    /// a low-speed interrupt endpoint carries.
    #[kani::proof]
    fn the_mouse_report_parser_is_total_and_reads_the_first_three_bytes() {
        let bytes: [u8; 8] = kani::any();
        let len: usize = kani::any();
        kani::assume(len <= bytes.len());
        let parsed = BootReport::parse(&bytes[..len]);
        assert!(
            parsed.is_some() == (len >= MINIMUM_REPORT_BYTES),
            "exactly three or more"
        );
        if let Some(report) = parsed {
            assert!(report.buttons() == bytes[0], "byte 0 is the buttons");
            assert!(
                report.x_displacement().to_le_bytes() == [bytes[1]],
                "byte 1 is X"
            );
            assert!(
                report.y_displacement().to_le_bytes() == [bytes[2]],
                "byte 2 is Y"
            );
        }
    }
}
