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

The crate root, `descriptor`, `request`, `device_state` and `enumeration` hold chapter 9 of the
USB 2.0 specification, which every device speaks:

- `descriptor` parses the device descriptor, the configuration header, and the interface and
  endpoint descriptors. It walks a configuration one descriptor at a time (`Descriptors`), and one
  typed descriptor at a time (`ConfigurationWalk`), which reads each interface and endpoint into its
  fields and pairs each endpoint with the interface it belongs to. It also reads the device's
  `bMaxPacketSize0` from the first eight bytes of its device descriptor
  (`control_packet_size_code`) and turns it into bytes for a given speed. `StringDescriptor` reads
  a string descriptor as UTF-16 code units.
- `request` builds the standard setup packets `GET_DESCRIPTOR` (of any descriptor, and of a
  string in a given language), `SET_ADDRESS` and `SET_CONFIGURATION`. Each carries a typed
  `bmRequestType` from which a class builds its own requests, and a setup packet turns into its
  eight wire bytes and back.
- `device_state` tracks where a device stands in the six states of chapter 9: attached, powered,
  default, address, configured and suspended. An event is power on or off, a reset, an
  acknowledged `SET_ADDRESS` or `SET_CONFIGURATION`, a suspend or a resume.
  `DeviceState::transition` takes the state and one `DeviceEvent` and answers the next state, or
  a `TransitionError` for an event chapter 9 forbids or leaves unspecified in that state. Timing,
  such as reset recovery, is the caller's.
- `enumeration` is the plan a host follows to enumerate any device, on a root port or behind a
  hub. It reads the first eight bytes of the device descriptor at address 0 for the control
  endpoint's packet size, then sends `SET_ADDRESS`, or takes the address a host controller that
  sends it itself reports (`bus_address_assigned`). At the new address it reads the whole device
  descriptor, the configuration header and the whole first configuration. If asked, it then reads
  the language list and the manufacturer, product and serial number strings. `Enumeration` builds
  each control transfer (`next_transfer`), checks each reply (`consume`), and ends in an
  `EnumeratedDevice` or an `EnumerationError` naming the step that failed. It performs no transfer
  and keeps no time; the caller's host controller driver carries the transfers and waits the
  intervals chapter 9 sets. The configuration it read is what each class module's match reads,
  and a hub's port status gives the speed at which the plan begins for a device behind that hub.

Each device class is a module of its own. There are six today:

- `boot_keyboard`, a keyboard that speaks the Human Interface Device (HID) boot protocol. It finds
  the keyboard's interrupt endpoint, the direction `IN`, device to host, on the configuration walk
  (`find_boot_keyboard`), and refuses with its own error, `BootKeyboardError`. It builds the class
  requests `SET_PROTOCOL` and `SET_IDLE`, and the `SET_REPORT` that sets the keyboard's five lights
  (`set_lights`, with its one-byte report, `Lights`). It parses the eight-byte boot report and computes the
  difference of two reports as an iterator of press and release events in HID usages. `evdev_code`
  maps a usage to an evdev key code: the `KEY_*` numbers of the evdev input interface, as FreeBSD's
  `sys/dev/evdev/input-event-codes.h` lists them, for a keymap that already reads those.
- `boot_mouse`, a mouse that speaks the HID boot protocol. It finds the mouse's interrupt `IN`
  endpoint on the configuration walk (`find_boot_mouse`) and refuses with its own error,
  `BootMouseError`. It parses the boot report of at least three bytes: the buttons, then the moves
  along X and Y as signed bytes (`MouseReport`). A host configures it with the keyboard
  module's `set_boot_protocol` and `set_idle_forever`, which build the same requests for any boot
  interface.
