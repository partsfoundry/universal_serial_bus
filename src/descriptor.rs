//! **Descriptors: what a device says about itself** (USB 2.0 section 9.6).
//!
//! A descriptor is a run of bytes whose first byte is its own length and whose second is its type.
//! A configuration descriptor is followed, in one transfer, by every interface and endpoint
//! descriptor beneath it, concatenated, so reading one is a walk over a linked structure whose
//! links are lengths **the device chose**. That is the whole hazard: a zero length loops forever,
//! a length past the end reads past the end, and a walk that trusts either is a driver a cheap
//! device can crash. [`Descriptors`] checks both before every step, and [`ConfigurationWalk`]
//! reads each interface and endpoint descriptor it yields and names the interface each endpoint
//! belongs to. A device class module, such as [`crate::boot_keyboard`], matches its own
//! interfaces on that walk.

use crate::request::Direction;

/// `bDescriptorType` of a device descriptor.
pub const DEVICE: u8 = 1;
/// `bDescriptorType` of a configuration descriptor.
pub const CONFIGURATION: u8 = 2;
/// `bDescriptorType` of a string descriptor.
pub const STRING: u8 = 3;
/// `bDescriptorType` of an interface descriptor.
pub const INTERFACE: u8 = 4;
/// `bDescriptorType` of an endpoint descriptor.
pub const ENDPOINT: u8 = 5;

/// How many bytes a device descriptor holds (USB 2.0 Table 9-8).
pub const DEVICE_DESCRIPTOR_BYTES: usize = 18;
/// How many bytes a configuration descriptor's own header holds, before its interfaces (Table
/// 9-10). Not the configuration's whole length, which is its `wTotalLength`.
pub const CONFIGURATION_HEADER_BYTES: usize = 9;
/// How many bytes an interface descriptor holds (Table 9-12).
pub const INTERFACE_DESCRIPTOR_BYTES: usize = 9;
/// How many bytes an endpoint descriptor holds (Table 9-13). USB 3 appends a companion descriptor rather
/// than lengthening this one, so 7 holds at every speed.
pub const ENDPOINT_DESCRIPTOR_BYTES: usize = 7;

/// **Why a descriptor was refused.** Each names the fact a person at the bench needs, because "the
/// device does not work" is the report a driver would otherwise produce for all of them.
///
/// A later release may add a refusal, or a field to one, so a `match` on it ends in a wildcard
/// arm and a pattern on a variant's fields ends in `..`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum DescriptorError {
    /// Fewer bytes than the descriptor's fixed header needs, or, for a string descriptor, fewer
    /// than its own `bLength`.
    Truncated,
    /// The bytes are not the descriptor they were asked for: the wrong type, a length field
    /// shorter than that type's fixed layout, or, for a string descriptor, an odd length.
    NotThatDescriptor,
    /// A descriptor inside a configuration has a length of zero or one, runs past
    /// `wTotalLength`, is an interface or endpoint descriptor too short for its layout, or is a
    /// lone byte left before `wTotalLength` with no room for a type. A configuration header whose
    /// own `bLength` runs past `wTotalLength` is malformed at offset 0. `offset` is the byte offset
    /// of the bad descriptor, for the bench transcript.
    #[non_exhaustive]
    Malformed {
        /// Byte offset of the bad descriptor within the configuration.
        offset: u16,
    },
    /// The buffer holds fewer bytes than the configuration's `wTotalLength`: the read was cut
    /// short, or the buffer it was read into is too small. Read the configuration again with a
    /// buffer of `total_length` bytes.
    #[non_exhaustive]
    Incomplete {
        /// How many bytes the buffer holds.
        received_bytes: u16,
        /// (`total_length`, `wTotalLength` in USB 2.0 Table 9-10): the configuration's length in
        /// bytes, as its header declares it.
        #[doc(alias = "wTotalLength")]
        total_length: u16,
    },
}

/// One line in lower case with no closing period, naming the field a variant carries, so a caller
/// can print the refusal on its own or after its own context.
impl core::fmt::Display for DescriptorError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Truncated => f.write_str("descriptor shorter than its fixed header"),
            Self::NotThatDescriptor => f.write_str("not the descriptor that was asked for"),
            Self::Malformed { offset } => {
                write!(
                    f,
                    "malformed descriptor at byte offset {offset} of the configuration"
                )
            }
            Self::Incomplete {
                received_bytes,
                total_length,
            } => write!(
                f,
                "configuration of {received_bytes} bytes is shorter than its total length of \
                 {total_length} bytes"
            ),
        }
    }
}

/// A refusal wraps no other error, so `source` is `None`.
impl core::error::Error for DescriptorError {}

/// **The device descriptor**, the fields a driver uses from it. Only [`DeviceDescriptor::parse`]
/// builds one, and a later release may add a field, so a pattern on it ends in `..`.
///
/// Each field names its offset in USB 2.0 Table 9-8, which USB 3.2 section 9.6.1 keeps. Bytes 0 and
/// 1, `bLength` and `bDescriptorType`, are checked by the parser and not kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct DeviceDescriptor {
    /// `bcdUSB`, bytes 2 and 3: the USB revision the device claims, in binary-coded decimal
    /// (0x0200 for 2.0).
    #[doc(alias = "bcdUSB")]
    pub usb_release_binary_coded_decimal: u16,
    /// `bDeviceClass`, byte 4. Zero means "each interface says for itself", which is what
    /// keyboards send.
    pub class: u8,
    /// `bDeviceSubClass`, byte 5, read with [`DeviceDescriptor::class`]: class 0xef with
    /// subclass 2 and protocol 1 says the configuration groups its interfaces with interface
    /// associations.
    pub subclass: u8,
    /// `bDeviceProtocol`, byte 6, read with [`DeviceDescriptor::class`] and
    /// [`DeviceDescriptor::subclass`].
    pub protocol: u8,
    /// (`control_packet_size_code`, `bMaxPacketSize0` at byte 7 of USB 2.0 Table 9-8): the control
    /// endpoint's packet size in bytes below `SuperSpeed`, and the exponent of it at `SuperSpeed`
    /// and above, so a code to interpret and carrying no unit. [`control_maximum_packet_bytes`]
    /// interprets it.
    #[doc(alias = "bMaxPacketSize0")]
    pub control_packet_size_code: u8,
    /// `idVendor`, bytes 8 and 9: the vendor identifier the USB Implementers Forum assigns.
    pub vendor: u16,
    /// `idProduct`, bytes 10 and 11: the product identifier the vendor assigns.
    pub product: u16,
    /// `bcdDevice`, bytes 12 and 13: the device's release number, in binary-coded decimal, as the
    /// vendor chose it.
    #[doc(alias = "bcdDevice")]
    pub device_release_binary_coded_decimal: u16,
    /// `iManufacturer`, byte 14: the index of the string descriptor naming the manufacturer, zero
    /// for none.
    #[doc(alias = "iManufacturer")]
    pub manufacturer_string_index: u8,
    /// `iProduct`, byte 15: the index of the string descriptor naming the product, zero for none.
    #[doc(alias = "iProduct")]
    pub product_string_index: u8,
    /// `iSerialNumber`, byte 16: the index of the string descriptor with the serial number, zero
    /// for none.
    #[doc(alias = "iSerialNumber")]
    pub serial_number_string_index: u8,
    /// `bNumConfigurations`, byte 17: how many configurations the device offers. Configuration
    /// index 0 is the first.
    pub configurations: u8,
}

