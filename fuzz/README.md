# Fuzz targets of `universal_serial_bus_host`

The targets use cargo-fuzz and need a nightly toolchain. From the repository root:

```sh
cargo install --locked cargo-fuzz
cargo +nightly fuzz list
cargo +nightly fuzz build
```

The weekly workflow runs every target for a bounded time, at most five minutes each. To run one
by hand for a minute:

```sh
cargo +nightly fuzz run <target> -- -max_total_time=60
```

libFuzzer keeps the inputs it finds in `corpus/<target>` and a crashing input in
`artifacts/<target>`, both beside this file, and git ignores both: the corpus is each run's
working state, not committed inputs. A crash input is not committed either: it becomes a
regression test in the crate, beside the code it broke.

## `universal_serial_bus_host_configuration` and `universal_serial_bus_host_boot_report_changes`

A USB device is whatever a stranger plugged in, and every descriptor and report it sends is a byte
string it chose. The configuration target hands one string to the device descriptor parser, the
control packet size reader, the configuration header, interface and endpoint parsers, the typed
configuration walk and the match to a boot keyboard, and hands both walks the same string once
more with its `wTotalLength` set to the string's length, so that they are reached by every input
and not only by those whose total fits. It holds the properties the walks exist for: each endpoint
is paired with the last interface before it, and an endpoint the keyboard match names is an
interrupt IN endpoint whose packet size fits a boot report. The crate's Kani harnesses prove the
walk and the match total up to 25 bytes in any shape and 41 bytes in one fixed shape, so a longer composite configuration, with lengths and types that
disagree, is what the fuzzer adds.

The report target feeds two eight-byte reports to the parser and, for each pair it accepts, holds
`changes` to at most twenty events and to none for a report set against itself. The harnesses prove
the bound and the order for every pair, so this target checks that the parser's acceptance and the
difference agree.

## `universal_serial_bus_host_report_descriptor`

A human interface device's report descriptor is a byte string the device chose, and the host
parses it before it reads a single report. The target hands one string to the item reader and to
the main item parser. It holds that the items tile the string, each starting where the last
ended, that a parse without a refusal closes every collection it opens and keeps within its bound
on nesting, and that each field's usages count what they yield and `nth` lands where single steps
do. The Kani harnesses prove the same up to 8 bytes; a real descriptor is 50 bytes to a few
kilobytes long, which is what the fuzzer adds.
