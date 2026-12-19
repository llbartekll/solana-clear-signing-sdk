# Architecture

The SDK can render one Solana instruction or review a sequence of them.
Each render takes an enriched IDL, program
address, raw instruction bytes, ordered account metas and optional account
bytes. It returns canonical display fields plus SDK hints, presentation
metadata and diagnostics. The host supplies parsed instructions or uses
the [offline transaction parser](jupiter.md#resolve-a-message). The host
controls account data and signing policy.

For API examples see [integration](integration.md); for executable compatibility
and provenance see [conformance](../conformance/README.md).

## Runtime

```text
Host or SDK transaction parser
  → program id + instruction bytes + ordered account metas
  → Srf39Client: resolve IDL, parse, verify binding, cache
  → Srf39Engine: identify → decode → resolve account links / provide / inject
  → canonical InstructionDisplay + structural hints
  → SDK token bindings: account reads the pinned model cannot express
  → presentation provider: token metadata and local labels
  → RenderOutcome + diagnostics
  → optional transaction reduction over the original decoded arguments
  → host preview and signing policy
```

The core performs no networking. IDLs drive canonical decoding. The SDK
adds SPL-specific validation and transfer analysis in the presentation
layer and uses the sRFC 41 plugin for transaction composition. Swift
exposes domain types and maps errors. The generated UniFFI types are compiled
into the same module and are therefore public symbols, but they are not a
supported API: use the handwritten types only.

The high-level client checks that program IDs are base58 32-byte keys. For an
IDL returned by a source, its primary program must match the requested program;
when a digest is supplied, SHA-256 must match the exact JSON bytes, and it is
checked before those bytes are parsed. Parsed engines, rejected IDLs and
"not found" answers (at most 256) are cached until invalidation, so a source
that learns a new program must be followed by an invalidation. Source failures
are not cached. An answer requested before an invalidation is used by the call
that requested it but is never cached. Inline IDLs are parsed eagerly, register
their primary and additional programs without a pinned digest, and are kept
when the cache is invalidated.

The low-level display API uses the same strict engine, without the presentation
overlay. A host can render instructions independently so an unsupported or
failed instruction does not hide the rest of a transaction.

## Canonical output and presentation

| Layer | Responsibility |
| --- | --- |
| Canonical display | Intents, interpolated sentences and ordered fields derived from the IDL, instruction and raw account data. Shared fixtures match the pinned oracle. |
| Structural hints | Field indexes, decoded addresses, exact time values, scale/unit sources and linked-account reads, derived from the same resolution pass. |
| Presentation overlay | Address labels, token annotations, numeric values for explicit amount/mint bindings, raw forms of amounts whose scale is contradicted, escaped forms of unsafe text and the accounts read for token bindings, keyed by canonical field index. |
| Diagnostics | Machine-readable reasons for unavailable context, metadata conflicts and suppressed sentences. |

Hints never fetch extra accounts or infer meaning from field labels, program
names or a nearby mint. They are SDK output, not part of sRFC 39. Presentation
metadata does not modify canonical fields or sentences. Token metadata is
cached per mint for one render, shared by amount formatting and annotations.

`instruction.display.x-solana-clearsign.tokenAmounts` explicitly associates
an amount with a mint: an argument, an instruction account, or a public-key
field of the account bound to an instruction account. It is a namespaced SDK
extension; the pinned Codama renderer ignores it. By default the SDK scales the
separately presented amount using the application's token metadata callback. A
binding may instead take the decimals from the mint account's own bytes, and
the callback then only supplies the symbol and cross-checks the scale. Without
a binding, callback decimals only cross-check the strict scale.
[Integration](integration.md#token-amount-bindings) describes the schema and
fallback rules.

Bindings that read accounts run after the strict render, in the high-level
client only, through the same account provider and per-render cache, so an
address is requested at most once. The mint behind another account's field is
known only once that account is decoded, so the two requests are sequential.
An instruction may declare at most four such bindings, each costing at most
two requests. The canonical display, the hints and `required_accounts` are
identical with and without them, and a failed read never fails the render: the
amount stays raw and a diagnostic says why.

Amount formatting uses integer arithmetic. Date and duration formatting in
the canonical layer reproduces the pinned reference's numeric behavior,
including its double-precision conversion and ECMAScript date limits. Time
hints let the host present exact whole-unit durations where available.

## Supported model

The sRFC 39 proposal and the executable Codama schema use different node
names. This SDK consumes `standard: "codama"`, RootNode major version `1`,
with nodes such as `amountNumberDisplayNode` and `structFieldDisplayNode`.
Its compatibility target is the pinned implementation documented in
[conformance](../conformance/README.md), not every feature in the
[sRFC 39 discussion](https://github.com/solana-foundation/SRFCs/discussions/4).

Supported shapes include:

- Field and size discriminators; a single-candidate fallback when no
  discriminator is declared.
- `u8`/`i8`, little-endian `u16`/`i16`/`u32`/`u64`/`i64`, public keys,
  `u8` booleans, fixed and variable `u8`/`u32`-prefixed options, zeroable
  options, structs, scalar `u8`/`u32` enums, fixed-size and
  `u32`/`u64` size-prefixed UTF-8 strings, and fixed-count arrays.
- Defined-type links, including additional programs; unresolved or recursive
  type links are rejected during loading.
- Positional accounts, remaining-account groups, local/cross-program account
  links, provided/injected values including `argumentValueNode` for scales
  and units, literals and top-level account-field reads.
- Amount, date-time, duration and enum displays; `always`, `never` and
  `whenInjected` skipping; one-level struct flattening on top-level arguments.
- Flat `${data.name}` and `${accounts.name}` interpolation. Fallback fields
  appear as arguments, named accounts, then remaining accounts. Public-key
  arrays expand per element; other composite values use the reference's JSON
  representation, preserving declaration order and quoted `u64`/`i64` values.

PDA definitions, errors, account and argument defaults, instruction
`extraArguments` and instruction `byteDeltas` are
accepted only in positions where the display runtime ignores them; those subtrees are opaque and may use
any node kind. Other unsupported node forms fail with a JSON path rather than
being silently reinterpreted; inside a defined type the path is that of the
definition. A document that does not have the expected JSON shape (for example,
a missing required key) fails with the deserializer's message, without a path.

The loader recognizes the version 2 `srfc41.valueFlow` instruction plugin.
It validates account names and amount paths against the inlined types. A
duplicate plugin, unsupported version, dangling reference, nonzero literal
port, invalid condition or malformed scope rejects the descriptor. Other
plugin payloads stay opaque. No plugin changes the canonical instruction
display. The reduction stage is described [below](#transaction-reduction).

Additional implementation constraints: `ticksPerSecond` must be a positive
integer when present; enum discriminators must equal variant indexes; strings
must have a fixed-size or size-prefix wrapper; fixed array counts must be
positive, and option and array items must have a fixed size. A size prefix
that runs past the data is a decode miss. Account,
instruction-account, argument and struct-field names must be unique in their
scope. A field discriminator must be a number that can hold its default. Amount
decimals must fit `0..=255`: a larger literal is refused at load, and a larger
account or provided value renders raw. Boolean bytes and option tags other than 0 and 1
do not decode, since programs disagree on their meaning. Trailing
bytes are accepted where the reference accepts them; a size discriminator
is exact during identification.

The arguments of one instruction together, and each account type, may expand to
at most **65,536 decoded values**, including containers; struct field names
longer than 64 bytes count extra. Types may nest at most **32 levels**, counting
followed type links, and links may copy at most **16 MiB** of defined-type JSON
per document; both limits apply before anything is expanded. Validation counts nested arrays, structs and options,
including zero-byte elements, using checked arithmetic. The decoder checks
an array's full wire span before reserving storage and handles reservation
failure as a decode miss. These are SDK resource limits, not Codama rules.

## Subscriptions and current limitations

The demo bundles the derived Subscriptions IDL. Its additional Token Program
contains the full Mint account layout for linked reads, with no SPL Token
instructions. The derivation preserves wire layouts and adds reviewable display
metadata; [conformance](../conformance/README.md) records sources and regeneration.

| Case | Current behavior |
| --- | --- |
| `transferFixed`, `transferRecurring`, `transferSubscription` | Standard account links read `tokenMint.decimals`. Missing mint data leaves the amount raw. |
| `subscribe` | Canonical amount stays raw. The explicit `expectedAmount` → `expectedMint` binding enables callback scaling in the overlay. The captured example presents `10000000` as `10`, with a separate USDC annotation. |
| Fixed/recurring delegation approvals | Canonical amount stays raw: the pinned display API cannot follow `subscriptionAuthority.tokenMint` to another account. A token binding reads the authority, then that Mint account's `decimals`, and presents the amount in the overlay: the original capture's `5000000` becomes `5`, with a separate USDC annotation. The IDL sentence stays withheld, because it is canonical. |
| Zero start/expiry timestamps | Retain the canonical epoch value. Sentinel meanings, where described, appear in the IDL-authored labels; Swift does not infer them. |
| Hour-based periods | Hours remain in the label; a fractional `ticksPerSecond` is outside the engine's subset. |

Other boundaries observed while decorating the program: nested account-field
paths and nested interpolation are unavailable; the derivation lifts argument
structs to make their fields addressable. Undeclared trailing accounts are
ignored unless a remaining-accounts group exists. Default field order cannot
express arbitrary preview ordering. These are limitations of the pinned model
or this implementation, not claims about all future Codama versions.

## System and Compute Budget

The opt-in Swift source `BundledSrf39IdlSource.solanaCorePrograms()` includes
the original Compute Budget IDL and a System IDL enriched with transaction
flows. The original System fields and sentences are unchanged.
[Conformance](../conformance/README.md) records the inputs and derivations.

Their amounts need no account data: lamports carry a literal scale of 9 and the
unit `SOL`, and the canonical text drops trailing zeros (`0.5 SOL`). Labels and
sentences are upstream's English; localisation and digit grouping belong to the
host.

`setComputeUnitPrice` renders the price as authored, in micro-lamports per
compute unit. The priority fee is that price times the limit set by another
instruction, or by the runtime default when there is none, so it is a property
of the transaction and the SDK does not compute it. The amount hint carries the
raw value for a host that does.

A `*WithSeed` seed is text chosen by the sender and follows the rules for
decoded strings under [trust boundaries](#trust-boundaries).

## Demo presentation

The parser combines static keys with loaded writable/readonly addresses,
derives signer/writable flags from the message header, and preserves positional
metas, duplicates and top-level instruction order. It ignores CPI instructions.
Each instruction has its own rendered, unsupported or failed result; the UI
does not label an entire transaction as clear-signed.

**Previews** exercises the high-level transaction API on offline examples.
**Subscriptions** uses the same API with parsed Devnet messages. In both
tabs the UI uses SDK amounts, labels, warnings and `reliableSentence`.
Addresses abbreviated in prose also have expandable full values. The demo
shows the signed amount separately from any fee, recipient estimate and
time-dependent wallet balance. An incomplete review identifies the affected
instruction numbers.

Technical details retain canonical values, raw bytes, account metas, diagnostics
and IDL provenance. Zero timestamps stay canonical, without inferred meanings
such as “no expiry”.

Local aliases retain the instruction role and expose the full address through
“Resolved in demo app from:”. They neither resolve account owners nor assert
real-world identities. Tests compare canonical output and hints with the
registry enabled and disabled.

RPC responses take precedence over bundled snapshots for known examples.
Account data is cached per inspection, including misses. Transaction and
account sources are reported independently: live, snapshot, mixed, missing,
or not required. Account snapshots are display context, not proof of state
at the historical transaction slot.

## Trust boundaries

The SDK verifies local program/digest binding, not on-chain IDL authority.
A digest proves which document was used, not whether its author is trustworthy.
The host must select IDLs, account sources and policies for unknown or
partially rendered instructions.

Token bindings that read accounts are stricter than the strict engine, because
nothing in the reference vouches for them. The intermediate account must be
owned by the program whose layout decodes it and have exactly that layout's
size. The binding may list field values the account must hold (`expect`), such
as its account-type tag; a mismatch stops the read before the mint is
requested. When the binding asks for it, the address must also be the PDA that the
account's own fields derive (SHA-256 over the declared seeds, the stored bump
and the program id), so a provider cannot substitute another mint without
changing the address the user is signing. The check does not test that the
address is off the curve. The mint account must be owned by a program the
binding lists and satisfy the binding's `expect` entries (Subscriptions
requires `isInitialized`); its decimals are still whatever the provider
returned, checked against host metadata when there is any and refused above 19,
the largest scale at which a `u64` amount can still reach one whole token. The
same limit applies to host-supplied decimals and, in the overlay only, to a
scale the strict renderer read from a linked account: the canonical value there
stays the reference's. A valid extended Token-2022 layout is recognized by owner, account
type and framing. A malformed extension layout fails the binding. For a
conventional linked layout with an unexpected length the host must confirm
the scale. Accounts are read at render time: an authority created earlier in
the same transaction does not exist yet, so its delegation stays raw.

The strict engine decodes linked account bytes using the selected layout; it
does not enforce account-owner policy. Owners are passed through in hints and
used to cross-check token registry claims. Missing linked data can produce a
raw fallback; supplied malformed data produces an error. Like the reference,
the canonical layer ignores an account's size discriminators. When the length
contradicts one, the SDK reports `linked_account_layout_mismatch` and presents
the amount raw unless the host's token metadata confirms the scale.

Strings decoded from instruction or account bytes are attacker-controlled. The
canonical field keeps the reference's exact text (which drops NUL bytes), so it
may contain newlines, bidi controls or invisible characters. Such a field is
reported as `unsafe_display_text` with an escaped form in the overlay, and a
sentence that would include such text is withheld. Decoding itself can also
change the text: NUL bytes and a leading byte-order mark disappear and invalid
UTF-8 becomes U+FFFD, so a seed of `a\0b` is displayed as `ab`. The canonical
text stays the reference's, and `decoded_text_altered` names the argument (or
`account.field`) whose text is not what its bytes spell. The trailing NULs that
pad a fixed-size string are not reported. Host-supplied token names,
labels and label sources with such characters, over 128 characters, or (labels)
reading as another address are dropped with a diagnostic.

Token symbols and names are host-curated metadata with no issuer attestation.
A readable render is not a transaction-validation or authorization verdict.
The SDK leaves IDL discovery, remote token lists, CPI simulation and signing
controls to the host. It ignores on-chain token names for identity.

## Extending the engine

Add standard nodes with an oracle fixture, Rust conformance coverage and
meaningful decode/error cases. Preserve existing public semantics. Features
that the pinned model cannot represent should remain explicit presentation
extensions or be proposed upstream; do not silently reinterpret canonical
output.

## Token programs and transaction previews

The bundled Associated Token Account, original SPL Token and Token-2022
documents are derived from pinned sources. The [coverage table](implementation-status.md)
lists the exclusions. `x-solana-clearsign` describes the mint, decimal
source and warning rules. A checked amount can read the sender's decimal
argument. The presentation layer compares it with available mint and host
data. It falls back to raw base units on contradictions or a runtime scale
above 19. A sender-controlled ticker is removed even if it matches the local
symbol. Canonical display stays independently inspectable.

The Token-2022 overlay verifies the owner, initialized base layout, account
kind, zero padding and TLV framing. It excludes the 355-byte multisig layout,
duplicate records and truncated payloads. A structurally valid but unknown
extension produces a warning and disables estimates. The parser reads only
the extension fields used by the preview. It does not validate every byte of
opaque metadata. Token account initialization can also warn about the mint's
default frozen state.

For a checked transfer the signed integer debit is `gross`. A signed fee
takes precedence over an estimate. Given a valid mint, the execution epoch
selects the fee schedule. Its integer fee is
`min(ceil(gross × basis_points / 10000), cap)` with a widening multiply.
Without a fee extension the estimate is zero. Without evidence the fee and
net amount stay unknown. A contradictory explicit fee, self-transfer,
paused or non-transferable mint suppresses the net. A mint writable by an
earlier step cannot supply a reliable estimate. The hook and permanent
delegate keys come from the supplied mint bytes. A secondary UI estimate
uses the host's timestamp for scaled or interest-bearing amounts. Interest
uses the same `libm` exponential as the pinned SPL Token-2022 interface.
These floating-point estimates never enter signing amounts or value-flow
arithmetic.

## Transaction reduction

`Srf39Client::preview` and `preview_with_options` retain top-level order,
one outcome per input, and account-read information. Swift `preview` also
retains the original inputs. Warnings are derived from all outcomes. The
client uses one IDL answer per program and caches raw account reads, including
misses, for just one message. The host chooses how to obtain a consistent
snapshot across addresses. Coverage measures decoding only.

The reducer implements a conservative subset of the
[draft sRFC 41](https://github.com/solana-foundation/SRFCs/discussions/12).
It uses the same decoded arguments and presentation overlays as the
individual instructions. No summary is offered for incomplete coverage,
missing required metas, invalid account keys, an unpinned external IDL, more
than 256 steps or a transaction without any flow declarations. Explicit
inline descriptors are a host trust decision.

1. **Annotate in order.** Resolve optional accounts, active conditions, mint
   and owner associations, explicit amounts and whole balances. A false
   predicate excludes the port. An unresolved amount, token or predicate
   keeps the instruction visible. A negative signed value cannot become a
   positive transfer. The host must provide the user's signing key explicitly.
   Owner bindings never confer signing privileges.
2. **Track evidence.** Balance knowledge is keyed by account, value kind and
   mint. Native excess excludes rent and already wrapped SOL. A conditional
   reset needs an explicit zero for its own domain. Writes invalidate known
   amounts across domains before new resets take effect. Scoped resets
   constrain the consumer, including the witness account and intervening
   writes. A contradictory binding fails the preview.
3. **Merge left to right.** Match ordered ports, token identities and equal
   numeric amounts, or guard every symbolic junction and far-side balance.
   A writable barrier, another possible deposit, a mixed junction or an
   asymmetric consumed item prevents an unsafe fold. Preserve the transformer
   and carry the concrete far-side addresses into its display. Never relay
   a Token-2022 checked debit as an exact or minimum credit. A whole-balance
   slot without an amount field cannot absorb a nonzero numeric amount. A wrapped-SOL
   close needs evidence for both balances. Security warnings prevent folding.
4. **Hide lifecycle steps.** Evaluate alternative groups of conditions in
   order and recheck them in reverse to retract hides that lost their
   witness. A merged survivor stays visible. Never return an empty review.
5. **Present.** Keep zero-based original indices, amounts in base units,
   display values, full addresses and any unaffected fields. Re-evaluate the
   survivor's template only when its variables still have unambiguous values.
   A single shared amount field can split into separate debit and credit
   fields. All raw results remain available, including warnings from hidden
   steps.

The host can omit account state. The consequence is fewer symbolic merges.
Only the supplied signing key can satisfy `isSigner`. The SDK does not label
token accounts as belonging to the signer or verify that an address is a
canonical ATA. The synthetic swap and single-plan Jupiter sRFC 41 descriptors
are scoped to their demo examples. A hash binds the latter to the finalized
message and its resolved address table.

The [Jupiter v6 decoder](jupiter.md) separately reads top-level route
arguments, account bindings and optional token state. It preserves the
original instruction indices and leaves sRFC 39 coverage unchanged. The demo
can compare these routes with finalized or simulated balances. Those
observations never enter the reducer.
