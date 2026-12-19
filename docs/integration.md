# Swift integration

Depend on a [tagged release](release.md) by Git URL, or build the checkout using
the [quickstart](../README.md#run-the-demo) and add its root as a local Swift
package; then import `SolanaClearsign`. The examples below assume your app
already has instruction data and resource URLs.

## Inputs and providers

Construct `SolanaInstructionInput` from the program ID, raw instruction `Data`
and ordered `SolanaAccountMeta` values. Preserve account order, duplicates,
effective signer/writable flags and trailing metas. Preserve the fee payer.
For serialized legacy, v0 or v1 packets, the [wire API](jupiter.md#resolve-a-message)
parses the message and resolves table indexes against host-supplied data.
The host selects the trusted snapshots and decides what to sign.
Pass a single instruction to `render` or the entire ordered message to
[`preview`](#transaction-previews).

The high-level client accepts three providers:

| Provider | Supplies |
| --- | --- |
| `Srf39IdlSource` | IDL JSON and provenance for a program. `BundledSrf39IdlSource` is the file-backed implementation. |
| `SolanaAccountDataProvider` (optional) | Raw linked-account bytes and owner, for example from RPC or a snapshot. |
| `SolanaPresentationMetadataProvider` (optional) | `tokenMetadata(for:)` and `addressLabel(for:)`. `LocalTokenRegistry` is a bundled reference implementation. |

```swift
let client = SolanaClearSigningClient(
    idlSource: try BundledSrf39IdlSource(manifestURL: manifestURL),
    accountDataProvider: accountProvider,
    presentationProvider: try LocalTokenRegistry(url: registryURL)
)
let outcome = try await client.render(instruction: instruction)
```

A rendered result contains `canonical`, `idl`, `hints`, `presentation`,
`diagnostics`, `reliableSentence` and optional Token-2022 `transfer` details. Keep the original instruction available and handle errors per
instruction. `invalidate(programId:)` / `invalidateAll()` let the host discard
cached engines, rejected IDLs and "not found" answers when its source changes;
a source that returned `nil` is not asked again about that program until then.
IDLs passed to `init(idlJSON:)` are kept.

Cancelling the calling task ends `render`, `preview`, `display` and `requiredAccounts` with
`CancellationError`. Provider callbacks that are already running continue, so
providers should bound their own latency.

For strict canonical output without the overlay:

```swift
let client = try SolanaClearSigningClient(idlJSON: idlJSON)
let display = try await client.display(
    instruction: instruction, accountProvider: accountProvider
)
```

The inline initializer parses the primary and additional programs eagerly.
This path is unpinned; an invalid base58/32-byte program ID throws `invalidInput`.
See [architecture](architecture.md#canonical-output-and-presentation) for the
separation between canonical output, hints and presentation.

## IDL manifest

`BundledSrf39IdlSource` reads a manifest whose `file` entries are plain names of
files alongside it; any other path is rejected with `invalidFileName`.
This is the Subscriptions entry from the demo, with the digest of its current
bundled IDL:

```json
{
  "schemaVersion": 1,
  "sourceId": "bundle:srf39-manifest.json",
  "idls": [
    {
      "programId": "De1egAFMkMWZSN5rYXRj9CAdheBamobVNubTsi9avR44",
      "file": "subscriptions-root.json",
      "sha256": "f354d79f9c832602dcc04ebeecf56b3922c1b64b61cd0d766ac942dc6e55abee",
      "version": "0.1.0"
    }
  ]
}
```

The digest covers the exact file bytes, including display metadata and SDK
extensions. Omitting it produces `idl_digest_unpinned`; the host must decide
whether to allow that. A program/digest match is not on-chain authority
verification. For updated demo IDLs, use the reproducible authoring process in
[conformance](../conformance/README.md#running-the-checks), which updates the
IDL and manifest together.

## Bundled core IDLs

`solanaCorePrograms()` is an opt-in source for System, Compute Budget, ATA,
SPL Token and Token-2022. Every bundled file is pinned by digest. Put your
own sources first to keep control of the programs they cover.

```swift
let idlSource = Srf39IdlSourceChain([
    try BundledSrf39IdlSource(manifestURL: manifestURL),
    try BundledSrf39IdlSource.solanaCorePrograms(),
])
```

The chain returns the first document found, so an earlier source decides for
the programs it knows. A source that throws ends the lookup with its error.
`BundledSrf39IdlSource.solanaCoreProgramIds` lists the covered programs.

SOL amounts render from the IDL alone (`0.5 SOL`). The compute unit price
renders as `25000 micro-lamports/CU`; the SDK does not multiply it by the unit
limit of another instruction. See
[architecture](architecture.md#system-and-compute-budget).

## Transaction previews

Supply complete top-level instruction inputs in message order, including
programs your wallet cannot display. Set `signer` to the public key for the
signature your wallet is reviewing. The fee payer may be a different key.

```swift
let options = SolanaPreviewOptions(
    signer: signingPublicKey,
    epoch: executionEpoch,
    unixTimestamp: chainTime,
    tokenAccounts: verifiedAccounts
)
let review = try await client.preview(inputs, options: options)
for entry in review.warnings {
    print(entry.instructionIndex, entry.diagnostic.code)
}
for index in review.unsupportedIndices {
    print(index, review.inputs[index].programId)
}
if let summary = review.summary {
    for intent in summary.intents {
        print(intent.instructionIndices, intent.intent, intent.fields)
        for port in intent.outputs {
            print(port.account, port.displayAmount, port.mint ?? "unknown")
        }
    }
}
```

All option values have defaults. `try await client.preview(inputs)` needs
no additional state. For a trusted snapshot, each `SolanaTokenAccountState`
holds an address and optional mint, owner, token pre-balance in base units
and native pre-balance in lamports. For wrapped SOL the latter is the
unsynced excess above the rent reserve and the already wrapped balance.
Missing evidence stays `nil`. Supply zero only after checking that the
balance really is zero. Duplicate state records or contradictory bindings
fail the preview. Neither labels nor ownership establish signing authority.

- `coverage` measures top-level decoding. `.complete` still requires review
  of warnings, unknown effects and program trust. Keep original bytes and
  account metas accessible for every instruction. For `.partial` or
  `.unsupported`, identify the uncovered steps explicitly.
- `inputs`, `instructions`, `unsupportedIndices` and warning indices share
  zero-based message order. In a summary, `survivorIndex` selects the IDL
  display. `instructionIndices` includes every absorbed instruction and the
  survivor. `hiddenIndices` lists separate setup or cleanup steps. Warnings
  always refer to the original instructions.
- Show the original results if `summary` is absent. Otherwise use the intent's
  own fields and optional sentence. Never reuse the survivor's original
  sentence for a merged action. Ports keep full addresses and base units.
  A `nil` port `amount` denotes a whole balance. Keep the token mint visible
  when presenting quantities without an authenticated ticker. The descriptor
  determines what the amount means. An output can be a quote, a minimum or
  an exact amount. Retain its label. Never treat a generic output port as
  proof of a recipient's final balance change.
- `requiredAccounts` includes the canonical read plan plus actual binding
  lookups. `missingAccounts` records unanswered reads. Successful and missing
  account bytes are cached for this preview only. The wallet supplies slot
  consistency. A thrown error means the preview did not complete.
- Resolve `.rendered` using `reliableSentence`, the presentation overlay and
  diagnostics. Keep `canonical` in technical details. Even a transaction
  summary can include an unmerged checked transfer. Use
  `instructions[intent.survivorIndex]` to retrieve its transfer details.

### Checked transfers and fees

For a checked Token-2022 transfer, `gross` is the signed debit. The fee comes
out of that debit. Show `displayGross`, `displayFee` and
`displayRecipientAmount`. A missing fee or recipient amount is unknown.
Zero is a real result. For example, a debit of 52.32797 BERN with a fee of
1.40763 leaves an estimated receipt of 50.92034 BERN.

`feeIsEstimate` distinguishes mint-based calculations from an explicit
`TransferCheckedWithFee` fee. An epoch is required to select the applicable
schedule. A valid mint without a fee extension gives a zero estimate.
`uiAmountEstimate` is a secondary time-dependent display of the gross debit.
Keep it separate from the signed units. Inspect `transferHook`,
`permanentDelegate`, the full mint and any additional accounts. A transfer
hook may run other code. No estimate guarantees execution or receipt.

## Token metadata and local labels

Select the registry for the transaction's cluster. Entries use full mint or
account addresses as keys:

```json
{
  "schemaVersion": 1,
  "cluster": "devnet",
  "tokens": [
    {
      "mint": "4zMMC9srt5Ri5X14GAgXhaHii3GnPAEERYPJgZJDncDU",
      "symbol": "USDC",
      "name": "USD Coin",
      "decimals": 6,
      "tokenProgram": "TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA"
    }
  ],
  "labels": [
    {
      "address": "De1egAFMkMWZSN5rYXRj9CAdheBamobVNubTsi9avR44",
      "label": "Subscriptions Program",
      "source": "app-curated"
    }
  ]
}
```

A wallet can supply its own provider. Return a
`SolanaTokenMetadata` for known mints, a `SolanaAddressLabel` for local
names, or `nil` for an unknown address. Both the Swift initializer and JSON
registry accept optional `iconURL` and `isVerified` fields. A missing status
means unknown. These two fields stay in the host's Swift metadata. The SDK
does not fetch icons or impose a trust policy on the host.

For a network-backed registry, resolve the transaction locally first. Collect
`preview.tokenMints` from the explicit bindings and value-flow ports. Add
the resolved input and output mints from `preview.jupiterRoutes(accounts:)`
when reviewing swaps. Batch only those mints in the wallet. Supply the
resulting immutable metadata provider to the client and reuse the original
account snapshot and preview options. Display icons and verification from
that same map. See the [demo's policy](jupiter.md#token-identity).

The SDK may ask the provider whether an arbitrary account is a known mint.
Avoid issuing HTTP requests inside the callback. A `tokenMint` annotation
identifies a mint. Only `tokenAmount` links a token to a particular amount.
A label cannot establish account ownership or authenticate a transaction.

Names, labels and label sources must be non-empty, at most 128 characters and
free of control, bidi and invisible characters, and a label must not read as an
address. The SDK drops text that fails and reports it.

Symbols must match `[A-Za-z0-9][A-Za-z0-9$._-]{0,15}`. Registry loading rejects
invalid symbols and duplicate entries. Annotations remain keyed by canonical
field index if the host reorders its preview. Respect `appliesToValue`: a raw
amount must not acquire a ticker that makes its base units look denominated.

## Token amount bindings

An instruction's display may bind a top-level `u64`/`i64` amount to a public-key
argument or named account. The amount must have an `amountNumberDisplayNode`
whose `decimals` is unresolvable or agrees with the token: an absent `decimals`
means zero, so a binding to a token with other decimals is presented raw.
The following is an instruction display fragment:

```json
{
  "kind": "instructionDisplayNode",
  "x-solana-clearsign": {
    "tokenAmounts": [
      {
        "amount": "expectedAmount",
        "mint": { "source": "argument", "name": "expectedMint" }
      }
    ]
  }
}
```

Use `"source": "account"` for a named instruction account. Invalid targets,
non-address arguments, duplicate bindings and unknown extension fields are
rejected at IDL load. This is an **SDK extension**, not a standard Codama field.

When the instruction carries no mint, the binding can name a public-key field of
another account and take the decimals from the mint account itself. This is the
Subscriptions delegation approval:

```json
{
  "amount": "amountPerPeriod",
  "mint": {
    "source": "accountField",
    "account": "subscriptionAuthority",
    "accountLink": { "kind": "accountLinkNode", "name": "subscriptionAuthority" },
    "path": "tokenMint",
    "pda": { "bump": "bump" },
    "expect": [{ "path": "discriminator", "value": 0 }]
  },
  "decimals": {
    "source": "mintAccount",
    "accountLink": {
      "kind": "accountLinkNode", "name": "mint",
      "program": { "kind": "programLinkNode", "name": "token" }
    },
    "path": "decimals",
    "owners": [
      "TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA",
      "TokenzQdBNbLqP5VEhdkAS6EPFLC1PHnBqCXEpPxuEb"
    ],
    "expect": [{ "path": "isInitialized", "value": true }]
  }
}
```

| Field | Meaning |
| --- | --- |
| `mint.account` | The instruction account to read. |
| `mint.accountLink` | The `accountNode` layout that decodes it. Check the owner and fixed base layout. Token-2022 permits validated extension records after its base layout. |
| `mint.path` | A top-level public-key field holding the mint. |
| `mint.pda` (optional) | Requires the account's address to be the PDA its `accountNode` links to. Variable seeds are read from the account's fields of the same names and the bump from the named `u8` field. Constant seeds may be UTF-8 strings, public keys, the program id or numbers. |
| `decimals` | Required with `accountField`, optional with the other sources. `mintAccount` reads the top-level number field `path` from the mint account, decoded with `accountLink`. |
| `decimals.owners` | Programs that may own the mint account; defaults to the linked layout's program. |
| `mint.expect`, `decimals.expect` (optional) | Up to eight `{ "path", "value" }` entries the decoded account must satisfy. `path` is a top-level field; `value` is `true`/`false` for a boolean field, a non-negative integer for a number field, or a variant name for a scalar enum field. A field of another type, a value that does not fit it, a repeated path or an unknown key is rejected at IDL load. |

When an expectation fails, the account is not the one the binding describes:
the amount stays raw with `token_binding_expectation_failed`, and for
`mint.expect` the mint is never requested. Subscriptions uses this to require
the `subscriptionAuthority` account tag (`0`, from the program's
`accountDiscriminator` enum) and an initialized Mint.

An instruction may declare at most four `accountField` bindings. These reads go
through `accountData(for:)` after the canonical render, one address at a time,
and each address is requested once per render. `requiredAccounts(for:)` does not
list them: it mirrors the reference planner, and the mint's address is unknown
until the first account is read. `presentation.bindingAccountReads` reports
what was requested. `hints.amounts[].token.source` records the binding; for
`accountField` its `mint` is `nil`, and the mint that was found is in
`tokenAmounts[].mint`.

With a `mintAccount` source the mint's bytes supply the decimals, and
`tokenMetadata(for:)` supplies the symbol and a cross-check. A token the host
does not know is still scaled, without a symbol. Valid extended Token-2022 mints are recognized by owner, type and
TLV framing. Malformed extension data fails the binding. For a conventional
linked layout with an unexpected size, the host must confirm the scale.

Decimals from mint bytes, host metadata and instructions are accepted up to
19 in the presentation layer. Token amounts and supplies are `u64` base units, so at
20 or more decimals every possible amount, and the whole supply, is below one
token; such a scale can only make a large amount look negligible. The amount is
then presented raw with `token_decimals_out_of_range`. For an amount the
strict renderer scales from a linked account (`transfer*`), the canonical value
keeps the reference's scaling, because the pinned reference has no limit; the
overlay supplies the raw form in `tokenAmounts` and the IDL sentence is flagged
with `interpolated_intent_scale_conflict`. A literal scale written in the
pinned IDL is not limited.

A `decimals` binding with `source: "argument"` names the same argument
that the IDL uses to scale the checked amount. The overlay checks this value
against supplied metadata and any available SPL Token or Token-2022 mint
bytes. The original program requires the 82-byte initialized mint layout.
A registry that names the wrong token program cannot supply a ticker or
a scale. Without conflicting evidence a checked amount keeps its signed
scale, even if the host has no metadata. Sender
text supplied as an amount unit is always removed from the presented amount.
Only host metadata can provide a token annotation.

Without a `decimals` source, the `tokenMetadata(for:)` callback provides the
decimals and symbol. For example, raw `9990000` with six decimals produces `9.99`; the SDK uses
integer arithmetic. This path needs no mint-account fetch unless the strict
IDL separately requests one. The raw account provider serves that separate
IDL account-link path, returning bytes rather than pre-decoded decimals.

```swift
let amount = rendered.presentation.tokenAmount(for: fieldIndex)
let value = amount?.value
    ?? rendered.presentation.escapedText(for: fieldIndex)?.value
    ?? rendered.canonical.fields[fieldIndex].value
// amount.decimals == nil means raw; annotations provide the separate symbol.
```

For explicitly bound fields, `tokenAmounts` provides either a complete scaled
numeric value or the raw fallback. Callback decimals must agree with any
explicit IDL literal or resolved account scale. Existing token-program owner,
symbol and unit checks still apply. A failed scale check leaves the amount
raw. When a scale is independently established, a missing or rejected
symbol need not prevent displaying the number. Malformed linked account bytes
still fail the render.

An amount scaled through an account link gets an entry too, with the raw value,
when host metadata contradicts its decimals or owner, or when the account has an
unexpected size and the metadata does not confirm the scale. The
canonical text still shows the contradicted scale; if a sentence was rendered,
`interpolated_intent_scale_conflict` tells the host not to rely on it.

Canonical fields, sentences and the required-account planner retain strict
reference behavior. The SDK never guesses amount/mint relationships from names
or account positions. `hints.amounts[].token` records the explicit relationship;
`amount_scale_unresolved` describes the presented amount for bound fields,
while `interpolated_intent_unavailable` still describes the canonical sentence.

## Results and fallback handling

| Situation | Result |
| --- | --- |
| No program IDL | `.unsupported(.idlNotFound)`; low-level display returns `nil`. |
| No matching instruction / undecodable instruction bytes | `.unsupported(.instructionNotRecognized)` / `.unsupported(.instructionDecodeFailed)`. |
| Bad IDL, wrong program or digest mismatch | Throws `idlRejected`; cached until invalidated. |
| IDL source failure | Throws `idlSourceFailed(detail:retryable:)`; not cached. |
| Missing linked account or unsatisfied injected scale | Rendered with the applicable raw fallback; dependent sentences may be suppressed. |
| Malformed linked account | Throws `accountDecode`. |
| Unknown token, rejected symbol or metadata conflict | Omit the token annotation. An uncontradicted scale from mint bytes or a checked instruction can still be used. Conflicting evidence leaves the amount raw. |
| Token binding account missing, owned by an unexpected program, of the wrong size, undecodable, not the PDA its fields derive or failing an `expect` entry | Rendered; the bound amount stays raw and the mint is not followed. |
| Decimals above 19 from a mint account or from `tokenMetadata(for:)` | Rendered; the presented amount stays raw with `token_decimals_out_of_range` and gets no symbol. |
| A decoded string that lost NUL bytes or a leading byte-order mark, or had invalid UTF-8 replaced | Rendered with the reference's text and `decoded_text_altered`. |
| Link-scaled amount with a decimals/owner conflict or an unconfirmed account size | Canonical value kept; `tokenAmounts` carries the raw value. |
| Decoded text with control, bidi or invisible characters | Canonical value kept; `escapedTexts` carries the visible form; dependent sentences are suppressed. |
| Out-of-range date or negative duration | Bare integer; `hints.times[i].formatted == false`. |

Use `SolanaDiagnostic.code` for policy decisions. Messages are intended for
people and may change. `interpolated_intent_unavailable` is informational.
The remaining diagnostics are warnings.

| Subject | Codes |
| --- | --- |
| Display and trust | `idl_digest_unpinned`, `missing_required_account`, `unsafe_display_text`, `decoded_text_altered`, `interpolated_intent_unavailable`, `interpolated_intent_scale_conflict` |
| Scale and units | `amount_scale_unresolved`, `amount_unit_from_instruction`, `unit_literal_conflicts_with_metadata`, `instruction_decimals_out_of_range`, `token_instruction_decimals_mismatch`, `token_decimals_out_of_range`, `token_amount_scale_conflict` |
| Account bytes | `linked_account_unavailable`, `linked_account_layout_mismatch`, `token_binding_owner_mismatch`, `token_binding_account_undecodable`, `token_binding_pda_mismatch`, `token_binding_expectation_failed`, `invalid_mint`, `mint_state_may_change` |
| Local metadata | `token_metadata_not_found`, `token_symbol_rejected`, `token_name_rejected`, `address_label_rejected`, `token_registry_decimals_mismatch`, `token_registry_owner_mismatch` |
| Control and spending | `token_approval`, `unlimited_approval`, `authority_change`, `entire_balance`, `recipient_not_authority`, `recipient_not_signer`, `cpi_guard_disabled`, `self_transfer` |
| Fee and receipt | `possible_transfer_fee`, `transfer_fee`, `transfer_fee_mismatch`, `zero_recipient_amount` |
| Token-2022 features | `transfer_hook`, `additional_transfer_accounts`, `permanent_delegate`, `permissioned_burn`, `mint_frozen`, `token_paused`, `non_transferable`, `scaled_amount`, `interest_bearing`, `unknown_extension` |

## Build and test notes

On `main`, `Package.swift` references the ignored
`target/ios/SolanaClearsignFFI.xcframework` and the committed UniFFI bindings in
`bindings/swift/generated/`. Run `scripts/build-xcframework.sh` before resolving
the package and after changing Rust or UniFFI interfaces, and commit the
regenerated bindings: CI fails when a rebuild changes them. The script builds
iOS device and both simulator architectures; the macOS slice matches the build
machine. Missing SDKs or Rust targets produce setup instructions before compilation.
Tagged releases point at the published XCFramework zip instead, so consumers add
the Git URL with an exact version; see [release](release.md).

For command-line demo tests, generate the project as in the
[quickstart](../README.md#run-the-demo), then select a device from
`xcrun simctl list devices available`:

```bash
xcodebuild -project ios-demo/ClearsignDemo.xcodeproj \
  -scheme ClearsignDemo \
  -destination 'platform=iOS Simulator,id=YOUR_SIMULATOR_UDID' \
  test CODE_SIGNING_ALLOWED=NO
```

Oracle setup uses npm to install pinned pnpm because the Corepack bundled with
CI's Node version has outdated signing keys for that release. If npm reports
an existing Corepack-managed `pnpm` binary, run `corepack disable pnpm` before
installing. Use a user-writable Node installation for global packages.
Dependencies need an initial download; subsequent fixture verification is
read-only and offline. Capture refresh commands are documented separately in
[conformance](../conformance/README.md#running-the-checks).
