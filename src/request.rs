//! **Setup packets: what a host asks a device** (USB 2.0 section 9.3, section 9.4).
//!
//! Every control transfer opens with eight bytes saying who the request is for, what it is, and
//! how much data follows in which direction. A host controller carries them as the immediate data
//! of a setup-stage transfer request block (TRB), which is why [`SetupPacket::to_u64`] exists: the
//! packet is one little-endian quadword there.

/// `bmRequestType` bit 7: data flows device to host.
const DEVICE_TO_HOST: u8 = 0x80;
/// `bmRequestType` bits 6:5 = 1: a class request.
const CLASS: u8 = 0x20;
/// `bmRequestType` bits 4:0 = 1: addressed to an interface.
const TO_INTERFACE: u8 = 0x01;

/// `GET_STATUS` (USB 2.0 Table 9-4). A class may define its own request of this code, as a hub does
/// for its ports.
pub const GET_STATUS: u8 = 0;
/// `CLEAR_FEATURE` (USB 2.0 Table 9-4), standard or a class's own.
pub const CLEAR_FEATURE: u8 = 1;
/// `SET_FEATURE` (USB 2.0 Table 9-4), standard or a class's own.
pub const SET_FEATURE: u8 = 3;
/// The request that gives a device its address on the bus, which the specification names
/// `SET_ADDRESS` (USB 2.0 Table 9-4).
#[doc(alias = "SET_ADDRESS")]
pub const SET_BUS_ADDRESS: u8 = 5;
/// `GET_DESCRIPTOR` (USB 2.0 Table 9-4).
pub const GET_DESCRIPTOR: u8 = 6;
/// `GET_CONFIGURATION` (USB 2.0 Table 9-4).
pub const GET_CONFIGURATION: u8 = 8;
/// `SET_CONFIGURATION` (USB 2.0 Table 9-4).
pub const SET_CONFIGURATION: u8 = 9;
/// `GET_INTERFACE` (USB 2.0 Table 9-4).
pub const GET_INTERFACE: u8 = 10;
/// `SET_INTERFACE` (USB 2.0 Table 9-4).
pub const SET_INTERFACE: u8 = 11;

/// The feature selector `ENDPOINT_HALT` (USB 2.0 Table 9-6).
const ENDPOINT_HALT_SELECTOR: u16 = 0;
/// The feature selector `DEVICE_REMOTE_WAKEUP` (USB 2.0 Table 9-6).
const DEVICE_REMOTE_WAKEUP_SELECTOR: u16 = 1;

/// How many bytes the reply to a standard `GET_STATUS` holds (USB 2.0 section 9.4.5).
pub const STANDARD_STATUS_REPLY_BYTES: usize = 2;

/// Which way a request's data stage flows: bit 7 of `bmRequestType` (USB 2.0 Table 9-2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    /// Host to device, bit 7 clear; also every request with no data stage.
    HostToDevice,
    /// Device to host, bit 7 set.
    DeviceToHost,
}

/// Who defines a request: bits 6:5 of `bmRequestType` (USB 2.0 Table 9-2). The value 3 is
/// reserved, so no variant names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum RequestKind {
    /// A standard request of USB 2.0 section 9.4, such as `GET_DESCRIPTOR`.
    Standard,
    /// A request a device class defines, such as a human interface device's `SET_IDLE`.
    Class,
    /// A request the vendor defines.
    Vendor,
}

/// What a request is addressed to: bits 4:0 of `bmRequestType` (USB 2.0 Table 9-2). The values 4
/// to 31 are reserved, so no variant names them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Recipient {
    /// The device as a whole.
    Device,
    /// One interface, named in `wIndex`.
    Interface,
    /// One endpoint, named in `wIndex`.
    Endpoint,
    /// Something else the class or vendor defines.
    Other,
}

/// **`bmRequestType`**: a request's direction, kind and recipient packed in one byte. Built from
/// the three parts, or parsed from a byte that holds no reserved value, so every value is one the
/// specification defines.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[doc(alias = "bmRequestType")]
pub struct RequestType(u8);

impl RequestType {
    /// The byte that packs `direction`, `kind` and `recipient`.
    ///
    /// # Examples
    ///
    /// ```
    /// use universal_serial_bus_host::request::{Direction, Recipient, RequestKind, RequestType};
    ///
    /// let to_interface =
    ///     RequestType::new(Direction::HostToDevice, RequestKind::Class, Recipient::Interface);
    /// assert_eq!(to_interface.get(), 0x21);
    /// ```
    pub const fn new(direction: Direction, kind: RequestKind, recipient: Recipient) -> RequestType {
        let direction = match direction {
            Direction::HostToDevice => 0,
            Direction::DeviceToHost => DEVICE_TO_HOST,
        };
        let kind = match kind {
            RequestKind::Standard => 0,
            RequestKind::Class => CLASS,
            RequestKind::Vendor => 0x40,
        };
        let recipient = match recipient {
            Recipient::Device => 0,
            Recipient::Interface => TO_INTERFACE,
            Recipient::Endpoint => 2,
            Recipient::Other => 3,
        };
        RequestType(direction | kind | recipient)
    }

