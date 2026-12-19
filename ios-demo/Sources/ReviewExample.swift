import Foundation
import SolanaClearsign
import SolanaSwift

/// Mainnet examples replay captured instructions and messages. No example requests
/// an RPC connection, creates a keypair or assembles a transaction to sign.
enum ReviewExample: String, CaseIterable, Identifiable {
    case bern, tiny, signedFee, recipientATA, swap, quote, approval, authority, scaled, hook, missingState, partial

    var id: String { rawValue }

    var title: String {
        switch self {
        case .bern: return "Transfer with a fee"
        case .tiny: return "Fee takes the full amount"
        case .signedFee: return "Explicit transfer fee"
        case .recipientATA: return "Create recipient account and send"
        case .swap: return "Wrap and swap SOL"
        case .quote: return "Jupiter quote and result"
        case .approval: return "Unlimited approval"
        case .authority: return "Change close authority"
        case .scaled: return "Scaled balance and delegate"
        case .hook: return "Transfer hook"
        case .missingState: return "Missing mint data"
        case .partial: return "Unknown instruction"
        }
    }

    var source: String {
        switch self {
        case .bern, .tiny, .authority, .missingState: return "Mainnet instruction"
        case .quote: return "Mainnet replay · sRFC 41"
        case .signedFee, .recipientATA: return "Synthetic example"
        default: return "Simulated example"
        }
    }

    func load(in bundle: Bundle = .main) async throws -> ReviewResult {
        let data = try SnapshotFile.load(bundle)
        let core = try BundledSrf39IdlSource.solanaCorePrograms()
        var sources: [any Srf39IdlSource] = [core]
        var state = ReviewState()
        var options = SolanaPreviewOptions()
        var signature: String?
        var symbol: String?
        let inputs: [SolanaInstructionInput]
        switch self {
        case .recipientATA:
            guard let example = try LegacyMessageExample.load(bundle).first(where: {
                $0.family == "token-2022" && $0.index == 1
            }) else { throw CocoaError(.fileReadCorruptFile) }
            inputs = try example.inputs()
            options = .init(signer: inputs.first?.feePayer)
        case .quote:
            return try await MainnetSwap.load(bundle, core: core)
        case .swap:
            let mock = try SwapExample(bundle: bundle)
            sources.append(mock.source)
            inputs = mock.inputs
            options = mock.options
        case .approval, .partial:
            let approve = ExampleKeys.input(3, [4] + [UInt8](repeating: 255, count: 8),
                                            [ExampleKeys.source, ExampleKeys.destination, ExampleKeys.wallet])
            let unknown = ExampleKeys.input(4, [255, 3, 9, 3], [ExampleKeys.source])
            inputs = self == .approval ? [approve] : [approve, unknown]
        case .hook:
            // No captured mint in this corpus has a nonzero hook program.
            // Keep the synthetic mint and its program distinct from live assets.
            var bytes = Data(repeating: 0, count: 166)
            bytes[44] = 6
            bytes[45] = 1
            bytes[165] = 1
            bytes.append(contentsOf: [14, 0, 64, 0])
            bytes.append(Data(repeating: 0, count: 32))
            bytes.append(contentsOf: Base58.decode(ExampleKeys.extra))
            let mint = ExampleKeys.outputMint
            let snapshot = SnapshotFile.Mint(label: "DEMO", programAddress: data.programAddress,
                                             dataBase64: bytes, slot: 0)
            state = ReviewState(mint: mint, snapshot: snapshot)
            symbol = snapshot.label
            inputs = [ExampleKeys.input(4, [12, 96, 227, 22, 0, 0, 0, 0, 0, 6],
                                        [ExampleKeys.source, mint, ExampleKeys.destination, ExampleKeys.wallet,
                                         ExampleKeys.extra])]
        case .scaled:
            guard let (mint, snapshot) = data.mints.first(where: { $0.value.label == "AAPLx" }) else {
                throw CocoaError(.fileReadCorruptFile)
            }
            // Synthetic checked transfer against a captured, scaled mint.
            inputs = [ExampleKeys.input(4, [12, 0, 225, 245, 5, 0, 0, 0, 0, 8],
                                        [ExampleKeys.source, mint, ExampleKeys.destination, ExampleKeys.wallet])]
            options = .init(epoch: snapshot.slot / 432_000, unixTimestamp: 1_797_421_123)
            state = ReviewState(mint: mint, snapshot: snapshot)
            symbol = snapshot.label
        case .bern, .tiny, .authority, .signedFee, .missingState:
            let name: String
            switch self {
            case .signedFee: name = "transfer-checked-with-fee-1-example"
            case .tiny: name = "bern-transfer-checked-one-unit-mainnet"
            case .authority: name = "pyusd-set-authority-mainnet"
            default: name = "bern-transfer-checked-fee-mainnet"
            }
            guard let capture = data.cases.first(where: { $0.scenario.name == name }) else {
                throw CocoaError(.fileReadCorruptFile)
            }
            let scenario = capture.scenario
            inputs = [SolanaInstructionInput(
                programId: data.programAddress, instructionData: scenario.dataBase64,
                accounts: scenario.accounts.map {
                    SolanaAccountMeta(pubkey: $0.address, isSigner: $0.role.lowercased().contains("signer"),
                                      isWritable: $0.role.hasPrefix("writable"))
                }
            )]
            signature = capture.source.signature
            options = .init(epoch: capture.source.slot.map { $0 / 432_000 },
                            unixTimestamp: capture.source.blockTime)
            if self != .missingState, scenario.accounts.count > 1 {
                let mint = scenario.accounts[1].address
                if let snapshot = data.mints[mint] {
                    state = ReviewState(mint: mint, snapshot: snapshot)
                    symbol = snapshot.label
                }
            }
        }
        let client = SolanaClearSigningClient(
            idlSource: Srf39IdlSourceChain(sources),
            accountDataProvider: state,
            presentationProvider: state
        )
        let preview = try await client.preview(inputs, options: options)
        return ReviewResult(preview: preview, signature: signature, symbol: symbol,
                            epoch: options.epoch, mintSlot: self == .hook ? nil : state.snapshot?.slot)
    }
}

