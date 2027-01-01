# Contributing

## Build and test

Use the `make` targets; they are the only supported entry points. `make check`
then `make test` is the normal cycle and is enough to consider most changes
verified. `make help` lists every target, and
[`AGENTS.md`](AGENTS.md) explains when the heavier suites
(`make test-lrz`, `make test-vct`, `make proofs`) are worth running.

Do not run bare `cargo build` / `cargo test` / `cargo check`: the `zakura` and
`lrz` features pull two mutually exclusive crypto stacks, and the `make` targets
pin a separate `CARGO_TARGET_DIR` per permutation to avoid full-graph rebuilds.

## Code standards

[`AGENTS.md`](AGENTS.md) is the single source of agent and contributor
instructions for this repository, including naming, module layout, and test
placement. `zcash_voting/src/share_policy/` and
`zcash_voting/src/share_tracking/` are the in-repo examples of the target shape.

Before changing helper-share planning, submission, transport, persistence,
polling, or recovery, read
[`docs/helper_submission_invariants.md`](docs/helper_submission_invariants.md).

## Releases and backports

`main` is the development line for the next release. Shipped release series are
maintained on release branches (`release/v3.x`, `release/v4.0.x`,
`release/v5.0.x`, `release/v5.1.x`, `release/v5.2.x`, `release/v5.3.x`,
`release/v5.4.x`, `release/v5.5.x`, and `release/v6.0.x` are currently supported).
Use reviewed automated backports for semver-compatible fixes. New lines use
the `release/vMAJOR.MINOR.x` naming pattern. Read
[Release branches and backports](docs/release-branches.md) before deciding where
a change lands or applying a backport label.

Keep the coordinated Common 4 and LRZ wallet dependency upgrade on 5.2.x and later.
Keep the `zakura-wallet-lib 0.1.0-rc9.6` upgrade on 5.3.x, since it changes the
Zakura wallet types that 5.2.x clients build against.
Keep the Common 5.4 upgrade on 5.4.x, since it changes the public type family
that 5.3.x clients build against.
Keep Common 7 and wallet 0.2 on 5.5.x. The new delegation key and the
Zakura wallet 0.3 upgrade belong on 6.0.x and later.
The 5.1.x line retains its existing dependencies for client compatibility.