- `hub`, a USB 2.0 hub, from chapter 11. It parses the hub descriptor (`HubDescriptor`): the port
  count, how the hub switches power and reports over-current, how long a port takes to power up, and
  which ports hold a device that cannot be unplugged. It builds the class requests
  `GetHubDescriptor`, `GetHubStatus`, `GetPortStatus`, `SetPortFeature` and `ClearPortFeature`. It
  parses the hub's and a port's status and change bits (`HubStatus`, `PortStatus`), and reads the
  status change bitmap the hub's interrupt endpoint sends as an iterator of the hub and the ports
  that changed. `find_hub` finds that endpoint on the configuration walk. `power_on_every_port`
  powers the ports, and `PortConnection` brings one port from a connection to a device the host can
  enumerate at address 0. It debounces the connection, resets the port, and waits for the reset to
  end and for the device to recover. It clears every change bit on the way, and gives the host a
  plan of requests and waits to carry out. Its refusals are `HubError`, `StatusReplyError`,
  `StatusChangeBitmapError` and `PortConnectionError`. It refuses the USB 3 hub descriptor, and
  names the transaction translator fields a high-speed hub carries without driving the translator.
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
  collections around them. A field's `usages` reads its usages in item order, and expands each
  range only as far as the caller reads. Refusals are `ReportDescriptorError`.
- `communications_device`, a serial port on the communications device class (CDC) abstract
  control model (ACM), such as a microcontroller's console. `find_abstract_control_model` finds its
  communications and data interfaces and their three endpoints, and refuses with
  `CommunicationsDeviceError`. It builds the four class requests, reads and writes the line coding
  (`LineCoding`), and reads the `SERIAL_STATE` notification (`SerialState`).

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
    HubDescriptor, PortChange, PortFeature, PortStatus, StatusChange, clear_port_change,
    get_port_status, set_port_feature,
};

