# Changelog

Dates are UTC. One line per release, what changed and why, so a reader of the diff has the
sentence beside it.

## 0.1.0-pre.2

- `hub::set_hub_depth` and `SET_HUB_DEPTH`: the request a host sends a Universal Serial Bus (USB) 3
  hub before it can reach a device behind it.
- `communications_device::SerialStateReassembler` puts a `SERIAL_STATE` notification together
  from the packets of a notification endpoint narrower than its ten bytes, which
  `find_abstract_control_model` accepts and `SerialState::parse` cannot read in pieces.
- `CommandStatusError::ResidueTooLarge` carries the status byte, so a caller can tell a passed
  command from a failed one when a device miscounts its residue, as some do.
- `DeviceState::assigned_bus_address` answers the assigned `BusAddress`, kept through a suspend,
  and `u8::from` converts a `BusAddress` for `SetupPacket::set_bus_address`.
- The README's BUGS names three refusals the crate keeps: a hub port status with the L1 bit set,
  a report descriptor item of a reserved type or tag, and a serial state with a reserved bit set.

## 0.1.0-pre.1

- First version.
- `enumeration` holds the plan a host follows to enumerate any device. `Enumeration` builds each
  control transfer and checks each reply: the first eight bytes of the device descriptor at
  address 0, then `SET_ADDRESS`, then the device descriptor, the first configuration and,
  optionally, the strings. It ends in an `EnumeratedDevice` or in an `EnumerationError` that names
  the step. Kani proves each step total and that no request reaches an address other than 0
  before `SET_ADDRESS`.
- The configuration the plan reads is what each class module's match reads, unchanged, and a
  hub's port status names the speed at which the plan begins for a device behind that hub. Tests
  enumerate a device of each class, a device behind a hub, and a device tracked in `device_state`.
- `Enumeration::note_bus_address_assigned` takes the address a host controller chose when it sends
  `SET_ADDRESS` itself, as an Extensible Host Controller Interface's Address Device command does.
  Like `Enumeration::new`, it takes a `BusAddress`, so a plan holds an assignable address from the
  start, and `EnumeratedDevice` carries one. The plan goes on at that address, and Kani
  proves the report is taken only in place of `SET_ADDRESS`.
- `SetupPacket::set_bus_address`, `SetupPacket::get_string_descriptor`, `SET_BUS_ADDRESS`,
  `STRING` and `StringDescriptor` support it. Each `DeviceDescriptor` field names its byte offset, and Kani
  proves the parser reads each field from that byte.
- The package is `universal_serial_bus_host`, the host side of Universal Serial Bus (USB) chapter 9 for any device, with
  one module per device class. The crate root, `descriptor` and `request` hold chapter 9 only, and
  the boot keyboard is the first class module.
- `ConfigurationWalk` walks a configuration one typed descriptor at a time, reading each
  `InterfaceDescriptor` and `EndpointDescriptor` and pairing each endpoint with its interface.
  `InterfaceDescriptor::parse` and `EndpointDescriptor::parse` read one descriptor each.
- `find_boot_keyboard`, `BootKeyboard`, the class constants and the class requests
  `set_boot_protocol` and `set_idle_forever` live in `boot_keyboard`, and `find_boot_keyboard`
  matches on `ConfigurationWalk`. Its refusals are `BootKeyboardError`, which wraps a
  `DescriptorError` for a refused configuration; `DescriptorError` names chapter 9 faults only.
- The class code is `CLASS_HUMAN_INTERFACE_DEVICE`, spelled out, with `HID` as its alias.
- The three raw `bmRequestType` bit masks are private. A caller builds a `RequestType` instead.
- `DescriptorError`, its struct variants, `Speed`, `DeviceDescriptor`, `ConfigurationHeader`
  and `BootKeyboard` are non-exhaustive, so a later release can add a variant or a field without
  breaking a caller.
- `BootReport`'s fields are private behind `modifiers()` and `keys()`, and `BootReport::new`
  refuses what the parser refuses, so no caller can build a phantom report.
- `changes` returns an iterator of `KeyChange` values, each a usage and a `KeyAction`, in place of
  a callback of a bare `u8` and `bool`.
- `SetupPacket::request_type` is a `RequestType`, built from a `Direction`, a `RequestKind` and a
  `Recipient`, so no caller can send a reserved value.
- A setup packet turns into its eight wire bytes with `to_le_bytes` and back with
  `SetupPacket::parse`.
