# The stranger cadence

The release's whole claim is that a stranger, given this repository and nothing else, can build
the crate and run its proofs from the README alone. A real agent runs that check on a
cadence, and the weekly `stranger cadence` job fails when the
last run is past 28 days.

What a run is:

1. Clone the repository fresh.
2. Follow the README and nothing else: build, test, and run the proofs.
   The README must name the build and test commands (with any feature a test target needs), the
   bare-metal build with `rustup target add`, the Kani install before the first `cargo kani`, how
   long the proofs take and how to run one harness, what a passing run prints that looks alarming,
   how to run and revert one falsification patch, and how to check the minimum Rust version.
   Each one it lacks is a finding.
3. Note every place the README lied, omitted, or assumed. Those are findings against the README,
   not against the stranger.
4. Record the date on the line below.

Last run: 2026-12-01

Result of that run: the stranger reached a passing build, 40 unit tests and 27 documentation
tests, the bare-metal builds, the minimum version, all 6 Kani proofs in about 6 minutes, one
falsification patch and both fuzz targets. It built and ran a program of its own against the
crate without reading any source file. Kani and the toolchains were already installed, so the run
could not show whether the install steps work. It found one false claim and sixteen gaps, and
[the run's record](stranger-test-run-2026-12-01.md) gives each one with its fix.