    /// Read `bmRequestType` from the byte a setup packet carries. `None` for a reserved kind (3)
    /// or a reserved recipient (4 to 31).
    ///
    /// # Errors
    ///
    /// `None` when the kind bits hold the reserved value 3 or the recipient bits a reserved value.
    ///
    /// # Examples
    ///
    /// ```
    /// use universal_serial_bus_host::request::{Direction, Recipient, RequestType};
    ///
    /// # fn main() {
    /// #     assert!(example().is_some());
    /// # }
    /// # fn example() -> Option<()> {
    /// let request_type = RequestType::parse(0x81)?;
    /// assert_eq!(request_type.direction(), Direction::DeviceToHost);
    /// assert_eq!(request_type.recipient(), Recipient::Interface);
    /// assert_eq!(RequestType::parse(0x60), None); // kind 3 is reserved
    /// # Some(())
    /// # }
    /// ```
    pub const fn parse(byte: u8) -> Option<RequestType> {
        if (byte >> 5) & 0x3 == 3 || byte & 0x1f > 3 {
            return None;
        }
        Some(RequestType(byte))
    }

    /// The byte itself, as the first byte of the packet.
    ///
    /// # Examples
    ///
    /// ```
    /// use universal_serial_bus_host::request::SetupPacket;
    ///
    /// assert_eq!(SetupPacket::set_configuration(1).request_type.get(), 0x00);
    /// ```
    pub const fn get(self) -> u8 {
        self.0
    }

    /// Which way the data stage flows.
    ///
    /// # Examples
    ///
    /// ```
    /// use universal_serial_bus_host::request::{Direction, SetupPacket};
    ///
    /// let packet = SetupPacket::get_descriptor(1, 0, 18);
    /// assert_eq!(packet.request_type.direction(), Direction::DeviceToHost);
    /// ```
    pub const fn direction(self) -> Direction {
        if self.0 & DEVICE_TO_HOST != 0 {
            Direction::DeviceToHost
        } else {
            Direction::HostToDevice
        }
    }

    /// Who defines the request.
    ///
    /// # Examples
    ///
    /// ```
    /// use universal_serial_bus_host::request::{RequestKind, SetupPacket};
    ///
    /// assert_eq!(SetupPacket::set_configuration(1).request_type.kind(), RequestKind::Standard);
    /// ```
    pub const fn kind(self) -> RequestKind {
        match (self.0 >> 5) & 0x3 {
            0 => RequestKind::Standard,
            1 => RequestKind::Class,
            _ => RequestKind::Vendor,
        }
    }

    /// What the request is addressed to.
    ///
    /// # Examples
    ///
    /// ```
    /// use universal_serial_bus_host::request::{Recipient, SetupPacket};
    ///
    /// assert_eq!(SetupPacket::set_configuration(1).request_type.recipient(), Recipient::Device);
    /// ```
    pub const fn recipient(self) -> Recipient {
        match self.0 & 0x1f {
            0 => Recipient::Device,
            1 => Recipient::Interface,
            2 => Recipient::Endpoint,
            _ => Recipient::Other,
        }
    }
}

/// How many bytes a setup packet holds (USB 2.0 Table 9-2).
pub const SETUP_PACKET_BYTES: usize = 8;

/// **One setup packet.** Field names are the specification's, without the Hungarian prefixes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SetupPacket {
    /// `bmRequestType`: direction, kind and recipient.
    pub request_type: RequestType,
    /// `bRequest`.
    pub request: u8,
    /// `wValue`.
    pub value: u16,
    /// `wIndex`.
    pub index: u16,
    /// (`length`, `wLength` in USB 2.0 Table 9-2): how many bytes the data stage carries, zero for
    /// none.
    #[doc(alias = "wLength")]
    pub length: u16,
}

impl SetupPacket {
    /// `GET_DESCRIPTOR` of `kind` (a [`crate::descriptor`] type) number `index`, at most `length`
    /// bytes. A device may answer fewer, and the host must accept a short answer. The parameter
    /// `index` is the descriptor index, which goes in the low byte of `wValue`; the packet's own
    /// [`SetupPacket::index`] field is `wIndex`, which this request leaves zero.
    ///
    /// # Examples
    ///
    /// The first request a host sends, for the first eight bytes of the device descriptor:
    ///
    /// ```
    /// use universal_serial_bus_host::descriptor::DEVICE;
    /// use universal_serial_bus_host::request::SetupPacket;
    ///
    /// let packet = SetupPacket::get_descriptor(DEVICE, 0, 8);
    /// assert_eq!(packet.to_le_bytes(), [0x80, 6, 0, 1, 0, 0, 8, 0]);
    /// ```
    pub const fn get_descriptor(kind: u8, index: u8, length: u16) -> SetupPacket {
        SetupPacket {
            request_type: RequestType::new(
                Direction::DeviceToHost,
                RequestKind::Standard,
                Recipient::Device,
            ),
            request: GET_DESCRIPTOR,
            value: (kind as u16) << 8 | index as u16,
            index: 0,
            length,
        }
    }