- `DeviceDescriptor` carries the subclass, protocol, device release and three string indexes, and
  `ConfigurationHeader` the attributes and maximum power code.
- `Descriptors` walks a configuration one descriptor at a time, and `ConfigurationWalk` is built
  on it, so a caller looking for a mouse or a hub reuses the proven walk.
- Every fallible function documents its errors, every public function has an example, and the
  README is the crate page.
- The package ships only the source, the README, the changelog and the licenses.
- `DescriptorError` implements `Display` and `core::error::Error`, so a caller can print it or
  return it through `?` into a boxed error.
- `SetupPacket` builds `GET_CONFIGURATION`, `GET_INTERFACE`, `SET_INTERFACE`, the device's and an
  endpoint's `GET_STATUS`, and `CLEAR_FEATURE` and `SET_FEATURE` of an endpoint's halt and of remote
  wakeup. `DeviceStatus` and `EndpointStatus` read the replies and refuse as a
  `StandardStatusError`, proved by a Kani harness. The request codes are in
  `request`, and `hub` no longer has its own `GET_STATUS`, `CLEAR_FEATURE` and `SET_FEATURE`.
- `set_lights` builds the `SET_REPORT` that sets a boot keyboard's lights, and `Lights` is the
  one-byte report it carries. `SET_REPORT` and `LIGHTS_BYTES` support it. A Kani harness proves the
  report and the request.
- The `boot_mouse` class module: `find_boot_mouse` matches a boot mouse's interrupt
  `IN` endpoint on `ConfigurationWalk`, `BootMouseError` wraps a `DescriptorError` for a refused
  configuration, and `boot_mouse::BootReport` reads the buttons and the X and Y moves of a boot
  report. Its tests read QEMU's `usb-mouse` configuration and reports, captured from a Linux guest.
- The `mass_storage` class module: `find_mass_storage` matches a bulk-only interface's
  two bulk endpoints on `ConfigurationWalk` and reports its command set, and `MassStorageError`
  wraps a `DescriptorError` for a refused configuration. `bulk_only_mass_storage_reset` and
  `get_maximum_logical_unit` build the class requests, `CommandBlockWrapper` builds the wrapper
  around each command, and `check_status` refuses a status that section 6.3 calls not valid or
  not meaningful, as a `CommandStatusError`. Its tests read QEMU's `usb-storage` configurations and
  bulk traffic, captured from a Linux guest.
- The `human_interface_device` class module: `find_human_interface_device` matches any interface
  of class 3 with its report descriptor's length and its interrupt `IN` endpoint, and refuses with
  `HumanInterfaceDeviceError`, which wraps `DescriptorError`. `get_report_descriptor` builds the
  request for the report descriptor, `items` reads it one item at a time, and `main_items` parses
  it into `ReportField` values and collections, refusing with `ReportDescriptorError`. Five Kani
  harnesses prove them, and a third fuzz target reaches report descriptors of any length.
- The `communications_device` class module, a serial port on the abstract control model:
  `find_abstract_control_model` matches the communications interface, its notification endpoint
  and the data interface its union names with that interface's bulk pair. It refuses with
  `AbstractControlModelError`, which wraps `DescriptorError`. It builds `SET_LINE_CODING`,
  `GET_LINE_CODING`, `SET_CONTROL_LINE_STATE` and `SEND_BREAK`, reads and writes `LineCoding`, and
  reads the `SERIAL_STATE` notification as a `SerialState`. Three Kani harnesses prove the match
  and both readers.
- The descriptor parsers' error is `DescriptorError`, a name that ends in `Error`, and a
  malformed descriptor's position is its field `offset`.
- The walk reads exactly `wTotalLength` bytes. It refuses a shorter buffer as the new
  `DescriptorError::Incomplete`. It used to stop early and answer `NoInterruptIn`.
- The walk refuses a descriptor cut by `wTotalLength` and a lone trailing byte as `Malformed`.
  It used to drop them.
- `control_packet_size_code` reads the endpoint 0 packet size code from eight bytes. A host reads
  those eight before it knows the packet size. It checks the length and type first.
- `changes` reads a modifier usage in a key slot as that modifier. One key given as a bit and a
  usage now yields one press, not two.
- The README's BUGS section and `find_boot_keyboard` state which endpoint the walk answers.
- The `SET_IDLE` and `SET_PROTOCOL` texts follow the Human Interface Device (HID) class
  definition 1.11. The report parser says why it skips byte 1.
