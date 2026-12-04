//! **Mass storage over the bulk-only transport** (USB Mass Storage Class Bulk-Only Transport 1.0,
//! and the USB Mass Storage Class Specification Overview 1.4 for the class, subclass and protocol
//! codes).
//!
//! A bulk-only mass storage device is an interface of class 8 (mass storage) and protocol 0x50
//! (bulk-only transport) with one bulk `IN` and one bulk `OUT` endpoint. Its subclass names the
//! command set the device speaks, nearly always 6, the Small Computer System Interface (SCSI)
//! transparent command set. This module carries commands and does not read them:
//!
//! - [`find_mass_storage`] matches the interface on the chapter 9 [`ConfigurationWalk`] and
//!   reports the command set rather than choosing one.
//! - [`bulk_only_mass_storage_reset`] and [`get_maximum_logical_unit`] build the transport's two
//!   class requests, and [`highest_logical_unit`] reads the second one's reply as a
//!   [`LogicalUnit`].
//! - [`CommandBlockWrapper`] builds the 31 bytes the host sends on the bulk `OUT` endpoint before
//!   each command: a signature, a tag, the length and direction of the data stage, the logical
//!   unit, and the command block itself.
//! - [`CommandBlockWrapper::check_status`] reads the 13 bytes the device answers with on the bulk
//!   `IN` endpoint after the data stage, and accepts them only when they are valid and meaningful
//!   in the sense of section 6.3: the right length, the right signature, the tag of the command
//!   they answer, a status the transport defines, and a residue no larger than the data asked for.
//!
//! The command set (the SCSI commands, sense data and block addresses), the data stage itself and
//! the reset recovery of section 5.3.4, which clears the halted endpoints, are the caller's.

use crate::descriptor::{
    ConfigurationWalk, DescriptorError, InterfaceDescriptor, TransferType, WalkedDescriptor,
};
use crate::request::{Direction, Recipient, RequestKind, RequestType, SetupPacket};

/// The mass storage interface class (Mass Storage Class Specification Overview 1.4 section 1).
pub const CLASS_MASS_STORAGE: u8 = 0x08;
/// The subclass of the Small Computer System Interface (SCSI) transparent command set (Overview 1.4
/// section 2, table 1), which a device of nearly every kind (a stick, a card reader, a disk)
/// reports.
#[doc(alias = "SCSI")]
pub const SUBCLASS_SMALL_COMPUTER_SYSTEM_INTERFACE_TRANSPARENT_COMMAND_SET: u8 = 0x06;
/// The bulk-only transport protocol (Overview 1.4 section 3, table 2), also called Bulk-Only
/// Transport (BOT) or bulk, bulk, bulk (BBB).
#[doc(alias = "BBB")]
#[doc(alias = "BOT")]
pub const PROTOCOL_BULK_ONLY_TRANSPORT: u8 = 0x50;

/// The class request Bulk-Only Mass Storage Reset (Bulk-Only Transport 1.0 section 3.1).
pub const BULK_ONLY_MASS_STORAGE_RESET: u8 = 0xff;
/// The class request Get Max LUN (Bulk-Only Transport 1.0 section 3.2), which asks for the
/// highest logical unit number (LUN) the device has.
#[doc(alias = "GET_MAX_LUN")]
pub const GET_MAXIMUM_LOGICAL_UNIT: u8 = 0xfe;
/// The highest logical unit number the transport can address (Bulk-Only Transport 1.0 section
/// 3.2): four bits of `bCBWLUN`.
pub const MAXIMUM_LOGICAL_UNIT: u8 = 15;

/// **A logical unit number the transport can address**, from 0 to [`MAXIMUM_LOGICAL_UNIT`]
/// (Bulk-Only Transport 1.0 section 3.2): the `bCBWLUN` a [`CommandBlockWrapper`] carries, and
/// the highest one [`highest_logical_unit`] reads.
#[doc(alias = "LUN")]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct LogicalUnit(u8);

impl LogicalUnit {
    /// Logical unit 0, which every device has. Section 3.2 tells the host to take a device that
    /// stalls Get Max LUN as having this one alone.
    pub const FIRST: LogicalUnit = LogicalUnit(0);

    /// The logical unit `logical_unit`, or `None` above [`MAXIMUM_LOGICAL_UNIT`].
    ///
    /// # Errors
    ///
    /// `None` when `logical_unit` is above [`MAXIMUM_LOGICAL_UNIT`].
    ///
    /// # Examples
    ///
    /// ```
    /// use universal_serial_bus_host::mass_storage::LogicalUnit;
    ///
    /// assert_eq!(LogicalUnit::new(15).map(LogicalUnit::get), Some(15));
    /// assert_eq!(LogicalUnit::new(16), None);
    /// ```
    pub const fn new(logical_unit: u8) -> Option<LogicalUnit> {
        if logical_unit > MAXIMUM_LOGICAL_UNIT {
            return None;
        }
        Some(LogicalUnit(logical_unit))
    }

    /// The number, as `bCBWLUN` carries it.
    ///
    /// # Examples
    ///
    /// ```
    /// use universal_serial_bus_host::mass_storage::LogicalUnit;
    ///
    /// assert_eq!(LogicalUnit::FIRST.get(), 0);
    /// ```
    pub const fn get(self) -> u8 {
        self.0
    }
}

/// The command block wrapper's `dCBWSignature`, the bytes `USBC` read as a little-endian number
/// (Bulk-Only Transport 1.0 section 5.1).
#[doc(alias = "dCBWSignature")]
pub const COMMAND_BLOCK_WRAPPER_SIGNATURE: u32 = 0x4342_5355;
/// The command status wrapper's `dCSWSignature`, the bytes `USBS` read as a little-endian number
/// (Bulk-Only Transport 1.0 section 5.2).
#[doc(alias = "dCSWSignature")]
pub const COMMAND_STATUS_WRAPPER_SIGNATURE: u32 = 0x5342_5355;
/// How many bytes a command block wrapper holds (Bulk-Only Transport 1.0 section 5.1).
#[doc(alias = "CBW")]
pub const COMMAND_BLOCK_WRAPPER_BYTES: usize = 31;
/// How many bytes a command status wrapper holds (Bulk-Only Transport 1.0 section 5.2).
#[doc(alias = "CSW")]
pub const COMMAND_STATUS_WRAPPER_BYTES: usize = 13;
/// How many bytes of command block a wrapper carries at most (Bulk-Only Transport 1.0 section
/// 5.1, `bCBWCBLength`, which must be 1 to 16).
pub const MAXIMUM_COMMAND_BLOCK_BYTES: usize = 16;

/// **Why no bulk-only mass storage interface was found.** Each names the fact a person at the bench
/// needs.
///
/// A later release may add a refusal, or a field to one, so a `match` on it ends in a wildcard
/// arm and a pattern on a variant's fields ends in `..`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum MassStorageError {
    /// The configuration itself was refused, before both endpoints were found.
    Descriptor(DescriptorError),
    /// The configuration has no interface of class 8 and protocol 0x50 at alternate setting 0.
    /// The device stores nothing, uses another transport (the control, bulk and interrupt
    /// transport of older floppy drives, or the USB Attached SCSI protocol only), or offers the
    /// bulk-only transport only at another alternate setting, which `SET_CONFIGURATION` does not
    /// select.
    NoBulkOnlyInterface,
    /// A bulk-only interface that lacks a bulk `IN` endpoint, a bulk `OUT` endpoint, or both,
    /// numbered above 0 with packets of at least one byte. The transport needs one of each.
    #[non_exhaustive]
    NoBulkEndpoint {
        /// The interface that lacked one.
        interface: u8,
    },
}

impl From<DescriptorError> for MassStorageError {
    /// The configuration's own refusal, as [`MassStorageError::Descriptor`].
    fn from(refusal: DescriptorError) -> MassStorageError {
        MassStorageError::Descriptor(refusal)
    }
}

