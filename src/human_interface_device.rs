//! **Any human interface device** (Human Interface Device (HID) class definition 1.11 sections
//! 5, 6 and 7.1): the interface, its class descriptor, and the report descriptor that says what
//! its reports hold.
//!
//! [`boot_keyboard`](crate::boot_keyboard) and [`boot_mouse`](crate::boot_mouse) read the two
//! report layouts the boot protocol fixes in advance. Every other human interface device (a
//! tablet, a game controller, a keyboard's media keys, a mouse past its first three buttons)
//! describes its reports in a report descriptor, which the host reads with `GET_DESCRIPTOR` and
//! parses before it can read a report. This module does both halves of that:
//!
//! - [`find_human_interface_device`] matches an interface of class 3 at alternate setting 0, at
//!   any subclass and protocol, on the chapter 9 [`ConfigurationWalk`]. It reads the interface's
//!   class descriptor for the report descriptor's length and finds the interrupt `IN` endpoint the
//!   reports arrive on. [`get_report_descriptor`] builds the request that fetches the report
//!   descriptor.
//! - [`items`] reads a report descriptor one item at a time (section 6.2.2), and [`main_items`]
//!   keeps the global and local state the items carry (sections 6.2.2.7 and 6.2.2.8) and yields
//!   each main item (section 6.2.2.4) with that state applied: each field of a report as a
//!   [`ReportField`], and the collections that group them.
//!
//! The class requests a boot interface takes apply to any human interface device, so this module
//! does not build them again: [`set_idle_forever`] in [`boot_keyboard`](crate::boot_keyboard)
//! builds `SET_IDLE` for any interface.
//!
//! [`set_idle_forever`]: crate::boot_keyboard::set_idle_forever

use crate::boot_keyboard::CLASS_HUMAN_INTERFACE_DEVICE;
use crate::descriptor::{
    ConfigurationWalk, DescriptorError, EndpointDescriptor, InterfaceDescriptor, TransferType,
    WalkedDescriptor,
};
use crate::request::{Direction, Recipient, RequestKind, RequestType, SetupPacket};

/// The class descriptor type of the human interface device descriptor (HID 1.11 section 7.1,
/// `HID` in its table of class descriptor types). It follows the interface descriptor, and names
/// the report descriptor's length.
#[doc(alias = "HID")]
pub const HUMAN_INTERFACE_DEVICE_DESCRIPTOR: u8 = 0x21;

/// The class descriptor type of the report descriptor (HID 1.11 section 7.1, `Report`). A host
/// fetches it with a `GET_DESCRIPTOR` to the interface, as [`get_report_descriptor`] builds.
pub const REPORT_DESCRIPTOR: u8 = 0x22;

/// The `GET_DESCRIPTOR` request code (USB 2.0 Table 9-4), which HID 1.11 section 7.1.1 reuses
/// with the interface as recipient.
const GET_DESCRIPTOR: u8 = 6;

/// How many explicit usages one main item may carry here. The specification sets no bound; this
/// is this module's, so its state has a fixed size. A device that names more usages for one
/// field than this is refused with [`ReportDescriptorError::TooManyUsages`] rather than read in
/// part.
pub const MAXIMUM_USAGES: usize = 32;

/// How deep collections may nest here. The specification sets no bound; this is this module's,
/// so its state has a fixed size.
pub const MAXIMUM_COLLECTION_DEPTH: usize = 16;

/// How many global states `Push` may save at once here (HID 1.11 section 6.2.2.7 sets no bound).
pub const MAXIMUM_PUSH_DEPTH: usize = 4;

/// The collection type of a physical collection (HID 1.11 section 6.2.2.6): data collected at
/// one point, such as one sensor's axes.
pub const COLLECTION_PHYSICAL: u8 = 0x00;
/// The collection type of an application collection (HID 1.11 section 6.2.2.6): what a host
/// treats as one device, such as the mouse or the keyboard inside a composite device.
pub const COLLECTION_APPLICATION: u8 = 0x01;
/// The collection type of a logical collection (HID 1.11 section 6.2.2.6): items that belong
/// together, such as a buffer and its byte count.
pub const COLLECTION_LOGICAL: u8 = 0x02;
/// The collection type of a report collection (HID 1.11 section 6.2.2.6).
pub const COLLECTION_REPORT: u8 = 0x03;
/// The collection type of a named array (HID 1.11 section 6.2.2.6).
pub const COLLECTION_NAMED_ARRAY: u8 = 0x04;
/// The collection type of a usage switch (HID 1.11 section 6.2.2.6).
pub const COLLECTION_USAGE_SWITCH: u8 = 0x05;
/// The collection type of a usage modifier (HID 1.11 section 6.2.2.6).
pub const COLLECTION_USAGE_MODIFIER: u8 = 0x06;

/// Bit 0 of a field's flags (HID 1.11 section 6.2.2.5): set for a constant field, padding the
/// host reads past; clear for data.
pub const FLAG_CONSTANT: u32 = 0x1;
/// Bit 1 of a field's flags (HID 1.11 section 6.2.2.5): set for a variable field, one value per
/// usage; clear for an array, whose values are the usages that are active.
pub const FLAG_VARIABLE: u32 = 0x2;
/// Bit 2 of a field's flags (HID 1.11 section 6.2.2.5): set for a relative value, a change since
/// the last report; clear for an absolute one.
pub const FLAG_RELATIVE: u32 = 0x4;

/// The prefix byte of a long item (HID 1.11 section 6.2.2.3): size code 2, type 3, tag 15.
const LONG_ITEM_PREFIX: u8 = 0xfe;

// Main item tags (HID 1.11 section 6.2.2.4).
/// The tag of an `Input` main item.
const INPUT: u8 = 0x8;
/// The tag of an `Output` main item.
const OUTPUT: u8 = 0x9;
/// The tag of a `Collection` main item.
const COLLECTION: u8 = 0xa;
/// The tag of a `Feature` main item.
const FEATURE: u8 = 0xb;
/// The tag of an `End Collection` main item.
const END_COLLECTION: u8 = 0xc;

// Global item tags (HID 1.11 section 6.2.2.7).
/// The tag of `Usage Page`.
const USAGE_PAGE: u8 = 0x0;
/// The tag of `Logical Minimum`.
const LOGICAL_MINIMUM: u8 = 0x1;
/// The tag of `Logical Maximum`.
const LOGICAL_MAXIMUM: u8 = 0x2;
/// The tag of `Physical Minimum`.
const PHYSICAL_MINIMUM: u8 = 0x3;
/// The tag of `Physical Maximum`.
const PHYSICAL_MAXIMUM: u8 = 0x4;
/// The tag of `Unit Exponent`.
const UNIT_EXPONENT: u8 = 0x5;
/// The tag of `Unit`.
const UNIT: u8 = 0x6;
/// The tag of `Report Size`, the bits each value takes.
const REPORT_SIZE_BITS: u8 = 0x7;
/// The tag of `Report ID`.
const REPORT_ID: u8 = 0x8;
/// The tag of `Report Count`.
const REPORT_COUNT: u8 = 0x9;
/// The tag of `Push`.
const PUSH: u8 = 0xa;
/// The tag of `Pop`.
const POP: u8 = 0xb;

// Local item tags (HID 1.11 section 6.2.2.8).
/// The tag of `Usage`.
const USAGE: u8 = 0x0;
/// The tag of `Usage Minimum`.
const USAGE_MINIMUM: u8 = 0x1;
/// The tag of `Usage Maximum`.
const USAGE_MAXIMUM: u8 = 0x2;
/// The tag of `Designator Index`, the first of the designator and string items this module
/// reads past.
const DESIGNATOR_INDEX: u8 = 0x3;
/// The tag of `Designator Maximum`.
const DESIGNATOR_MAXIMUM: u8 = 0x5;
/// The tag of `String Index`.
const STRING_INDEX: u8 = 0x7;
/// The tag of `String Maximum`, the last of the designator and string items.
const STRING_MAXIMUM: u8 = 0x9;

/// **Why no human interface device was found.** Each names the fact a person at the bench needs.
///
/// A later release may add a refusal, or a field to one, so a `match` on it ends in a wildcard
/// arm and a pattern on a variant's fields ends in `..`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum HumanInterfaceDeviceError {
    /// The configuration itself was refused, before a device was found.
    Descriptor(DescriptorError),
    /// The configuration has no interface of class 3 at alternate setting 0.
    NoHumanInterfaceDevice,
    /// A human interface device interface whose class descriptor names no report descriptor, or
    /// one of length zero, or that has no class descriptor at all. Without it the host cannot
    /// read a report.
    #[non_exhaustive]
    MissingReportDescriptor {
        /// The interface that had none.
        interface: u8,
    },
    /// A human interface device interface with no interrupt `IN` endpoint numbered above 0 with
    /// packets of at least a byte, which section 4.4 requires of every one.
    #[non_exhaustive]
    MissingInterruptIn {
        /// The interface that had none.
        interface: u8,
    },
}

impl From<DescriptorError> for HumanInterfaceDeviceError {
    /// The configuration's own refusal, as [`HumanInterfaceDeviceError::Descriptor`].
    fn from(refusal: DescriptorError) -> HumanInterfaceDeviceError {
        HumanInterfaceDeviceError::Descriptor(refusal)
    }
}

/// One line in lower case with no closing period, naming the field a variant carries. A refused
/// configuration prints as its [`DescriptorError`] does.
impl core::fmt::Display for HumanInterfaceDeviceError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Descriptor(refusal) => refusal.fmt(f),
            Self::NoHumanInterfaceDevice => {
                f.write_str("no human interface device interface in the configuration")
            }
            Self::MissingReportDescriptor { interface } => write!(
                f,
                "human interface device interface {interface} names no report descriptor"
            ),
            Self::MissingInterruptIn { interface } => write!(
                f,
                "human interface device interface {interface} has no interrupt in endpoint"
            ),
        }
    }
}

