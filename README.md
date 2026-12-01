# universal_serial_bus_host

[![check](https://github.com/partsfoundry/universal_serial_bus_host/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/partsfoundry/universal_serial_bus_host/actions/workflows/ci.yml?query=branch%3Amain)
[![proofs](https://github.com/partsfoundry/universal_serial_bus_host/actions/workflows/proofs.yml/badge.svg?branch=main)](https://github.com/partsfoundry/universal_serial_bus_host/actions/workflows/proofs.yml?query=branch%3Amain)
[![license](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue.svg)](https://github.com/partsfoundry/universal_serial_bus_host#license)
[![minimum Rust version](https://img.shields.io/badge/rust-1.85%2B-blue.svg)](https://github.com/partsfoundry/universal_serial_bus_host/blob/main/Cargo.toml)

The host side of Universal Serial Bus (USB) chapter 9, as pure computation: what a device says
about itself, what a host asks it, and, one module per device class, what a class adds. Every byte
this crate parses came from a device a stranger plugged in, so each parser bounds its walk, checks
every length before it reads through it, and answers a refusal that names what was wrong. The crate
touches no hardware, allocates nothing and contains no `unsafe` code. It is the half of a host
driver that is about USB and not about the host controller: it builds no device and drives no
controller.

## What it does

The crate root, `descriptor`, `request` and `device_state` hold chapter 9 of the USB 2.0
specification, which every device speaks:

- `descriptor` parses the device descriptor, the configuration header, and the interface and
  endpoint descriptors. It walks a configuration one descriptor at a time (`Descriptors`), and one
  typed descriptor at a time (`ConfigurationWalk`), which reads each interface and endpoint into its
  fields and pairs each endpoint with the interface it belongs to. It also reads the device's
  `bMaxPacketSize0` from the first eight bytes of its device descriptor
  (`control_packet_size_code`) and turns it into bytes for a given speed.
- `request` builds the standard setup packets `GET_DESCRIPTOR` and `SET_CONFIGURATION`, with a
  typed `bmRequestType` from which a class builds its own requests, and turns a setup packet into
  its eight wire bytes and back.
- `device_state` tracks where a device stands in the six states of chapter 9: attached, powered,
  default, address, configured and suspended. An event is power on or off, a reset, an
  acknowledged `SET_ADDRESS` or `SET_CONFIGURATION`, a suspend or a resume.
  `DeviceState::transition` takes the state and one `DeviceEvent` and answers the next state, or
  a `TransitionError` for an event chapter 9 forbids or leaves unspecified in that state. Timing,
  such as reset recovery, is the caller's.

Each device class is a module of its own. There are five today:

- `boot_keyboard`, a keyboard that speaks the Human Interface Device (HID) boot protocol. It finds
  the keyboard's interrupt endpoint, the direction `IN`, device to host, on the configuration walk
  (`find_boot_keyboard`), and refuses with its own error, `BootKeyboardError`. It builds the class
  requests `SET_PROTOCOL` and `SET_IDLE`. It parses the eight-byte boot report and computes the
  difference of two reports as an iterator of press and release events in HID usages. `evdev_code`
  maps a usage to a Linux evdev key code, for a keymap that already reads those.
- `boot_mouse`, a mouse that speaks the HID boot protocol. It finds the mouse's interrupt `IN`
  endpoint on the configuration walk (`find_boot_mouse`) and refuses with its own error,
  `BootMouseError`. It parses the boot report of at least three bytes: the buttons, then the moves
  along X and Y as signed bytes (`MouseReport`). A host configures it with the keyboard
  module's `set_boot_protocol` and `set_idle_forever`, which build the same requests for any boot
  interface.
- `hub`, a USB 2.0 hub, from chapter 11. It parses the hub descriptor (`HubDescriptor`): the port
  count, how the hub switches power and reports over-current, how long a port takes to power up,
  and which ports hold a device that cannot be unplugged. It builds the class requests
  `GetHubDescriptor`, `GetHubStatus`, `GetPortStatus`, `SetPortFeature` and `ClearPortFeature`.
  It parses the hub's and a port's status and change bits (`HubStatus`, `PortStatus`), and reads the
  status change bitmap the hub's interrupt endpoint sends as an iterator of the hub and the ports
  that changed. `find_hub` finds that endpoint on the configuration walk. Its refusals are
  `HubError`. It refuses the USB 3 hub descriptor, and names the transaction translator fields a
  high-speed hub carries without driving the translator.
- `mass_storage`, a storage device on the bulk-only transport. It finds the interface's bulk `IN`
  and bulk `OUT` endpoints on the configuration walk (`find_mass_storage`), reports the command set
  the device names, and refuses with its own error, `MassStorageError`. It builds the transport's
  class requests: Bulk-Only Mass Storage Reset, and the request for the highest logical unit number
  (LUN), Get Max LUN. It builds the 31-byte command block wrapper that starts each command
  (`CommandBlockWrapper`), and checks the 13-byte status that ends it against that command
  (`check_status`). The commands themselves are the caller's: for nearly every device, the Small
  Computer System Interface (SCSI) command set.
- `human_interface_device`, any HID, with or without the boot protocol: a tablet, a game
  controller, a keyboard's media keys. It finds the interface of class 3, the length of its report
  descriptor and its interrupt `IN` endpoint on the configuration walk
  (`find_human_interface_device`), and refuses with its own error, `HumanInterfaceDeviceError`. It
  builds the request that fetches the report descriptor (`get_report_descriptor`) and reads the
  report descriptor one item at a time (`items`). `main_items` parses it into its main items: each
  field of a report with the global and local state in effect at it (`ReportField`), and the
  collections around them. Refusals are `ReportDescriptorError`.

## EXAMPLES

Find a boot keyboard's endpoint in its configuration, then turn two of its reports into key
changes:

```rust
use universal_serial_bus_host::boot_keyboard::{
    BootKeyboardError, BootReport, KeyAction, changes, evdev_code, find_boot_keyboard,
};

fn main() -> Result<(), BootKeyboardError> {
    // A boot keyboard's configuration as QEMU's `usb-kbd` reports it, trimmed to what matters.
    let configuration = [
        9, 2, 34, 0, 1, 1, 0, 0xa0, 50, // configuration 1, 34 bytes, one interface
        9, 4, 0, 0, 1, 3, 1, 1, 0, // interface 0: HID, boot, keyboard, one endpoint
        9, 0x21, 0x11, 1, 0, 1, 0x22, 63, 0, // the HID descriptor, which the walk skips
        7, 5, 0x81, 3, 8, 0, 10, // endpoint 1 `IN`, interrupt, 8 bytes, every 10 frames
    ];
    let keyboard = find_boot_keyboard(&configuration)?;
    assert_eq!((keyboard.configuration, keyboard.interface, keyboard.endpoint), (1, 0, 0x81));

    // Shift and `h` arrive in one report: `changes` delivers the shift press first. A phantom
    // report parses to `None`, and a driver skips it.
    let before = BootReport::RELEASED;
    if let Some(after) = BootReport::parse(&[0x02, 0, 0x0b, 0, 0, 0, 0, 0]) {
        let seen: Vec<(u8, KeyAction)> = changes(&before, &after)
            .map(|change| (change.usage, change.action))
            .collect();
        assert_eq!(seen, [(0xe1, KeyAction::Press), (0x0b, KeyAction::Press)]);
        assert_eq!(evdev_code(0xe1), Some(42)); // KEY_LEFTSHIFT
    }
    Ok(())
}
```

Track a device through enumeration, and refuse a request chapter 9 does not allow:

```rust
use universal_serial_bus_host::device_state::{DeviceEvent, DeviceState, TransitionError};

fn main() -> Result<(), TransitionError> {
    let mut state = DeviceState::Attached;
    for event in [
        DeviceEvent::PowerOn,
        DeviceEvent::Reset,
        DeviceEvent::SetAddress { bus_address: 5 },
        DeviceEvent::SetConfiguration { value: 1 },
    ] {
        state = state.transition(event)?;
    }
    assert_eq!(state.bus_address(), Some(5));

    // A configured device takes no new address until it is deconfigured.
    assert_eq!(
        state.transition(DeviceEvent::SetAddress { bus_address: 6 }),
        Err(TransitionError::BusAddressWhileConfigured)
    );
    let deconfigured = state.transition(DeviceEvent::SetConfiguration { value: 0 })?;
    assert!(matches!(deconfigured, DeviceState::Addressed { .. }));
    Ok(())
}
```

Read a hub's descriptor. Its status change bitmap says which port changed; then read that port's
status:

```rust
use core::num::NonZeroU8;
use universal_serial_bus_host::hub::{
    HubDescriptor, HubError, PortChange, PortFeature, PortStatus, StatusChange, clear_port_change,
    get_port_status, set_port_feature,
};

fn main() -> Result<(), HubError> {
    // QEMU's eight-port `usb-hub`, as it answers `GetHubDescriptor`.
    let hub = HubDescriptor::parse(&[0x0a, 0x29, 8, 0x0a, 0, 1, 0, 0, 0, 0xff])?;
    assert_eq!(hub.ports, 8);

    // A keyboard is plugged into port 3: the interrupt endpoint sends bit 3.
    let changed: Vec<StatusChange> = hub.status_changes(&[0x08, 0x00])?.collect();
    let port = NonZeroU8::new(3).unwrap();
    assert_eq!(changed, [StatusChange::Port(port)]);

    // The host sends `get_port_status(port)`, and the hub answers connected and powered.
    assert_eq!(get_port_status(port).to_le_bytes(), [0xa3, 0, 0, 0, 3, 0, 4, 0]);
    let status = PortStatus::parse(&[0x01, 0x01, 0x01, 0x00])?;
    assert!(status.is_connected() && status.has_changed(PortChange::Connection));

    // Acknowledge the change, then reset the port so the device answers at address 0.
    let _acknowledge = clear_port_change(port, PortChange::Connection);
    let _reset = set_port_feature(port, PortFeature::Reset);
    Ok(())
}
```

## What is proven

Twenty-one [Kani](https://github.com/model-checking/kani) harnesses: eleven in `src/verification.rs`,
and each later module's in a `verification` module at the end of its own file. Each proof holds for
every input up to the bound it names. Five are about the descriptors of chapter 9:

- `the_header_parsers_are_total`: for every byte string of up to 20 bytes, the device descriptor,
  configuration header, interface descriptor and endpoint descriptor parsers and
  `control_packet_size_code` never panic.
- `the_descriptor_walk_is_total_and_yields_whole_descriptors`: for every configuration of up to 25
  bytes, `Descriptors` never panics. Every descriptor it yields lies inside the buffer and
  `wTotalLength`, starts where the last one ended and carries its own length, and an interface or
  endpoint descriptor holds its fixed layout. A walk begins only over a buffer that holds all of
  `wTotalLength`, and a walk that ends without a refusal ends exactly there.
- `the_configuration_walk_is_total_and_pairs_each_endpoint_with_its_interface`: for every
  configuration of up to 25 bytes, `ConfigurationWalk` never panics, yields an endpoint descriptor
  as an endpoint exactly when an interface came before it, and pairs it with the last interface it
  yielded.
- `two_interfaces_pair_their_own_endpoints`: one fixed 41-byte shape holds two interfaces with an
  endpoint after each, and the buffer is cut at every length. The walk yields each interface and
  endpoint in order, read from its own bytes, and pairs each endpoint with its own interface.

Two are about the device states of chapter 9, and need no bound, since every state and event is
in the proof:

- `the_transition_is_total_and_refuses_what_chapter_9_refuses`: for every state and event,
  `DeviceState::transition` never panics. It accepts a request only in default, address or
  configured, and refuses `SET_ADDRESS` above 127 or to a configured device and
  `SET_CONFIGURATION` to a device in default. A power loss ends in attached, a reset in default,
  and a resume in the state the suspend left.
- `configured_is_entered_only_when_addressed`: one event moves a device into configured, awake or
  suspended, only from address, and a device starts in attached. By induction, no sequence of
  events of any length reaches configured without passing through address.

Two are about the boot keyboard's interface match:

- `the_boot_keyboard_match_is_total_and_accepts_only_an_interrupt_in`: for every configuration of
  up to 25 bytes, `find_boot_keyboard` never panics, and what it accepts is an interrupt `IN`
  endpoint numbered above zero.
- `two_boot_keyboard_interfaces_are_matched_as_two`: the same fixed 41-byte shape, with every
  `wTotalLength` up to 41 and the buffer cut at every length. The match answers only an endpoint of
  a boot keyboard interface at alternate setting 0, and a refusal names a boot interface the
  configuration holds. A buffer shorter than its `wTotalLength` is refused as
  `DescriptorError::Incomplete`.

Two are about the boot report:

- `two_reports_produce_a_bounded_number_of_events`: for every pair of eight-byte reports,
  `changes` yields at most twenty changes.
- `two_reports_produce_their_events_in_order`: for every pair of reports, modifiers come first in
  bit order, one event for each modifier whose held state changed. A report holds a modifier when
  byte 0 sets its bit or a key slot carries its usage. Releases follow, then presses, each naming a
  usage other than a modifier held in exactly one of the two reports.

Three are about the hub:

- `the_hub_parsers_are_total`: for every byte string of up to 39 bytes, the hub descriptor, port
  status and hub status parsers never panic. 39 bytes holds the descriptor of a hub of 255 ports.
- `the_status_change_bitmap_names_no_port_past_the_count`: for every hub of up to 15 ports and
  every bitmap of up to 3 bytes, the bitmap reader names no port past the hub's port count. It
  names the hub and the ports in ascending order, each once, and names every bit set in the bitmap.
- `the_hub_match_is_total_and_accepts_only_an_interrupt_in`: for every configuration of up to 25
  bytes, `find_hub` never panics, and what it accepts is an interrupt `IN` endpoint numbered above
  zero with room for a bitmap.

Two are about the boot mouse, in `src/boot_mouse.rs`:

- `the_boot_mouse_match_is_total_and_accepts_only_an_interrupt_in`: for every configuration of up
  to 25 bytes, `find_boot_mouse` never panics, and what it accepts is an interrupt `IN` endpoint
  numbered above zero, at least three bytes wide.
- `the_mouse_report_parser_is_total_and_reads_the_first_three_bytes`: for every buffer of up to
  eight bytes, `MouseReport::parse` never panics, accepts exactly the buffers of three bytes or
  more, and reads the buttons, X and Y from bytes 0, 1 and 2.

Three are about mass storage, in `src/mass_storage.rs`:

- `the_mass_storage_match_is_total_and_accepts_only_two_bulk_endpoints`: for every configuration
  of up to 32 bytes, `find_mass_storage` never panics, and what it accepts is one bulk `IN` and
  one bulk `OUT` endpoint, each numbered above zero with packets of at least a byte.
- `the_command_block_wrapper_is_built_exactly_as_section_five_one_lays_it_out`: for every tag,
  transfer length, direction and logical unit, and every command block of up to 17 bytes,
  `CommandBlockWrapper::new` never panics. It accepts exactly the blocks of 1 to 16 bytes for
  logical units up to 15, and `to_le_bytes` puts every field where the transport puts it.
- `the_status_check_is_total_and_accepts_only_valid_meaningful_answers`: for every command and
  every answer of up to 14 bytes, `check_status` never panics. It accepts only 13 bytes with the
  status signature and the command's tag, whose residue is within the transfer unless the status
  is a phase error.

Three are about any human interface device, in `src/human_interface_device.rs`:

- `the_human_interface_device_match_is_total_and_accepts_only_an_interrupt_in`: for every
  34-byte configuration laid out as a configuration, an interface, a class descriptor and an
  endpoint, with every other byte any value, and every prefix of one,
  `find_human_interface_device` never panics. What it accepts is an interrupt `IN` endpoint
  numbered above zero with packets of at least a byte, beneath an interface whose report
  descriptor is at least a byte long.
- `the_item_reader_is_total_and_tiles_the_descriptor`: for every report descriptor of up to eight
  bytes, `items` never panics and each item starts where the last ended. A short item carries 0, 1,
  2 or 4 bytes, and a read without a refusal ends at the last byte.
- `the_main_item_parser_is_total_and_accepts_only_balanced_collections`: from any collection
  depth, saved state count, report id and logical minimum within the parser's bounds, and up to
  three pending usages, one more short item with any prefix and data never panics. It refuses and
  stops, opens one collection, closes one that is open, yields a field, or reaches the end, which
  it accepts only with no collection open. The parser starts with none open, so by induction it
  never closes a collection it did not open and closes every one it opened in a descriptor it
  accepts.

Two things lie outside the proofs. A configuration longer than 25 bytes in any shape but the fixed
one is what a real composite device sends. The unit tests walk several, and a fuzz target in
`fuzz/` reaches the rest. The converse of the report proof, that every key which changed produces an
event, has tests and no proof.

The usage table of `evdev_code` takes its usages and names from the USB Implementers Forum's
HID Usage Tables 1.5 and its numbers from the `KEY_*` names of Linux's `input-event-codes.h`, an
Application Binary Interface (ABI) header. It copies no driver text. A unit test compares the table
with Linux's `hid_keyboard[]` as a cross-check only: the table agrees on 140 of its 144 rows. The
four that differ are 0x74 `Execute` (no code here, `KEY_OPEN` there), 0x76 `Menu` (`KEY_MENU`
here, `KEY_PROPS` there), 0x77 `Select` (`KEY_SELECT` here, `KEY_FRONT` there) and 0x86
`Keypad Equal Sign` (`KEY_KPEQUAL` here, no code there). In each the Usage Tables' name decides.
Separately, `evdev_code` lists six things the sources leave open and how this crate chose them;
two of those, 0x74 and 0x86, are among the four rows above, and the rest agree with Linux.

## Building and testing

```sh
cargo build
cargo test
rustup target add x86_64-unknown-none aarch64-unknown-none-softfloat riscv64imac-unknown-none-elf
cargo build --lib --target x86_64-unknown-none   # also aarch64-unknown-none-softfloat, riscv64imac-unknown-none-elf
```

Run `rustup target add` once, before the first bare-metal build. Without it, that build stops with
`can't find crate for core`. The tests run on the host in a fraction of a second.

### Running the proofs

The proofs need [Kani](https://github.com/model-checking/kani) 0.68.0. Then `cargo kani`, from the
crate's directory, runs all twenty-one harnesses. On a Linux `x86_64` host that takes about 17
minutes and peaks near 3 gigabytes of memory. [docs/running-the-proofs.md](docs/running-the-proofs.md)
says how to install Kani, run one harness, read the warnings of a passing run and replay a
falsification patch.

### Fuzzing

Three cargo-fuzz targets in `fuzz/`, which the crates.io package leaves out, reach what the proofs
bound. `universal_serial_bus_host_configuration` feeds arbitrary bytes to the descriptor parsers,
the configuration walk, the boot keyboard, boot mouse, hub, mass storage and human interface
device matches, the hub descriptor and status parsers and the status change bitmap reader.
`universal_serial_bus_host_boot_report_changes` feeds two arbitrary reports to the report parser
and `changes`, and `universal_serial_bus_host_report_descriptor` feeds an arbitrary report
descriptor to the item reader and the main item parser. They need cargo-fuzz and a nightly
toolchain. From the repository root:

```sh
cargo install --locked cargo-fuzz
cargo +nightly fuzz run universal_serial_bus_host_configuration -- -max_total_time=60
```

Without `-max_total_time` a target runs until it finds a crash or you stop it. Each target keeps
its inputs in `fuzz/corpus/<target>/` and a crashing input in `fuzz/artifacts/<target>/`; git
ignores both. The weekly fuzz job runs every target for a bounded time.

## BUGS

- Five device classes: the crate has the boot keyboard, boot mouse, hub, mass storage and human
  interface device modules and no other. It does not enumerate a device for the caller.
- Device states without timing: `device_state` takes a request as an event only once the device
  has acknowledged it, and does not check a `SET_CONFIGURATION` value against the device's
  configuration descriptors. It does not wait out reset recovery or the settle time after
  `SET_ADDRESS`, and models no device detached from its port: a caller drops the state then.
- A USB 2.0 hub only: `HubDescriptor::parse` refuses the USB 3 hub descriptor as
  `HubError::SuperSpeedHub`, and nothing reads a USB 3 port's status. The hub module builds no
  transaction translator request and selects no alternate setting, so a hub with a translator per
  port runs with one shared translator. It reads no `PortPwrCtrlMask`, builds neither the port test
  nor the port indicator request, and leaves power budgeting and the timing of power-on and reset
  to the host.
- Boot protocol only: `find_boot_keyboard` finds a keyboard by its interface triple (class 3,
  subclass 1, protocol 1), parses no HID report descriptor (`human_interface_device` reads one), and
  refuses a device with no boot interface as `BootKeyboardError::NoBootKeyboard`.
- One keyboard: `find_boot_keyboard` answers the first endpoint, in the order the device sent
  them, that is interrupt `IN`, numbered above 0, at least eight bytes wide and beneath a boot
  keyboard interface at alternate setting 0. The match passes over a boot keyboard interface with
  no such endpoint for a later one, and a narrow endpoint for a wider one after it. A keyboard
  offered only at another alternate setting is not found (`BootKeyboardError::NoBootKeyboard`).
  The crate reports no second keyboard.
- No key repeat: a boot keyboard reports state, not events, and typematic repeat is the host's job.
- No lock state and no light-emitting diodes (LEDs): the crate reports the lock keys as key presses,
  keeps no Caps Lock or Num Lock state and builds no request that sets a keyboard's LEDs.

- Boot mouse only: `find_boot_mouse` finds a mouse by its interface triple (class 3, subclass 1,
  protocol 2) at alternate setting 0, as `find_boot_keyboard` finds a keyboard. A device with no
  boot mouse interface, a tablet among them, is refused as `BootMouseError::NoBootMouse`.
  `MouseReport` reads the three bytes the boot protocol promises. A wheel, and buttons past the
  third, are the device's own bytes and bits, which the caller reads from the buffer itself.
- Bulk-only transport only: `find_mass_storage` finds an interface of class 8 and protocol 0x50
  at alternate setting 0. A device that offers only the USB Attached SCSI protocol, or the older
  control, bulk and interrupt transport, is refused as `MassStorageError::NoBulkOnlyInterface`.
- Report layouts, not report values: `main_items` gives each field's size, count, usages and
  limits in order, and leaves it to the caller to add up the bit offsets within each report and to
  read values out of a report. It refuses a `Delimiter`, which offers alternative usages, and a
  long item. It bounds what the specification leaves open: 32 usages before one main item, 16
  nested collections and 4 pushed global states.
- The transport, not the commands: the crate builds and checks the wrappers around a command and
  reads no SCSI. Reset recovery's halt clearing, and retries, are the caller's.

The references are the USB 2.0 and 3.2 specifications for the descriptors and requests, and the HID
1.11 specification and Usage Tables 1.5 for the boot keyboard, the boot mouse and any human
interface device. The hub module follows chapter 11 of USB 2.0, and its unit tests replay a session
captured from QEMU's `usb-hub`. Mass storage follows the Mass Storage Class Specification Overview
1.4 and Bulk-Only Transport 1.0.

## Minimum Rust version

1.85, the first release with edition 2024. Rust 1.84 and older stop before compiling anything,
at the manifest, with ``feature `edition2024` is required``. To check the minimum version, install
that toolchain and its bare-metal target, then test and build with it:

```sh
rustup toolchain install 1.85 --profile minimal --target x86_64-unknown-none
cargo +1.85 test
cargo +1.85 build --lib --target x86_64-unknown-none
```

## License

Licensed under either of the MIT license ([LICENSE-MIT](https://github.com/partsfoundry/universal_serial_bus_host/blob/main/LICENSE-MIT)) or the Apache License,
Version 2.0 ([LICENSE-APACHE](https://github.com/partsfoundry/universal_serial_bus_host/blob/main/LICENSE-APACHE)), at your option.