/// One line in lower case with no closing period, naming the field a variant carries. A refused
/// configuration prints as its [`DescriptorError`] does.
impl core::fmt::Display for MassStorageError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Descriptor(refusal) => refusal.fmt(f),
            Self::NoBulkOnlyInterface => {
                f.write_str("no bulk-only mass storage interface in the configuration")
            }
            Self::NoBulkEndpoint { interface } => write!(
                f,
                "bulk-only interface {interface} lacks a bulk in or a bulk out endpoint"
            ),
        }
    }
}

/// A refused configuration prints as its own refusal, so `source` is `None` for every variant
/// and the message is not printed twice.
impl core::error::Error for MassStorageError {}

/// **A bulk-only mass storage interface, and its two endpoints.** Only [`find_mass_storage`]
/// builds one, so every value describes endpoints a device sent, and a later release may add a
/// field, so a pattern on it ends in `..`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct MassStorage {
    /// The `bConfigurationValue` to select with `SET_CONFIGURATION`.
    pub configuration: u8,
    /// The interface number, for the two class requests.
    pub interface: u8,
    /// The interface's subclass: the command set the command blocks are written in.
    /// [`SUBCLASS_SMALL_COMPUTER_SYSTEM_INTERFACE_TRANSPARENT_COMMAND_SET`] is the common one, and the caller decides
    /// whether it speaks the one the device names.
    pub subclass: u8,
    /// The bulk `IN` endpoint's number and direction (`0x81` for endpoint 1 `IN`), with the
    /// reserved bits 6:4 of `bEndpointAddress` cleared.
    pub bulk_in_endpoint: u8,
    /// The bulk `IN` endpoint's packet size in bytes (`wMaxPacketSize` bits 10:0), at least 1.
    pub bulk_in_maximum_packet_bytes: u16,
    /// The bulk `OUT` endpoint's number and direction (`0x02` for endpoint 2 `OUT`), with the
    /// reserved bits cleared.
    pub bulk_out_endpoint: u8,
    /// The bulk `OUT` endpoint's packet size in bytes, at least 1.
    pub bulk_out_maximum_packet_bytes: u16,
}

/// Whether `interface` is a bulk-only mass storage interface at alternate setting 0, of any
/// command set.
fn is_bulk_only(interface: &InterfaceDescriptor) -> bool {
    interface.alternate_setting == 0
        && interface.class == CLASS_MASS_STORAGE
        && interface.protocol == PROTOCOL_BULK_ONLY_TRANSPORT
}

/// The bulk-only interface the walk is inside, and the endpoints found in it so far: each an
/// address and a packet size.
struct Candidate {
    interface: InterfaceDescriptor,
    bulk_in: Option<(u8, u16)>,
    bulk_out: Option<(u8, u16)>,
}

/// **Find the bulk-only mass storage interface in a configuration**: the first interface of class
/// 8 and protocol 0x50 at alternate setting 0 that holds a bulk `IN` and a bulk `OUT` endpoint,
/// each numbered above 0 with packets of at least one byte. Within the interface the first
/// endpoint of each direction is taken, in the order the device sent them.
///
/// An interface that lacks one of the two is passed over for a later one that has both. The
/// match answers as soon as the second endpoint is read, so a later defect is never read. A
/// device with a `SuperSpeed` companion after each endpoint matches as one without: the walk
/// passes over the companions.
///
/// # Errors
///
/// [`MassStorageError::Descriptor`] for what [`ConfigurationWalk`] refuses. With no interface
/// found: [`MassStorageError::NoBulkEndpoint`] naming the last bulk-only interface if there
/// was one, else [`MassStorageError::NoBulkOnlyInterface`].
///
/// # Examples
///
/// The configuration of QEMU's `usb-storage` at high speed, as a Linux guest read it:
/// ```
/// use universal_serial_bus_host::mass_storage::{
///     MassStorageError, SUBCLASS_SMALL_COMPUTER_SYSTEM_INTERFACE_TRANSPARENT_COMMAND_SET, find_mass_storage,
/// };
///
/// # fn main() -> Result<(), MassStorageError> {
/// let configuration = [
///     9, 2, 32, 0, 1, 1, 5, 0xc0, 0, // configuration 1, 32 bytes, one interface
///     9, 4, 0, 0, 2, 8, 6, 0x50, 0, // interface 0: mass storage, SCSI, bulk-only
///     7, 5, 0x81, 2, 0, 2, 0, // endpoint 1 `IN`, bulk, 512 bytes
///     7, 5, 0x02, 2, 0, 2, 0, // endpoint 2 `OUT`, bulk, 512 bytes
/// ];
/// let storage = find_mass_storage(&configuration)?;
/// assert_eq!(storage.subclass, SUBCLASS_SMALL_COMPUTER_SYSTEM_INTERFACE_TRANSPARENT_COMMAND_SET);
/// assert_eq!((storage.bulk_in_endpoint, storage.bulk_out_endpoint), (0x81, 0x02));
/// assert_eq!(storage.bulk_in_maximum_packet_bytes, 512);
/// assert_eq!(storage.bulk_out_maximum_packet_bytes, 512);
/// # Ok(())
/// # }
/// ```
pub fn find_mass_storage(configuration: &[u8]) -> Result<MassStorage, MassStorageError> {
    let walk = ConfigurationWalk::new(configuration)?;
    let header = walk.header();

    // The bulk-only interface the walk is inside, if it is inside one.
    let mut candidate: Option<Candidate> = None;
    // The last bulk-only interface that ended without both endpoints, for the refusal.
    let mut incomplete: Option<u8> = None;

    for descriptor in walk {
        match descriptor? {
            WalkedDescriptor::Interface(interface) => {
                if let Some(left) = &candidate {
                    incomplete = Some(left.interface.number);
                }
                candidate = is_bulk_only(&interface).then_some(Candidate {
                    interface,
                    bulk_in: None,
                    bulk_out: None,
                });
            }
            // A bulk endpoint, numbered above 0 and able to carry a byte, of the interface the
            // walk is inside.
            WalkedDescriptor::Endpoint {
                endpoint_descriptor: endpoint,
                ..
            } if endpoint.transfer_type() == TransferType::Bulk
                && endpoint.number() != 0
                && endpoint.maximum_packet_bytes != 0 =>
            {
                let Some(found) = candidate.as_mut() else {
                    continue;
                };
                let slot = match endpoint.direction() {
                    Direction::DeviceToHost => &mut found.bulk_in,
                    Direction::HostToDevice => &mut found.bulk_out,
                };
                slot.get_or_insert((endpoint.number_and_direction, endpoint.maximum_packet_bytes));
                if let (Some(bulk_in), Some(bulk_out)) = (found.bulk_in, found.bulk_out) {
                    return Ok(MassStorage {
                        configuration: header.value,
                        interface: found.interface.number,
                        subclass: found.interface.subclass,
                        bulk_in_endpoint: bulk_in.0,
                        bulk_in_maximum_packet_bytes: bulk_in.1,
                        bulk_out_endpoint: bulk_out.0,
                        bulk_out_maximum_packet_bytes: bulk_out.1,
                    });
                }
            }
            // Interrupt and isochronous endpoints, companions, string and vendor descriptors:
            // none of them carries the transport.
            _ => {}
        }
    }
    match candidate.map(|left| left.interface.number).or(incomplete) {
        Some(interface) => Err(MassStorageError::NoBulkEndpoint { interface }),
        None => Err(MassStorageError::NoBulkOnlyInterface),
    }
}