/// A refused configuration prints as its own refusal, so `source` is `None` for every variant
/// and the message is not printed twice.
impl core::error::Error for HumanInterfaceDeviceError {}

/// **A human interface device, where its report descriptor is, and where its reports arrive.**
/// Only [`find_human_interface_device`] builds one, and a later release may add a field, so a
/// pattern on it ends in `..`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct HumanInterfaceDevice {
    /// The `bConfigurationValue` to select with `SET_CONFIGURATION`.
    pub configuration: u8,
    /// The interface number, for [`get_report_descriptor`] and the class requests.
    pub interface: u8,
    /// The interface's subclass: 1 when it also offers the boot protocol, else 0 (section 4.2).
    pub subclass: u8,
    /// The interface's protocol: 1 for a boot keyboard, 2 for a boot mouse, else 0 (section 4.3).
    pub protocol: u8,
    /// The report descriptor's length in bytes (`wDescriptorLength` of its entry in the class
    /// descriptor), at least 1: the `length` to ask [`get_report_descriptor`] for.
    #[doc(alias = "wDescriptorLength")]
    pub report_descriptor_bytes: u16,
    /// The interrupt `IN` endpoint's number and direction (`0x81` for endpoint 1 `IN`).
    pub endpoint: u8,
    /// The endpoint's packet size in bytes (`wMaxPacketSize` bits 10:0), at least 1.
    pub maximum_packet_bytes: u16,
    /// `bInterval` as the device sent it.
    pub interval: u8,
}

/// Whether `interface` is a human interface device at alternate setting 0.
fn is_human_interface_device(interface: &InterfaceDescriptor) -> bool {
    interface.alternate_setting == 0 && interface.class == CLASS_HUMAN_INTERFACE_DEVICE
}

/// Whether `endpoint` can carry a human interface device's input reports: interrupt `IN`,
/// numbered above 0, with packets of at least a byte.
fn is_report_endpoint(endpoint: &EndpointDescriptor) -> bool {
    endpoint.transfer_type() == TransferType::Interrupt
        && endpoint.direction() == Direction::DeviceToHost
        && endpoint.number() != 0
        && endpoint.maximum_packet_bytes != 0
}

/// The report descriptor's length from a class descriptor of type
/// [`HUMAN_INTERFACE_DEVICE_DESCRIPTOR`] (HID 1.11 section 6.2.1): byte 5 counts the class
/// descriptors that follow from byte 6, three bytes each (a type, then a length), and the first
/// one of type [`REPORT_DESCRIPTOR`] with a length above 0 is the answer.
fn report_descriptor_bytes(descriptor: &[u8]) -> Option<u16> {
    let count = usize::from(*descriptor.get(5)?);
    let mut at = 6;
    for _ in 0..count {
        let entry = descriptor.get(at..at + 3)?;
        if entry[0] == REPORT_DESCRIPTOR {
            let length = u16::from_le_bytes([entry[1], entry[2]]);
            return (length != 0).then_some(length);
        }
        at += 3;
    }
    None
}

/// What the match learned about the interface it is reading.
#[derive(Clone, Copy)]
struct Candidate {
    interface: InterfaceDescriptor,
    report_descriptor_bytes: Option<u16>,
    endpoint: Option<EndpointDescriptor>,
}

impl Candidate {
    /// Why this interface, now over, did not match.
    fn refusal(&self) -> HumanInterfaceDeviceError {
        let interface = self.interface.number;
        match self.report_descriptor_bytes {
            None => HumanInterfaceDeviceError::MissingReportDescriptor { interface },
            Some(_) => HumanInterfaceDeviceError::MissingInterruptIn { interface },
        }
    }
}

/// **Find the first human interface device in a configuration**: an interface of class 3 at
/// alternate setting 0, at any subclass and protocol, whose class descriptor names a report
/// descriptor and which has an interrupt `IN` endpoint numbered above 0. The class descriptor
/// comes between the interface and its endpoints (section 7.1), but a device that sends it after
/// the endpoint is read too. An interface lacking either is passed over for a later one, and an
/// interface at another alternate setting is not read. The match answers as soon as one
/// interface has both, so a later defect is never read.
///
/// # Errors
///
/// [`HumanInterfaceDeviceError::Descriptor`] for what [`ConfigurationWalk`] refuses. With none
/// found: the refusal of the last human interface device interface,
/// [`HumanInterfaceDeviceError::MissingReportDescriptor`] or
/// [`HumanInterfaceDeviceError::MissingInterruptIn`], else
/// [`HumanInterfaceDeviceError::NoHumanInterfaceDevice`].
///
/// # Examples
///
/// The configuration of QEMU's `usb-tablet`, as a Linux guest read it. A tablet reports absolute
/// positions and offers no boot protocol, so only its report descriptor says what it sends:
/// ```
/// use universal_serial_bus_host::human_interface_device::{
///     HumanInterfaceDeviceError, find_human_interface_device,
/// };
///
/// # fn main() -> Result<(), HumanInterfaceDeviceError> {
/// let configuration = [
///     9, 2, 34, 0, 1, 1, 7, 0xa0, 50, // configuration 1, 34 bytes, one interface
///     9, 4, 0, 0, 1, 3, 0, 0, 0, // interface 0: class 3, no boot protocol, one endpoint
///     9, 0x21, 1, 0, 0, 1, 0x22, 74, 0, // its class descriptor: a 74-byte report descriptor
///     7, 5, 0x81, 3, 8, 0, 4, // endpoint 1 `IN`, interrupt, 8 bytes
/// ];
/// let tablet = find_human_interface_device(&configuration)?;
/// assert_eq!((tablet.interface, tablet.subclass, tablet.protocol), (0, 0, 0));
/// assert_eq!(tablet.report_descriptor_bytes, 74);
/// assert_eq!((tablet.endpoint, tablet.maximum_packet_bytes), (0x81, 8));
/// # Ok(())
/// # }
/// ```
pub fn find_human_interface_device(
    configuration: &[u8],
) -> Result<HumanInterfaceDevice, HumanInterfaceDeviceError> {
    let walk = ConfigurationWalk::new(configuration)?;
    let header = walk.header();
    let mut candidate: Option<Candidate> = None;
    let mut refusal = HumanInterfaceDeviceError::NoHumanInterfaceDevice;

    for descriptor in walk {
        match descriptor? {
            WalkedDescriptor::Interface(interface) => {
                if let Some(over) = candidate {
                    refusal = over.refusal();
                }
                candidate = is_human_interface_device(&interface).then_some(Candidate {
                    interface,
                    report_descriptor_bytes: None,
                    endpoint: None,
                });
            }
            WalkedDescriptor::Other(bytes)
                if bytes.get(1) == Some(&HUMAN_INTERFACE_DEVICE_DESCRIPTOR) =>
            {
                if let Some(reading) = candidate.as_mut() {
                    reading.report_descriptor_bytes = reading
                        .report_descriptor_bytes
                        .or(report_descriptor_bytes(bytes));
                }
            }
            WalkedDescriptor::Endpoint { endpoint, .. } if is_report_endpoint(&endpoint) => {
                if let Some(reading) = candidate.as_mut() {
                    reading.endpoint = reading.endpoint.or(Some(endpoint));
                }
            }
            // Any other endpoint, string and vendor descriptors, interface associations,
            // `SuperSpeed` companions: none of them changes where the reports arrive.
            _ => {}
        }
        if let Some(Candidate {
            interface,
            report_descriptor_bytes: Some(report_descriptor_bytes),
            endpoint: Some(endpoint),
        }) = candidate
        {
            return Ok(HumanInterfaceDevice {
                configuration: header.value,
                interface: interface.number,
                subclass: interface.subclass,
                protocol: interface.protocol,
                report_descriptor_bytes,
                endpoint: endpoint.number_and_direction,
                maximum_packet_bytes: endpoint.maximum_packet_bytes,
                interval: endpoint.interval,
            });
        }
    }
    Err(candidate.map_or(refusal, |over| over.refusal()))
}

/// **`GET_DESCRIPTOR` of the report descriptor, from `interface`** (HID 1.11 section 7.1.1): at
/// most `length` bytes, which is [`HumanInterfaceDevice::report_descriptor_bytes`].
///
/// # Examples
///
/// The request a Linux guest sent QEMU's `usb-mouse` for its 52-byte report descriptor:
/// ```
/// use universal_serial_bus_host::human_interface_device::get_report_descriptor;
///
/// let packet = get_report_descriptor(0, 52);
/// assert_eq!(packet.to_le_bytes(), [0x81, 6, 0, 0x22, 0, 0, 52, 0]);
/// ```
pub const fn get_report_descriptor(interface: u8, length: u16) -> SetupPacket {
    SetupPacket {
        request_type: RequestType::new(
            Direction::DeviceToHost,
            RequestKind::Standard,
            Recipient::Interface,
        ),
        request: GET_DESCRIPTOR,
        value: (REPORT_DESCRIPTOR as u16) << 8,
        index: interface as u16,
        length,
    }
}

