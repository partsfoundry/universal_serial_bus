use super::DescriptorError;
use super::boot_keyboard::{BootReport, KeyAction, changes};
use super::descriptor::{
    CLASS_HID, CONFIGURATION, ConfigurationHeader, Descriptors, DeviceDescriptor, ENDPOINT,
    INTERFACE, PROTOCOL_KEYBOARD, SUBCLASS_BOOT, control_packet_size_code, find_boot_keyboard,
};

/// Falsification: replayable `falsifications/verification.the_configuration_walk_is_total_and_accepts_only_an_interrupt_in.patch`
/// **The configuration walk never panics, and anything it accepts is a real interrupt `IN`
/// endpoint**, for every configuration of up to 25 bytes the solver can choose. This is the
/// one function in the driver that walks a device-supplied linked structure.
///
/// **25 and not 24 is the whole point of the bound.** The shortest configuration that can name
/// a keyboard endpoint is a 9-byte header, a 9-byte interface and a 7-byte endpoint, which is
/// 25 bytes. At 24 the walk could never reach an endpoint descriptor, so the three assertions
/// below were never evaluated and the harness proved only totality. Found by trying to
/// falsify it: a walk that accepted an `OUT` endpoint stayed green.
///
/// **The unwind bound of 11** covers the longest walk: after the 9-byte header, 16 bytes hold at
/// most eight descriptors of two bytes, and the call that ends the walk makes nine. Kani checks
/// the bound, so a walk that needed more would fail the proof rather than pass it unchecked.
#[kani::proof]
#[kani::unwind(11)]
fn the_configuration_walk_is_total_and_accepts_only_an_interrupt_in() {
    let bytes: [u8; 25] = kani::any();
    let len: usize = kani::any();
    kani::assume(len <= bytes.len());
    if let Ok(k) = find_boot_keyboard(&bytes[..len]) {
        assert!(k.endpoint & 0x80 != 0, "an IN endpoint");
        assert!(k.endpoint & 0x0f != 0, "never endpoint zero");
        assert!(
            k.maximum_packet_bytes >= 8,
            "a whole boot report fits one packet"
        );
    }
    // Not vacuous: some 25-byte configuration is accepted, so the assertions above are
    // evaluated on a real keyboard and not only on the refusals.
    kani::cover!(find_boot_keyboard(&bytes[..len]).is_ok());
}

/// Falsification: replayable `falsifications/verification.the_descriptor_walk_is_total_and_yields_whole_descriptors.patch`
/// **The descriptor walk never panics, and every descriptor it yields is whole**: it lies inside
/// the configuration and inside `wTotalLength`, its first byte is its own length, and an
/// interface or endpoint descriptor holds its fixed layout, so a caller may index it by that
/// layout. A walk begins only over a buffer that holds all of `wTotalLength`, and one that ends
/// without a refusal ends exactly at `wTotalLength`, so no descriptor and no trailing byte inside
/// the total is dropped unsaid. This is the guarantee every walk built on [`Descriptors`] reads
/// by, including [`find_boot_keyboard`]. The bound of 25 bytes and the unwind bound of 11 are the
/// first harness's, for the same reasons.
#[kani::proof]
#[kani::unwind(11)]
fn the_descriptor_walk_is_total_and_yields_whole_descriptors() {
    let bytes: [u8; 25] = kani::any();
    let len: usize = kani::any();
    kani::assume(len <= bytes.len());
    let configuration = &bytes[..len];
    if let Ok(mut walk) = Descriptors::new(configuration) {
        let total = usize::from(walk.header().total_length);
        assert!(
            len >= total,
            "a walk begins only over the whole configuration"
        );
        let mut end = usize::from(configuration[0]);
        loop {
            let descriptor = match walk.next() {
                Some(Ok(descriptor)) => descriptor,
                Some(Err(_)) => break,
                None => {
                    assert!(end == total, "a quiet end is at wTotalLength");
                    break;
                }
            };
            let at = descriptor.as_ptr() as usize - configuration.as_ptr() as usize;
            assert!(at == end, "each descriptor starts where the last one ended");
            end = at + descriptor.len();
            assert!(
                end <= len && end <= total,
                "inside the buffer and the total"
            );
            assert!(descriptor.len() >= 2, "it holds its length and type");
            assert!(
                usize::from(descriptor[0]) == descriptor.len(),
                "its first byte is its length"
            );
            let layout = match descriptor[1] {
                INTERFACE => 9,
                ENDPOINT => 7,
                _ => 2,
            };
            assert!(descriptor.len() >= layout, "it holds its fixed layout");
        }
    }
}

