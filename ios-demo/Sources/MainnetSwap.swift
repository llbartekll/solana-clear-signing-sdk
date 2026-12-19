import CryptoKit
import Foundation
import SolanaClearsign

/// Replay of sRFC 41 Appendix A, vector 2. Only this finalized message has
/// the route layout, mint scale and lookup addresses checked below.
enum MainnetSwap {
    struct Comparison {
        let survivorIndex: Int
        let sent: String
        let mint: String
        let token: ReviewToken?
        let quoted: String
        let credited: String
    }

    private struct Snapshot: Decodable {
        let wrappedAccount: String
        let preLamports: UInt64
        let destination: String
        let outputMint: String
        let decimals: UInt8
        let before: String
        let after: String
    }

    static func load(_ bundle: Bundle, core: BundledSrf39IdlSource) async throws -> ReviewResult {
        guard let url = bundle.url(forResource: "message", withExtension: "json",
                                   subdirectory: "value-flow-route") else { throw CocoaError(.fileNoSuchFile) }
        let bytes = try Data(contentsOf: url)
        // The signed message refers to lookup indices. Pin the resolved
        // addresses and balance evidence as well as the instruction bytes.
        let digest = SHA256.hash(data: bytes).map { String(format: "%02x", $0) }.joined()
        guard digest == "bcb199e7fd0fa08a9e0f921dc374e69aad69325e2a95dc415f783b171fd57b3c" else {
            throw CocoaError(.fileReadCorruptFile)
        }
        let tx = try TransactionParser.parse(JSONDecoder().decode(RPCTransaction.self, from: bytes))
        let snapshot = try JSONDecoder().decode(Snapshot.self, from: bytes)
        guard tx.succeeded, snapshot.preLamports == 0, snapshot.decimals == 6,
              let before = UInt64(snapshot.before), let after = UInt64(snapshot.after), after >= before
        else { throw CocoaError(.fileReadCorruptFile) }

        let entry = BundledSrf39IdlSource.Entry(
            programId: "JUP6LkbZbjS1jKKwapdHNy74zcZ3tLUZoi5QNyVTaV4", fileName: "root.json",
            sha256: "eed452384aa95110ecb42cdc42bb38dda5e7fe7844d2cce3bc531ef7554575c2"
        )
        let route = try BundledSrf39IdlSource(entries: [entry], directory: url.deletingLastPathComponent())
        let tokens = ReviewTokens.offline
        let client = SolanaClearSigningClient(idlSource: Srf39IdlSourceChain([core, route]),
                                              presentationProvider: tokens)
        // The temporary ATA had zero lamports before this message. Never
        // infer zero from an absent balance record in an arbitrary replay.
        let account = SolanaTokenAccountState(address: snapshot.wrappedAccount,
                                               preBalance: 0, nativePreBalance: 0)
        let preview = try await client.preview(tx.instructions.map(\.input),
                                              options: .init(signer: tx.feePayer, tokenAccounts: [account]))
        guard let swap = preview.summary?.intents.first(where: { $0.survivorIndex == 5 }),
              let input = swap.inputs.first, input.valueKind == .native, let output = swap.outputs.first,
              output.account == snapshot.destination, output.mint == snapshot.outputMint,
              let quoted = output.amount
        else { throw CocoaError(.fileReadCorruptFile) }
        // Post-execution balances only feed this comparison, never the SDK.
        let token = tokens[snapshot.outputMint].flatMap { item in
            item.matches(decimals: snapshot.decimals, program: JupiterToken.original) ? item : nil
        }
        let label = token.flatMap { $0.canLabelAmount ? $0.metadata.symbol : nil }
            ?? InstructionPreview.shortAddress(snapshot.outputMint)
        func amount(_ raw: UInt64) -> String {
            SwapAssetDisplay.scale(raw, places: Int(snapshot.decimals)) + " " + label
        }
        let comparison = Comparison(survivorIndex: swap.survivorIndex, sent: input.displayAmount,
                                    mint: snapshot.outputMint, token: token,
                                    quoted: amount(quoted), credited: amount(after - before))
        return ReviewResult(preview: preview, signature: tx.signature, tokens: tokens, epoch: nil,
                            mintSlot: nil, comparison: comparison)
    }
}
