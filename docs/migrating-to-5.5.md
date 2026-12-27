# Migrating from 5.4 to 5.5

## Before opening a wallet

Version 5.5.2-rc.11 uses `zakura-wallet-lib` 0.2.0-rc.14 and `zakura-pczt`
0.2.0-rc.9. Upgrade the wallet facade, backend, SQLite and PCZT together. Moving
from 5.5.2-rc.5 or later requires no database migration. The round plan
view gained a required field in rc.8.

Upgrading from rc.10 requires no application changes. In rc.11, the planner
can reuse confirmed bundles while recovering others. Revalidating an unchanged
bundle policy also preserves the cached summaries.

Upgrading from rc.9 requires no application changes. In rc.10, the SDK saves
each helper acceptance as it arrives. Other shares can start while slower
helpers are still responding. If a write fails, the SDK still saves the
other replies it can verify. Parallel runs can start another bundle while
a confirmed bundle finishes delivery. The limits on proving, chain work and
helper requests stay the same.

Upgrading from rc.8 also requires no application changes. In rc.9, the driver can
start the bundle carrying the immediate share earlier during delegation
preparation and casting. Observers can use `proving::worker_queue_wait` to
distinguish time waiting for a worker from time waiting for admission.

If you are upgrading from 5.5.2-rc.5 or earlier and match exhaustively on the
backend's `NoteSelection`, handle the `ProactiveConsolidation` variant.
Consolidation during a payment is opt-in.

If you are upgrading from 5.5.2-rc.4 or earlier, wallet 0.2.0-rc.12 introduced
a table for temporary change reservations and preserved existing address
exposure records.

Upgrading from 5.4 also adds coinbase status to the wallet database for
compact PQ transparent transactions.
Back up the wallet before upgrading. Once the new SQLite library initializes
the wallet, older builds cannot open it. Test upgrades on a copy if you need
to keep using a 5.4 build.

The upgrade converts valid signed Vizor payment requests saved in the
experimental PCZT v4 format to ZIP 374 v3. It preserves signed transaction
bytes and expiry. An expired payment stays expired. Damaged records stay
in the database and cannot be rebroadcast. Cancel and recreate unsigned
experimental requests. Recreate older v3 Sapling requests affected by the
anchor encoding change.

The voting database separately moves to schema 25. Older saved proofs have
no key fingerprint and can still be submitted without the header.

## Updating Rust dependencies

For 5.5.0, use wallet 0.2.0-rc.2. The table compares 5.5.1 with the release candidate.
Update direct dependencies together. Common 5.4 and Common 7 expose
different Rust types, so an application sharing keys, notes or protocol
types with the default backend needs to use the same family.

| Crate | 5.5.1 | 5.5.2-rc.11 |
| --- | --- | --- |
| zcash_voting | 5.5.1 | 5.5.2-rc.11 |
| vote-commitment-tree | 0.10.0 | 0.10.1-rc.3 |
| vote-commitment-tree-client | 0.12.0 | 0.12.1-rc.3 |
| voting-crypto-deps | 0.6.0 | 0.6.1-rc.3 |
| voting-circuits | 0.16.0 | 0.16.1-rc.3 |
| imt-tree | 0.9.0 | 0.9.1-rc.3 |
| pir-types | 0.10.0 | 0.10.1-rc.3 |
| pir-client | 0.11.0 | 0.11.1-rc.3 |
| Zakura Common crates | 7.0.0 | 7.0.1-rc.3 |
| Zakura wallet and SQLite | 0.2.0-rc.3 | 0.2.0-rc.14 |
| Zakura client backend | 0.2.0-rc.3 | 0.2.0-rc.14 |
| Zakura PCZT | 0.2.0-rc.3 | 0.2.0-rc.9 |

The upstream LRZ backend keeps its existing type family. Select one backend
throughout the dependency graph.

## Round plans

Starting with 5.5.2-rc.8, include `share_delivery` when constructing
`session::RoundPlan` or `wire::RoundPlanView` directly. Update exhaustive
patterns to bind the field or use `..`. If you cached serialized plan views
from earlier versions, rebuild them from the voting database with
`session::resume_plan` before converting them to the new view. Older views
lack the required field.

Use `share_delivery` to display recorded progress. A share can have a receipt
from one helper while still waiting for its remaining placements. Continue
to use `has_unconfirmed_shares` to schedule background tracking.

## Delegation submissions

If you construct public structs directly, supply `key_fingerprint` on
`DelegationProofResult` and `proof_key_fingerprint` on `DelegationSubmission`.
Forward the fingerprint when present in the `X-Vote-Delegation-Key-V1`
header. See the [changelog](../CHANGELOG.md#v550) for the Ledger and
vote-chain requirements introduced on the 5.4 maintenance line.
