# Migrating from 5.4 to 5.5

## Before opening a wallet

The default Zakura backend now uses `zakura-wallet-lib` 0.2.0-rc.3.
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

For 5.5.0, use wallet 0.2.0-rc.2. The table below covers 5.5.1.
Update direct dependencies together. Common 5.4 and Common 7 expose
different Rust types, so an application sharing keys, notes or protocol
types with the default backend needs to use the same family.

| Crate | Version |
| --- | --- |
| zcash_voting | 5.5.1 |
| vote-commitment-tree | 0.10.0 |
| vote-commitment-tree-client | 0.12.0 |
| voting-crypto-deps | 0.6.0 |
| voting-circuits | 0.16.0 |
| imt-tree | 0.9.0 |
| pir-types | 0.10.0 |
| pir-client | 0.11.0 |
| Zakura Common crates | 7.0.0 |
| Zakura wallet, client backend, SQLite and PCZT | 0.2.0-rc.3 |

The upstream LRZ backend keeps its existing type family. Select one backend
throughout the dependency graph.

## Delegation submissions

If you construct public structs directly, supply `key_fingerprint` on
`DelegationProofResult` and `proof_key_fingerprint` on `DelegationSubmission`.
Forward the fingerprint when present in the `X-Vote-Delegation-Key-V1`
header. See the [changelog](../CHANGELOG.md#v550) for the Ledger and
vote-chain requirements introduced on the 5.4 maintenance line.
