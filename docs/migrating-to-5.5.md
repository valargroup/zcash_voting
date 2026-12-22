# Migrating from 5.4 to 5.5

## Before opening a wallet

Version 5.5.2-rc.7 uses `zakura-wallet-lib` 0.2.0-rc.14 and `zakura-pczt`
0.2.0-rc.9. Upgrade the wallet facade, backend, SQLite and PCZT together. Moving
from 5.5.2-rc.5 or later requires no database migration and leaves voting formats
unchanged.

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

| Crate | 5.5.1 | 5.5.2-rc.7 |
| --- | --- | --- |
| zcash_voting | 5.5.1 | 5.5.2-rc.7 |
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

## Delegation submissions

If you construct public structs directly, supply `key_fingerprint` on
`DelegationProofResult` and `proof_key_fingerprint` on `DelegationSubmission`.
Forward the fingerprint when present in the `X-Vote-Delegation-Key-V1`
header. See the [changelog](../CHANGELOG.md#v550) for the Ledger and
vote-chain requirements introduced on the 5.4 maintenance line.