impl DeviceDescriptor {
    /// Parse a device descriptor, all [`DEVICE_DESCRIPTOR_BYTES`] of it. A host that first reads
    /// only eight bytes, to learn the control endpoint's packet size, reads that with
    /// [`control_packet_size_code`].
    ///
    /// # Errors
    ///
    /// [`DescriptorError::Truncated`] when `bytes` holds fewer than [`DEVICE_DESCRIPTOR_BYTES`]
    /// bytes, and [`DescriptorError::NotThatDescriptor`] when `bDescriptorType` is not [`DEVICE`]
    /// or `bLength` is shorter than the layout.
    ///
    /// # Examples
    ///
    /// ```
    /// use universal_serial_bus_host::DescriptorError;
    /// use universal_serial_bus_host::descriptor::DeviceDescriptor;
    ///
    /// fn main() -> Result<(), DescriptorError> {
    ///     // A USB 2.0 device, vendor 0x0627, product 0x0001, a 64-byte control endpoint.
    ///     let bytes = [18, 1, 0, 2, 0, 0, 0, 64, 0x27, 0x06, 1, 0, 0, 0, 1, 2, 3, 1];
    ///     let device = DeviceDescriptor::parse(&bytes)?;
    ///     assert_eq!((device.vendor, device.product), (0x0627, 0x0001));
    ///     assert_eq!(DeviceDescriptor::parse(&bytes[..8]), Err(DescriptorError::Truncated));
    ///     Ok(())
    /// }
    /// ```
    pub fn parse(bytes: &[u8]) -> Result<DeviceDescriptor, DescriptorError> {
        if bytes.len() < DEVICE_DESCRIPTOR_BYTES {
            return Err(DescriptorError::Truncated);
        }
        if (bytes[0] as usize) < DEVICE_DESCRIPTOR_BYTES || bytes[1] != DEVICE {
            return Err(DescriptorError::NotThatDescriptor);
        }
        Ok(DeviceDescriptor {
            usb_release_binary_coded_decimal: u16::from_le_bytes([bytes[2], bytes[3]]),
            class: bytes[4],
            subclass: bytes[5],
            protocol: bytes[6],
            control_packet_size_code: bytes[7],
            vendor: u16::from_le_bytes([bytes[8], bytes[9]]),
            product: u16::from_le_bytes([bytes[10], bytes[11]]),
            device_release_binary_coded_decimal: u16::from_le_bytes([bytes[12], bytes[13]]),
            manufacturer_string_index: bytes[14],
            product_string_index: bytes[15],
            serial_number_string_index: bytes[16],
            configurations: bytes[17],
        })
    }
}

/// How many bytes of a device descriptor hold `bMaxPacketSize0`: it is byte 7, the last of the
/// eight that every control endpoint can carry in its first packet.
const CONTROL_PACKET_SIZE_CODE_BYTES: usize = 8;

/// **The control endpoint's packet size code from the first eight bytes of a device descriptor**
/// (`bMaxPacketSize0`, byte 7 of USB 2.0 Table 9-8). A host reads those eight bytes before it
/// knows the control endpoint's packet size, because every speed allows a packet of at least 8, and
/// [`DeviceDescriptor::parse`] refuses them because it needs all eighteen. This reads the one
/// field, after the same checks: enough bytes, the device descriptor's type, and a `bLength` that
/// claims the whole layout. [`control_maximum_packet_bytes`] turns the code into bytes.
///
/// # Errors
///
/// [`DescriptorError::Truncated`] when `bytes` holds fewer than eight bytes, and
/// [`DescriptorError::NotThatDescriptor`] when `bDescriptorType` is not [`DEVICE`] or `bLength` is
/// shorter than [`DEVICE_DESCRIPTOR_BYTES`].
///
/// # Examples
///
/// ```
/// use universal_serial_bus_host::DescriptorError;
/// use universal_serial_bus_host::descriptor::{Speed, control_maximum_packet_bytes};
/// use universal_serial_bus_host::descriptor::control_packet_size_code;
///
/// fn main() -> Result<(), DescriptorError> {
///     // The first eight bytes of a full-speed device's descriptor: a 64-byte control endpoint.
///     let first = [18, 1, 0, 2, 0, 0, 0, 64];
///     let code = control_packet_size_code(&first)?;
///     assert_eq!(control_maximum_packet_bytes(code, Speed::Full), Some(64));
///     assert_eq!(control_packet_size_code(&first[..7]), Err(DescriptorError::Truncated));
///     Ok(())
/// }
/// ```
pub fn control_packet_size_code(bytes: &[u8]) -> Result<u8, DescriptorError> {
    if bytes.len() < CONTROL_PACKET_SIZE_CODE_BYTES {
        return Err(DescriptorError::Truncated);
    }
    if (bytes[0] as usize) < DEVICE_DESCRIPTOR_BYTES || bytes[1] != DEVICE {
        return Err(DescriptorError::NotThatDescriptor);
    }
    Ok(bytes[7])
}

/// **The speed a device runs at**, in the USB specification's terms. It is USB vocabulary and not
/// a host controller's numbering: a host controller driver maps its own port speed onto it. A
/// later release may name another speed, so a `match` on it ends in a wildcard arm.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Speed {
    /// Low speed, 1.5 Mb/s (USB 2.0).
    Low,
    /// Full speed, 12 Mb/s (USB 2.0).
    Full,
    /// High speed, 480 Mb/s (USB 2.0).
    High,
    /// `SuperSpeed` or faster (USB 3.2), every speed at which `bMaxPacketSize0` is an exponent.
    Super,
}

/// **The control endpoint's packet size in bytes**, from `control_packet_size_code`, the
/// `bMaxPacketSize0` the device sent at byte 7 of its device descriptor. A host that has read only
/// the first eight bytes takes the code from [`control_packet_size_code`], and one that has read
/// all eighteen from [`DeviceDescriptor::control_packet_size_code`]. `None` for a code the
/// specification does not allow at `speed`.
///
/// Below `SuperSpeed` the code is the size (USB 2.0 section 9.6.1), and section 5.5.3 fixes which
/// sizes each speed allows: 8 at low speed, 8, 16, 32 or 64 at full speed, and 64 at high speed.
/// At `SuperSpeed` it is an exponent and must be 9, for 512 bytes (USB 3.2 section 9.6.1).
/// Refusing anything else matters because the host controller is told this number and sizes every
/// control transfer by it. Below `SuperSpeed`, OpenBSD's `usbd_new_device`
/// (`sys/dev/usb/usb_subr.c` at `openbsd/src@67bfa48e18f3f4f81c6fac4fde6b56b5a5ffc2c1`) also
/// refuses a low-speed device that declares anything but 8, and refuses any size other than 8, 16,
/// 32 or 64. It accepts any of those four at high speed, where this function accepts only 64, as
/// section 5.5.3 does. At `SuperSpeed` it reads the byte as an exponent too, but takes 0xff as 9
/// and accepts exponents 3 to 6; this function accepts only 9, as USB 3.2 does.
///
/// # Errors
///
/// `None` when `control_packet_size_code` is not a size (or, at `SuperSpeed`, an exponent) the
/// specification allows at `speed`.
///
/// # Examples
///
/// ```
/// use universal_serial_bus_host::descriptor::{Speed, control_maximum_packet_bytes};
///
/// assert_eq!(control_maximum_packet_bytes(64, Speed::Full), Some(64));
/// assert_eq!(control_maximum_packet_bytes(9, Speed::Super), Some(512));
/// assert_eq!(control_maximum_packet_bytes(16, Speed::Low), None); // low speed allows only 8
/// ```
pub fn control_maximum_packet_bytes(control_packet_size_code: u8, speed: Speed) -> Option<u16> {
    match (speed, control_packet_size_code) {
        (Speed::Low, 8) | (Speed::Full, 8 | 16 | 32 | 64) | (Speed::High, 64) => {
            Some(u16::from(control_packet_size_code))
        }
        (Speed::Super, 9) => Some(512),
        _ => None,
    }
}

/// **A string descriptor** (USB 2.0 section 9.6.7, Table 9-15 and Table 9-16): `bLength`,
/// `bDescriptorType` 3, then `bLength - 2` bytes of 16-bit little-endian code units. String
/// descriptor 0 holds the language identifiers the device offers (Table 9-15), and every other
/// index holds one string in UTF-16 (Table 9-16) in the language its request named. Only
/// [`StringDescriptor::parse`] builds one, so its bytes always hold an even number of code units
/// and nothing past `bLength`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StringDescriptor<'a> {
    /// The descriptor's code units, `bLength - 2` bytes, after its length and type.
    code_unit_bytes: &'a [u8],
}

