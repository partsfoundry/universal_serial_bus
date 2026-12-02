# The class modules' proofs

The README lists the proofs about chapter 9. These are the other twenty-three, about the class
modules. Each holds for every input up to the bound it names. The boot keyboard's and the hub's
are in `src/verification.rs`, and each later module's in a `verification` module at the end of its
own file.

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

One is about the boot keyboard's lights:

- `the_lights_report_sets_one_bit_for_each_light`: for every combination of the five lights,
  `Lights::to_le_bytes` sets the bit of each light that is lit and no other. For every interface
  number, `set_lights` builds the eight bytes Human Interface Device (HID) 1.11 section 7.2.2
  gives.

Four are about the hub:

- `the_hub_parsers_are_total`: for every byte string of up to 39 bytes, the hub descriptor, port
  status and hub status parsers never panic. 39 bytes holds the descriptor of a hub of 255 ports.
- `the_status_change_bitmap_names_no_port_past_the_count`: for every hub of up to 15 ports and
  every bitmap of up to 3 bytes, the bitmap reader names no port past the hub's port count. It
  names the hub and the ports in ascending order, each once, and names every bit set in the bitmap.
- `the_hub_match_is_total_and_accepts_only_an_interrupt_in`: for every configuration of up to 25
  bytes, `find_hub` never panics, and what it accepts is an interrupt `IN` endpoint numbered above
  zero with room for a bitmap.
- `a_hub_port_step_is_total_and_stays_in_bounds`: from every stage the port plan can stand in, and
  for every reply of up to 4 bytes, one step of `PortConnection` never panics. Its debounce and
  reset times never pass their timeouts and stay whole multiples of their step. It clears a change
  bit only when the port reported it, and every request goes to its own port. It resets a port
  only after a status read showed a device connected to a powered port. By induction every run of
  the plan stays in bounds. The harness does not prove that a run ends, since a hub may report a
  new connection during each reset.

Two are about the boot mouse, in `src/boot_mouse.rs`:

- `the_boot_mouse_match_is_total_and_accepts_only_an_interrupt_in`: for every configuration of up
  to 25 bytes, `find_boot_mouse` never panics, and what it accepts is an interrupt `IN` endpoint
  numbered above zero, at least three bytes wide.
- `the_mouse_report_parser_is_total_and_reads_the_first_three_bytes`: for every buffer of up to
  eight bytes, `MouseReport::parse` never panics, accepts exactly the buffers of three bytes or
  more, and reads the buttons, X and Y from bytes 0, 1 and 2.

Four are about mass storage, in `src/mass_storage.rs`:

- `the_mass_storage_match_is_total_and_accepts_only_two_bulk_endpoints`: for every configuration
  of up to 32 bytes, `find_mass_storage` never panics, and what it accepts is one bulk `IN` and
  one bulk `OUT` endpoint, each numbered above zero with packets of at least a byte.
- `the_command_block_wrapper_is_built_exactly_as_section_five_one_lays_it_out`: for every tag,
  transfer length, direction and logical unit, and every command block of up to 17 bytes,
  `CommandBlockWrapper::new` never panics. It accepts exactly the blocks of 1 to 16 bytes, names
  the length it refuses, and `to_le_bytes` puts every field where the transport puts it.
- `the_maximum_logical_unit_reader_is_total_and_accepts_only_one_byte_up_to_fifteen`: for every
  reply of up to two bytes, `maximum_logical_unit` never panics. It accepts exactly one byte of at
  most 15 and answers that byte, and a refusal names the length or the byte.
- `the_status_check_is_total_and_accepts_only_valid_meaningful_answers`: for every command and
  every answer of up to 14 bytes, `check_status` never panics. It accepts only 13 bytes with the
  status signature and the command's tag, whose residue is within the transfer unless the status
  is a phase error.

Five are about any human interface device, in `src/human_interface_device.rs`:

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
  depth, saved state count, report id and logical minimum within the parser's bounds, any count of
  usages waiting and any `Usage Minimum` waiting for its maximum, one more short item with any
  prefix and data never panics. It refuses and stops, opens one collection, closes one that is
  open, yields a field, or reaches the end, which it accepts only with no collection open. It
  accepts no main item while a range is open. The parser starts with none open, so by induction it
  never closes a collection it did not open and closes every one it opened in a descriptor it
  accepts.
- `a_broken_usage_range_is_refused_where_it_breaks`: for any three local items, each a `Usage`,
  `Usage Minimum` or `Usage Maximum` with a value up to 2, before an `Input`, the parser accepts
  the field exactly when a model that pairs each minimum with the maximum after it does, and
  otherwise refuses with the model's variant at the model's offset. The accepted field counts the
  model's usages and keeps the three items.
- `a_field_yields_its_usages_in_item_order`: for any three such items the parser accepts, the
  usages are the model's list in order, `nth` lands on any one of them, and the count left is
  exact at every step.

Three are about a serial port, in `src/communications_device.rs`:

- `the_serial_port_match_is_total_and_accepts_only_a_whole_pair`: for the 67-byte shape of a
  serial port, cut at every length, `find_abstract_control_model` never panics. It accepts only a
  serial protocol, the data interface the union names, and endpoints of the right type and
  direction.
- `the_line_coding_reader_is_total_and_round_trips`: for up to eight bytes, it accepts only seven
  bytes with defined codes and writes them back unchanged.
- `the_serial_state_reader_is_total_and_accepts_only_a_serial_state`: for up to 12 bytes, it
  accepts only a `SERIAL_STATE` notification with no reserved bit set.
