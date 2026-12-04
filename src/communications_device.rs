//! **A serial port on the abstract control model** (USB Class Definitions for Communications
//! Devices 1.2, called CDC 1.2 below, and the USB Communications Class Subclass Specification for
//! public switched telephone network (PSTN) Devices 1.2, called PSTN 1.2 below).
//!
//! A communications device class (CDC) device that behaves as a serial port, such as a modem, a
//! microcontroller's console or a debug probe's terminal, offers two interfaces. The
//! communications interface, of class 2 and subclass 2 (the abstract control model, ACM), takes
//! the class requests and sends notifications on an interrupt `IN` endpoint. The data interface,
//! of class 10, carries the bytes of the serial line on a bulk `IN` and a bulk `OUT` endpoint. A
//! union functional descriptor in the communications interface names the data interface.
//!
//! - [`find_abstract_control_model`] matches the two interfaces on the chapter 9
//!   [`ConfigurationWalk`], reading the functional descriptors from its class descriptors.
//! - [`set_line_coding`], [`get_line_coding`], [`set_control_line_state`] and [`send_break`]
//!   build the class requests of PSTN 1.2 section 6.3, and [`LineCoding`] is the seven bytes the
//!   first two carry.
//! - [`SerialState::parse`] reads the `SERIAL_STATE` notification of PSTN 1.2
//!   section 6.5, which reports the carrier lines, a break and line errors, and
//!   [`SerialStateReassembler`] puts one together from the packets of an endpoint narrower than it.
//!
//! The bytes on the data interface, the transfers themselves and the other subclasses of
//! CDC 1.2 (Ethernet, network control, mobile broadband) are the caller's.

use crate::descriptor::{
    ConfigurationWalk, DescriptorError, EndpointDescriptor, InterfaceDescriptor, TransferType,
    WalkedDescriptor,
};
use crate::request::{Direction, Recipient, RequestKind, RequestType, SetupPacket};

/// The communications interface class (CDC 1.2 section 4.2), also the communications device
/// class at the device level.
#[doc(alias = "CDC")]
pub const CLASS_COMMUNICATIONS: u8 = 0x02;
/// The data interface class (CDC 1.2 section 4.5), which carries the serial line's bytes.
#[doc(alias = "CDC_DATA")]
pub const CLASS_DATA: u8 = 0x0a;
/// The abstract control model subclass (CDC 1.2 section 4.3, table 4).
#[doc(alias = "ACM")]
pub const SUBCLASS_ABSTRACT_CONTROL_MODEL: u8 = 0x02;
/// The highest communications protocol code a serial port reports (CDC 1.2 section 4.4, table
/// 5): 0 is no class-specific protocol, and 1 to 6 are the modem command sets of V.250 and the
/// mobile telephone standards that table names. Code 7 is the Ethernet emulation model, 0xfe an
/// external protocol and 0xff a vendor's own, often a network device's Remote Network Driver
/// Interface Specification (RNDIS); none of them is a serial port.
pub const MAXIMUM_SERIAL_PROTOCOL: u8 = 0x06;

/// `bDescriptorType` of a functional descriptor in an interface (CDC 1.2 section 5.2.3, table 12).
#[doc(alias = "CS_INTERFACE")]
pub const CLASS_SPECIFIC_INTERFACE_DESCRIPTOR_TYPE: u8 = 0x24;
/// `bDescriptorSubtype` of the header functional descriptor (CDC 1.2 section 5.2.3, table 13),
/// which opens the functional descriptors.
const HEADER: u8 = 0x00;
/// `bDescriptorSubtype` of the abstract control management functional descriptor (table 13).
const ABSTRACT_CONTROL_MANAGEMENT: u8 = 0x02;
/// `bDescriptorSubtype` of the union functional descriptor (table 13).
const UNION: u8 = 0x06;

/// `bmCapabilities` bit 0 of the abstract control management functional descriptor (PSTN 1.2
/// section 5.3.2): the device takes `SET_COMM_FEATURE`, `CLEAR_COMM_FEATURE` and
/// `GET_COMM_FEATURE`.
pub const CAPABILITY_COMMUNICATIONS_FEATURE: u8 = 0x1;
/// `bmCapabilities` bit 1: the device takes [`SET_LINE_CODING`], [`GET_LINE_CODING`] and
/// [`SET_CONTROL_LINE_STATE`], and sends [`SERIAL_STATE`].
pub const CAPABILITY_LINE_CODING: u8 = 0x2;
/// `bmCapabilities` bit 2: the device takes [`SEND_BREAK`].
pub const CAPABILITY_SEND_BREAK: u8 = 0x4;
/// `bmCapabilities` bit 3: the device sends the `NETWORK_CONNECTION` notification.
pub const CAPABILITY_NETWORK_CONNECTION: u8 = 0x8;

/// The class request `SET_LINE_CODING` (PSTN 1.2 section 6.3, table 13 of CDC 1.2).
pub const SET_LINE_CODING: u8 = 0x20;
/// The class request `GET_LINE_CODING` (PSTN 1.2 section 6.3).
pub const GET_LINE_CODING: u8 = 0x21;
/// The class request `SET_CONTROL_LINE_STATE` (PSTN 1.2 section 6.3).
pub const SET_CONTROL_LINE_STATE: u8 = 0x22;
/// The class request `SEND_BREAK` (PSTN 1.2 section 6.3).
pub const SEND_BREAK: u8 = 0x23;
/// The `SEND_BREAK` duration that holds the break until the next `SEND_BREAK` (PSTN 1.2 section
/// 6.3), in place of a count of milliseconds.
pub const BREAK_UNTIL_STOPPED: u16 = 0xffff;
/// The notification code `SERIAL_STATE` (PSTN 1.2 section 6.5, table 20 of CDC 1.2).
pub const SERIAL_STATE: u8 = 0x20;

/// How many bytes the line coding structure holds (PSTN 1.2 section 6.3, `GetLineCoding`).
pub const LINE_CODING_BYTES: usize = 7;
/// How many bytes a `SERIAL_STATE` notification holds: an eight-byte header like a setup
/// packet's, and the two-byte state (PSTN 1.2 section 6.5).
pub const SERIAL_STATE_NOTIFICATION_BYTES: usize = 10;

/// **Why no serial port on the abstract control model was found.** Each names the fact a person
/// at the bench needs.
///
/// A later release may add a refusal, or a field to one, so a `match` on it ends in a wildcard
/// arm and a pattern on a variant's fields ends in `..`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum AbstractControlModelError {
    /// The configuration itself was refused, before the two interfaces were found.
    Descriptor(DescriptorError),
    /// The configuration has no interface of class 2, subclass 2 and a serial protocol (0 to 6) at
    /// alternate setting 0. The device is no serial port, is another kind of communications
    /// device (Ethernet, a network control model), or speaks a vendor's protocol, as a network
    /// device on RNDIS does.
    NoAbstractControlModel,
    /// A communications interface without the header, the abstract control management or the
    /// union functional descriptor, or with a union that does not name it as the controlling
    /// interface.
    #[non_exhaustive]
    NoFunctionalDescriptor {
        /// The communications interface.
        interface: u8,
    },
    /// A communications interface without an interrupt `IN` endpoint, numbered above 0 with
    /// packets of at least one byte, for its notifications.
    #[non_exhaustive]
    NoNotificationEndpoint {
        /// The communications interface.
        interface: u8,
    },
    /// No interface of class 10 at alternate setting 0, with the number the union names, follows
    /// the communications interface.
    #[non_exhaustive]
    NoDataInterface {
        /// The data interface the union named.
        interface: u8,
    },
    /// A data interface that lacks a bulk `IN` endpoint, a bulk `OUT` endpoint, or both, numbered
    /// above 0 with packets of at least one byte.
    #[non_exhaustive]
    NoBulkEndpoint {
        /// The data interface.
        interface: u8,
    },
}

impl From<DescriptorError> for AbstractControlModelError {
    /// The configuration's own refusal, as [`AbstractControlModelError::Descriptor`].
    fn from(refusal: DescriptorError) -> AbstractControlModelError {
        AbstractControlModelError::Descriptor(refusal)
    }
}

/// One line in lower case with no closing period, naming the field a variant carries. A refused
/// configuration prints as its [`DescriptorError`] does.
impl core::fmt::Display for AbstractControlModelError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Descriptor(refusal) => refusal.fmt(f),
            Self::NoAbstractControlModel => {
                f.write_str("no abstract control model interface in the configuration")
            }
            Self::NoFunctionalDescriptor { interface } => write!(
                f,
                "communications interface {interface} lacks a header, abstract control management or union functional descriptor"
            ),
            Self::NoNotificationEndpoint { interface } => write!(
                f,
                "communications interface {interface} lacks an interrupt in endpoint"
            ),
            Self::NoDataInterface { interface } => {
                write!(f, "data interface {interface} does not follow its union")
            }
            Self::NoBulkEndpoint { interface } => write!(
                f,
                "data interface {interface} lacks a bulk in or a bulk out endpoint"
            ),
        }
    }
}