impl<'a> StringDescriptor<'a> {
    /// Parse a string descriptor, all `bLength` bytes of it. A buffer longer than `bLength` is
    /// accepted and its tail ignored, since a host reads a string with a `wLength` of 255 before
    /// it knows how long the string is.
    ///
    /// # Errors
    ///
    /// [`DescriptorError::Truncated`] when `bytes` holds fewer than two bytes or fewer than its own
    /// `bLength`, and [`DescriptorError::NotThatDescriptor`] when `bDescriptorType` is not
    /// [`STRING`] or `bLength` is below two or odd.
    ///
    /// # Examples
    ///
    /// ```
    /// use universal_serial_bus_host::DescriptorError;
    /// use universal_serial_bus_host::descriptor::StringDescriptor;
    ///
    /// fn main() -> Result<(), DescriptorError> {
    ///     let languages = StringDescriptor::parse(&[4, 3, 0x09, 0x04])?;
    ///     assert_eq!(languages.code_units().collect::<Vec<u16>>(), [0x0409]); // English (United States)
    ///     let product = StringDescriptor::parse(&[8, 3, b'k', 0, b'e', 0, b'y', 0])?;
    ///     assert_eq!(product.decode_utf16().collect::<Result<String, _>>().ok().as_deref(), Some("key"));
    ///     assert_eq!(StringDescriptor::parse(&[8, 3, b'k', 0]), Err(DescriptorError::Truncated));
    ///     Ok(())
    /// }
    /// ```
    pub fn parse(bytes: &'a [u8]) -> Result<StringDescriptor<'a>, DescriptorError> {
        if bytes.len() < 2 {
            return Err(DescriptorError::Truncated);
        }
        let length = usize::from(bytes[0]);
        if length < 2 || length % 2 != 0 || bytes[1] != STRING {
            return Err(DescriptorError::NotThatDescriptor);
        }
        if bytes.len() < length {
            return Err(DescriptorError::Truncated);
        }
        Ok(StringDescriptor {
            code_unit_bytes: &bytes[2..length],
        })
    }

    /// The code units, in order: language identifiers in string descriptor 0, UTF-16 code units
    /// in any other.
    ///
    /// # Examples
    ///
    /// ```
    /// use universal_serial_bus_host::descriptor::StringDescriptor;
    ///
    /// # fn main() -> Result<(), universal_serial_bus_host::DescriptorError> {
    /// let languages = StringDescriptor::parse(&[6, 3, 0x09, 0x04, 0x07, 0x04])?;
    /// assert!(languages.code_units().eq([0x0409, 0x0407])); // English (United States), German
    /// # Ok(())
    /// # }
    /// ```
    pub fn code_units(&self) -> impl Iterator<Item = u16> + use<'a> {
        self.code_unit_bytes
            .chunks_exact(2)
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
    }

    /// The string, decoded from UTF-16 as [`core::char::decode_utf16`] decodes it: an unpaired
    /// surrogate is an error item, and the caller chooses whether to replace it.
    ///
    /// # Examples
    ///
    /// ```
    /// use universal_serial_bus_host::descriptor::StringDescriptor;
    ///
    /// # fn main() -> Result<(), universal_serial_bus_host::DescriptorError> {
    /// let product = StringDescriptor::parse(&[6, 3, b'O', 0, b'K', 0])?;
    /// let text: String = product.decode_utf16().map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER)).collect();
    /// assert_eq!(text, "OK");
    /// # Ok(())
    /// # }
    /// ```
    pub fn decode_utf16(
        &self,
    ) -> impl Iterator<Item = Result<char, core::char::DecodeUtf16Error>> + use<'a> {
        core::char::decode_utf16(self.code_units())
    }

    /// The first code unit, without walking the rest: the first language string descriptor 0
    /// lists, or `None` for a descriptor with no code units.
    pub(crate) fn first_code_unit(&self) -> Option<u16> {
        match self.code_unit_bytes {
            [low, high, ..] => Some(u16::from_le_bytes([*low, *high])),
            _ => None,
        }
    }
}

/// **The configuration descriptor's header**: how long the whole configuration is, and the value
/// `SET_CONFIGURATION` selects it with. Only [`ConfigurationHeader::parse`] builds one, and a later
/// release may add a field, so a pattern on it ends in `..`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct ConfigurationHeader {
    /// (`total_length`, `wTotalLength` in USB 2.0 Table 9-10): the bytes of the header plus every
    /// descriptor beneath it.
    #[doc(alias = "wTotalLength")]
    pub total_length: u16,
    /// `bNumInterfaces`.
    pub interfaces: u8,
    /// `bConfigurationValue`, the argument to `SET_CONFIGURATION`.
    pub value: u8,
    /// `bmAttributes`: bit 6 set for a device that powers itself in this configuration, bit 5 set
    /// for one that supports remote wakeup, bit 7 set as the specification requires.
    #[doc(alias = "bmAttributes")]
    pub attributes: u8,
    /// (`maximum_power_code`, `bMaxPower` in USB 2.0 Table 9-10): the most current the device draws
    /// from the bus in this configuration, in units of 2 milliamperes below `SuperSpeed` and of 8
    /// milliamperes at `SuperSpeed` and above (USB 3.2), so a code carrying no unit.
    #[doc(alias = "bMaxPower")]
    pub maximum_power_code: u8,
}

impl ConfigurationHeader {
    /// Parse the first [`CONFIGURATION_HEADER_BYTES`] bytes of a configuration descriptor.
    ///
    /// # Errors
    ///
    /// [`DescriptorError::Truncated`] when `bytes` holds fewer than [`CONFIGURATION_HEADER_BYTES`]
    /// bytes, and [`DescriptorError::NotThatDescriptor`] when `bDescriptorType` is not
    /// [`CONFIGURATION`] or `bLength` is shorter than the header.
    ///
    /// # Examples
    ///
    /// ```
    /// use universal_serial_bus_host::DescriptorError;
    /// use universal_serial_bus_host::descriptor::ConfigurationHeader;
    ///
    /// fn main() -> Result<(), DescriptorError> {
    ///     let header = ConfigurationHeader::parse(&[9, 2, 34, 0, 1, 1, 0, 0xa0, 50])?;
    ///     assert_eq!((header.total_length, header.interfaces, header.value), (34, 1, 1));
    ///     Ok(())
    /// }
    /// ```
    pub fn parse(bytes: &[u8]) -> Result<ConfigurationHeader, DescriptorError> {
        if bytes.len() < CONFIGURATION_HEADER_BYTES {
            return Err(DescriptorError::Truncated);
        }
        if (bytes[0] as usize) < CONFIGURATION_HEADER_BYTES || bytes[1] != CONFIGURATION {
            return Err(DescriptorError::NotThatDescriptor);
        }
        Ok(ConfigurationHeader {
            total_length: u16::from_le_bytes([bytes[2], bytes[3]]),
            interfaces: bytes[4],
            value: bytes[5],
            attributes: bytes[7],
            maximum_power_code: bytes[8],
        })
    }
}