    /// `GET_DESCRIPTOR` of the string descriptor number `index` in `language`, at most `length`
    /// bytes (USB 2.0 section 9.4.3). A string request is the one `GET_DESCRIPTOR` that carries a
    /// `wIndex`: the language identifier, which index 0's descriptor lists and which is zero for
    /// that list itself.
    ///
    /// # Examples
    ///
    /// The product string in English (United States), language 0x0409:
    ///
    /// ```
    /// use universal_serial_bus_host::request::SetupPacket;
    ///
    /// let packet = SetupPacket::get_string_descriptor(2, 0x0409, 255);
    /// assert_eq!(packet.to_le_bytes(), [0x80, 6, 2, 3, 0x09, 0x04, 255, 0]);
    /// ```
    pub const fn get_string_descriptor(index: u8, language: u16, length: u16) -> SetupPacket {
        SetupPacket {
            index: language,
            ..SetupPacket::get_descriptor(crate::descriptor::STRING, index, length)
        }
    }

    /// `SET_ADDRESS` to `bus_address` (USB 2.0 section 9.4.6), sent to the default address 0 while
    /// the device still answers there. It has no data stage. The device takes the new address only
    /// after the status stage completes, so the next request goes to `bus_address`. It takes a
    /// number, not a [`BusAddress`](crate::device_state::BusAddress), because `SET_ADDRESS` 0
    /// returns a device to the default address; a `BusAddress` converts with `u8::from` or
    /// [`BusAddress::get`](crate::device_state::BusAddress::get).
    ///
    /// # Examples
    ///
    /// ```
    /// use universal_serial_bus_host::request::SetupPacket;
    ///
    /// assert_eq!(SetupPacket::set_bus_address(5).to_le_bytes(), [0, 5, 5, 0, 0, 0, 0, 0]);
    /// ```
    pub const fn set_bus_address(bus_address: u8) -> SetupPacket {
        SetupPacket {
            request_type: RequestType::new(
                Direction::HostToDevice,
                RequestKind::Standard,
                Recipient::Device,
            ),
            request: SET_BUS_ADDRESS,
            value: bus_address as u16,
            index: 0,
            length: 0,
        }
    }

    /// `SET_CONFIGURATION` to the configuration whose `bConfigurationValue` is `value`.
    ///
    /// # Examples
    ///
    /// ```
    /// use universal_serial_bus_host::request::SetupPacket;
    ///
    /// assert_eq!(SetupPacket::set_configuration(1).to_le_bytes(), [0, 9, 1, 0, 0, 0, 0, 0]);
    /// ```
    pub const fn set_configuration(value: u8) -> SetupPacket {
        SetupPacket {
            request_type: RequestType::new(
                Direction::HostToDevice,
                RequestKind::Standard,
                Recipient::Device,
            ),
            request: SET_CONFIGURATION,
            value: value as u16,
            index: 0,
            length: 0,
        }
    }

    /// `GET_CONFIGURATION` (USB 2.0 section 9.4.2): the device answers one byte, the
    /// `bConfigurationValue` it is in, or zero when it is not configured.
    ///
    /// # Examples
    ///
    /// ```
    /// use universal_serial_bus_host::request::SetupPacket;
    ///
    /// assert_eq!(SetupPacket::get_configuration().to_le_bytes(), [0x80, 8, 0, 0, 0, 0, 1, 0]);
    /// ```
    pub const fn get_configuration() -> SetupPacket {
        SetupPacket::standard(
            Direction::DeviceToHost,
            Recipient::Device,
            GET_CONFIGURATION,
            0,
            0,
            1,
        )
    }

    /// `SET_INTERFACE`: select `alternate_setting` of `interface` (USB 2.0 section 9.4.10). Every
    /// endpoint of the interface starts again at data toggle 0, so the host resets its own
    /// toggles too.
    ///
    /// # Examples
    ///
    /// ```
    /// use universal_serial_bus_host::request::SetupPacket;
    ///
    /// assert_eq!(SetupPacket::set_interface(2, 1).to_le_bytes(), [1, 11, 1, 0, 2, 0, 0, 0]);
    /// ```
    pub const fn set_interface(interface: u8, alternate_setting: u8) -> SetupPacket {
        SetupPacket::standard(
            Direction::HostToDevice,
            Recipient::Interface,
            SET_INTERFACE,
            alternate_setting as u16,
            interface,
            0,
        )
    }

