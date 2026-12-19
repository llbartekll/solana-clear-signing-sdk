# sRFC 39 conformance fixtures

This directory is the executable compatibility contract for the native
renderer. The JavaScript oracle is test-only and pins
`@codama/dynamic-instructions@0.4.1` with `codama@1.10.2`, corresponding to
release commit `34a299b3ee0a9621f9f22b9b1b3f4f2893ef6bfe`.

The engine grows [one standard node at a time](../docs/architecture.md#extending-the-engine).
Each node gets its own synthetic `testProgram` fixture whose `expected.json` is written by
the oracle *before* the Rust side is implemented; the real-program fixtures
then exercise the same nodes on captured bytes.

The [route replay](fixtures/value-flow-route/message.json) is a real
[mainnet transaction](https://explorer.solana.com/tx/23zbQ7bLwQHgx5y7DDpv1Yd9i9ZFW1kRKNhjwAhF1Weu6sAEKwCjyZq1VhF2iqs24wKGLkXQBmaM12QU61sYkYZC)
from [sRFC 41 Appendix A, example 2](https://github.com/solana-foundation/SRFCs/discussions/12).
The capture retains the original message, resolved lookup addresses,
inner instruction group indices and the relevant balance observations
from finalized `getTransaction` at slot 334092668. The account at index 1
started with zero lamports. The token balance at index 2 went from
1385990820 to 1394112642 in base units. Its delta differs from the quote.

The fixture implements the [Jupiter route layout](https://github.com/jup-ag/jupiter-cpi/blob/main/idl.json)
for this one plan and mint scale. The size and four fixed 32-bit words
cover the route discriminator, step count and exact plan. Codama checks
the quoted output, slippage and platform fee, a changed plan and truncated
bytes. The demo additionally pins the complete capture and the fixture IDL,
then exercises the real v0 message. Do not register this fixture for
arbitrary Jupiter messages.

## General Jupiter v6 routes

The [native route decoder](../docs/jupiter.md) uses the separate
[Anchor IDL](../vendor/idl/jupiter-v6.json) read from
[the program's mainnet IDL account](https://explorer.solana.com/address/C88XWfp26heEmDkmfSzeXP7Fd7GQJ2j9dDTUsyiZbUTa)
at finalized slot 483022563. Check the owner against
`JUP6LkbZbjS1jKKwapdHNy74zcZ3tLUZoi5QNyVTaV4`. The first 44 bytes contain
the discriminator, authority and compressed length. The remaining zlib
payload expands to 37890 bytes with SHA-256
`8dfae21e0ccafac0be0b04c499ff07727149c8dcbd636701edbee1cc251acc39`.

`node conformance/oracle/jupiter.mjs` checks the digest and generated
layouts. To update the snapshot, review account order, authority seeds,
amount semantics and nested types before changing the digest and running
the command with `--write`. Rust independently constructs Borsh payloads
from every IDL variant and tests truncations. This test covers twelve
instruction layouts, 229 swap variants and 26 candidate variants. Codama
still verifies the single-plan sRFC 41 fixture independently.

[The mainnet corpus](captures/jupiter-mainnet.json) contains 59 v0, 40 v1
and one legacy transaction. Every packet can be retrieved by its signature
with finalized `getTransaction` in base64 or reconstructed from its JSON
message. The Node tests verify all 122 signatures. Each `loaded` array comes
from historical metadata. The 69 table accounts were read at slot 483034672.
The 151 token and mint accounts came from batches at slots 483024481,
483024491 and 483034687. They exercise reconstruction with state available after execution.
Nine transactions need tables absent from the capture. They retain the
historical message and relevant endpoint balances for a separate Swift replay.
The pending-packet path must reject these transactions.

The 102 expected routes were decoded with a separate Anchor IDL reader.
They span 34 venues or swap variants. `exact_out_route_v2`,
`shared_accounts_exact_out_route_v2` and `shared_accounts_route_with_attestation`
only have synthetic coverage. `innerDebit` and `innerCredit` record observed
transfer flows within each route instruction, including direct WSOL unwrap
and System funding followed by SyncNative. They can differ from net balances.
The tests compare these flows to the instruction bounds for distinct endpoints
in the 91 resolvable transactions. The legacy source mint was unavailable in
the later snapshot. Its expected mint comes from historical balances.

[The demo balance captures](../ios-demo/Tests/jupiter-effects.json) keep
selected RPC rows from three public messages. History uses finalized
balances. Simulation uses the same packets with zero signature slots,
a replacement blockhash and signature verification disabled. Each result
retains its own slot. Neither simulated nor historical balances authenticate
a pending message.

## Synthetic fixtures

- `argument-value` exercises sender-supplied units and scales, including
  nonnumeric data, 255 decimals and `whenInjected`.
- `option-u8` checks both tags, truncated inputs and the position of the
  field following a variable-length option.
- `first-match` pins discriminator order when two definitions overlap.
  A separate Rust check proves the shipped descriptors are disjoint.
- `value-flow-swap` supplies a synthetic swap to the iOS example. Codama
  checks its individual display. The Rust and Swift tests exercise reduction.
- `default-display`: fallback naming and automatic argument field;
- `transfer-checked`: minimal linked-account and online/offline example;
- `struct-argument`: unflattened struct arguments as declaration-ordered JSON,
  `bigint` quoting, option shapes, and the reference `titleCase`;
- `inert-nodes`: PDA, error, account-default, byte-delta and plugin nodes the
  display ignores;
- `defined-types`: `definedTypeLinkNode` inlining, including a link into an
  additional program's defined type;
- `signed-numbers`: `i64` arguments, scaling, and `i64` account fields;
- `date-time-display`, `duration-display`: `dateTimeNumberDisplayNode` and
  `durationNumberDisplayNode`, including ECMAScript date limits, expanded
  years, and the double-precision artefacts of the reference;
- `enum-display`: scalar enums by index (the pinned decoder's `getEnumCodec`
  shape), enum account fields, and option-wrapped displays;
- `enum-u32`: the same enums with a `u32` index, as in the System nonce layout;
- `fixed-string`: fixed-size UTF-8 strings (BOM, NUL, lossy decoding) and a
  string account field used as a unit;
- `size-prefix-string`: `sizePrefixTypeNode` strings with `u32` and `u64`
  prefixes, values after a variable-size string, and prefixes that run past the
  data. No scenario interpolates unsafe text, because the SDK
  [withholds such a sentence](../docs/architecture.md#trust-boundaries);
- `fixed-array`: fixed-count arrays, public-key arrays expanded per element,
  arrays inside options and options inside arrays;
- `cross-program-link`: `accountLinkNode.program` into `additionalPrograms`,
  dangling links, and instructions addressed to an additional program;
- `flatten-struct`: `structFieldDisplayNode.flatten`/`flattenPrefix`,
  nested `skip`, and one-level injection collection.

Real-program fixture sets:

- `system`, `compute-budget`, `associated-token-account`, `token`,
  `token-2022`, `stake` and `memo` use source IDLs pinned in `vendor/idl/`.
  `oracle/author_core_programs.mjs` verifies them before applying the
  derivations in `oracle/lib/derive_tokens.mjs` and `oracle/lib/value_flow.mjs`.
  Compute Budget retains its original bytes. Each `provenance.json` records
  the upstream digest separately from `rootSha256`. The resulting copies and
  manifest are shipped in `bindings/swift/Resources/Srf39Core/`.
  The token generator checks the ordered instruction names, definitions
  changed by our overlays, account layouts and defined types independently
  of the source file pin. Review the affected definitions before updating
  either hash. It also checks the set of checked-amount bindings and compares
  retained instruction layouts after stripping display metadata.
  `pnpm --dir conformance/oracle run author:core:upstream` optionally compares
  the seven pins to the current public IDL bytes on GitHub. This is a read-only
  network check outside CI. It never replaces a vendored file.
- `captures/token-2022/token-2022-snapshots.json` preserves ten finalized
  mainnet instructions, eight mint snapshots and eight token account
  snapshots. Each snapshot has its own slot. Five transfers include
  pre/post destination balances.
- `captures/legacy-messages.json` contains 14 synthetic messages for System,
  SPL Token and Token-2022. The five explicit fee examples also appear in
  the Token-2022 cases with a message digest and instruction index. The iOS
  tests check each SHA-256 digest, round-trip the message bytes and review
  the full instruction sequence.
- `spl-token-transfer-checked`: real Token Program instruction and full Mint
  layout, including trailing bytes and multisig accounts;
- `spl-token-instructions`: the shared SPL Token IDL and cases used by the
  SDK and transaction-parser regression tests (hand-authored display metadata on the upstream wire layout,
  RootNode version `1.0.0`);
- `subscriptions`: the Subscriptions & Allowances program. `root.json` is
  **derived**, not hand-written: `oracle/author_subscriptions.mjs` applies
  two standard Codama visitors to the vendored program IDL and the display
  spec in `display.json`. It links the full Mint layout from the hash-pinned
  SPL Token IDL for transfer decimals. `provenance.json` records both source
  hashes, the visitors, and the resulting `rootSha256`. The visitors rebuild the root
  with the pinned toolchain's `CODAMA_VERSION`, so this RootNode says
  `1.8.0` while the pristine IDL says `1.0.0` (the engine compares the major
  only). Scenarios ending in `-devnet` are derived from the captured devnet
  transactions and are rewritten by `devnet:update`.

The Fixed Delegation demo uses a captured approval for a different mint than
Devnet USDC, recorded as `expectedMint` in the catalog and checked against the
authority snapshot. `devnet:update` also snapshots the Mint account a
delegation's authority names, and `devnet:verify` checks it. The demo therefore
presents that approval scaled by the mint's own decimals (`500000` as `0.5`),
without a USDC label or any symbol. The Recurring Delegation capture has no
authority snapshot (the account has since been closed) and stays raw. The
previous capture with System Program as spender remains in
`createFixedDelegation-system-spender-regression`.

Full Mainnet transaction captures and the test token registry live in
`captures/mainnet/`. They remain covered by `mainnet:verify` and the iOS parser
and rendering tests, but are not packaged in the Subscriptions demo.

The realistic fixture directories include provenance for the pinned upstream
IDL source and their frozen account data. The bundled RootNode hashes are also
verified by the offline snapshot checks.

Scenarios contain raw instruction bytes, ordered account metas, optional raw
account data, and expected display JSON. Field order is significant. An
`expectedError` is used only where linked-account decode must fail; normal
misses compare against `null`.

Only the canonical `InstructionDisplay` is covered by the oracle. The
structural hints and the presentation overlay produced by the high-level
client are SDK derivations: their goldens live in
`crates/solana-clearsign/src/srf39/testdata/hints/` and the Rust suite asserts
that the canonical half of a high-level render equals the strict renderer's
output for every scenario.

## Subscriptions regression coverage

These scenarios exercise the IDL engine used by the demo:

| Scenario | Coverage |
| --- | --- |
| Original recurring delegation capture | `subscriptions/createRecurringDelegation-vendor-bytes`; Rust also checks its program, instruction bytes, ordered addresses and authority data against `vendor/fixtures/recurring_delegation_devnet.json`. |
| Recurring/fixed amounts, offline data, period and expiry boundaries | `subscriptions` oracle cases and SDK hint goldens; `SubscriptionsFixtureTests` checks raw amounts, time hints and suppressed sentences through Swift. |
| Strings whose text differs from their bytes (NUL, byte-order mark, invalid UTF-8) | `system/createAccountWithSeed-{nulSeed,bomSeed,invalidUtf8Seed}` pin the reference's text; Rust checks the `decoded_text_altered` warning on them and its absence for NUL padding. |
| Unusable scales: a wrong account tag, an uninitialized mint, decimals above 19 | Rust `token_bindings_tests` and `presentation_tests`; for a linked mint the canonical value keeps the reference's scaling and only the overlay turns raw. |
| Delegation amounts through the authority and its mint: 5000000 base units → 5 USDC | `*-authority-and-mint` oracle cases keep the canonical amount raw; Rust `token_bindings_tests` covers owner, size, PDA, mint-owner, Token-2022, registry and missing-account failures; Swift checks the scaled overlay and the offline fallback. |
| Fixed, recurring and subscription payment amounts | Cross-program Mint links in all three `transfer*` oracle cases; offline/missing/corrupt mint, zero, maximum `u64`, changed decimals and owner mismatch exercise formatting and annotation boundaries in Rust. Swift checks canonical results and the decode error. |
| Captured recurring payment: 100000 base units → 0.1 USDC | `transferRecurring-devnet`, offline `devnet:verify`, Rust presentation and Swift SDK tests; iOS checks the capture with and without mint data and engine diagnostics for unresolved amounts. |
| Revoke without account lookups, with trailing accounts, with an address label | `revokeDelegation` and `revokeDelegation-with-receiver`; Swift checks offline rendering and labels kept separate from canonical addresses. |
| Unlimited allowance and revocation with unknown token metadata | Swift checks both authority actions with and without the token registry, including the unlimited-allowance wording. |
| Empty/truncated bytes, unknown program/discriminator, missing accounts | `subscriptions` oracle cases, Rust client outcome tests and Swift partial-display test. |
| Token lookup failure, malformed account data, metadata/owner disagreement | SPL Token online/offline/error oracle cases and Rust presentation tests; current async provider callbacks also run through Rust FFI and Swift tests. |
| Instruction layout agrees with the program IDL | `author:verify` reproduces the decorated IDL from the hash-pinned pristine source; the conformance tests decode captured instructions with it. |

Expectations follow the pinned Codama implementation. Missing account metas
can yield a partial display, while undecodable instruction bytes yield no
display; rendering is not transaction validation. Two-hop token lookups are
not part of this contract: delegation approvals and canonical subscribe amounts
remain raw, including the `*-authority-and-mint` scenarios, which supply both
accounts to the reference. The SDK's [explicit token bindings](../docs/integration.md#token-amount-bindings)
separately format the presented subscribe and delegation amounts; transfers read
decimals from their instruction mint account and stay raw when it is unavailable. Account-owner
policy remains a host responsibility; the presentation overlay suppresses token annotations
when fetched owners disagree with registry metadata.

## Running the checks

Install dependencies once (network access may be needed), then verify the
committed fixtures with offline, read-only checks:

```bash
pnpm --dir conformance/oracle install --frozen-lockfile
pnpm --dir conformance/oracle test
pnpm --dir conformance/oracle mainnet:verify
pnpm --dir conformance/oracle author:verify
pnpm --dir conformance/oracle author:core:verify
pnpm --dir conformance/oracle devnet:verify
```

Regenerate oracle expectations only after an intentional compatibility change
(`update` is also a pnpm built-in, so call the script explicitly):

```bash
pnpm --dir conformance/oracle run update
```

Regenerate the derived Subscriptions RootNode after editing `display.json`:

```bash
pnpm --dir conformance/oracle author:subscriptions
pnpm --dir conformance/oracle run update
```

To move a core program to a newer upstream commit, replace its file
in `vendor/idl/`, update its digest and commit in `author_core_programs.mjs`,
then regenerate (also after refreshing a capture that contains their
instructions):

```bash
pnpm --dir conformance/oracle author:core
pnpm --dir conformance/oracle run update
```

The Subscriptions authoring command updates the derived IDL, its provenance, the bundled
copy and the manifest digest together. If display labels change, also
regenerate the SDK's hint goldens with
`UPDATE_HINTS=1 cargo test hints_match_goldens_for_every_fixture`.

Refresh captures only when intended:

```bash
ALCHEMY_API_KEY=... pnpm --dir conformance/oracle mainnet:update
pnpm --dir conformance/oracle devnet:discover   # read-only scan, prints catalog entry drafts
pnpm --dir conformance/oracle devnet:update     # public devnet RPC, no key
```

Discovered entries need a real `title` and `summary` before they go into the
catalog. Both updates refetch every example and write nothing until all of them
pass: transactions are checked for the catalog's signature, slot, message
version, instruction index and opcode; account snapshots for owner, layout
length and a slot not older than the transaction, and on Devnet also for their
embedded mint. Hashes are recomputed on update and compared by the `:verify`
commands. An update fails when an account in the catalog has since been closed.
CI uses only the read-only commands.
