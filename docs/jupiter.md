# Reviewing Jupiter v6 before signing

The SDK reads the exact packet supplied by a wallet or dApp. It makes no
network calls. The [demo walkthrough](../README.md#inspect-a-transaction)
shows the separate controls for resolving addresses and simulating the
transaction.

## Resolve a message

Pass the complete serialized transaction, including all signature slots.
Zero-filled slots work. Keep the original bytes and repeat the review if
the signing payload changes. The parser accepts legacy, v0 and v1 envelopes.
It checks structure and account positions. It does not authenticate
signatures, check whether a blockhash is live or decide who should sign.

```swift
import Foundation
import SolanaClearsign

func inspect(
    packet: Data,
    read: (Set<String>, UInt64) async throws -> (slot: UInt64, accounts: [String: SolanaAccountData])
) async throws -> (SolanaTransactionPreview, [JupiterRoute]) {
    let ids = try SolanaTransactionWire.lookupTableAddresses(in: packet)
    var tx: ResolvedSolanaTransaction
    var slot: UInt64 = 0
    if ids.isEmpty {
        tx = try SolanaTransactionWire.resolve(packet)
    } else {
        let tables = try await read(Set(ids), 0)
        slot = tables.slot
        tx = try SolanaTransactionWire.resolve(packet, tables: tables.accounts, contextSlot: slot)
    }
    let client = SolanaClearSigningClient(idlSource: try BundledSrf39IdlSource.solanaCorePrograms())
    let preview = try await client.preview(tx.inputs)
    let routes = preview.jupiterRoutes()
    var idsToRead = Set(routes.flatMap(\.accountAddresses))
    guard !idsToRead.isEmpty else { return (preview, []) }

    var state = try await read(idsToRead, slot)
    let withAccounts = preview.jupiterRoutes(accounts: state.accounts)
    let discovered = Set(withAccounts.flatMap(\.accountAddresses))
    if !discovered.isSubset(of: idsToRead) {
        idsToRead.formUnion(discovered)
        state = try await read(idsToRead, state.slot)
    }
    return (preview, preview.jupiterRoutes(accounts: state.accounts))
}
```

Implement `read` with trusted snapshots or one
[`getMultipleAccounts`](https://solana.com/developers/docs/rpc/http/getmultipleaccounts)
request per batch. Pass the second argument as the minimum context slot.
Use full account data, the account owner's program ID and the response's
context slot. Retain the address positions of null entries when mapping
responses. The [demo reader](../ios-demo/Sources/MainnetInspector/SolanaRPC.swift)
requires finalized data. The second account pass covers direct routes
whose input mint comes from the source token account.

In Rust, call `wire::transaction_lookup_tables(&packet)`,
`wire::resolve_transaction(&packet, &tables, slot)` and
`tx.jupiter_routes(&accounts)`. A wallet that has already parsed the
message can call `jupiter::jupiter_routes(&instructions, &accounts)` directly.
Inspect all top-level instructions and the fee payer alongside the routes.
V1 transaction configuration carries its absolute priority fee in lamports.

For v0 the SDK concatenates static keys, writable lookup keys from every
table, then readonly lookup keys from every table. It rejects duplicate
message keys, missing or malformed tables, unexpected account owners,
deactivating tables and inactive indices. A table cannot supply addresses
added at the snapshot slot itself. A wallet can resolve addresses locally
with trusted snapshots. The signatures cover table addresses and indexes.
The state provider supplies the resolved addresses. Only use table snapshots
from a source the wallet trusts. The demo reads them from public mainnet RPC.

History uses the finalized RPC response's loaded addresses. They can exist
even after a table has closed. Never fill missing lookups in an unrelated
pending packet with historical addresses.

## Interpret the routes

The decoder recognizes top-level calls to `JUP6LkbZbjS1jKKwapdHNy74zcZ3tLUZoi5QNyVTaV4`.
It accepts direct and shared accounts for the six route layouts below.

| Instruction family | Input | Output | Slippage reference |
| --- | --- | --- | --- |
| `route`, `route_v2`, `route_with_attestation` | Fixed | Quote | Estimated minimum output |
| `exact_out_route`, `exact_out_route_v2` | Quote | Requested | Estimated maximum input |
| `route_with_token_ledger` | Variable at execution | Quote | Estimated minimum output |

All amounts are unsigned base units. Multiplying the quote by
`(10000 − slippageBps) / 10000` and rounding down gives the ExactIn
reference. For ExactOut use `(10000 + slippageBps) / 10000` and round up.
The SDK omits this estimate for a zero quote, slippage at or above 100%,
a zero result or overflow. It is an arithmetic reference. Platform fees,
transfer fees, side effects and other instructions can change the final
balance. For variable inputs, the program determines the amount at execution.

`instructionIndex` is zero-based. Each step's `bps` describes a fraction of
its own input leg. Split paths can merge or return to the source account.
The venue comes from the Borsh enum. Dynamic steps list candidate venues
without choosing one before execution. The decoder does not authenticate
remaining DEX accounts, inspect inner calls or verify attestations. An
unrecognized or malformed call produces no route. The supplemental decoder
never promotes generic Jupiter instructions to complete sRFC 39 coverage.

## Token identity

The [iOS demo](../ios-demo/Sources/JupiterTokens.swift) calls the
[Jupiter Tokens v2 search endpoint](https://developers.jup.ag/docs/api-reference/tokens/search)
by full mainnet mint address. It uses [keyless access](https://developers.jup.ag/docs/portal/setup)
in batches of up to 40 mints. It sends neither serialized transactions
nor lists of wallet accounts to the token service. The Swift SDK receives
[host-supplied metadata](integration.md#token-metadata-and-local-labels).

The app caches up to 256 records in memory and the system caches directory.
Listings expire after an hour and misses after five minutes. Network errors
are retryable. The app checks icon hashes and dimensions before creating
thumbnails from Jupiter's CDN. A missing icon falls back to initials.
Offline imports never initiate requests. The Previews tab bundles a dated
[snapshot](../ios-demo/Resources/TokenExamples/tokens.json) and eight icons
so its output stays reproducible. Devnet uses a separate registry.

The demo pins mainnet mint keys for
[WSOL](https://solana.com/developers/docs/tokens/basics/sync-native),
[USDC](https://developers.circle.com/stablecoins/usdc-contract-addresses),
[USDT](https://tether.to/en/supported-protocols/) and
[RENDER](https://know.rendernetwork.com/general-render-network/rndr-to-render-what-you-need-to-know).
It displays wrapped SOL as WSOL. The app compares each listing with the
available decimals and token program. A listing cannot set a route's scale.
A verified badge requires a positive Jupiter verification status. Unverified
tokens keep a visible mint identifier, and suspicious listings lose their
branding. The badge provides no assurance about the account, lookup tables,
slippage, destination or execution.

Match tokens by full mint key and token program. Check the source, final
destination, any intermediate destination and the owners. The transfer
authority can be a delegate. A preceding associated account instruction can
supply a mint through its address commitment. It cannot prove the account
exists. Treat conflicts as unsafe and preserve raw units for unknown scales.
A token account can be created, closed or changed during execution.

## Quote, simulation and settlement

For the [example swap](https://solscan.io/tx/49zQWpXZVkzWry7TXNihDpKs418YKgjqc9KVJnwayKQFNu7kZtGpySkRUote4GBzmGLsarBGXSX6qyHiwg3VnSSM),
the message quotes 8.262013 USDC. At 55% slippage the calculated reference
is 3.717905 USDC. The destination gained 8.261827 USDC at finalization.
[Simulating](https://solana.com/developers/docs/rpc/http/simulatetransaction)
the unsigned packet at slot 483030222 gave 8.006414 USDC. A later simulation
can fail or return a different amount.

[Another swap](https://solscan.io/tx/5K6tMYPsZhQVZfYPPn2g7D4uRwcAFGKirYjJXLEinvs1wmPuu6hd86kBkibFMtqqscaRuxEHvb1pcwKZVUtfpbXS)
requests 0.96812313 RENDER and burns that amount in the next instruction.
The output account's net change is zero. The demo displays the additional
operation and separates whole-transaction changes from route amounts.

The simulation button uses `SolanaTransactionWire.withoutSignatures`,
`sigVerify: false` and `replaceRecentBlockhash: true`. It shares the message
only after confirmation. Never send sensitive instruction data to an
untrusted RPC. Signatures embedded inside instructions remain visible.
The demo checks simulated lookup addresses against local resolution and
withholds changes on execution errors. It reports selected endpoint accounts
and the fee payer. A temporary WSOL account can be absent both before and
after execution, in which case its change is unavailable.