    /// `GET_INTERFACE` (USB 2.0 section 9.4.4): the device answers one byte, the alternate setting
    /// selected for `interface`.
    ///
    /// # Examples
    ///
    /// ```
    /// use universal_serial_bus_host::request::SetupPacket;
    ///
    /// assert_eq!(SetupPacket::get_interface(2).to_le_bytes(), [0x81, 10, 0, 0, 2, 0, 1, 0]);
    /// ```
    pub const fn get_interface(interface: u8) -> SetupPacket {
        SetupPacket::standard(
            Direction::DeviceToHost,
            Recipient::Interface,
            GET_INTERFACE,
            0,
            interface,
            1,
        )
    }

    /// `GET_STATUS` of the device (USB 2.0 section 9.4.5): two bytes that [`DeviceStatus::parse`]
    /// reads.
    ///
    /// # Examples
    ///
    /// ```
    /// use universal_serial_bus_host::request::SetupPacket;
    ///
    /// assert_eq!(SetupPacket::get_device_status().to_le_bytes(), [0x80, 0, 0, 0, 0, 0, 2, 0]);
    /// ```
    pub const fn get_device_status() -> SetupPacket {
        SetupPacket::standard(
            Direction::DeviceToHost,
            Recipient::Device,
            GET_STATUS,
            0,
            0,
            STANDARD_STATUS_REPLY_BYTES as u16,
        )
    }

    /// `GET_STATUS` of the endpoint whose `bEndpointAddress` is `endpoint` (USB 2.0 section
    /// 9.4.5): two bytes that [`EndpointStatus::parse`] reads.
    ///
    /// # Examples
    ///
    /// ```
    /// use universal_serial_bus_host::request::SetupPacket;
    ///
    /// let packet = SetupPacket::get_endpoint_status(0x81);
    /// assert_eq!(packet.to_le_bytes(), [0x82, 0, 0, 0, 0x81, 0, 2, 0]);
    /// ```
    pub const fn get_endpoint_status(endpoint: u8) -> SetupPacket {
        SetupPacket::standard(
            Direction::DeviceToHost,
            Recipient::Endpoint,
            GET_STATUS,
            0,
            endpoint,
            STANDARD_STATUS_REPLY_BYTES as u16,
        )
    }

    /// `CLEAR_FEATURE` of `ENDPOINT_HALT` on the endpoint whose `bEndpointAddress` is `endpoint`
    /// (USB 2.0 section 9.4.1): a stalled endpoint answers again. The endpoint starts again at
    /// data toggle 0 even if it was not halted (section 9.4.5), so the host resets its own toggle
    /// too.
    ///
    /// # Examples
    ///
    /// ```
    /// use universal_serial_bus_host::request::SetupPacket;
    ///
    /// let packet = SetupPacket::clear_endpoint_halt(0x81);
    /// assert_eq!(packet.to_le_bytes(), [2, 1, 0, 0, 0x81, 0, 0, 0]);
    /// ```
    pub const fn clear_endpoint_halt(endpoint: u8) -> SetupPacket {
        SetupPacket::standard(
            Direction::HostToDevice,
            Recipient::Endpoint,
            CLEAR_FEATURE,
            ENDPOINT_HALT_SELECTOR,
            endpoint,
            0,
        )
    }

    /// `SET_FEATURE` of `ENDPOINT_HALT` on the endpoint whose `bEndpointAddress` is `endpoint`
    /// (USB 2.0 section 9.4.9): the endpoint stalls until the halt is cleared.
    ///
    /// # Examples
    ///
    /// ```
    /// use universal_serial_bus_host::request::SetupPacket;
    ///
    /// let packet = SetupPacket::set_endpoint_halt(0x02);
    /// assert_eq!(packet.to_le_bytes(), [2, 3, 0, 0, 2, 0, 0, 0]);
    /// ```
    pub const fn set_endpoint_halt(endpoint: u8) -> SetupPacket {
        SetupPacket::standard(
            Direction::HostToDevice,
            Recipient::Endpoint,
            SET_FEATURE,
            ENDPOINT_HALT_SELECTOR,
            endpoint,
            0,
        )
    }

    /// `CLEAR_FEATURE` of `DEVICE_REMOTE_WAKEUP` (USB 2.0 section 9.4.1): the device may no longer
    /// wake a suspended host.
    ///
    /// # Examples
    ///
    /// ```
    /// use universal_serial_bus_host::request::SetupPacket;
    ///
    /// assert_eq!(SetupPacket::clear_remote_wakeup().to_le_bytes(), [0, 1, 1, 0, 0, 0, 0, 0]);
    /// ```
    pub const fn clear_remote_wakeup() -> SetupPacket {
        SetupPacket::standard(
            Direction::HostToDevice,
            Recipient::Device,
            CLEAR_FEATURE,
            DEVICE_REMOTE_WAKEUP_SELECTOR,
            0,
            0,
        )
    }