/// **An interface descriptor** (USB 2.0 Table 9-12): one function of the device, its class triple,
/// and how many endpoints follow it. Only [`InterfaceDescriptor::parse`] and [`ConfigurationWalk`]
/// build one, and a later release may add a field, so a pattern on it ends in `..`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct InterfaceDescriptor {
    /// `bInterfaceNumber`: the interface's number, the `wIndex` of a request addressed to it.
    pub number: u8,
    /// `bAlternateSetting`. `SET_CONFIGURATION` selects alternate setting 0 of every interface.
    pub alternate_setting: u8,
    /// `bNumEndpoints`: how many endpoint descriptors the device says follow, endpoint 0 not
    /// counted. A walk reads the endpoints that do follow and does not trust this count.
    #[doc(alias = "bNumEndpoints")]
    pub endpoints: u8,
    /// `bInterfaceClass`, the class code the USB Implementers Forum assigns (3 for a human
    /// interface device, 8 for mass storage, 9 for a hub).
    pub class: u8,
    /// `bInterfaceSubClass`, read with [`InterfaceDescriptor::class`].
    pub subclass: u8,
    /// `bInterfaceProtocol`, read with [`InterfaceDescriptor::class`] and
    /// [`InterfaceDescriptor::subclass`].
    pub protocol: u8,
    /// `iInterface`: the index of the string descriptor naming the interface, zero for none.
    #[doc(alias = "iInterface")]
    pub string_index: u8,
}

impl InterfaceDescriptor {
    /// Parse an interface descriptor, all [`INTERFACE_DESCRIPTOR_BYTES`] of it.
    ///
    /// # Errors
    ///
    /// [`DescriptorError::Truncated`] when `bytes` holds fewer than [`INTERFACE_DESCRIPTOR_BYTES`]
    /// bytes, and [`DescriptorError::NotThatDescriptor`] when `bDescriptorType` is not
    /// [`INTERFACE`] or `bLength` is shorter than the layout.
    ///
    /// # Examples
    ///
    /// ```
    /// use universal_serial_bus_host::DescriptorError;
    /// use universal_serial_bus_host::descriptor::InterfaceDescriptor;
    ///
    /// fn main() -> Result<(), DescriptorError> {
    ///     // Interface 0, one endpoint, class 8 (mass storage), subclass 6, protocol 0x50.
    ///     let interface = InterfaceDescriptor::parse(&[9, 4, 0, 0, 1, 8, 6, 0x50, 0])?;
    ///     assert_eq!((interface.number, interface.class, interface.endpoints), (0, 8, 1));
    ///     assert_eq!(InterfaceDescriptor::parse(&[9, 4, 0]), Err(DescriptorError::Truncated));
    ///     Ok(())
    /// }
    /// ```
    pub fn parse(bytes: &[u8]) -> Result<InterfaceDescriptor, DescriptorError> {
        if bytes.len() < INTERFACE_DESCRIPTOR_BYTES {
            return Err(DescriptorError::Truncated);
        }
        if (bytes[0] as usize) < INTERFACE_DESCRIPTOR_BYTES || bytes[1] != INTERFACE {
            return Err(DescriptorError::NotThatDescriptor);
        }
        Ok(InterfaceDescriptor::from_layout(bytes))
    }

    /// Read the fields of bytes already checked to hold the layout.
    fn from_layout(bytes: &[u8]) -> InterfaceDescriptor {
        InterfaceDescriptor {
            number: bytes[2],
            alternate_setting: bytes[3],
            endpoints: bytes[4],
            class: bytes[5],
            subclass: bytes[6],
            protocol: bytes[7],
            string_index: bytes[8],
        }
    }
}

/// **How an endpoint moves data**: bits 1:0 of `bmAttributes` (USB 2.0 Table 9-13). The two bits
/// name all four, so a `match` on it needs no wildcard arm.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransferType {
    /// Control, as endpoint 0 is.
    Control,
    /// Isochronous: a guaranteed rate and no retry.
    Isochronous,
    /// Bulk: whatever bandwidth is left, with retry.
    Bulk,
    /// Interrupt: a bounded latency, polled at the endpoint's interval.
    Interrupt,
}

/// **An endpoint descriptor** (USB 2.0 Table 9-13): where one stream of data enters or leaves the
/// device. Only [`EndpointDescriptor::parse`] and [`ConfigurationWalk`] build one, and a later
/// release may add a field, so a pattern on it ends in `..`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct EndpointDescriptor {
    /// `bEndpointAddress`: the endpoint's number in bits 3:0 and its direction in bit 7 (`0x81`
    /// for endpoint 1 `IN`). The specification's reserved bits 6:4 are cleared.
    #[doc(alias = "bEndpointAddress")]
    pub number_and_direction: u8,
    /// `bmAttributes` as the device sent it: the transfer type in bits 1:0 and, for an
    /// isochronous endpoint, its synchronization and usage in bits 5:2.
    #[doc(alias = "bmAttributes")]
    pub attributes: u8,
    /// The packet size in bytes, bits 10:0 of `wMaxPacketSize`. Bits 12:11, the additional
    /// transactions a high-speed periodic endpoint makes per microframe, are not part of it.
    #[doc(alias = "wMaxPacketSize")]
    pub maximum_packet_bytes: u16,
    /// `bInterval` as the device sent it. What it means depends on the speed and the transfer
    /// type, which is the host controller driver's business.
    pub interval: u8,
}

impl EndpointDescriptor {
    /// Parse an endpoint descriptor, all [`ENDPOINT_DESCRIPTOR_BYTES`] of it.
    ///
    /// # Errors
    ///
    /// [`DescriptorError::Truncated`] when `bytes` holds fewer than [`ENDPOINT_DESCRIPTOR_BYTES`]
    /// bytes, and [`DescriptorError::NotThatDescriptor`] when `bDescriptorType` is not
    /// [`ENDPOINT`] or `bLength` is shorter than the layout.
    ///
    /// # Examples
    ///
    /// ```
    /// use universal_serial_bus_host::DescriptorError;
    /// use universal_serial_bus_host::descriptor::{EndpointDescriptor, TransferType};
    /// use universal_serial_bus_host::request::Direction;
    ///
    /// fn main() -> Result<(), DescriptorError> {
    ///     // Endpoint 2 `OUT`, bulk, 512 bytes.
    ///     let endpoint = EndpointDescriptor::parse(&[7, 5, 0x02, 2, 0, 2, 0])?;
    ///     assert_eq!(endpoint.number(), 2);
    ///     assert_eq!(endpoint.direction(), Direction::HostToDevice);
    ///     assert_eq!(endpoint.transfer_type(), TransferType::Bulk);
    ///     assert_eq!(endpoint.maximum_packet_bytes, 512);
    ///     Ok(())
    /// }
    /// ```
    pub fn parse(bytes: &[u8]) -> Result<EndpointDescriptor, DescriptorError> {
        if bytes.len() < ENDPOINT_DESCRIPTOR_BYTES {
            return Err(DescriptorError::Truncated);
        }
        if (bytes[0] as usize) < ENDPOINT_DESCRIPTOR_BYTES || bytes[1] != ENDPOINT {
            return Err(DescriptorError::NotThatDescriptor);
        }
        Ok(EndpointDescriptor::from_layout(bytes))
    }

    /// Read the fields of bytes already checked to hold the layout.
    fn from_layout(bytes: &[u8]) -> EndpointDescriptor {
        EndpointDescriptor {
            number_and_direction: bytes[2] & 0x8f,
            attributes: bytes[3],
            maximum_packet_bytes: u16::from_le_bytes([bytes[4], bytes[5]]) & 0x07ff,
            interval: bytes[6],
        }
    }

    /// The endpoint's number, 1 to 15 for an endpoint a descriptor may name (0 is the control
    /// endpoint, which has no descriptor).
    ///
    /// # Examples
    ///
    /// ```
    /// use universal_serial_bus_host::descriptor::EndpointDescriptor;
    ///
    /// # fn main() -> Result<(), universal_serial_bus_host::DescriptorError> {
    /// assert_eq!(EndpointDescriptor::parse(&[7, 5, 0x83, 3, 8, 0, 10])?.number(), 3);
    /// # Ok(())
    /// # }
    /// ```
    pub fn number(&self) -> u8 {
        self.number_and_direction & 0x0f
    }