/// Falsification: replayable `falsifications/verification.the_header_parsers_are_total.patch`
/// **The device descriptor and configuration header parsers are total**, and so is the reader
/// of the control packet size code from a device descriptor's first eight bytes.
#[kani::proof]
fn the_header_parsers_are_total() {
    let bytes: [u8; 20] = kani::any();
    let len: usize = kani::any();
    kani::assume(len <= bytes.len());
    let _ = DeviceDescriptor::parse(&bytes[..len]);
    let _ = ConfigurationHeader::parse(&bytes[..len]);
    let _ = control_packet_size_code(&bytes[..len]);
}

/// Falsification: replayable `falsifications/verification.two_reports_produce_a_bounded_number_of_events.patch`
/// **Two reports a keystroke apart produce at most twenty events**: eight modifier changes and
/// six releases and six presses at the very most, so a driver's fixed buffer cannot overflow.
#[kani::proof]
#[kani::unwind(22)]
fn two_reports_produce_a_bounded_number_of_events() {
    let a: [u8; 8] = kani::any();
    let b: [u8; 8] = kani::any();
    if let (Some(a), Some(b)) = (BootReport::parse(&a), BootReport::parse(&b)) {
        let mut n = 0usize;
        for _ in changes(&a, &b) {
            n += 1;
        }
        assert!(n <= 20);
    }
}

/// Falsification: replayable `falsifications/verification.two_interfaces_are_walked_as_two.patch`
/// **Across two interfaces, the walk picks only a boot keyboard's interrupt `IN` endpoint, and a
/// refusal names a boot keyboard interface.** The fully symbolic harness above cannot reach a
/// second interface: that needs 41 bytes, a header, two interfaces and an endpoint after each,
/// and a symbolic byte string that long does not finish. This one fixes the shape instead. Every
/// descriptor's length and type byte is fixed, and every other byte is symbolic: the interface
/// numbers, alternate settings and class triples, and each endpoint's address, attributes,
/// packet size and interval. `wTotalLength` is symbolic up to 41, so the configuration may end
/// inside any descriptor, and the buffer is cut at a symbolic length, so a buffer shorter than
/// its total is in the proof too. The paths this reaches and the first harness does not are the three the
/// walk keeps state for: a boot interface left with no endpoint and then closed by the next
/// interface, a candidate replaced by a later interface, and an endpoint refused as too small
/// followed by one that is accepted. The `kani::cover!`s below say each is reached.
#[kani::proof]
#[kani::unwind(8)]
fn two_interfaces_are_walked_as_two() {
    const TOTAL: usize = 9 + 9 + 7 + 9 + 7;
    let mut bytes = [0u8; TOTAL];
    let total: u8 = kani::any();
    kani::assume(usize::from(total) <= TOTAL);
    let total_length = usize::from(total);
    bytes[..9].copy_from_slice(&[9, CONFIGURATION, total, 0, 2, 1, 0, 0xa0, 50]);
    let interfaces = [9, 25];
    for at in interfaces {
        let shape: [u8; 7] = kani::any();
        bytes[at] = 9;
        bytes[at + 1] = INTERFACE;
        bytes[at + 2..at + 9].copy_from_slice(&shape);
        let endpoint: [u8; 5] = kani::any();
        bytes[at + 9] = 7;
        bytes[at + 10] = ENDPOINT;
        bytes[at + 11..at + 16].copy_from_slice(&endpoint);
    }
    let len: usize = kani::any();
    kani::assume(len <= TOTAL);

    let is_boot = |at: usize| {
        bytes[at + 3] == 0
            && bytes[at + 5] == CLASS_HID
            && bytes[at + 6] == SUBCLASS_BOOT
            && bytes[at + 7] == PROTOCOL_KEYBOARD
    };
    let result = find_boot_keyboard(&bytes[..len]);
    if len < total_length && len >= 9 {
        assert!(
            result
                == Err(DescriptorError::Incomplete {
                    received_bytes: len as u16,
                    total_length: u16::from(total),
                }),
            "a buffer short of its total is refused whole"
        );
    }
    match result {
        Ok(k) => {
            assert!(k.endpoint & 0x80 != 0, "an IN endpoint");
            assert!(k.endpoint & 0x0f != 0, "never endpoint zero");
            assert!(
                k.maximum_packet_bytes >= 8,
                "a whole boot report fits one packet"
            );
            // The endpoint is one that follows a boot interface, and the interface named is that
            // one: a candidate never outlives the interface it was read from.
            assert!(
                interfaces.iter().any(|&at| {
                    is_boot(at)
                        && k.interface == bytes[at + 2]
                        && k.endpoint == bytes[at + 11] & 0x8f
                        && total_length >= at + 16
                }),
                "an endpoint of the boot interface it names"
            );
        }
        Err(DescriptorError::NoInterruptIn { interface }) => {
            assert!(
                interfaces.iter().any(|&at| {
                    is_boot(at) && interface == bytes[at + 2] && total_length >= at + 9
                }),
                "the refusal names a boot interface the configuration holds"
            );
        }
        Err(DescriptorError::PacketTooSmall {
            maximum_packet_bytes,
        }) => {
            assert!(
                maximum_packet_bytes < 8,
                "only a small packet is refused for its size"
            );
        }
        Err(_) => {}
    }
    // The three paths the first harness cannot reach.
    kani::cover!(
        is_boot(9)
            && !is_boot(25)
            && len == TOTAL
            && total_length == TOTAL
            && result
                == Err(DescriptorError::NoInterruptIn {
                    interface: bytes[11]
                }),
        "a boot interface with no usable endpoint, closed by a second interface"
    );
    kani::cover!(
        is_boot(9)
            && is_boot(25)
            && matches!(result, Ok(k) if k.interface == bytes[27] && bytes[27] != bytes[11]),
        "a first candidate replaced by a second"
    );
    kani::cover!(
        is_boot(9)
            && is_boot(25)
            && bytes[20] & 0x80 != 0
            && bytes[20] & 0x0f != 0
            && bytes[21] & 0x3 == 0x3
            && u16::from_le_bytes([bytes[22], bytes[23]]) & 0x07ff < 8
            && result.is_ok(),
        "an endpoint refused as too small, then one accepted"
    );
}