    /// `SET_FEATURE` of `DEVICE_REMOTE_WAKEUP` (USB 2.0 section 9.4.9): the device may wake a
    /// suspended host. Only a device whose configuration reports remote wakeup in its attributes
    /// takes it.
    ///
    /// # Examples
    ///
    /// ```
    /// use universal_serial_bus_host::request::SetupPacket;
    ///
    /// assert_eq!(SetupPacket::set_remote_wakeup().to_le_bytes(), [0, 3, 1, 0, 0, 0, 0, 0]);
    /// ```
    pub const fn set_remote_wakeup() -> SetupPacket {
        SetupPacket::standard(
            Direction::HostToDevice,
            Recipient::Device,
            SET_FEATURE,
            DEVICE_REMOTE_WAKEUP_SELECTOR,
            0,
            0,
        )
    }

    /// A standard request whose `wIndex` names an interface or endpoint in its low byte, or is
    /// zero.
    const fn standard(
        direction: Direction,
        recipient: Recipient,
        request: u8,
        value: u16,
        index: u8,
        length: u16,
    ) -> SetupPacket {
        SetupPacket {
            request_type: RequestType::new(direction, RequestKind::Standard, recipient),
            request,
            value,
            index: index as u16,
            length,
        }
    }

    /// Whether a data stage, if there is one, flows device to host.
    ///
    /// # Examples
    ///
    /// ```
    /// use universal_serial_bus_host::request::SetupPacket;
    ///
    /// assert!(SetupPacket::get_descriptor(2, 0, 9).is_device_to_host());
    /// assert!(!SetupPacket::set_configuration(1).is_device_to_host());
    /// ```
    pub const fn is_device_to_host(&self) -> bool {
        matches!(self.request_type.direction(), Direction::DeviceToHost)
    }

    /// **The eight bytes as one little-endian quadword**, the order they go on the wire and the
    /// layout an xHCI setup-stage TRB carries as immediate data.
    ///
    /// # Examples
    ///
    /// ```
    /// use universal_serial_bus_host::request::SetupPacket;
    ///
    /// assert_eq!(SetupPacket::set_configuration(1).to_u64(), 0x0000_0000_0001_0900);
    /// ```
    pub const fn to_u64(&self) -> u64 {
        u64::from_le_bytes(self.to_le_bytes())
    }

    /// **The eight bytes in the order they go on the wire**, each multi-byte field little-endian,
    /// as a host controller that takes the setup stage as bytes writes them (the buffer of a
    /// driver for a controller without the setup-stage block of the Extensible Host Controller
    /// Interface).
    ///
    /// # Examples
    ///
    /// ```
    /// use universal_serial_bus_host::request::SetupPacket;
    ///
    /// let bytes = SetupPacket::get_descriptor(2, 0, 34).to_le_bytes();
    /// assert_eq!(bytes, [0x80, 6, 0, 2, 0, 0, 34, 0]);
    /// ```
    pub const fn to_le_bytes(&self) -> [u8; SETUP_PACKET_BYTES] {
        let value = self.value.to_le_bytes();
        let index = self.index.to_le_bytes();
        let length = self.length.to_le_bytes();
        [
            self.request_type.get(),
            self.request,
            value[0],
            value[1],
            index[0],
            index[1],
            length[0],
            length[1],
        ]
    }

    /// **Read a setup packet from the bytes on the wire**, as a test or a device-side reader does.
    /// `None` for fewer than [`SETUP_PACKET_BYTES`] bytes, and for a `bmRequestType` that holds a
    /// reserved value ([`RequestType::parse`]). A longer buffer is accepted and its tail ignored.
    ///
    /// # Errors
    ///
    /// `None` when `bytes` holds fewer than [`SETUP_PACKET_BYTES`] bytes, and when `bmRequestType`
    /// holds a reserved value.
    ///
    /// # Examples
    ///
    /// ```
    /// use universal_serial_bus_host::request::SetupPacket;
    ///
    /// # fn main() {
    /// #     assert!(example().is_some());
    /// # }
    /// # fn example() -> Option<()> {
    /// let packet = SetupPacket::parse(&[0, 9, 1, 0, 0, 0, 0, 0])?;
    /// assert_eq!(packet, SetupPacket::set_configuration(1));
    /// assert_eq!(SetupPacket::parse(&[0, 9]), None);
    /// # Some(())
    /// # }
    /// ```
    pub const fn parse(bytes: &[u8]) -> Option<SetupPacket> {
        if bytes.len() < SETUP_PACKET_BYTES {
            return None;
        }
        let Some(request_type) = RequestType::parse(bytes[0]) else {
            return None;
        };
        Some(SetupPacket {
            request_type,
            request: bytes[1],
            value: u16::from_le_bytes([bytes[2], bytes[3]]),
            index: u16::from_le_bytes([bytes[4], bytes[5]]),
            length: u16::from_le_bytes([bytes[6], bytes[7]]),
        })
    }
}

