use super::DescriptorError;
use super::boot_keyboard::{
    BootKeyboardError, BootReport, CLASS_HUMAN_INTERFACE_DEVICE, KeyAction, Lights,
    PROTOCOL_KEYBOARD, SUBCLASS_BOOT, changes, find_boot_keyboard, set_lights,
};
use super::descriptor::{
    CONFIGURATION, ConfigurationHeader, ConfigurationWalk, Descriptors, DeviceDescriptor, ENDPOINT,
    EndpointDescriptor, INTERFACE, InterfaceDescriptor, Speed, WalkedDescriptor,
    control_packet_size_code,
};
use super::device_state::MAXIMUM_BUS_ADDRESS;
use super::enumeration::verification::{any_enumeration, any_speed};
use super::enumeration::{DEFAULT_BUS_ADDRESS, Enumeration, EnumerationProgress};
use super::hub::{
    CONNECTION_DEBOUNCE_MILLISECONDS, CONNECTION_DEBOUNCE_TIMEOUT_MILLISECONDS, HubDescriptor,
    HubStatus, Phase, PortAction, PortChange, PortConnection, PortProgress, PortStatus,
    RESET_POLL_MILLISECONDS, RESET_TIMEOUT_MILLISECONDS, Stage, StatusChange, find_hub,
};
use super::request::{DeviceStatus, EndpointStatus, SET_BUS_ADDRESS, SetupPacket};

/// Falsification: replayable `falsifications/verification.the_configuration_walk_is_total_and_pairs_each_endpoint_with_its_interface.patch`
/// **The typed configuration walk never panics, and pairs each endpoint with the last interface
/// before it**, for every configuration of up to 25 bytes the solver can choose. An endpoint
/// descriptor is yielded as an endpoint exactly when an interface came before it, and then
/// carries the interface the walk last yielded; an interface descriptor is never yielded as
/// another kind. Every endpoint has its reserved address bits cleared and a packet size inside
/// eleven bits. The bound of 25 bytes and the unwind bound of 11 are the next harness's, for the
/// same reasons: 25 bytes is the shortest configuration that holds an endpoint after an interface.
#[kani::proof]
#[kani::unwind(11)]
fn the_configuration_walk_is_total_and_pairs_each_endpoint_with_its_interface() {
    let bytes: [u8; 25] = kani::any();
    let len: usize = kani::any();
    kani::assume(len <= bytes.len());
    let Ok(walk) = ConfigurationWalk::new(&bytes[..len]) else {
        return;
    };
    let mut last: Option<InterfaceDescriptor> = None;
    let mut paired = false;
    for descriptor in walk {
        match descriptor {
            Ok(WalkedDescriptor::Interface(interface)) => last = Some(interface),
            Ok(WalkedDescriptor::Endpoint {
                interface_descriptor: interface,
                endpoint_descriptor: endpoint,
            }) => {
                assert!(last == Some(interface), "the last interface before it");
                assert!(
                    endpoint.number_and_direction & 0x70 == 0,
                    "reserved bits cleared"
                );
                assert!(endpoint.maximum_packet_bytes <= 0x07ff, "eleven bits");
                paired = true;
            }
            Ok(WalkedDescriptor::Other(other)) => {
                assert!(other[1] != INTERFACE, "an interface is read as one");
                assert!(
                    other[1] != ENDPOINT || last.is_none(),
                    "an endpoint after an interface is read as one"
                );
            }
            Err(_) => {}
        }
    }
    // Not vacuous: some 25-byte configuration yields an endpoint paired with its interface.
    kani::cover!(paired);
}