/// A refused configuration prints as its own refusal, so `source` is `None` for every variant
/// and the message is not printed twice.
impl core::error::Error for AbstractControlModelError {}

/// **A serial port on the abstract control model: its two interfaces and three endpoints.** Only
/// [`find_abstract_control_model`] builds one, so every value describes interfaces a device sent,
/// and a later release may add a field, so a pattern on it ends in `..`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct AbstractControlModel {
    /// The `bConfigurationValue` to select with `SET_CONFIGURATION`.
    pub configuration: u8,
    /// The communications interface's number, for the class requests.
    pub control_interface: u8,
    /// The communications interface's protocol, 0 to [`MAXIMUM_SERIAL_PROTOCOL`]: 0 for a plain
    /// serial port, 1 to 6 for a modem and its command set.
    pub protocol: u8,
    /// `bmCapabilities` of the abstract control management functional descriptor: the
    /// `CAPABILITY_` bits say which requests the device takes.
    pub capabilities: u8,
    /// The notification endpoint's number and direction (`0x81` for endpoint 1 `IN`), with the
    /// reserved bits 6:4 of `bEndpointAddress` cleared.
    pub notification_endpoint: u8,
    /// The notification endpoint's packet size in bytes (`wMaxPacketSize` bits 10:0), at least 1.
    pub notification_maximum_packet_bytes: u16,
    /// The notification endpoint's `bInterval`, as the device sent it.
    pub notification_interval: u8,
    /// The data interface's number, as the union names it.
    pub data_interface: u8,
    /// The bulk `IN` endpoint's number and direction, with the reserved bits cleared.
    pub bulk_in_endpoint: u8,
    /// The bulk `IN` endpoint's packet size in bytes, at least 1.
    pub bulk_in_maximum_packet_bytes: u16,
    /// The bulk `OUT` endpoint's number and direction, with the reserved bits cleared.
    pub bulk_out_endpoint: u8,
    /// The bulk `OUT` endpoint's packet size in bytes, at least 1.
    pub bulk_out_maximum_packet_bytes: u16,
}

/// Whether `interface` is a communications interface of the abstract control model, with a
/// serial protocol, at alternate setting 0.
fn is_serial_control(interface: &InterfaceDescriptor) -> bool {
    interface.alternate_setting == 0
        && interface.class == CLASS_COMMUNICATIONS
        && interface.subclass == SUBCLASS_ABSTRACT_CONTROL_MODEL
        && interface.protocol <= MAXIMUM_SERIAL_PROTOCOL
}

/// Whether `endpoint` can carry what it is for: a transfer of `transfer_type` in `direction`,
/// numbered above 0, with packets of at least one byte.
fn is_usable(
    endpoint: &EndpointDescriptor,
    transfer_type: TransferType,
    direction: Direction,
) -> bool {
    endpoint.transfer_type() == transfer_type
        && endpoint.direction() == direction
        && endpoint.number() != 0
        && endpoint.maximum_packet_bytes != 0
}

/// The communications interface the walk is inside, and what it has shown so far.
struct Control {
    interface: InterfaceDescriptor,
    header: bool,
    capabilities: Option<u8>,
    data_interface: Option<u8>,
    notification: Option<EndpointDescriptor>,
}

impl Control {
    /// Read one functional descriptor of the interface. The header must come first (CDC 1.2
    /// section 5.2.3), so a descriptor before it is not read, and a union names this interface
    /// as its controlling interface and at least one subordinate.
    fn read(&mut self, descriptor: &[u8]) {
        match *descriptor {
            [_, CLASS_SPECIFIC_INTERFACE_DESCRIPTOR_TYPE, HEADER, ..] if descriptor.len() >= 5 => {
                self.header = true;
            }
            [
                _,
                CLASS_SPECIFIC_INTERFACE_DESCRIPTOR_TYPE,
                ABSTRACT_CONTROL_MANAGEMENT,
                capabilities,
                ..,
            ] if self.header => {
                self.capabilities.get_or_insert(capabilities);
            }
            [
                _,
                CLASS_SPECIFIC_INTERFACE_DESCRIPTOR_TYPE,
                UNION,
                controlling,
                subordinate,
                ..,
            ] if self.header && controlling == self.interface.number => {
                self.data_interface.get_or_insert(subordinate);
            }
            _ => {}
        }
    }

    /// The interface's data interface to look for, or the refusal of an incomplete interface.
    fn finish(self) -> Result<Ready, AbstractControlModelError> {
        let interface = self.interface.number;
        let (Some(capabilities), Some(data_interface)) = (self.capabilities, self.data_interface)
        else {
            return Err(AbstractControlModelError::NoFunctionalDescriptor { interface });
        };
        let Some(notification) = self.notification else {
            return Err(AbstractControlModelError::NoNotificationEndpoint { interface });
        };
        Ok(Ready {
            control: self.interface,
            capabilities,
            data_interface,
            notification,
        })
    }
}

/// A complete communications interface, waiting for its data interface.
#[derive(Clone, Copy)]
struct Ready {
    control: InterfaceDescriptor,
    capabilities: u8,
    data_interface: u8,
    notification: EndpointDescriptor,
}

/// Where the walk is.
enum State {
    /// Outside any interface the match reads.
    Outside,
    /// Inside a communications interface.
    Control(Control),
    /// Past a complete communications interface, before its data interface.
    Waiting(Ready),
    /// Inside the data interface, with the bulk endpoints found so far.
    Data(
        Ready,
        Option<EndpointDescriptor>,
        Option<EndpointDescriptor>,
    ),
}

impl State {
    /// The state at the end of the interface the walk is inside, and that interface's refusal if
    /// it was incomplete.
    fn leave(self) -> (State, Option<AbstractControlModelError>) {
        match self {
            State::Control(control) => match control.finish() {
                Ok(ready) => (State::Waiting(ready), None),
                Err(refusal) => (State::Outside, Some(refusal)),
            },
            State::Data(ready, ..) => (
                State::Outside,
                Some(AbstractControlModelError::NoBulkEndpoint {
                    interface: ready.data_interface,
                }),
            ),
            other => (other, None),
        }
    }
}

/// **Find a serial port on the abstract control model in a configuration**: the first
/// communications interface of subclass 2 and a serial protocol at alternate setting 0 with its
/// header, abstract control management and union functional descriptors and an interrupt `IN`
/// endpoint, then the data interface its union names, at alternate setting 0, with a bulk `IN` and
/// a bulk `OUT` endpoint. Every endpoint is numbered above 0 with packets of at least one byte, and
/// the first of each kind is taken. An incomplete pair is passed over for a later one. Other
/// interfaces may stand between the two, but the data interface must come after the
/// communications interface, as every device seen sends them.
///
/// # Errors
///
/// [`AbstractControlModelError::Descriptor`] for what [`ConfigurationWalk`] refuses; else the
/// refusal of the last incomplete pair, or [`AbstractControlModelError::NoAbstractControlModel`].
///
/// # Examples
///
/// The layout of CDC 1.2 and PSTN 1.2, for a serial port that takes the line coding requests:
/// ```
/// use universal_serial_bus_host::communications_device::{
///     AbstractControlModelError, CAPABILITY_LINE_CODING, find_abstract_control_model,
/// };
/// # fn main() -> Result<(), AbstractControlModelError> {
/// let configuration = [
///     9, 2, 67, 0, 2, 1, 0, 0x80, 50, // configuration 1, 67 bytes, two interfaces
///     9, 4, 0, 0, 1, 2, 2, 0, 0, // interface 0: communications, abstract control model
///     5, 0x24, 0, 0x20, 1, // header, CDC 1.20
///     5, 0x24, 1, 0, 1, // call management, data on interface 1
///     4, 0x24, 2, 2, // abstract control management: line coding
///     5, 0x24, 6, 0, 1, // union: interface 0 controls interface 1
///     7, 5, 0x82, 3, 8, 0, 10, // endpoint 2 `IN`, interrupt, 8 bytes
///     9, 4, 1, 0, 2, 10, 0, 0, 0, // interface 1: data
///     7, 5, 0x81, 2, 64, 0, 0, 7, 5, 0x01, 2, 64, 0, 0, // endpoints 1 `IN` and `OUT`, bulk
/// ];
/// let serial = find_abstract_control_model(&configuration)?;
/// let interfaces = (serial.control_interface, serial.data_interface, serial.capabilities);
/// assert_eq!(interfaces, (0, 1, CAPABILITY_LINE_CODING));
/// assert_eq!((serial.notification_endpoint, serial.bulk_in_endpoint, serial.bulk_out_endpoint), (0x82, 0x81, 0x01));
/// # Ok(())
/// # }
/// ```
pub fn find_abstract_control_model(
    configuration: &[u8],
) -> Result<AbstractControlModel, AbstractControlModelError> {
    let walk = ConfigurationWalk::new(configuration)?;
    let header = walk.header();
    let mut state = State::Outside;
    let mut refusal = None;

    for descriptor in walk {
        match descriptor? {
            WalkedDescriptor::Interface(interface) => {
                let (left, incomplete) = state.leave();
                refusal = incomplete.or(refusal);
                state = match left {
                    _ if is_serial_control(&interface) => {
                        if let State::Waiting(ready) = left {
                            refusal = Some(AbstractControlModelError::NoDataInterface {
                                interface: ready.data_interface,
                            });
                        }
                        State::Control(Control {
                            interface,
                            header: false,
                            capabilities: None,
                            data_interface: None,
                            notification: None,
                        })
                    }
                    State::Waiting(ready)
                        if interface.class == CLASS_DATA
                            && interface.alternate_setting == 0
                            && interface.number == ready.data_interface =>
                    {
                        State::Data(ready, None, None)
                    }
                    other => other,
                };
            }
            WalkedDescriptor::Other(bytes) => {
                if let State::Control(control) = &mut state {
                    control.read(bytes);
                }
            }
            WalkedDescriptor::Endpoint {
                endpoint_descriptor: endpoint,
                ..
            } => match &mut state {
                State::Control(control)
                    if is_usable(&endpoint, TransferType::Interrupt, Direction::DeviceToHost) =>
                {
                    control.notification.get_or_insert(endpoint);
                }
                State::Data(ready, bulk_in, bulk_out) => {
                    if is_usable(&endpoint, TransferType::Bulk, Direction::DeviceToHost) {
                        bulk_in.get_or_insert(endpoint);
                    } else if is_usable(&endpoint, TransferType::Bulk, Direction::HostToDevice) {
                        bulk_out.get_or_insert(endpoint);
                    }
                    if let (Some(bulk_in), Some(bulk_out)) = (*bulk_in, *bulk_out) {
                        return Ok(serial_port(header.value, ready, bulk_in, bulk_out));
                    }
                }
                _ => {}
            },
        }
    }
    let (left, incomplete) = state.leave();
    if let State::Waiting(ready) = left {
        return Err(AbstractControlModelError::NoDataInterface {
            interface: ready.data_interface,
        });
    }
    Err(incomplete
        .or(refusal)
        .unwrap_or(AbstractControlModelError::NoAbstractControlModel))
}