/// **Bulk-Only Mass Storage Reset, on `interface`** (Bulk-Only Transport 1.0 section 3.1): the
/// first step of reset recovery (section 5.3.4), after which the host clears the halt on both bulk
/// endpoints ([`SetupPacket::clear_endpoint_halt`]). Sending them in order is the caller's.
///
/// # Examples
///
/// ```
/// use universal_serial_bus_host::mass_storage::bulk_only_mass_storage_reset;
///
/// assert_eq!(bulk_only_mass_storage_reset(0).to_le_bytes(), [0x21, 0xff, 0, 0, 0, 0, 0, 0]);
/// ```
pub const fn bulk_only_mass_storage_reset(interface: u8) -> SetupPacket {
    SetupPacket {
        request_type: RequestType::new(
            Direction::HostToDevice,
            RequestKind::Class,
            Recipient::Interface,
        ),
        request: BULK_ONLY_MASS_STORAGE_RESET,
        value: 0,
        index: interface as u16,
        length: 0,
    }
}

/// **Get Max LUN, on `interface`** (Bulk-Only Transport 1.0 section 3.2): a one-byte reply
/// naming the highest logical unit, which [`highest_logical_unit`] reads. A device with one
/// logical unit may stall the request instead, and section 3.2 tells the host to take that as
/// logical unit 0 alone.
///
/// # Examples
///
/// ```
/// use universal_serial_bus_host::mass_storage::get_maximum_logical_unit;
///
/// assert_eq!(get_maximum_logical_unit(0).to_le_bytes(), [0xa1, 0xfe, 0, 0, 0, 0, 1, 0]);
/// ```
pub const fn get_maximum_logical_unit(interface: u8) -> SetupPacket {
    SetupPacket {
        request_type: RequestType::new(
            Direction::DeviceToHost,
            RequestKind::Class,
            Recipient::Interface,
        ),
        request: GET_MAXIMUM_LOGICAL_UNIT,
        value: 0,
        index: interface as u16,
        length: 1,
    }
}

/// **The highest logical unit, read from Get Max LUN's reply.** The device's logical units are 0
/// to this one.
///
/// # Errors
///
/// - [`MaximumLogicalUnitError::WrongLength`] when `reply` is not exactly one byte.
/// - [`MaximumLogicalUnitError::AboveMaximum`] when its byte is above [`MAXIMUM_LOGICAL_UNIT`].
///
/// # Examples
///
/// QEMU's `usb-storage` answered a Linux guest with one byte, 0:
/// ```
/// use universal_serial_bus_host::mass_storage::{
///     LogicalUnit, MaximumLogicalUnitError, highest_logical_unit,
/// };
///
/// assert_eq!(highest_logical_unit(&[0]), Ok(LogicalUnit::FIRST));
/// assert!(matches!(
///     highest_logical_unit(&[16]),
///     Err(MaximumLogicalUnitError::AboveMaximum { highest_logical_unit: 16, .. })
/// ));
/// ```
pub fn highest_logical_unit(reply: &[u8]) -> Result<LogicalUnit, MaximumLogicalUnitError> {
    let [highest] = *reply else {
        return Err(MaximumLogicalUnitError::WrongLength {
            received_bytes: reply.len(),
        });
    };
    LogicalUnit::new(highest).ok_or(MaximumLogicalUnitError::AboveMaximum {
        highest_logical_unit: highest,
    })
}

/// **Why a reply to Get Max LUN was refused** (Bulk-Only Transport 1.0 section 3.2).
///
/// A later release may add a refusal, or a field to one, so a `match` on it ends in a wildcard
/// arm and a pattern on a variant's fields ends in `..`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum MaximumLogicalUnitError {
    /// The reply was not one byte.
    #[non_exhaustive]
    WrongLength {
        /// How many bytes arrived.
        received_bytes: usize,
    },
    /// The reply named a logical unit above [`MAXIMUM_LOGICAL_UNIT`], which four bits of
    /// `bCBWLUN` cannot address.
    #[non_exhaustive]
    AboveMaximum {
        /// The byte the device sent.
        highest_logical_unit: u8,
    },
}

/// One line in lower case with no closing period, naming the field a variant carries.
impl core::fmt::Display for MaximumLogicalUnitError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::WrongLength { received_bytes } => write!(
                f,
                "a maximum logical unit reply of {received_bytes} bytes, not 1"
            ),
            Self::AboveMaximum {
                highest_logical_unit,
            } => {
                write!(
                    f,
                    "a highest logical unit of {highest_logical_unit}, above 15"
                )
            }
        }
    }
}

/// Each refusal is a fact about the reply alone, so `source` is `None` for every variant.
impl core::error::Error for MaximumLogicalUnitError {}

/// **One command block wrapper** (Bulk-Only Transport 1.0 section 5.1): what the host sends on
/// the bulk `OUT` endpoint to start a command. Only [`CommandBlockWrapper::new`] builds one, so
/// every value has a command block of 1 to 16 bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CommandBlockWrapper {
    /// `dCBWTag`, which the device echoes in its status.
    tag: u32,
    /// `dCBWDataTransferLength`.
    data_transfer_bytes: u32,
    /// Bit 7 of `bmCBWFlags`.
    direction: Direction,
    /// `bCBWLUN`.
    logical_unit: LogicalUnit,
    /// `CBWCB`, zero past `command_block_bytes`.
    command_block: [u8; MAXIMUM_COMMAND_BLOCK_BYTES],
    /// `bCBWCBLength`, 1 to 16.
    command_block_bytes: u8,
}

impl CommandBlockWrapper {
    /// Build a wrapper. `tag` is the caller's to choose, and the device echoes it; a caller with
    /// one command in flight at a time may count up from 1. `data_transfer_bytes` is how many
    /// bytes the data stage moves, and `direction` which way: [`Direction::DeviceToHost`] for a
    /// read. Section 5.1 tells the device to ignore the direction when the length is 0.
    ///
    /// # Errors
    ///
    /// - [`CommandBlockError::Empty`] when `command_block` is empty.
    /// - [`CommandBlockError::TooLong`] when it is longer than [`MAXIMUM_COMMAND_BLOCK_BYTES`].
    ///
    /// # Examples
    ///
    /// The `INQUIRY` a Linux guest sent QEMU's `usb-storage`, the first command after Get Max LUN:
    /// ```
    /// use universal_serial_bus_host::mass_storage::{
    ///     CommandBlockError, CommandBlockWrapper, LogicalUnit,
    /// };
    /// use universal_serial_bus_host::request::Direction;
    ///
    /// # fn main() -> Result<(), CommandBlockError> {
    /// let inquiry = [0x12, 0, 0, 0, 36, 0];
    /// let wrapper =
    ///     CommandBlockWrapper::new(1, 36, Direction::DeviceToHost, LogicalUnit::FIRST, &inquiry)?;
    /// assert_eq!(
    ///     wrapper.to_le_bytes(),
    ///     [
    ///         0x55, 0x53, 0x42, 0x43, 1, 0, 0, 0, 36, 0, 0, 0, 0x80, 0, 6, //
    ///         0x12, 0, 0, 0, 36, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    ///     ]
    /// );
    /// # Ok(())
    /// # }
    /// ```
    pub fn new(
        tag: u32,
        data_transfer_bytes: u32,
        direction: Direction,
        logical_unit: LogicalUnit,
        command_block: &[u8],
    ) -> Result<CommandBlockWrapper, CommandBlockError> {
        if command_block.is_empty() {
            return Err(CommandBlockError::Empty);
        }
        if command_block.len() > MAXIMUM_COMMAND_BLOCK_BYTES {
            return Err(CommandBlockError::TooLong {
                command_block_bytes: command_block.len(),
            });
        }
        let mut block = [0u8; MAXIMUM_COMMAND_BLOCK_BYTES];
        block[..command_block.len()].copy_from_slice(command_block);
        Ok(CommandBlockWrapper {
            tag,
            data_transfer_bytes,
            direction,
            logical_unit,
            command_block: block,
            command_block_bytes: command_block.len() as u8,
        })
    }

