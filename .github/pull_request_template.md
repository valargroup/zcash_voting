## What changed

Describe the behavior change and why it is needed.

## Validation

List the tests or manual checks that cover the change.

## Backport

Apply each label whose maintenance line should receive this change:

- `A:backport/v3.x` for `release/v3.x`
- `A:backport/v4.0.x` for `release/v4.0.x`
- `A:backport/v5.0.x` for `release/v5.0.x`
- `A:backport/v5.1.x` for `release/v5.1.x`
- `A:backport/v5.2.x` for `release/v5.2.x`
- `A:backport/v5.3.x` for `release/v5.3.x`
- `A:backport/v5.4.x` for `release/v5.4.x`
- `A:backport/v5.5.x` for `release/v5.5.x`
- `A:backport/v6.0.x` for `release/v6.0.x`

Keep the Common 4 and LRZ wallet dependency upgrade off the 5.1.x line.
Keep the `zakura-wallet-lib 0.1.0-rc9.6` upgrade off the 5.2.x line.
Keep the Common 5.4 upgrade off the 5.3.x line.
Keep Common 7 and the wallet 0.2 upgrade off the 5.4.x line.
Keep the new delegation key and the Zakura wallet 0.3 upgrade off the 5.5.x line.

Otherwise, leave the target labels unset. See
[Release branches and backports](docs/release-branches.md).
