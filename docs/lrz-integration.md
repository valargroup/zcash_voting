# LRZ integration

The workspace pins the LRZ wallet family to
`https://github.com/nullcopy/librustzcash` at
`a5353bb4a7eec3b50e90a20f441690b925d5e59e`. This source retains Arti 0.44
and fs-mistrust 0.15. The default Zakura backend, voting circuits, wire
formats and sidecar schema are unchanged.

Applications using this integration must put the same LRZ patches in their
root manifest; Cargo does not inherit dependency manifests' patches. Patch
`equihash`, `f4jumble`, `pczt`, `zcash_address`, `zcash_client_backend`,
`zcash_client_sqlite`, `zcash_encoding`, `zcash_keys`,
`zcash_pool_migration`, `zcash_primitives`, `zcash_protocol`,
`zcash_transparent` and `zip321` to the same Git URL and full revision.
Do not mix registry and Git instances of the wallet types.

Hotkey derivation requires an Orchard spending-key component. The
scan-progress test oracle declares no spend authority because it reads only
the fully scanned height, not balances. NU8 has no activation height on the
LRZ regtest configuration. Ironwood voting eligibility continues to depend
only on NU6.3 activation and the supported V3 note format, not later branch
IDs.