    /// `dCBWTag`, which the device's status must echo.
    ///
    /// # Examples
    ///
    /// ```
    /// use universal_serial_bus_host::mass_storage::{CommandBlockWrapper, LogicalUnit};
    /// use universal_serial_bus_host::request::Direction;
    ///
    /// let unit = LogicalUnit::FIRST;
    /// let test_unit_ready = CommandBlockWrapper::new(2, 0, Direction::HostToDevice, unit, &[0; 6]);
    /// assert_eq!(test_unit_ready.map(|w| w.tag()), Ok(2));
    /// ```
    pub fn tag(&self) -> u32 {
        self.tag
    }

    /// `dCBWDataTransferLength`: how many bytes the data stage moves.
    ///
    /// # Examples
    ///
    /// ```
    /// use universal_serial_bus_host::mass_storage::{CommandBlockWrapper, LogicalUnit};
    /// use universal_serial_bus_host::request::Direction;
    ///
    /// let read_capacity = [0x25, 0, 0, 0, 0, 0, 0, 0, 0, 0];
    /// let unit = LogicalUnit::FIRST;
    /// let wrapper = CommandBlockWrapper::new(3, 8, Direction::DeviceToHost, unit, &read_capacity);
    /// assert_eq!(wrapper.map(|w| w.data_transfer_bytes()), Ok(8));
    /// ```
    #[doc(alias = "dCBWDataTransferLength")]
    pub fn data_transfer_bytes(&self) -> u32 {
        self.data_transfer_bytes
    }

    /// The 31 bytes to send on the bulk `OUT` endpoint, little-endian as section 5.1 lays them
    /// out, with the unused tail of the command block zero.
    ///
    /// # Examples
    ///
    /// ```
    /// use universal_serial_bus_host::mass_storage::{
    ///     COMMAND_BLOCK_WRAPPER_BYTES, CommandBlockWrapper, LogicalUnit,
    /// };
    /// use universal_serial_bus_host::request::Direction;
    ///
    /// let bytes = CommandBlockWrapper::new(7, 0, Direction::HostToDevice, LogicalUnit::FIRST, &[0; 6])
    ///     .map(|w| w.to_le_bytes());
    /// assert_eq!(bytes.map(|b| (b.len(), b[4], b[14])), Ok((COMMAND_BLOCK_WRAPPER_BYTES, 7, 6)));
    /// ```
    pub fn to_le_bytes(&self) -> [u8; COMMAND_BLOCK_WRAPPER_BYTES] {
        let mut bytes = [0u8; COMMAND_BLOCK_WRAPPER_BYTES];
        bytes[0..4].copy_from_slice(&COMMAND_BLOCK_WRAPPER_SIGNATURE.to_le_bytes());
        bytes[4..8].copy_from_slice(&self.tag.to_le_bytes());
        bytes[8..12].copy_from_slice(&self.data_transfer_bytes.to_le_bytes());
        bytes[12] = match self.direction {
            Direction::DeviceToHost => 0x80,
            Direction::HostToDevice => 0x00,
        };
        bytes[13] = self.logical_unit.get();
        bytes[14] = self.command_block_bytes;
        bytes[15..].copy_from_slice(&self.command_block);
        bytes
    }

    /// **Check the device's command status wrapper against this command** (Bulk-Only Transport
    /// 1.0 sections 5.2 and 6.3). The reply is accepted only when it is *valid*, exactly 13
    /// bytes with the right signature and this command's tag, and *meaningful*: a status of
    /// passed or failed with a residue no larger than the data asked for, or a phase error, whose
    /// residue section 6.3.2 does not define.
    ///
    /// # Errors
    ///
    /// [`CommandStatusError`], naming the first rule the reply breaks, in the order above. After
    /// a reply that is not valid, and after [`CommandStatus::PhaseError`], section 6.3 tells the
    /// host to run reset recovery.
    ///
    /// # Examples
    ///
    /// QEMU's reply to the `INQUIRY` in [`CommandBlockWrapper::new`]'s example:
    /// ```
    /// use universal_serial_bus_host::mass_storage::{
    ///     CommandBlockWrapper, CommandStatus, CommandStatusError, LogicalUnit,
    /// };
    /// use universal_serial_bus_host::request::Direction;
    ///
    /// # fn main() -> Result<(), CommandStatusError> {
    /// # let unit = LogicalUnit::FIRST;
    /// # let wrapper = CommandBlockWrapper::new(1, 36, Direction::DeviceToHost, unit, &[0x12, 0, 0, 0, 36, 0]);
    /// # let Ok(inquiry) = wrapper else { return Ok(()) };
    /// let reply = [0x55, 0x53, 0x42, 0x53, 1, 0, 0, 0, 0, 0, 0, 0, 0];
    /// assert_eq!(inquiry.check_status(&reply)?, CommandStatus::Passed { residue_bytes: 0 });
    /// # Ok(())
    /// # }
    /// ```
    pub fn check_status(&self, reply: &[u8]) -> Result<CommandStatus, CommandStatusError> {
        let Ok(bytes) = <[u8; COMMAND_STATUS_WRAPPER_BYTES]>::try_from(reply) else {
            return Err(CommandStatusError::WrongLength {
                received_bytes: reply.len(),
            });
        };
        let word = |at: usize| {
            u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
        };
        let signature = word(0);
        if signature != COMMAND_STATUS_WRAPPER_SIGNATURE {
            return Err(CommandStatusError::WrongSignature { signature });
        }
        let tag = word(4);
        if tag != self.tag {
            return Err(CommandStatusError::WrongTag {
                expected: self.tag,
                received: tag,
            });
        }
        let residue_bytes = word(8);
        let status = match bytes[12] {
            0 => CommandStatus::Passed { residue_bytes },
            1 => CommandStatus::Failed { residue_bytes },
            2 => return Ok(CommandStatus::PhaseError),
            status => return Err(CommandStatusError::UndefinedStatus { status }),
        };
        if residue_bytes > self.data_transfer_bytes {
            return Err(CommandStatusError::ResidueTooLarge {
                status: bytes[12],
                residue_bytes,
                data_transfer_bytes: self.data_transfer_bytes,
            });
        }
        Ok(status)
    }
}

/// **Why a command block wrapper was not built** (Bulk-Only Transport 1.0 section 5.1, where
/// `bCBWCBLength` is 1 to 16).
///
/// A later release may add a refusal, or a field to one, so a `match` on it ends in a wildcard
/// arm and a pattern on a variant's fields ends in `..`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum CommandBlockError {
    /// The command block was empty.
    Empty,
    /// The command block was longer than [`MAXIMUM_COMMAND_BLOCK_BYTES`].
    #[non_exhaustive]
    TooLong {
        /// How many bytes it held.
        command_block_bytes: usize,
    },
}

/// One line in lower case with no closing period, naming the field a variant carries.
impl core::fmt::Display for CommandBlockError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Empty => f.write_str("an empty command block"),
            Self::TooLong {
                command_block_bytes,
            } => write!(
                f,
                "a command block of {command_block_bytes} bytes, more than 16"
            ),
        }
    }
}

/// Each refusal is a fact about the command block alone, so `source` is `None` for every variant.
impl core::error::Error for CommandBlockError {}

/// **How a command ended**, from a command status wrapper that was valid and meaningful
/// (`bCSWStatus`, Bulk-Only Transport 1.0 section 5.2, table 5.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommandStatus {
    /// Status 0: the command passed.
    Passed {
        /// `dCSWDataResidue`: how many bytes of the data stage were not moved, never more than
        /// the wrapper's transfer length.
        #[doc(alias = "dCSWDataResidue")]
        residue_bytes: u32,
    },
    /// Status 1: the command failed, and the command set says how to learn why (for SCSI, a
    /// `REQUEST SENSE`).
    Failed {
        /// `dCSWDataResidue`, as for [`CommandStatus::Passed`].
        #[doc(alias = "dCSWDataResidue")]
        residue_bytes: u32,
    },
    /// Status 2: the device and host disagree about the command's stages. The host runs reset
    /// recovery (section 5.3.4).
    PhaseError,
}