    /// Which way the endpoint's data flows: `IN`, device to host, when bit 7 of the address is
    /// set.
    ///
    /// # Examples
    ///
    /// ```
    /// use universal_serial_bus_host::descriptor::EndpointDescriptor;
    /// use universal_serial_bus_host::request::Direction;
    ///
    /// # fn main() -> Result<(), universal_serial_bus_host::DescriptorError> {
    /// let endpoint = EndpointDescriptor::parse(&[7, 5, 0x81, 3, 8, 0, 10])?;
    /// assert_eq!(endpoint.direction(), Direction::DeviceToHost);
    /// # Ok(())
    /// # }
    /// ```
    pub fn direction(&self) -> Direction {
        if self.number_and_direction & 0x80 != 0 {
            Direction::DeviceToHost
        } else {
            Direction::HostToDevice
        }
    }

    /// How the endpoint moves data, from bits 1:0 of its attributes.
    ///
    /// # Examples
    ///
    /// ```
    /// use universal_serial_bus_host::descriptor::{EndpointDescriptor, TransferType};
    ///
    /// # fn main() -> Result<(), universal_serial_bus_host::DescriptorError> {
    /// let endpoint = EndpointDescriptor::parse(&[7, 5, 0x81, 3, 8, 0, 10])?;
    /// assert_eq!(endpoint.transfer_type(), TransferType::Interrupt);
    /// # Ok(())
    /// # }
    /// ```
    pub fn transfer_type(&self) -> TransferType {
        match self.attributes & 0x3 {
            0 => TransferType::Control,
            1 => TransferType::Isochronous,
            2 => TransferType::Bulk,
            _ => TransferType::Interrupt,
        }
    }
}

/// **The descriptors beneath a configuration header, one at a time**: each interface, endpoint,
/// class and vendor descriptor's bytes, length and type included, in the order the device sent
/// them. [`ConfigurationWalk`] reads each one it yields by its type; a caller that needs the raw
/// bytes, a class descriptor's say, walks with this one.
///
/// The walk begins after the configuration header's own `bLength`, so a header longer than nine
/// bytes skips what the device says it carries. It covers exactly `wTotalLength` bytes: a buffer
/// that holds fewer is refused before the walk begins, and bytes past `wTotalLength` are never
/// read. Every descriptor it yields holds at least its own two bytes of length and type, and an
/// interface or endpoint descriptor holds at least its fixed layout. A descriptor that breaks that
/// (a length of 0 or 1, one that runs past `wTotalLength`, an interface or endpoint too short for
/// its layout, or a lone byte before `wTotalLength`) is yielded as [`DescriptorError::Malformed`]
/// with its offset, and the walk ends there. The walk ends quietly only when the last descriptor
/// ends exactly at `wTotalLength`.
#[derive(Debug, Clone)]
pub struct Descriptors<'a> {
    configuration: &'a [u8],
    header: ConfigurationHeader,
    /// The offset of the next descriptor.
    at: usize,
    /// Set once the walk has ended, after a refusal or at the end of the bytes.
    done: bool,
}

impl<'a> Descriptors<'a> {
    /// Begin a walk over `configuration`, the configuration descriptor as the device sent it,
    /// all `wTotalLength` bytes of it.
    ///
    /// # Errors
    ///
    /// What [`ConfigurationHeader::parse`] refuses: [`DescriptorError::Truncated`] for fewer than
    /// [`CONFIGURATION_HEADER_BYTES`] bytes, and [`DescriptorError::NotThatDescriptor`] for bytes
    /// that are not a configuration header. Then [`DescriptorError::Incomplete`] when
    /// `configuration` holds fewer bytes than its `wTotalLength`. A descriptor beneath the header
    /// that is malformed is not refused here; the walk yields [`DescriptorError::Malformed`] when
    /// it reaches it.
    ///
    /// # Examples
    ///
    /// A caller looking for something other than a keyboard, here every endpoint address:
    ///
    /// ```
    /// use universal_serial_bus_host::DescriptorError;
    /// use universal_serial_bus_host::descriptor::{Descriptors, ENDPOINT};
    ///
    /// fn main() -> Result<(), DescriptorError> {
    ///     let configuration = [
    ///         9, 2, 25, 0, 1, 1, 0, 0xa0, 50, // configuration 1, 25 bytes
    ///         9, 4, 0, 0, 1, 3, 1, 2, 0, // interface 0: HID, boot, mouse
    ///         7, 5, 0x81, 3, 4, 0, 10, // endpoint 1 `IN`, interrupt, 4 bytes
    ///     ];
    ///     let mut endpoints = Vec::new();
    ///     for descriptor in Descriptors::new(&configuration)? {
    ///         let descriptor = descriptor?;
    ///         if descriptor[1] == ENDPOINT {
    ///             endpoints.push(descriptor[2]);
    ///         }
    ///     }
    ///     assert_eq!(endpoints, [0x81]);
    ///     Ok(())
    /// }
    /// ```
    pub fn new(configuration: &'a [u8]) -> Result<Descriptors<'a>, DescriptorError> {
        let header = ConfigurationHeader::parse(configuration)?;
        if configuration.len() < usize::from(header.total_length) {
            return Err(DescriptorError::Incomplete {
                // Shorter than a `u16` total, so it fits.
                received_bytes: u16::try_from(configuration.len()).unwrap_or(u16::MAX),
                total_length: header.total_length,
            });
        }
        Ok(Descriptors {
            configuration,
            header,
            at: usize::from(configuration[0]),
            done: false,
        })
    }

    /// The configuration's header, which the walk read first.
    ///
    /// # Examples
    ///
    /// ```
    /// use universal_serial_bus_host::DescriptorError;
    /// use universal_serial_bus_host::descriptor::Descriptors;
    ///
    /// fn main() -> Result<(), DescriptorError> {
    ///     let walk = Descriptors::new(&[9, 2, 9, 0, 0, 1, 0, 0x80, 50])?;
    ///     assert_eq!(walk.header().value, 1);
    ///     assert_eq!(walk.count(), 0); // a header with nothing beneath it
    ///     Ok(())
    /// }
    /// ```
    pub fn header(&self) -> ConfigurationHeader {
        self.header
    }

    /// End the walk with a refusal naming the descriptor at `at`.
    fn malformed(&mut self, at: usize) -> Option<Result<&'a [u8], DescriptorError>> {
        self.done = true;
        Some(Err(DescriptorError::Malformed {
            offset: u16::try_from(at).unwrap_or(u16::MAX),
        }))
    }
}

impl<'a> Iterator for Descriptors<'a> {
    type Item = Result<&'a [u8], DescriptorError>;

    fn next(&mut self) -> Option<Result<&'a [u8], DescriptorError>> {
        let configuration = self.configuration;
        // `new` refused a buffer shorter than this, so every byte below `total` is in the buffer.
        let total = usize::from(self.header.total_length);
        let at = self.at;
        if self.done || at == total {
            self.done = true;
            return None;
        }
        if at > total {
            // Only the header's own `bLength` can start the walk past the total.
            return self.malformed(0);
        }
        // A length byte with no type byte after it is refused here too: its length is either
        // below 2 or runs past the total.
        let len = usize::from(configuration[at]);
        if len < 2 || at + len > total {
            return self.malformed(at);
        }
        // A descriptor of a type a walk reads by its layout, too short for that layout, is
        // refused: skipping it would leave the previous interface open, and the endpoint that
        // follows would be read as that interface's.
        let layout = match configuration[at + 1] {
            INTERFACE => INTERFACE_DESCRIPTOR_BYTES,
            ENDPOINT => ENDPOINT_DESCRIPTOR_BYTES,
            _ => 2,
        };
        if len < layout {
            return self.malformed(at);
        }
        self.at = at + len;
        Some(Ok(&configuration[at..at + len]))
    }
}

impl core::iter::FusedIterator for Descriptors<'_> {}

