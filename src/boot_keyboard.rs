//! **The boot keyboard, the first device class module** (Human Interface Device (HID) class
//! definition 1.11 sections 4 and 7.2 and Appendix B.1, HID Usage Tables 1.5 section 10).
//!
//! A boot keyboard is an interface of class 3 (human interface device), subclass 1 (boot) and
//! protocol 1 (keyboard). This module holds everything that is about that class and not about USB
//! chapter 9: [`find_boot_keyboard`] matches the interface on the chapter 9
//! [`ConfigurationWalk`], [`set_boot_protocol`] and [`set_idle_forever`] build the two class
//! requests a host sends it at the start, [`set_lights`] and [`Lights`] build the request that sets
//! its lights and the report that request carries, and [`BootReport`] and [`changes`] read what it
//! sends back.
//!
//! A boot keyboard does not send key events. It sends its **state**: eight bytes, the modifier
//! keys as a bitmap in byte 0, a reserved byte, then up to six usage ids for the other keys held
//! down, in no promised order. So a keystroke is a *difference* between two reports, and
//! [`changes`] computes it, as HID usages (the modifiers as 0xe0 to 0xe7). A caller that wants the
//! evdev numbering, so that a keymap which already turns evdev codes (a virtio keyboard's, say)
//! into terminal bytes does the rest, maps each usage through [`evdev_code`].
//!
//! # Where the table comes from
//!
//! [`evdev_code`]'s table, modifier rows included, comes from two public documents, and every row
//! carries both in its comment:
//!
//! - The usage id and its name come from the USB-IF *HID Usage Tables for USB*, version 1.5
//!   (`hut1_5.pdf`, dated 2024-01-08), section 10, the Keyboard/Keypad page. A row's comment
//!   gives the usage name without the page's `Keyboard` prefix.
//! - Each number is the value of the `KEY_*` name that matches that usage name, read from
//!   FreeBSD's `sys/dev/evdev/input-event-codes.h` at
//!   `freebsd/freebsd-src@f5f924ebd30937ca3935e2ed65c434a75f05b5ef` (BSD-2-Clause). That header
//!   is an Application Binary Interface (ABI): its numbers are the interface itself, the same
//!   numbers every evdev system uses, and the crate takes the numbers and the names, no text.
//!
//! [`evdev_code`] states the matches the Usage Tables settle, the six things the sources leave
//! open and how this crate chose them, and the four rows where Linux's own table differs.
//!
//! # Cross-check
//!
//! A test, `the_table_matches_its_linux_cross_check`, records a comparison with Linux's
//! `hid_keyboard[]` and fails when the table changes, so a changed row reruns it. The test's
//! comment gives the revision and the result. The crate copies no Linux driver text.

use crate::descriptor::{
    ConfigurationWalk, DescriptorError, InterfaceDescriptor, TransferType, WalkedDescriptor,
};
use crate::request::{Direction, Recipient, RequestKind, RequestType, SetupPacket};

/// The human interface device interface class (HID 1.11 section 4.1).
#[doc(alias = "HID")]
pub const CLASS_HUMAN_INTERFACE_DEVICE: u8 = 3;
/// The boot interface subclass (HID 1.11 section 4.2): the device promises the fixed boot report.
pub const SUBCLASS_BOOT: u8 = 1;
/// The boot keyboard protocol (HID 1.11 section 4.3).
pub const PROTOCOL_KEYBOARD: u8 = 1;

/// The class request `SET_REPORT` (HID 1.11 section 7.2.2).
pub const SET_REPORT: u8 = 0x09;
/// The class request `SET_IDLE` (HID 1.11 section 7.2.4).
pub const SET_IDLE: u8 = 0x0a;
/// The class request `SET_PROTOCOL` (HID 1.11 section 7.2.6).
pub const SET_PROTOCOL: u8 = 0x0b;
/// `SET_PROTOCOL`'s value for the boot protocol (report protocol is 1).
pub const BOOT_PROTOCOL: u16 = 0;

/// **Why no boot keyboard was found.** Each names the fact a person at the bench needs, because "the
/// keyboard does not work" is the report a driver would otherwise produce for all of them.
///
/// A later release may add a refusal, or a field to one, so a `match` on it ends in a wildcard
/// arm and a pattern on a variant's fields ends in `..`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum BootKeyboardError {
    /// The configuration itself was refused, before a keyboard endpoint was found.
    Descriptor(DescriptorError),
    /// The configuration has no interface of class 3, subclass 1, protocol 1 at alternate setting
    /// 0. The device is not a keyboard, is one that does not offer the boot protocol, or offers it
    /// only at another alternate setting, which `SET_CONFIGURATION` does not select.
    NoBootKeyboard,
    /// A boot keyboard interface with no interrupt `IN` endpoint, which no conforming keyboard sends.
    #[non_exhaustive]
    NoInterruptIn {
        /// The interface that had none.
        interface: u8,
    },
    /// The interrupt endpoint's packets are smaller than one eight-byte boot report, so a report
    /// would arrive in pieces this driver does not reassemble.
    #[non_exhaustive]
    PacketTooSmall {
        /// What the endpoint descriptor declared.
        maximum_packet_bytes: u16,
    },
}

impl From<DescriptorError> for BootKeyboardError {
    /// The configuration's own refusal, as [`BootKeyboardError::Descriptor`].
    fn from(refusal: DescriptorError) -> BootKeyboardError {
        BootKeyboardError::Descriptor(refusal)
    }
}

/// One line in lower case with no closing period, naming the field a variant carries, so a caller
/// can print the refusal on its own or after its own context. A refused configuration prints as
/// its [`DescriptorError`] does.
impl core::fmt::Display for BootKeyboardError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Descriptor(refusal) => refusal.fmt(f),
            Self::NoBootKeyboard => f.write_str("no boot keyboard interface in the configuration"),
            Self::NoInterruptIn { interface } => write!(
                f,
                "boot keyboard interface {interface} has no interrupt in endpoint"
            ),
            Self::PacketTooSmall {
                maximum_packet_bytes,
            } => write!(
                f,
                "interrupt endpoint packets of {maximum_packet_bytes} bytes cannot hold an \
                 eight-byte boot report"
            ),
        }
    }
}

/// A refused configuration prints as its own refusal, so `source` is `None` for every variant
/// and the message is not printed twice.
impl core::error::Error for BootKeyboardError {}

/// **A keyboard that speaks the boot protocol, and where its reports arrive.** Everything the
/// driver needs to configure the device and the host controller's endpoint, and nothing else.
/// Only [`find_boot_keyboard`] builds one, so every value describes an endpoint a device sent, and
/// a later release may add a field, so a pattern on it ends in `..`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct BootKeyboard {
    /// The `bConfigurationValue` to select with `SET_CONFIGURATION`.
    pub configuration: u8,
    /// The interface number, for the class requests `SET_PROTOCOL` and `SET_IDLE`.
    pub interface: u8,
    /// The interrupt `IN` endpoint's number and direction (`0x81` for endpoint 1 `IN`). The
    /// specification's reserved bits 6:4 of `bEndpointAddress` are cleared.
    pub endpoint: u8,
    /// The endpoint's packet size in bytes (`wMaxPacketSize` bits 10:0); at least 8, or the walk
    /// refused it.
    pub maximum_packet_bytes: u16,
    /// `bInterval` as the device sent it. What it means depends on the speed, which is the host
    /// controller driver's business.
    pub interval: u8,
}

/// Whether `interface` is a boot keyboard at alternate setting 0, the one `SET_CONFIGURATION`
/// selects.
fn is_boot_keyboard(interface: &InterfaceDescriptor) -> bool {
    interface.alternate_setting == 0
        && interface.class == CLASS_HUMAN_INTERFACE_DEVICE
        && interface.subclass == SUBCLASS_BOOT
        && interface.protocol == PROTOCOL_KEYBOARD
}

