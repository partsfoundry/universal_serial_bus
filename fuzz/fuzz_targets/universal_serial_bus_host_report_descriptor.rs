//! Fuzz the report descriptor parser with whatever a device chose to send.
//!
//! The input is one report descriptor, handed to the item reader and to the main item parser. The
//! crate's Kani harnesses prove both total, and the parser balanced, up to 8 bytes; a real
//! descriptor runs from about 50 bytes to a few kilobytes, with nested collections, pushed global
//! state and long lists of usages, which is what this target reaches (fuzz/README.md).

#![no_main]

use libfuzzer_sys::fuzz_target;
use universal_serial_bus_host::human_interface_device::{
    ItemType, MAXIMUM_COLLECTION_DEPTH, MainItem, items, main_items,
};

fuzz_target!(|data: &[u8]| {
    // The items tile the descriptor: each starts where the last ended, and a read without a
    // refusal ends at the last byte.
    let mut position = 0;
    let mut refused = false;
    for read in items(data) {
        match read {
            Ok(item) => {
                assert_eq!(item.offset, position);
                let header_bytes = if item.item_type == ItemType::Long {
                    3
                } else {
                    1
                };
                position += header_bytes + item.data.len();
            }
            Err(_) => refused = true,
        }
    }
    assert!(refused || position == data.len());

    // The parse closes every collection it opens and keeps within its bounds.
    let mut open = 0_usize;
    let mut refused = false;
    for parsed in main_items(data) {
        assert!(!refused);
        match parsed {
            Ok(MainItem::Collection { .. }) => {
                open += 1;
                assert!(open <= MAXIMUM_COLLECTION_DEPTH);
            }
            Ok(MainItem::EndCollection) => open = open.checked_sub(1).unwrap(),
            Ok(MainItem::Field(field)) => {
                // The usages count what they yield, and a jump lands where single steps do. A
                // range may name 65,536 usages, so the walk stops at the first few thousand.
                let (low, high) = field.usages().size_hint();
                assert_eq!(Some(low), high);
                let mut stepped = field.usages();
                for (index, usage) in field.usages().take(4096).enumerate() {
                    assert_eq!(field.usages().nth(index), Some(usage));
                    assert_eq!(stepped.next(), Some(usage));
                    assert_eq!(stepped.size_hint().0, low - index - 1);
                }
                if low <= 4096 {
                    assert_eq!(field.usages().count(), low);
                    assert_eq!(field.usages().nth(low), None);
                }
                assert_ne!(field.report_id, Some(0));
            }
            Ok(_) => {}
            Err(_) => refused = true,
        }
    }
    assert!(refused || open == 0);
});
