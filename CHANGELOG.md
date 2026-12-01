# Changelog

Dates are UTC. One line per release, what changed and why, so a reader of the diff has the
sentence beside it.

## Unreleased

- First version.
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
- `Descriptors` walks a configuration one descriptor at a time, and `find_boot_keyboard` walks with
  it, so a caller looking for a mouse or a hub reuses the proven walk.
- Every fallible function documents its errors, every public function has an example, and the
  README is the crate page.
- The package ships only the source, the README, the changelog and the licenses.
- `DescriptorError` implements `Display` and `core::error::Error`, so a caller can print it or
  return it through `?` into a boxed error.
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
- The BUGS entry and `find_boot_keyboard` state which endpoint the walk answers.
- The `SET_IDLE` and `SET_PROTOCOL` texts follow the Human Interface Device (HID) class
  definition 1.11. The report parser says why it skips byte 1.
- The README states how to fuzz and how Rust 1.84 fails. It lists every Kani warning.

## BUGS

- The template's lag check guards the CI pin, not this file; a change that matters to a user of
  the crate belongs in a release line here.