/// **Why a report descriptor was refused.** `offset` is where the refused item starts, in bytes
/// from the start of the report descriptor.
///
/// A later release may add a refusal, or a field to one, so a `match` on it ends in a wildcard
/// arm and a pattern on a variant's fields ends in `..`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum ReportDescriptorError {
    /// The item's data runs past the end of the report descriptor.
    #[non_exhaustive]
    Truncated {
        /// Where the item starts.
        offset: usize,
    },
    /// An item this module does not read: a long item (section 6.2.2.3, which defines none), an
    /// item of the reserved type 3, a tag the specification reserves, or a `Delimiter`, whose
    /// alternative usages this module does not choose between.
    #[non_exhaustive]
    UnsupportedItem {
        /// Where the item starts.
        offset: usize,
    },
    /// A `Report ID` of 0, which section 6.2.2.7 reserves, or above 255, which a report's first
    /// byte cannot hold.
    #[non_exhaustive]
    InvalidReportId {
        /// Where the item starts.
        offset: usize,
    },
    /// More than [`MAXIMUM_USAGES`] `Usage` items before one main item.
    #[non_exhaustive]
    TooManyUsages {
        /// Where the usage past the bound starts.
        offset: usize,
    },
    /// A `Collection` nested deeper than [`MAXIMUM_COLLECTION_DEPTH`].
    #[non_exhaustive]
    CollectionTooDeep {
        /// Where the item starts.
        offset: usize,
    },
    /// An `End Collection` with no collection open.
    #[non_exhaustive]
    EndWithoutCollection {
        /// Where the item starts.
        offset: usize,
    },
    /// The report descriptor ended with a collection still open.
    UnclosedCollection,
    /// A `Push` with [`MAXIMUM_PUSH_DEPTH`] global states already saved.
    #[non_exhaustive]
    PushTooDeep {
        /// Where the item starts.
        offset: usize,
    },
    /// A `Pop` with no global state saved.
    #[non_exhaustive]
    PopWithoutPush {
        /// Where the item starts.
        offset: usize,
    },
    /// A `Collection` whose type does not fit the one byte section 6.2.2.6 gives it.
    #[non_exhaustive]
    InvalidCollectionType {
        /// Where the item starts.
        offset: usize,
    },
}

/// One line in lower case with no closing period, naming the offset where it applies.
impl core::fmt::Display for ReportDescriptorError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Truncated { offset } => {
                write!(f, "the item at byte {offset} runs past the end")
            }
            Self::UnsupportedItem { offset } => {
                write!(f, "the item at byte {offset} is not one this parser reads")
            }
            Self::InvalidReportId { offset } => {
                write!(f, "the report id at byte {offset} is not between 1 and 255")
            }
            Self::TooManyUsages { offset } => write!(
                f,
                "the usage at byte {offset} is past the {MAXIMUM_USAGES} one main item may carry"
            ),
            Self::CollectionTooDeep { offset } => write!(
                f,
                "the collection at byte {offset} nests deeper than {MAXIMUM_COLLECTION_DEPTH}"
            ),
            Self::EndWithoutCollection { offset } => {
                write!(
                    f,
                    "the end collection at byte {offset} closes no collection"
                )
            }
            Self::UnclosedCollection => f.write_str("a collection is still open at the end"),
            Self::PushTooDeep { offset } => write!(
                f,
                "the push at byte {offset} is past the {MAXIMUM_PUSH_DEPTH} saved states allowed"
            ),
            Self::PopWithoutPush { offset } => {
                write!(f, "the pop at byte {offset} has no saved state to restore")
            }
            Self::InvalidCollectionType { offset } => {
                write!(
                    f,
                    "the collection type at byte {offset} does not fit a byte"
                )
            }
        }
    }
}

/// None of the refusals wraps another, so `source` is `None` for every variant.
impl core::error::Error for ReportDescriptorError {}

/// **The type of an item** (HID 1.11 section 6.2.2.2, `bType`), or a long item.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ItemType {
    /// Type 0: a main item, which defines a field or opens or closes a collection.
    Main,
    /// Type 1: a global item, whose value holds until another item of its tag replaces it.
    Global,
    /// Type 2: a local item, whose value holds until the next main item.
    Local,
    /// Type 3, which section 6.2.2.2 reserves.
    Reserved,
    /// A long item (section 6.2.2.3): prefix `0xfe`, then a data length and a tag.
    Long,
}

/// **One item of a report descriptor** (HID 1.11 section 6.2.2), as [`items`] reads it. Only
/// [`items`] builds one, and a later release may add a field, so a pattern on it ends in `..`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct Item<'a> {
    /// Where the item starts, in bytes from the start of the report descriptor.
    pub offset: usize,
    /// Its type.
    pub item_type: ItemType,
    /// Its tag: bits 7:4 of the prefix for a short item, the third byte for a long one.
    pub tag: u8,
    /// Its data: 0, 1, 2 or 4 bytes for a short item, up to 255 for a long one.
    pub data: &'a [u8],
}

impl Item<'_> {
    /// The data as an unsigned little-endian number, or `None` for data longer than four bytes,
    /// which only a long item has.
    ///
    /// # Examples
    ///
    /// ```
    /// use universal_serial_bus_host::human_interface_device::items;
    ///
    /// // `Logical Maximum`, one byte: 0xff.
    /// let item = items(&[0x25, 0xff]).next().unwrap().unwrap();
    /// assert_eq!(item.unsigned(), Some(255));
    /// assert_eq!(item.signed(), Some(-1));
    /// ```
    pub fn unsigned(&self) -> Option<u32> {
        let data = self.data;
        if data.len() > 4 {
            return None;
        }
        // Written without a loop or a copy, which the proofs would unroll.
        let byte = |index: usize| data.get(index).copied().unwrap_or(0);
        Some(u32::from_le_bytes([byte(0), byte(1), byte(2), byte(3)]))
    }

    /// The data as a signed little-endian number, its top bit extended (section 6.2.2.7), or
    /// `None` for data longer than four bytes.
    pub fn signed(&self) -> Option<i32> {
        let unsigned = self.unsigned()?;
        Some(match self.data.len() {
            1 => i32::from(unsigned as u8 as i8),
            2 => i32::from(unsigned as u16 as i16),
            _ => unsigned as i32,
        })
    }
}

/// **The items of a report descriptor**, in order, as [`items`] reads them. After a refusal it
/// yields nothing more.
#[derive(Debug, Clone)]
pub struct Items<'a> {
    bytes: &'a [u8],
    at: usize,
}

/// **Read a report descriptor one item at a time** (HID 1.11 section 6.2.2). A short item is a
/// prefix byte (bits 1:0 the data size code, 0, 1, 2 or 4 bytes; bits 3:2 the type; bits 7:4 the
/// tag) and its data. A long item is the prefix `0xfe`, a data length, a tag and its data.
///
/// # Examples
///
/// ```
/// use universal_serial_bus_host::human_interface_device::{ItemType, items};
///
/// // `Usage Page (Generic Desktop)`, then `Usage (Mouse)`.
/// let mut read = items(&[0x05, 0x01, 0x09, 0x02]);
/// let first = read.next().unwrap().unwrap();
/// assert_eq!((first.offset, first.item_type, first.tag, first.data), (0, ItemType::Global, 0, &[1][..]));
/// let second = read.next().unwrap().unwrap();
/// assert_eq!((second.offset, second.item_type, second.data), (2, ItemType::Local, &[2][..]));
/// assert!(read.next().is_none());
/// ```
pub fn items(report_descriptor: &[u8]) -> Items<'_> {
    Items {
        bytes: report_descriptor,
        at: 0,
    }
}

impl<'a> Iterator for Items<'a> {
    type Item = Result<Item<'a>, ReportDescriptorError>;

    fn next(&mut self) -> Option<Self::Item> {
        let offset = self.at;
        let rest = self.bytes.get(offset..)?;
        let prefix = *rest.first()?;
        let (item_type, tag, header_bytes, data_bytes) = if prefix == LONG_ITEM_PREFIX {
            match rest.get(1..3) {
                Some(&[length, tag]) => (ItemType::Long, tag, 3, usize::from(length)),
                _ => (ItemType::Long, 0, 3, 0),
            }
        } else {
            let item_type = match (prefix >> 2) & 3 {
                0 => ItemType::Main,
                1 => ItemType::Global,
                2 => ItemType::Local,
                _ => ItemType::Reserved,
            };
            let data_bytes = match prefix & 3 {
                3 => 4,
                code => usize::from(code),
            };
            (item_type, prefix >> 4, 1, data_bytes)
        };
        let end = header_bytes + data_bytes;
        match rest.get(header_bytes..end) {
            Some(data) => {
                self.at = offset + end;
                Some(Ok(Item {
                    offset,
                    item_type,
                    tag,
                    data,
                }))
            }
            None => {
                self.at = self.bytes.len();
                Some(Err(ReportDescriptorError::Truncated { offset }))
            }
        }
    }
}

impl core::iter::FusedIterator for Items<'_> {}

/// **A usage** (HID 1.11 section 5.5): a usage page and a usage within it, which together say
/// what a value means (page 1 usage 0x30 is the X axis of a generic desktop device).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Usage {
    /// The usage page, from the `Usage Page` in effect at the main item, or the top half of a
    /// four-byte usage.
    pub page: u16,
    /// The usage within the page.
    pub id: u16,
}

/// The kind of a field: which main item defined it (HID 1.11 section 6.2.2.4).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FieldKind {
    /// `Input`: in the reports the device sends.
    Input,
    /// `Output`: in the reports the host sends, such as a keyboard's lights.
    Output,
    /// `Feature`: in the reports either side reads or writes with a control request.
    Feature,
}