/// **One descriptor of a configuration, read by its type**, as [`ConfigurationWalk`] yields it. A
/// later release may read another type, so a `match` on it ends in a wildcard arm.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum WalkedDescriptor<'a> {
    /// An interface descriptor. The endpoints that follow, up to the next interface descriptor,
    /// are this interface's.
    Interface(InterfaceDescriptor),
    /// An endpoint descriptor, with the interface it belongs to: the last interface descriptor
    /// before it.
    #[non_exhaustive]
    Endpoint {
        /// The interface the endpoint belongs to.
        interface_descriptor: InterfaceDescriptor,
        /// The endpoint itself.
        endpoint_descriptor: EndpointDescriptor,
    },
    /// Any other descriptor, its bytes whole, length and type included: a class descriptor (a
    /// human interface device's, a hub's), a vendor descriptor, an interface association, a
    /// `SuperSpeed` endpoint companion. An endpoint descriptor before the first interface belongs
    /// to no interface, and comes here too.
    Other(&'a [u8]),
}

/// **A configuration, walked one typed descriptor at a time**: the walk of [`Descriptors`], with
/// each interface and endpoint descriptor read into its fields and each endpoint paired with the
/// interface it belongs to. A device class module finds its interface on this walk, and a host
/// that enumerates any device reads every interface and endpoint the device offers from it.
///
/// It refuses what [`Descriptors`] refuses, at the same descriptor, and ends there.
#[derive(Debug, Clone)]
pub struct ConfigurationWalk<'a> {
    descriptors: Descriptors<'a>,
    /// The last interface descriptor the walk read, which owns the endpoints that follow it.
    interface: Option<InterfaceDescriptor>,
}

impl<'a> ConfigurationWalk<'a> {
    /// Begin a walk over `configuration`, the configuration descriptor as the device sent it,
    /// all `wTotalLength` bytes of it.
    ///
    /// # Errors
    ///
    /// What [`Descriptors::new`] refuses: [`DescriptorError::Truncated`],
    /// [`DescriptorError::NotThatDescriptor`] and [`DescriptorError::Incomplete`]. A malformed
    /// descriptor beneath the header is yielded as [`DescriptorError::Malformed`] when the walk
    /// reaches it.
    ///
    /// # Examples
    ///
    /// Every interface and its endpoints, here a mass-storage stick's:
    ///
    /// ```
    /// use universal_serial_bus_host::DescriptorError;
    /// use universal_serial_bus_host::descriptor::{ConfigurationWalk, TransferType, WalkedDescriptor};
    ///
    /// fn main() -> Result<(), DescriptorError> {
    ///     let configuration = [
    ///         9, 2, 32, 0, 1, 1, 0, 0x80, 50, // configuration 1, 32 bytes
    ///         9, 4, 0, 0, 2, 8, 6, 0x50, 0, // interface 0: mass storage, bulk only
    ///         7, 5, 0x81, 2, 0, 2, 0, // endpoint 1 `IN`, bulk, 512 bytes
    ///         7, 5, 0x02, 2, 0, 2, 0, // endpoint 2 `OUT`, bulk, 512 bytes
    ///     ];
    ///     let mut endpoints = Vec::new();
    ///     for descriptor in ConfigurationWalk::new(&configuration)? {
    ///         if let WalkedDescriptor::Endpoint {
    ///             interface_descriptor, endpoint_descriptor, ..
    ///         } = descriptor? {
    ///             assert_eq!(endpoint_descriptor.transfer_type(), TransferType::Bulk);
    ///             endpoints.push((interface_descriptor.number, endpoint_descriptor.number_and_direction));
    ///         }
    ///     }
    ///     assert_eq!(endpoints, [(0, 0x81), (0, 0x02)]);
    ///     Ok(())
    /// }
    /// ```
    pub fn new(configuration: &'a [u8]) -> Result<ConfigurationWalk<'a>, DescriptorError> {
        Ok(ConfigurationWalk {
            descriptors: Descriptors::new(configuration)?,
            interface: None,
        })
    }

    /// The configuration's header, which the walk read first.
    ///
    /// # Examples
    ///
    /// ```
    /// use universal_serial_bus_host::DescriptorError;
    /// use universal_serial_bus_host::descriptor::ConfigurationWalk;
    ///
    /// fn main() -> Result<(), DescriptorError> {
    ///     let walk = ConfigurationWalk::new(&[9, 2, 9, 0, 0, 2, 0, 0x80, 50])?;
    ///     assert_eq!(walk.header().value, 2);
    ///     Ok(())
    /// }
    /// ```
    pub fn header(&self) -> ConfigurationHeader {
        self.descriptors.header()
    }
}

impl<'a> Iterator for ConfigurationWalk<'a> {
    type Item = Result<WalkedDescriptor<'a>, DescriptorError>;

    fn next(&mut self) -> Option<Result<WalkedDescriptor<'a>, DescriptorError>> {
        let descriptor = match self.descriptors.next()? {
            Ok(descriptor) => descriptor,
            Err(refusal) => return Some(Err(refusal)),
        };
        // `Descriptors` yields an interface or endpoint descriptor only when it holds its layout.
        Some(Ok(match (descriptor[1], self.interface) {
            (INTERFACE, _) => {
                let interface = InterfaceDescriptor::from_layout(descriptor);
                self.interface = Some(interface);
                WalkedDescriptor::Interface(interface)
            }
            (ENDPOINT, Some(interface)) => WalkedDescriptor::Endpoint {
                interface_descriptor: interface,
                endpoint_descriptor: EndpointDescriptor::from_layout(descriptor),
            },
            _ => WalkedDescriptor::Other(descriptor),
        }))
    }
}

impl core::iter::FusedIterator for ConfigurationWalk<'_> {}

#[cfg(test)]
mod tests {
    extern crate std;
    use std::vec::Vec;

    use super::*;

    /// Each refusal prints one lower-case line with its field, and is a `core::error::Error`.
    #[test]
    fn each_refusal_prints_its_own_line_and_is_an_error() {
        use std::string::ToString;
        let cases = [
            (
                DescriptorError::Truncated,
                "descriptor shorter than its fixed header",
            ),
            (
                DescriptorError::NotThatDescriptor,
                "not the descriptor that was asked for",
            ),
            (
                DescriptorError::Malformed { offset: 18 },
                "malformed descriptor at byte offset 18 of the configuration",
            ),
            (
                DescriptorError::Incomplete {
                    received_bytes: 20,
                    total_length: 34,
                },
                "configuration of 20 bytes is shorter than its total length of 34 bytes",
            ),
        ];
        for (refusal, message) in cases {
            assert_eq!(refusal.to_string(), message);
            let error: &dyn core::error::Error = &refusal;
            assert!(error.source().is_none());
        }
    }

    /// QEMU's `usb-kbd` configuration, byte for byte as `hw/usb/dev-hid.c` builds it, which is the
    /// device the end-to-end gate types on.
    const QEMU_USB_KEYBOARD: [u8; 34] = [
        9, 2, 34, 0, 1, 1, 6, 0xa0, 50, // configuration
        9, 4, 0, 0, 1, 3, 1, 1, 0, // interface 0, HID boot keyboard
        9, 0x21, 0x11, 1, 0, 1, 0x22, 63, 0, // HID descriptor
        7, 5, 0x81, 3, 8, 0, 7, // endpoint 1 IN, interrupt, 8 bytes, bInterval 7
    ];

    /// Bytes past `wTotalLength` are not read: a buffer larger than the configuration walks only
    /// the configuration.
    #[test]
    fn bytes_past_the_total_length_are_not_read() {
        let mut configuration = [0u8; 40];
        configuration[..34].copy_from_slice(&QEMU_USB_KEYBOARD);
        configuration[34] = 0; // a zero length, which the walk would refuse if it read it
        assert_eq!(Descriptors::new(&configuration).unwrap().count(), 3);
    }