/// The serial port of a complete pair.
fn serial_port(
    configuration: u8,
    ready: &Ready,
    bulk_in: EndpointDescriptor,
    bulk_out: EndpointDescriptor,
) -> AbstractControlModel {
    AbstractControlModel {
        configuration,
        control_interface: ready.control.number,
        protocol: ready.control.protocol,
        capabilities: ready.capabilities,
        notification_endpoint: ready.notification.number_and_direction,
        notification_maximum_packet_bytes: ready.notification.maximum_packet_bytes,
        notification_interval: ready.notification.interval,
        data_interface: ready.data_interface,
        bulk_in_endpoint: bulk_in.number_and_direction,
        bulk_in_maximum_packet_bytes: bulk_in.maximum_packet_bytes,
        bulk_out_endpoint: bulk_out.number_and_direction,
        bulk_out_maximum_packet_bytes: bulk_out.maximum_packet_bytes,
    }
}

/// A class request to the communications interface `interface`.
const fn class_request(
    direction: Direction,
    request: u8,
    value: u16,
    interface: u8,
    length: u16,
) -> SetupPacket {
    SetupPacket {
        request_type: RequestType::new(direction, RequestKind::Class, Recipient::Interface),
        request,
        value,
        index: interface as u16,
        length,
    }
}

/// **`SET_LINE_CODING`, on the communications interface `interface`** (PSTN 1.2 section 6.3):
/// its data stage is the seven bytes of [`LineCoding::to_le_bytes`]. The device takes it when
/// [`CAPABILITY_LINE_CODING`] is set.
///
/// # Examples
///
/// ```
/// use universal_serial_bus_host::communications_device::set_line_coding;
///
/// assert_eq!(set_line_coding(0).to_le_bytes(), [0x21, 0x20, 0, 0, 0, 0, 7, 0]);
/// ```
pub const fn set_line_coding(interface: u8) -> SetupPacket {
    class_request(
        Direction::HostToDevice,
        SET_LINE_CODING,
        0,
        interface,
        LINE_CODING_BYTES as u16,
    )
}

/// **`GET_LINE_CODING`, on the communications interface `interface`** (PSTN 1.2 section 6.3):
/// the device answers seven bytes, which [`LineCoding::parse`] reads.
///
/// # Examples
///
/// ```
/// use universal_serial_bus_host::communications_device::get_line_coding;
///
/// assert_eq!(get_line_coding(0).to_le_bytes(), [0xa1, 0x21, 0, 0, 0, 0, 7, 0]);
/// ```
pub const fn get_line_coding(interface: u8) -> SetupPacket {
    class_request(
        Direction::DeviceToHost,
        GET_LINE_CODING,
        0,
        interface,
        LINE_CODING_BYTES as u16,
    )
}

/// **The two lines the host drives**, which `SET_CONTROL_LINE_STATE` sets (PSTN 1.2 section 6.3,
/// `wValue`). Each field is `true` to raise its line. PSTN 1.2 defines these two bits and reserves
/// the rest of the word. [`ControlLines::default`] lowers both.
///
/// # Examples
///
/// ```
/// use universal_serial_bus_host::communications_device::ControlLines;
///
/// let open = ControlLines { data_terminal_ready: true, request_to_send: true };
/// assert_eq!(open.to_bits(), 3);
/// assert_eq!(ControlLines::default().to_bits(), 0);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct ControlLines {
    /// The data terminal ready (DTR) line, bit 0, which tells the device a terminal is present.
    #[doc(alias = "DTR")]
    pub data_terminal_ready: bool,
    /// The request to send (RTS) line, bit 1, which activates the carrier.
    #[doc(alias = "RTS")]
    pub request_to_send: bool,
}

impl ControlLines {
    /// The `wValue` of `SET_CONTROL_LINE_STATE`: data terminal ready in bit 0, request to send
    /// in bit 1, and the reserved bits zero.
    ///
    /// # Examples
    ///
    /// ```
    /// use universal_serial_bus_host::communications_device::ControlLines;
    ///
    /// let carrier = ControlLines { data_terminal_ready: false, request_to_send: true };
    /// assert_eq!(carrier.to_bits(), 2);
    /// ```
    pub const fn to_bits(self) -> u16 {
        (self.data_terminal_ready as u16) | ((self.request_to_send as u16) << 1)
    }
}

/// **`SET_CONTROL_LINE_STATE`, on the communications interface `interface`** (PSTN 1.2 section
/// 6.3): raises or lowers the two lines [`ControlLines`] names.
///
/// # Examples
///
/// A terminal opening the port raises both:
/// ```
/// use universal_serial_bus_host::communications_device::{ControlLines, set_control_line_state};
///
/// let open = ControlLines { data_terminal_ready: true, request_to_send: true };
/// assert_eq!(set_control_line_state(0, open).to_le_bytes(), [0x21, 0x22, 3, 0, 0, 0, 0, 0]);
/// ```
#[doc(alias = "DTR")]
#[doc(alias = "RTS")]
pub const fn set_control_line_state(interface: u8, lines: ControlLines) -> SetupPacket {
    let value = lines.to_bits();
    class_request(
        Direction::HostToDevice,
        SET_CONTROL_LINE_STATE,
        value,
        interface,
        0,
    )
}

/// **`SEND_BREAK`, on the communications interface `interface`** (PSTN 1.2 section 6.3): a break
/// for `milliseconds`. [`BREAK_UNTIL_STOPPED`] holds it until the next `SEND_BREAK`, and 0 ends a
/// break in progress. The device takes it when [`CAPABILITY_SEND_BREAK`] is set.
///
/// # Examples
///
/// ```
/// use universal_serial_bus_host::communications_device::send_break;
///
/// assert_eq!(send_break(0, 250).to_le_bytes(), [0x21, 0x23, 250, 0, 0, 0, 0, 0]);
/// ```
pub const fn send_break(interface: u8, milliseconds: u16) -> SetupPacket {
    class_request(
        Direction::HostToDevice,
        SEND_BREAK,
        milliseconds,
        interface,
        0,
    )
}

/// **The stop bits of a line coding** (`bCharFormat`, PSTN 1.2 section 6.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StopBits {
    /// One stop bit, code 0.
    One,
    /// One and a half stop bits, code 1.
    OneAndAHalf,
    /// Two stop bits, code 2.
    Two,
}

/// **The parity of a line coding** (`bParityType`, PSTN 1.2 section 6.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Parity {
    /// No parity bit, code 0.
    None,
    /// Odd parity, code 1.
    Odd,
    /// Even parity, code 2.
    Even,
    /// A parity bit always 1, code 3.
    Mark,
    /// A parity bit always 0, code 4.
    Space,
}