- The README states how to fuzz and how Rust 1.84 fails. It lists every Kani warning.
- `device_state` models the device states of chapter 9 (USB 2.0 section 9.1.1) from the host
  side. `DeviceState::transition` takes a state and a `DeviceEvent` and answers the next state, or
  a `TransitionError` for every event chapter 9 forbids or leaves unspecified in that state. Two
  Kani harnesses prove the transition total and prove that a device reaches configured only
  through address.
- The `hub` class module reads a USB 2.0 hub from chapter 11: the hub descriptor, the hub's and a
  port's status and change bits, and the status change bitmap. It finds the status change endpoint
  with `find_hub` and builds the class requests a host sends a hub. Its refusals are `HubError` for
  the configuration and the descriptor, `StatusReplyError` for a status reply and
  `StatusChangeBitmapError` for the bitmap, so each entry point names only the refusals it can
  return. It refuses the USB 3 hub descriptor. Three Kani harnesses prove its parsers total, the
  bitmap reader never past the port count and the match an interrupt `IN`.
- Each port feature request the crate builds has its own function: `set_port_power`,
  `set_port_reset`, `set_port_suspend`, `clear_port_power`, `clear_port_enable` and
  `clear_port_suspend`. `PortFeature`, `set_port_feature` and `clear_port_feature`, which could
  build a pair the specification does not define, are gone. `PortStatus` and `HubStatus` give their
  whole words with `status_word` and `change_word`.
- The `hub` module brings a port up as well as reading it. `power_on_all_ports` powers a hub's
  ports. `PortConnection` (`new`, `after_status_change`, `port`, `action`, `advance`, with
  `PortAction`, `PortProgress` and `PortConnectionError`) debounces a connection, resets the
  port, and waits for the reset to end and the device to recover, clearing every change bit on the
  way. A host thus follows chapter 11's timing without writing it. The timing constants are
  `CONNECTION_DEBOUNCE_MILLISECONDS`, `CONNECTION_DEBOUNCE_TIMEOUT_MILLISECONDS`,
  `RESET_POLL_MILLISECONDS`, `RESET_TIMEOUT_MILLISECONDS` and `RESET_RECOVERY_MILLISECONDS`. Each
  comes from USB 2.0 or OpenBSD, except the debounce limit of ten intervals, which is the crate's
  own. A fourth harness proves each step of the plan total and in bounds. The configuration fuzz
  target reaches it too.
- `ReportField::usages` yields every usage of a field in item order, as a `Usages` iterator that
  expands each `Usage Minimum` to `Usage Maximum` range as the caller reads it. A field may mix
  single usages and ranges and carry any number of either. `ReportField<'a>` and `MainItem<'a>`
  borrow the descriptor for it. `usage_minimum`, `usage_maximum`, `MAXIMUM_USAGES` and
  `ReportDescriptorError::TooManyUsages` are gone. The parser refuses a maximum with no minimum
  (`UsageMaximumWithoutMinimum`) and a minimum with no maximum (`UsageMinimumWithoutMaximum`).
  It also refuses a maximum below its minimum (`UsageMaximumBelowMinimum`), which it accepted
  before, and a range across two usage pages (`UsageRangeAcrossPages`).
- `CommandBlockWrapper::new` refuses an empty command block, or one past 16 bytes, as a
  `CommandBlockError`, and takes its logical unit as a `LogicalUnit`, a number from 0 to 15.
  `highest_logical_unit` answers a `LogicalUnit`, or a `MaximumLogicalUnitError` that names a reply
  of the wrong length or a number above 15. Each answered `None` for several causes before.
- `set_control_line_state` takes `ControlLines`, which names data terminal ready and request to
  send, in place of two bare flags.
- `human_interface_device::Item` is non-exhaustive, so a later release can add a field.
- `hub::PortChange` is non-exhaustive, so a later release can add `C_PORT_L1` from the Link
  Power Management addendum without breaking a caller, and `PortChange::ALL` is gone:
  `PortStatus::changes` yields every change a port has set. Each change names its bit and its
  clear selector, 16 to 20, rather than counting them from its place in the list. `StatusChange`
  stays exhaustive, since a bitmap bit is the hub or a port and nothing else.

## BUGS

- The template's lag check guards the CI pin, not this file; a change that matters to a user of
  the crate belongs in a release line here.