    /// One byte left before `wTotalLength`, too few for a length and a type, is refused with its
    /// offset rather than dropped; so is a header whose own `bLength` runs past the total.
    #[test]
    fn a_lone_trailing_byte_or_an_overlong_header_is_malformed() {
        let mut configuration = [0u8; 35];
        configuration[..34].copy_from_slice(&QEMU_USB_KEYBOARD);
        configuration[2] = 35;
        let mut walk = Descriptors::new(&configuration).unwrap();
        assert_eq!(walk.by_ref().take(3).filter(Result::is_ok).count(), 3);
        assert_eq!(
            walk.next(),
            Some(Err(DescriptorError::Malformed { offset: 34 }))
        );
        assert_eq!(walk.next(), None);

        let header = [12, 2, 9, 0, 0, 1, 0, 0x80, 50, 0, 0, 0];
        let mut walk = Descriptors::new(&header).unwrap();
        assert_eq!(
            walk.next(),
            Some(Err(DescriptorError::Malformed { offset: 0 }))
        );
        assert_eq!(walk.next(), None);
    }

    #[test]
    fn a_device_descriptor_parses_and_a_short_one_does_not() {
        // QEMU usb-kbd's device descriptor.
        let d = [
            18, 1, 0x00, 0x02, 0, 0, 0, 8, 0x27, 0x06, 0x01, 0x00, 0, 0, 1, 4, 11, 1,
        ];
        let device = DeviceDescriptor::parse(&d).unwrap();
        assert_eq!(device.usb_release_binary_coded_decimal, 0x0200);
        assert_eq!(device.control_packet_size_code, 8);
        assert_eq!((device.vendor, device.product), (0x0627, 0x0001));
        assert_eq!(device.configurations, 1);
        assert_eq!((device.class, device.subclass, device.protocol), (0, 0, 0));
        assert_eq!(device.device_release_binary_coded_decimal, 0x0000);
        assert_eq!(
            (
                device.manufacturer_string_index,
                device.product_string_index,
                device.serial_number_string_index
            ),
            (1, 4, 11)
        );
        assert_eq!(
            DeviceDescriptor::parse(&d[..8]),
            Err(DescriptorError::Truncated)
        );
        let mut wrong = d;
        wrong[1] = CONFIGURATION;
        assert_eq!(
            DeviceDescriptor::parse(&wrong),
            Err(DescriptorError::NotThatDescriptor)
        );
    }

    /// A device descriptor whose `bLength` is shorter than the layout is refused, however many
    /// bytes the buffer holds; a longer one (a future revision's) is read.
    #[test]
    fn a_device_descriptor_reads_its_own_length() {
        let mut d = [
            18, 1, 0x00, 0x02, 0, 0, 0, 8, 0x27, 0x06, 0x01, 0x00, 0, 0, 1, 4, 11, 1,
        ];
        d[0] = 17;
        assert_eq!(
            DeviceDescriptor::parse(&d),
            Err(DescriptorError::NotThatDescriptor)
        );
        d[0] = 20;
        assert!(DeviceDescriptor::parse(&d).is_ok());
    }

    /// Exactly the nine header bytes parse; a short `bLength` or a different type is not this
    /// descriptor.
    #[test]
    fn a_configuration_header_is_nine_bytes_of_type_two() {
        let header = ConfigurationHeader::parse(&QEMU_USB_KEYBOARD[..9]).unwrap();
        assert_eq!((header.total_length, header.value), (34, 1));
        assert_eq!((header.attributes, header.maximum_power_code), (0xa0, 50));
        let mut short = QEMU_USB_KEYBOARD;
        short[0] = 8;
        assert_eq!(
            ConfigurationHeader::parse(&short),
            Err(DescriptorError::NotThatDescriptor)
        );
        let mut long = QEMU_USB_KEYBOARD;
        long[0] = 10;
        assert!(ConfigurationHeader::parse(&long).is_ok());
        let mut other = QEMU_USB_KEYBOARD;
        other[1] = INTERFACE;
        assert_eq!(
            ConfigurationHeader::parse(&other),
            Err(DescriptorError::NotThatDescriptor)
        );
    }

    /// The walk yields each descriptor whole, in order, then ends; a caller can look for any
    /// interface with it.
    #[test]
    fn the_descriptors_are_walked_whole_and_in_order() {
        let mut walk = Descriptors::new(&QEMU_USB_KEYBOARD).unwrap();
        assert_eq!(walk.header().value, 1);
        assert_eq!(walk.next(), Some(Ok(&QEMU_USB_KEYBOARD[9..18])));
        assert_eq!(walk.next(), Some(Ok(&QEMU_USB_KEYBOARD[18..27])));
        assert_eq!(walk.next(), Some(Ok(&QEMU_USB_KEYBOARD[27..34])));
        assert_eq!(walk.next(), None);
        assert_eq!(walk.next(), None);
        assert_eq!(
            Descriptors::new(&QEMU_USB_KEYBOARD[..4]).err(),
            Some(DescriptorError::Truncated)
        );
    }

    /// A refusal names the offset and ends the walk.
    #[test]
    fn a_malformed_descriptor_ends_the_walk_with_its_offset() {
        let mut configuration = QEMU_USB_KEYBOARD;
        configuration[18] = 1;
        let mut walk = Descriptors::new(&configuration).unwrap();
        assert!(matches!(walk.next(), Some(Ok(_))));
        assert_eq!(
            walk.next(),
            Some(Err(DescriptorError::Malformed { offset: 18 }))
        );
        assert_eq!(walk.next(), None);
    }

    /// A two-byte descriptor that ends exactly at `wTotalLength` is still yielded, and a
    /// descriptor's layout is read from its type byte, not its length byte: a three-byte endpoint
    /// descriptor is refused even though a type of 3 would need only two bytes.
    #[test]
    fn the_walk_reads_to_the_last_byte_and_checks_the_layout_by_type() {
        let header = [9, 2, 11, 0, 1, 1, 0, 0xa0, 50];
        let mut configuration = [0u8; 11];
        configuration[..9].copy_from_slice(&header);
        configuration[9..].copy_from_slice(&[2, 0x30]);
        let mut walk = Descriptors::new(&configuration).unwrap();
        assert_eq!(walk.next(), Some(Ok(&configuration[9..11])));
        assert_eq!(walk.next(), None);

        let mut configuration = [0u8; 12];
        configuration[..9].copy_from_slice(&header);
        configuration[2] = 12;
        configuration[9..].copy_from_slice(&[3, ENDPOINT, 0x81]);
        let mut walk = Descriptors::new(&configuration).unwrap();
        assert_eq!(
            walk.next(),
            Some(Err(DescriptorError::Malformed { offset: 9 }))
        );
    }

    /// Each speed allows only its own sizes: a low-speed keyboard that declares 64, or a
    /// high-speed one that declares 8, is refused.
    #[test]
    fn the_control_packet_size_is_checked_against_the_speed() {
        assert_eq!(control_maximum_packet_bytes(8, Speed::Low), Some(8));
        assert_eq!(control_maximum_packet_bytes(64, Speed::Low), None);
        for size in [8, 16, 32, 64] {
            assert_eq!(
                control_maximum_packet_bytes(size, Speed::Full),
                Some(u16::from(size))
            );
        }
        assert_eq!(control_maximum_packet_bytes(64, Speed::High), Some(64));
        assert_eq!(control_maximum_packet_bytes(8, Speed::High), None);
        assert_eq!(control_maximum_packet_bytes(9, Speed::Super), Some(512));
        assert_eq!(control_maximum_packet_bytes(9, Speed::Full), None);
        assert_eq!(control_maximum_packet_bytes(0, Speed::Full), None);
        assert_eq!(control_maximum_packet_bytes(64, Speed::Super), None);
    }