/// **Why a command status wrapper was refused** (Bulk-Only Transport 1.0 section 6.3). The first
/// three variants make it not valid and the last two not meaningful; after any of them the host
/// cannot trust the transport's state, and section 6.3 tells it to run reset recovery.
///
/// A later release may add a refusal, or a field to one, so a `match` on it ends in a wildcard
/// arm and a pattern on a variant's fields ends in `..`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum CommandStatusError {
    /// The reply was not 13 bytes.
    #[non_exhaustive]
    WrongLength {
        /// How many bytes arrived.
        received_bytes: usize,
    },
    /// The first four bytes were not `USBS`.
    #[non_exhaustive]
    WrongSignature {
        /// What they were, read as a little-endian number.
        signature: u32,
    },
    /// The tag was not the command's: the reply belongs to another command.
    #[non_exhaustive]
    WrongTag {
        /// The command's tag.
        expected: u32,
        /// The reply's tag.
        received: u32,
    },
    /// A status other than 0, 1 and 2, which section 5.2 reserves or marks obsolete.
    #[non_exhaustive]
    UndefinedStatus {
        /// The status byte.
        status: u8,
    },
    /// A status of passed or failed whose residue exceeds the data the command asked for.
    /// Section 6.3 makes the reply not meaningful, and some devices miscount the residue of a
    /// command that did pass: Linux clamps such a residue to the transfer length and FreeBSD
    /// truncates it. The variant carries the status, so a caller that does the same can tell a
    /// passed command from a failed one.
    #[non_exhaustive]
    ResidueTooLarge {
        /// The status byte, `bCSWStatus`: 0 for passed or 1 for failed.
        #[doc(alias = "bCSWStatus")]
        status: u8,
        /// The reply's residue.
        #[doc(alias = "dCSWDataResidue")]
        residue_bytes: u32,
        /// The command's transfer length.
        data_transfer_bytes: u32,
    },
}

/// One line in lower case with no closing period, naming the fields a variant carries.
impl core::fmt::Display for CommandStatusError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::WrongLength { received_bytes } => write!(
                f,
                "a command status wrapper of {received_bytes} bytes, not 13"
            ),
            Self::WrongSignature { signature } => write!(
                f,
                "a command status wrapper signed {signature:#010x}, not 0x53425355"
            ),
            Self::WrongTag { expected, received } => write!(
                f,
                "a command status wrapper tagged {received} answering command {expected}"
            ),
            Self::UndefinedStatus { status } => {
                write!(f, "a command status wrapper with undefined status {status}")
            }
            Self::ResidueTooLarge {
                status,
                residue_bytes,
                data_transfer_bytes,
            } => write!(
                f,
                "a residue of {residue_bytes} bytes from a transfer of {data_transfer_bytes}, status {status}"
            ),
        }
    }
}

/// Each refusal is a fact about the reply alone, so `source` is `None` for every variant.
impl core::error::Error for CommandStatusError {}

#[cfg(test)]
mod tests {
    extern crate std;
    use std::string::ToString;

    use super::*;

    /// QEMU's `usb-storage` configuration at high speed, behind an Enhanced Host Controller Interface (EHCI) controller, as a Linux
    /// guest read it from sysfs.
    const QEMU_USB_STORAGE_HIGH_SPEED: [u8; 32] = [
        9, 2, 32, 0, 1, 1, 5, 0xc0, 0, // configuration
        9, 4, 0, 0, 2, 8, 6, 0x50, 0, // interface 0, mass storage, SCSI, bulk-only
        7, 5, 0x81, 2, 0, 2, 0, // endpoint 1 IN, bulk, 512 bytes
        7, 5, 0x02, 2, 0, 2, 0, // endpoint 2 OUT, bulk, 512 bytes
    ];

    /// The same device at `SuperSpeed`, behind an Extensible Host Controller Interface (xHCI) controller: 1024-byte packets, and a
    /// companion descriptor after each endpoint.
    const QEMU_USB_STORAGE_SUPERSPEED: [u8; 44] = [
        9, 2, 44, 0, 1, 1, 6, 0xc0, 0, //
        9, 4, 0, 0, 2, 8, 6, 0x50, 0, //
        7, 5, 0x81, 2, 0, 4, 0, //
        6, 0x30, 15, 0, 0, 0, // companion: 16 packets per burst
        7, 5, 0x02, 2, 0, 4, 0, //
        6, 0x30, 15, 0, 0, 0, //
    ];

    /// QEMU's `usb-mouse` configuration: a human interface device, which stores nothing.
    const QEMU_USB_MOUSE: [u8; 34] = [
        9, 2, 34, 0, 1, 1, 6, 0xa0, 50, //
        9, 4, 0, 0, 1, 3, 1, 2, 0, //
        9, 0x21, 1, 0, 0, 1, 0x22, 52, 0, //
        7, 5, 0x81, 3, 4, 0, 7, //
    ];

    /// The wrappers a Linux guest sent QEMU's `usb-storage` after Get Max LUN, in order, as
    /// usbmon recorded them: `INQUIRY`, `TEST UNIT READY`, `READ CAPACITY (10)`, `READ (10)` of block 0,
    /// and `MODE SENSE (6)`. Each entry is the tag, the transfer length, the direction, the
    /// command block, and the 31 bytes on the wire.
    #[allow(clippy::type_complexity)]
    const CAPTURED_COMMANDS: [(u32, u32, Direction, &[u8], [u8; 31]); 5] = [
        (
            1,
            36,
            Direction::DeviceToHost,
            &[0x12, 0, 0, 0, 36, 0],
            [
                0x55, 0x53, 0x42, 0x43, 1, 0, 0, 0, 0x24, 0, 0, 0, 0x80, 0, 6, //
                0x12, 0, 0, 0, 0x24, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
            ],
        ),
        (
            2,
            0,
            Direction::HostToDevice,
            &[0, 0, 0, 0, 0, 0],
            [
                0x55, 0x53, 0x42, 0x43, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 6, //
                0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
            ],
        ),
        (
            3,
            8,
            Direction::DeviceToHost,
            &[0x25, 0, 0, 0, 0, 0, 0, 0, 0, 0],
            [
                0x55, 0x53, 0x42, 0x43, 3, 0, 0, 0, 8, 0, 0, 0, 0x80, 0, 10, //
                0x25, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
            ],
        ),
        (
            4,
            512,
            Direction::DeviceToHost,
            &[0x28, 0, 0, 0, 0, 0, 0, 0, 1, 0],
            [
                0x55, 0x53, 0x42, 0x43, 4, 0, 0, 0, 0, 2, 0, 0, 0x80, 0, 10, //
                0x28, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0,
            ],
        ),
        (
            5,
            192,
            Direction::DeviceToHost,
            &[0x1a, 0, 0x3f, 0, 0xc0, 0],
            [
                0x55, 0x53, 0x42, 0x43, 5, 0, 0, 0, 0xc0, 0, 0, 0, 0x80, 0, 6, //
                0x1a, 0, 0x3f, 0, 0xc0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
            ],
        ),
    ];

    /// The status wrapper QEMU answered each captured command with: its tag, a residue of 0 and
    /// status passed.
    fn captured_status(tag: u8) -> [u8; 13] {
        [0x55, 0x53, 0x42, 0x53, tag, 0, 0, 0, 0, 0, 0, 0, 0]
    }

    /// A wrapper with this tag and transfer length, for the status tests.
    fn command(tag: u32, data_transfer_bytes: u32) -> CommandBlockWrapper {
        CommandBlockWrapper::new(
            tag,
            data_transfer_bytes,
            Direction::DeviceToHost,
            LogicalUnit::FIRST,
            &[0; 6],
        )
        .unwrap()
    }

