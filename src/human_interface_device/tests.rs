//! The unit tests of the human interface device module: the interface match, the item reader,
//! the main item parser and its usages, against descriptors captured from QEMU's devices.

extern crate std;
use std::string::ToString;
use std::vec::Vec;

use super::{
    COLLECTION_APPLICATION, COLLECTION_PHYSICAL, FieldKind, HumanInterfaceDevice,
    HumanInterfaceDeviceError, ItemType, MAXIMUM_COLLECTION_DEPTH, MAXIMUM_SAVED_GLOBAL_STATES,
    MainItem, ReportDescriptorError, ReportField, Usage, find_human_interface_device,
    get_report_descriptor, items, main_items,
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
    0x05, 0x01, 0x09, 0x02, 0xa1, 0x01, 0x09, 0x01, 0xa1, 0x00, 0x05, 0x09, 0x19, 0x01, 0x29, 0x05,
    0x15, 0x00, 0x25, 0x01, 0x95, 0x05, 0x75, 0x01, 0x81, 0x02, 0x95, 0x01, 0x75, 0x03, 0x81, 0x01,
    0x05, 0x01, 0x09, 0x30, 0x09, 0x31, 0x09, 0x38, 0x15, 0x81, 0x25, 0x7f, 0x75, 0x08, 0x95, 0x03,
    0x81, 0x06, 0xc0, 0xc0,
];

/// QEMU's `usb-tablet` report descriptor, 74 bytes: absolute X and Y of 0 to 32767.
const TABLET_REPORT_DESCRIPTOR: [u8; 74] = [
    0x05, 0x01, 0x09, 0x02, 0xa1, 0x01, 0x09, 0x01, 0xa1, 0x00, 0x05, 0x09, 0x19, 0x01, 0x29, 0x05,
    0x15, 0x00, 0x25, 0x01, 0x95, 0x05, 0x75, 0x01, 0x81, 0x02, 0x95, 0x01, 0x75, 0x03, 0x81, 0x01,
    0x05, 0x01, 0x09, 0x30, 0x09, 0x31, 0x15, 0x00, 0x26, 0xff, 0x7f, 0x35, 0x00, 0x46, 0xff, 0x7f,
    0x75, 0x10, 0x95, 0x02, 0x81, 0x02, 0x05, 0x01, 0x09, 0x38, 0x15, 0x81, 0x25, 0x7f, 0x35, 0x00,
    0x45, 0x00, 0x75, 0x08, 0x95, 0x01, 0x81, 0x06, 0xc0, 0xc0,
];

/// QEMU's `usb-kbd` report descriptor, 63 bytes: modifiers, a reserved byte, five lights as
/// output, and six key slots.
const KEYBOARD_REPORT_DESCRIPTOR: [u8; 63] = [
    0x05, 0x01, 0x09, 0x06, 0xa1, 0x01, 0x75, 0x01, 0x95, 0x08, 0x05, 0x07, 0x19, 0xe0, 0x29, 0xe7,
    0x15, 0x00, 0x25, 0x01, 0x81, 0x02, 0x95, 0x01, 0x75, 0x08, 0x81, 0x01, 0x95, 0x05, 0x75, 0x01,
    0x05, 0x08, 0x19, 0x01, 0x29, 0x05, 0x91, 0x02, 0x95, 0x01, 0x75, 0x03, 0x91, 0x01, 0x95, 0x06,
    0x75, 0x08, 0x15, 0x00, 0x25, 0xff, 0x05, 0x07, 0x19, 0x00, 0x29, 0xff, 0x81, 0x00, 0xc0,
];

fn usage(page: u16, id: u16) -> Usage {
    Usage { page, id }
}

/// A field's usages, read to the end.
fn listed(field: &ReportField<'_>) -> Vec<Usage> {
    field.usages().collect()
}

/// Every main item, or the first refusal.
fn parse(report_descriptor: &[u8]) -> Result<Vec<MainItem<'_>>, ReportDescriptorError> {
    main_items(report_descriptor).collect()
}