/// **One field of a report**: an `Input`, `Output` or `Feature` main item with the global and
/// local state in effect at it (HID 1.11 sections 6.2.2.4 to 6.2.2.8). A field is `report_count`
/// values of `report_size_bits` bits each, packed least significant bit first after the fields
/// before it in the same report. Only [`main_items`] builds one, and a later release may add a
/// field, so a pattern on it ends in `..`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct ReportField {
    /// Which main item it is.
    pub kind: FieldKind,
    /// The main item's data, [`FLAG_CONSTANT`], [`FLAG_VARIABLE`], [`FLAG_RELATIVE`] and the
    /// rest of section 6.2.2.5.
    pub flags: u32,
    /// The report it belongs to: `None` for a device that numbers no reports, else the first
    /// byte of each report it is in.
    pub report_id: Option<u8>,
    /// How many bits one value takes (`Report Size`).
    pub report_size_bits: u32,
    /// How many values the field holds (`Report Count`).
    pub report_count: u32,
    /// The least value a data field reports (`Logical Minimum`).
    pub logical_minimum: i64,
    /// The greatest value a data field reports (`Logical Maximum`). When `logical_minimum` is
    /// not negative, the maximum is read unsigned, as Linux and Windows read it, since devices
    /// write 0 to 255 as `15 00 25 ff`.
    pub logical_maximum: i64,
    /// `Physical Minimum`, the physical value `logical_minimum` stands for.
    pub physical_minimum: i64,
    /// `Physical Maximum`, read unsigned when `physical_minimum` is not negative.
    pub physical_maximum: i64,
    /// `Unit Exponent`: a value 0 to 15 is the four-bit signed number section 6.2.2.7 describes.
    pub unit_exponent: i32,
    /// `Unit`, the system and the powers of each base unit, as section 6.2.2.7 encodes them.
    pub unit: u32,
    /// The first usage of a `Usage Minimum` to `Usage Maximum` range, if the item had one.
    pub usage_minimum: Option<Usage>,
    /// The last usage of that range.
    pub usage_maximum: Option<Usage>,
    usages: [Usage; MAXIMUM_USAGES],
    usage_count: u8,
}

impl ReportField {
    /// The explicit usages, in the order the `Usage` items came: one per value for a variable
    /// field, the values an array field may report for an array one.
    pub fn usages(&self) -> &[Usage] {
        self.usages
            .get(..usize::from(self.usage_count))
            .unwrap_or_default()
    }

    /// Whether the field is constant: padding, not data ([`FLAG_CONSTANT`]).
    pub fn is_constant(&self) -> bool {
        self.flags & FLAG_CONSTANT != 0
    }

    /// Whether the field is variable: one value per usage ([`FLAG_VARIABLE`]).
    pub fn is_variable(&self) -> bool {
        self.flags & FLAG_VARIABLE != 0
    }

    /// Whether the values are relative: changes since the last report ([`FLAG_RELATIVE`]).
    pub fn is_relative(&self) -> bool {
        self.flags & FLAG_RELATIVE != 0
    }
}

/// **One main item**, with the state in effect at it, as [`main_items`] yields it. A later
/// release may add a kind, so a `match` on it ends in a wildcard arm.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum MainItem {
    /// An `Input`, `Output` or `Feature` item.
    Field(ReportField),
    /// A `Collection` opens.
    #[non_exhaustive]
    Collection {
        /// [`COLLECTION_APPLICATION`], [`COLLECTION_PHYSICAL`] and the rest of section 6.2.2.6;
        /// 0x80 to 0xff are the vendor's.
        collection_type: u8,
        /// Its usage: the first `Usage` before it, else its `Usage Minimum`.
        usage: Option<Usage>,
    },
    /// The innermost open collection closes.
    EndCollection,
}

/// A usage item's value before the main item gives it a page.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct PendingUsage {
    value: u32,
    /// A four-byte usage carries its own page in its top half.
    extended: bool,
}

impl PendingUsage {
    fn from_item(item: &Item<'_>) -> PendingUsage {
        PendingUsage {
            value: item.unsigned().unwrap_or(0),
            extended: item.data.len() == 4,
        }
    }

    /// The usage, with `page` unless the item carried its own (section 6.2.2.8).
    fn resolve(self, page: u16) -> Usage {
        let [low, high] = [self.value as u16, (self.value >> 16) as u16];
        Usage {
            page: if self.extended { high } else { page },
            id: low,
        }
    }
}

/// The global state (HID 1.11 section 6.2.2.7).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct Globals {
    usage_page: u16,
    logical_minimum: i64,
    logical_maximum: i64,
    physical_minimum: i64,
    physical_maximum: i64,
    unit_exponent: i32,
    unit: u32,
    report_size_bits: u32,
    report_id: Option<u8>,
    report_count: u32,
}

/// The local state (HID 1.11 section 6.2.2.8), which each main item clears.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct Locals {
    usages: [PendingUsage; MAXIMUM_USAGES],
    usage_count: usize,
    usage_minimum: Option<PendingUsage>,
    usage_maximum: Option<PendingUsage>,
}

/// **The main items of a report descriptor**, as [`main_items`] reads them. After a refusal it
/// yields nothing more.
#[derive(Debug, Clone)]
pub struct MainItems<'a> {
    items: Items<'a>,
    globals: Globals,
    saved: [Globals; MAXIMUM_PUSH_DEPTH],
    saved_count: usize,
    locals: Locals,
    collection_depth: usize,
    finished: bool,
}

/// **Parse a report descriptor into its main items** (HID 1.11 section 6.2.2): each field with
/// the global and local state in effect at it, and the collections around them. `Designator`
/// and `String` local items are read past; the module does not report them.
///
/// A refusal ([`ReportDescriptorError`]) comes in place of the next main item, and ends the parse.
///
/// # Examples
///
/// The report descriptor of QEMU's `usb-mouse`, as a Linux guest read it:
/// ```
/// use universal_serial_bus_host::human_interface_device::{
///     COLLECTION_APPLICATION, MainItem, Usage, main_items,
/// };
///
/// let report_descriptor = [
///     0x05, 0x01, 0x09, 0x02, 0xa1, 0x01, // Generic Desktop, Mouse, Collection (Application)
///     0x09, 0x01, 0xa1, 0x00, // Pointer, Collection (Physical)
///     0x05, 0x09, 0x19, 0x01, 0x29, 0x05, 0x15, 0x00, 0x25, 0x01, // Button 1 to 5, 0 to 1
///     0x95, 0x05, 0x75, 0x01, 0x81, 0x02, // five 1-bit values, Input (Data, Variable)
///     0x95, 0x01, 0x75, 0x03, 0x81, 0x01, // three bits of padding, Input (Constant)
///     0x05, 0x01, 0x09, 0x30, 0x09, 0x31, 0x09, 0x38, // X, Y, Wheel
///     0x15, 0x81, 0x25, 0x7f, 0x75, 0x08, 0x95, 0x03, 0x81, 0x06, // -127 to 127, Relative
///     0xc0, 0xc0, // End Collection, End Collection
/// ];
/// let mut parse = main_items(&report_descriptor);
/// let Some(Ok(MainItem::Collection { collection_type, usage, .. })) = parse.next() else { panic!() };
/// assert_eq!(collection_type, COLLECTION_APPLICATION);
/// assert_eq!(usage, Some(Usage { page: 1, id: 2 }));
/// let fields: Vec<_> = parse
///     .filter_map(|item| match item {
///         Ok(MainItem::Field(field)) => Some(field),
///         _ => None,
///     })
///     .collect();
/// assert_eq!(fields.len(), 3);
/// assert_eq!((fields[2].report_size_bits, fields[2].report_count), (8, 3));
/// assert_eq!((fields[2].logical_minimum, fields[2].logical_maximum), (-127, 127));
/// assert!(fields[2].is_relative());
/// ```
pub fn main_items(report_descriptor: &[u8]) -> MainItems<'_> {
    MainItems {
        items: items(report_descriptor),
        globals: Globals::default(),
        saved: [Globals::default(); MAXIMUM_PUSH_DEPTH],
        saved_count: 0,
        locals: Locals::default(),
        collection_depth: 0,
        finished: false,
    }
}

/// A maximum read signed when its minimum is negative, else unsigned (see
/// [`ReportField::logical_maximum`]).
fn maximum(item: &Item<'_>, minimum: i64) -> i64 {
    if minimum < 0 {
        i64::from(item.signed().unwrap_or(0))
    } else {
        i64::from(item.unsigned().unwrap_or(0))
    }
}

