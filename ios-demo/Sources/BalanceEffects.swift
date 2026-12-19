import Foundation
import SolanaClearsign

/// Only unsigned packets may leave this layer. No RPC is made here.
struct SimulationPacket: Sendable {
    let unsigned: Data
    private let keys: [String]
    private let writable: [String]
    private let readonly: [String]

    init(_ data: Data, resolved: ResolvedSolanaTransaction) throws {
        unsigned = try SolanaTransactionWire.withoutSignatures(data)
        keys = resolved.keys.map(\.pubkey)
        let loaded = resolved.keys.dropFirst(Int(resolved.staticKeyCount))
        writable = loaded.filter(\.isWritable).map(\.pubkey)
        readonly = loaded.filter { !$0.isWritable }.map(\.pubkey)
    }

    func effects(_ result: RPCSimulation) -> BalanceEffects? {
        let meta = result.value
        // Do not attribute a simulated change using different table contents.
        if meta.err == nil {
            guard (meta.loadedAddresses?.writable ?? []) == writable,
                  (meta.loadedAddresses?.readonly ?? []) == readonly else { return nil }
        }
        return BalanceEffects(meta: meta, keys: keys, slot: result.context.slot)
    }
}

/// Whole-transaction changes at the route endpoints, never per-hop estimates.
/// Keep the unsigned magnitude separate from the sign, including at UInt64.max.
struct BalanceEffects: Sendable {
    let slot: UInt64
    let failed: Bool
    let tokens: [String: RPCTokenBalance]
    let fee: UInt64?
    let payerChange: String?
    private let before: [String: RPCTokenBalance]
    private let after: [String: RPCTokenBalance]
    private let created: Set<String>
    private let closed: Set<String>

    init?(transaction: RPCTransaction) {
        let loaded = transaction.meta.loadedAddresses
        let keys = transaction.transaction.message.accountKeys
            + (loaded?.writable ?? []) + (loaded?.readonly ?? [])
        self.init(meta: transaction.meta, keys: keys, slot: transaction.slot)
    }

    init?(meta: RPCTransactionMeta, keys: [String], slot: UInt64) {
        guard !keys.isEmpty, Set(keys).count == keys.count else { return nil }
        self.slot = slot
        failed = meta.err != nil
        fee = meta.fee
        var opened = Set<String>()
        var removed = Set<String>()
        if !failed, let pre = meta.preBalances, let post = meta.postBalances {
            guard pre.count == keys.count, post.count == keys.count else { return nil }
            for (i, key) in keys.enumerated() {
                if pre[i] == 0 && post[i] > 0 { opened.insert(key) }
                if pre[i] > 0 && post[i] == 0 { removed.insert(key) }
            }
            payerChange = Self.change(pre[0], post[0]) { SwapAssetDisplay.scale($0, places: 9) + " SOL" }
        } else {
            payerChange = nil
        }
        created = opened
        closed = removed
        guard let pre = Self.index(meta.preTokenBalances ?? [], keys: keys),
              let post = Self.index(failed ? [] : meta.postTokenBalances ?? [], keys: keys) else { return nil }
        before = pre
        after = post
        tokens = pre.merging(post) { first, _ in first }
    }

    private static func index(_ rows: [RPCTokenBalance], keys: [String]) -> [String: RPCTokenBalance]? {
        var balances = [String: RPCTokenBalance]()
        for row in rows {
            guard keys.indices.contains(row.accountIndex), InspectRequest.validAddress(row.mint),
                  row.owner.map(InspectRequest.validAddress) ?? true,
                  row.programId == nil || row.programId == "TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA"
                    || row.programId == "TokenzQdBNbLqP5VEhdkAS6EPFLC1PHnBqCXEpPxuEb",
                  let raw = UInt64(row.uiTokenAmount.amount), String(raw) == row.uiTokenAmount.amount,
                  balances[keys[row.accountIndex]] == nil else { return nil }
            balances[keys[row.accountIndex]] = row
        }
        return balances
    }

    func delta(_ asset: JupiterAsset, metadata: ReviewTokens = ReviewTokens()) -> String? {
        let key = asset.account
        guard !failed, let row = tokens[key] else { return nil }
        if let end = after[key] {
            guard row.mint == end.mint, row.owner == end.owner, row.programId == end.programId,
                  row.uiTokenAmount.decimals == end.uiTokenAmount.decimals else { return nil }
        }
        let display = SwapAssetDisplay(asset, history: tokens, tokens: metadata)
        guard !display.conflict else { return nil }
        let a = before[key].flatMap { UInt64($0.uiTokenAmount.amount) }
        let b = after[key].flatMap { UInt64($0.uiTokenAmount.amount) }
        guard let start = a ?? (created.contains(key) ? 0 : nil),
              let end = b ?? (closed.contains(key) ? 0 : nil) else { return nil }
        return Self.change(start, end, format: display.amount)
    }

    private static func change(_ a: UInt64, _ b: UInt64, format: (UInt64) -> String) -> String {
        if a == b { return format(0) }
        return a > b ? "−" + format(a - b) : "+" + format(b - a)
    }
}