/// The fields alone, of a descriptor that must parse.
fn fields(report_descriptor: &[u8]) -> Vec<ReportField<'_>> {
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
        Err(HumanInterfaceDeviceError::NoReportDescriptor { interface: 0 })
    );
    let mut empty_report = MOUSE_CONFIGURATION;
    empty_report[25] = 0;
    assert_eq!(
        find_human_interface_device(&empty_report),
        Err(HumanInterfaceDeviceError::NoReportDescriptor { interface: 0 })
    );
    let mut out_only = MOUSE_CONFIGURATION;
    out_only[29] = 0x01; // endpoint 1 OUT
    assert_eq!(
        find_human_interface_device(&out_only),
        Err(HumanInterfaceDeviceError::NoInterruptIn { interface: 0 })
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
    assert_eq!(
        listed(&buttons),
        (1..=5).map(|id| usage(9, id)).collect::<Vec<_>>()
    );
    assert!(buttons.is_variable() && !buttons.is_constant() && !buttons.is_relative());

    let padding = fields[1];
    assert!(padding.is_constant());
    assert_eq!((padding.report_size_bits, padding.report_count), (3, 1));
    assert_eq!(padding.usages().next(), None);

    let motion = fields[2];
    assert_eq!(
        listed(&motion),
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
    assert_eq!(listed(&position), [usage(1, 0x30), usage(1, 0x31)]);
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
    assert_eq!(listed(&wheel), [usage(1, 0x38)]);
    assert_eq!((wheel.logical_minimum, wheel.logical_maximum), (-127, 127));
    assert_eq!((wheel.physical_minimum, wheel.physical_maximum), (0, 0));
    assert!(wheel.is_relative());
}

#[test]
fn the_keyboard_report_descriptor_reads_its_lights_and_a_maximum_of_255() {
    let fields = fields(&KEYBOARD_REPORT_DESCRIPTOR);
    assert_eq!(fields.len(), 5);
    let modifiers = fields[0];
    let range = |page, ids: core::ops::RangeInclusive<u16>| -> Vec<Usage> {
        ids.map(|id| usage(page, id)).collect()
    };
    assert_eq!(listed(&modifiers), range(7, 0xe0..=0xe7));
    assert_eq!((modifiers.report_size_bits, modifiers.report_count), (1, 8));
    assert!(fields[1].is_constant());
    let lights = fields[2];
    assert_eq!(lights.kind, FieldKind::Output);
    assert_eq!(listed(&lights), range(8, 1..=5));
    assert_eq!(fields[3].kind, FieldKind::Output);
    assert!(fields[3].is_constant());
    let keys = fields[4];
    assert_eq!(keys.kind, FieldKind::Input);
    assert!(!keys.is_variable(), "an array of key slots");
    assert_eq!((keys.report_size_bits, keys.report_count), (8, 6));
    // `15 00 25 ff`: a minimum of 0 makes the one-byte maximum unsigned.
    assert_eq!((keys.logical_minimum, keys.logical_maximum), (0, 255));
    assert_eq!(listed(&keys), range(7, 0..=0xff));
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
    assert_eq!(read[2].to_u32(), Some(0xff00));
    assert_eq!(read[2].to_i32(), Some(-256));
    assert_eq!(read[3].to_u32(), Some(0x0403_0201));
    assert_eq!((read[4].item_type, read[4].tag), (ItemType::Long, 0x10));
    assert_eq!(read[5].item_type, ItemType::Reserved);
    assert_eq!(read[0].to_u32(), Some(0));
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
    assert_eq!(listed(&fields[0]), [usage(9, 1)]);
    assert_eq!((fields[0].report_size_bits, fields[0].report_count), (1, 3));
    assert_eq!(fields[0].report_id, Some(7));
    assert_eq!(listed(&fields[1]), [usage(1, 0x30)]);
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
        listed(&fields(&bytes)[0]),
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

    let pushes = [0xa4; MAXIMUM_SAVED_GLOBAL_STATES + 1];
    assert_eq!(
        refused(&pushes),
        TooManySavedGlobalStates {
            offset: MAXIMUM_SAVED_GLOBAL_STATES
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
    let mut balanced = [0xa4; MAXIMUM_SAVED_GLOBAL_STATES * 2];
    balanced[MAXIMUM_SAVED_GLOBAL_STATES..].fill(0xb4);
    assert_eq!(parse_len(&balanced), Some(0));
}

#[test]
fn the_review_probe_reads_eleven_values_from_two_ranges_in_order() {
    // Keyboard modifiers 0xe0 to 0xe7, then keys 0x04 to 0x06, in one field of eleven bits.
    let bytes = [
        0x05, 0x07, 0x19, 0xe0, 0x29, 0xe7, 0x19, 0x04, 0x29, 0x06, //
        0x75, 0x01, 0x95, 0x0b, 0x81, 0x02,
    ];
    let field = fields(&bytes)[0];
    let ids = [
        0xe0, 0xe1, 0xe2, 0xe3, 0xe4, 0xe5, 0xe6, 0xe7, 0x04, 0x05, 0x06,
    ];
    assert_eq!(listed(&field), ids.map(|id| usage(7, id)));
    for (value, id) in ids.into_iter().enumerate() {
        assert_eq!(
            field.usages().nth(value),
            Some(usage(7, id)),
            "value {value}"
        );
    }
    assert_eq!(field.usages().nth(11), None);
}

#[test]
fn single_usages_and_ranges_keep_their_order() {
    let bytes = [
        0x05, 0x01, // Generic Desktop
        0x09, 0x30, // X
        0x19, 0x40, 0x29, 0x42, // 0x40 to 0x42
        0x09, 0x31, // Y
        0x19, 0x38, 0x29, 0x38, // a range of one: Wheel
        0x0b, 0xe9, 0x00, 0x0c, 0x00, // Consumer, Volume Increment, with its own page
        0x79, 0x01, // String Index, between the usages and the main item
        0x75, 0x08, 0x95, 0x08, 0x81, 0x02, 0x09, 0x33, 0x81,
        0x02, // the next field starts with no usage of the last
    ];
    let fields = fields(&bytes);
    let first = fields[0];
    let expected = [
        usage(1, 0x30),
        usage(1, 0x40),
        usage(1, 0x41),
        usage(1, 0x42),
        usage(1, 0x31),
        usage(1, 0x38),
        usage(0x0c, 0xe9),
    ];
    assert_eq!(listed(&first), expected);
    for (index, expected) in expected.into_iter().enumerate() {
        assert_eq!(first.usages().nth(index), Some(expected));
        let mut rest = first.usages();
        assert_eq!(rest.nth(index), Some(expected));
        let left = expected_left(&first, index);
        assert_eq!(rest.size_hint(), (left, Some(left)));
        assert_eq!(rest.count(), left);
    }
    // Stepping in pieces lands where one step does.
    let mut steps = first.usages();
    assert_eq!(steps.nth(2), Some(usage(1, 0x41)));
    assert_eq!(steps.nth(1), Some(usage(1, 0x31)));
    assert_eq!(steps.next(), Some(usage(1, 0x38)));
    assert_eq!(steps.size_hint(), (1, Some(1)));
    assert_eq!(steps.nth(1), None);
    assert_eq!(steps.next(), None);
    assert_eq!(listed(&fields[1]), [usage(1, 0x33)]);
}

fn expected_left(field: &ReportField<'_>, index: usize) -> usize {
    field.usages().count() - index - 1
}

#[test]
fn a_field_carries_more_usages_than_any_fixed_list_and_a_whole_page_lazily() {
    // Forty single usages: past the 32 the parser once kept, and OpenBSD's 64 less 24.
    let mut bytes = Vec::from([0x05, 0x09]);
    for id in 1..=40 {
        bytes.extend_from_slice(&[0x09, id]);
    }
    bytes.extend_from_slice(&[0x75, 0x01, 0x95, 40, 0x81, 0x02]);
    let field = fields(&bytes)[0];
    assert_eq!(field.usages().size_hint(), (40, Some(40)));
    assert_eq!(
        listed(&field),
        (1..=40).map(|id| usage(9, id)).collect::<Vec<_>>()
    );

    // Every usage of a page, from one range of two two-byte ends.
    let whole = [
        0x06, 0x00, 0xff, 0x1a, 0x00, 0x00, 0x2a, 0xff, 0xff, 0x81, 0x00,
    ];
    let field = fields(&whole)[0];
    assert_eq!(field.usages().size_hint(), (65_536, Some(65_536)));
    assert_eq!(field.usages().nth(65_535), Some(usage(0xff00, 0xffff)));
    assert_eq!(field.usages().nth(0x1234), Some(usage(0xff00, 0x1234)));
    assert_eq!(field.usages().nth(65_536), None);
    let mut tail = field.usages();
    assert_eq!(tail.nth(65_534), Some(usage(0xff00, 0xfffe)));
    assert_eq!(tail.size_hint(), (1, Some(1)));
    assert_eq!(tail.next(), Some(usage(0xff00, 0xffff)));
    assert_eq!(tail.next(), None);
}

#[test]
fn four_byte_range_ends_carry_their_page_and_the_collection_takes_the_first_usage() {
    // Both ends extended, on the Consumer page, under a Generic Desktop main item.
    let both = [
        0x05, 0x01, 0x1b, 0xe9, 0x00, 0x0c, 0x00, 0x2b, 0xea, 0x00, 0x0c, 0x00, 0x81, 0x02,
    ];
    assert_eq!(
        listed(&fields(&both)[0]),
        [usage(0x0c, 0xe9), usage(0x0c, 0xea)]
    );
    // One end extended, matching the page in effect at the main item, set after the range.
    let mixed = [
        0x1b, 0xe9, 0x00, 0x0c, 0x00, 0x29, 0xea, 0x05, 0x0c, 0x81, 0x02,
    ];
    assert_eq!(
        listed(&fields(&mixed)[0]),
        [usage(0x0c, 0xe9), usage(0x0c, 0xea)]
    );
    let mixed = [
        0x05, 0x0c, 0x19, 0xe9, 0x2b, 0xea, 0x00, 0x0c, 0x00, 0x81, 0x02,
    ];
    assert_eq!(
        listed(&fields(&mixed)[0]),
        [usage(0x0c, 0xe9), usage(0x0c, 0xea)]
    );
    // Two mixed ranges on one page.
    let twice = [
        0x05, 0x0c, 0x19, 0x01, 0x2b, 0x01, 0x00, 0x0c, 0x00, //
        0x1b, 0x02, 0x00, 0x0c, 0x00, 0x29, 0x02, 0x81, 0x02,
    ];
    assert_eq!(listed(&fields(&twice)[0]), [usage(0x0c, 1), usage(0x0c, 2)]);

    // A collection's usage is the first of its local items, a range's start included.
    for (bytes, expected) in [
        (
            &[
                0x05, 0x01, 0x19, 0x02, 0x29, 0x03, 0x09, 0x06, 0xa1, 0x01, 0xc0,
            ][..],
            2,
        ),
        (
            &[
                0x05, 0x01, 0x09, 0x06, 0x19, 0x02, 0x29, 0x03, 0xa1, 0x01, 0xc0,
            ][..],
            6,
        ),
    ] {
        assert!(matches!(
            parse(bytes).unwrap()[0],
            MainItem::Collection { usage: Some(u), .. } if u == usage(1, expected)
        ));
    }
}

#[test]
fn every_malformed_usage_range_is_refused_where_it_goes_wrong() {
    use ReportDescriptorError::*;
    let refused = |bytes: &[u8]| parse(bytes).unwrap_err();
    // A maximum below its minimum, by one.
    assert_eq!(
        refused(&[0x19, 0x05, 0x29, 0x04, 0x81, 0x02]),
        UsageMaximumBelowMinimum { offset: 2 }
    );
    // A maximum equal to its minimum is a range of one, accepted.
    assert_eq!(
        listed(&fields(&[0x19, 0x05, 0x29, 0x05, 0x81, 0x02])[0]).len(),
        1
    );
    // A maximum with no minimum: alone, after a closed range, and before its minimum.
    assert_eq!(
        refused(&[0x29, 0x05, 0x81, 0x02]),
        UsageMaximumWithoutMinimum { offset: 0 }
    );
    assert_eq!(
        refused(&[0x19, 0x01, 0x29, 0x02, 0x29, 0x03, 0x81, 0x02]),
        UsageMaximumWithoutMinimum { offset: 4 }
    );
    assert_eq!(
        refused(&[0x29, 0x05, 0x19, 0x01, 0x81, 0x02]),
        UsageMaximumWithoutMinimum { offset: 0 }
    );
    // A minimum with no maximum: at a field, a collection, an end collection, before a
    // usage and before another minimum.
    assert_eq!(
        refused(&[0x09, 0x01, 0x19, 0x01, 0x81, 0x02]),
        UsageMinimumWithoutMaximum { offset: 2 }
    );
    assert_eq!(
        refused(&[0x19, 0x01, 0xa1, 0x01, 0xc0]),
        UsageMinimumWithoutMaximum { offset: 0 }
    );
    assert_eq!(
        refused(&[0xa1, 0x01, 0x19, 0x01, 0xc0]),
        UsageMinimumWithoutMaximum { offset: 2 }
    );
    assert_eq!(
        refused(&[0x19, 0x01, 0x09, 0x02, 0x29, 0x03, 0x81, 0x02]),
        UsageMinimumWithoutMaximum { offset: 0 }
    );
    assert_eq!(
        refused(&[0x19, 0x01, 0x19, 0x02, 0x29, 0x03, 0x81, 0x02]),
        UsageMinimumWithoutMaximum { offset: 0 }
    );
    // Ends on two pages: both extended, one extended against the page at the main item,
    // and two mixed ranges that each name a different page.
    assert_eq!(
        refused(&[0x1b, 0x01, 0, 0x0c, 0, 0x2b, 0x02, 0, 0x0d, 0, 0x81, 0x02]),
        UsageRangeAcrossPages { offset: 5 }
    );
    assert_eq!(
        refused(&[0x05, 0x01, 0x1b, 0x01, 0, 0x0c, 0, 0x29, 0x02, 0x81, 0x02]),
        UsageRangeAcrossPages { offset: 7 }
    );
    assert_eq!(
        refused(&[0x05, 0x01, 0x19, 0x01, 0x2b, 0x02, 0, 0x0c, 0, 0x81, 0x02]),
        UsageRangeAcrossPages { offset: 4 }
    );
    assert_eq!(
        refused(&[
            0x05, 0x0c, 0x19, 0x01, 0x2b, 0x02, 0, 0x0c, 0, //
            0x19, 0x03, 0x2b, 0x04, 0, 0x0d, 0, 0x81, 0x02,
        ]),
        UsageRangeAcrossPages { offset: 11 }
    );
    // A range below its minimum on a page of its own is refused for the order first.
    assert_eq!(
        refused(&[0x1b, 0x05, 0, 0x0c, 0, 0x2b, 0x04, 0, 0x0c, 0, 0x81, 0x02]),
        UsageMaximumBelowMinimum { offset: 5 }
    );
    // The parse ends at the refusal.
    let mut read = main_items(&[0x81, 0x02, 0x29, 0x01, 0x81, 0x02, 0x81, 0x02]);
    assert!(matches!(read.next(), Some(Ok(MainItem::Field(_)))));
    assert_eq!(
        read.next(),
        Some(Err(UsageMaximumWithoutMinimum { offset: 2 }))
    );
    assert_eq!(read.next(), None);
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
        HumanInterfaceDeviceError::NoReportDescriptor { interface: 2 }.to_string(),
        "human interface device interface 2 names no report descriptor"
    );
    assert_eq!(
        HumanInterfaceDeviceError::NoInterruptIn { interface: 3 }.to_string(),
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
            UsageMaximumWithoutMinimum { offset: 3 },
            "the usage maximum at byte 3 follows no usage minimum",
        ),
        (
            UsageMinimumWithoutMaximum { offset: 5 },
            "the usage minimum at byte 5 has no usage maximum after it",
        ),
        (
            UsageMaximumBelowMinimum { offset: 6 },
            "the usage maximum at byte 6 is below its usage minimum",
        ),
        (
            UsageRangeAcrossPages { offset: 7 },
            "the usage range ending at byte 7 spans two usage pages",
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
            TooManySavedGlobalStates { offset: 4 },
            "the push at byte 4 is past the 4 saved global states allowed",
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