/// **Why seven bytes are not a line coding.** Each names the byte that broke the rule.
///
/// A later release may add a refusal, so a `match` on it ends in a wildcard arm.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum LineCodingError {
    /// Not seven bytes.
    #[non_exhaustive]
    WrongLength {
        /// How many bytes there were.
        received_bytes: usize,
    },
    /// `bCharFormat` above 2.
    #[non_exhaustive]
    UndefinedStopBits {
        /// The code.
        code: u8,
    },
    /// `bParityType` above 4.
    #[non_exhaustive]
    UndefinedParity {
        /// The code.
        code: u8,
    },
    /// `bDataBits` other than 5, 6, 7, 8 or 16.
    #[non_exhaustive]
    UndefinedDataBits {
        /// The count.
        data_bits: u8,
    },
}

/// One line in lower case with no closing period, naming the value that broke the rule.
impl core::fmt::Display for LineCodingError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::WrongLength { received_bytes } => {
                write!(f, "a line coding of {received_bytes} bytes, not 7")
            }
            Self::UndefinedStopBits { code } => write!(f, "undefined stop bits code {code}"),
            Self::UndefinedParity { code } => write!(f, "undefined parity code {code}"),
            Self::UndefinedDataBits { data_bits } => {
                write!(f, "undefined data bits {data_bits}")
            }
        }
    }
}

impl core::error::Error for LineCodingError {}

/// **A line coding** (PSTN 1.2 section 6.3): the rate, stop bits, parity and data bits of the
/// serial line. Only [`LineCoding::new`] and [`LineCoding::parse`] build one, so every
/// value has a data bit count the specification defines.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LineCoding {
    /// `dwDTERate`.
    bits_per_second: u32,
    /// `bCharFormat`.
    stop_bits: StopBits,
    /// `bParityType`.
    parity: Parity,
    /// `bDataBits`: 5, 6, 7, 8 or 16.
    data_bits: u8,
}

impl LineCoding {
    /// Build a line coding.
    ///
    /// # Errors
    ///
    /// [`LineCodingError::UndefinedDataBits`] unless `data_bits` is 5, 6, 7, 8 or 16.
    ///
    /// # Examples
    ///
    /// The common 115200 bits per second, eight data bits, no parity and one stop bit:
    /// ```
    /// use universal_serial_bus_host::communications_device::{LineCoding, Parity, StopBits};
    ///
    /// let coding = LineCoding::new(115_200, StopBits::One, Parity::None, 8).unwrap();
    /// assert_eq!(coding.to_le_bytes(), [0x00, 0xc2, 0x01, 0x00, 0, 0, 8]);
    /// ```
    pub fn new(
        bits_per_second: u32,
        stop_bits: StopBits,
        parity: Parity,
        data_bits: u8,
    ) -> Result<LineCoding, LineCodingError> {
        match data_bits {
            5..=8 | 16 => Ok(LineCoding {
                bits_per_second,
                stop_bits,
                parity,
                data_bits,
            }),
            _ => Err(LineCodingError::UndefinedDataBits { data_bits }),
        }
    }

    /// Read the seven bytes of a `GET_LINE_CODING` reply.
    ///
    /// # Errors
    ///
    /// A [`LineCodingError`] for a length other than 7, or a code the specification leaves
    /// undefined.
    ///
    /// # Examples
    ///
    /// ```
    /// use universal_serial_bus_host::communications_device::{LineCoding, LineCodingError, Parity};
    ///
    /// # fn main() -> Result<(), LineCodingError> {
    /// let coding = LineCoding::parse(&[0x80, 0x25, 0, 0, 0, 2, 7])?;
    /// let read = (coding.bits_per_second(), coding.parity(), coding.data_bits());
    /// assert_eq!(read, (9600, Parity::Even, 7));
    /// # Ok(())
    /// # }
    /// ```
    pub fn parse(bytes: &[u8]) -> Result<LineCoding, LineCodingError> {
        let &[rate_0, rate_1, rate_2, rate_3, stop_bits, parity, data_bits] = bytes else {
            return Err(LineCodingError::WrongLength {
                received_bytes: bytes.len(),
            });
        };
        let stop_bits = match stop_bits {
            0 => StopBits::One,
            1 => StopBits::OneAndAHalf,
            2 => StopBits::Two,
            code => return Err(LineCodingError::UndefinedStopBits { code }),
        };
        let parity = match parity {
            0 => Parity::None,
            1 => Parity::Odd,
            2 => Parity::Even,
            3 => Parity::Mark,
            4 => Parity::Space,
            code => return Err(LineCodingError::UndefinedParity { code }),
        };
        let bits_per_second = u32::from_le_bytes([rate_0, rate_1, rate_2, rate_3]);
        LineCoding::new(bits_per_second, stop_bits, parity, data_bits)
    }

    /// The seven bytes of a `SET_LINE_CODING` data stage.
    pub fn to_le_bytes(&self) -> [u8; LINE_CODING_BYTES] {
        let [rate_0, rate_1, rate_2, rate_3] = self.bits_per_second.to_le_bytes();
        let stop_bits = match self.stop_bits {
            StopBits::One => 0,
            StopBits::OneAndAHalf => 1,
            StopBits::Two => 2,
        };
        let parity = match self.parity {
            Parity::None => 0,
            Parity::Odd => 1,
            Parity::Even => 2,
            Parity::Mark => 3,
            Parity::Space => 4,
        };
        [
            rate_0,
            rate_1,
            rate_2,
            rate_3,
            stop_bits,
            parity,
            self.data_bits,
        ]
    }

    /// `dwDTERate`, the rate of the line in bits per second.
    #[doc(alias = "dwDTERate")]
    pub fn bits_per_second(&self) -> u32 {
        self.bits_per_second
    }

    /// `bCharFormat`.
    pub fn stop_bits(&self) -> StopBits {
        self.stop_bits
    }

    /// `bParityType`.
    pub fn parity(&self) -> Parity {
        self.parity
    }

    /// `bDataBits`: 5, 6, 7, 8 or 16.
    pub fn data_bits(&self) -> u8 {
        self.data_bits
    }
}

/// **Why a notification is not a `SERIAL_STATE`.** Each names the field that broke the rule.
///
/// A later release may add a refusal, so a `match` on it ends in a wildcard arm.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum SerialStateError {
    /// Not ten bytes.
    #[non_exhaustive]
    WrongLength {
        /// How many bytes there were.
        received_bytes: usize,
    },
    /// A header other than a class notification from an interface, with `bNotification` 0x20,
    /// `wValue` 0 and `wLength` 2. Another notification (`NETWORK_CONNECTION`,
    /// `RESPONSE_AVAILABLE`) is not refused as broken: it is not this one.
    NotSerialState,
    /// A bit of the state above bit 6 is set, where PSTN 1.2 section 6.5 reserves them.
    #[non_exhaustive]
    ReservedBits {
        /// The state as sent.
        state: u16,
    },
}

/// One line in lower case with no closing period, naming the value that broke the rule.
impl core::fmt::Display for SerialStateError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::WrongLength { received_bytes } => {
                write!(
                    f,
                    "a serial state notification of {received_bytes} bytes, not 10"
                )
            }
            Self::NotSerialState => f.write_str("not a serial state notification"),
            Self::ReservedBits { state } => {
                write!(f, "serial state {state:#06x} sets a reserved bit")
            }
        }
    }
}

impl core::error::Error for SerialStateError {}

/// The bits of the state PSTN 1.2 section 6.5 defines: 0 to 6.
const SERIAL_STATE_DEFINED_BITS: u16 = 0x7f;

/// **The state of the serial line**, from a `SERIAL_STATE` notification (PSTN 1.2 section 6.5).
/// The two carrier bits are levels; the other five report an event since the last notification.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SerialState {
    /// The interface the notification named in `wIndex`.
    interface: u16,
    /// `UART State Bitmap`, bits 0 to 6.
    state: u16,
}

impl SerialState {
    /// Read the ten bytes of a notification from the interrupt `IN` endpoint.
    ///
    /// # Errors
    ///
    /// A [`SerialStateError`] for a length other than 10, another notification, or a reserved
    /// bit set.
    ///
    /// # Examples
    ///
    /// A device on interface 0 reporting its receive carrier and its transmission carrier:
    /// ```
    /// use universal_serial_bus_host::communications_device::{SerialState, SerialStateError};
    ///
    /// # fn main() -> Result<(), SerialStateError> {
    /// let state = SerialState::parse(&[0xa1, 0x20, 0, 0, 0, 0, 2, 0, 0x03, 0])?;
    /// assert!(state.has_receive_carrier() && state.has_transmit_carrier());
    /// assert!(!state.has_overrun());
    /// # Ok(())
    /// # }
    /// ```
    pub fn parse(bytes: &[u8]) -> Result<SerialState, SerialStateError> {
        let &[
            request_type,
            notification,
            0,
            0,
            index_0,
            index_1,
            2,
            0,
            state_0,
            state_1,
        ] = bytes
        else {
            return Err(match bytes.len() {
                SERIAL_STATE_NOTIFICATION_BYTES => SerialStateError::NotSerialState,
                received_bytes => SerialStateError::WrongLength { received_bytes },
            });
        };
        let class_from_interface = RequestType::new(
            Direction::DeviceToHost,
            RequestKind::Class,
            Recipient::Interface,
        );
        if request_type != class_from_interface.get() || notification != SERIAL_STATE {
            return Err(SerialStateError::NotSerialState);
        }
        let state = u16::from_le_bytes([state_0, state_1]);
        if state & !SERIAL_STATE_DEFINED_BITS != 0 {
            return Err(SerialStateError::ReservedBits { state });
        }
        Ok(SerialState {
            interface: u16::from_le_bytes([index_0, index_1]),
            state,
        })
    }