/// Falsification: replayable `falsifications/verification.the_boot_keyboard_match_is_total_and_accepts_only_an_interrupt_in.patch`
/// **The boot keyboard match never panics, and anything it accepts is a real interrupt `IN`
/// endpoint**, for every configuration of up to 25 bytes the solver can choose.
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
fn the_boot_keyboard_match_is_total_and_accepts_only_an_interrupt_in() {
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
/// by, including [`ConfigurationWalk`] and [`find_boot_keyboard`]. The bound of 25 bytes and the unwind bound of 11 are the
/// first two harnesses', for the same reasons.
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
/// **The device descriptor, configuration header, interface descriptor and endpoint descriptor
/// parsers are total**, and so is the reader of the control packet size code from a device
/// descriptor's first eight bytes.
#[kani::proof]
fn the_header_parsers_are_total() {
    let bytes: [u8; 20] = kani::any();
    let len: usize = kani::any();
    kani::assume(len <= bytes.len());
    let _ = DeviceDescriptor::parse(&bytes[..len]);
    let _ = ConfigurationHeader::parse(&bytes[..len]);
    let _ = control_packet_size_code(&bytes[..len]);
    let _ = InterfaceDescriptor::parse(&bytes[..len]);
    let _ = EndpointDescriptor::parse(&bytes[..len]);
}

/// The fixed shape of the two-interface harnesses: a header, then two interfaces with one
/// endpoint after each. Every length and type byte is fixed and every other byte is symbolic,
/// and `wTotalLength` is symbolic up to the whole shape. Returns the bytes and `wTotalLength`.
fn two_interface_configuration() -> ([u8; TWO_INTERFACES], u8) {
    let mut bytes = [0u8; TWO_INTERFACES];
    let total: u8 = kani::any();
    kani::assume(usize::from(total) <= TWO_INTERFACES);
    bytes[..9].copy_from_slice(&[9, CONFIGURATION, total, 0, 2, 1, 0, 0xa0, 50]);
    for at in INTERFACE_OFFSETS {
        let shape: [u8; 7] = kani::any();
        bytes[at] = 9;
        bytes[at + 1] = INTERFACE;
        bytes[at + 2..at + 9].copy_from_slice(&shape);
        let endpoint: [u8; 5] = kani::any();
        bytes[at + 9] = 7;
        bytes[at + 10] = ENDPOINT;
        bytes[at + 11..at + 16].copy_from_slice(&endpoint);
    }
    (bytes, total)
}

/// The length of the two-interface shape: a header, two interfaces and an endpoint after each.
const TWO_INTERFACES: usize = 9 + 9 + 7 + 9 + 7;
/// Where the two interfaces of the two-interface shape begin.
const INTERFACE_OFFSETS: [usize; 2] = [9, 25];

/// Falsification: replayable `falsifications/verification.two_interfaces_pair_their_own_endpoints.patch`
/// **Across two interfaces, each endpoint is paired with its own interface.** The fully symbolic
/// walk harness cannot reach a second interface: that needs 41 bytes, and a symbolic byte string
/// that long does not finish. This one fixes the shape instead (see
/// [`two_interface_configuration`]) and cuts the buffer at a symbolic length. Whatever the walk
/// yields before it refuses or ends is, in order, the first interface, its endpoint, the second
/// interface and its endpoint, each read from its own bytes.
#[kani::proof]
#[kani::unwind(8)]
fn two_interfaces_pair_their_own_endpoints() {
    let (bytes, _) = two_interface_configuration();
    let len: usize = kani::any();
    kani::assume(len <= TWO_INTERFACES);
    let Ok(walk) = ConfigurationWalk::new(&bytes[..len]) else {
        return;
    };
    let interface = |at: usize| InterfaceDescriptor::parse(&bytes[at..at + 9]).ok();
    let endpoint = |at: usize| EndpointDescriptor::parse(&bytes[at + 9..at + 16]).ok();
    let mut n = 0usize;
    for descriptor in walk {
        let Ok(descriptor) = descriptor else {
            break;
        };
        let at = INTERFACE_OFFSETS[n / 2];
        let expected = match (n % 2, interface(at), endpoint(at)) {
            (0, Some(interface), _) => Some(WalkedDescriptor::Interface(interface)),
            (1, Some(interface), Some(endpoint)) => Some(WalkedDescriptor::Endpoint {
                interface_descriptor: interface,
                endpoint_descriptor: endpoint,
            }),
            _ => None,
        };
        assert!(
            Some(descriptor) == expected,
            "each in its place, from its own bytes"
        );
        n += 1;
    }
    kani::cover!(n == 4, "both endpoints are paired");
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

/// Falsification: replayable `falsifications/verification.two_boot_keyboard_interfaces_are_matched_as_two.patch`
/// **Across two interfaces, the match picks only a boot keyboard's interrupt `IN` endpoint at
/// alternate setting 0, and a refusal names a boot keyboard interface.** The fully symbolic
/// match harness cannot reach a second interface, so this one uses the fixed shape of
/// [`two_interface_configuration`]: the interface numbers, alternate settings and class triples,
/// and each endpoint's address, attributes, packet size and interval are symbolic.
/// `wTotalLength` is symbolic up to 41, so the configuration may end inside any descriptor, and
/// the buffer is cut at a symbolic length, so a buffer shorter than its total is in the proof
/// too. The paths this reaches and the 25-byte harness does not are the three the match keeps
/// state for: a boot interface left with no endpoint and then closed by the next
/// interface, a candidate replaced by a later interface, and an endpoint refused as too small
/// followed by one that is accepted. The `kani::cover!`s below say each is reached.
#[kani::proof]
#[kani::unwind(8)]
fn two_boot_keyboard_interfaces_are_matched_as_two() {
    const TOTAL: usize = TWO_INTERFACES;
    let (bytes, total) = two_interface_configuration();
    let total_length = usize::from(total);
    let interfaces = INTERFACE_OFFSETS;
    let len: usize = kani::any();
    kani::assume(len <= TOTAL);

    let is_boot = |at: usize| {
        bytes[at + 3] == 0
            && bytes[at + 5] == CLASS_HUMAN_INTERFACE_DEVICE
            && bytes[at + 6] == SUBCLASS_BOOT
            && bytes[at + 7] == PROTOCOL_KEYBOARD
    };
    let result = find_boot_keyboard(&bytes[..len]);
    if len < total_length && len >= 9 {
        assert!(
            result
                == Err(BootKeyboardError::Descriptor(DescriptorError::Incomplete {
                    received_bytes: len as u16,
                    total_length: u16::from(total),
                })),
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
        Err(BootKeyboardError::NoInterruptIn { interface }) => {
            assert!(
                interfaces.iter().any(|&at| {
                    is_boot(at) && interface == bytes[at + 2] && total_length >= at + 9
                }),
                "the refusal names a boot interface the configuration holds"
            );
        }
        Err(BootKeyboardError::PacketTooSmall {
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
                == Err(BootKeyboardError::NoInterruptIn {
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
/// modifier held in exactly one of the two reports, pressed when it is the later one. Together
/// with the bound of twenty this is the whole contract [`changes`] documents. It does not prove the converse, that every usage which changed produces an event:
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
    let held_after = after.held_modifiers();
    let flipped = before.held_modifiers() ^ held_after;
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
                (usage, pressed) == (0xe0 + next_bit as u8, held_after & (1 << next_bit) != 0),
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

/// Falsification: replayable `falsifications/verification.the_lights_report_sets_one_bit_for_each_light.patch`
/// **The lights report sets exactly the bit of each light that is lit and leaves the three constant
/// bits zero, and the request that carries it is one byte of output report to the interface**, for
/// every combination of the five lights and every interface number.
#[kani::proof]
fn the_lights_report_sets_one_bit_for_each_light() {
    let lit: [bool; 5] = kani::any();
    let lights = Lights {
        num_lock: lit[0],
        caps_lock: lit[1],
        scroll_lock: lit[2],
        compose: lit[3],
        kana: lit[4],
    };
    let [report] = lights.to_le_bytes();
    let bit: u8 = kani::any();
    kani::assume(bit < 8);
    let want = bit < 5 && lit[bit as usize];
    assert!((report >> bit) & 1 == want as u8, "one bit for each light");

    let interface: u8 = kani::any();
    let packet = set_lights(interface).to_le_bytes();
    assert!(
        packet == [0x21, 0x09, 0x00, 0x02, interface, 0, 1, 0],
        "the packet section 7.2.2 lays out"
    );
    assert!(
        SetupPacket::parse(&packet) == Some(set_lights(interface)),
        "the packet reads back"
    );
}

/// Falsification: replayable `falsifications/verification.the_device_descriptor_parser_is_total_and_reads_each_field_from_its_byte.patch`
/// **The device descriptor parser never panics, accepts only a whole device descriptor, and reads
/// each field from the byte USB 2.0 Table 9-8 gives it**, for every input of up to 20 bytes the
/// solver can choose. Two bytes past the eighteen show that a longer reply is read from its start.
#[kani::proof]
fn the_device_descriptor_parser_is_total_and_reads_each_field_from_its_byte() {
    let bytes: [u8; 20] = kani::any();
    let len: usize = kani::any();
    kani::assume(len <= bytes.len());
    let Ok(device) = DeviceDescriptor::parse(&bytes[..len]) else {
        return;
    };
    assert!(len >= 18, "a whole device descriptor");
    assert!(bytes[0] >= 18 && bytes[1] == 1, "its length and type");
    let word = |at: usize| u16::from_le_bytes([bytes[at], bytes[at + 1]]);
    assert!(device.usb_release_binary_coded_decimal == word(2), "bcdUSB");
    assert!(device.class == bytes[4], "bDeviceClass");
    assert!(device.subclass == bytes[5], "bDeviceSubClass");
    assert!(device.protocol == bytes[6], "bDeviceProtocol");
    assert!(
        device.control_packet_size_code == bytes[7],
        "bMaxPacketSize0"
    );
    assert!(device.vendor == word(8), "idVendor");
    assert!(device.product == word(10), "idProduct");
    assert!(
        device.device_release_binary_coded_decimal == word(12),
        "bcdDevice"
    );
    assert!(
        device.manufacturer_string_index == bytes[14],
        "iManufacturer"
    );
    assert!(device.product_string_index == bytes[15], "iProduct");
    assert!(
        device.serial_number_string_index == bytes[16],
        "iSerialNumber"
    );
    assert!(device.configurations == bytes[17], "bNumConfigurations");
}

/// Falsification: replayable `falsifications/verification.the_enumeration_step_is_total.patch`
/// **Every step of the plan is total, and the plan ends.** From any plan at all (every stage,
/// every value in every field, reached by a run or not) and any reply of up to 20 bytes, the
/// step, its transfer and the taking of the reply never panic. A refusal names the step that was
/// pending. A plan that continues keeps its address, speed and string choice, and stands
/// strictly further on (its rank, 0 to 8, rises), so no run from [`Enumeration::new`] takes more
/// than nine steps. Twenty bytes hold the longest fixed reply, the device descriptor, and a
/// configuration of up to twenty bytes, so every step can succeed; the covers check that a step
/// continues and that one ends in a device.
///
/// **The unwind bound of 5** covers the plan's one loop, over the three strings, and its exit.
#[kani::proof]
#[kani::unwind(5)]
fn the_enumeration_step_is_total() {
    let enumeration = any_enumeration();
    let step = enumeration.step();
    // Built for its totality; the next harness checks where it goes.
    let _ = enumeration.transfer();
    let reply: [u8; 20] = kani::any();
    let len: usize = kani::any();
    kani::assume(len <= reply.len());
    match enumeration.advance(&reply[..len]) {
        Ok(EnumerationProgress::Continue(next)) => {
            assert!(
                next.rank() > enumeration.rank(),
                "every step moves the plan on"
            );
            assert!(
                next.bus_address() == enumeration.bus_address()
                    && next.speed() == enumeration.speed(),
                "the plan keeps its address and speed"
            );
            assert!(
                next.reads_strings() == enumeration.reads_strings(),
                "the plan keeps its choice of strings"
            );
            kani::cover!(true, "a step continues");
        }
        Ok(EnumerationProgress::Enumerated(device)) => {
            assert!(
                device.bus_address == enumeration.bus_address(),
                "the device has the plan's address"
            );
            assert!(
                enumeration.rank() >= 4,
                "a plan ends only once it has read the configuration"
            );
            kani::cover!(true, "a step ends in a device");
        }
        Err(refusal) => assert!(refusal.step == step, "the refusal names its step"),
    }
}

/// Falsification: replayable `falsifications/verification.no_request_reaches_a_nonzero_bus_address_before_it_is_assigned.patch`
/// **No request goes to any address but 0 before `SET_ADDRESS`, and none but the plan's after
/// it**, proven by induction over the steps. A plan begins only with an address from 1 to 127,
/// at rank 0, sending to address 0. From any plan at all with such an address: at rank 0 or 1
/// (before the device has its address) the transfer goes to address 0, and the one at rank 1 is
/// `SET_ADDRESS` carrying the plan's address; from rank 2 on the transfer goes to the plan's
/// address and is never `SET_ADDRESS`. A step keeps the address, and the rank rises
/// ([`the_enumeration_step_is_total`]), so `SET_ADDRESS` is issued once and nothing after it goes
/// to address 0. The unwind bound of 5 is the previous harness's.
#[kani::proof]
#[kani::unwind(5)]
fn no_request_reaches_a_nonzero_bus_address_before_it_is_assigned() {
    // The base: a plan begins only with an assignable address, at rank 0.
    let speed = any_speed();
    let bus_address: u8 = kani::any();
    match Enumeration::new(speed, bus_address) {
        Some(begun) => {
            assert!(
                bus_address != DEFAULT_BUS_ADDRESS && bus_address <= MAXIMUM_BUS_ADDRESS,
                "only an assignable address begins a plan"
            );
            assert!(
                begun.rank() == 0 && begun.bus_address() == bus_address,
                "a plan begins at its first step"
            );
        }
        None => assert!(
            bus_address == DEFAULT_BUS_ADDRESS || bus_address > MAXIMUM_BUS_ADDRESS,
            "every assignable address begins a plan"
        ),
    }

    // The step: any plan whose address is assignable.
    let enumeration = any_enumeration();
    let bus_address = enumeration.bus_address();
    kani::assume(bus_address != DEFAULT_BUS_ADDRESS && bus_address <= MAXIMUM_BUS_ADDRESS);
    let transfer = enumeration.transfer();
    let set_bus_address = transfer.setup_packet.request == SET_BUS_ADDRESS
        && transfer.setup_packet.request_type.get() == 0;
    if enumeration.rank() < 2 {
        assert!(
            transfer.bus_address == DEFAULT_BUS_ADDRESS,
            "address 0 before SET_ADDRESS"
        );
        assert!(
            set_bus_address == (enumeration.rank() == 1),
            "SET_ADDRESS is the second step"
        );
        if set_bus_address {
            assert!(
                transfer.setup_packet.value == u16::from(bus_address),
                "SET_ADDRESS carries the plan's address"
            );
        }
    } else {
        assert!(
            transfer.bus_address == bus_address,
            "the new address after SET_ADDRESS"
        );
        assert!(!set_bus_address, "SET_ADDRESS once");
    }
    let reply: [u8; 20] = kani::any();
    let len: usize = kani::any();
    kani::assume(len <= reply.len());
    if let Ok(EnumerationProgress::Continue(next)) = enumeration.advance(&reply[..len]) {
        assert!(
            next.bus_address() == bus_address,
            "a step keeps the address"
        );
        kani::cover!(next.rank() == 2, "a step reaches the new address");
    }
}

/// Falsification: replayable `falsifications/verification.a_host_controller_bus_address_step_is_taken_only_in_place_of_set_bus_address.patch`
/// **A host controller's own address step is taken only in place of `SET_ADDRESS`**, which
/// carries the induction of [`no_request_reaches_a_nonzero_bus_address_before_it_is_assigned`]
/// across it. From any plan at all and any address,
/// [`Enumeration::note_bus_address_assigned`] gives a plan only at rank 1 and only for an address
/// from 1 to 127. That plan stands at rank 2 with the reported address, the plan's speed and
/// string choice, and sends its next transfer to that address, never `SET_ADDRESS`. So a run that
/// takes the step sends to address 0 before it and to the reported address after it.
#[kani::proof]
fn a_host_controller_bus_address_step_is_taken_only_in_place_of_set_bus_address() {
    let enumeration = any_enumeration();
    let bus_address: u8 = kani::any();
    let assignable = bus_address != DEFAULT_BUS_ADDRESS && bus_address <= MAXIMUM_BUS_ADDRESS;
    match enumeration.note_bus_address_assigned(bus_address) {
        Some(addressed) => {
            assert!(
                enumeration.rank() == 1 && assignable,
                "only at SET_ADDRESS, and only for an assignable address"
            );
            assert!(
                addressed.rank() == 2 && addressed.bus_address() == bus_address,
                "the plan goes on at the reported address"
            );
            assert!(
                addressed.speed() == enumeration.speed()
                    && addressed.reads_strings() == enumeration.reads_strings(),
                "the plan keeps its speed and string choice"
            );
            let transfer = addressed.transfer();
            assert!(
                transfer.bus_address == bus_address
                    && !(transfer.setup_packet.request == SET_BUS_ADDRESS
                        && transfer.setup_packet.request_type.get() == 0),
                "the next transfer goes to the reported address and is not SET_ADDRESS"
            );
            kani::cover!(true, "the step is taken");
        }
        None => assert!(
            enumeration.rank() != 1 || !assignable,
            "the step is taken at SET_ADDRESS for every assignable address"
        ),
    }
}

/// Falsification: replayable `falsifications/verification.the_standard_status_parsers_are_total_and_read_only_defined_bits.patch`
/// **The device status and endpoint status parsers are total**, for every buffer of up to three
/// bytes the solver can choose. Each accepts a buffer of at least two bytes exactly when it sets
/// no reserved bit, and reads each flag from its own bit. The third byte is a tail the parsers
/// must ignore.
#[kani::proof]
fn the_standard_status_parsers_are_total_and_read_only_defined_bits() {
    let bytes: [u8; 3] = kani::any();
    let len: usize = kani::any();
    kani::assume(len <= bytes.len());
    let device = DeviceStatus::parse(&bytes[..len]);
    let endpoint = EndpointStatus::parse(&bytes[..len]);
    let whole = len >= 2 && bytes[1] == 0;
    assert!(device.is_ok() == (whole && bytes[0] < 32));
    assert!(endpoint.is_ok() == (whole && bytes[0] < 2));
    if let Ok(status) = device {
        assert!(status.is_self_powered() == (bytes[0] % 2 == 1));
        assert!(status.is_remote_wakeup_enabled() == (bytes[0] / 2 % 2 == 1));
        // Not vacuous: a device that may wake the host is read.
        kani::cover!(status.is_remote_wakeup_enabled());
    }
    if let Ok(status) = endpoint {
        assert!(status.is_halted() == (bytes[0] == 1));
        kani::cover!(status.is_halted());
    }
}

/// Falsification: replayable `falsifications/verification.the_hub_parsers_are_total.patch`
/// **The hub descriptor, port status and hub status parsers are total**, for every buffer of up
/// to 39 bytes the solver can choose. 39 is the header of 7 bytes and the longest
/// `DeviceRemovable` bitmap, 32 bytes for 255 ports, so every port count the hub can declare is
/// read against a buffer long enough to hold its bitmap and against every shorter one.
#[kani::proof]
fn the_hub_parsers_are_total() {
    let bytes: [u8; 39] = kani::any();
    let len: usize = kani::any();
    kani::assume(len <= bytes.len());
    let descriptor = HubDescriptor::parse(&bytes[..len]);
    let _ = PortStatus::parse(&bytes[..len]);
    let _ = HubStatus::parse(&bytes[..len]);
    // Not vacuous: the widest hub is read whole.
    kani::cover!(matches!(descriptor, Ok(hub) if hub.ports == 255));
}

/// Falsification: replayable `falsifications/verification.the_status_change_bitmap_names_no_port_past_the_count.patch`
/// **The status change bitmap reader never names a port past the hub's port count**, for every
/// hub of up to 15 ports and every bitmap of up to 3 bytes the solver can choose. What it names
/// is in ascending order, the hub first, and is every set bit of the bitmap's first
/// [`HubDescriptor::status_change_bytes`] bytes: none is dropped. 15 ports put the last port at
/// every place in its byte, in a bitmap of one byte and of two, and the third byte is a tail the
/// reader must ignore. A wider hub repeats the same byte arithmetic further along.
///
/// **The unwind bound of 18** covers the `for` loop over at most 16 changes, one for the hub and
/// one for each port, plus the call that ends it; the loop inside each call reads at most the
/// three bytes. Kani checks the bound.
#[kani::proof]
#[kani::unwind(18)]
fn the_status_change_bitmap_names_no_port_past_the_count() {
    let ports: u8 = kani::any();
    kani::assume((1..=15).contains(&ports));
    let hub = HubDescriptor::parse(&[11, 0x29, ports, 0, 0, 0, 0, 0, 0, 0, 0]).unwrap();
    let bitmap: [u8; 3] = kani::any();
    let len: usize = kani::any();
    kani::assume(len <= bitmap.len());
    let Ok(changes) = hub.status_changes(&bitmap[..len]) else {
        return;
    };
    let mut last: Option<u8> = None;
    let mut named: u32 = 0;
    let mut reached_last_port = false;
    for change in changes {
        let number = match change {
            StatusChange::Hub => 0,
            StatusChange::Port(port) => port.get(),
        };
        assert!(number <= ports, "never a port past the count");
        assert!(
            last.is_none_or(|last| last < number),
            "ascending, each once"
        );
        last = Some(number);
        named += 1;
        reached_last_port |= number == ports;
    }
    let set: u32 = bitmap[..hub.status_change_bytes()]
        .iter()
        .map(|byte| byte.count_ones())
        .sum();
    assert!(named == set, "every set bit is named");
    // Not vacuous: a change on the last port is read.
    kani::cover!(reached_last_port);
}

/// Falsification: replayable `falsifications/verification.the_hub_match_is_total_and_accepts_only_an_interrupt_in.patch`
/// **The hub match never panics, and anything it accepts is an interrupt `IN` endpoint that can
/// carry a bitmap**, for every configuration of up to 25 bytes the solver can choose. The bound
/// of 25 bytes and the unwind bound of 11 are those of
/// `the_boot_keyboard_match_is_total_and_accepts_only_an_interrupt_in`, for the same reasons: 25
/// bytes is the shortest configuration that holds an endpoint after an interface.
#[kani::proof]
#[kani::unwind(11)]
fn the_hub_match_is_total_and_accepts_only_an_interrupt_in() {
    let bytes: [u8; 25] = kani::any();
    let len: usize = kani::any();
    kani::assume(len <= bytes.len());
    let found = find_hub(&bytes[..len]);
    if let Ok(hub) = found {
        assert!(hub.endpoint & 0x80 != 0, "an IN endpoint");
        assert!(hub.endpoint & 0x0f != 0, "never endpoint zero");
        assert!(hub.maximum_packet_bytes >= 1, "room for a bitmap");
    }
    // Not vacuous: some 25-byte configuration is accepted.
    kani::cover!(found.is_ok());
}

/// A phase whose counters hold what the plan's own steps can give them. A debounce's time is a
/// whole number of debounce intervals no longer than its timeout. A reset's time is a whole
/// number of polls, from one poll to its timeout.
fn any_phase() -> Phase {
    match kani::any::<u8>() % 3 {
        0 => Phase::Changed,
        1 => {
            let intervals: u16 = kani::any();
            kani::assume(
                intervals
                    <= CONNECTION_DEBOUNCE_TIMEOUT_MILLISECONDS / CONNECTION_DEBOUNCE_MILLISECONDS,
            );
            Phase::Debounce {
                elapsed: intervals * CONNECTION_DEBOUNCE_MILLISECONDS,
                connected: kani::any(),
            }
        }
        _ => {
            let polls: u16 = kani::any();
            kani::assume(
                (1..=RESET_TIMEOUT_MILLISECONDS / RESET_POLL_MILLISECONDS).contains(&polls),
            );
            Phase::Resetting {
                elapsed: polls * RESET_POLL_MILLISECONDS,
            }
        }
    }
}

/// Whether a phase's counters hold what [`any_phase`] allows.
fn phase_in_bounds(phase: Phase) -> bool {
    match phase {
        Phase::Changed => true,
        Phase::Debounce { elapsed, .. } => {
            elapsed <= CONNECTION_DEBOUNCE_TIMEOUT_MILLISECONDS
                && elapsed % CONNECTION_DEBOUNCE_MILLISECONDS == 0
        }
        Phase::Resetting { elapsed } => {
            (RESET_POLL_MILLISECONDS..=RESET_TIMEOUT_MILLISECONDS).contains(&elapsed)
                && elapsed % RESET_POLL_MILLISECONDS == 0
        }
    }
}

/// Whether a stage is one the plan can stand in: its phase in bounds, and a change bit to clear
/// only when the status reported it.
fn stage_in_bounds(stage: Stage) -> bool {
    match stage {
        Stage::ReadStatus(phase) | Stage::Wait { phase, .. } => phase_in_bounds(phase),
        Stage::Clear {
            pending,
            status,
            phase,
        } => {
            pending != 0
                && pending & !0x1f == 0
                && PortChange::DEFINED
                    .iter()
                    .enumerate()
                    .all(|(bit, &change)| pending & (1 << bit) == 0 || status.has_changed(change))
                && phase_in_bounds(phase)
        }
        Stage::Reset | Stage::Recover { .. } => true,
    }
}

/// Falsification: replayable `falsifications/verification.a_hub_port_step_is_total_and_stays_in_bounds.patch`
/// **One step of the hub port plan never panics and keeps the plan in bounds**, from every stage
/// the plan can stand in and for every reply of up to four bytes the solver can choose. The
/// counters never overflow, never pass their timeouts and stay whole multiples of their step. A
/// change bit is cleared only when the port reported it, and every request goes to the plan's own
/// port. Every wait is at least a millisecond. The port is reset only after a status read showed
/// a device connected to a powered port. [`PortConnection::new`] and [`PortConnection::after_status_change`]
/// start in bounds, so by induction every run of the plan stays in bounds. The harness does not
/// prove that a run ends: a hub that reports a new connection during each reset keeps the plan
/// going, as it should.
///
/// **The unwind bound of 7** covers the walks over the five change bits in `stage_in_bounds`,
/// plus the call that ends each; one step of the plan runs no loop. Kani checks the bound.
#[kani::proof]
#[kani::unwind(7)]
fn a_hub_port_step_is_total_and_stays_in_bounds() {
    let port: core::num::NonZeroU8 = kani::any();
    let stage = match kani::any::<u8>() % 5 {
        0 => Stage::ReadStatus(any_phase()),
        1 => {
            let bytes: [u8; 4] = kani::any();
            let Ok(status) = PortStatus::parse(&bytes) else {
                return;
            };
            let pending: u16 = kani::any();
            Stage::Clear {
                pending,
                status,
                phase: any_phase(),
            }
        }
        2 => Stage::Wait {
            milliseconds: kani::any(),
            phase: any_phase(),
        },
        3 => Stage::Reset,
        _ => Stage::Recover {
            speed: match kani::any::<u8>() % 3 {
                0 => Speed::Low,
                1 => Speed::Full,
                _ => Speed::High,
            },
        },
    };
    kani::assume(stage_in_bounds(stage));
    let plan = PortConnection { port, stage };
    let reply: [u8; 4] = kani::any();
    let len: usize = kani::any();
    kani::assume(len <= reply.len());
    // The status the step decides on: the one it reads, or after the last change bit is cleared,
    // the one it read before clearing.
    let decided = match stage {
        Stage::Clear { status, .. } => Ok(status),
        _ => PortStatus::parse(&reply[..len]),
    };
    let result = plan.advance(&reply[..len]);
    let mut reset_asked = false;
    if let Ok(PortProgress::Continue(next)) = result {
        assert!(next.port == port, "the plan keeps its port");
        assert!(stage_in_bounds(next.stage), "the next stage is in bounds");
        match next.action() {
            PortAction::Request(packet) => {
                assert!(packet.index == u16::from(port.get()), "to its own port");
                if packet.request == 3 && packet.value == 4 {
                    reset_asked = true;
                    let status = decided.expect("a reset follows a status read");
                    assert!(
                        status.is_connected() && status.is_powered(),
                        "reset only a connected, powered port"
                    );
                }
            }
            PortAction::Wait { milliseconds } => assert!(milliseconds >= 1, "a real wait"),
        }
    }
    if let Ok(PortProgress::Enabled { .. }) = result {
        assert!(
            matches!(stage, Stage::Recover { .. }),
            "enabled only after recovery"
        );
    }
    // Not vacuous: some step asks for a reset, some ends at a timeout, and some starts the
    // debounce again after a connection change read during a reset.
    kani::cover!(reset_asked);
    kani::cover!(matches!(
        (stage, result),
        (
            Stage::Clear {
                phase: Phase::Resetting { .. },
                ..
            },
            Ok(PortProgress::Continue(PortConnection {
                stage: Stage::Wait {
                    phase: Phase::Debounce { .. },
                    ..
                },
                ..
            }))
        )
    ));
    kani::cover!(matches!(
        result,
        Err(super::hub::PortConnectionError::ResetTimedOut)
    ));
}