    #[test]
    fn qemus_storage_is_found_at_high_speed() {
        assert_eq!(
            find_mass_storage(&QEMU_USB_STORAGE_HIGH_SPEED),
            Ok(MassStorage {
                configuration: 1,
                interface: 0,
                subclass: SUBCLASS_SMALL_COMPUTER_SYSTEM_INTERFACE_TRANSPARENT_COMMAND_SET,
                bulk_in_endpoint: 0x81,
                bulk_in_maximum_packet_bytes: 512,
                bulk_out_endpoint: 0x02,
                bulk_out_maximum_packet_bytes: 512,
            })
        );
    }

    #[test]
    fn qemus_storage_is_found_at_superspeed_past_the_companions() {
        assert_eq!(
            find_mass_storage(&QEMU_USB_STORAGE_SUPERSPEED),
            Ok(MassStorage {
                configuration: 1,
                interface: 0,
                subclass: SUBCLASS_SMALL_COMPUTER_SYSTEM_INTERFACE_TRANSPARENT_COMMAND_SET,
                bulk_in_endpoint: 0x81,
                bulk_in_maximum_packet_bytes: 1024,
                bulk_out_endpoint: 0x02,
                bulk_out_maximum_packet_bytes: 1024,
            })
        );
    }

    #[test]
    fn a_mouse_stores_nothing() {
        assert_eq!(
            find_mass_storage(&QEMU_USB_MOUSE),
            Err(MassStorageError::NoBulkOnlyInterface)
        );
    }

    #[test]
    fn the_command_set_is_reported_not_chosen() {
        let mut configuration = QEMU_USB_STORAGE_HIGH_SPEED;
        configuration[15] = 2; // the MMC-5 (ATAPI) command set
        assert_eq!(find_mass_storage(&configuration).map(|s| s.subclass), Ok(2));
    }

    #[test]
    fn another_transport_or_alternate_setting_is_not_bulk_only() {
        let mut usb_attached = QEMU_USB_STORAGE_HIGH_SPEED;
        usb_attached[16] = 0x62; // the USB Attached SCSI protocol
        assert_eq!(
            find_mass_storage(&usb_attached),
            Err(MassStorageError::NoBulkOnlyInterface)
        );
        let mut control_bulk_interrupt = QEMU_USB_STORAGE_HIGH_SPEED;
        control_bulk_interrupt[16] = 0x00;
        assert_eq!(
            find_mass_storage(&control_bulk_interrupt),
            Err(MassStorageError::NoBulkOnlyInterface)
        );
        let mut alternate = QEMU_USB_STORAGE_HIGH_SPEED;
        alternate[12] = 1;
        assert_eq!(
            find_mass_storage(&alternate),
            Err(MassStorageError::NoBulkOnlyInterface)
        );
        let mut not_storage = QEMU_USB_STORAGE_HIGH_SPEED;
        not_storage[14] = 0xff;
        assert_eq!(
            find_mass_storage(&not_storage),
            Err(MassStorageError::NoBulkOnlyInterface)
        );
    }

    #[test]
    fn both_bulk_endpoints_are_needed() {
        // Endpoint 2 turned IN: two IN endpoints and no OUT.
        let mut two_in = QEMU_USB_STORAGE_HIGH_SPEED;
        two_in[27] = 0x82;
        assert_eq!(
            find_mass_storage(&two_in),
            Err(MassStorageError::NoBulkEndpoint { interface: 0 })
        );
        // Endpoint 1 turned interrupt.
        let mut interrupt = QEMU_USB_STORAGE_HIGH_SPEED;
        interrupt[21] = 3;
        assert_eq!(
            find_mass_storage(&interrupt),
            Err(MassStorageError::NoBulkEndpoint { interface: 0 })
        );
        // Endpoint 1 numbered 0.
        let mut zero = QEMU_USB_STORAGE_HIGH_SPEED;
        zero[20] = 0x80;
        assert_eq!(
            find_mass_storage(&zero),
            Err(MassStorageError::NoBulkEndpoint { interface: 0 })
        );
        // Endpoint 2 with packets of no bytes.
        let mut empty = QEMU_USB_STORAGE_HIGH_SPEED;
        empty[29] = 0;
        empty[30] = 0;
        assert_eq!(
            find_mass_storage(&empty),
            Err(MassStorageError::NoBulkEndpoint { interface: 0 })
        );
    }

    /// An interface that lacks an endpoint is passed over for a later one that has both, and
    /// the first endpoint of each direction is taken.
    #[test]
    fn a_later_whole_interface_is_taken() {
        let configuration: [u8; 55] = [
            9, 2, 55, 0, 2, 1, 0, 0x80, 50, //
            9, 4, 0, 0, 1, 8, 6, 0x50, 0, // interface 0: only an IN endpoint
            7, 5, 0x81, 2, 0x40, 0, 0, //
            9, 4, 1, 0, 3, 8, 6, 0x50, 0, // interface 1: OUT, IN, then a second IN
            7, 5, 0x03, 2, 0x40, 0, 0, //
            7, 5, 0x84, 2, 0x40, 0, 0, //
            7, 5, 0x85, 2, 0x40, 0, 0, //
        ];
        assert_eq!(
            find_mass_storage(&configuration).map(|s| (
                s.interface,
                s.bulk_in_endpoint,
                s.bulk_out_endpoint
            )),
            Ok((1, 0x84, 0x03))
        );
        // With interface 1 cut, interface 0 is named as the one that lacked an endpoint.
        let mut cut = [0u8; 25];
        cut.copy_from_slice(&configuration[..25]);
        cut[2] = 25;
        cut[4] = 1;
        assert_eq!(
            find_mass_storage(&cut),
            Err(MassStorageError::NoBulkEndpoint { interface: 0 })
        );
        // With interface 1 left without its IN endpoints, it is the one named.
        let mut short = [0u8; 41];
        short.copy_from_slice(&configuration[..41]);
        short[2] = 41;
        assert_eq!(
            find_mass_storage(&short),
            Err(MassStorageError::NoBulkEndpoint { interface: 1 })
        );
    }

    #[test]
    fn a_refused_configuration_is_the_descriptor_error() {
        assert!(matches!(
            find_mass_storage(&QEMU_USB_STORAGE_HIGH_SPEED[..8]),
            Err(MassStorageError::Descriptor(_))
        ));
        let error = find_mass_storage(&QEMU_USB_STORAGE_HIGH_SPEED[..8]).unwrap_err();
        let MassStorageError::Descriptor(inner) = error else {
            panic!("a descriptor error")
        };
        assert_eq!(error.to_string(), inner.to_string());
        assert_eq!(MassStorageError::from(inner), error);
    }

    #[test]
    fn the_class_requests_are_the_captured_ones() {
        // The Get Max LUN a Linux guest sent QEMU's storage, and its one-byte reply.
        assert_eq!(
            get_maximum_logical_unit(0).to_le_bytes(),
            [0xa1, 0xfe, 0, 0, 0, 0, 1, 0]
        );
        assert_eq!(highest_logical_unit(&[0]), Ok(LogicalUnit::FIRST));
        assert_eq!(
            bulk_only_mass_storage_reset(3).to_le_bytes(),
            [0x21, 0xff, 0, 0, 3, 0, 0, 0]
        );
        assert_eq!(get_maximum_logical_unit(3).index, 3);
    }

    #[test]
    fn the_highest_logical_unit_reply_is_one_byte_of_at_most_fifteen() {
        assert_eq!(highest_logical_unit(&[15]).map(LogicalUnit::get), Ok(15));
        assert_eq!(
            highest_logical_unit(&[16]),
            Err(MaximumLogicalUnitError::AboveMaximum {
                highest_logical_unit: 16
            })
        );
        assert_eq!(
            highest_logical_unit(&[0xff]),
            Err(MaximumLogicalUnitError::AboveMaximum {
                highest_logical_unit: 0xff
            })
        );
        assert_eq!(
            highest_logical_unit(&[]),
            Err(MaximumLogicalUnitError::WrongLength { received_bytes: 0 })
        );
        assert_eq!(
            highest_logical_unit(&[0, 0]),
            Err(MaximumLogicalUnitError::WrongLength { received_bytes: 2 })
        );
    }