impl From<SetupPacket> for [u8; SETUP_PACKET_BYTES] {
    /// The packet's bytes on the wire, as [`SetupPacket::to_le_bytes`] gives them.
    fn from(packet: SetupPacket) -> [u8; SETUP_PACKET_BYTES] {
        packet.to_le_bytes()
    }
}

/// **Why a reply to a standard `GET_STATUS` was refused**, from [`DeviceStatus::parse`] and
/// [`EndpointStatus::parse`].
///
/// A later release may add a refusal, or a field to one, so a `match` on it ends in a wildcard
/// arm and a pattern on a variant's fields ends in `..`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum StandardStatusError {
    /// The reply is shorter than its two bytes.
    #[non_exhaustive]
    Truncated {
        /// How many bytes arrived.
        received_bytes: usize,
    },
    /// The reply sets a bit the specification reserves.
    #[non_exhaustive]
    ReservedBits {
        /// The status word as the device sent it.
        status_word: u16,
    },
}

/// One line in lower case with no closing period, naming the field a variant carries.
impl core::fmt::Display for StandardStatusError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Truncated { received_bytes } => write!(
                f,
                "status reply of {received_bytes} bytes is shorter than its two bytes"
            ),
            Self::ReservedBits { status_word } => {
                write!(f, "status reply sets reserved bits: {status_word:#06x}")
            }
        }
    }
}

/// Neither variant wraps another refusal, so `source` is `None`.
impl core::error::Error for StandardStatusError {}

/// Read the status word and refuse a bit outside `defined`.
fn status_word(bytes: &[u8], defined: u16) -> Result<u16, StandardStatusError> {
    let Some(&[low, high]) = bytes.first_chunk::<STANDARD_STATUS_REPLY_BYTES>() else {
        return Err(StandardStatusError::Truncated {
            received_bytes: bytes.len(),
        });
    };
    let status_word = u16::from_le_bytes([low, high]);
    if status_word & !defined != 0 {
        return Err(StandardStatusError::ReservedBits { status_word });
    }
    Ok(status_word)
}

/// **A device's status**, the reply to [`SetupPacket::get_device_status`] (USB 2.0 Figure 9-4).
/// Only [`DeviceStatus::parse`] builds one, so no reserved bit is set.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeviceStatus(u16);

impl DeviceStatus {
    /// Parse the two bytes of the reply. A longer buffer is accepted and its tail ignored. Bits 2
    /// to 4 are accepted, and [`DeviceStatus::status_word`] holds them: USB 2.0 reserves them, and
    /// USB 3.2 section 9.4.5 defines them as the enables of link states U1 and U2 and of latency
    /// tolerance messages.
    ///
    /// # Errors
    ///
    /// [`StandardStatusError::Truncated`] when `bytes` holds fewer than
    /// [`STANDARD_STATUS_REPLY_BYTES`] bytes, and [`StandardStatusError::ReservedBits`] when the
    /// status sets a bit above 4.
    ///
    /// # Examples
    ///
    /// ```
    /// use universal_serial_bus_host::request::{DeviceStatus, StandardStatusError};
    ///
    /// # fn main() -> Result<(), StandardStatusError> {
    /// let status = DeviceStatus::parse(&[0x01, 0x00])?;
    /// assert!(status.is_self_powered() && !status.is_remote_wakeup_enabled());
    /// # Ok(())
    /// # }
    /// ```
    pub fn parse(bytes: &[u8]) -> Result<DeviceStatus, StandardStatusError> {
        Ok(DeviceStatus(status_word(bytes, 0x001f)?))
    }

    /// Whether the device now runs on its own power supply (bit 0).
    ///
    /// # Examples
    ///
    /// ```
    /// use universal_serial_bus_host::request::DeviceStatus;
    ///
    /// assert!(DeviceStatus::parse(&[0x01, 0]).unwrap().is_self_powered());
    /// ```
    pub const fn is_self_powered(&self) -> bool {
        self.0 & 0x1 != 0
    }

    /// Whether the device may wake a suspended host (bit 1), as
    /// [`SetupPacket::set_remote_wakeup`] sets it.
    ///
    /// # Examples
    ///
    /// ```
    /// use universal_serial_bus_host::request::DeviceStatus;
    ///
    /// assert!(DeviceStatus::parse(&[0x02, 0]).unwrap().is_remote_wakeup_enabled());
    /// ```
    pub const fn is_remote_wakeup_enabled(&self) -> bool {
        self.0 & 0x2 != 0
    }

    /// The whole status word, as the device sent it. No bit above 4 is set.
    ///
    /// # Examples
    ///
    /// ```
    /// use universal_serial_bus_host::request::DeviceStatus;
    ///
    /// assert_eq!(DeviceStatus::parse(&[0x1c, 0]).unwrap().status_word(), 0x001c);
    /// ```
    pub const fn status_word(&self) -> u16 {
        self.0
    }
}