/// Falsification: replayable `falsifications/verification.two_reports_produce_their_events_in_order.patch`
/// **Two reports' events come in the promised order and say what changed**: first one event per
/// modifier that flipped, as usage 0xe0 plus its bit, each pressed when it is now held (its bit
/// set or its usage in a key slot); then releases, then presses, each a usage other than a
/// modifier held in exactly one of the two reports, pressed when it is the later one. Together with the bound of twenty this is the whole contract [`changes`]
/// documents. It does not prove the converse, that every usage which changed produces an event:
/// a usage reported twice in one report produces one event by design, and the unit tests pin it.
#[kani::proof]
#[kani::unwind(22)]
fn two_reports_produce_their_events_in_order() {
    let a: [u8; 8] = kani::any();
    let b: [u8; 8] = kani::any();
    let (Some(before), Some(after)) = (BootReport::parse(&a), BootReport::parse(&b)) else {
        return;
    };
    // Each event is checked as it arrives, so no loop runs over the events afterwards. A modifier
    // is held when its bit is set or its usage is in a key slot.
    let flipped = before.held_modifiers() ^ after.held_modifiers();
    let modifier_events = flipped.count_ones() as usize;
    let mut n = 0usize;
    let mut next_bit = 0usize;
    let mut pressing = false;
    for change in changes(&before, &after) {
        let usage = change.usage;
        let pressed = change.action == KeyAction::Press;
        if n < modifier_events {
            while next_bit < 8 && flipped & (1 << next_bit) == 0 {
                next_bit += 1;
            }
            assert!(next_bit < 8, "one event per flipped modifier");
            assert!(
                (usage, pressed)
                    == (
                        0xe0 + next_bit as u8,
                        after.held_modifiers() & (1 << next_bit) != 0
                    ),
                "modifiers first"
            );
            next_bit += 1;
        } else {
            assert!(pressed || !pressing, "every release before every press");
            pressing = pressed;
            let (from, other) = if pressed {
                (&after, &before)
            } else {
                (&before, &after)
            };
            assert!(
                !(0xe0..=0xe7).contains(&usage)
                    && from
                        .keys()
                        .iter()
                        .any(|&u| u != 0 && !other.keys().contains(&u) && u == usage),
                "a key other than a modifier, held in exactly one report"
            );
        }
        n += 1;
    }
    assert!(n >= modifier_events, "every flipped modifier has its event");
    assert!(n <= 20);
}