impl MainItems<'_> {
    /// Apply a global item to the state.
    fn global(&mut self, item: &Item<'_>) -> Result<(), ReportDescriptorError> {
        let offset = item.offset;
        let unsigned = item.unsigned().unwrap_or(0);
        let signed = i64::from(item.signed().unwrap_or(0));
        let globals = &mut self.globals;
        match item.tag {
            USAGE_PAGE => globals.usage_page = unsigned as u16,
            LOGICAL_MINIMUM => globals.logical_minimum = signed,
            LOGICAL_MAXIMUM => globals.logical_maximum = maximum(item, globals.logical_minimum),
            PHYSICAL_MINIMUM => globals.physical_minimum = signed,
            PHYSICAL_MAXIMUM => globals.physical_maximum = maximum(item, globals.physical_minimum),
            UNIT_EXPONENT if unsigned <= 0xf => {
                globals.unit_exponent = i32::from(((unsigned as u8) << 4) as i8 >> 4);
            }
            UNIT_EXPONENT => globals.unit_exponent = signed as i32,
            UNIT => globals.unit = unsigned,
            REPORT_SIZE_BITS => globals.report_size_bits = unsigned,
            REPORT_ID => match u8::try_from(unsigned) {
                Ok(id) if id != 0 => globals.report_id = Some(id),
                _ => return Err(ReportDescriptorError::InvalidReportId { offset }),
            },
            REPORT_COUNT => globals.report_count = unsigned,
            PUSH => {
                let slot = self
                    .saved
                    .get_mut(self.saved_count)
                    .ok_or(ReportDescriptorError::PushTooDeep { offset })?;
                *slot = self.globals;
                self.saved_count += 1;
            }
            POP => {
                self.saved_count = self
                    .saved_count
                    .checked_sub(1)
                    .ok_or(ReportDescriptorError::PopWithoutPush { offset })?;
                self.globals = self.saved[self.saved_count];
            }
            _ => return Err(ReportDescriptorError::UnsupportedItem { offset }),
        }
        Ok(())
    }

    /// Apply a local item to the state.
    fn local(&mut self, item: &Item<'_>) -> Result<(), ReportDescriptorError> {
        let offset = item.offset;
        let locals = &mut self.locals;
        match item.tag {
            USAGE => {
                let slot = locals
                    .usages
                    .get_mut(locals.usage_count)
                    .ok_or(ReportDescriptorError::TooManyUsages { offset })?;
                *slot = PendingUsage::from_item(item);
                locals.usage_count += 1;
            }
            USAGE_MINIMUM => locals.usage_minimum = Some(PendingUsage::from_item(item)),
            USAGE_MAXIMUM => locals.usage_maximum = Some(PendingUsage::from_item(item)),
            DESIGNATOR_INDEX..=DESIGNATOR_MAXIMUM | STRING_INDEX..=STRING_MAXIMUM => {}
            _ => return Err(ReportDescriptorError::UnsupportedItem { offset }),
        }
        Ok(())
    }

    /// The field a main item of `kind` defines, with the state in effect.
    fn field(&self, kind: FieldKind, flags: u32) -> ReportField {
        let page = self.globals.usage_page;
        let locals = &self.locals;
        let mut usages = [Usage::default(); MAXIMUM_USAGES];
        for (usage, pending) in usages.iter_mut().zip(&locals.usages[..locals.usage_count]) {
            *usage = pending.resolve(page);
        }
        let globals = &self.globals;
        ReportField {
            kind,
            flags,
            report_id: globals.report_id,
            report_size_bits: globals.report_size_bits,
            report_count: globals.report_count,
            logical_minimum: globals.logical_minimum,
            logical_maximum: globals.logical_maximum,
            physical_minimum: globals.physical_minimum,
            physical_maximum: globals.physical_maximum,
            unit_exponent: globals.unit_exponent,
            unit: globals.unit,
            usage_minimum: locals.usage_minimum.map(|pending| pending.resolve(page)),
            usage_maximum: locals.usage_maximum.map(|pending| pending.resolve(page)),
            usages,
            usage_count: locals.usage_count as u8,
        }
    }

    /// The main item an item of type main is, with the state applied.
    fn main(&mut self, item: &Item<'_>) -> Result<MainItem, ReportDescriptorError> {
        let offset = item.offset;
        let flags = item.unsigned().unwrap_or(0);
        let main = match item.tag {
            INPUT | OUTPUT | FEATURE => {
                let kind = match item.tag {
                    INPUT => FieldKind::Input,
                    OUTPUT => FieldKind::Output,
                    _ => FieldKind::Feature,
                };
                // One call for the three kinds, so the proofs build one field, not three.
                MainItem::Field(self.field(kind, flags))
            }
            COLLECTION => {
                if self.collection_depth == MAXIMUM_COLLECTION_DEPTH {
                    return Err(ReportDescriptorError::CollectionTooDeep { offset });
                }
                let collection_type = u8::try_from(flags)
                    .map_err(|_| ReportDescriptorError::InvalidCollectionType { offset })?;
                let page = self.globals.usage_page;
                let locals = &self.locals;
                let first = locals.usages[..locals.usage_count].first().copied();
                self.collection_depth += 1;
                MainItem::Collection {
                    collection_type,
                    usage: first
                        .or(locals.usage_minimum)
                        .map(|pending| pending.resolve(page)),
                }
            }
            END_COLLECTION => {
                self.collection_depth = self
                    .collection_depth
                    .checked_sub(1)
                    .ok_or(ReportDescriptorError::EndWithoutCollection { offset })?;
                MainItem::EndCollection
            }
            _ => return Err(ReportDescriptorError::UnsupportedItem { offset }),
        };
        self.locals = Locals::default();
        Ok(main)
    }

    /// The next main item, having applied every global and local item before it.
    fn advance(&mut self) -> Option<Result<MainItem, ReportDescriptorError>> {
        loop {
            let item = match self.items.next() {
                Some(Ok(item)) => item,
                Some(Err(refusal)) => return Some(Err(refusal)),
                None => {
                    return (self.collection_depth != 0)
                        .then_some(Err(ReportDescriptorError::UnclosedCollection));
                }
            };
            let applied = match item.item_type {
                ItemType::Main => return Some(self.main(&item)),
                ItemType::Global => self.global(&item),
                ItemType::Local => self.local(&item),
                ItemType::Reserved | ItemType::Long => {
                    Err(ReportDescriptorError::UnsupportedItem {
                        offset: item.offset,
                    })
                }
            };
            if let Err(refusal) = applied {
                return Some(Err(refusal));
            }
        }
    }
}

impl Iterator for MainItems<'_> {
    type Item = Result<MainItem, ReportDescriptorError>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.finished {
            return None;
        }
        let next = self.advance();
        if !matches!(next, Some(Ok(_))) {
            self.finished = true;
        }
        next
    }
}

impl core::iter::FusedIterator for MainItems<'_> {}

#[cfg(test)]
mod tests {
    extern crate std;
    use std::string::ToString;
    use std::vec::Vec;

    use super::{
        COLLECTION_APPLICATION, COLLECTION_PHYSICAL, FieldKind, HumanInterfaceDevice,
        HumanInterfaceDeviceError, ItemType, MAXIMUM_COLLECTION_DEPTH, MAXIMUM_PUSH_DEPTH,
        MAXIMUM_USAGES, MainItem, ReportDescriptorError, ReportField, Usage,
        find_human_interface_device, get_report_descriptor, items, main_items,
    };
    use crate::descriptor::DescriptorError;

    /// QEMU's `usb-mouse` configuration, read from sysfs by a Linux 7.0 guest behind xHCI.
    const MOUSE_CONFIGURATION: [u8; 34] = [
        0x09, 0x02, 0x22, 0x00, 0x01, 0x01, 0x06, 0xa0, 0x32, //
        0x09, 0x04, 0x00, 0x00, 0x01, 0x03, 0x01, 0x02, 0x00, //
        0x09, 0x21, 0x01, 0x00, 0x00, 0x01, 0x22, 0x34, 0x00, //
        0x07, 0x05, 0x81, 0x03, 0x04, 0x00, 0x07,
    ];

    /// QEMU's `usb-tablet` configuration, from the same guest: no boot protocol.
    const TABLET_CONFIGURATION: [u8; 34] = [
        0x09, 0x02, 0x22, 0x00, 0x01, 0x01, 0x07, 0xa0, 0x32, //
        0x09, 0x04, 0x00, 0x00, 0x01, 0x03, 0x00, 0x00, 0x00, //
        0x09, 0x21, 0x01, 0x00, 0x00, 0x01, 0x22, 0x4a, 0x00, //
        0x07, 0x05, 0x81, 0x03, 0x08, 0x00, 0x04,
    ];

    /// QEMU's `usb-kbd` configuration, from the same guest: class definition 1.11.
    const KEYBOARD_CONFIGURATION: [u8; 34] = [
        0x09, 0x02, 0x22, 0x00, 0x01, 0x01, 0x08, 0xa0, 0x32, //
        0x09, 0x04, 0x00, 0x00, 0x01, 0x03, 0x01, 0x01, 0x00, //
        0x09, 0x21, 0x11, 0x01, 0x00, 0x01, 0x22, 0x3f, 0x00, //
        0x07, 0x05, 0x81, 0x03, 0x08, 0x00, 0x07,
    ];

    /// QEMU's `usb-mouse` report descriptor, 52 bytes, from the guest's `GET_DESCRIPTOR`.
    const MOUSE_REPORT_DESCRIPTOR: [u8; 52] = [
        0x05, 0x01, 0x09, 0x02, 0xa1, 0x01, 0x09, 0x01, 0xa1, 0x00, 0x05, 0x09, 0x19, 0x01, 0x29,
        0x05, 0x15, 0x00, 0x25, 0x01, 0x95, 0x05, 0x75, 0x01, 0x81, 0x02, 0x95, 0x01, 0x75, 0x03,
        0x81, 0x01, 0x05, 0x01, 0x09, 0x30, 0x09, 0x31, 0x09, 0x38, 0x15, 0x81, 0x25, 0x7f, 0x75,
        0x08, 0x95, 0x03, 0x81, 0x06, 0xc0, 0xc0,
    ];

    /// QEMU's `usb-tablet` report descriptor, 74 bytes: absolute X and Y of 0 to 32767.
    const TABLET_REPORT_DESCRIPTOR: [u8; 74] = [
        0x05, 0x01, 0x09, 0x02, 0xa1, 0x01, 0x09, 0x01, 0xa1, 0x00, 0x05, 0x09, 0x19, 0x01, 0x29,
        0x05, 0x15, 0x00, 0x25, 0x01, 0x95, 0x05, 0x75, 0x01, 0x81, 0x02, 0x95, 0x01, 0x75, 0x03,
        0x81, 0x01, 0x05, 0x01, 0x09, 0x30, 0x09, 0x31, 0x15, 0x00, 0x26, 0xff, 0x7f, 0x35, 0x00,
        0x46, 0xff, 0x7f, 0x75, 0x10, 0x95, 0x02, 0x81, 0x02, 0x05, 0x01, 0x09, 0x38, 0x15, 0x81,
        0x25, 0x7f, 0x35, 0x00, 0x45, 0x00, 0x75, 0x08, 0x95, 0x01, 0x81, 0x06, 0xc0, 0xc0,
    ];