    /// The interface the notification came from, as `wIndex` names it.
    pub fn interface(&self) -> u16 {
        self.interface
    }

    /// `bRxCarrier`, bit 0: the receive carrier, data carrier detect (DCD) on a serial port.
    #[doc(alias = "DCD")]
    pub fn has_receive_carrier(&self) -> bool {
        self.state & 0x1 != 0
    }

    /// `bTxCarrier`, bit 1: the transmission carrier, data set ready (DSR) on a serial port.
    #[doc(alias = "DSR")]
    pub fn has_transmit_carrier(&self) -> bool {
        self.state & 0x2 != 0
    }

    /// `bBreak`, bit 2: the device saw a break.
    pub fn has_break(&self) -> bool {
        self.state & 0x4 != 0
    }

    /// `bRingSignal`, bit 3: the device saw a ring.
    pub fn has_ring_signal(&self) -> bool {
        self.state & 0x8 != 0
    }

    /// `bFraming`, bit 4: a framing error.
    pub fn has_framing_error(&self) -> bool {
        self.state & 0x10 != 0
    }

    /// `bParity`, bit 5: a parity error.
    pub fn has_parity_error(&self) -> bool {
        self.state & 0x20 != 0
    }

    /// `bOverRun`, bit 6: received data was lost because the device could not pass it on.
    pub fn has_overrun(&self) -> bool {
        self.state & 0x40 != 0
    }
}

/// How many bytes a notification's header holds: the eight bytes laid out as a setup packet's
/// (CDC 1.2 section 6.3), whose last two, `wLength`, count the data after it.
const NOTIFICATION_HEADER_BYTES: usize = 8;

/// **A `SERIAL_STATE` put back together from the packets that carry it.** An interrupt `IN`
/// endpoint narrower than ten bytes delivers the notification in pieces, eight bytes and then two
/// on an endpoint of eight, and [`SerialState::parse`] reads only the whole of it.
/// [`find_abstract_control_model`] accepts such an endpoint, so a caller feeds this reassembler
/// each packet the endpoint delivers, in order, and it answers the state once the last piece
/// arrives.
///
/// It reads the notification's length from `wLength` in the header, as Linux's `acm_ctrl_irq`
/// does, so another notification (`NETWORK_CONNECTION`, `RESPONSE_AVAILABLE`) is passed over
/// whole however many packets it takes. After any answer but `Ok(None)` it starts on a new
/// notification.
///
/// # Examples
///
/// The notification of [`SerialState::parse`]'s example, on an endpoint of eight bytes:
/// ```
/// use universal_serial_bus_host::communications_device::{
///     SerialStateError, SerialStateReassembler,
/// };
///
/// # fn main() -> Result<(), SerialStateError> {
/// let mut reassembler = SerialStateReassembler::new();
/// assert_eq!(reassembler.push_packet(&[0xa1, 0x20, 0, 0, 0, 0, 2, 0])?, None);
/// let Some(state) = reassembler.push_packet(&[0x03, 0])? else {
///     unreachable!("the tenth byte completes the notification");
/// };
/// assert!(state.has_receive_carrier() && state.has_transmit_carrier());
/// # Ok(())
/// # }
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SerialStateReassembler {
    /// The first ten bytes of the notification in progress.
    bytes: [u8; SERIAL_STATE_NOTIFICATION_BYTES],
    /// How many bytes of it have arrived. Past ten only for a longer notification, whose bytes
    /// past the tenth are counted and not kept.
    received_bytes: usize,
}

impl SerialStateReassembler {
    /// A reassembler waiting for the first packet of a notification.
    pub const fn new() -> SerialStateReassembler {
        SerialStateReassembler {
            bytes: [0; SERIAL_STATE_NOTIFICATION_BYTES],
            received_bytes: 0,
        }
    }