/// **An endpoint's status**, the reply to [`SetupPacket::get_endpoint_status`] (USB 2.0 Figure
/// 9-6). Only [`EndpointStatus::parse`] builds one, so no reserved bit is set.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EndpointStatus(u16);

impl EndpointStatus {
    /// Parse the two bytes of the reply. A longer buffer is accepted and its tail ignored.
    ///
    /// # Errors
    ///
    /// [`StandardStatusError::Truncated`] when `bytes` holds fewer than
    /// [`STANDARD_STATUS_REPLY_BYTES`] bytes, and [`StandardStatusError::ReservedBits`] when the
    /// status sets a bit above 0.
    ///
    /// # Examples
    ///
    /// ```
    /// use universal_serial_bus_host::request::{EndpointStatus, StandardStatusError};
    ///
    /// # fn main() -> Result<(), StandardStatusError> {
    /// assert!(EndpointStatus::parse(&[0x01, 0x00])?.is_halted());
    /// # Ok(())
    /// # }
    /// ```
    pub fn parse(bytes: &[u8]) -> Result<EndpointStatus, StandardStatusError> {
        Ok(EndpointStatus(status_word(bytes, 0x0001)?))
    }

    /// Whether the endpoint is halted (bit 0): it stalls until
    /// [`SetupPacket::clear_endpoint_halt`] clears it.
    ///
    /// # Examples
    ///
    /// ```
    /// use universal_serial_bus_host::request::EndpointStatus;
    ///
    /// assert!(!EndpointStatus::parse(&[0, 0]).unwrap().is_halted());
    /// ```
    pub const fn is_halted(&self) -> bool {
        self.0 & 0x1 != 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The device descriptor's first eight bytes, the first request any host sends: `80 06 00 01
    /// 00 00 08 00` on the wire.
    #[test]
    fn get_descriptor_is_the_bytes_the_wire_carries() {
        let p = SetupPacket::get_descriptor(crate::descriptor::DEVICE, 0, 8);
        assert_eq!(
            p.to_u64().to_le_bytes(),
            [0x80, 0x06, 0x00, 0x01, 0x00, 0x00, 0x08, 0x00]
        );
        assert!(p.is_device_to_host());
    }

    /// `SET_ADDRESS` carries the address in `wValue` and has no data stage; a string request
    /// carries its language in `wIndex`.
    #[test]
    fn set_bus_address_and_the_string_request_carry_their_values() {
        let packet = SetupPacket::set_bus_address(0x7f);
        assert_eq!(packet.to_le_bytes(), [0x00, 0x05, 0x7f, 0, 0, 0, 0, 0]);
        assert!(!packet.is_device_to_host());
        let string = SetupPacket::get_string_descriptor(3, 0x0407, 255);
        assert_eq!(string.to_le_bytes(), [0x80, 0x06, 3, 3, 0x07, 0x04, 255, 0]);
        assert!(string.is_device_to_host());
    }

    #[test]
    fn set_configuration_is_sent_to_the_device() {
        assert_eq!(
            SetupPacket::set_configuration(1).to_u64().to_le_bytes(),
            [0x00, 0x09, 1, 0, 0, 0, 0, 0]
        );
        assert!(!SetupPacket::set_configuration(1).is_device_to_host());
    }

    /// The three parts pack where USB 2.0 Table 9-2 puts them, and read back as themselves.
    #[test]
    fn a_request_type_packs_its_three_parts() {
        let all = [
            (
                Direction::DeviceToHost,
                RequestKind::Vendor,
                Recipient::Other,
                0xc3,
            ),
            (
                Direction::HostToDevice,
                RequestKind::Class,
                Recipient::Endpoint,
                0x22,
            ),
            (
                Direction::HostToDevice,
                RequestKind::Standard,
                Recipient::Device,
                0x00,
            ),
            (
                Direction::DeviceToHost,
                RequestKind::Class,
                Recipient::Interface,
                0xa1,
            ),
        ];
        for (direction, kind, recipient, byte) in all {
            let request_type = RequestType::new(direction, kind, recipient);
            assert_eq!(request_type.get(), byte);
            assert_eq!(RequestType::parse(byte), Some(request_type));
            assert_eq!(request_type.direction(), direction);
            assert_eq!(request_type.kind(), kind);
            assert_eq!(request_type.recipient(), recipient);
        }
    }

    /// A reserved kind or recipient is refused, and every other byte reads back as itself.
    #[test]
    fn a_reserved_request_type_is_refused() {
        for byte in 0..=u8::MAX {
            let reserved = (byte >> 5) & 0x3 == 3 || byte & 0x1f > 3;
            assert_eq!(
                RequestType::parse(byte).map(RequestType::get),
                (!reserved).then_some(byte),
                "byte {byte:#x}"
            );
        }
    }

    /// The bytes and the parse are inverses, and a short buffer or a reserved request type is
    /// refused.
    #[test]
    fn a_packet_reads_back_from_its_bytes() {
        let packet = SetupPacket::get_descriptor(crate::descriptor::CONFIGURATION, 0, 0x1234);
        let bytes: [u8; SETUP_PACKET_BYTES] = packet.into();
        assert_eq!(bytes, [0x80, 0x06, 0x00, 0x02, 0x00, 0x00, 0x34, 0x12]);
        assert_eq!(SetupPacket::parse(&bytes), Some(packet));
        assert_eq!(packet.to_u64(), u64::from_le_bytes(bytes));
        let interface = SetupPacket {
            index: 0x0102,
            value: 0x0304,
            ..SetupPacket::set_configuration(0)
        };
        assert_eq!(interface.to_le_bytes()[2..6], [0x04, 0x03, 0x02, 0x01]);
        assert_eq!(
            SetupPacket::parse(&interface.to_le_bytes()),
            Some(interface)
        );
        assert_eq!(SetupPacket::parse(&bytes[..7]), None);
        let mut reserved = bytes;
        reserved[0] = 0x60;
        assert_eq!(SetupPacket::parse(&reserved), None);
    }

    /// A halt is cleared and set on the endpoint its address names, and remote wakeup on the
    /// device, with no data stage.
    #[test]
    fn a_feature_is_set_and_cleared_where_it_belongs() {
        for (packet, bytes) in [
            (
                SetupPacket::clear_endpoint_halt(0x82),
                [0x02, 1, 0, 0, 0x82, 0, 0, 0],
            ),
            (
                SetupPacket::set_endpoint_halt(0x03),
                [0x02, 3, 0, 0, 0x03, 0, 0, 0],
            ),
            (SetupPacket::clear_remote_wakeup(), [0, 1, 1, 0, 0, 0, 0, 0]),
            (SetupPacket::set_remote_wakeup(), [0, 3, 1, 0, 0, 0, 0, 0]),
            (
                SetupPacket::set_interface(0x12, 0x34),
                [0x01, 11, 0x34, 0, 0x12, 0, 0, 0],
            ),
        ] {
            assert_eq!(packet.to_le_bytes(), bytes);
            assert!(!packet.is_device_to_host());
        }
    }

    /// Each question carries its recipient in `wIndex` and asks for exactly its reply.
    #[test]
    fn a_state_is_asked_of_its_recipient() {
        for (packet, bytes) in [
            (
                SetupPacket::get_configuration(),
                [0x80, 8, 0, 0, 0, 0, 1, 0],
            ),
            (
                SetupPacket::get_interface(0x12),
                [0x81, 10, 0, 0, 0x12, 0, 1, 0],
            ),
            (
                SetupPacket::get_device_status(),
                [0x80, 0, 0, 0, 0, 0, 2, 0],
            ),
            (
                SetupPacket::get_endpoint_status(0x82),
                [0x82, 0, 0, 0, 0x82, 0, 2, 0],
            ),
        ] {
            assert_eq!(packet.to_le_bytes(), bytes);
            assert!(packet.is_device_to_host());
        }
    }

    /// Every status word is read by its defined bits or refused, and so is a short reply.
    #[test]
    fn a_status_reply_is_read_or_refused() {
        for word in 0..=u16::MAX {
            let bytes = word.to_le_bytes();
            let refused = StandardStatusError::ReservedBits { status_word: word };
            match DeviceStatus::parse(&bytes) {
                Ok(status) => {
                    assert!(word <= 0x1f);
                    assert_eq!(status.status_word(), word);
                    assert_eq!(status.is_self_powered(), word % 2 == 1);
                    assert_eq!(status.is_remote_wakeup_enabled(), word / 2 % 2 == 1);
                }
                Err(error) => assert!(word > 0x1f && error == refused),
            }
            match EndpointStatus::parse(&bytes) {
                Ok(status) => assert!(word <= 1 && status.is_halted() == (word == 1)),
                Err(error) => assert!(word > 1 && error == refused),
            }
        }
        let short = StandardStatusError::Truncated { received_bytes: 1 };
        assert_eq!(DeviceStatus::parse(&[1]), Err(short));
        assert_eq!(EndpointStatus::parse(&[1]), Err(short));
        assert!(DeviceStatus::parse(&[1, 0, 0xff]).is_ok());
        assert!(EndpointStatus::parse(&[1, 0, 0xff]).is_ok());
    }

    /// Each refusal prints what arrived.
    #[test]
    fn a_status_refusal_prints_what_arrived() {
        extern crate std;
        use std::string::ToString;
        assert_eq!(
            StandardStatusError::Truncated { received_bytes: 1 }.to_string(),
            "status reply of 1 bytes is shorter than its two bytes"
        );
        assert_eq!(
            StandardStatusError::ReservedBits {
                status_word: 0x0100
            }
            .to_string(),
            "status reply sets reserved bits: 0x0100"
        );
    }
}