    #[test]
    fn a_logical_unit_is_zero_to_fifteen() {
        for number in 0..=MAXIMUM_LOGICAL_UNIT {
            assert_eq!(LogicalUnit::new(number).map(LogicalUnit::get), Some(number));
        }
        for number in MAXIMUM_LOGICAL_UNIT + 1..=u8::MAX {
            assert_eq!(LogicalUnit::new(number), None);
        }
        assert_eq!(LogicalUnit::FIRST.get(), 0);
        assert!(LogicalUnit::FIRST < LogicalUnit::new(1).unwrap());
    }

    #[test]
    fn the_captured_wrappers_are_rebuilt_byte_for_byte() {
        for (tag, length, direction, block, wire) in CAPTURED_COMMANDS {
            let wrapper =
                CommandBlockWrapper::new(tag, length, direction, LogicalUnit::FIRST, block)
                    .unwrap();
            assert_eq!(wrapper.to_le_bytes(), wire, "command {tag}");
            assert_eq!(wrapper.tag(), tag);
            assert_eq!(wrapper.data_transfer_bytes(), length);
            // And QEMU's reply to each passes.
            assert_eq!(
                wrapper.check_status(&captured_status(wire[4])),
                Ok(CommandStatus::Passed { residue_bytes: 0 })
            );
        }
    }

    #[test]
    fn the_wrapper_carries_one_to_sixteen_bytes_for_units_up_to_fifteen() {
        let in_ = Direction::DeviceToHost;
        let zero = LogicalUnit::FIRST;
        assert_eq!(
            CommandBlockWrapper::new(1, 0, in_, zero, &[]),
            Err(CommandBlockError::Empty)
        );
        assert_eq!(
            CommandBlockWrapper::new(1, 0, in_, zero, &[0; 17]),
            Err(CommandBlockError::TooLong {
                command_block_bytes: 17
            })
        );
        let fifteen = LogicalUnit::new(15).unwrap();
        let widest = CommandBlockWrapper::new(1, 0, in_, fifteen, &[0xaa; 16]).unwrap();
        let bytes = widest.to_le_bytes();
        assert_eq!((bytes[13], bytes[14]), (15, 16));
        assert_eq!(bytes[15..], [0xaa; 16]);
        let narrowest = CommandBlockWrapper::new(1, 0, in_, zero, &[0xaa]).unwrap();
        assert_eq!(narrowest.to_le_bytes()[14..17], [1, 0xaa, 0]);
    }

    #[test]
    fn a_status_must_be_valid() {
        let wrapper = command(1, 36);
        let reply = captured_status(1);
        assert_eq!(
            wrapper.check_status(&reply[..12]),
            Err(CommandStatusError::WrongLength { received_bytes: 12 })
        );
        assert_eq!(
            wrapper.check_status(&[0; 14]),
            Err(CommandStatusError::WrongLength { received_bytes: 14 })
        );
        let mut signed = reply;
        signed[3] = 0x43; // `USBC`, a command wrapper echoed back
        assert_eq!(
            wrapper.check_status(&signed),
            Err(CommandStatusError::WrongSignature {
                signature: 0x4342_5355
            })
        );
        assert_eq!(
            wrapper.check_status(&captured_status(2)),
            Err(CommandStatusError::WrongTag {
                expected: 1,
                received: 2
            })
        );
    }

    #[test]
    fn a_status_must_be_meaningful() {
        let wrapper = command(1, 36);
        let mut reply = captured_status(1);
        reply[12] = 3;
        assert_eq!(
            wrapper.check_status(&reply),
            Err(CommandStatusError::UndefinedStatus { status: 3 })
        );
        // A residue as large as the transfer passes; one byte more does not.
        reply[12] = 1;
        reply[8] = 36;
        assert_eq!(
            wrapper.check_status(&reply),
            Ok(CommandStatus::Failed { residue_bytes: 36 })
        );
        reply[8] = 37;
        assert_eq!(
            wrapper.check_status(&reply),
            Err(CommandStatusError::ResidueTooLarge {
                status: 1,
                residue_bytes: 37,
                data_transfer_bytes: 36
            })
        );
        // The refusal keeps the status, so a passed command is told from a failed one.
        reply[12] = 0;
        assert_eq!(
            wrapper.check_status(&reply),
            Err(CommandStatusError::ResidueTooLarge {
                status: 0,
                residue_bytes: 37,
                data_transfer_bytes: 36
            })
        );
        // A phase error is taken whatever its residue says.
        reply[12] = 2;
        reply[11] = 0xff;
        assert_eq!(wrapper.check_status(&reply), Ok(CommandStatus::PhaseError));
        // The residue is read little-endian, all four bytes.
        let wide = command(9, 0x0102_0304);
        let mut residue = captured_status(9);
        residue[8..12].copy_from_slice(&[4, 3, 2, 1]);
        assert_eq!(
            wide.check_status(&residue),
            Ok(CommandStatus::Passed {
                residue_bytes: 0x0102_0304
            })
        );
    }

    #[test]
    fn the_refusals_name_their_fact() {
        assert_eq!(
            MassStorageError::NoBulkOnlyInterface.to_string(),
            "no bulk-only mass storage interface in the configuration"
        );
        assert_eq!(
            MassStorageError::NoBulkEndpoint { interface: 2 }.to_string(),
            "bulk-only interface 2 lacks a bulk in or a bulk out endpoint"
        );
        assert_eq!(
            CommandStatusError::WrongLength { received_bytes: 12 }.to_string(),
            "a command status wrapper of 12 bytes, not 13"
        );
        assert_eq!(
            CommandStatusError::WrongSignature {
                signature: 0x4342_5355
            }
            .to_string(),
            "a command status wrapper signed 0x43425355, not 0x53425355"
        );
        assert_eq!(
            CommandStatusError::WrongTag {
                expected: 1,
                received: 2
            }
            .to_string(),
            "a command status wrapper tagged 2 answering command 1"
        );
        assert_eq!(
            CommandStatusError::UndefinedStatus { status: 4 }.to_string(),
            "a command status wrapper with undefined status 4"
        );
        assert_eq!(
            CommandStatusError::ResidueTooLarge {
                status: 0,
                residue_bytes: 37,
                data_transfer_bytes: 36
            }
            .to_string(),
            "a residue of 37 bytes from a transfer of 36, status 0"
        );
        assert_eq!(
            CommandBlockError::Empty.to_string(),
            "an empty command block"
        );
        assert_eq!(
            CommandBlockError::TooLong {
                command_block_bytes: 17
            }
            .to_string(),
            "a command block of 17 bytes, more than 16"
        );
        assert_eq!(
            MaximumLogicalUnitError::WrongLength { received_bytes: 2 }.to_string(),
            "a maximum logical unit reply of 2 bytes, not 1"
        );
        assert_eq!(
            MaximumLogicalUnitError::AboveMaximum {
                highest_logical_unit: 16
            }
            .to_string(),
            "a highest logical unit of 16, above 15"
        );
    }
}

#[cfg(kani)]
mod verification {
    use super::{
        COMMAND_BLOCK_WRAPPER_SIGNATURE, COMMAND_STATUS_WRAPPER_BYTES,
        COMMAND_STATUS_WRAPPER_SIGNATURE, CommandBlockError, CommandBlockWrapper, CommandStatus,
        LogicalUnit, MAXIMUM_COMMAND_BLOCK_BYTES, MAXIMUM_LOGICAL_UNIT, find_mass_storage,
        highest_logical_unit,
    };
    use crate::request::Direction;