    /// Take the next packet the notification endpoint delivered. `Ok(None)` while the
    /// notification is incomplete, and the state once its last byte arrives.
    ///
    /// # Errors
    ///
    /// - [`SerialStateError::WrongLength`] when a packet runs past the end the header's `wLength`
    ///   sets, or when a zero-length packet ends the transfer before that end. `received_bytes`
    ///   counts the notification's bytes, this packet's included.
    /// - [`SerialStateError::NotSerialState`] for a whole notification of another kind, or a
    ///   `SERIAL_STATE` header whose `wLength` is not 2.
    /// - [`SerialStateError::ReservedBits`] as [`SerialState::parse`] answers it.
    pub fn push_packet(&mut self, packet: &[u8]) -> Result<Option<SerialState>, SerialStateError> {
        let received_bytes = self.received_bytes.saturating_add(packet.len());
        if packet.is_empty() {
            *self = SerialStateReassembler::new();
            return match received_bytes {
                0 => Ok(None),
                received_bytes => Err(SerialStateError::WrongLength { received_bytes }),
            };
        }
        for (slot, &byte) in self.bytes.iter_mut().skip(self.received_bytes).zip(packet) {
            *slot = byte;
        }
        if received_bytes < NOTIFICATION_HEADER_BYTES {
            self.received_bytes = received_bytes;
            return Ok(None);
        }
        let notification_bytes = NOTIFICATION_HEADER_BYTES
            + usize::from(u16::from_le_bytes([self.bytes[6], self.bytes[7]]));
        if received_bytes < notification_bytes {
            self.received_bytes = received_bytes;
            return Ok(None);
        }
        let bytes = self.bytes;
        *self = SerialStateReassembler::new();
        if received_bytes > notification_bytes {
            return Err(SerialStateError::WrongLength { received_bytes });
        }
        if notification_bytes != SERIAL_STATE_NOTIFICATION_BYTES {
            return Err(SerialStateError::NotSerialState);
        }
        SerialState::parse(&bytes).map(Some)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use AbstractControlModelError::*;

    /// The layout of CDC 1.2 and PSTN 1.2 for a serial port: a communications interface with
    /// its four functional descriptors and notification endpoint, then the data interface with
    /// its two bulk endpoints.
    const SERIAL_PORT: [u8; 67] = [
        9, 2, 67, 0, 2, 1, 0, 0x80, 50, // configuration 1
        9, 4, 0, 0, 1, 2, 2, 1,
        0, // interface 0: communications, abstract control model, V.250
        5, 0x24, 0, 0x20, 1, // header, CDC 1.20
        5, 0x24, 1, 0, 1, // call management, data on interface 1
        4, 0x24, 2, 6, // abstract control management: line coding and break
        5, 0x24, 6, 0, 1, // union: interface 0 controls interface 1
        7, 5, 0x83, 3, 10, 0, 32, // endpoint 3 `IN`, interrupt, 10 bytes
        9, 4, 1, 0, 2, 10, 0, 0, 0, // interface 1: data
        7, 5, 0x02, 2, 0, 2, 0, // endpoint 2 `OUT`, bulk, 512 bytes
        7, 5, 0x81, 2, 0, 2, 0, // endpoint 1 `IN`, bulk, 512 bytes
    ];

    /// QEMU's `usb-net` at full speed, its configuration 2 as a Linux guest read it: RNDIS, a
    /// communications interface of subclass 2 and the vendor protocol 0xff, with the functional
    /// descriptors of a serial port.
    const NETWORK_RNDIS: [u8; 67] = [
        0x09, 0x02, 0x43, 0x00, 0x02, 0x02, 0x09, 0xc0, 0x32, //
        0x09, 0x04, 0x00, 0x00, 0x01, 0x02, 0x02, 0xff, 0x06, //
        0x05, 0x24, 0x00, 0x10, 0x01, //
        0x05, 0x24, 0x01, 0x00, 0x01, //
        0x04, 0x24, 0x02, 0x00, //
        0x05, 0x24, 0x06, 0x00, 0x01, //
        0x07, 0x05, 0x81, 0x03, 0x10, 0x00, 0x20, //
        0x09, 0x04, 0x01, 0x00, 0x02, 0x0a, 0x00, 0x00, 0x04, //
        0x07, 0x05, 0x82, 0x02, 0x40, 0x00, 0x00, //
        0x07, 0x05, 0x02, 0x02, 0x40, 0x00, 0x00,
    ];

    /// QEMU's `usb-net`, its configuration 1: the Ethernet control model (subclass 6).
    const NETWORK_ETHERNET: [u8; 80] = [
        0x09, 0x02, 0x50, 0x00, 0x02, 0x01, 0x07, 0xc0, 0x32, //
        0x09, 0x04, 0x00, 0x00, 0x01, 0x02, 0x06, 0x00, 0x05, //
        0x05, 0x24, 0x00, 0x10, 0x01, //
        0x05, 0x24, 0x06, 0x00, 0x01, //
        0x0d, 0x24, 0x0f, 0x03, 0x00, 0x00, 0x00, 0x00, 0xea, 0x05, 0x00, 0x00, 0x00, //
        0x07, 0x05, 0x81, 0x03, 0x10, 0x00, 0x20, //
        0x09, 0x04, 0x01, 0x00, 0x00, 0x0a, 0x00, 0x00, 0x00, //
        0x09, 0x04, 0x01, 0x01, 0x02, 0x0a, 0x00, 0x00, 0x04, //
        0x07, 0x05, 0x82, 0x02, 0x40, 0x00, 0x00, //
        0x07, 0x05, 0x02, 0x02, 0x40, 0x00, 0x00,
    ];

    /// QEMU's `usb-serial`, a Future Technology Devices International (FTDI) converter of the
    /// vendor class (`ff/ff/ff`).
    const VENDOR_SERIAL: [u8; 32] = [
        0x09, 0x02, 0x20, 0x00, 0x01, 0x01, 0x00, 0xa0, 0x32, //
        0x09, 0x04, 0x00, 0x00, 0x02, 0xff, 0xff, 0xff, 0x00, //
        0x07, 0x05, 0x81, 0x02, 0x40, 0x00, 0x00, //
        0x07, 0x05, 0x02, 0x02, 0x40, 0x00, 0x00,
    ];

    #[test]
    fn the_specification_layout_is_a_serial_port() {
        let serial = find_abstract_control_model(&SERIAL_PORT).unwrap();
        assert_eq!(
            serial,
            AbstractControlModel {
                configuration: 1,
                control_interface: 0,
                protocol: 1,
                capabilities: CAPABILITY_LINE_CODING | CAPABILITY_SEND_BREAK,
                notification_endpoint: 0x83,
                notification_maximum_packet_bytes: 10,
                notification_interval: 32,
                data_interface: 1,
                bulk_in_endpoint: 0x81,
                bulk_in_maximum_packet_bytes: 512,
                bulk_out_endpoint: 0x02,
                bulk_out_maximum_packet_bytes: 512,
            }
        );
    }

    #[test]
    fn the_captured_network_devices_and_vendor_serial_port_are_refused() {
        for configuration in [&NETWORK_RNDIS[..], &NETWORK_ETHERNET, &VENDOR_SERIAL] {
            assert_eq!(
                find_abstract_control_model(configuration),
                Err(NoAbstractControlModel)
            );
        }
    }

    #[test]
    fn the_rndis_layout_with_no_protocol_is_a_serial_port() {
        let mut configuration = NETWORK_RNDIS;
        configuration[16] = 0;
        let serial = find_abstract_control_model(&configuration).unwrap();
        assert_eq!(
            (serial.configuration, serial.protocol, serial.capabilities),
            (2, 0, 0)
        );
        assert_eq!(
            (
                serial.notification_endpoint,
                serial.notification_maximum_packet_bytes,
                serial.notification_interval
            ),
            (0x81, 16, 32)
        );
        assert_eq!(
            (serial.bulk_in_endpoint, serial.bulk_out_endpoint),
            (0x82, 0x02)
        );
        assert_eq!(
            (
                serial.bulk_in_maximum_packet_bytes,
                serial.bulk_out_maximum_packet_bytes
            ),
            (64, 64)
        );
    }

    #[test]
    fn only_the_serial_protocols_are_matched() {
        for protocol in 0..=255u8 {
            let mut configuration = SERIAL_PORT;
            configuration[16] = protocol;
            assert_eq!(
                find_abstract_control_model(&configuration).is_ok(),
                protocol <= MAXIMUM_SERIAL_PROTOCOL,
                "protocol {protocol}"
            );
        }
    }

    /// `SERIAL_PORT` with the descriptor at `offset`, of `length` bytes, removed.
    fn without(offset: usize, length: usize) -> ([u8; 67], usize) {
        let mut configuration = SERIAL_PORT;
        configuration.copy_within(offset + length.., offset);
        let total = 67 - length;
        configuration[2] = total as u8;
        (configuration, total)
    }

    #[test]
    fn each_functional_descriptor_is_required() {
        // The header, the abstract control management and the union; call management is not read.
        for (offset, length) in [(18, 5), (28, 4), (32, 5)] {
            let (configuration, total) = without(offset, length);
            assert_eq!(
                find_abstract_control_model(&configuration[..total]),
                Err(NoFunctionalDescriptor { interface: 0 }),
                "without the descriptor at {offset}"
            );
        }
        let (configuration, total) = without(23, 5);
        assert!(find_abstract_control_model(&configuration[..total]).is_ok());
    }

    #[test]
    fn the_union_must_name_its_own_interface_after_the_header() {
        let mut configuration = SERIAL_PORT;
        configuration[35] = 2;
        assert_eq!(
            find_abstract_control_model(&configuration),
            Err(NoFunctionalDescriptor { interface: 0 })
        );
        // The union before the header.
        let mut configuration = SERIAL_PORT;
        configuration[18..23].copy_from_slice(&[5, 0x24, 6, 0, 1]);
        configuration[32..37].copy_from_slice(&[5, 0x24, 0, 0x20, 1]);
        assert_eq!(
            find_abstract_control_model(&configuration),
            Err(NoFunctionalDescriptor { interface: 0 })
        );
    }

    #[test]
    fn a_short_header_or_a_management_descriptor_before_the_header_is_not_read() {
        // A header of three bytes, without its `bcdCDC`.
        let (mut configuration, total) = without(21, 2);
        configuration[18] = 3;
        assert_eq!(
            find_abstract_control_model(&configuration[..total]),
            Err(NoFunctionalDescriptor { interface: 0 })
        );
        // The abstract control management first, then the header and call management.
        let mut configuration = SERIAL_PORT;
        configuration[18..22].copy_from_slice(&[4, 0x24, 2, 6]);
        configuration[22..27].copy_from_slice(&[5, 0x24, 0, 0x20, 1]);
        configuration[27..32].copy_from_slice(&[5, 0x24, 1, 0, 1]);
        assert_eq!(
            find_abstract_control_model(&configuration),
            Err(NoFunctionalDescriptor { interface: 0 })
        );
    }

    #[test]
    fn the_notification_endpoint_is_required() {
        let (configuration, total) = without(37, 7);
        assert_eq!(
            find_abstract_control_model(&configuration[..total]),
            Err(NoNotificationEndpoint { interface: 0 })
        );
        // An interrupt `OUT` endpoint is not one.
        let mut configuration = SERIAL_PORT;
        configuration[39] = 0x03;
        assert_eq!(
            find_abstract_control_model(&configuration),
            Err(NoNotificationEndpoint { interface: 0 })
        );
    }

    #[test]
    fn the_data_interface_must_follow_with_the_number_the_union_names() {
        let mut configuration = SERIAL_PORT;
        configuration[2] = 44;
        assert_eq!(
            find_abstract_control_model(&configuration[..44]),
            Err(NoDataInterface { interface: 1 })
        );
        let mut configuration = SERIAL_PORT;
        configuration[46] = 2;
        assert_eq!(
            find_abstract_control_model(&configuration),
            Err(NoDataInterface { interface: 1 })
        );
        let mut configuration = SERIAL_PORT;
        configuration[49] = 0xff;
        assert_eq!(
            find_abstract_control_model(&configuration),
            Err(NoDataInterface { interface: 1 })
        );
    }

    #[test]
    fn the_data_interface_needs_both_bulk_endpoints() {
        let mut configuration = SERIAL_PORT;
        configuration[2] = 60;
        assert_eq!(
            find_abstract_control_model(&configuration[..60]),
            Err(NoBulkEndpoint { interface: 1 })
        );
        // Two `OUT` endpoints are not a pair.
        let mut configuration = SERIAL_PORT;
        configuration[62] = 0x01;
        assert_eq!(
            find_abstract_control_model(&configuration),
            Err(NoBulkEndpoint { interface: 1 })
        );
    }

    #[test]
    fn an_incomplete_pair_is_passed_over_for_a_later_one() {
        // A first communications interface with no union, then the whole serial port renumbered.
        let mut configuration = [0u8; 67 + 9 + 5 + 4 + 7];
        let first: [u8; 25] = [
            9, 4, 2, 0, 1, 2, 2, 0, 0, //
            5, 0x24, 0, 0x20, 1, //
            4, 0x24, 2, 2, //
            7, 5, 0x84, 3, 8, 0, 16,
        ];
        configuration[..9].copy_from_slice(&SERIAL_PORT[..9]);
        configuration[2] = configuration.len() as u8;
        configuration[4] = 3;
        configuration[9..34].copy_from_slice(&first);
        configuration[34..].copy_from_slice(&SERIAL_PORT[9..]);
        let serial = find_abstract_control_model(&configuration).unwrap();
        assert_eq!((serial.control_interface, serial.data_interface), (0, 1));
    }

    #[test]
    fn a_truncated_configuration_is_refused_by_the_walk() {
        assert!(matches!(
            find_abstract_control_model(&SERIAL_PORT[..40]),
            Err(Descriptor(_))
        ));
    }

    #[test]
    fn the_class_requests_are_laid_out_as_section_six_three_says() {
        assert_eq!(
            set_line_coding(2).to_le_bytes(),
            [0x21, 0x20, 0, 0, 2, 0, 7, 0]
        );
        assert_eq!(
            get_line_coding(2).to_le_bytes(),
            [0xa1, 0x21, 0, 0, 2, 0, 7, 0]
        );
        let lines = |data_terminal_ready, request_to_send| ControlLines {
            data_terminal_ready,
            request_to_send,
        };
        assert_eq!(
            set_control_line_state(0, lines(true, false)).to_le_bytes(),
            [0x21, 0x22, 1, 0, 0, 0, 0, 0]
        );
        assert_eq!(
            set_control_line_state(0, lines(false, true)).to_le_bytes(),
            [0x21, 0x22, 2, 0, 0, 0, 0, 0]
        );
        assert_eq!(
            set_control_line_state(0, lines(false, false)).to_le_bytes(),
            [0x21, 0x22, 0, 0, 0, 0, 0, 0]
        );
        assert_eq!(
            set_control_line_state(4, lines(true, true)).to_le_bytes(),
            [0x21, 0x22, 3, 0, 4, 0, 0, 0]
        );
        assert_eq!(ControlLines::default(), lines(false, false));
        assert_eq!(
            send_break(1, BREAK_UNTIL_STOPPED).to_le_bytes(),
            [0x21, 0x23, 0xff, 0xff, 1, 0, 0, 0]
        );
    }

    #[test]
    fn the_line_coding_reads_every_defined_code_and_round_trips() {
        let stop_bits = [StopBits::One, StopBits::OneAndAHalf, StopBits::Two];
        let parities = [
            Parity::None,
            Parity::Odd,
            Parity::Even,
            Parity::Mark,
            Parity::Space,
        ];
        for (stop_code, stop) in stop_bits.into_iter().enumerate() {
            for (parity_code, parity) in parities.into_iter().enumerate() {
                for data_bits in [5, 6, 7, 8, 16] {
                    let bytes = [
                        0x00,
                        0x96,
                        0x00,
                        0x00,
                        stop_code as u8,
                        parity_code as u8,
                        data_bits,
                    ];
                    let coding = LineCoding::parse(&bytes).unwrap();
                    assert_eq!(coding.bits_per_second(), 38_400);
                    assert_eq!((coding.stop_bits(), coding.parity()), (stop, parity));
                    assert_eq!(coding.data_bits(), data_bits);
                    assert_eq!(coding.to_le_bytes(), bytes);
                }
            }
        }
    }

    #[test]
    fn the_line_coding_refuses_what_section_six_three_leaves_undefined() {
        use LineCodingError::*;
        assert_eq!(
            LineCoding::parse(&[0; 6]),
            Err(WrongLength { received_bytes: 6 })
        );
        assert_eq!(
            LineCoding::parse(&[0; 8]),
            Err(WrongLength { received_bytes: 8 })
        );
        assert_eq!(
            LineCoding::parse(&[0, 0, 0, 0, 3, 0, 8]),
            Err(UndefinedStopBits { code: 3 })
        );
        assert_eq!(
            LineCoding::parse(&[0, 0, 0, 0, 0, 5, 8]),
            Err(UndefinedParity { code: 5 })
        );
        for data_bits in [0, 4, 9, 15, 17, 255] {
            assert_eq!(
                LineCoding::parse(&[0, 0, 0, 0, 0, 0, data_bits]),
                Err(UndefinedDataBits { data_bits })
            );
            assert_eq!(
                LineCoding::new(9600, StopBits::One, Parity::None, data_bits),
                Err(UndefinedDataBits { data_bits })
            );
        }
    }

    #[test]
    fn the_serial_state_reads_each_bit() {
        let readers: [fn(&SerialState) -> bool; 7] = [
            SerialState::has_receive_carrier,
            SerialState::has_transmit_carrier,
            SerialState::has_break,
            SerialState::has_ring_signal,
            SerialState::has_framing_error,
            SerialState::has_parity_error,
            SerialState::has_overrun,
        ];
        for bit in 0..7 {
            let notification = [0xa1, 0x20, 0, 0, 3, 0, 2, 0, 1 << bit, 0];
            let state = SerialState::parse(&notification).unwrap();
            assert_eq!(state.interface(), 3);
            for (other, read) in readers.iter().enumerate() {
                assert_eq!(read(&state), other == bit, "bit {bit}, reader {other}");
            }
        }
    }

    #[test]
    fn the_serial_state_refuses_other_notifications_and_reserved_bits() {
        use SerialStateError::*;
        let good = [0xa1, 0x20, 0, 0, 0, 0, 2, 0, 0, 0];
        assert!(SerialState::parse(&good).is_ok());
        assert_eq!(
            SerialState::parse(&good[..9]),
            Err(WrongLength { received_bytes: 9 })
        );
        // Each header byte changed: request type, notification, value, length.
        for (index, value) in [(0, 0x21), (1, 0x01), (2, 1), (3, 1), (6, 3), (7, 1)] {
            let mut notification = good;
            notification[index] = value;
            assert_eq!(
                SerialState::parse(&notification),
                Err(NotSerialState),
                "byte {index}"
            );
        }
        let mut notification = good;
        notification[8] = 0x80;
        assert_eq!(
            SerialState::parse(&notification),
            Err(ReservedBits { state: 0x80 })
        );
        notification[8] = 0;
        notification[9] = 1;
        assert_eq!(
            SerialState::parse(&notification),
            Err(ReservedBits { state: 0x100 })
        );
    }

    /// Every packet of a notification fed in order, `packet_bytes` at a time.
    fn reassemble(
        notification: &[u8],
        packet_bytes: usize,
    ) -> Result<Option<SerialState>, SerialStateError> {
        let mut reassembler = SerialStateReassembler::new();
        let mut answer = Ok(None);
        for (index, packet) in notification.chunks(packet_bytes).enumerate() {
            assert_eq!(answer, Ok(None), "an answer before packet {index}");
            answer = reassembler.push_packet(packet);
        }
        assert_eq!(reassembler, SerialStateReassembler::new(), "starts over");
        answer
    }

    #[test]
    fn the_reassembler_answers_a_state_split_at_any_width() {
        let notification = [0xa1, 0x20, 0, 0, 3, 0, 2, 0, 0x41, 0];
        let whole = SerialState::parse(&notification);
        for packet_bytes in 1..=10 {
            assert_eq!(
                reassemble(&notification, packet_bytes),
                whole.map(Some),
                "packets of {packet_bytes}"
            );
        }
        let mut reserved = notification;
        reserved[9] = 1;
        assert_eq!(
            reassemble(&reserved, 8),
            Err(SerialStateError::ReservedBits { state: 0x141 })
        );
    }

    #[test]
    fn the_reassembler_passes_over_other_notifications_whole() {
        // RESPONSE_AVAILABLE: a header and no data, one packet on an endpoint of eight.
        let response_available = [0xa1, 0x01, 0, 0, 0, 0, 0, 0];
        assert_eq!(
            reassemble(&response_available, 8),
            Err(SerialStateError::NotSerialState)
        );
        // A notification with sixteen bytes of data, three packets of eight: the bytes past the
        // tenth are counted, not kept.
        let mut long = [0u8; 24];
        long[..8].copy_from_slice(&[0xa1, 0x2a, 0, 0, 0, 0, 16, 0]);
        assert_eq!(reassemble(&long, 8), Err(SerialStateError::NotSerialState));
        // A SERIAL_STATE header that claims three bytes of data.
        let three = [0xa1, 0x20, 0, 0, 0, 0, 3, 0, 1, 0, 0];
        assert_eq!(reassemble(&three, 8), Err(SerialStateError::NotSerialState));
        // After each, the next notification reads from its own first byte.
        let mut reassembler = SerialStateReassembler::new();
        assert_eq!(
            reassembler.push_packet(&response_available),
            Err(SerialStateError::NotSerialState)
        );
        assert_eq!(
            reassembler.push_packet(&[0xa1, 0x20, 0, 0, 0, 0, 2, 0]),
            Ok(None)
        );
        assert!(
            matches!(reassembler.push_packet(&[1, 0]), Ok(Some(state)) if state.has_receive_carrier())
        );
    }

    #[test]
    fn the_reassembler_refuses_a_packet_past_the_end_or_a_short_transfer() {
        let mut reassembler = SerialStateReassembler::new();
        assert_eq!(
            reassembler.push_packet(&[0xa1, 0x20, 0, 0, 0, 0, 2, 0]),
            Ok(None)
        );
        assert_eq!(
            reassembler.push_packet(&[0, 0, 0, 0]),
            Err(SerialStateError::WrongLength { received_bytes: 12 })
        );
        assert_eq!(reassembler, SerialStateReassembler::new());
        // A zero-length packet ends the transfer: before the end it is a refusal, and between
        // notifications it is nothing.
        assert_eq!(reassembler.push_packet(&[]), Ok(None));
        assert_eq!(reassembler.push_packet(&[0xa1, 0x20, 0, 0, 0]), Ok(None));
        assert_eq!(
            reassembler.push_packet(&[]),
            Err(SerialStateError::WrongLength { received_bytes: 5 })
        );
        assert_eq!(reassembler, SerialStateReassembler::new());
        assert_eq!(
            reassembler.push_packet(&[0xa1, 0x20, 0, 0, 0, 0, 2, 0, 0]),
            Ok(None)
        );
        assert_eq!(
            reassembler.push_packet(&[]),
            Err(SerialStateError::WrongLength { received_bytes: 9 })
        );
        assert_eq!(
            SerialStateReassembler::default(),
            SerialStateReassembler::new()
        );
    }

    #[test]
    fn the_refusals_print_one_line_each() {
        extern crate std;
        use std::string::ToString;
        assert_eq!(
            NoAbstractControlModel.to_string(),
            "no abstract control model interface in the configuration"
        );
        assert_eq!(
            NoFunctionalDescriptor { interface: 0 }.to_string(),
            "communications interface 0 lacks a header, abstract control management or union functional descriptor"
        );
        assert_eq!(
            NoNotificationEndpoint { interface: 0 }.to_string(),
            "communications interface 0 lacks an interrupt in endpoint"
        );
        assert_eq!(
            NoDataInterface { interface: 1 }.to_string(),
            "data interface 1 does not follow its union"
        );
        assert_eq!(
            NoBulkEndpoint { interface: 1 }.to_string(),
            "data interface 1 lacks a bulk in or a bulk out endpoint"
        );
        assert_eq!(
            LineCodingError::WrongLength { received_bytes: 6 }.to_string(),
            "a line coding of 6 bytes, not 7"
        );
        assert_eq!(
            LineCodingError::UndefinedStopBits { code: 3 }.to_string(),
            "undefined stop bits code 3"
        );
        assert_eq!(
            LineCodingError::UndefinedParity { code: 5 }.to_string(),
            "undefined parity code 5"
        );
        assert_eq!(
            LineCodingError::UndefinedDataBits { data_bits: 9 }.to_string(),
            "undefined data bits 9"
        );
        assert_eq!(
            SerialStateError::WrongLength { received_bytes: 9 }.to_string(),
            "a serial state notification of 9 bytes, not 10"
        );
        assert_eq!(
            SerialStateError::NotSerialState.to_string(),
            "not a serial state notification"
        );
        assert_eq!(
            SerialStateError::ReservedBits { state: 0x80 }.to_string(),
            "serial state 0x0080 sets a reserved bit"
        );
    }
}

#[cfg(kani)]
mod verification {
    use super::{LineCoding, MAXIMUM_SERIAL_PROTOCOL, SerialState, find_abstract_control_model};