/// **Find the boot keyboard in a configuration**: the first endpoint, in the order the device sent
/// them, that is interrupt `IN`, numbered above 0, at least eight bytes wide, and beneath an
/// interface of class 3, subclass 1, protocol 1 at alternate setting 0.
///
/// A boot keyboard interface with no such endpoint, or only a narrower one, is passed over for a
/// later boot keyboard interface that has one, and within one interface a narrow endpoint yields
/// to a wide one after it. An interface at another alternate setting is not read, since
/// `SET_CONFIGURATION` selects alternate setting 0. The walk is [`ConfigurationWalk`], which
/// pairs each endpoint with its interface. It answers at the first keyboard endpoint, so a later
/// defect, common in cheap devices, is never read.
///
/// # Errors
///
/// [`BootKeyboardError::Descriptor`] for what [`ConfigurationWalk`] refuses (`Truncated`,
/// `NotThatDescriptor`, `Incomplete`, or `Malformed` before a keyboard endpoint). With none found:
/// [`BootKeyboardError::PacketTooSmall`] if one was too narrow, else
/// [`BootKeyboardError::NoInterruptIn`] if a boot keyboard interface had no interrupt `IN`
/// endpoint, else [`BootKeyboardError::NoBootKeyboard`].
///
/// # Examples
///
/// A boot keyboard's configuration as QEMU's `usb-kbd` reports it, trimmed to what matters:
/// ```
/// use universal_serial_bus_host::boot_keyboard::{BootKeyboardError, find_boot_keyboard};
///
/// # fn main() -> Result<(), BootKeyboardError> {
/// let configuration = [
///     9, 2, 34, 0, 1, 1, 0, 0xa0, 50, // configuration 1, 34 bytes, one interface
///     9, 4, 0, 0, 1, 3, 1, 1, 0, // interface 0: HID, boot, keyboard, one endpoint
///     9, 0x21, 0x11, 1, 0, 1, 0x22, 63, 0, // the HID descriptor, which the walk skips
///     7, 5, 0x81, 3, 8, 0, 10, // endpoint 1 `IN`, interrupt, 8 bytes, every 10 frames
/// ];
/// let keyboard = find_boot_keyboard(&configuration)?;
/// assert_eq!((keyboard.configuration, keyboard.interface, keyboard.endpoint), (1, 0, 0x81));
/// assert_eq!((keyboard.maximum_packet_bytes, keyboard.interval), (8, 10));
/// # Ok(())
/// # }
/// ```
pub fn find_boot_keyboard(configuration: &[u8]) -> Result<BootKeyboard, BootKeyboardError> {
    let walk = ConfigurationWalk::new(configuration)?;
    let header = walk.header();

    // The interface currently being read, when it is a boot keyboard: its number. `None` while
    // the walk is inside some other interface.
    let mut candidate: Option<u8> = None;
    // The last boot keyboard interface that ended with no interrupt IN, for the refusal.
    let mut without_endpoint: Option<u8> = None;
    // An endpoint refused for its packet size, for the refusal, if nothing better turns up.
    let mut too_small: Option<u16> = None;

    for descriptor in walk {
        match descriptor? {
            WalkedDescriptor::Interface(interface) => {
                if let Some(number) = candidate {
                    without_endpoint = Some(number);
                }
                candidate = is_boot_keyboard(&interface).then_some(interface.number);
            }
            // An interrupt `IN` endpoint, numbered above 0, of a boot keyboard interface.
            WalkedDescriptor::Endpoint {
                interface_descriptor: interface,
                endpoint_descriptor: endpoint,
                ..
            } if is_boot_keyboard(&interface)
                && endpoint.transfer_type() == TransferType::Interrupt
                && endpoint.direction() == Direction::DeviceToHost
                && endpoint.number() != 0 =>
            {
                if endpoint.maximum_packet_bytes < REPORT_BYTES as u16 {
                    too_small = Some(endpoint.maximum_packet_bytes);
                } else {
                    return Ok(BootKeyboard {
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
        return Err(BootKeyboardError::PacketTooSmall {
            maximum_packet_bytes,
        });
    }
    match candidate.or(without_endpoint) {
        Some(interface) => Err(BootKeyboardError::NoInterruptIn { interface }),
        None => Err(BootKeyboardError::NoBootKeyboard),
    }
}

/// The `bmRequestType` of every class request here: host to device, class, to an interface.
const TO_INTERFACE: RequestType = RequestType::new(
    Direction::HostToDevice,
    RequestKind::Class,
    Recipient::Interface,
);

/// **`SET_PROTOCOL` to the boot protocol, on `interface`.** HID 1.11 section 7.2.6 says a host
/// should send it rather than assume the protocol, because every device starts in report
/// protocol. Some keyboards stall it and send boot reports anyway, so a host may go on after a
/// stall here; whether it does is the host's choice, and this crate only builds the packet.
///
/// # Examples
///
/// ```
/// use universal_serial_bus_host::boot_keyboard::set_boot_protocol;
///
/// assert_eq!(set_boot_protocol(0).to_le_bytes(), [0x21, 0x0b, 0, 0, 0, 0, 0, 0]);
/// ```
pub const fn set_boot_protocol(interface: u8) -> SetupPacket {
    SetupPacket {
        request_type: TO_INTERFACE,
        request: SET_PROTOCOL,
        value: BOOT_PROTOCOL,
        index: interface as u16,
        length: 0,
    }
}

/// **`SET_IDLE` with a duration of zero on `interface`**, for every report (report id 0): the
/// device reports only when something changes. HID 1.11 section 7.2.4 calls a duration of zero
/// indefinite, and recommends that a keyboard start at 500 milliseconds, so a device left at
/// its default resends its unchanged report every 500 milliseconds while a key is held. A host
/// that times key repeat itself (Appendix F.4) gains nothing from those reports: [`changes`]
/// finds no change in them. This request stops them.
///
/// # Examples
///
/// ```
/// use universal_serial_bus_host::boot_keyboard::set_idle_forever;
///
/// assert_eq!(set_idle_forever(1).to_le_bytes(), [0x21, 0x0a, 0, 0, 1, 0, 0, 0]);
/// ```
pub const fn set_idle_forever(interface: u8) -> SetupPacket {
    SetupPacket {
        request_type: TO_INTERFACE,
        request: SET_IDLE,
        value: 0,
        index: interface as u16,
        length: 0,
    }
}

/// The report type of an output report, the high byte of `SET_REPORT`'s `wValue` (HID 1.11 section
/// 7.2.1, which section 7.2.2 refers to).
const OUTPUT_REPORT: u16 = 2;

/// How many bytes the boot keyboard's output report holds (HID 1.11 Appendix B.1).
pub const LIGHTS_BYTES: usize = 1;

/// **Which of a boot keyboard's five lights are lit**: its output report (HID 1.11 Appendix B.1).
/// Each field is `true` to light one. [`Lights::default`] lights none. A report sets all five at
/// once, so a caller keeps the state of each and sends the whole.
///
/// The crate keeps no lock state: which locks are on is the caller's, and so is what they do to a
/// key.
///
/// # Examples
///
/// ```
/// use universal_serial_bus_host::boot_keyboard::Lights;
///
/// let lights = Lights { caps_lock: true, ..Lights::default() };
/// assert_eq!(lights.to_le_bytes(), [0x02]);
/// assert_eq!(Lights::default().to_le_bytes(), [0x00]);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[doc(alias = "LED")]
pub struct Lights {
    /// **Num Lock** (`num_lock`, a light, usage 0x01, HID Usage Tables 1.5 section 11): bit 0.
    #[doc(alias = "number_lock")]
    pub num_lock: bool,
    /// **Caps Lock** (`caps_lock`, a light, usage 0x02, HID Usage Tables 1.5 section 11): bit 1.
    #[doc(alias = "capitals_lock")]
    pub caps_lock: bool,
    /// Scroll Lock, bit 2.
    pub scroll_lock: bool,
    /// Compose, bit 3.
    pub compose: bool,
    /// Kana, bit 4.
    pub kana: bool,
}

impl Lights {
    /// The data stage of [`set_lights`]: one bit per light, and the three bits Appendix B.1 leaves
    /// constant, zero.
    ///
    /// # Examples
    ///
    /// ```
    /// use universal_serial_bus_host::boot_keyboard::Lights;
    ///
    /// let lights = Lights { num_lock: true, kana: true, ..Lights::default() };
    /// assert_eq!(lights.to_le_bytes(), [0x11]);
    /// ```
    pub const fn to_le_bytes(self) -> [u8; LIGHTS_BYTES] {
        [(self.num_lock as u8)
            | ((self.caps_lock as u8) << 1)
            | ((self.scroll_lock as u8) << 2)
            | ((self.compose as u8) << 3)
            | ((self.kana as u8) << 4)]
    }
}

/// **`SET_REPORT` of the output report on `interface`**, with report id 0 (HID 1.11 section 7.2.2):
/// its data stage is the one byte of [`Lights::to_le_bytes`]. A keyboard may stall it, or take it
/// and light nothing, and goes on sending reports either way; whether the host goes on after a
/// stall is the host's choice. A stall of a request ends at the next one (USB 2.0 section 8.5.3.4).
///
/// The request goes over the control pipe. A keyboard that declares an interrupt `OUT` endpoint
/// takes its output report there instead (HID 1.11 section 4.4), and [`find_boot_keyboard`] reports
/// no such endpoint.
///
/// # Examples
///
/// ```
/// use universal_serial_bus_host::boot_keyboard::set_lights;
///
/// assert_eq!(set_lights(0).to_le_bytes(), [0x21, 0x09, 0x00, 0x02, 0, 0, 1, 0]);
/// ```
#[doc(alias = "SET_REPORT")]
#[doc(alias = "LED")]
pub const fn set_lights(interface: u8) -> SetupPacket {
    SetupPacket {
        request_type: TO_INTERFACE,
        request: SET_REPORT,
        value: OUTPUT_REPORT << 8,
        index: interface as u16,
        length: LIGHTS_BYTES as u16,
    }
}

/// How many bytes a boot report holds.
pub const REPORT_BYTES: usize = 8;

/// The usage id a keyboard puts in every key slot when more keys are held than it can report
/// (`ErrorRollOver`, Usage Tables section 10). A report carrying it describes no real state.
#[doc(alias = "ErrorRollOver")]
pub const ERROR_ROLL_OVER: u8 = 0x01;

/// The usage id of the first modifier key, left control; the eight modifiers are usages 0xe0 to
/// 0xe7, in the bit order of byte 0 of a report.
const FIRST_MODIFIER_USAGE: u8 = 0xe0;

/// The evdev codes of the eight modifier keys, usages 0xe0 to 0xe7, in the bit order of byte 0:
/// left control, shift, alt, graphical user interface (GUI) key, then the right-hand four. The module documentation says where
/// the numbers come from, and [`evdev_code`] why the GUI keys are Meta.
const MODIFIER_CODES: [u16; 8] = [
    29,  // 0xe0 LeftControl: KEY_LEFTCTRL
    42,  // 0xe1 LeftShift: KEY_LEFTSHIFT
    56,  // 0xe2 LeftAlt: KEY_LEFTALT
    125, // 0xe3 Left GUI: KEY_LEFTMETA
    97,  // 0xe4 RightControl: KEY_RIGHTCTRL
    54,  // 0xe5 RightShift: KEY_RIGHTSHIFT
    100, // 0xe6 RightAlt: KEY_RIGHTALT
    126, // 0xe7 Right GUI: KEY_RIGHTMETA
];

/// **One boot report**: the modifier bitmap and the six key slots. Its fields are private, so every
/// value is one [`BootReport::parse`] would accept: no key slot holds an error usage.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct BootReport {
    /// Byte 0: one bit per modifier key, in the order of usages 0xe0 to 0xe7.
    modifiers: u8,
    /// Bytes 2..8: usage ids of the keys held, zero for an empty slot.
    keys: [u8; 6],
}

impl BootReport {
    /// Nothing held: the state before the first report.
    pub const RELEASED: BootReport = BootReport {
        modifiers: 0,
        keys: [0; 6],
    };

    /// Parse a report. `None` for fewer than [`REPORT_BYTES`] bytes, and for a **phantom** report
    /// (any slot holding [`ERROR_ROLL_OVER`] or the two other error usages, 2 and 3), which a
    /// driver must ignore rather than read as every key released. A buffer longer than eight bytes
    /// is accepted and its tail ignored.
    ///
    /// Byte 1 is not read. HID 1.11 Appendix B.1 reserves it for the keyboard maker's use, and
    /// Appendix F.4 says the host shall disregard it, so a report differs from another only in
    /// byte 0 and bytes 2 to 7.
    ///
    /// # Errors
    ///
    /// `None` when `bytes` holds fewer than [`REPORT_BYTES`] bytes, and for a phantom report.
    ///
    /// # Examples
    ///
    /// ```
    /// use universal_serial_bus_host::boot_keyboard::{BootReport, ERROR_ROLL_OVER};
    ///
    /// # fn main() {
    /// #     assert!(example().is_some());
    /// # }
    /// # fn example() -> Option<()> {
    /// let report = BootReport::parse(&[0x02, 0, 0x0b, 0, 0, 0, 0, 0])?; // left shift, usage 0x0b (h)
    /// assert_eq!((report.modifiers(), report.keys()), (0x02, [0x0b, 0, 0, 0, 0, 0]));
    /// assert_eq!(BootReport::parse(&[0, 0, ERROR_ROLL_OVER, 0, 0, 0, 0, 0]), None);
    /// # Some(())
    /// # }
    /// ```
    pub fn parse(bytes: &[u8]) -> Option<BootReport> {
        if bytes.len() < REPORT_BYTES {
            return None;
        }
        let mut keys = [0u8; 6];
        keys.copy_from_slice(&bytes[2..8]);
        BootReport::new(bytes[0], keys)
    }

    /// Build a report from its modifier bitmap and its six key slots, as a test of a caller's
    /// driver feeds [`changes`]. `None` for what [`BootReport::parse`] refuses: a slot holding
    /// [`ERROR_ROLL_OVER`] or the two other error usages, 2 and 3.
    ///
    /// # Errors
    ///
    /// `None` when a slot of `keys` holds 1, 2 or 3, the error usages.
    ///
    /// # Examples
    ///
    /// ```
    /// use universal_serial_bus_host::boot_keyboard::BootReport;
    ///
    /// # fn main() {
    /// #     assert!(example().is_some());
    /// # }
    /// # fn example() -> Option<()> {
    /// let report = BootReport::new(0, [0x04, 0, 0, 0, 0, 0])?; // usage 0x04 (a)
    /// assert_eq!(BootReport::parse(&[0, 0, 0x04, 0, 0, 0, 0, 0]), Some(report));
    /// # Some(())
    /// # }
    /// ```
    pub fn new(modifiers: u8, keys: [u8; 6]) -> Option<BootReport> {
        if keys.iter().any(|&k| (1..=3).contains(&k)) {
            return None;
        }
        Some(BootReport { modifiers, keys })
    }

    /// Byte 0: one bit per modifier key, in the order of usages 0xe0 to 0xe7.
    ///
    /// # Examples
    ///
    /// ```
    /// use universal_serial_bus_host::boot_keyboard::BootReport;
    ///
    /// assert_eq!(BootReport::new(0x22, [0; 6]).map(|r| r.modifiers()), Some(0x22)); // both shifts
    /// ```
    pub fn modifiers(&self) -> u8 {
        self.modifiers
    }

    /// Bytes 2 to 7: the usage ids of the keys held, zero for an empty slot, in the order the
    /// device sent them, which promises nothing.
    ///
    /// # Examples
    ///
    /// ```
    /// use universal_serial_bus_host::boot_keyboard::BootReport;
    ///
    /// assert_eq!(BootReport::RELEASED.keys(), [0; 6]);
    /// ```
    pub fn keys(&self) -> [u8; 6] {
        self.keys
    }

    fn holds(&self, usage: u8) -> bool {
        usage != 0 && self.keys.contains(&usage)
    }

    /// The modifier keys held, one bit each in the order of byte 0: a bit set in byte 0, or a
    /// modifier usage (0xe0 to 0xe7) in a key slot. Some devices report a modifier as a bit and
    /// as a usage at once, and it is still one key held.
    pub(crate) fn held_modifiers(&self) -> u8 {
        let mut held = self.modifiers;
        for &usage in &self.keys {
            if let Some(bit) = modifier_bit(usage) {
                held |= 1 << bit;
            }
        }
        held
    }
}

/// The bit of byte 0 that a modifier usage (0xe0 to 0xe7) stands for, and `None` for any other
/// usage.
fn modifier_bit(usage: u8) -> Option<u8> {
    usage
        .checked_sub(FIRST_MODIFIER_USAGE)
        .filter(|&bit| bit < 8)
}

/// **Usage id to evdev code**, for the keyboard page's usages 0x04 through 0x8b: the main block,
/// the function keys to F24, the navigation cluster, the keypad, the European and Japanese keys,
/// and the editing and volume keys; and for the eight modifiers, 0xe0 to 0xe7. `None` for anything
/// else, including 0 (no key), and for the four usages in the first range with no key (below).
/// The module documentation names the sources.
///
#[doc = include_str!("evdev_code.md")]
///
/// # Examples
///
/// ```
/// use universal_serial_bus_host::boot_keyboard::evdev_code;
///
/// assert_eq!(evdev_code(0x04), Some(30)); // a is KEY_A
/// assert_eq!(evdev_code(0x74), None); // Execute
/// ```
pub fn evdev_code(usage: u8) -> Option<u16> {
    if let Some(bit) = usage.checked_sub(FIRST_MODIFIER_USAGE) {
        return MODIFIER_CODES.get(usize::from(bit)).copied();
    }
    CODE_BY_USAGE
        .get(usize::from(usage).checked_sub(4)?)
        .copied()
        .flatten()
}

/// Indexed by usage id from 0x04. `None` is a usage in the range with no code.
const CODE_BY_USAGE: [Option<u16>; 0x88] = [
    Some(30),  // 0x04 a and A: KEY_A
    Some(48),  // 0x05 b and B: KEY_B
    Some(46),  // 0x06 c and C: KEY_C
    Some(32),  // 0x07 d and D: KEY_D
    Some(18),  // 0x08 e and E: KEY_E
    Some(33),  // 0x09 f and F: KEY_F
    Some(34),  // 0x0a g and G: KEY_G
    Some(35),  // 0x0b h and H: KEY_H
    Some(23),  // 0x0c i and I: KEY_I
    Some(36),  // 0x0d j and J: KEY_J
    Some(37),  // 0x0e k and K: KEY_K
    Some(38),  // 0x0f l and L: KEY_L
    Some(50),  // 0x10 m and M: KEY_M
    Some(49),  // 0x11 n and N: KEY_N
    Some(24),  // 0x12 o and O: KEY_O
    Some(25),  // 0x13 p and P: KEY_P
    Some(16),  // 0x14 q and Q: KEY_Q
    Some(19),  // 0x15 r and R: KEY_R
    Some(31),  // 0x16 s and S: KEY_S
    Some(20),  // 0x17 t and T: KEY_T
    Some(22),  // 0x18 u and U: KEY_U
    Some(47),  // 0x19 v and V: KEY_V
    Some(17),  // 0x1a w and W: KEY_W
    Some(45),  // 0x1b x and X: KEY_X
    Some(21),  // 0x1c y and Y: KEY_Y
    Some(44),  // 0x1d z and Z: KEY_Z
    Some(2),   // 0x1e 1 and !: KEY_1
    Some(3),   // 0x1f 2 and @: KEY_2
    Some(4),   // 0x20 3 and #: KEY_3
    Some(5),   // 0x21 4 and $: KEY_4
    Some(6),   // 0x22 5 and %: KEY_5
    Some(7),   // 0x23 6 and ^: KEY_6
    Some(8),   // 0x24 7 and &: KEY_7
    Some(9),   // 0x25 8 and *: KEY_8
    Some(10),  // 0x26 9 and (: KEY_9
    Some(11),  // 0x27 0 and ): KEY_0
    Some(28),  // 0x28 Return (ENTER): KEY_ENTER
    Some(1),   // 0x29 ESCAPE: KEY_ESC
    Some(14),  // 0x2a DELETE (Backspace): KEY_BACKSPACE
    Some(15),  // 0x2b Tab: KEY_TAB
    Some(57),  // 0x2c Spacebar: KEY_SPACE
    Some(12),  // 0x2d - and _: KEY_MINUS
    Some(13),  // 0x2e = and +: KEY_EQUAL
    Some(26),  // 0x2f [ and {: KEY_LEFTBRACE
    Some(27),  // 0x30 ] and }: KEY_RIGHTBRACE
    Some(43),  // 0x31 \ and |: KEY_BACKSLASH
    Some(43),  // 0x32 Non-US # and ~: KEY_BACKSLASH, this crate's choice
    Some(39),  // 0x33 ; and :: KEY_SEMICOLON
    Some(40),  // 0x34 ' and ": KEY_APOSTROPHE
    Some(41),  // 0x35 Grave Accent and Tilde: KEY_GRAVE
    Some(51),  // 0x36 , and <: KEY_COMMA
    Some(52),  // 0x37 . and >: KEY_DOT
    Some(53),  // 0x38 / and ?: KEY_SLASH
    Some(58),  // 0x39 Caps Lock: KEY_CAPSLOCK
    Some(59),  // 0x3a F1: KEY_F1
    Some(60),  // 0x3b F2: KEY_F2
    Some(61),  // 0x3c F3: KEY_F3
    Some(62),  // 0x3d F4: KEY_F4
    Some(63),  // 0x3e F5: KEY_F5
    Some(64),  // 0x3f F6: KEY_F6
    Some(65),  // 0x40 F7: KEY_F7
    Some(66),  // 0x41 F8: KEY_F8
    Some(67),  // 0x42 F9: KEY_F9
    Some(68),  // 0x43 F10: KEY_F10
    Some(87),  // 0x44 F11: KEY_F11
    Some(88),  // 0x45 F12: KEY_F12
    Some(99),  // 0x46 PrintScreen: KEY_SYSRQ, this crate's choice
    Some(70),  // 0x47 Scroll Lock: KEY_SCROLLLOCK
    Some(119), // 0x48 Pause: KEY_PAUSE
    Some(110), // 0x49 Insert: KEY_INSERT
    Some(102), // 0x4a Home: KEY_HOME
    Some(104), // 0x4b PageUp: KEY_PAGEUP
    Some(111), // 0x4c Delete Forward: KEY_DELETE
    Some(107), // 0x4d End: KEY_END
    Some(109), // 0x4e PageDown: KEY_PAGEDOWN
    Some(106), // 0x4f RightArrow: KEY_RIGHT
    Some(105), // 0x50 LeftArrow: KEY_LEFT
    Some(108), // 0x51 DownArrow: KEY_DOWN
    Some(103), // 0x52 UpArrow: KEY_UP
    Some(69),  // 0x53 Keypad Num Lock and Clear: KEY_NUMLOCK, this crate's choice
    Some(98),  // 0x54 Keypad /: KEY_KPSLASH
    Some(55),  // 0x55 Keypad *: KEY_KPASTERISK
    Some(74),  // 0x56 Keypad -: KEY_KPMINUS
    Some(78),  // 0x57 Keypad +: KEY_KPPLUS
    Some(96),  // 0x58 Keypad ENTER: KEY_KPENTER
    Some(79),  // 0x59 Keypad 1 and End: KEY_KP1
    Some(80),  // 0x5a Keypad 2 and Down Arrow: KEY_KP2
    Some(81),  // 0x5b Keypad 3 and PageDn: KEY_KP3
    Some(75),  // 0x5c Keypad 4 and Left Arrow: KEY_KP4
    Some(76),  // 0x5d Keypad 5: KEY_KP5
    Some(77),  // 0x5e Keypad 6 and Right Arrow: KEY_KP6
    Some(71),  // 0x5f Keypad 7 and Home: KEY_KP7
    Some(72),  // 0x60 Keypad 8 and Up Arrow: KEY_KP8
    Some(73),  // 0x61 Keypad 9 and PageUp: KEY_KP9
    Some(82),  // 0x62 Keypad 0 and Insert: KEY_KP0
    Some(83),  // 0x63 Keypad . and Delete: KEY_KPDOT
    Some(86),  // 0x64 Non-US \ and |: KEY_102ND
    Some(127), // 0x65 Application: KEY_COMPOSE
    Some(116), // 0x66 Power: KEY_POWER
    Some(117), // 0x67 Keypad =: KEY_KPEQUAL
    Some(183), // 0x68 F13: KEY_F13
    Some(184), // 0x69 F14: KEY_F14
    Some(185), // 0x6a F15: KEY_F15
    Some(186), // 0x6b F16: KEY_F16
    Some(187), // 0x6c F17: KEY_F17
    Some(188), // 0x6d F18: KEY_F18
    Some(189), // 0x6e F19: KEY_F19
    Some(190), // 0x6f F20: KEY_F20
    Some(191), // 0x70 F21: KEY_F21
    Some(192), // 0x71 F22: KEY_F22
    Some(193), // 0x72 F23: KEY_F23
    Some(194), // 0x73 F24: KEY_F24
    None,      // 0x74 Execute: no key, the header has no execute key
    Some(138), // 0x75 Help: KEY_HELP
    Some(139), // 0x76 Menu: KEY_MENU
    Some(353), // 0x77 Select: KEY_SELECT
    Some(128), // 0x78 Stop: KEY_STOP
    Some(129), // 0x79 Again: KEY_AGAIN
    Some(131), // 0x7a Undo: KEY_UNDO
    Some(137), // 0x7b Cut: KEY_CUT
    Some(133), // 0x7c Copy: KEY_COPY
    Some(135), // 0x7d Paste: KEY_PASTE
    Some(136), // 0x7e Find: KEY_FIND
    Some(113), // 0x7f Mute: KEY_MUTE
    Some(115), // 0x80 Volume Up: KEY_VOLUMEUP
    Some(114), // 0x81 Volume Down: KEY_VOLUMEDOWN
    None,      // 0x82 Locking Caps Lock: no key, a locking key
    None,      // 0x83 Locking Num Lock: no key, a locking key
    None,      // 0x84 Locking Scroll Lock: no key, a locking key
    Some(121), // 0x85 Keypad Comma: KEY_KPCOMMA
    Some(117), // 0x86 Keypad Equal Sign: KEY_KPEQUAL, the same key as 0x67
    Some(89),  // 0x87 International1: KEY_RO
    Some(93),  // 0x88 International2: KEY_KATAKANAHIRAGANA
    Some(124), // 0x89 International3: KEY_YEN
    Some(92),  // 0x8a International4: KEY_HENKAN
    Some(94),  // 0x8b International5: KEY_MUHENKAN
];

/// **Whether a key went down or came up.** A later release may name another action, so a `match`
/// on it ends in a wildcard arm.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum KeyAction {
    /// The key is held in the later report and was not in the earlier one.
    Press,
    /// The key was held in the earlier report and is not in the later one.
    Release,
}

/// **One key that changed between two reports**: its usage on the Keyboard/Keypad page, and
/// whether it went down or came up. Only [`changes`] builds one, and a later release may add a
/// field, so a pattern on it ends in `..`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct KeyChange {
    /// The key's usage id; a modifier is 0xe0 for left control through 0xe7 for right GUI.
    pub usage: u8,
    /// Whether it went down or came up.
    pub action: KeyAction,
}

/// How many positions two reports are compared at: eight modifier bits, six release slots and
/// six press slots. Each position yields at most one change, so this bounds the changes too.
const CHANGE_POSITIONS: u8 = 20;

/// **The changes between two reports, one at a time**, as [`changes`] returns them. It holds the
/// two reports and one bit for each position that changed, so it borrows nothing, allocates
/// nothing, and knows its length from the start.
#[derive(Debug, Clone)]
pub struct Changes {
    before: BootReport,
    after: BootReport,
    /// The modifiers the later report holds, from [`BootReport::held_modifiers`].
    held_after: u8,
    /// One bit for each position still to yield: bits 0 to 7 are the modifier bits, 8 to 13 the
    /// earlier report's slots (releases) and 14 to 19 the later report's (presses).
    pending: u32,
}

impl Changes {
    /// Whether the key in the slot at `position`, 8 to 19, changed. The modifier positions, 0 to
    /// 7, come from [`BootReport::held_modifiers`] in [`changes`].
    fn has_changed_at(before: &BootReport, after: &BootReport, position: u8) -> bool {
        // A key goes up when the earlier report holds it and the later one does not, and down
        // the other way round. Only its first slot counts, so a usage a confused device reports
        // twice changes once. A modifier usage in a slot is left to the modifier positions, so a
        // modifier reported both in byte 0 and in a slot changes once too.
        let (from, to, slot) = if position < 14 {
            (before, after, usize::from(position - 8))
        } else {
            (after, before, usize::from(position - 14))
        };
        let usage = from.keys[slot];
        usage != 0
            && modifier_bit(usage).is_none()
            && !to.holds(usage)
            && !from.keys[..slot].contains(&usage)
    }

    /// The change at `position`, which [`Changes::has_changed_at`] found changed.
    fn at(&self, position: u8) -> KeyChange {
        if position < 8 {
            let action = if self.held_after & (1 << position) != 0 {
                KeyAction::Press
            } else {
                KeyAction::Release
            };
            return KeyChange {
                usage: FIRST_MODIFIER_USAGE + position,
                action,
            };
        }
        if position < 14 {
            KeyChange {
                usage: self.before.keys[usize::from(position - 8)],
                action: KeyAction::Release,
            }
        } else {
            KeyChange {
                usage: self.after.keys[usize::from(position - 14)],
                action: KeyAction::Press,
            }
        }
    }
}

impl Iterator for Changes {
    type Item = KeyChange;

    fn next(&mut self) -> Option<KeyChange> {
        if self.pending == 0 {
            return None;
        }
        // The lowest pending bit is below twenty, so it fits a u8.
        let position = self.pending.trailing_zeros() as u8;
        self.pending &= self.pending - 1;
        Some(self.at(position))
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let left = self.pending.count_ones() as usize;
        (left, Some(left))
    }
}

impl ExactSizeIterator for Changes {}

impl core::iter::FusedIterator for Changes {}

/// **What changed from `before` to `after`**, as an iterator of [`KeyChange`]s in the order that
/// types correctly: every modifier change first, in bit order, then the keys released, then the
/// keys pressed. A modifier is its usage, 0xe0 for left control through 0xe7 for right GUI, so
/// every change names a usage of the Keyboard/Keypad page, and [`evdev_code`] maps it to an evdev
/// code. Shift and a letter arriving in one report must reach the keymap shift first, which is why
/// modifiers lead; a key released and another pressed in one report is a roll, and the release
/// first is what a person did. Every usage the device reports is delivered, whether or not
/// [`evdev_code`] knows it; the caller skips what it cannot map.
///
/// A key is one change however a device reports it. A usage in two key slots of one report counts
/// once. A modifier counts as held when its bit in byte 0 is set or its usage (0xe0 to 0xe7) is in
/// a key slot, and it changes, at its modifier position, only when that answer changes: a device
/// that reports left shift in byte 0 and as 0xe1 in a slot gives one press, not two.
///
/// At most twenty changes: eight modifiers, six releases, six presses. A caller that wants a
/// callback writes `changes(&before, &after).for_each(...)`.
///
/// # Examples
///
/// Shift and `h` arrive together in one report, so the shift press comes first:
///
/// ```
/// use universal_serial_bus_host::boot_keyboard::{BootReport, KeyAction, changes, evdev_code};
///
/// # fn main() {
/// #     assert!(example().is_some());
/// # }
/// # fn example() -> Option<()> {
/// let before = BootReport::RELEASED;
/// let after = BootReport::parse(&[0x02, 0, 0x0b, 0, 0, 0, 0, 0])?; // left shift, usage 0x0b (h)
/// let seen: Vec<(u8, KeyAction)> = changes(&before, &after)
///     .map(|change| (change.usage, change.action))
///     .collect();
/// assert_eq!(seen, [(0xe1, KeyAction::Press), (0x0b, KeyAction::Press)]); // LeftShift, then h
/// assert_eq!(evdev_code(0xe1), Some(42)); // KEY_LEFTSHIFT
/// # Some(())
/// # }
/// ```
pub fn changes(before: &BootReport, after: &BootReport) -> Changes {
    let held_after = after.held_modifiers();
    let mut pending = u32::from(before.held_modifiers() ^ held_after);
    for position in 8..CHANGE_POSITIONS {
        if Changes::has_changed_at(before, after, position) {
            pending |= 1 << position;
        }
    }
    Changes {
        before: *before,
        after: *after,
        held_after,
        pending,
    }
}

#[cfg(test)]
mod tests {
    extern crate std;
    use std::vec::Vec;

    use super::*;
    use crate::descriptor::{CONFIGURATION_HEADER_BYTES, Descriptors};

    /// QEMU's `usb-kbd` configuration, as the device sends it.
    const QEMU_USB_KEYBOARD: [u8; 34] = [
        9, 2, 34, 0, 1, 1, 6, 0xa0, 50, // configuration
        9, 4, 0, 0, 1, 3, 1, 1, 0, // interface 0, HID boot keyboard
        9, 0x21, 0x11, 1, 0, 1, 0x22, 63, 0, // HID descriptor
        7, 5, 0x81, 3, 8, 0, 7, // endpoint 1 IN, interrupt, 8 bytes, bInterval 7
    ];

    #[test]
    fn the_class_requests_are_sent_to_the_interface() {
        assert_eq!(
            set_boot_protocol(2).to_u64().to_le_bytes(),
            [0x21, 0x0b, 0, 0, 2, 0, 0, 0]
        );
        assert_eq!(
            set_idle_forever(0).to_u64().to_le_bytes(),
            [0x21, 0x0a, 0, 0, 0, 0, 0, 0]
        );
    }

    #[test]
    fn the_lights_request_carries_one_byte_of_output_report() {
        assert_eq!(set_lights(3).to_le_bytes(), [0x21, 0x09, 0, 2, 3, 0, 1, 0]);
        assert!(!set_lights(3).is_device_to_host());
    }

    /// Each light is its own bit, in the order HID 1.11 Appendix B.1's descriptor lists light usages
    /// 1 to 5. Every field is named with its bit, so two fields swapped fail.
    #[test]
    fn each_light_is_its_own_bit() {
        let off = Lights::default();
        let cases = [
            (
                Lights {
                    num_lock: true,
                    ..off
                },
                0x01,
            ),
            (
                Lights {
                    caps_lock: true,
                    ..off
                },
                0x02,
            ),
            (
                Lights {
                    scroll_lock: true,
                    ..off
                },
                0x04,
            ),
            (
                Lights {
                    compose: true,
                    ..off
                },
                0x08,
            ),
            (Lights { kana: true, ..off }, 0x10),
            (off, 0x00),
        ];
        for (lights, byte) in cases {
            assert_eq!(lights.to_le_bytes(), [byte], "{lights:?}");
        }
    }

    #[test]
    fn the_refusals_name_their_fact() {
        use std::string::ToString;
        assert_eq!(
            BootKeyboardError::from(DescriptorError::Truncated).to_string(),
            DescriptorError::Truncated.to_string()
        );
        assert_eq!(
            BootKeyboardError::NoBootKeyboard.to_string(),
            "no boot keyboard interface in the configuration"
        );
        assert_eq!(
            BootKeyboardError::NoInterruptIn { interface: 2 }.to_string(),
            "boot keyboard interface 2 has no interrupt in endpoint"
        );
        assert_eq!(
            BootKeyboardError::PacketTooSmall {
                maximum_packet_bytes: 4
            }
            .to_string(),
            "interrupt endpoint packets of 4 bytes cannot hold an eight-byte boot report"
        );
    }

    #[test]
    fn qemus_keyboard_is_found() {
        assert_eq!(
            find_boot_keyboard(&QEMU_USB_KEYBOARD),
            Ok(BootKeyboard {
                configuration: 1,
                interface: 0,
                endpoint: 0x81,
                maximum_packet_bytes: 8,
                interval: 7,
            })
        );
    }

    /// **A composite keyboard**, the common real shape: interface 0 is the boot keyboard, interface
    /// 1 is a media-key HID interface with no boot subclass, each with its own endpoint. The walk
    /// must take interface 0's endpoint and not the last one it saw.
    #[test]
    fn a_composite_keyboard_answers_its_boot_interface() {
        let configuration = [
            9, 2, 59, 0, 2, 1, 0, 0xa0, 50, // configuration, two interfaces
            9, 4, 0, 0, 1, 3, 1, 1, 0, // interface 0: boot keyboard
            9, 0x21, 0x11, 1, 0, 1, 0x22, 65, 0, //
            7, 5, 0x81, 3, 8, 0, 10, // endpoint 1 IN
            9, 4, 1, 0, 1, 3, 0, 0, 0, // interface 1: HID, no boot subclass
            9, 0x21, 0x11, 1, 0, 1, 0x22, 50, 0, //
            7, 5, 0x82, 3, 16, 0, 10, // endpoint 2 IN
        ];
        let k = find_boot_keyboard(&configuration).unwrap();
        assert_eq!((k.interface, k.endpoint), (0, 0x81));
    }

    /// The boot interface second, behind a mouse: the walk keeps looking.
    #[test]
    fn a_keyboard_behind_another_interface_is_found() {
        let configuration = [
            9, 2, 41, 0, 2, 1, 0, 0xa0, 50, //
            9, 4, 0, 0, 1, 3, 1, 2, 0, // interface 0: boot MOUSE (protocol 2)
            7, 5, 0x81, 3, 4, 0, 10, //
            9, 4, 1, 0, 1, 3, 1, 1, 0, // interface 1: boot keyboard
            7, 5, 0x82, 3, 8, 0, 10, //
        ];
        let k = find_boot_keyboard(&configuration).unwrap();
        assert_eq!((k.interface, k.endpoint), (1, 0x82));
    }

    /// A mass-storage stick is not a keyboard, and says so rather than failing somewhere later.
    #[test]
    fn a_storage_device_is_refused_as_not_a_keyboard() {
        let configuration = [
            9, 2, 32, 0, 1, 1, 0, 0x80, 50, //
            9, 4, 0, 0, 2, 8, 6, 0x50, 0, // mass storage, SCSI, bulk-only
            7, 5, 0x81, 2, 0, 2, 0, // bulk IN
            7, 5, 0x02, 2, 0, 2, 0, // bulk OUT
        ];
        assert_eq!(
            find_boot_keyboard(&configuration),
            Err(BootKeyboardError::NoBootKeyboard)
        );
    }

    /// An endpoint in the direction `OUT`, host to device, or a bulk one, under a keyboard
    /// interface is not where reports arrive.
    #[test]
    fn only_an_interrupt_in_endpoint_counts() {
        let configuration = [
            9, 2, 32, 0, 1, 1, 0, 0xa0, 50, //
            9, 4, 0, 0, 2, 3, 1, 1, 0, //
            7, 5, 0x01, 3, 8, 0, 10, // interrupt OUT (the LED endpoint some keyboards have)
            7, 5, 0x82, 2, 8, 0, 10, // bulk IN
        ];
        assert_eq!(
            find_boot_keyboard(&configuration),
            Err(BootKeyboardError::NoInterruptIn { interface: 0 })
        );
    }

    /// Endpoint number 0 is the control endpoint, which no endpoint descriptor may name: an
    /// interrupt `IN` descriptor claiming it is not where reports arrive.
    #[test]
    fn an_endpoint_numbered_zero_is_not_the_report_endpoint() {
        let mut configuration = QEMU_USB_KEYBOARD;
        configuration[29] = 0x80; // bEndpointAddress: IN, number 0
        assert_eq!(
            find_boot_keyboard(&configuration),
            Err(BootKeyboardError::NoInterruptIn { interface: 0 })
        );
    }

    /// **A zero length is the infinite loop**, and a length past the end is the overrun. Both stop
    /// the walk and name the offset.
    #[test]
    fn a_zero_or_overlong_length_is_malformed_and_never_loops() {
        let mut configuration = QEMU_USB_KEYBOARD;
        configuration[9] = 0; // the interface descriptor's bLength
        assert_eq!(
            find_boot_keyboard(&configuration),
            Err(BootKeyboardError::Descriptor(DescriptorError::Malformed {
                offset: 9
            }))
        );
        let mut configuration = QEMU_USB_KEYBOARD;
        configuration[27] = 200; // the endpoint descriptor claims to run far past the end
        assert_eq!(
            find_boot_keyboard(&configuration),
            Err(BootKeyboardError::Descriptor(DescriptorError::Malformed {
                offset: 27
            }))
        );
    }

    /// A defect after the keyboard was found does not lose the keyboard.
    #[test]
    fn a_trailing_defect_after_the_keyboard_is_tolerated() {
        let mut configuration = [0u8; 36];
        configuration[..34].copy_from_slice(&QEMU_USB_KEYBOARD);
        configuration[2] = 36; // wTotalLength covers the junk
        configuration[34] = 0; // a zero-length descriptor
        assert!(find_boot_keyboard(&configuration).is_ok());
    }

    /// A buffer that holds less than `wTotalLength` is refused before the walk, at every length
    /// from the header to one byte short, and not read as a shorter configuration.
    #[test]
    fn a_read_cut_short_is_refused_as_incomplete() {
        for len in CONFIGURATION_HEADER_BYTES..QEMU_USB_KEYBOARD.len() {
            assert_eq!(
                find_boot_keyboard(&QEMU_USB_KEYBOARD[..len]),
                Err(BootKeyboardError::Descriptor(DescriptorError::Incomplete {
                    received_bytes: len as u16,
                    total_length: 34,
                }))
            );
        }
        let mut configuration = QEMU_USB_KEYBOARD;
        configuration[2] = 0xff;
        configuration[3] = 0xff;
        assert_eq!(
            Descriptors::new(&configuration).err(),
            Some(DescriptorError::Incomplete {
                received_bytes: 34,
                total_length: 0xffff,
            })
        );
        assert_eq!(
            find_boot_keyboard(&configuration[..4]),
            Err(BootKeyboardError::Descriptor(DescriptorError::Truncated))
        );
    }

    /// A boot mouse whose endpoint is big enough for a keyboard report is still a mouse: every
    /// one of class, subclass and protocol has to match.
    #[test]
    fn a_boot_mouse_with_a_wide_endpoint_is_passed_over() {
        let configuration = [
            9, 2, 41, 0, 2, 1, 0, 0xa0, 50, //
            9, 4, 0, 0, 1, 3, 1, 2, 0, // interface 0: boot mouse
            7, 5, 0x81, 3, 8, 0, 10, // 8 bytes, as wide as a keyboard report
            9, 4, 1, 0, 1, 3, 1, 1, 0, // interface 1: boot keyboard
            7, 5, 0x82, 3, 8, 0, 10, //
        ];
        let k = find_boot_keyboard(&configuration).unwrap();
        assert_eq!((k.interface, k.endpoint), (1, 0x82));
    }

    /// A descriptor of type interface or endpoint too short for its layout is refused with its
    /// offset: skipping it would leave the previous interface open and hand the next interface's
    /// endpoint to it. A two-byte vendor descriptor is well formed and skipped.
    #[test]
    fn a_short_interface_or_endpoint_is_malformed_and_two_bytes_is_enough() {
        let configuration = [
            9, 2, 27, 0, 1, 1, 0, 0xa0, 50, //
            2, 0xff, // a vendor descriptor of length and type alone
            9, 4, 0, 0, 1, 3, 1, 1, 0, // the boot keyboard
            7, 5, 0x82, 3, 8, 0, 10, //
        ];
        let k = find_boot_keyboard(&configuration).unwrap();
        assert_eq!((k.interface, k.endpoint), (0, 0x82));

        let short_interface = [
            9, 2, 29, 0, 2, 1, 0, 0xa0, 50, //
            9, 4, 0, 0, 0, 3, 1, 1, 0, // boot keyboard with no endpoint
            4, 4, 1, 0, // an interface cut short
            7, 5, 0x82, 3, 8, 0, 10, //
        ];
        assert_eq!(
            find_boot_keyboard(&short_interface),
            Err(BootKeyboardError::Descriptor(DescriptorError::Malformed {
                offset: 18
            }))
        );
        let short_endpoint = [
            9, 2, 22, 0, 1, 1, 0, 0xa0, 50, //
            9, 4, 0, 0, 1, 3, 1, 1, 0, //
            4, 5, 0x81, 3, // an endpoint cut short
        ];
        assert_eq!(
            find_boot_keyboard(&short_endpoint),
            Err(BootKeyboardError::Descriptor(DescriptorError::Malformed {
                offset: 18
            }))
        );
    }

    /// A boot interface with no endpoint, then a non-boot HID interface with one: the walk
    /// refuses with the boot interface's number, and does not take the other's endpoint.
    #[test]
    fn a_boot_interface_without_an_endpoint_is_refused_by_number() {
        let configuration = [
            9, 2, 34, 0, 2, 1, 0, 0xa0, 50, //
            9, 4, 0, 0, 0, 3, 1, 1, 0, // interface 0: boot keyboard, zero endpoints
            9, 4, 1, 0, 1, 3, 0, 0, 0, // interface 1: HID, not boot
            7, 5, 0x82, 3, 8, 0, 10, //
        ];
        assert_eq!(
            find_boot_keyboard(&configuration),
            Err(BootKeyboardError::NoInterruptIn { interface: 0 })
        );
    }

    /// The reserved bits of `bEndpointAddress` do not reach the caller.
    #[test]
    fn the_endpoint_carries_only_its_number_and_direction() {
        let mut configuration = QEMU_USB_KEYBOARD;
        configuration[29] = 0xf1;
        assert_eq!(find_boot_keyboard(&configuration).unwrap().endpoint, 0x81);
    }

    /// A boot keyboard interface whose only interrupt `IN` endpoint is too narrow, or which has
    /// none, is passed over for a later boot keyboard interface that has a wide one.
    #[test]
    fn a_boot_interface_without_a_usable_endpoint_falls_through_to_the_next() {
        let narrow_first = [
            9, 2, 41, 0, 2, 1, 0, 0xa0, 50, //
            9, 4, 0, 0, 1, 3, 1, 1, 0, // interface 0: boot keyboard
            7, 5, 0x81, 3, 4, 0, 10, // four bytes, too narrow for a report
            9, 4, 1, 0, 1, 3, 1, 1, 0, // interface 1: boot keyboard
            7, 5, 0x82, 3, 8, 0, 10, //
        ];
        let k = find_boot_keyboard(&narrow_first).unwrap();
        assert_eq!((k.interface, k.endpoint), (1, 0x82));

        let none_first = [
            9, 2, 34, 0, 2, 1, 0, 0xa0, 50, //
            9, 4, 0, 0, 0, 3, 1, 1, 0, // interface 0: boot keyboard, no endpoint
            9, 4, 1, 0, 1, 3, 1, 1, 0, // interface 1: boot keyboard
            7, 5, 0x82, 3, 8, 0, 10, //
        ];
        let k = find_boot_keyboard(&none_first).unwrap();
        assert_eq!((k.interface, k.endpoint), (1, 0x82));
    }

    /// Within one interface, a narrow interrupt `IN` endpoint before a wide one yields to the wide
    /// one: the answer is the first endpoint that can carry a report, not the first endpoint.
    #[test]
    fn a_narrow_endpoint_yields_to_a_wide_one_in_the_same_interface() {
        let configuration = [
            9, 2, 32, 0, 1, 1, 0, 0xa0, 50, //
            9, 4, 0, 0, 2, 3, 1, 1, 0, //
            7, 5, 0x81, 3, 4, 0, 10, // four bytes
            7, 5, 0x82, 3, 8, 0, 10, // eight bytes
        ];
        let k = find_boot_keyboard(&configuration).unwrap();
        assert_eq!(
            (k.interface, k.endpoint, k.maximum_packet_bytes),
            (0, 0x82, 8)
        );
    }

    /// A boot keyboard offered only at alternate setting 1 is not found: `SET_CONFIGURATION`
    /// selects alternate setting 0, and there the interface is something else.
    #[test]
    fn a_keyboard_only_at_another_alternate_setting_is_not_found() {
        let configuration = [
            9, 2, 41, 0, 1, 1, 0, 0xa0, 50, //
            9, 4, 0, 0, 1, 3, 0, 0, 0, // interface 0, alternate setting 0: HID, not boot
            7, 5, 0x81, 3, 8, 0, 10, //
            9, 4, 0, 1, 1, 3, 1, 1, 0, // interface 0, alternate setting 1: boot keyboard
            7, 5, 0x81, 3, 8, 0, 10, //
        ];
        assert_eq!(
            find_boot_keyboard(&configuration),
            Err(BootKeyboardError::NoBootKeyboard)
        );
    }

    /// A keyboard whose endpoint cannot carry one report in a packet is refused by name.
    #[test]
    fn an_endpoint_smaller_than_a_report_is_refused() {
        let mut configuration = QEMU_USB_KEYBOARD;
        configuration[31] = 4; // wMaxPacketSize
        assert_eq!(
            find_boot_keyboard(&configuration),
            Err(BootKeyboardError::PacketTooSmall {
                maximum_packet_bytes: 4
            })
        );
    }
    fn report(modifiers: u8, keys: &[u8]) -> BootReport {
        let mut b = [0u8; 8];
        b[0] = modifiers;
        b[2..2 + keys.len()].copy_from_slice(keys);
        BootReport::parse(&b).unwrap()
    }

    /// One more than the twenty changes a pair of reports can hold. The test helpers read no
    /// further, so an iterator that never ends fails a test instead of filling memory.
    const MOST_CHANGES: usize = 21;

    /// The changes as evdev codes, pressed or not, as a caller with an evdev keymap reads them.
    fn difference(a: &BootReport, b: &BootReport) -> Vec<(u16, bool)> {
        changes(a, b)
            .take(MOST_CHANGES)
            .filter_map(|change| {
                evdev_code(change.usage).map(|code| (code, change.action == KeyAction::Press))
            })
            .collect()
    }

    /// The changes as the usages the device sent, pressed or not.
    fn usages(a: &BootReport, b: &BootReport) -> Vec<(u8, bool)> {
        changes(a, b)
            .take(MOST_CHANGES)
            .map(|change| (change.usage, change.action == KeyAction::Press))
            .collect()
    }

    /// **`changes` speaks usages**: a modifier is 0xe0 to 0xe7 in bit order, and a usage with no
    /// evdev code is still delivered, so the caller sees it and skips it.
    #[test]
    fn changes_emits_hid_usages_and_modifiers_as_their_own_usages() {
        assert_eq!(
            usages(&BootReport::RELEASED, &report(0x82, &[0x0b])),
            [(0xe1, true), (0xe7, true), (0x0b, true)]
        );
        assert_eq!(
            usages(&report(0x01, &[0x74]), &BootReport::RELEASED),
            [(0xe0, false), (0x74, false)] // 0x74 Execute has no evdev code
        );
    }

    /// The eight modifier rows of [`evdev_code`], and the usages around them that have none.
    #[test]
    fn the_code_lookup_answers_for_the_eight_modifiers_by_their_usage() {
        for (bit, code) in [29, 42, 56, 125, 97, 54, 100, 126].into_iter().enumerate() {
            assert_eq!(evdev_code(0xe0 + bit as u8), Some(code));
        }
        assert_eq!(evdev_code(0xdf), None);
        assert_eq!(evdev_code(0xe8), None);
        assert_eq!(evdev_code(0xff), None);
    }

    /// The table's rows land where the keycaps say: an off-by-one row puts `s` on the `a` key.
    #[test]
    fn the_usage_table_matches_the_keycaps() {
        for (usage, code) in [
            (0x04, 30), // a
            (0x1d, 44), // z
            (0x1e, 2),  // 1
            (0x27, 11), // 0
            (0x28, 28), // enter
            (0x2a, 14), // backspace
            (0x2c, 57), // space
            (0x38, 53), // slash
            (0x4f, 106),
            (0x52, 103), // up
            (0x63, 83),  // keypad dot
            (0x64, 86),  // the ISO key beside the left shift
            (0x73, 194), // F24
            (0x87, 89),  // the Japanese ro key
            (0x8b, 94),  // muhenkan, the table's last row
        ] {
            assert_eq!(evdev_code(usage), Some(code), "usage {usage:#x}");
        }
        assert_eq!(evdev_code(0), None);
        assert_eq!(evdev_code(3), None);
        assert_eq!(evdev_code(0x74), None); // Execute, a hole
        assert_eq!(evdev_code(0x82), None); // a locking key, a hole
        assert_eq!(evdev_code(0x8c), None); // past the table
        assert_eq!(evdev_code(0xff), None);
    }

    /// **The table is the one the Linux cross-check compared.** The table was written from the
    /// Usage Tables and FreeBSD's header, then compared with `hid_keyboard[]` in
    /// `drivers/hid/hid-input.c` at `torvalds/linux@cbbddb6b08cc9900a87cccaa9b22bbe06aa4f50a`
    /// (GPL-2.0-or-later). The comparison read that array's entries for usages 0x04 to 0x8b and
    /// 0xe0 to 0xe7 as numbers and compared them with [`evdev_code`], a hole here matching `unk`
    /// (`KEY_UNKNOWN`), which an unmapped entry holds there. Four of the 144 differ, and the Usage
    /// Tables decide each: 0x74 `Execute` is a hole here and `KEY_OPEN` there; 0x76 `Menu` is
    /// `KEY_MENU` here and `KEY_PROPS` there; 0x77 `Select` is `KEY_SELECT` here and `KEY_FRONT`
    /// there, since an array of bytes cannot hold 353; and 0x86 `Keypad Equal Sign` is
    /// `KEY_KPEQUAL` here and unmapped there. The other 140 agree, including the choices the
    /// module documentation names as this crate's. The crate holds none of that file's text, so
    /// this test pins the result instead: a fingerprint of the 144 numbers. A changed row fails
    /// it, and whoever changes the row reruns the comparison and writes its result here. Where
    /// the two then differ, the Usage Tables decide, unless they are shown wrong.
    #[test]
    fn the_table_matches_its_linux_cross_check() {
        // The fingerprint of the table the comparison above agreed with.
        const FINGERPRINT: u32 = 0x4435_0d80;
        // FNV-1a, 32-bit, over each code's two little-endian bytes in usage order, a hole as 0.
        let mut hash: u32 = 0x811c_9dc5;
        let codes = (0x04..=0x8b)
            .map(|usage| evdev_code(usage).unwrap_or(0))
            .chain((0xe0..=0xe7).map(|usage| evdev_code(usage).unwrap_or(0)));
        for code in codes {
            for byte in code.to_le_bytes() {
                hash = (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193);
            }
        }
        assert_eq!(
            hash, FINGERPRINT,
            "the table changed: rerun the cross-check"
        );
    }

    /// **`echo hello`, typed the way QEMU's `sendkey` presses it**: one key down, then up, eleven
    /// times. What the end-to-end gate types, decoded on the host.
    #[test]
    fn echo_hello_decodes_key_by_key() {
        let mut state = BootReport::RELEASED;
        let mut presses = Vec::new();
        for usage in [
            0x08u8, 0x06, 0x0b, 0x12, 0x2c, 0x0b, 0x08, 0x0f, 0x0f, 0x12, 0x28,
        ] {
            for next in [report(0, &[usage]), BootReport::RELEASED] {
                presses.extend(
                    changes(&state, &next)
                        .take(MOST_CHANGES)
                        .filter(|change| change.action == KeyAction::Press)
                        .filter_map(|change| evdev_code(change.usage)),
                );
                state = next;
            }
        }
        // e c h o space h e l l o enter, in evdev codes.
        assert_eq!(presses, [18, 46, 35, 24, 57, 35, 18, 38, 38, 24, 28]);
    }

    #[test]
    fn shift_and_a_letter_together_deliver_shift_first() {
        assert_eq!(
            difference(&BootReport::RELEASED, &report(0x20, &[0x04])), // right shift + a
            [(54, true), (30, true)]
        );
    }

    /// A modifier held across two reports changes nothing, and letting it go is a release.
    #[test]
    fn a_held_modifier_is_quiet_and_its_release_is_a_release() {
        let shift_a = report(0x20, &[0x04]);
        let shift_a_b = report(0x20, &[0x04, 0x05]);
        assert_eq!(difference(&shift_a, &shift_a_b), [(48, true)]);
        assert_eq!(
            difference(&shift_a_b, &report(0, &[0x04, 0x05])),
            [(54, false)]
        );
    }

    /// A roll: `a` still held, `b` pressed, then `a` released while `b` stays.
    #[test]
    fn a_roll_presses_each_key_once_and_releases_it_once() {
        let a = report(0, &[0x04]);
        let a_b = report(0, &[0x04, 0x05]);
        let b = report(0, &[0x05]);
        assert_eq!(difference(&a, &a_b), [(48, true)]);
        // Slot order is not promised, so `b` moving to slot 0 must not read as a new press.
        assert_eq!(difference(&a_b, &b), [(30, false)]);
    }

    #[test]
    fn a_phantom_report_is_refused_rather_than_read_as_a_release() {
        assert_eq!(BootReport::parse(&[0, 0, 1, 1, 1, 1, 1, 1]), None);
        assert_eq!(BootReport::parse(&[0, 0, 0, 0]), None);
    }

    /// The iterator knows how many changes are left, and an exhausted one stays exhausted.
    #[test]
    fn the_changes_iterator_knows_its_length_and_stays_done() {
        let mut all = changes(&report(0xff, &[4, 5, 6, 7, 8, 9]), &BootReport::RELEASED);
        assert_eq!(all.len(), 14);
        assert_eq!(all.by_ref().take(MOST_CHANGES).count(), 14);
        assert_eq!(all.len(), 0);
        assert_eq!(all.next(), None);
        let mut most = changes(
            &report(0x0f, &[4, 5, 6, 7, 8, 9]),
            &report(0xf0, &[10, 11, 12, 13, 14, 15]),
        );
        assert_eq!(most.len(), 20);
        assert_eq!(most.next().map(|change| change.usage), Some(0xe0));
        assert_eq!(most.size_hint(), (19, Some(19)));
        assert_eq!(most.take(MOST_CHANGES).count(), 19);
    }

    /// The constructor refuses what the parser refuses, and reads back what it was given.
    #[test]
    fn a_built_report_is_one_the_parser_would_accept() {
        for error in 1..=3 {
            assert_eq!(BootReport::new(0, [0, 0, error, 0, 0, 0]), None);
        }
        let built = BootReport::new(0x22, [0x04, 0, 0, 0, 0, 0x05]).unwrap();
        assert_eq!(built.modifiers(), 0x22);
        assert_eq!(built.keys(), [0x04, 0, 0, 0, 0, 0x05]);
        assert_eq!(
            Some(built),
            BootReport::parse(&[0x22, 0xff, 0x04, 0, 0, 0, 0, 0x05])
        );
    }

    /// A device that reports one usage in two slots presses it once.
    #[test]
    fn a_duplicated_usage_presses_once() {
        assert_eq!(
            difference(&BootReport::RELEASED, &report(0, &[0x04, 0x04])),
            [(30, true)]
        );
    }

    /// A modifier reported both in byte 0 and as its usage in a key slot is one key: one press,
    /// in the modifier position, and one release. Moving it from one form to the other changes
    /// nothing, and a modifier reported only in a slot is still a modifier. The usage after the
    /// last modifier, 0xe8, is an ordinary key.
    #[test]
    fn a_modifier_in_a_key_slot_is_the_same_modifier() {
        let both = report(0x02, &[0xe1, 0x04]); // left shift as a bit and as a usage, then a
        assert_eq!(
            usages(&BootReport::RELEASED, &both),
            [(0xe1, true), (0x04, true)]
        );
        assert_eq!(
            usages(&both, &BootReport::RELEASED),
            [(0xe1, false), (0x04, false)]
        );
        assert_eq!(usages(&report(0x02, &[]), &report(0, &[0xe1])), []);
        assert_eq!(
            usages(&BootReport::RELEASED, &report(0, &[0xe7])),
            [(0xe7, true)]
        );
        assert_eq!(
            usages(&BootReport::RELEASED, &report(0, &[0xe8])),
            [(0xe8, true)]
        );
    }

    /// A device that reports one usage in two slots of the earlier report releases it once.
    #[test]
    fn a_duplicated_usage_releases_once() {
        assert_eq!(
            difference(&report(0, &[0x04, 0x04]), &BootReport::RELEASED),
            [(30, false)]
        );
    }
}