struct ReviewResult {
    let preview: SolanaTransactionPreview
    let signature: String?
    let symbol: String?
    let epoch: UInt64?
    let mintSlot: UInt64?
    var comparison: MainnetSwap.Comparison?
    var routes: [JupiterRoute] = []
    var effects: BalanceEffects?
    var simulation: SimulationPacket?
    var historicalTokens: [String: RPCTokenBalance] { effects?.tokens ?? [:] }
    var lookupCount = 0
    var snapshotSlot: UInt64?
    var priorityFee: UInt64?
    var lookupWarning: String?
}

private enum ExampleKeys {
    static let wallet = "7ktZK7a28phex41kcsct6YBHQt38MMezsoecq1UuiKFh"
    static let source = "7porTR32j7zt69GG4AwoPQx3f3FL2RLpSDKGtPXWTeaQ"
    static let destination = "YMN9Qj5jPNp7j14VPcML1B6xGgcPWVZUGLFU3Mnyfaf"
    static let extra = "82ZjtKS4W1tZWR1nN4vZG3GLPWsw3cQH7SKF4XfJheYX"
    static let nativeMint = "So11111111111111111111111111111111111111112"
    static let outputMint = "cGfHiC6Kgg3FpFZvgwGcswsCRtp4aBP2fzuXRQPizuN"
    static let swap = "DyRkUpQxYG2VnP2SkMdQs5BTsVPeKCpSHLxzByc2Sxvj"
    static let programs = BundledSrf39IdlSource.solanaCoreProgramIds + [swap]

    static func input(_ program: Int, _ data: [UInt8], _ accounts: [String]) -> SolanaInstructionInput {
        SolanaInstructionInput(
            programId: programs[program], instructionData: Data(data),
            accounts: accounts.map { key in
                let readOnly = programs.contains(key) || [nativeMint, outputMint, extra].contains(key)
                let isMint = program == 4 && accounts.count > 1 && key == accounts[1]
                return SolanaAccountMeta(pubkey: key, isSigner: key == wallet, isWritable: !readOnly && !isMint)
            }, feePayer: wallet
        )
    }
}