    /// Falsification: replayable `falsifications/communications_device.verification.the_serial_port_match_is_total_and_accepts_only_a_whole_pair.patch`
    /// **The match never panics, and what it accepts is a whole pair**: a communications interface
    /// with a serial protocol whose union names it, an interrupt `IN` notification endpoint, and
    /// the data interface the union names with a bulk `IN` and a bulk `OUT` endpoint, each
    /// numbered above 0 with packets of at least a byte. For every configuration in the 67-byte
    /// shape of a serial port, cut at every length: ten descriptors whose lengths and types are
    /// fixed, as are the four functional descriptors' subtypes, and every other byte the solver's.
    /// The walk takes one step per descriptor, so an unwind bound of 12 covers it.
    #[kani::proof]
    #[kani::unwind(12)]
    fn the_serial_port_match_is_total_and_accepts_only_a_whole_pair() {
        let mut bytes: [u8; 67] = kani::any();
        // Each descriptor's offset, length and type: the configuration, the communications
        // interface, four functional descriptors, the notification endpoint, the data interface
        // and its two endpoints.
        let shape: [(usize, u8, u8); 10] = [
            (0, 9, 2),
            (9, 9, 4),
            (18, 5, 0x24),
            (23, 5, 0x24),
            (28, 4, 0x24),
            (32, 5, 0x24),
            (37, 7, 5),
            (44, 9, 4),
            (53, 7, 5),
            (60, 7, 5),
        ];
        for (offset, length, kind) in shape {
            bytes[offset] = length;
            bytes[offset + 1] = kind;
        }
        // The functional descriptors' subtypes, in the order PSTN 1.2 section 5.3 lists them:
        // header, call management, abstract control management, union. A configuration that
        // repeats one is a test's matter; here the first of each is the only one.
        for (offset, subtype) in [(20, 0x00), (25, 0x01), (30, 0x02), (34, 0x06)] {
            bytes[offset] = subtype;
        }
        let len: usize = kani::any();
        kani::assume(len <= bytes.len());
        let found = find_abstract_control_model(&bytes[..len]);
        if let Ok(serial) = found {
            assert!(
                serial.control_interface == bytes[11],
                "the communications interface"
            );
            assert!(
                serial.protocol <= MAXIMUM_SERIAL_PROTOCOL,
                "a serial protocol"
            );
            assert!(bytes[35] == bytes[11], "the union names its own interface");
            assert!(
                serial.data_interface == bytes[36] && serial.data_interface == bytes[46],
                "the data interface the union names"
            );
            assert!(
                serial.notification_endpoint & 0x80 != 0
                    && serial.notification_endpoint & 0x0f != 0,
                "a notification endpoint IN, never endpoint zero"
            );
            assert!(
                serial.bulk_in_endpoint & 0x80 != 0 && serial.bulk_in_endpoint & 0x0f != 0,
                "a bulk IN endpoint, never endpoint zero"
            );
            assert!(
                serial.bulk_out_endpoint & 0x80 == 0 && serial.bulk_out_endpoint & 0x0f != 0,
                "a bulk OUT endpoint, never endpoint zero"
            );
            assert!(
                serial.notification_maximum_packet_bytes != 0
                    && serial.bulk_in_maximum_packet_bytes != 0
                    && serial.bulk_out_maximum_packet_bytes != 0,
                "packets of a byte or more"
            );
        }
        // Not vacuous: some configuration of this shape is a serial port.
        kani::cover!(found.is_ok());
    }