    /// The first eight bytes of a device descriptor carry the control packet size code, read
    /// with the same checks as the whole descriptor.
    #[test]
    fn the_control_packet_size_code_is_read_from_eight_bytes() {
        let d = [
            18, 1, 0x00, 0x02, 0, 0, 0, 8, 0x27, 0x06, 0x01, 0x00, 0, 0, 1, 4, 11, 1,
        ];
        assert_eq!(control_packet_size_code(&d[..8]), Ok(8));
        assert_eq!(control_packet_size_code(&d), Ok(8));
        assert_eq!(
            control_packet_size_code(&d[..7]),
            Err(DescriptorError::Truncated)
        );
        let mut wrong = d;
        wrong[1] = CONFIGURATION;
        assert_eq!(
            control_packet_size_code(&wrong[..8]),
            Err(DescriptorError::NotThatDescriptor)
        );
        let mut short = d;
        short[0] = 17;
        assert_eq!(
            control_packet_size_code(&short[..8]),
            Err(DescriptorError::NotThatDescriptor)
        );
    }

    /// A string descriptor reads its code units up to its own length, and refuses a short buffer,
    /// an odd or too small length and another type.
    #[test]
    fn a_string_descriptor_reads_its_code_units_and_refuses_the_rest() {
        let product = StringDescriptor::parse(&[6, 3, b'O', 0, 0x3d, 0xd8, 0xff, 0xff]).unwrap();
        assert_eq!(product.code_units().collect::<Vec<u16>>(), [0x004f, 0xd83d]);
        assert_eq!(product.first_code_unit(), Some(0x004f));
        let decoded: Vec<_> = product.decode_utf16().map(|c| c.ok()).collect();
        assert_eq!(decoded, [Some('O'), None]);
        let empty = StringDescriptor::parse(&[2, 3]).unwrap();
        assert_eq!(empty.code_units().count(), 0);
        assert_eq!(empty.first_code_unit(), None);
        assert_eq!(
            StringDescriptor::parse(&[2]),
            Err(DescriptorError::Truncated)
        );
        assert_eq!(
            StringDescriptor::parse(&[4, 3, 9]),
            Err(DescriptorError::Truncated)
        );
        for refused in [[5, 3, 9, 4, 0], [0, 3, 9, 4, 0], [4, 2, 9, 4, 0]] {
            assert_eq!(
                StringDescriptor::parse(&refused),
                Err(DescriptorError::NotThatDescriptor)
            );
        }
    }

    /// The typed walk reads QEMU's keyboard as an interface, a class descriptor it does not
    /// read, and an endpoint paired with the interface.
    #[test]
    fn the_typed_walk_reads_each_interface_and_endpoint() {
        let walked: Vec<WalkedDescriptor<'_>> = ConfigurationWalk::new(&QEMU_USB_KEYBOARD)
            .unwrap()
            .map(Result::unwrap)
            .collect();
        let interface = InterfaceDescriptor {
            number: 0,
            alternate_setting: 0,
            endpoints: 1,
            class: 3,
            subclass: 1,
            protocol: 1,
            string_index: 0,
        };
        assert_eq!(
            walked,
            [
                WalkedDescriptor::Interface(interface),
                WalkedDescriptor::Other(&QEMU_USB_KEYBOARD[18..27]),
                WalkedDescriptor::Endpoint {
                    interface_descriptor: interface,
                    endpoint_descriptor: EndpointDescriptor {
                        number_and_direction: 0x81,
                        attributes: 3,
                        maximum_packet_bytes: 8,
                        interval: 7,
                    },
                },
            ]
        );
    }

    /// Each endpoint belongs to the last interface before it, and an endpoint before any
    /// interface belongs to none and is yielded whole as another descriptor.
    #[test]
    fn each_endpoint_is_paired_with_the_interface_before_it() {
        let configuration = [
            9, 2, 48, 0, 2, 1, 0, 0x80, 50, //
            7, 5, 0x83, 3, 8, 0, 10, // an endpoint before any interface
            9, 4, 0, 0, 1, 8, 6, 0x50, 0, // interface 0
            7, 5, 0x81, 2, 0, 2, 0, //
            9, 4, 1, 0, 1, 3, 0, 0, 0, // interface 1
            7, 5, 0x82, 3, 16, 0, 10, //
        ];
        let mut pairs = Vec::new();
        let mut others = 0;
        for descriptor in ConfigurationWalk::new(&configuration).unwrap() {
            match descriptor.unwrap() {
                WalkedDescriptor::Endpoint {
                    interface_descriptor: interface,
                    endpoint_descriptor: endpoint,
                } => pairs.push((interface.number, endpoint.number_and_direction)),
                WalkedDescriptor::Other(bytes) => {
                    assert_eq!(bytes, &configuration[9..16]);
                    others += 1;
                }
                WalkedDescriptor::Interface(_) => {}
            }
        }
        assert_eq!(pairs, [(0, 0x81), (1, 0x82)]);
        assert_eq!(others, 1);
    }

    /// The typed walk refuses what the raw walk refuses, at the same offset, and then ends.
    #[test]
    fn the_typed_walk_refuses_as_the_raw_walk_does() {
        let mut configuration = QEMU_USB_KEYBOARD;
        configuration[27] = 200;
        let mut walk = ConfigurationWalk::new(&configuration).unwrap();
        assert!(matches!(
            walk.next(),
            Some(Ok(WalkedDescriptor::Interface(_)))
        ));
        assert!(matches!(walk.next(), Some(Ok(WalkedDescriptor::Other(_)))));
        assert_eq!(
            walk.next(),
            Some(Err(DescriptorError::Malformed { offset: 27 }))
        );
        assert_eq!(walk.next(), None);
        assert_eq!(walk.header().value, 1);
        configuration[3] = 1;
        assert_eq!(
            ConfigurationWalk::new(&configuration).err(),
            Some(DescriptorError::Incomplete {
                received_bytes: 34,
                total_length: 0x122,
            })
        );
    }

    /// The interface and endpoint parsers refuse a short buffer, a wrong type and a short
    /// length, and the endpoint's fields drop the bits that are not theirs.
    #[test]
    fn the_interface_and_endpoint_parsers_refuse_and_mask() {
        assert_eq!(
            InterfaceDescriptor::parse(&[9, 4, 0, 0, 1, 3, 1, 1]),
            Err(DescriptorError::Truncated)
        );
        assert_eq!(
            InterfaceDescriptor::parse(&[9, 5, 0, 0, 1, 3, 1, 1, 0]),
            Err(DescriptorError::NotThatDescriptor)
        );
        assert_eq!(
            InterfaceDescriptor::parse(&[8, 4, 0, 0, 1, 3, 1, 1, 0]),
            Err(DescriptorError::NotThatDescriptor)
        );
        assert_eq!(
            EndpointDescriptor::parse(&[7, 5, 0x81, 3, 8, 0]),
            Err(DescriptorError::Truncated)
        );
        assert_eq!(
            EndpointDescriptor::parse(&[7, 4, 0x81, 3, 8, 0, 10]),
            Err(DescriptorError::NotThatDescriptor)
        );
        assert_eq!(
            EndpointDescriptor::parse(&[6, 5, 0x81, 3, 8, 0, 10]),
            Err(DescriptorError::NotThatDescriptor)
        );
        let endpoint = EndpointDescriptor::parse(&[7, 5, 0xf1, 0x0d, 0x00, 0x1c, 1]).unwrap();
        assert_eq!(endpoint.number_and_direction, 0x81);
        assert_eq!(endpoint.number(), 1);
        assert_eq!(endpoint.direction(), Direction::DeviceToHost);
        assert_eq!(endpoint.transfer_type(), TransferType::Isochronous);
        assert_eq!(endpoint.maximum_packet_bytes, 0x400);
        for (attributes, transfer_type) in [
            (0, TransferType::Control),
            (1, TransferType::Isochronous),
            (2, TransferType::Bulk),
            (3, TransferType::Interrupt),
        ] {
            let endpoint = EndpointDescriptor::parse(&[7, 5, 0x01, attributes, 8, 0, 0]).unwrap();
            assert_eq!(endpoint.transfer_type(), transfer_type);
            assert_eq!(endpoint.direction(), Direction::HostToDevice);
        }
    }
}
