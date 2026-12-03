//! Unit tests of the hub module.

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
    let mut bytes = [0u8; MAXIMUM_HUB_DESCRIPTOR_BYTES as usize];
    bytes[..3].copy_from_slice(&[
        MAXIMUM_HUB_DESCRIPTOR_BYTES as u8,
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
fn the_other_port_feature_requests_carry_their_selectors() {
    let cases: [(SetupPacket, &str); 4] = [
        (clear_port_power(port(3)), "23 01 0008 0003 0000"),
        (clear_port_enable(port(3)), "23 01 0001 0003 0000"),
        (set_port_suspend(port(3)), "23 03 0002 0003 0000"),
        (clear_port_suspend(port(3)), "23 01 0002 0003 0000"),
    ];
    for (packet, line) in cases {
        assert_eq!(packet.to_le_bytes(), usbmon_setup(line), "{line}");
    }
}

/// The depth goes in `wValue`, the only field that differs from one hub to the next.
#[test]
fn a_hub_is_told_each_depth_up_to_four_and_no_other() {
    let sent: Vec<_> = (0..=u8::MAX)
        .filter_map(set_hub_depth)
        .map(|packet| packet.to_le_bytes())
        .collect();
    let expected: Vec<_> = (0..=4)
        .map(|depth| usbmon_setup(&std::format!("20 0c {depth:04x} 0000 0000")))
        .collect();
    assert_eq!(sent, expected);
}

#[test]
fn the_raw_words_are_the_words_the_hub_sent() {
    let status = PortStatus::parse(&[0x03, 0x01, 0x12, 0x00]).unwrap();
    assert_eq!(
        (status.status_word(), status.change_word()),
        (0x0103, 0x0012)
    );
    let hub = HubStatus::parse(&[0x01, 0x00, 0x02, 0x00]).unwrap();
    assert_eq!((hub.status_word(), hub.change_word()), (1, 2));
    let hub = HubStatus::parse(&[0x02, 0x00, 0x01, 0x00]).unwrap();
    assert_eq!((hub.status_word(), hub.change_word()), (2, 1));
}

#[test]
fn the_requests_match_the_captured_setup_packets() {
    let cases: [(SetupPacket, &str); 7] = [
        (get_hub_descriptor(15), "a0 06 2900 0000 000f"),
        (get_hub_status(), "a0 00 0000 0000 0004"),
        (set_port_reset(port(3)), "23 03 0004 0003 0000"),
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
            set_port_power(port(number)).to_le_bytes(),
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
        clear_port_enable(two).to_le_bytes(),
        [0x23, 1, 1, 0, 2, 0, 0, 0]
    );
    assert_eq!(
        set_port_suspend(two).to_le_bytes(),
        [0x23, 3, 2, 0, 2, 0, 0, 0]
    );
    assert_eq!(
        clear_port_suspend(two).to_le_bytes(),
        [0x23, 1, 2, 0, 2, 0, 0, 0]
    );
    assert_eq!(
        clear_port_power(two).to_le_bytes(),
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
        get_hub_descriptor(MAXIMUM_HUB_DESCRIPTOR_BYTES).to_le_bytes(),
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
    for change in PortChange::DEFINED {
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
    for length in 0..STATUS_REPLY_BYTES {
        let bytes = [0x01, 0x01, 0x01, 0x00];
        let truncated = StatusReplyError::Truncated {
            received_bytes: length,
        };
        assert_eq!(PortStatus::parse(&bytes[..length]), Err(truncated));
        assert_eq!(HubStatus::parse(&bytes[..length]), Err(truncated));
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
                StatusReplyError::ReservedBits {
                    status_word: 0,
                    change_word: word
                }
            );
        }
        if let Err(refusal) = hub_status {
            assert_eq!(
                refusal,
                StatusReplyError::ReservedBits {
                    status_word: word,
                    change_word: 0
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
    let hub = HubDescriptor::parse(&[11, 0x29, 12, 0, 0, 1, 0, 0x03, 0xf1, 0xff, 0xff]).unwrap();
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
        StatusChangeBitmapError::Truncated {
            received_bytes: 1,
            bitmap_bytes: 2
        }
    );
    assert_eq!(
        hub.status_changes(&[]).unwrap_err(),
        StatusChangeBitmapError::Truncated {
            received_bytes: 0,
            bitmap_bytes: 2
        }
    );
    for bit in 1..8 {
        assert_eq!(
            hub.status_changes(&[0x00, 1 << bit]).unwrap_err(),
            StatusChangeBitmapError::PortPastCount {
                port: 8 + bit,
                ports: 8
            }
        );
    }
    // The lowest bit past the count is the one named.
    assert_eq!(
        hub.status_changes(&[0x00, 0xfe]).unwrap_err(),
        StatusChangeBitmapError::PortPastCount { port: 9, ports: 8 }
    );
    // Seven ports fill one byte, so no bit names a port past the count.
    assert_eq!(hub_of(7).status_changes(&[0xff]).unwrap().count(), 8);
    for ports in 1..7u8 {
        let hub = hub_of(ports);
        assert!(hub.status_changes(&[((2u16 << ports) - 1) as u8]).is_ok());
        assert_eq!(
            hub.status_changes(&[1 << (ports + 1)]).unwrap_err(),
            StatusChangeBitmapError::PortPastCount {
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

#[test]
fn the_status_reply_refusals_name_their_fact() {
    let cases = [
        (
            StatusReplyError::Truncated { received_bytes: 2 },
            "status reply of 2 bytes is shorter than its four bytes".to_string(),
        ),
        (
            StatusReplyError::ReservedBits {
                status_word: 0x0020,
                change_word: 0,
            },
            "status reply sets reserved bits: status 0x0020, change 0x0000".to_string(),
        ),
    ];
    for (refusal, text) in cases {
        assert_eq!(refusal.to_string(), text);
        assert!(core::error::Error::source(&refusal).is_none());
    }
}

#[test]
fn the_bitmap_refusals_name_their_fact() {
    let cases = [
        (
            StatusChangeBitmapError::Truncated {
                received_bytes: 1,
                bitmap_bytes: 2,
            },
            "status change bitmap of 1 bytes is shorter than the 2 bytes its ports need"
                .to_string(),
        ),
        (
            StatusChangeBitmapError::PortPastCount { port: 9, ports: 8 },
            "status change bitmap names port 9 of a hub with 8 ports".to_string(),
        ),
    ];
    for (refusal, text) in cases {
        assert_eq!(refusal.to_string(), text);
        assert!(core::error::Error::source(&refusal).is_none());
    }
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
            let bytes: &[u8] = match plan.action() {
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
            match plan.advance(bytes)? {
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
    let requests: Vec<SetupPacket> = power_on_all_ports(&hub).collect();
    assert_eq!(requests.len(), 4);
    for (n, request) in requests.iter().enumerate() {
        assert_eq!(*request, set_port_power(port(n as u8 + 1)));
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
    let mut steps = 0;
    let ended = loop {
        steps += 1;
        assert!(steps < 1000, "the plan never reset the port");
        let reply: &[u8] = match plan.action() {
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
        match plan.advance(reply).unwrap() {
            PortProgress::Continue(next) => plan = next,
            other => panic!("{other:?}"),
        }
    };
    assert_eq!(ended, 3, "the reset follows the third read, not the second");
    assert_eq!(waited, 2 * u32::from(CONNECTION_DEBOUNCE_MILLISECONDS));
}

/// The timings, written out so that a change to one is a change to this test as well:
/// `TATTDB` (USB 2.0 section 7.1.7.3), ten debounce intervals, the 500 milliseconds of the ten
/// reads of OpenBSD's `usbd_reset_port`, the shortest `TDRST` (section 7.1.7.5) and OpenBSD's
/// `USB_PORT_RESET_RECOVERY`.
#[test]
fn the_timings_are_those_their_sources_give() {
    assert_eq!(CONNECTION_DEBOUNCE_MILLISECONDS, 100);
    assert_eq!(CONNECTION_DEBOUNCE_TIMEOUT_MILLISECONDS, 10 * 100);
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
fn scripted(after_reset: &[&[[u8; 4]]]) -> (Result<PortProgress, PortConnectionError>, usize, u32) {
    let mut plan = PortConnection::new(port(1));
    let (mut resets, mut reads, mut waited) = (0usize, 0usize, 0u32);
    for _ in 0..1000 {
        let reply: [u8; 4];
        let bytes: &[u8] = match plan.action() {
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
        match plan.advance(bytes) {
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

/// A `C_PORT_RESET` read while `PORT_RESET` still reads set ends the reset all the same, as
/// OpenBSD's `usbd_reset_port` reads only the change bit: the bit is cleared once read, so a plan
/// that waited for `PORT_RESET` to fall would time out on an enabled port.
#[test]
fn a_reset_change_ends_the_reset_whatever_the_reset_bit_reads() {
    let (ended, resets, waited) = scripted(&[&[[0x13, 0x01, 0x10, 0]]]);
    assert_eq!(ended, Ok(PortProgress::Enabled { speed: Speed::Full }));
    assert_eq!(resets, 1);
    assert_eq!(
        waited,
        u32::from(CONNECTION_DEBOUNCE_MILLISECONDS)
            + u32::from(RESET_POLL_MILLISECONDS)
            + u32::from(RESET_RECOVERY_MILLISECONDS)
    );
    // The same read with the port not enabled is a failed reset: nothing later could end it.
    let (ended, resets, _) = scripted(&[&[[0x11, 0x01, 0x10, 0]]]);
    assert_eq!(ended, Err(PortConnectionError::NotEnabled));
    assert_eq!(resets, 1);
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
    let mut steps = 0;
    let ended = loop {
        steps += 1;
        assert!(steps < 1000, "the plan never ended");
        let reply: &[u8] = match plan.action() {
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
        match plan.advance(reply).unwrap() {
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
        let reply: &[u8] = match plan.action() {
            PortAction::Wait { milliseconds } => {
                waited += u32::from(milliseconds);
                &[]
            }
            PortAction::Request(packet) if packet.request == GET_STATUS => &[0x01, 0x01, 0x01, 0],
            PortAction::Request(packet) => {
                assert_ne!(packet.request, SET_FEATURE, "never reset");
                &[]
            }
        };
        match plan.advance(reply) {
            Ok(PortProgress::Continue(next)) => plan = next,
            other => break other,
        }
    };
    assert_eq!(ended, Err(PortConnectionError::ConnectionUnstable));
    assert_eq!(waited, u32::from(CONNECTION_DEBOUNCE_TIMEOUT_MILLISECONDS));
}

#[test]
fn a_reset_that_never_ends_times_out() {
    let mut hub = FakePort::new(0x0101, 0x0001);
    hub.reset_reads = u8::MAX;
    assert_eq!(
        hub.run(PortConnection::new(port(1))),
        Err(PortConnectionError::ResetTimedOut)
    );
    assert_eq!(
        hub.waited,
        u32::from(CONNECTION_DEBOUNCE_MILLISECONDS) + u32::from(RESET_TIMEOUT_MILLISECONDS)
    );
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

/// A port the hub disabled reports `C_PORT_ENABLE` with the port no longer enabled; the plan
/// clears the bit and hands the status back for the host to tear the device down.
#[test]
fn a_port_the_hub_disabled_is_reported_with_its_status() {
    let mut hub = FakePort::new(0x0101, 0x0002);
    let ended = hub
        .run(PortConnection::after_status_change(port(2)))
        .unwrap();
    assert!(matches!(ended, PortProgress::OtherChange(status)
        if status.has_changed(PortChange::Enable) && !status.is_enabled()));
    assert_eq!((hub.change, hub.resets, hub.waited), (0, 0, 0));
}

/// A change bit that is not a connection change is cleared and reported with the status, and the
/// port is not reset.
#[test]
fn a_change_without_a_connection_change_is_cleared_and_reported() {
    let mut hub = FakePort::new(0x0103, 0x0004 | 0x0008);
    let ended = hub
        .run(PortConnection::after_status_change(port(5)))
        .unwrap();
    assert!(matches!(ended, PortProgress::OtherChange(status)
        if status.has_changed(PortChange::Suspend) && status.has_changed(PortChange::OverCurrent)));
    assert_eq!((hub.change, hub.resets, hub.waited), (0, 0, 0));
}

#[test]
fn a_connection_change_reported_by_the_bitmap_brings_the_port_up() {
    let mut hub = FakePort::new(0x0101, 0x0001);
    assert_eq!(
        hub.run(PortConnection::after_status_change(port(5)))
            .unwrap(),
        PortProgress::Enabled { speed: Speed::Full }
    );
    let mut gone = FakePort::new(0x0100, 0x0001 | 0x0002);
    assert_eq!(
        gone.run(PortConnection::after_status_change(port(5)))
            .unwrap(),
        PortProgress::Empty
    );
    assert_eq!(gone.change, 0);
}

#[test]
fn a_refused_status_reply_ends_the_plan() {
    let plan = PortConnection::new(port(1));
    assert_eq!(
        plan.advance(&[1, 1]),
        Err(PortConnectionError::StatusReply(
            StatusReplyError::Truncated { received_bytes: 2 }
        ))
    );
    assert!(matches!(
        plan.advance(&[0x20, 0, 0, 0]),
        Err(PortConnectionError::StatusReply(
            StatusReplyError::ReservedBits { .. }
        ))
    ));
}

#[test]
fn each_refusal_prints_one_line() {
    for refusal in [
        PortConnectionError::StatusReply(StatusReplyError::Truncated { received_bytes: 0 }),
        PortConnectionError::NotPowered,
        PortConnectionError::ConnectionUnstable,
        PortConnectionError::ResetTimedOut,
        PortConnectionError::NotEnabled,
    ] {
        let line = refusal.to_string();
        assert!(!line.is_empty() && !line.contains('\n') && !line.ends_with('.'));
        assert!(core::error::Error::source(&refusal).is_none());
    }
    let truncated = StatusReplyError::Truncated { received_bytes: 3 };
    assert_eq!(
        PortConnectionError::from(truncated),
        PortConnectionError::StatusReply(truncated)
    );
    assert_eq!(
        PortConnectionError::from(truncated).to_string(),
        truncated.to_string()
    );
    assert_eq!(
        PortConnectionError::ConnectionUnstable.to_string(),
        "the connection did not hold still for 100 milliseconds in 1000 milliseconds"
    );
}
