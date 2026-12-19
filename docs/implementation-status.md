# Solana previews through v0.5.0

This report records the checks for [Swift 0.5.0](https://github.com/llbartekll/solana-clear-signing-sdk/releases/tag/0.5.0)
as of 2026-12-18. See [token identity](jupiter.md#token-identity) for the later
demo integration. Swift release tags and Rust crate versions are
[independent](release.md#versioning).

## Coverage

The seven bundled programs cover **150 instruction descriptors**. Each has
a successful reference display and a discriminator that does not overlap
any other descriptor in its program. The [generator](../conformance/oracle/author_core_programs.mjs)
checks source digests, derives the display documents, validates them with
Codama and verifies the Swift bundle and manifest. Program coverage refers
to the pinned IDLs. A deployed program may support different versions.

| Program | Upstream operations covered | Descriptors | Reference cases | Notes |
| --- | ---: | ---: | ---: | --- |
| System | 14/14 | 14 | 37 | Transfers and creation resets |
| Compute Budget | 5/5 | 5 | 22 | Original IDL bytes |
| Associated Token Account | 4/4 | 5 | 9 | Also handles an empty legacy Create instruction |
| SPL Token | 27/28 | 32 | 44 | Split SetAuthority and UnwrapLamports by discriminator |
| Token-2022 | 75/100 | 76 | 108 | Split UnwrapLamports and keep explicit fees separate |
| Stake | 17/17 | 17 | 48 | Legacy sysvars are projected out for display only |
| Memo | 1/1 | 1 | 10 | MemoSq4 only. Treat the text as untrusted |

The [additional replays](../conformance/captures/mainnet-replays.json) include
eight Jupiter v6 transactions, eight Stake transactions and two other Memo
transactions. One Jupiter message also carries a memo. The Node test rebuilds
each message and checks all signatures. The RPC supplies the unsigned
metadata. Swift replays all top-level calls. The browser adapter uses
Wallet Standard account discovery.
See [Inspect](../README.md#inspect-a-transaction) for its limits.

The separate [Jupiter corpus](../conformance/captures/jupiter-mainnet.json)
contains 100 signed transactions, including overlapping captures, and 102
routes. The wire decoder resolved 91 messages from the available snapshots.
Nine required unavailable tables and only support historical review. The
[route decoder](jupiter.md) covers twelve instruction layouts. Nine occurred
in the mainnet captures. These results leave the seven-program descriptor
counts and sRFC 39 coverage unchanged.

The [exclusion list](../conformance/oracle/lib/derive_tokens.mjs) names each
unsupported operation. Both token programs exclude `batch`. Opaque batches could conceal an approval. Token-2022
also excludes reallocation, confidential transfers and other encrypted
operations, floating-point multiplier writes, and selected metadata and
group instructions. These instructions remain in the original sequence
and prevent a transaction summary. A public deposit into a confidential
account is distinct from an encrypted transfer. The SDK cannot decrypt
amounts or simulate program execution.

## Integration changes

- `solanaCorePrograms()` now includes ATA, SPL Token, Token-2022, Stake and Memo. Existing
  sources earlier in a chain still take precedence. Update exhaustive
  matches for Rust `DecimalsSource::Argument` and `UnitSource::Argument`
  and the Swift `.argument` cases on `SolanaDecimalsSource` and
  `SolanaUnitSource`. Rebuild the Swift and native layers together.
- Render the presentation overlay and `reliableSentence`. Keep canonical
  fields for inspection. A checked scale above 19, conflicting mint data
  or a contradictory registry program leaves the quantity in base units.
  A sender-provided unit cannot establish a trusted symbol.
- The [warning codes](integration.md#results-and-fallback-handling) cover
  spending permissions, maximum approvals, authority changes, withdrawal
  destinations, mint restrictions, fees, hooks and delegated control.
  Warnings retain original message indices through reduction.
- `preview` preserves one outcome for each ordered top-level instruction.
  Pass the wallet's signer, verified token-account state, execution epoch
  and clock through [preview options](integration.md#transaction-previews).
  Account reads and misses are reused for one preview. The wallet chooses
  its trusted IDLs, RPC sources, snapshot consistency and signing policy.
  Decoding coverage says nothing about inner instructions or success.
- A Token-2022 receipt separates the signed gross, fee, recipient amount and
  optional time-dependent wallet display. Estimates require evidence. A
  missing fee never implies zero. A writable mint earlier in the message
  invalidates a later estimate. A checked Token-2022 debit cannot serve as
  a generic relay, even if a custom IDL declares it as an output.

## sRFC 41 transaction previews

The [reducer](architecture.md#transaction-reduction) implements the
`srfc41.valueFlow` version 2 vocabulary from the
[December draft](https://github.com/solana-foundation/SRFCs/discussions/12).
It validates references, annotates in order, guards numeric and whole-balance
junctions, applies scoped resets and witnesses, then rechecks lifecycle
hides in reverse. A summary traces absorbed steps and separately lists hidden
ones. Any caller can inspect the complete original sequence.

The demo's **Wrap and swap SOL** uses real System, ATA and SPL Token
descriptors with a synthetic route. The route has a signed minimum output
and a platform fee. **Jupiter quote and result** replays a separate
[mainnet message](../conformance/fixtures/value-flow-route/message.json)
using a descriptor limited to that one captured plan. Its quote differs
from the observed recipient credit and carries a slippage tolerance.
**Inspect** uses the independent general Jupiter decoder. Stake has bundled
descriptors. Kamino is outside this set.

Incomplete messages and unpinned external descriptors stay on the detailed
review path. Unresolved flows retain their original steps. Ownership alone
never proves that the device is signing. A conditional reset requires an
explicit, verified zero. Closing wrapped SOL additionally requires evidence about
unsynced lamports above rent.

The wallet can provide mint bytes for TLV warnings, fee schedules and
scaled balances. The preview distinguishes explicit fees from estimates
and flags additional accounts. Only an active mint hook identifies the
hook program. Hardware signing and secure-element verification were
outside the scope of these tests.

For the 100 signed Jupiter messages, the message headers, account roles,
582 instruction payloads and 1039 table indices agreed with the independent
RPC reconstruction. The SDK matched all 4718 instruction account positions
in the 91 messages whose tables were available. One legacy packet lacked
current evidence for its source mint. The decoder kept it unknown.

The SDK relies on wallet-supplied table snapshots. The demo uses public
mainnet RPC for this step. The transaction commits to the table addresses
and indices. Local validation checks the table owner, layout, activation
and index bounds. It cannot authenticate the addresses supplied by RPC.

## Verification

Run the [project checks](../README.md#tests) and the
[oracle commands](../conformance/README.md) to replay the permanent suite.
The expanded suite passed 194 default and 196 all-feature Rust tests,
52 Swift tests in Debug and Release, 488 Codama cases across 30 fixtures,
five Node tests and 49 offline demo tests. Three mainnet checks passed
separately for history, account snapshots and unsigned simulation. The
three Devnet tests were left off. Wallet discovery uses a mock wallet.
The iOS walkthrough opened the unsigned example, resolved two lookup tables,
inspected the route, simulated changes after consent and checked finalized
balances. It also covered an exact-output purchase followed by a burn and
a v1 shared route with additional transfers.

### Earlier verification before Stake and Memo

The following baseline predates the additional programs and Inspect tab.

| Suite | Local result |
| --- | --- |
| Rust 1.89.0 | 186 default, 188 with all features. Formatting, Clippy and rustdoc passed |
| Rust 1.98.1 | 188 with all features, formatting and Clippy passed |
| Codama 1.10.2 and dynamic-instructions 0.4.1 | 424 cases across 28 fixtures. Core, authored, Mainnet and Devnet files reproduced on Node 20.18.0 and pnpm 10.15.1 |
| UniFFI and Swift | Regenerated Swift, header and module map reproduced byte for byte. 48 tests passed in each of Debug and Release |
| External Swift 6.3.3 consumer | Release build from a locally zipped and extracted XCFramework, with warnings treated as errors. Checked 128 previews in concurrent batches with different amounts and cache invalidation |
| iOS | Device Release build without signing, universal Simulator and host XCFramework builds passed |
| iPhone 17, iOS 26.5 and iPhone SE, iOS 18.3.1 | 38 demo tests passed per device. Three opt-in Devnet tests skipped per default run. The read-only authority check passed separately |
| UI walkthrough | Five gesture tests on iPhone 17, additional large-text scrolling on SE. Examined the mainnet quote, fees, approval, expanded addresses, ATA, technical details, incomplete coverage and switching between previews and subscriptions |

### Independent checks

- Replayed [14 synthetic legacy messages](../conformance/captures/legacy-messages.json)
  through the demo's SolanaSwift adapter. It verified message bytes and
  produced 35 instructions. All 14 now have complete coverage, including two
  with Memo. The ATA for a different recipient remained
  visible. For one explicit fee example, 2083.34 sent less 83.34 left 2000.
- Checked the [Token-2022 captures](../conformance/captures/token-2022/token-2022-snapshots.json).
  Five finalized transfers agreed with the recipient's observed delta.
  For BERN the signed quantity was 52.32797 and the estimated fee was
  1.40763, leaving 50.92034. A one-base-unit transfer netted zero.
- Compared integer fees with the [SPL reference](https://github.com/solana-program/token-2022/tree/2b687f193bfa3c985bdcbf68de410eaae3089a9b/interface/src/extension)
  across 640,064 combinations of basis points, caps, amounts and epochs.
  All matched. So did 3,360 scaled and 3,360 interest-bearing UI estimates.
  The latter use the same exponential function as the reference. Estimates
  are approximate and never replace the signed integer.
- Compared the reducer with an independent implementation. The survivor
  and tested port values agreed in 4,096 numeric cases. Both engines chose
  the same survivors in 1,136 of 1,152 symbolic cases. In the remaining 16
  the SDK kept both instructions because the surviving balance-only port
  had no amount field for a concrete debit.
- Fetched all seven finalized Appendix A messages by signature from public
  mainnet RPC. Re-encoding the JSON reproduced each wire transaction in
  the independent base64 responses. All nine Ed25519 signatures verified.
  Core coverage was partial on every message. With the pinned route enabled
  on example 2 only, 36 of the 52 top-level instructions rendered and matched
  Codama. The other 16 remained unsupported. In example 2 the signed quote
  was 8.121885 tokens. Finalized balances show a credit of 8.121822. The
  demo pins RPC-resolved addresses and balances separately from the signed
  bytes and keeps the two Compute Budget steps visible.
- Exercised all seven Appendix A shapes in nine synthetic runs, including
  an invalid witness and missing native balance evidence. These test
  transaction reduction. Codama checks the original per-instruction display.
- Compared 47,200 deterministic mutations with the pinned Codama renderer.
  In all 27,524 common renders the field arrays agreed. The SDK rejected
  359 invalid option tags and 15 invalid booleans accepted by the oracle.
  It suppressed 101 sentences containing control characters. No other
  differences appeared.
- Verified pinned upstream files against all five repositories. Local
  changes to excluded operations, order, wire types and bindings failed
  the derivation guards in 12 negative cases.

The two opt-in tests that fund accounts or submit Devnet transactions did
not run. No private key, transfer or hardware device is needed for the
offline review examples.
