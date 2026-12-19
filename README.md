# Solana Clear Signing SDK

Turn Solana instructions into readable actions, amounts and addresses in
Rust and Swift. A wallet supplies the ordered top-level instructions and the
data sources it trusts. The SDK renders each step with enriched Codama IDLs
using the [sRFC 39 model](https://github.com/solana-foundation/SRFCs/discussions/4).
It can also reduce a supported sequence into a traceable summary using the
[draft sRFC 41 value-flow plugin](https://github.com/solana-foundation/SRFCs/discussions/12).

The runtime is Rust → UniFFI → Swift. JavaScript runs only during descriptor
authoring and conformance testing.

## iOS demo

Open **Previews** to review twelve offline examples. Compare the signed debit,
fee and estimated receipt for a captured Token-2022 transfer. Try the
one-unit transfer, missing mint data, a change of close authority, a hook,
a scaled balance or an unlimited approval. An unsupported instruction keeps
the review incomplete. **Create recipient account and send** replays
a synthetic legacy message, including the compute limit, the other
wallet's associated token account and the explicit transfer fee.

**Wrap and swap SOL** is a simulated route. The overview keeps the minimum
output and platform fee. **Instructions (5)** shows the original setup,
transfer, wrap, mock swap and close. The mock program is available only in
this example and its tests.

**Jupiter quote and result** replays a finalized mainnet message from
[Appendix A of sRFC 41](https://github.com/solana-foundation/SRFCs/discussions/12).
The message quotes **8.121885 Pepe** and the destination received **8.121822 Pepe**.
The replay uses a pinned route description and a dated local copy of token
names and icons. Synthetic assets carry a **DEMO** label.
For general Jupiter v6 routes use **Inspect**. The SDK has a separate
[route decoder](docs/jupiter.md) alongside the seven Codama programs.

**Subscriptions** replays separate historical Devnet transactions, including
recurring spending, fixed delegations and revocations. It tries public RPC
first and falls back to local snapshots for known examples. Looking up
another signature requires RPC access. No tab signs or submits anything.

## Inspect a transaction

In **Inspect**, paste a public Solana address for the last ten finalized
mainnet signatures or paste a signature directly. Tap Load to share that
value with the public Solana RPC. The RPC supplies historical loaded
addresses. Results include attempted instructions from failed transactions.
For a successful Jupiter swap the history view compares the instruction
quote with the change in the endpoint accounts across the whole transaction.

To preview a swap before signing, choose **Base64 → Load unsigned Jupiter
example → Resolve on mainnet**. The example uses a historical message with
empty signature slots. Resolution sends public table, token account
and mint addresses to the RPC. Expand **Route plan** or **Mints and accounts**
to inspect the split, venues, full keys and destination. Check additional
transfers, burns and approvals above the quote.

**Resolve on mainnet** and opening a finalized transaction also let the
iOS app look up token mints through [Jupiter Tokens](docs/jupiter.md#token-identity).
The token service receives a list of mints. The app fetches icons by content
hash. **Preview offline** uses the local cache only. A badge refers to the
mint alone. Always check the amount, destination and warnings.

**Simulate on mainnet** asks for separate confirmation. It shares the full
message with the public RPC after clearing outer signatures. Embedded
instruction data remains visible. Use public test data only. The RPC
replaces the blockhash and simulates against current state. The estimate
can differ from both the quote and the historical result. No action signs
or broadcasts the transaction.

For a browser wallet run `python3 -m http.server 8080 --bind 127.0.0.1 --directory examples/wallet-standard`
and open [the local page](http://127.0.0.1:8080) in a browser with a
Solana Wallet Standard wallet. Connect and open the public address on the
same device or copy it to the simulator. The page requests account access
only. An account connection cannot monitor another dApp's pending requests.

For an offline preview use **Base64** or have the originating dApp offer an
explicit link using [previewTransaction(bytes)](examples/wallet-standard/wallet.mjs).
Pass a serialized legacy, v0 or v1 transaction including signature slots.
Zero signatures are fine. The demo needs **Resolve on mainnet** for a v0
message with address lookups. A wallet can supply trusted table snapshots
to [the SDK](docs/jupiter.md#resolve-a-message) offline.
The browser helper clears outer signatures on a copy. Custom URL schemes are
public and other apps may register them. Use only
non-sensitive test data. Never pass private keys. The demo accepts
`solanaclear://account?address=…`, `solanaclear://transaction?signature=…`
and `solanaclear://preview?transaction=…` with percent-encoded base64.
It does not authenticate the sending app or verify imported signatures.

## Build and test

### Prerequisites

You need **macOS**, full **Xcode** with the iOS SDK and a Simulator runtime,
**Git**, stable Rust installed through [rustup](https://rustup.rs/), and
[XcodeGen](https://github.com/yonaskolb/XcodeGen) (`brew install xcodegen`).
Launch Xcode once to complete setup and select it under **Settings → Locations
→ Command Line Tools**. Standalone Command Line Tools are insufficient.
The first build downloads dependencies.

### Run the demo

```bash
git clone https://github.com/llbartekll/solana-clear-signing-sdk.git
cd solana-clear-signing-sdk
rustup target add aarch64-apple-ios aarch64-apple-ios-sim x86_64-apple-ios

./scripts/build-xcframework.sh
swift test
xcodegen generate --spec ios-demo/project.yml
open ios-demo/ClearsignDemo.xcodeproj
```

Select **ClearsignDemo**, choose an iOS Simulator and Run. Simulator builds
need no signing team. Start with **Transfer with a fee** in the example picker.

The SDK supports iOS 15+ and macOS 13+; the demo requires iOS 16+.
Tagged releases are consumable directly from SwiftPM: the release commit points
`Package.swift` at the published XCFramework zip and its checksum.

```swift
.package(url: "https://github.com/llbartekll/solana-clear-signing-sdk.git", exact: "X.Y.Z")
```

On `main` the manifest resolves the local XCFramework, so a checkout used as a
**local Swift package** still needs `scripts/build-xcframework.sh` first. The
generated Swift bindings are committed; CI fails when a rebuild changes them.
See [integration](docs/integration.md) for setup details and callbacks, and
[release](docs/release.md) for how versions are published.

## Use the SDK

For the seven bundled programs, supply the opt-in source and the providers
your wallet uses for account bytes and local metadata.

```swift
let client = SolanaClearSigningClient(
    idlSource: try BundledSrf39IdlSource.solanaCorePrograms(),
    accountDataProvider: accountProvider,
    presentationProvider: try LocalTokenRegistry(url: registryURL)
)

let preview = try await client.preview(
    inputs,
    options: .init(signer: signingPublicKey, epoch: executionEpoch)
)
for warning in preview.warnings {
    print(warning.instructionIndex, warning.diagnostic.code)
}
if let summary = preview.summary {
    for intent in summary.intents {
        print(intent.instructionIndices, intent.intent, intent.fields)
    }
}
```

Keep every entry in `preview.inputs` and `preview.instructions` inspectable,
including unsupported and hidden steps. A missing summary calls for a
per-instruction review. Use `render(instruction:)` for a single instruction.
[Integration](docs/integration.md#transaction-previews) covers field selection,
balance evidence, fee estimates and fallback handling.

## Scope and trust

- The supported Codama v1 subset is tested against a pinned reference.
  The wallet chooses the IDLs, RPC sources and signing policy. A digest
  verifies descriptor bytes, without attesting to the author's claims.
- The opt-in source covers System, Compute Budget, Associated Token Account,
  SPL Token and a [defined subset of Token-2022](docs/implementation-status.md).
  Unrecognized programs, opaque batches and unsupported layouts remain visible
  through raw inputs and unsupported results.
- The `x-solana-clearsign` overlay uses explicit mint bindings and security
  rules. Local labels and symbols are host-supplied. Keep raw amounts when
  evidence is missing or contradictory.
- A summary covers top-level instructions. It cannot simulate CPI, predict
  execution, prove account ownership or authorize a signature. A compute unit
  price is displayed independently of any total priority fee.

[Architecture](docs/architecture.md) explains the supported model, trust
boundaries and current limitations.

## Tests

```bash
rustup component add rustfmt clippy
cargo fmt --all -- --check
cargo clippy --all-features --all-targets -- -D warnings
cargo test --all-features
```

The JavaScript checks use Node.js and pnpm. CI pins Node **20.18.0**.

```bash
npm install --global pnpm@10.15.1
pnpm --dir conformance/oracle install --frozen-lockfile
node --test examples/wallet-standard/*.test.mjs conformance/oracle/*.test.mjs
node conformance/oracle/jupiter.mjs
pnpm --dir conformance/oracle test
pnpm --dir conformance/oracle author:verify
pnpm --dir conformance/oracle author:core:verify
pnpm --dir conformance/oracle devnet:verify
pnpm --dir conformance/oracle mainnet:verify
```

After generating the demo project, use **Product → Test** in Xcode on a
Simulator. The default suite includes the bundled captures.
Set `TEST_RUNNER_RUN_MAINNET_READS=1` for the optional read-only history,
address table and token metadata tests. Set `TEST_RUNNER_RUN_MAINNET_SIMULATION=1` to simulate
the bundled unsigned sample. These checks require no key or balance.

Live Devnet tests are opt-in: two of the three submit transactions, paid by a
committed, publicly known Devnet-only key that may need a faucet top-up. A plain
shell variable does not reach the Simulator; pass it with the prefix
`xcodebuild` forwards, or enable `RUN_DEVNET_TESTS` in the scheme's Test action:

```bash
TEST_RUNNER_RUN_DEVNET_TESTS=1 xcodebuild -project ios-demo/ClearsignDemo.xcodeproj -scheme ClearsignDemo -destination 'platform=iOS Simulator,id=YOUR_SIMULATOR_UDID' test CODE_SIGNING_ALLOWED=NO
```

The live lifecycle test covers initialization, delegation and revocation, not
payment collection.

See [conformance](conformance/README.md) for fixture coverage, provenance and
intentional regeneration commands. See [integration](docs/integration.md#build-and-test-notes)
for command-line iOS tests and setup troubleshooting.

## Documentation and license

See the [v0.5.0 implementation report](docs/implementation-status.md) for coverage, comparisons and exclusions.

- [Integration](docs/integration.md): Swift API, providers, IDL and registry setup.
- [Architecture](docs/architecture.md): runtime, supported schema and trust boundaries.
- [Conformance](conformance/README.md): oracle, captures and regression coverage.
- [Release](docs/release.md): publishing a tagged version and its XCFramework zip.
- [MIT License](LICENSE). Third-party dependencies and upstream reference
  material retain their own licenses.