/// A synthetic route with the wrap/swap/close shape of sRFC 41 Appendix A.
/// The mock program is available only in this offline example.
private struct SwapExample {
    let source: BundledSrf39IdlSource
    let inputs: [SolanaInstructionInput]
    let options: SolanaPreviewOptions

    init(bundle: Bundle) throws {
        typealias K = ExampleKeys
        guard let url = bundle.url(forResource: "root", withExtension: "json", subdirectory: "value-flow-swap"),
              let swapData = Data(base64Encoded: "oIYBAAAAAACAiW8AAAAAAGAA")
        else { throw CocoaError(.fileNoSuchFile) }
        let entry = BundledSrf39IdlSource.Entry(
            programId: K.swap, fileName: "root.json",
            sha256: "21b58a7bf4a0db51ed2a034f7b2f83f8d5353aa0a2ea0da72dfb77500bdefa6c"
        )
        source = try BundledSrf39IdlSource(entries: [entry], directory: url.deletingLastPathComponent())
        let ata = try PublicKey.associatedTokenAddress(
            walletAddress: PublicKey(string: K.wallet), tokenMintAddress: PublicKey(string: K.nativeMint),
            tokenProgramId: TokenProgram.id
        ).base58EncodedString
        inputs = [
            K.input(2, [1], [K.wallet, ata, K.wallet, K.nativeMint, K.programs[0], K.programs[3]]),
            K.input(0, [2,0,0,0,160,134,1,0,0,0,0,0], [K.wallet, ata]),
            K.input(3, [17], [ata]),
            K.input(K.programs.count - 1, Array(swapData), [ata, K.destination, K.nativeMint, K.outputMint]),
            K.input(3, [9], [ata, K.wallet, K.wallet]),
        ]
        options = .init(signer: K.wallet, tokenAccounts: [
            .init(address: ata, mint: K.nativeMint, owner: K.wallet, preBalance: 0, nativePreBalance: 0)
        ])
    }
}

private struct SnapshotFile: Decodable {
    let programAddress: String
    let cases: [Capture]
    let mints: [String: Mint]

    struct Capture: Decodable {
        let scenario: Scenario
        let source: Source
    }
    struct Scenario: Decodable {
        let name: String
        let dataBase64: Data
        let accounts: [Account]
    }
    struct Source: Decodable {
        let slot: UInt64?
        let blockTime: Int64?
        let signature: String?
    }
    struct Account: Decodable {
        let address: String
        let role: String
    }
    struct Mint: Decodable, Sendable {
        let label: String
        let programAddress: String
        let dataBase64: Data
        let slot: UInt64
    }

    static func load(_ bundle: Bundle) throws -> Self {
        guard let url = bundle.url(forResource: "token-2022-snapshots", withExtension: "json") else {
            throw CocoaError(.fileNoSuchFile)
        }
        return try JSONDecoder().decode(Self.self, from: Data(contentsOf: url))
    }
}

private final class ReviewState: SolanaAccountDataProvider, SolanaPresentationMetadataProvider, Sendable {
    let mint: String?
    let snapshot: SnapshotFile.Mint?

    init(mint: String? = nil, snapshot: SnapshotFile.Mint? = nil) {
        self.mint = mint
        self.snapshot = snapshot
    }

    func accountData(for address: String) async -> SolanaAccountData? {
        guard address == mint, let snapshot else { return nil }
        return SolanaAccountData(owner: snapshot.programAddress, data: snapshot.dataBase64)
    }

    func tokenMetadata(for mint: String) async -> SolanaTokenMetadata? {
        guard mint == self.mint, let snapshot else { return nil }
        return SolanaTokenMetadata(symbol: snapshot.label, tokenProgram: snapshot.programAddress)
    }

    func addressLabel(for address: String) async -> SolanaAddressLabel? { nil }
}
