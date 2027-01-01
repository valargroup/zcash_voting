# zcash_voting

Client-side cryptographic library for Zcash shielded voting. Implements proof generation, vote construction, and tree synchronization for the [Zally governance protocol](https://github.com/valargroup/shielded-vote-book).

## Workspace Crates

| Crate | Description |
|-------|-------------|
| **zcash_voting** | Core library: ZKP delegation and vote proofs (Halo2), El Gamal encryption, governance PCZT construction, Merkle witness generation, chain confirmation parsing, SQLite round-state persistence |
| **vote-commitment-tree** | Append-only Poseidon Merkle tree for Vote Authority Notes and Vote Commitments |
| **vote-commitment-tree-client** | HTTP client and CLI for syncing the vote commitment tree from a chain node |

## Architecture

```
zcash_voting
├── config ───────────────────── config resolution + switch decisions
├── vote-commitment-tree-client ─ vote-commitment-tree
├── pir-client / vote-nullifier-pir types
├── voting-circuits ───────────── ZK delegation + vote proofs
└── librustzcash crates ───────── pczt, zcash_keys, zcash_client_sqlite, ...
```

The config resolver itself is transport-agnostic. Wallets choose the static
config source and network transport, fetch bytes, and pass those bytes into
`zcash_voting::config`. The `wallet-example::example_config` module shows a
direct HTTPS implementation for Rust consumers that do not need a custom
transport.

## Zakura voting eligibility

The Zakura wallet counts Ironwood receipts and change at the original key and
any registered switched key. Notes must be unspent at the snapshot height.
One-time receivers are excluded. A holder can delegate without switching.
For example, 5 ZEC at the original key and 2 ZEC at the switched key give
7 ZEC before bundle rounding and privacy trimming. The LRZ wallet keeps
its existing rules.

Use `recoverable_bundle_policy_v2()` for previews, signing and recovery in
new rounds. Each proof covers up to five notes and two receivers. A receiver
is a viewing key paired with a scope (receipt or change). For example,
0.0625 ZEC of original change and 0.0625 ZEC of switched change now reach
the 0.125 ZEC minimum together. Adding an original receipt would need a
second proof.

The planner compares complete plans by voting weight after rounding and
privacy trimming, preferring fewer proofs on ties. It keeps the separate-key
plan as a fallback. It searches all compatible groupings within ten-note
windows before trimming. For larger wallets it tries windows ordered by
value and by fractional ballot remainder. If whole ballots are still
missing, it also puts complementary fractions together before searching
each window. These bounded searches keep planning practical but do not
guarantee a global optimum.

Pass the wallet scanner’s consensus parameters to `SqliteWalletDbOpener` or
`select_notes_with_lwd`. Switched-note selection returns an error if the
parameters lack a NU9 activation height, including on private forks.

For accounts with a switched key and snapshots at or after NU9 activation,
selection waits for hybrid payload
coverage through the wallet's known tip. A compact-only scan can miss payments
even when its ordinary scan height has reached the snapshot. The wallet reports
coverage through the tip, so a gap after the snapshot also delays selection.

Where possible, finish an in-progress round before the chain switches
delegation keys. If the selected notes change after an upgrade, the library
refuses to replace the saved plan. Keep the original voting database for
recovery. See [Upgrading from 5.5](zcash_voting/README.md#upgrading-from-55).

### Hardware signing

The transaction the signer authorizes spends a note at the account's original
receiver. Mixed-key bundles derive padding from the first note's receiver.
Single-key bundles keep external padding. The proof ties all receivers to
the account's signing and nullifier keys, so a device that derives only the original account address can
recognize the spend as its own.

By default the payment to the voting hotkey is built without an outgoing
viewing key. Ledger needs one to recover and display that output: enable
`with_ledger_output_review()` before the first delegation setup, and the
output's recovery data is encrypted with the original account's external
outgoing viewing key.
See [the signing transaction](docs/delegation-signing-transaction.md).

The delegation circuit in `voting-circuits 0.17.0-rc.0` uses a different
verifying key from the 0.16 series. The vote chain must use the new key
before wallets offer this flow.

Confirm the flow on the target device before offering delegation. A successful
software signature or QR round trip alone does not establish device
compatibility.

## Building

Use the supported Make targets, which keep separate build directories for each
backend:

```bash
make check  # type-check the default Zakura stack
make test   # run the default Zakura test suite
```

Use `make test-lrz` for LRZ/backend-feature changes and `make test-vct` for
changes to the tree crates. Run `make help` for the complete list.

## Releases and Branching

`main` is the development line for the next release. Each shipped release
series is maintained on a `release/vMAJOR.MINOR.x` branch, and semver-compatible
fixes reach those branches through reviewed automated backports rather than
direct pushes. The historical `release/v3.x` branch and the
`release/v4.0.x` and `release/v5.0.x` lines are currently supported.

See [Release branches and backports](docs/release-branches.md) for the backport
labels and the rules for what may ship on a maintenance line, and
[CONTRIBUTING.md](CONTRIBUTING.md) for the build, test, and code standards.

## Wallet API Lifecycle

**Upgrading from 5.4?** See [Migrating to 5.5](docs/migrating-to-5.5.md) before opening an existing wallet.

**Upgrading from 5.3?** See [Migrating from 5.3 to 5.4](docs/migrating-to-5.4.md)
for the Common 5.4 dependency matrix and wallet API changes.

**Upgrading from 5.2?** See [Migrating from 5.2 to 5.3](docs/migrating-to-5.3.md)
for the wallet crate floors and wallet database guidance, then the 5.4 guide.

**Upgrading from 5.0 or 5.1?** See [Migrating from 5.1 to 5.2](docs/migrating-to-common-v3.md)
for the Common 4 dependency and type changes, then the 5.3 guide.

**Upgrading from v3.x or v4.0.x?** Start with
[Migrating to v5](docs/migrating-to-v5.md) and the
[v5 release notes](CHANGELOG.md#v500). The guide distinguishes the release
lines, maps removed APIs to their replacements, and explains the limits on
upgrading a wallet with in-flight legacy submissions.

New integrations should import `zcash_voting::prelude::*` and use the SDK's
round and share-tracking drivers:

1. Open the wallet's voting sidecar and persist bundle setup through
   `DelegationPipeline::setup_bundles` or the `round` APIs. Bind the round,
   authenticated proposal roster, network, and voting hotkey to a
   `RoundExecutor`.
2. Record choices and explicit skips with `set_ballot_intents`. Supply a
   `RoundHostSource` with fresh timing, authenticated service configuration,
   and delegation signing inputs. Software wallets supply a `SpendAuthSigner`;
   compatible external signers supply device signatures. Root wallet seeds stay in the
   wallet.
3. Call `RoundDriver::run`. It selects work from durable state, overlaps
   independent bundles, owns chain submission/recovery and initial helper
   delivery, and returns a `RoundRunReport`. Read its stop reason, failures,
   and durable effects before deciding whether to collect input or run again.
4. Run `ShareTrackingDriver` for pending helper shares, including after restart.
   The default foreground plan confirms only the designated immediate share;
   chain confirmation and remaining helper confirmation are separate milestones.

Fresh local delegation and chosen proposals are submitted together through
`delegate-and-cast-vote-batch`, including a single chosen proposal. This path
needs no initial vote-tree sync. Existing standalone and imported delegations
keep their recovery paths; multiple due proposals on an existing delegation
use `cast-vote-batch`. The target chain must support these routes. Atomic
transactions reveal that the included proposal actions were submitted together.

Use `HyperTransport::with_route` over a host `RouteHttp` for Tor or proxies,
and bind routed transports for PIR and tree sync as well as helper and chain
traffic. `PirFleet` supplies endpoint failover. The SDK handles request
encoding, timeout classification, and durable dispatch evidence.

Stage APIs remain available for specialized integrations. `delegate` owns
setup, proof reuse, and signing requests; `vote` owns commitment preparation and
persistence; `ChainSubmissionClient` owns submission and confirmation; and
`ConfirmedVote` owns initial helper submission. Hosts do not parse chain events,
write confirmation columns, or execute `NextStep` values themselves.
`session::resume_plan` remains a read-only projection for UI and recovery status.

See the [migration walkthrough](docs/migrating-to-v5.md#replace-the-host-workflow),
[wallet examples](wallet-example/src),
[delegation signing transaction](docs/delegation-signing-transaction.md),
[capability handoff](docs/exporting-to-external-software.md), and
[optional observability](docs/observability.md).

## Dependency Strategy

The LRZ backend uses one Ironwood dependency stack:

- **`orchard 0.15`** from [zcash/orchard](https://github.com/zcash/orchard),
  with `unstable-voting-circuits` enabled for the governance proof paths.
- **`pczt 0.9.3`, `zcash_client_backend 0.24.0`,
  `zcash_client_sqlite 0.22.0`, `zcash_keys 0.16.1`,
  `zcash_primitives 0.30.1`, and `zcash_protocol 0.10.5`** from published
  librustzcash releases.
- **`voting-circuits 0.12.1`** from
  [valargroup/voting-circuits](https://github.com/valargroup/voting-circuits)
  for the delegation and vote proof circuits.

`vote-commitment-tree` and `vote-commitment-tree-client` default to Zakura and
select their proving stack through mutually exclusive `zakura`/`lrz` features;
build with `--no-default-features --features lrz` for the LRZ VCT backend.

The published `zcash_voting` crate defaults to Zakura and exposes LRZ through
the mutually exclusive `lrz` feature. Wallet-family selection is consolidated
in published `zakura-wallet-lib 0.1.0-rc5`, whose complete `zakura` and `lrz`
modes never weak-reference both backend families. Gemini selects
`zcash_voting` with `default-features = false, features = ["lrz"]`; Vizor uses
the defaults. External-consumer regression tests verify that Gemini's Cargo
lockfile and resolved metadata contain no Zakura forks.

`Cargo.toml` is the source of truth for version and feature requirements, and
`Cargo.lock` records the exact package sources and versions used by this branch.
The current PIR and IMT releases require Rust 1.97 or newer.

## FFI

Mobile FFI bindings live in [zcash-swift-wallet-sdk](https://github.com/valargroup/zcash-swift-wallet-sdk) (hand-rolled C FFI + Swift wrappers). This repo is a pure Rust workspace.

## License

TODO
