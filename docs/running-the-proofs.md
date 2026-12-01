# Running the proofs

This page is the long form of the README's note on the crate's Kani proofs: how to install Kani,
run the harnesses, read a passing run and replay a falsification patch.

The proofs need Kani, which `rustup` does not install. Install it once, with network access,
since the setup step downloads a model checker:

```sh
cargo install --locked \
  kani-verifier --version 0.68.0
cargo kani setup
```

CI uses version 0.68.0, and another version may verify differently.

Then `cargo kani`, from the crate's directory, runs every harness; the README gives their count,
the time they take and the memory they need. To run one harness, give its full path and `--exact`:

```sh
cargo kani --harness verification::the_header_parsers_are_total --exact
```

A passing run prints several lines that look alarming. Expect all of them:

- `warning: use of an unstable feature`, about `#![feature(register_tool)]`, which Kani sets.
- `warning: Found the following unsupported constructs`, followed by "Verification will fail if
  one or more of these constructs is reachable". A run that ends in `VERIFICATION:- SUCCESSFUL`
  never reached them.
- Hundreds of `aborting path on assume(false)` lines. They mark paths that a harness's assumptions
  rule out.
- Checks described as unreachable code. They report code that cannot run, and none is a failure.
- Checks, one or more in each harness, described as `internal error: entered unreachable code`, in
  `kani::rustc_intrinsics::ToISize`, inside Kani's own library. Each reads `Status: SUCCESS`: the
  description names what the check guards, and the check passed.
- Source paths under `/home/runner/.rustup`, a directory that does not exist on your machine. They
  come from the toolchain Kani ships.

Trust the last line of the run. For the whole set it reads
`Complete - <count> successfully verified harnesses, 0 failures, <count> total.`, with the count
the README gives.

## Running one falsification patch

```sh
patch -p1 --no-backup-if-mismatch < falsifications/verification.the_header_parsers_are_total.patch
cargo kani --harness verification::the_header_parsers_are_total --exact   # ends VERIFICATION:- FAILED
git checkout -- src
```

The harness name is the part of the patch's file name after `verification.`. The module path is
the part up to it, with `::` for each dot: the patch `device_state.verification.<harness>.patch`
replays with `--harness device_state::verification::<harness>`. The run ends with
`Complete - 0 successfully verified harnesses, 1 failures, 1 total.`. Which checks fail depends on
what the harness proves. A harness with assertions fails at the assertion the patch breaks, and the
failed check carries the assertion's message. A harness that proves only that a function never
panics, such as `the_header_parsers_are_total`, has no assertion of its own. Its patch removes a
length check, so the failed checks are the panics that check prevented. Here they are many checks
described as `index out of bounds: the length is less than or equal to the given index`, at the
line the patch exposed. `git checkout -- src` reverts the patch.