    /// Falsification: replayable `falsifications/mass_storage.verification.the_mass_storage_match_is_total_and_accepts_only_two_bulk_endpoints.patch`
    /// **The mass storage match never panics, and anything it accepts is one bulk `IN` and one
    /// bulk `OUT` endpoint, each numbered above 0 with packets of at least a byte**, for every
    /// configuration of up to 32 bytes the solver can choose. 32 bytes is the shortest
    /// configuration that holds two endpoints after an interface, so the assertions are reached.
    #[kani::proof]
    #[kani::unwind(14)]
    fn the_mass_storage_match_is_total_and_accepts_only_two_bulk_endpoints() {
        let bytes: [u8; 32] = kani::any();
        let len: usize = kani::any();
        kani::assume(len <= bytes.len());
        let found = find_mass_storage(&bytes[..len]);
        if let Ok(storage) = found {
            assert!(
                storage.bulk_in_endpoint & 0x80 != 0,
                "the IN endpoint is IN"
            );
            assert!(
                storage.bulk_out_endpoint & 0x80 == 0,
                "the OUT endpoint is OUT"
            );
            assert!(storage.bulk_in_endpoint & 0x0f != 0, "never endpoint zero");
            assert!(storage.bulk_out_endpoint & 0x0f != 0, "never endpoint zero");
            assert!(
                storage.bulk_in_maximum_packet_bytes != 0,
                "IN packets carry a byte"
            );
            assert!(
                storage.bulk_out_maximum_packet_bytes != 0,
                "OUT packets carry a byte"
            );
        }
        // Not vacuous: some 32-byte configuration is accepted.
        kani::cover!(found.is_ok());
    }

    /// Falsification: replayable `falsifications/mass_storage.verification.the_command_block_wrapper_is_built_exactly_as_section_five_one_lays_it_out.patch`
    /// **The wrapper builder never panics, accepts exactly the command blocks of 1 to 16 bytes,
    /// names the length it refuses, and lays out every field where section 5.1 puts it**, for
    /// every tag, length, direction and logical unit, and every command block of up to 17 bytes.
    #[kani::proof]
    #[kani::unwind(18)]
    fn the_command_block_wrapper_is_built_exactly_as_section_five_one_lays_it_out() {
        let tag: u32 = kani::any();
        let data_transfer_bytes: u32 = kani::any();
        let direction = if kani::any() {
            Direction::DeviceToHost
        } else {
            Direction::HostToDevice
        };
        let number: u8 = kani::any();
        kani::assume(number <= MAXIMUM_LOGICAL_UNIT);
        let Some(logical_unit) = LogicalUnit::new(number) else {
            panic!("every number up to 15 is a logical unit")
        };
        let block: [u8; MAXIMUM_COMMAND_BLOCK_BYTES + 1] = kani::any();
        let len: usize = kani::any();
        kani::assume(len <= block.len());
        let built = CommandBlockWrapper::new(
            tag,
            data_transfer_bytes,
            direction,
            logical_unit,
            &block[..len],
        );
        assert!(
            built.is_ok() == (1..=MAXIMUM_COMMAND_BLOCK_BYTES).contains(&len),
            "exactly the blocks of 1 to 16 bytes"
        );
        match built {
            Err(CommandBlockError::Empty) => assert!(len == 0, "empty names an empty block"),
            Err(CommandBlockError::TooLong {
                command_block_bytes,
            }) => assert!(
                command_block_bytes == len && len > MAXIMUM_COMMAND_BLOCK_BYTES,
                "too long names the length of a long block"
            ),
            Ok(_) => {}
        }
        if let Ok(wrapper) = built {
            let bytes = wrapper.to_le_bytes();
            assert!(
                bytes[0..4] == COMMAND_BLOCK_WRAPPER_SIGNATURE.to_le_bytes(),
                "signature"
            );
            assert!(bytes[4..8] == tag.to_le_bytes(), "tag");
            assert!(bytes[8..12] == data_transfer_bytes.to_le_bytes(), "length");
            let flags = if direction == Direction::DeviceToHost {
                0x80
            } else {
                0
            };
            assert!(bytes[12] == flags, "direction in bit 7, the rest zero");
            assert!(bytes[13] == number, "logical unit");
            assert!(usize::from(bytes[14]) == len, "command block length");
            for at in 0..MAXIMUM_COMMAND_BLOCK_BYTES {
                let expected = if at < len { block[at] } else { 0 };
                assert!(bytes[15 + at] == expected, "the block, then zero");
            }
        }
    }

    /// Falsification: replayable `falsifications/mass_storage.verification.the_highest_logical_unit_reader_is_total_and_accepts_only_one_byte_up_to_fifteen.patch`
    /// **The Get Max LUN reader never panics, accepts exactly a reply of one byte of at most 15
    /// and answers that byte, and names the length or the byte it refuses**, for every reply of up
    /// to two bytes.
    #[kani::proof]
    #[kani::unwind(3)]
    fn the_highest_logical_unit_reader_is_total_and_accepts_only_one_byte_up_to_fifteen() {
        let reply: [u8; 2] = kani::any();
        let len: usize = kani::any();
        kani::assume(len <= reply.len());
        match highest_logical_unit(&reply[..len]) {
            Ok(highest) => {
                assert!(len == 1, "one byte");
                assert!(highest.get() == reply[0], "the byte read");
                assert!(highest.get() <= MAXIMUM_LOGICAL_UNIT, "at most 15");
            }
            Err(super::MaximumLogicalUnitError::WrongLength { received_bytes }) => {
                assert!(len != 1 && received_bytes == len, "the length named");
            }
            Err(super::MaximumLogicalUnitError::AboveMaximum {
                highest_logical_unit,
            }) => {
                assert!(len == 1, "one byte");
                assert!(highest_logical_unit == reply[0], "the byte named");
                assert!(highest_logical_unit > MAXIMUM_LOGICAL_UNIT, "above 15");
            }
        }
    }

    /// Falsification: replayable `falsifications/mass_storage.verification.the_status_check_is_total_and_accepts_only_valid_meaningful_answers.patch`
    /// **The status check never panics, and accepts a reply only when it is 13 bytes with the
    /// status signature and the command's tag, and a residue within the transfer unless it is a
    /// phase error**, for every command and every reply of up to 14 bytes.
    #[kani::proof]
    #[kani::unwind(15)]
    fn the_status_check_is_total_and_accepts_only_valid_meaningful_answers() {
        let tag: u32 = kani::any();
        let data_transfer_bytes: u32 = kani::any();
        let Ok(wrapper) = CommandBlockWrapper::new(
            tag,
            data_transfer_bytes,
            Direction::DeviceToHost,
            LogicalUnit::FIRST,
            &[0],
        ) else {
            panic!("a one-byte block for unit 0 is always accepted")
        };
        let reply: [u8; COMMAND_STATUS_WRAPPER_BYTES + 1] = kani::any();
        let len: usize = kani::any();
        kani::assume(len <= reply.len());
        let checked = wrapper.check_status(&reply[..len]);
        if let Ok(status) = checked {
            assert!(len == COMMAND_STATUS_WRAPPER_BYTES, "13 bytes");
            assert!(
                reply[0..4] == COMMAND_STATUS_WRAPPER_SIGNATURE.to_le_bytes(),
                "the status signature"
            );
            assert!(reply[4..8] == tag.to_le_bytes(), "the command's tag");
            let residue = u32::from_le_bytes([reply[8], reply[9], reply[10], reply[11]]);
            match status {
                CommandStatus::Passed {
                    residue_bytes: read,
                } => {
                    assert!(reply[12] == 0 && read == residue, "passed");
                    assert!(read <= data_transfer_bytes, "residue within the transfer");
                }
                CommandStatus::Failed {
                    residue_bytes: read,
                } => {
                    assert!(reply[12] == 1 && read == residue, "failed");
                    assert!(read <= data_transfer_bytes, "residue within the transfer");
                }
                CommandStatus::PhaseError => assert!(reply[12] == 2, "phase error"),
            }
        }
        kani::cover!(checked.is_ok());
    }
}