    /// QEMU's `usb-kbd` report descriptor, 63 bytes: modifiers, a reserved byte, five lights as
    /// output, and six key slots.
    const KEYBOARD_REPORT_DESCRIPTOR: [u8; 63] = [
        0x05, 0x01, 0x09, 0x06, 0xa1, 0x01, 0x75, 0x01, 0x95, 0x08, 0x05, 0x07, 0x19, 0xe0, 0x29,
        0xe7, 0x15, 0x00, 0x25, 0x01, 0x81, 0x02, 0x95, 0x01, 0x75, 0x08, 0x81, 0x01, 0x95, 0x05,
        0x75, 0x01, 0x05, 0x08, 0x19, 0x01, 0x29, 0x05, 0x91, 0x02, 0x95, 0x01, 0x75, 0x03, 0x91,
        0x01, 0x95, 0x06, 0x75, 0x08, 0x15, 0x00, 0x25, 0xff, 0x05, 0x07, 0x19, 0x00, 0x29, 0xff,
        0x81, 0x00, 0xc0,
    ];

    fn usage(page: u16, id: u16) -> Usage {
        Usage { page, id }
    }

    /// Every main item, or the first refusal.
    fn parse(report_descriptor: &[u8]) -> Result<Vec<MainItem>, ReportDescriptorError> {
        main_items(report_descriptor).collect()
    }

