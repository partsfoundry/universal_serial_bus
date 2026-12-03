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
pub const HUMAN_INTERFACE_DEVICE_DESCRIPTOR_TYPE: u8 = 0x21;

/// The class descriptor type of the report descriptor (HID 1.11 section 7.1, `Report`). A host
/// fetches it with a `GET_DESCRIPTOR` to the interface, as [`get_report_descriptor`] builds.
pub const REPORT_DESCRIPTOR_TYPE: u8 = 0x22;

/// The `GET_DESCRIPTOR` request code (USB 2.0 Table 9-4), which HID 1.11 section 7.1.1 reuses
/// with the interface as recipient.
const GET_DESCRIPTOR: u8 = 6;

/// How deep collections may nest here. The specification sets no bound; this is this module's,
/// so its state has a fixed size.
pub const MAXIMUM_COLLECTION_DEPTH: usize = 16;

/// How many global states `Push` may save at once here (HID 1.11 section 6.2.2.7 sets no bound).
pub const MAXIMUM_SAVED_GLOBAL_STATES: usize = 4;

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
    NoReportDescriptor {
        /// The interface that had none.
        interface: u8,
    },
    /// A human interface device interface with no interrupt `IN` endpoint numbered above 0 with
    /// packets of at least a byte, which section 4.4 requires of every one.
    #[non_exhaustive]
    NoInterruptIn {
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
            Self::NoReportDescriptor { interface } => write!(
                f,
                "human interface device interface {interface} names no report descriptor"
            ),
            Self::NoInterruptIn { interface } => write!(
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
/// [`HUMAN_INTERFACE_DEVICE_DESCRIPTOR_TYPE`] (HID 1.11 section 6.2.1): byte 5 counts the class
/// descriptors that follow from byte 6, three bytes each (a type, then a length), and the first
/// one of type [`REPORT_DESCRIPTOR_TYPE`] with a length above 0 is the answer.
fn report_descriptor_bytes(descriptor: &[u8]) -> Option<u16> {
    let count = usize::from(*descriptor.get(5)?);
    let mut at = 6;
    for _ in 0..count {
        let entry = descriptor.get(at..at + 3)?;
        if entry[0] == REPORT_DESCRIPTOR_TYPE {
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
            None => HumanInterfaceDeviceError::NoReportDescriptor { interface },
            Some(_) => HumanInterfaceDeviceError::NoInterruptIn { interface },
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
/// [`HumanInterfaceDeviceError::NoReportDescriptor`] or
/// [`HumanInterfaceDeviceError::NoInterruptIn`], else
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
                if bytes.get(1) == Some(&HUMAN_INTERFACE_DEVICE_DESCRIPTOR_TYPE) =>
            {
                if let Some(reading) = candidate.as_mut() {
                    reading.report_descriptor_bytes = reading
                        .report_descriptor_bytes
                        .or(report_descriptor_bytes(bytes));
                }
            }
            WalkedDescriptor::Endpoint {
                endpoint_descriptor: endpoint,
                ..
            } if is_report_endpoint(&endpoint) => {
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
        value: (REPORT_DESCRIPTOR_TYPE as u16) << 8,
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
    /// A `Usage Maximum` with no `Usage Minimum` waiting for it (HID 1.11 section 6.2.2.8 pairs
    /// them, the minimum first).
    #[non_exhaustive]
    UsageMaximumWithoutMinimum {
        /// Where the maximum starts.
        offset: usize,
    },
    /// A `Usage Minimum` that no `Usage Maximum` follows before the next `Usage`, `Usage Minimum`
    /// or main item.
    #[non_exhaustive]
    UsageMinimumWithoutMaximum {
        /// Where the minimum starts.
        offset: usize,
    },
    /// A `Usage Maximum` below its `Usage Minimum`: a range that names no usage.
    #[non_exhaustive]
    UsageMaximumBelowMinimum {
        /// Where the maximum starts.
        offset: usize,
    },
    /// A range whose two ends are on different usage pages: a four-byte end carries its own page,
    /// and a shorter one takes the `Usage Page` in effect at the main item.
    #[non_exhaustive]
    UsageRangeAcrossPages {
        /// Where the range's maximum starts.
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
    /// A `Push` with [`MAXIMUM_SAVED_GLOBAL_STATES`] global states already saved.
    #[non_exhaustive]
    TooManySavedGlobalStates {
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
            Self::UsageMaximumWithoutMinimum { offset } => write!(
                f,
                "the usage maximum at byte {offset} follows no usage minimum"
            ),
            Self::UsageMinimumWithoutMaximum { offset } => write!(
                f,
                "the usage minimum at byte {offset} has no usage maximum after it"
            ),
            Self::UsageMaximumBelowMinimum { offset } => write!(
                f,
                "the usage maximum at byte {offset} is below its usage minimum"
            ),
            Self::UsageRangeAcrossPages { offset } => write!(
                f,
                "the usage range ending at byte {offset} spans two usage pages"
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
            Self::TooManySavedGlobalStates { offset } => write!(
                f,
                "the push at byte {offset} is past the {MAXIMUM_SAVED_GLOBAL_STATES} saved global states allowed"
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
    /// assert_eq!(item.to_u32(), Some(255));
    /// assert_eq!(item.to_i32(), Some(-1));
    /// ```
    pub fn to_u32(&self) -> Option<u32> {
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
    pub fn to_i32(&self) -> Option<i32> {
        let unsigned = self.to_u32()?;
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
pub struct ReportField<'a> {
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
    /// not negative, the maximum is read unsigned, since devices write 0 to 255 as `15 00 25 ff`.
    /// Sections 5.8 and 6.2.2.7 say a report field whose two limits are both positive holds unsigned
    /// values, and section 6.2.2.7 counts 0 as positive. Neither says how to read the item's own
    /// data, so reading an item with its top bit set as a positive limit is this crate's choice.
    /// OpenBSD's `hid_get_item`
    /// (`sys/dev/hid/hid.c` at `openbsd/src@67bfa48e18f3f4f81c6fac4fde6b56b5a5ffc2c1`) reads the
    /// maximum signed whatever the minimum is.
    pub logical_maximum: i64,
    /// `Physical Minimum`, the physical value `logical_minimum` stands for.
    pub physical_minimum: i64,
    /// `Physical Maximum`, read unsigned when `physical_minimum` is not negative.
    pub physical_maximum: i64,
    /// `Unit Exponent`: a value 0 to 15 is the four-bit signed number section 6.2.2.7 describes.
    pub unit_exponent: i32,
    /// `Unit`, the system and the powers of each base unit, as section 6.2.2.7 encodes them.
    pub unit: u32,
    /// The bytes of the descriptor from the first local item since the main item before this
    /// one up to this one; [`ReportField::usages`] reads its usages from them.
    local_items: &'a [u8],
    /// The `Usage Page` in effect at the main item.
    usage_page: u16,
    /// How many usages [`ReportField::usages`] yields.
    usage_count: u64,
}

impl<'a> ReportField<'a> {
    /// **The field's usages, in the order its local items gave them** (HID 1.11 section
    /// 6.2.2.8): each `Usage` as one, and each `Usage Minimum` to `Usage Maximum` range as every
    /// usage from the first to the last. For a variable field, value `i` takes usage `i`; for an
    /// array field, these are the usages a value may name.
    ///
    /// The iterator reads them from the descriptor as it goes, and expands no range in advance, so
    /// its cost follows the usages read: `nth` steps past a whole range at once, and a range of
    /// 65,536 usages costs nothing until it is read. The parser checked every range when it read
    /// the field, so the iterator cannot fail.
    ///
    /// # Examples
    ///
    /// A keyboard's eight modifiers then three key usages, in one field of eleven values:
    /// ```
    /// use universal_serial_bus_host::human_interface_device::{MainItem, Usage, main_items};
    ///
    /// let report_descriptor = [
    ///     0x05, 0x07, // Usage Page (Keyboard)
    ///     0x19, 0xe0, 0x29, 0xe7, // Usage Minimum 0xe0, Usage Maximum 0xe7
    ///     0x19, 0x04, 0x29, 0x06, // Usage Minimum 0x04, Usage Maximum 0x06
    ///     0x75, 0x01, 0x95, 0x0b, 0x81, 0x02, // eleven 1-bit values, Input (Data, Variable)
    /// ];
    /// let Some(Ok(MainItem::Field(field))) = main_items(&report_descriptor).next() else {
    ///     panic!()
    /// };
    /// let ids: Vec<u16> = field.usages().map(|usage| usage.id).collect();
    /// assert_eq!(ids, [0xe0, 0xe1, 0xe2, 0xe3, 0xe4, 0xe5, 0xe6, 0xe7, 0x04, 0x05, 0x06]);
    /// assert_eq!(field.usages().nth(9), Some(Usage { page: 7, id: 0x05 }));
    /// ```
    pub fn usages(&self) -> Usages<'a> {
        Usages {
            items: items(self.local_items),
            page: self.usage_page,
            minimum: None,
            range: None,
            remaining: self.usage_count,
        }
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

/// **The usages of one field**, in item order, as [`ReportField::usages`] reads them.
#[derive(Debug, Clone)]
pub struct Usages<'a> {
    items: Items<'a>,
    /// The `Usage Page` at the main item, for every usage that does not carry its own.
    page: u16,
    /// A `Usage Minimum` read, waiting for its maximum.
    minimum: Option<PendingUsage>,
    /// The range being read: the next id, the last id, and their page.
    range: Option<(u16, u16, u16)>,
    /// How many usages are left.
    remaining: u64,
}

/// What [`Usages::load`] found next.
enum Loaded {
    /// A single usage.
    Single(Usage),
    /// A range, now in [`Usages::range`].
    Range,
}

impl Usages<'_> {
    /// Read items up to the next usage or range; the end of the items is `None`.
    fn load(&mut self) -> Option<Loaded> {
        loop {
            let item = self.items.next()?.ok()?;
            if item.item_type != ItemType::Local {
                continue;
            }
            let usage = PendingUsage::from_item(&item);
            match item.tag {
                USAGE => return Some(Loaded::Single(usage.resolve(self.page))),
                USAGE_MINIMUM => self.minimum = Some(usage),
                USAGE_MAXIMUM => {
                    if let Some(minimum) = self.minimum.take() {
                        let first = minimum.resolve(self.page);
                        self.range = Some((first.id, usage.resolve(self.page).id, first.page));
                        return Some(Loaded::Range);
                    }
                }
                _ => {}
            }
        }
    }
}

impl Iterator for Usages<'_> {
    type Item = Usage;

    fn next(&mut self) -> Option<Usage> {
        self.nth(0)
    }

    fn nth(&mut self, mut n: usize) -> Option<Usage> {
        loop {
            if let Some((next, last, page)) = self.range {
                // How many usages the range has left, `next` included.
                let left = usize::from(last - next) + 1;
                if n < left {
                    // `n` is below `left`, so `next + n` is at most `last`.
                    let id = next + n as u16;
                    self.range = (id < last).then(|| (id + 1, last, page));
                    self.remaining = self.remaining.saturating_sub(n as u64 + 1);
                    return Some(Usage { page, id });
                }
                n -= left;
                self.remaining = self.remaining.saturating_sub(left as u64);
                self.range = None;
                continue;
            }
            if let Loaded::Single(usage) = self.load()? {
                self.remaining = self.remaining.saturating_sub(1);
                match n.checked_sub(1) {
                    None => return Some(usage),
                    Some(fewer) => n = fewer,
                }
            }
        }
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        match usize::try_from(self.remaining) {
            Ok(remaining) => (remaining, Some(remaining)),
            Err(_) => (usize::MAX, None),
        }
    }
}

impl core::iter::FusedIterator for Usages<'_> {}

/// **One main item**, with the state in effect at it, as [`main_items`] yields it. A later
/// release may add a kind, so a `match` on it ends in a wildcard arm.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum MainItem<'a> {
    /// An `Input`, `Output` or `Feature` item.
    Field(ReportField<'a>),
    /// A `Collection` opens.
    #[non_exhaustive]
    Collection {
        /// [`COLLECTION_APPLICATION`], [`COLLECTION_PHYSICAL`] and the rest of section 6.2.2.6;
        /// 0x80 to 0xff are the vendor's.
        collection_type: u8,
        /// Its usage: the first of its local items' usages, a `Usage` or the start of a range.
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
            value: item.to_u32().unwrap_or(0),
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

/// The local state (HID 1.11 section 6.2.2.8), which each main item clears. It holds no usage
/// but the first: the field reads the rest from the descriptor's bytes, so a field may have any
/// number of usages and this state keeps a fixed size.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct Locals {
    /// Where the first local item since the last main item starts.
    start: Option<usize>,
    /// The first usage, a `Usage` or the start of a range, for a collection.
    first: Option<PendingUsage>,
    /// A `Usage Minimum` waiting for its maximum, and where it starts.
    minimum: Option<(PendingUsage, usize)>,
    /// The `Usage Page` a range with one four-byte end requires at the main item, and where that
    /// range's maximum starts.
    required_page: Option<(u16, usize)>,
    /// How many usages the local items name, each range counted whole.
    usage_count: u64,
}

impl Locals {
    /// Refuse a `Usage Minimum` still waiting for its maximum.
    fn no_open_range(&self) -> Result<(), ReportDescriptorError> {
        match self.minimum {
            Some((_, offset)) => Err(ReportDescriptorError::UsageMinimumWithoutMaximum { offset }),
            None => Ok(()),
        }
    }

    /// Close the range a `Usage Maximum` at `offset` ends: check it against its minimum and count
    /// its usages.
    fn close_range(
        &mut self,
        maximum: PendingUsage,
        offset: usize,
    ) -> Result<(), ReportDescriptorError> {
        let (minimum, _) = self
            .minimum
            .take()
            .ok_or(ReportDescriptorError::UsageMaximumWithoutMinimum { offset })?;
        let across = ReportDescriptorError::UsageRangeAcrossPages { offset };
        let page = |usage: PendingUsage| (usage.value >> 16) as u16;
        match (minimum.extended, maximum.extended) {
            (true, true) if page(minimum) != page(maximum) => return Err(across),
            (true, false) | (false, true) => {
                let own = if minimum.extended {
                    page(minimum)
                } else {
                    page(maximum)
                };
                match self.required_page {
                    Some((required, _)) if required != own => return Err(across),
                    Some(_) => {}
                    None => self.required_page = Some((own, offset)),
                }
            }
            _ => {}
        }
        let (low, high) = (minimum.value as u16, maximum.value as u16);
        let below = ReportDescriptorError::UsageMaximumBelowMinimum { offset };
        let span = high.checked_sub(low).ok_or(below)?;
        // Saturating, so no descriptor, however long, can overflow the count.
        self.usage_count = self.usage_count.saturating_add(u64::from(span) + 1);
        Ok(())
    }

    /// Check the local items at a main item whose `Usage Page` is `page`: no range left open, and
    /// a range with one four-byte end on that page.
    fn finish(&self, page: u16) -> Result<(), ReportDescriptorError> {
        self.no_open_range()?;
        match self.required_page {
            Some((required, offset)) if required != page => {
                Err(ReportDescriptorError::UsageRangeAcrossPages { offset })
            }
            _ => Ok(()),
        }
    }
}

/// **The main items of a report descriptor**, as [`main_items`] reads them. After a refusal it
/// yields nothing more.
#[derive(Debug, Clone)]
pub struct MainItems<'a> {
    items: Items<'a>,
    globals: Globals,
    saved: [Globals; MAXIMUM_SAVED_GLOBAL_STATES],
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
        saved: [Globals::default(); MAXIMUM_SAVED_GLOBAL_STATES],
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
        i64::from(item.to_i32().unwrap_or(0))
    } else {
        i64::from(item.to_u32().unwrap_or(0))
    }
}

impl<'a> MainItems<'a> {
    /// Apply a global item to the state.
    fn global(&mut self, item: &Item<'_>) -> Result<(), ReportDescriptorError> {
        let offset = item.offset;
        let unsigned = item.to_u32().unwrap_or(0);
        let signed = i64::from(item.to_i32().unwrap_or(0));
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
                    .ok_or(ReportDescriptorError::TooManySavedGlobalStates { offset })?;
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
        let usage = PendingUsage::from_item(item);
        match item.tag {
            USAGE => {
                locals.no_open_range()?;
                locals.first.get_or_insert(usage);
                locals.usage_count = locals.usage_count.saturating_add(1);
            }
            USAGE_MINIMUM => {
                locals.no_open_range()?;
                locals.first.get_or_insert(usage);
                locals.minimum = Some((usage, offset));
            }
            USAGE_MAXIMUM => locals.close_range(usage, offset)?,
            DESIGNATOR_INDEX..=DESIGNATOR_MAXIMUM | STRING_INDEX..=STRING_MAXIMUM => {}
            _ => return Err(ReportDescriptorError::UnsupportedItem { offset }),
        }
        locals.start.get_or_insert(offset);
        Ok(())
    }

    /// The field a main item of `kind` at `offset` defines, with the state in effect.
    fn field(&self, kind: FieldKind, flags: u32, offset: usize) -> ReportField<'a> {
        let locals = &self.locals;
        let local_items = match locals.start {
            Some(start) => self.items.bytes.get(start..offset).unwrap_or_default(),
            None => &[],
        };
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
            local_items,
            usage_page: globals.usage_page,
            usage_count: locals.usage_count,
        }
    }

    /// The main item an item of type main is, with the state applied.
    fn main(&mut self, item: &Item<'_>) -> Result<MainItem<'a>, ReportDescriptorError> {
        let offset = item.offset;
        let flags = item.to_u32().unwrap_or(0);
        self.locals.finish(self.globals.usage_page)?;
        let main = match item.tag {
            INPUT | OUTPUT | FEATURE => {
                let kind = match item.tag {
                    INPUT => FieldKind::Input,
                    OUTPUT => FieldKind::Output,
                    _ => FieldKind::Feature,
                };
                // One call for the three kinds, so the proofs build one field, not three.
                MainItem::Field(self.field(kind, flags, offset))
            }
            COLLECTION => {
                if self.collection_depth == MAXIMUM_COLLECTION_DEPTH {
                    return Err(ReportDescriptorError::CollectionTooDeep { offset });
                }
                let collection_type = u8::try_from(flags)
                    .map_err(|_| ReportDescriptorError::InvalidCollectionType { offset })?;
                let page = self.globals.usage_page;
                self.collection_depth += 1;
                MainItem::Collection {
                    collection_type,
                    usage: self.locals.first.map(|pending| pending.resolve(page)),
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
    fn advance(&mut self) -> Option<Result<MainItem<'a>, ReportDescriptorError>> {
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

impl<'a> Iterator for MainItems<'a> {
    type Item = Result<MainItem<'a>, ReportDescriptorError>;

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
mod tests;

#[cfg(kani)]
mod verification {
    use super::{
        ItemType, MAXIMUM_COLLECTION_DEPTH, MAXIMUM_SAVED_GLOBAL_STATES, MainItem, PendingUsage,
        ReportDescriptorError, Usage, Usages, find_human_interface_device, items, main_items,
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
                        assert!(item.to_u32().is_some(), "short data is a number");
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
    /// parser's bounds, any count of usages waiting and any `Usage Minimum` waiting for its
    /// maximum, reading one more short item with any prefix and any data either refuses and
    /// stops, opens one collection, closes one that is open, yields a field, or reaches the end,
    /// which is accepted only with no collection open. No main item is accepted while a range is
    /// open. The parser starts with none open, so by induction every descriptor it accepts closes
    /// each collection it opens and never closes one it did not open. The proof takes one item at
    /// a time because a whole descriptor would copy every field the parser builds.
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
        kani::assume(parser.saved_count <= MAXIMUM_SAVED_GLOBAL_STATES);
        parser.locals.usage_count = kani::any();
        let range_open: bool = kani::any();
        if range_open {
            let waiting = PendingUsage {
                value: kani::any(),
                extended: kani::any(),
            };
            parser.locals.minimum = Some((waiting, 0));
        }
        let waiting = parser.locals.usage_count;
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
            Some(Ok(MainItem::Collection { .. })) => assert!(!range_open && now == open + 1),
            Some(Ok(MainItem::EndCollection)) => {
                assert!(!range_open && open > 0 && now == open - 1);
            }
            Some(Ok(MainItem::Field(field))) => {
                assert!(now == open);
                assert!(!range_open, "no field while a range is open");
                assert!(field.report_id != Some(0), "report 0 is reserved");
                assert!(field.usage_count == waiting);
            }
            Some(Err(_)) => assert!(parser.finished, "nothing after a refusal"),
        }
        assert!(now <= MAXIMUM_COLLECTION_DEPTH);
        assert!(parser.saved_count <= MAXIMUM_SAVED_GLOBAL_STATES);
        // Not vacuous: a field is read with usages waiting.
        kani::cover!(matches!(read, Some(Ok(MainItem::Field(ref field))) if field.usage_count > 0));
    }

    /// Three local items, each a `Usage`, `Usage Minimum` or `Usage Maximum` with a one-byte
    /// value up to 2, written to the start of `bytes`, and a model of them: the usages a parser
    /// that pairs each minimum with the maximum after it expects, how many, and the first
    /// refusal.
    fn three_local_items(bytes: &mut [u8]) -> ([u16; 8], usize, Option<ReportDescriptorError>) {
        let mut expected = [0_u16; 8];
        let mut count = 0;
        let mut minimum: Option<(u8, usize)> = None;
        let mut refusal = None;
        for index in 0..3 {
            let offset = 2 * index;
            let tag: u8 = kani::any();
            kani::assume(tag <= 2);
            let value: u8 = kani::any();
            kani::assume(value <= 2);
            bytes[offset] = 0x09 | (tag << 4);
            bytes[offset + 1] = value;
            if refusal.is_some() {
                continue;
            }
            match (tag, minimum) {
                (0 | 1, Some((_, at))) => {
                    refusal =
                        Some(ReportDescriptorError::UsageMinimumWithoutMaximum { offset: at });
                }
                (0, None) => {
                    expected[count] = u16::from(value);
                    count += 1;
                }
                (1, None) => minimum = Some((value, offset)),
                (_, None) => {
                    refusal = Some(ReportDescriptorError::UsageMaximumWithoutMinimum { offset });
                }
                (_, Some((low, _))) if value < low => {
                    refusal = Some(ReportDescriptorError::UsageMaximumBelowMinimum { offset });
                }
                (_, Some((low, _))) => {
                    for id in low..=value {
                        expected[count] = u16::from(id);
                        count += 1;
                    }
                    minimum = None;
                }
            }
        }
        if let (None, Some((_, at))) = (refusal, minimum) {
            refusal = Some(ReportDescriptorError::UsageMinimumWithoutMaximum { offset: at });
        }
        (expected, count, refusal)
    }

    /// Falsification: replayable `falsifications/human_interface_device.verification.a_broken_usage_range_is_refused_where_it_breaks.patch`
    /// **A broken usage range is refused where it breaks**: for any three local items, each a
    /// `Usage`, `Usage Minimum` or `Usage Maximum` with a one-byte value up to 2, before an
    /// `Input`, the parser accepts the field exactly when a model that pairs each minimum with the
    /// maximum after it accepts it, and refuses with the model's variant at the model's offset
    /// otherwise. An accepted field counts the model's usages and keeps the three items for
    /// [`ReportField::usages`] to read, which the next proof covers. Three items reach every
    /// order of single usages and ranges and each refusal; the unit tests cover longer
    /// descriptors, four-byte ends and their pages.
    #[kani::proof]
    #[kani::unwind(8)]
    fn a_broken_usage_range_is_refused_where_it_breaks() {
        let mut bytes = [0_u8; 8];
        bytes[6] = 0x81; // Input
        bytes[7] = 0x02;
        let (_, count, refusal) = three_local_items(&mut bytes);
        let read = main_items(&bytes).next();
        match refusal {
            Some(refusal) => assert!(read == Some(Err(refusal)), "the model's refusal"),
            None => {
                let Some(Ok(MainItem::Field(field))) = read else {
                    panic!("the model accepts")
                };
                assert!(field.usage_count == count as u64, "the model's count");
                assert!(field.local_items == &bytes[..6], "the three local items");
                assert!(field.usage_page == 0);
            }
        }
        // Not vacuous: each refusal, and a field accepted.
        kani::cover!(matches!(
            refusal,
            Some(ReportDescriptorError::UsageMaximumBelowMinimum { .. })
        ));
        kani::cover!(matches!(
            refusal,
            Some(ReportDescriptorError::UsageMinimumWithoutMaximum { offset: 4 })
        ));
        kani::cover!(matches!(
            refusal,
            Some(ReportDescriptorError::UsageMaximumWithoutMinimum { .. })
        ));
        kani::cover!(refusal.is_none());
    }

    /// Falsification: replayable `falsifications/human_interface_device.verification.a_field_yields_its_usages_in_item_order.patch`
    /// **A field's usages are its local items' usages and ranges, in order**: for any three
    /// local items the parser accepts, as the proof above states them, `nth` lands on any place
    /// in the model's list or past its end, the count left after it is exact, and the next usage
    /// is the one after it in the list. `next` is `nth(0)`, so reading one at a time gives the
    /// list in order. Three items reach every order of single usages and ranges, and a range of
    /// up to three.
    #[kani::proof]
    #[kani::unwind(5)]
    fn a_field_yields_its_usages_in_item_order() {
        let mut bytes = [0_u8; 6];
        let (expected, count, refusal) = three_local_items(&mut bytes);
        kani::assume(refusal.is_none());
        let field_usages = || Usages {
            items: items(&bytes),
            page: 0,
            minimum: None,
            range: None,
            remaining: count as u64,
        };
        let jump: usize = kani::any();
        kani::assume(jump <= count);
        let at = |index: usize| {
            expected[..count]
                .get(index)
                .map(|id| Usage { page: 0, id: *id })
        };
        let mut usages = field_usages();
        assert!(usages.size_hint() == (count, Some(count)));
        assert!(
            usages.nth(jump) == at(jump),
            "the usage at that place in order"
        );
        let left = count.saturating_sub(jump + 1);
        assert!(usages.size_hint() == (left, Some(left)), "the count left");
        assert!(usages.next() == at(jump + 1), "the next usage after it");
        // Not vacuous: a range after a single usage.
        kani::cover!(count == 4 && expected[0] != expected[1]);
    }
}
