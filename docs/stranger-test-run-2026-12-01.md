# Stranger run, 2026-12-01

The first run of this repository's stranger test, before the first release of this Universal
Serial Bus (USB) boot keyboard crate. This page records what the stranger did, what it found, and
what the README and rustdoc say as a result.

## How it was run

- A fresh agent session, model Opus. Its instructions said that any project-instruction or memory
  text in its context concerned other projects and that it should ignore that text.
- Its working directory held a fresh clone of `main` from GitHub at `09baf33`. Its instructions
  confined it to that directory and forbade reading anything outside it.
- The operator withheld the answer key by deleting `docs/stranger-test.md` and committing the
  deletion in the clone.
- Its guides were the README and the rustdoc (from `cargo doc --no-deps`), and it had to report
  as a finding every other file it read. It read none. It applied one falsification patch without
  reading it, and listed `fuzz/fuzz_targets/` to learn the target names, since the README gave
  none.
- Task text, in short: get the crate building and its tests, documentation and proofs passing from
  the README, and do what the README says about the bare-metal build, one harness, one
  falsification patch, the minimum Rust version and fuzzing. Then, in a separate crate with a path
  dependency on the clone, write a program that uses the crate the way a host driver would, and
  try every refusal the docs suggest. It was asked to say whenever it guessed and to write down
  every question it would have asked a person.
- Every cargo command ran under a 12 GiB memory cap. The session ran for about 11 minutes, most of
  it the proof run.

## Result

| Measure | Outcome |
|---|---|
| Build | passed, `cargo build`, no warnings |
| Tests | passed: 40 unit tests and 27 documentation tests, each set in 0.01 seconds |
| Documentation | `cargo doc --no-deps` passed with no warnings |
| Bare-metal builds | passed for `x86_64-unknown-none`, `aarch64-unknown-none-softfloat` and `riscv64imac-unknown-none-elf` |
| Minimum Rust version | 1.85 tested and built; 1.84 stopped at the manifest |
| Proofs | passed: `cargo kani`, 6 of 6 harnesses, in 6 minutes 22 seconds at a peak of 2.25 gigabytes; the slowest took 219, 93 and 30 seconds |
| One harness | `the_header_parsers_are_total`, 4.0 seconds |
| One falsification patch | applied 32 lines off, failed the harness with 18 index-out-of-bounds checks, reverted clean |
| Fuzzing | both targets for 30 seconds each, no crash; the command was a guess |
| Its own program | compiled and ran: a device descriptor, packet sizes at every speed, a keyboard and mouse configuration cut at every length, the setup packets as bytes and back, a series of reports diffed into changes, the evdev table, and about 30 refusals |
| Files read beyond README and rustdoc | none |
| Tools installed by the stranger | none. Kani 0.68.0, cargo-fuzz 0.13.2, the 1.85 and nightly toolchains and the bare-metal targets were already on the machine, so the run did not test the install path |

Kani printed the warnings the README lists, and six checks described as
`internal error: entered unreachable code` that it did not list. Each reported success.

## Questions, from its write-up

1. Is falling through to a second keyboard interface intended? If so, the BUGS line is stale.
2. Should a configuration read cut short have its own refusal instead of `NoInterruptIn`?
3. Which four rows of the evdev table differ from the Linux table?
4. How is a person meant to run the fuzz targets, and should git ignore `fuzz/corpus`?
5. How does a host get `bMaxPacketSize0` out of the first eight-byte read?

## Findings, and what changed

| # | Finding | Change |
|---|---|---|
| 1 | False claim: the BUGS line said the first boot keyboard interface wins. An interface 0 keyboard with only a 4-byte endpoint, or none, falls through to interface 1. | The fall-through stays. The BUGS line and `find_boot_keyboard` say what the walk answers, and a test pins it. |
| 2 | The `find_boot_keyboard` summary said the first interrupt `IN` endpoint. A 4-byte one before an 8-byte one yields to the second. | The summary names every condition, and a test pins the case. |
| 3 | A configuration cut at bytes 18 to 33 read as `NoInterruptIn`, a broken device, where it was a short read. | The walk refuses a buffer shorter than `wTotalLength` as the new `DescriptorError::Incomplete`. |
| 4 | A descriptor cut by the buffer, and a lone trailing byte inside `wTotalLength`, were dropped without a word. | The walk refuses both as `Malformed`, and covers exactly `wTotalLength`. |
| 5 | Nothing read the control packet size code from the first eight bytes, which `DeviceDescriptor::parse` refuses. | The new `control_packet_size_code` reads it, with the length and type checked first. |
| 6 | A keyboard offered only at alternate setting 1 gets `NoBootKeyboard`, which its doc did not say. | The doc says so, and a test pins it. |
| 7 | `set_idle_forever` called idle forever the default in practice. The Human Interface Device (HID) class definition 1.11 section 7.2.4 recommends 500 milliseconds for keyboards. | The text follows section 7.2.4 and says why a resent report changes nothing. |
| 8 | `set_boot_protocol` spoke of the driver, which this crate is not. | The text leaves the stall to the host. |
| 9 | The README said 140 of 144 rows agree with Linux, and `evdev_code` said six things are open, with no rows named. | Both name the four rows that differ, and say how the six choices relate to them. |
| 10 | The README said the failed check names the assertion. A totality harness has none, so the checks are index-out-of-bounds ones. | The README says how each kind of harness fails. |
| 11 | The falsification patches applied lines off. | All six are regenerated, each fails its harness, and the clean tree verifies. |
| 12 | No fuzzing command, and a run left an untracked `fuzz/corpus/`. | The README gives the command, and git ignores the corpus. |
| 13 | The warnings list lacked six `internal error: entered unreachable code` checks. | The list names them. |
| 14 | `BootReport::parse` skips reserved byte 1 without saying so. | Its doc cites HID 1.11 sections B.1 and F.4. |
| 15 | A modifier in byte 0 and again as a usage in a slot gave two presses. | Fixed: a modifier is held when its bit is set or its usage is in a slot, and `changes` documents duplicates. |
| 16 | The minimum-version text did not say how 1.84 fails. | It says 1.84 stops at the manifest, on edition 2024. |
| 17 | The errors text of `DeviceDescriptor::parse` appeared twice. | Once now. |

## Confident wrong answers

The stranger expected the crate to refuse a configuration with a bad keyboard at interface 0 and
a good one at interface 1, as the BUGS line said. It got interface 1. It expected a short buffer
to give a truncation-like refusal and got `NoInterruptIn`, and it expected a refusal of a trailing byte and
saw the walk skip it.

## Limits of this run

- Kani, the toolchains and cargo-fuzz were already installed. A machine without them would test
  the install steps, and nobody has done that.
- The stranger was a fresh session but not a separate process with a stripped configuration. Its
  instructions asked it to ignore outside instructions and files, and nothing enforced that.
- The operator is not the stranger. The operator wrote the fixes from the stranger's findings, and
  no second run has checked them.