    /// The fields alone, of a descriptor that must parse.
    fn fields(report_descriptor: &[u8]) -> Vec<ReportField> {
        parse(report_descriptor)
            .unwrap()
            .into_iter()
            .filter_map(|item| match item {
                MainItem::Field(field) => Some(field),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn the_three_captured_devices_are_found_with_their_report_descriptor_lengths() {
        let found = |configuration: &[u8]| -> HumanInterfaceDevice {
            find_human_interface_device(configuration).unwrap()
        };
        let mouse = found(&MOUSE_CONFIGURATION);
        assert_eq!((mouse.configuration, mouse.interface), (1, 0));
        assert_eq!((mouse.subclass, mouse.protocol), (1, 2));
        assert_eq!(mouse.report_descriptor_bytes, 52);
        assert_eq!((mouse.endpoint, mouse.maximum_packet_bytes), (0x81, 4));
        assert_eq!(mouse.interval, 7);

        let tablet = found(&TABLET_CONFIGURATION);
        assert_eq!((tablet.subclass, tablet.protocol), (0, 0));
        assert_eq!(tablet.report_descriptor_bytes, 74);
        assert_eq!((tablet.maximum_packet_bytes, tablet.interval), (8, 4));

        let keyboard = found(&KEYBOARD_CONFIGURATION);
        assert_eq!((keyboard.subclass, keyboard.protocol), (1, 1));
        assert_eq!(keyboard.report_descriptor_bytes, 63);
        assert_eq!((keyboard.maximum_packet_bytes, keyboard.interval), (8, 7));
    }

    #[test]
    fn the_captured_request_for_the_mouse_report_descriptor_is_rebuilt() {
        // usbmon: `s 81 06 2200 0000 0034`.
        let packet = get_report_descriptor(0, 52);
        assert_eq!(
            packet.to_le_bytes(),
            [0x81, 0x06, 0x00, 0x22, 0, 0, 0x34, 0]
        );
        assert!(packet.is_device_to_host());
    }

    #[test]
    fn a_device_of_another_class_is_refused() {
        // QEMU's `usb-storage` at high speed: mass storage, no human interface.
        let storage = [
            0x09, 0x02, 0x20, 0x00, 0x01, 0x01, 0x05, 0xc0, 0x00, //
            0x09, 0x04, 0x00, 0x00, 0x02, 0x08, 0x06, 0x50, 0x00, //
            0x07, 0x05, 0x81, 0x02, 0x00, 0x02, 0x00, //
            0x07, 0x05, 0x02, 0x02, 0x00, 0x02, 0x00,
        ];
        assert_eq!(
            find_human_interface_device(&storage),
            Err(HumanInterfaceDeviceError::NoHumanInterfaceDevice)
        );
    }

    #[test]
    fn an_interface_without_its_class_descriptor_or_endpoint_is_named() {
        let mut no_report = MOUSE_CONFIGURATION;
        no_report[24] = 0x23; // the entry names a physical descriptor instead
        assert_eq!(
            find_human_interface_device(&no_report),
            Err(HumanInterfaceDeviceError::MissingReportDescriptor { interface: 0 })
        );
        let mut empty_report = MOUSE_CONFIGURATION;
        empty_report[25] = 0;
        assert_eq!(
            find_human_interface_device(&empty_report),
            Err(HumanInterfaceDeviceError::MissingReportDescriptor { interface: 0 })
        );
        let mut out_only = MOUSE_CONFIGURATION;
        out_only[29] = 0x01; // endpoint 1 OUT
        assert_eq!(
            find_human_interface_device(&out_only),
            Err(HumanInterfaceDeviceError::MissingInterruptIn { interface: 0 })
        );
        let mut alternate = MOUSE_CONFIGURATION;
        alternate[12] = 1; // alternate setting 1, which SET_CONFIGURATION does not select
        assert_eq!(
            find_human_interface_device(&alternate),
            Err(HumanInterfaceDeviceError::NoHumanInterfaceDevice)
        );
        let mut truncated = MOUSE_CONFIGURATION;
        truncated[2] = 35;
        assert!(matches!(
            find_human_interface_device(&truncated),
            Err(HumanInterfaceDeviceError::Descriptor(_))
        ));
    }

    #[test]
    fn a_class_descriptor_after_the_endpoint_and_a_later_interface_are_read() {
        // The endpoint before the class descriptor, as some devices send them.
        let mut swapped = [0; 34];
        swapped[..18].copy_from_slice(&MOUSE_CONFIGURATION[..18]);
        swapped[18..25].copy_from_slice(&MOUSE_CONFIGURATION[27..]);
        swapped[25..].copy_from_slice(&MOUSE_CONFIGURATION[18..27]);
        let mouse = find_human_interface_device(&swapped).unwrap();
        assert_eq!((mouse.report_descriptor_bytes, mouse.endpoint), (52, 0x81));

        // Interface 0 has no report descriptor; interface 1, the tablet's, is taken.
        let mut two = [0; 50];
        two[..9].copy_from_slice(&[0x09, 0x02, 50, 0x00, 0x02, 0x01, 0x00, 0xa0, 0x32]);
        two[9..18].copy_from_slice(&MOUSE_CONFIGURATION[9..18]);
        two[18..25].copy_from_slice(&MOUSE_CONFIGURATION[27..]);
        two[25..34].copy_from_slice(&TABLET_CONFIGURATION[9..18]);
        two[34..].copy_from_slice(&TABLET_CONFIGURATION[18..]);
        two[27] = 1; // the tablet is interface 1
        let tablet = find_human_interface_device(&two).unwrap();
        assert_eq!((tablet.interface, tablet.report_descriptor_bytes), (1, 74));
        assert_eq!(tablet.endpoint, 0x81);
    }

    #[test]
    fn the_mouse_report_descriptor_parses_into_its_three_fields() {
        let all = parse(&MOUSE_REPORT_DESCRIPTOR).unwrap();
        assert_eq!(all.len(), 7);
        assert!(matches!(
            all[0],
            MainItem::Collection { collection_type: COLLECTION_APPLICATION, usage: Some(u), .. }
                if u == usage(1, 2)
        ));
        assert!(matches!(
            all[1],
            MainItem::Collection { collection_type: COLLECTION_PHYSICAL, usage: Some(u), .. }
                if u == usage(1, 1)
        ));
        assert_eq!(all[5..], [MainItem::EndCollection, MainItem::EndCollection]);

        let fields = fields(&MOUSE_REPORT_DESCRIPTOR);
        let buttons = fields[0];
        assert_eq!(buttons.kind, FieldKind::Input);
        assert_eq!((buttons.report_size_bits, buttons.report_count), (1, 5));
        assert_eq!((buttons.logical_minimum, buttons.logical_maximum), (0, 1));
        assert_eq!(buttons.usage_minimum, Some(usage(9, 1)));
        assert_eq!(buttons.usage_maximum, Some(usage(9, 5)));
        assert!(buttons.is_variable() && !buttons.is_constant() && !buttons.is_relative());
        assert!(buttons.usages().is_empty());

        let padding = fields[1];
        assert!(padding.is_constant());
        assert_eq!((padding.report_size_bits, padding.report_count), (3, 1));
        assert_eq!(padding.usage_minimum, None);

        let motion = fields[2];
        assert_eq!(
            motion.usages(),
            [usage(1, 0x30), usage(1, 0x31), usage(1, 0x38)]
        );
        assert_eq!(
            (motion.logical_minimum, motion.logical_maximum),
            (-127, 127)
        );
        assert_eq!((motion.report_size_bits, motion.report_count), (8, 3));
        assert!(motion.is_relative() && motion.is_variable());
        assert_eq!(motion.report_id, None);
    }

    #[test]
    fn the_tablet_report_descriptor_reports_absolute_positions_of_sixteen_bits() {
        let fields = fields(&TABLET_REPORT_DESCRIPTOR);
        assert_eq!(fields.len(), 4);
        let position = fields[2];
        assert_eq!(position.usages(), [usage(1, 0x30), usage(1, 0x31)]);
        assert_eq!((position.report_size_bits, position.report_count), (16, 2));
        assert_eq!(
            (position.logical_minimum, position.logical_maximum),
            (0, 32767)
        );
        assert_eq!(
            (position.physical_minimum, position.physical_maximum),
            (0, 32767)
        );
        assert!(!position.is_relative());
        let wheel = fields[3];
        assert_eq!(wheel.usages(), [usage(1, 0x38)]);
        assert_eq!((wheel.logical_minimum, wheel.logical_maximum), (-127, 127));
        assert_eq!((wheel.physical_minimum, wheel.physical_maximum), (0, 0));
        assert!(wheel.is_relative());
    }

    #[test]
    fn the_keyboard_report_descriptor_reads_its_lights_and_a_maximum_of_255() {
        let fields = fields(&KEYBOARD_REPORT_DESCRIPTOR);
        assert_eq!(fields.len(), 5);
        let modifiers = fields[0];
        assert_eq!(modifiers.usage_minimum, Some(usage(7, 0xe0)));
        assert_eq!(modifiers.usage_maximum, Some(usage(7, 0xe7)));
        assert_eq!((modifiers.report_size_bits, modifiers.report_count), (1, 8));
        assert!(fields[1].is_constant());
        let lights = fields[2];
        assert_eq!(lights.kind, FieldKind::Output);
        assert_eq!(lights.usage_minimum, Some(usage(8, 1)));
        assert_eq!(lights.usage_maximum, Some(usage(8, 5)));
        assert_eq!(fields[3].kind, FieldKind::Output);
        assert!(fields[3].is_constant());
        let keys = fields[4];
        assert_eq!(keys.kind, FieldKind::Input);
        assert!(!keys.is_variable(), "an array of key slots");
        assert_eq!((keys.report_size_bits, keys.report_count), (8, 6));
        // `15 00 25 ff`: a minimum of 0 makes the one-byte maximum unsigned.
        assert_eq!((keys.logical_minimum, keys.logical_maximum), (0, 255));
        assert_eq!(keys.usage_maximum, Some(usage(7, 0xff)));
    }

    #[test]
    fn items_of_every_size_and_a_long_item_are_read() {
        let bytes = [
            0x04, // Usage Page, no data
            0x05, 0x0c, // one byte
            0x06, 0x00, 0xff, // two bytes
            0x07, 1, 2, 3, 4, // four bytes
            0xfe, 2, 0x10, 0xaa, 0xbb, // a long item, two bytes of data, tag 0x10
            0x0c, // reserved type 3, tag 0
        ];
        let read: Vec<_> = items(&bytes).map(Result::unwrap).collect();
        let lengths: Vec<_> = read.iter().map(|item| item.data.len()).collect();
        assert_eq!(lengths, [0, 1, 2, 4, 2, 0]);
        let offsets: Vec<_> = read.iter().map(|item| item.offset).collect();
        assert_eq!(offsets, [0, 1, 3, 6, 11, 16]);
        assert_eq!(read[2].unsigned(), Some(0xff00));
        assert_eq!(read[2].signed(), Some(-256));
        assert_eq!(read[3].unsigned(), Some(0x0403_0201));
        assert_eq!((read[4].item_type, read[4].tag), (ItemType::Long, 0x10));
        assert_eq!(read[5].item_type, ItemType::Reserved);
        assert_eq!(read[0].unsigned(), Some(0));
    }

    #[test]
    fn a_truncated_item_is_refused_and_ends_the_read() {
        for (bytes, offset) in [
            (&[0x05][..], 0),
            (&[0x05, 0x01, 0x27, 1, 2, 3][..], 2),
            (&[0xfe][..], 0),
            (&[0xfe, 3, 0, 1, 2][..], 0),
        ] {
            let mut read = items(bytes);
            let refusal = read.by_ref().find_map(Result::err);
            assert_eq!(refusal, Some(ReportDescriptorError::Truncated { offset }));
            assert!(read.next().is_none());
        }
    }

    #[test]
    fn push_saves_and_pop_restores_the_global_state() {
        let bytes = [
            0x05, 0x01, 0x75, 0x08, 0x95, 0x02, // Generic Desktop, 2 values of 8 bits
            0xa4, // Push
            0x05, 0x09, 0x75, 0x01, 0x95, 0x03, 0x85, 0x07, // Button, 3 of 1 bit, report 7
            0x09, 0x01, 0x81, 0x02, // Usage 1, Input
            0xb4, // Pop
            0x09, 0x30, 0x81, 0x02, // Usage X, Input
        ];
        let fields = fields(&bytes);
        assert_eq!(fields[0].usages(), [usage(9, 1)]);
        assert_eq!((fields[0].report_size_bits, fields[0].report_count), (1, 3));
        assert_eq!(fields[0].report_id, Some(7));
        assert_eq!(fields[1].usages(), [usage(1, 0x30)]);
        assert_eq!((fields[1].report_size_bits, fields[1].report_count), (8, 2));
        assert_eq!(fields[1].report_id, None);
    }

    #[test]
    fn a_four_byte_usage_carries_its_own_page_and_the_page_applies_at_the_main_item() {
        let bytes = [
            0x0b, 0xe9, 0x00, 0x0c, 0x00, // Usage (Consumer, Volume Increment)
            0x09, 0x30, // Usage 0x30, before its page
            0x05, 0x01, // Usage Page (Generic Desktop)
            0x81, 0x02,
        ];
        assert_eq!(
            fields(&bytes)[0].usages(),
            [usage(0x0c, 0xe9), usage(1, 0x30)]
        );
    }

    #[test]
    fn the_unit_exponent_is_a_four_bit_signed_number() {
        for (data, exponent) in [(0x0e_u8, -2), (0x02, 2), (0x0f, -1), (0x08, -8)] {
            let bytes = [0x55, data, 0x81, 0x00];
            assert_eq!(fields(&bytes)[0].unit_exponent, exponent);
        }
        // A wider value is read as a plain signed number.
        assert_eq!(fields(&[0x55, 0xf0, 0x81, 0x00])[0].unit_exponent, -16);
    }

    #[test]
    fn the_unit_a_positive_minimum_designators_and_a_feature_are_read() {
        let bytes = [
            0x65, 0x11, // Unit: centimeters (SI linear, length)
            0x15, 0x01, 0x25, 0xff, // Logical Minimum 1, Logical Maximum 255
            0x39, 0x01, 0x79, 0x02, // Designator Index 1, String Index 2
            0xb1, 0x02, // Feature (Data, Variable)
        ];
        let feature = fields(&bytes)[0];
        assert_eq!(feature.kind, FieldKind::Feature);
        assert_eq!(feature.unit, 0x11);
        assert_eq!((feature.logical_minimum, feature.logical_maximum), (1, 255));
    }

    #[test]
    fn the_report_entry_is_found_among_several_and_only_in_the_class_descriptor() {
        // A physical descriptor entry first, then the report descriptor's.
        let class = [
            0x0c, 0x21, 0x11, 0x01, 0x00, 0x02, 0x23, 0x10, 0x00, 0x22, 0x34, 0x00,
        ];
        // A vendor descriptor shaped like a class descriptor naming 16 bytes of report.
        let vendor = [0x09, 0x41, 0x11, 0x01, 0x00, 0x01, 0x22, 0x10, 0x00];
        let mut configuration = Vec::from(&MOUSE_CONFIGURATION[..18]);
        configuration.extend_from_slice(&vendor);
        configuration.extend_from_slice(&class);
        configuration.extend_from_slice(&MOUSE_CONFIGURATION[27..]);
        configuration[2] = configuration.len() as u8;
        let mouse = find_human_interface_device(&configuration).unwrap();
        assert_eq!(mouse.report_descriptor_bytes, 52);
    }

    #[test]
    fn every_refusal_names_the_item_it_refused() {
        use ReportDescriptorError::*;
        let refused = |bytes: &[u8]| parse(bytes).unwrap_err();
        assert_eq!(refused(&[0x85, 0x00]), InvalidReportId { offset: 0 });
        assert_eq!(refused(&[0x86, 0x00, 0x01]), InvalidReportId { offset: 0 });
        assert_eq!(
            refused(&[0x81, 0x00, 0xc0]),
            EndWithoutCollection { offset: 2 }
        );
        assert_eq!(refused(&[0xa1, 0x01]), UnclosedCollection);
        assert_eq!(refused(&[0xb4]), PopWithoutPush { offset: 0 });
        assert_eq!(refused(&[0xfe, 0, 0]), UnsupportedItem { offset: 0 });
        assert_eq!(refused(&[0x0c]), UnsupportedItem { offset: 0 });
        assert_eq!(refused(&[0xa8, 0x01]), UnsupportedItem { offset: 0 }); // Delimiter
        assert_eq!(refused(&[0xc4]), UnsupportedItem { offset: 0 }); // global tag 12
        assert_eq!(refused(&[0xd0]), UnsupportedItem { offset: 0 }); // main tag 13
        assert_eq!(
            refused(&[0xa2, 0x00, 0x01]),
            InvalidCollectionType { offset: 0 }
        );
        assert_eq!(refused(&[0x05]), Truncated { offset: 0 });

        let pushes = [0xa4; MAXIMUM_PUSH_DEPTH + 1];
        assert_eq!(
            refused(&pushes),
            PushTooDeep {
                offset: MAXIMUM_PUSH_DEPTH
            }
        );
        let usages = [0x08; MAXIMUM_USAGES + 1];
        assert_eq!(
            refused(&usages),
            TooManyUsages {
                offset: MAXIMUM_USAGES
            }
        );
        let collections = [0xa0; MAXIMUM_COLLECTION_DEPTH + 1];
        assert_eq!(
            refused(&collections),
            CollectionTooDeep {
                offset: MAXIMUM_COLLECTION_DEPTH
            }
        );
    }

    #[test]
    fn the_parse_stops_after_a_refusal_and_bounds_hold_exactly_at_their_limits() {
        let mut parse = main_items(&[0xc0, 0xa1, 0x01, 0xc0]);
        assert!(matches!(parse.next(), Some(Err(_))));
        assert_eq!(parse.next(), None);

        let mut nested = [0xa0; MAXIMUM_COLLECTION_DEPTH * 2];
        nested[MAXIMUM_COLLECTION_DEPTH..].fill(0xc0);
        assert_eq!(parse_len(&nested), Some(MAXIMUM_COLLECTION_DEPTH * 2));
        let mut usages = [0x08; MAXIMUM_USAGES + 1];
        usages[MAXIMUM_USAGES] = 0x80;
        let fields = fields(&usages);
        assert_eq!(fields[0].usages().len(), MAXIMUM_USAGES);
        let mut balanced = [0xa4; MAXIMUM_PUSH_DEPTH * 2];
        balanced[MAXIMUM_PUSH_DEPTH..].fill(0xb4);
        assert_eq!(parse_len(&balanced), Some(0));
    }

    fn parse_len(bytes: &[u8]) -> Option<usize> {
        parse(bytes).ok().map(|all| all.len())
    }

    #[test]
    fn refusals_print_one_line_naming_their_place() {
        assert_eq!(
            HumanInterfaceDeviceError::NoHumanInterfaceDevice.to_string(),
            "no human interface device interface in the configuration"
        );
        assert_eq!(
            HumanInterfaceDeviceError::MissingReportDescriptor { interface: 2 }.to_string(),
            "human interface device interface 2 names no report descriptor"
        );
        assert_eq!(
            HumanInterfaceDeviceError::MissingInterruptIn { interface: 3 }.to_string(),
            "human interface device interface 3 has no interrupt in endpoint"
        );
        let inner = DescriptorError::Truncated;
        assert_eq!(
            HumanInterfaceDeviceError::from(inner).to_string(),
            inner.to_string()
        );
        use ReportDescriptorError::*;
        let printed = [
            (
                Truncated { offset: 4 },
                "the item at byte 4 runs past the end",
            ),
            (
                UnsupportedItem { offset: 1 },
                "the item at byte 1 is not one this parser reads",
            ),
            (
                InvalidReportId { offset: 2 },
                "the report id at byte 2 is not between 1 and 255",
            ),
            (
                TooManyUsages { offset: 32 },
                "the usage at byte 32 is past the 32 one main item may carry",
            ),
            (
                CollectionTooDeep { offset: 16 },
                "the collection at byte 16 nests deeper than 16",
            ),
            (
                EndWithoutCollection { offset: 0 },
                "the end collection at byte 0 closes no collection",
            ),
            (UnclosedCollection, "a collection is still open at the end"),
            (
                PushTooDeep { offset: 4 },
                "the push at byte 4 is past the 4 saved states allowed",
            ),
            (
                PopWithoutPush { offset: 0 },
                "the pop at byte 0 has no saved state to restore",
            ),
            (
                InvalidCollectionType { offset: 0 },
                "the collection type at byte 0 does not fit a byte",
            ),
        ];
        for (refusal, line) in printed {
            assert_eq!(refusal.to_string(), line);
        }
    }
}

#[cfg(kani)]
mod verification {
    use super::{
        ItemType, MAXIMUM_COLLECTION_DEPTH, MAXIMUM_PUSH_DEPTH, MAXIMUM_USAGES, MainItem,
        ReportDescriptorError, find_human_interface_device, items, main_items,
    };

    /// Falsification: replayable `falsifications/human_interface_device.verification.the_human_interface_device_match_is_total_and_accepts_only_an_interrupt_in.patch`
    /// **The match never panics, and anything it accepts is an interrupt `IN` endpoint numbered
    /// above 0, with packets and a report descriptor of at least a byte**, for every
    /// configuration in the 34-byte shape of a human interface device, cut at every length: a
    /// header, an interface, its class descriptor and an endpoint, whose lengths and types are
    /// fixed, and every other byte the solver's. The walk's own harnesses cover configurations
    /// of any shape. The walk takes one step per descriptor, and the class descriptor holds one
    /// entry, so an unwind bound of 6 covers both.
    #[kani::proof]
    #[kani::unwind(6)]
    fn the_human_interface_device_match_is_total_and_accepts_only_an_interrupt_in() {
        let mut bytes: [u8; 34] = kani::any();
        // Each descriptor's offset, length and type.
        for (offset, length, kind) in [(0, 9, 2), (9, 9, 4), (18, 9, 0x21), (27, 7, 5)] {
            bytes[offset] = length;
            bytes[offset + 1] = kind;
        }
        let len: usize = kani::any();
        kani::assume(len <= bytes.len());
        let found = find_human_interface_device(&bytes[..len]);
        if let Ok(device) = found {
            assert!(device.endpoint & 0x80 != 0, "an IN endpoint");
            assert!(device.endpoint & 0x0f != 0, "never endpoint zero");
            assert!(
                device.maximum_packet_bytes != 0,
                "packets of a byte or more"
            );
            assert!(
                device.report_descriptor_bytes != 0,
                "a report descriptor to fetch"
            );
        }
        // Not vacuous: some 34-byte configuration is accepted.
        kani::cover!(found.is_ok());
    }

    /// Falsification: replayable `falsifications/human_interface_device.verification.the_item_reader_is_total_and_tiles_the_descriptor.patch`
    /// **The item reader never panics, and the items it reads tile the descriptor**: each starts
    /// where the last ended, a short item carries 0, 1, 2 or 4 bytes of data, and a read that
    /// ends without a refusal ends exactly at the last byte. For every descriptor of up to 8
    /// bytes; each item takes at least a byte, so 9 steps reach the end.
    #[kani::proof]
    #[kani::unwind(10)]
    fn the_item_reader_is_total_and_tiles_the_descriptor() {
        let bytes: [u8; 8] = kani::any();
        let len: usize = kani::any();
        kani::assume(len <= bytes.len());
        let mut position = 0;
        let mut refused = false;
        for read in items(&bytes[..len]) {
            match read {
                Ok(item) => {
                    assert!(!refused, "nothing after a refusal");
                    assert!(
                        item.offset == position,
                        "each item starts where the last ended"
                    );
                    let header_bytes = if item.item_type == ItemType::Long {
                        3
                    } else {
                        1
                    };
                    if item.item_type != ItemType::Long {
                        assert!(
                            matches!(item.data.len(), 0 | 1 | 2 | 4),
                            "a short item's sizes"
                        );
                        assert!(item.unsigned().is_some(), "short data is a number");
                    }
                    position += header_bytes + item.data.len();
                }
                Err(ReportDescriptorError::Truncated { offset }) => {
                    assert!(
                        offset == position,
                        "the refusal names the item that ran over"
                    );
                    refused = true;
                }
                Err(_) => panic!("the reader refuses nothing but a truncated item"),
            }
        }
        assert!(
            refused || position == len,
            "an accepted read covers every byte"
        );
    }

    /// Falsification: replayable `falsifications/human_interface_device.verification.the_main_item_parser_is_total_and_accepts_only_balanced_collections.patch`
    /// **Each step of the main item parser never panics and keeps the collection count**: from
    /// any collection depth, saved state count, report id and logical minimum within the
    /// parser's bounds, and up to three pending usages, reading one more short item with any
    /// prefix and any data either refuses and stops, opens one collection, closes one that is
    /// open, yields a field, or reaches the end, which is accepted only with no collection open.
    /// The parser starts with none open, so by induction every descriptor it accepts closes each
    /// collection it opens and never closes one it did not open. The proof takes one item at a
    /// time because a whole descriptor would copy every field the parser builds. It stops at
    /// three pending usages because each one more is another copy; the unit tests cover the
    /// refusal past the limit.
    #[kani::proof]
    #[kani::unwind(6)]
    fn the_main_item_parser_is_total_and_accepts_only_balanced_collections() {
        let bytes: [u8; 5] = kani::any();
        // The one item's length: its prefix and the data its low two bits give.
        let len = 1 + [0, 1, 2, 4][usize::from(bytes[0] & 3)];
        let mut parser = main_items(&bytes[..len]);
        parser.collection_depth = kani::any();
        kani::assume(parser.collection_depth <= MAXIMUM_COLLECTION_DEPTH);
        parser.saved_count = kani::any();
        kani::assume(parser.saved_count <= MAXIMUM_PUSH_DEPTH);
        parser.locals.usage_count = kani::any();
        kani::assume(parser.locals.usage_count <= 3);
        parser.globals.logical_minimum = kani::any();
        parser.globals.report_id = kani::any();
        kani::assume(parser.globals.report_id != Some(0));
        let open = parser.collection_depth;
        let read = parser.next();
        let now = parser.collection_depth;
        match read {
            None => assert!(
                open == 0,
                "the end is accepted only with every collection closed"
            ),
            Some(Ok(MainItem::Collection { .. })) => assert!(now == open + 1),
            Some(Ok(MainItem::EndCollection)) => assert!(open > 0 && now == open - 1),
            Some(Ok(MainItem::Field(field))) => {
                assert!(now == open);
                assert!(field.report_id != Some(0), "report 0 is reserved");
                assert!(field.usages().len() == usize::from(field.usage_count));
            }
            Some(Err(_)) => assert!(parser.finished, "nothing after a refusal"),
        }
        assert!(now <= MAXIMUM_COLLECTION_DEPTH);
        assert!(parser.saved_count <= MAXIMUM_PUSH_DEPTH);
        assert!(parser.locals.usage_count <= MAXIMUM_USAGES);
        // Not vacuous: a field is read with usages waiting.
        kani::cover!(
            matches!(read, Some(Ok(MainItem::Field(ref field))) if !field.usages().is_empty())
        );
    }
}