    /// Falsification: replayable `falsifications/communications_device.verification.the_line_coding_reader_is_total_and_round_trips.patch`
    /// **The line coding reader never panics, accepts only seven bytes with defined codes, and
    /// writes back exactly the bytes it read**, for every byte string of up to 8 bytes.
    #[kani::proof]
    fn the_line_coding_reader_is_total_and_round_trips() {
        let bytes: [u8; 8] = kani::any();
        let len: usize = kani::any();
        kani::assume(len <= bytes.len());
        if let Ok(coding) = LineCoding::parse(&bytes[..len]) {
            assert!(len == 7, "seven bytes");
            assert!(
                matches!(coding.data_bits(), 5..=8 | 16),
                "data bits the specification defines"
            );
            assert!(
                coding.to_le_bytes()[..] == bytes[..7],
                "the same seven bytes back"
            );
        }
    }

    /// Falsification: replayable `falsifications/communications_device.verification.the_serial_state_reader_is_total_and_accepts_only_a_serial_state.patch`
    /// **The serial state reader never panics, and accepts only a `SERIAL_STATE` notification**:
    /// ten bytes, a class request type from an interface, code 0x20, `wValue` 0, `wLength` 2 and
    /// no reserved bit set. For every byte string of up to 12 bytes.
    #[kani::proof]
    fn the_serial_state_reader_is_total_and_accepts_only_a_serial_state() {
        let bytes: [u8; 12] = kani::any();
        let len: usize = kani::any();
        kani::assume(len <= bytes.len());
        if let Ok(state) = SerialState::parse(&bytes[..len]) {
            assert!(len == 10, "ten bytes");
            assert!(
                bytes[0] == 0xa1 && bytes[1] == 0x20,
                "a serial state notification"
            );
            assert!(
                bytes[2..4] == [0, 0] && bytes[6..8] == [2, 0],
                "value 0 and length 2"
            );
            assert!(bytes[8] & 0x80 == 0 && bytes[9] == 0, "no reserved bit");
            assert!(
                state.interface() == u16::from_le_bytes([bytes[4], bytes[5]]),
                "the interface named"
            );
        }
    }
}