fn main() -> Result<(), Box<dyn std::error::Error>> {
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
    // `PortConnection::changed(port)` carries out these steps, with the debounce and the waits.
    let _acknowledge = clear_port_change(port, PortChange::Connection);
    let _reset = set_port_feature(port, PortFeature::Reset);
    Ok(())
}
```

## What is proven

Thirty-three [Kani](https://github.com/model-checking/kani) harnesses: seventeen in
`src/verification.rs`, and each later module's in a `verification` module at the end of its own
file. Each proof holds for every input up to the bound it names. Five are about the descriptors of
chapter 9:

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
- `the_device_descriptor_parser_is_total_and_reads_each_field_from_its_byte`: for every byte
  string of up to 20 bytes, `DeviceDescriptor::parse` never panics, accepts only a whole device
  descriptor, and reads each field from the byte USB 2.0 Table 9-8 gives it.

Three are about enumeration. Each drives the plan at any speed, any address from 1 to 127, with or
without strings, through up to nine steps, each answered by up to 20 bytes the solver chooses:

- `the_enumeration_step_is_total`: building each transfer and taking each reply never panic, a
  refusal names the step that was pending, and the plan ends within nine steps.
- `no_request_reaches_a_nonzero_bus_address_before_it_is_assigned`: every transfer before
  `SET_ADDRESS` goes to address 0, `SET_ADDRESS` carries the plan's address and is issued once,
  and every transfer after it goes to that address.
- `a_host_controller_bus_address_step_is_taken_only_in_place_of_set_bus_address`: a host controller's
  report of its own address step moves the plan on only where `SET_ADDRESS` stands and only for
  an address from 1 to 127, and every transfer after it goes to the address the controller
  reported.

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

The other twenty-three are about the class modules. Two each are about the boot keyboard's match,
the boot report and the boot mouse, one about the keyboard's lights, four each about the hub and mass storage, five about any human
interface device and three about a serial port. [docs/class-module-proofs.md](docs/class-module-proofs.md) lists them.

Two things lie outside the proofs. A configuration longer than 25 bytes in any shape but the fixed
one is what a real composite device sends; unit tests and a fuzz target in `fuzz/` reach those. The
converse of the report proof, that every key which changed produces an event, has tests and no
proof.

The usage table of `evdev_code` takes its usages and names from the USB Implementers Forum's
HID Usage Tables 1.5 and its numbers from the `KEY_*` names of FreeBSD's `input-event-codes.h`, an
Application Binary Interface (ABI) header. It copies no driver text. A unit test compares the table
with Linux's `hid_keyboard[]` as a cross-check only: the table agrees on 140 of its 144 rows. The
test names the four that differ, and in each the Usage Tables' name decides. `evdev_code` lists six
things the sources leave open and how this crate chose them.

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
crate's directory, runs all thirty-three harnesses. On a Linux `x86_64` host that takes about 20
minutes and peaks near 3 gigabytes of memory. [docs/running-the-proofs.md](docs/running-the-proofs.md)
says how to install Kani, run one harness, read the warnings of a passing run and replay a
falsification patch.

### Fuzzing

Three cargo-fuzz targets in `fuzz/`, which the crates.io package leaves out, reach what the proofs
bound. `universal_serial_bus_host_configuration` feeds arbitrary bytes to the descriptor parsers,
the configuration walk, the boot keyboard, boot mouse, hub, mass storage, human interface device
and serial port matches, the hub descriptor and status parsers and the status change bitmap reader.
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

- Six device classes: the crate has the boot keyboard, boot mouse, hub, mass storage, human
  interface device and serial port modules and no other.
- Enumeration reads the first configuration only, and choosing among several is the caller's. It
  checks the configuration's length and header but does not walk the descriptors beneath it, so
  a defect there reaches the class module that walks it. It reads strings in the first language
  the device lists, and does not decode them.
- Device states without timing: `device_state` takes a request as an event only once the device
  has acknowledged it, and does not check a `SET_CONFIGURATION` value against the device's
  configuration descriptors. It does not wait out reset recovery or the settle time after
  `SET_ADDRESS`, and models no device detached from its port: a caller drops the state then.
- A USB 2.0 hub only: `HubDescriptor::parse` refuses the USB 3 hub descriptor as
  `HubError::SuperSpeedHub`, and nothing reads a USB 3 port's status. The hub module builds no
  transaction translator request and selects no alternate setting, so a hub with a translator per
  port runs with one shared translator. It reads no `PortPwrCtrlMask`, builds neither the port test
  nor the port indicator request, and leaves power budgeting to the host. `PortConnection` clears
  every change bit it reads, but reports a change other than a connection change only when no
  connection change came with it, and only in `PortProgress::OtherChange`. It clears a change that
  comes during a debounce or a reset, such as an over-current, without reporting it. It does not
  power a port again, and it suspends and resumes no port. The specification sets no limit on the
  debounce or the reset, so the plan's limits are its own: ten debounce intervals, and the 500
  milliseconds OpenBSD's `usbd_reset_port` gives a reset. The plan resets a port without end when its
  connection changes during every reset.
- Boot protocol only: `find_boot_keyboard` finds a keyboard by its interface triple (class 3,
  subclass 1, protocol 1), parses no HID report descriptor (`human_interface_device` reads one), and
  refuses a device with no boot interface as `BootKeyboardError::NoBootKeyboard`.
- One keyboard: `find_boot_keyboard` answers the first endpoint, in the order the device sent
  them, that is interrupt `IN`, numbered above 0, at least eight bytes wide and beneath a boot
  keyboard interface at alternate setting 0. The match passes over a boot keyboard interface with
  no such endpoint for a later one, and a narrow endpoint for a wider one after it. A keyboard
  offered only at another alternate setting is not found (`BootKeyboardError::NoBootKeyboard`).
  The crate reports no second keyboard.
- No key repeat: a boot keyboard reports state, not events, and typematic repeat is the caller's
  job, with the caller's timer.
- No lock state: the crate reports the lock keys as key presses and keeps no Caps Lock or Num Lock
  state. The caller keeps it, decides what it does to a key, and sends `set_lights` with a `Lights`
  when it changes. The crate builds no `GET_REPORT`, so a caller cannot read the lights back.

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
  long item. It bounds what the specification leaves open: 16 nested collections and 4 pushed
  global states. A field may carry any number of usages. A usage range must name its minimum
  first, end no lower than it starts and stay on one usage page; the parser refuses any other.
- A serial port only: `find_abstract_control_model` takes class 2, subclass 2 and protocols 0 to
  6, with the header functional descriptor first and the data interface after the communications
  interface. It refuses network functions and vendor serial chips. Of the notifications, it reads
  only `SERIAL_STATE`.
- The transport, not the commands: the crate builds and checks the wrappers around a command and
  reads no SCSI. Reset recovery's halt clearing, and retries, are the caller's.

The references are the USB 2.0 and 3.2 specifications for the descriptors and requests, and the HID
1.11 specification and Usage Tables 1.5 for the boot keyboard, the boot mouse and any human
interface device. The hub module follows chapter 11 of USB 2.0, and its unit tests replay a session
captured from QEMU's `usb-hub`. Mass storage follows the Mass Storage Class Specification Overview
1.4 and Bulk-Only Transport 1.0. The serial port follows CDC 1.2 and its subclass specification for
public switched telephone network (PSTN) devices 1.2.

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
