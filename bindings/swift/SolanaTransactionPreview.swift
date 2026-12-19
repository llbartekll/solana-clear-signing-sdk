import Foundation

/// State independently checked by the wallet before the transaction.
public struct SolanaTokenAccountState: Sendable, Equatable {
    public let address: String
    public let mint: String?
    public let owner: String?
    public let preBalance: UInt64?
    /// Unsynced wrappable lamports above rent and the existing wrapped balance.
    public let nativePreBalance: UInt64?

    public init(
        address: String, mint: String? = nil, owner: String? = nil,
        preBalance: UInt64? = nil, nativePreBalance: UInt64? = nil
    ) {
        self.address = address
        self.mint = mint
        self.owner = owner
        self.preBalance = preBalance
        self.nativePreBalance = nativePreBalance
    }
}

public struct SolanaPreviewOptions: Sendable, Equatable {
    /// The wallet's signing key. Never inferred from the fee payer or token owner.
    public let signer: String?
    /// Execution epoch for fee estimates.
    public let epoch: UInt64?
    /// Unix time for the optional wallet display estimate.
    public let unixTimestamp: Int64?
    public let tokenAccounts: [SolanaTokenAccountState]

    public init(
        signer: String? = nil, epoch: UInt64? = nil, unixTimestamp: Int64? = nil,
        tokenAccounts: [SolanaTokenAccountState] = []
    ) {
        self.signer = signer
        self.epoch = epoch
        self.unixTimestamp = unixTimestamp
        self.tokenAccounts = tokenAccounts
    }

    var ffi: PreviewOptionsFfi {
        PreviewOptionsFfi(
            signer: signer, epoch: epoch, unixTimestamp: unixTimestamp,
            tokenAccounts: tokenAccounts.map {
                TokenAccountStateFfi(
                    address: $0.address, mint: $0.mint, owner: $0.owner,
                    preBalance: $0.preBalance, nativePreBalance: $0.nativePreBalance
                )
            }
        )
    }
}

public enum SolanaValueKind: Sendable, Equatable {
    case native, splToken, confidential
}

public struct SolanaValueFlowPort: Sendable, Equatable {
    public let account: String
    public let valueKind: SolanaValueKind
    public let mint: String?
    /// Base units. A whole-balance leg has no concrete amount.
    public let amount: UInt64?
    public let displayAmount: String
    public let isCreation: Bool

    init(_ ffi: ValueFlowPortFfi) {
        account = ffi.account
        switch ffi.valueKind {
        case .native: valueKind = .native
        case .splToken: valueKind = .splToken
        case .confidential: valueKind = .confidential
        }
        mint = ffi.mint
        amount = ffi.amount
        displayAmount = ffi.displayAmount
        isCreation = ffi.isCreation
    }
}

public struct SolanaMetaIntent: Sendable, Equatable {
    public let survivorIndex: Int
    public let instructionIndices: [Int]
    public let intent: String
    /// Present only if the descriptor can express the resulting legs faithfully.
    public let sentence: String?
    public let fields: [DisplayField]
    public let inputs: [SolanaValueFlowPort]
    public let outputs: [SolanaValueFlowPort]

    init(_ ffi: MetaIntentFfi) {
        survivorIndex = Int(ffi.survivorIndex)
        instructionIndices = ffi.instructionIndices.map(Int.init)
        intent = ffi.intent
        sentence = ffi.sentence
        fields = ffi.fields.map { DisplayField(label: $0.label, value: $0.value) }
        inputs = ffi.inputs.map(SolanaValueFlowPort.init)
        outputs = ffi.outputs.map(SolanaValueFlowPort.init)
    }
}

public struct SolanaIntentSummary: Sendable, Equatable {
    public let intents: [SolanaMetaIntent]
    /// Lifecycle steps omitted from the summary. All inputs remain available.
    public let hiddenIndices: [Int]

    init(_ ffi: IntentSummaryFfi) {
        intents = ffi.intents.map(SolanaMetaIntent.init)
        hiddenIndices = ffi.hiddenIndices.map(Int.init)
    }
}

/// A checked Token-2022 transfer. Integer amounts are in base units.
public struct SolanaTokenTransfer: Sendable, Equatable {
    public let mint: String
    public let gross: UInt64
    public let decimals: UInt8?
    public let fee: UInt64?
    public let recipientAmount: UInt64?
    public let feeIsEstimate: Bool
    public let displayGross: String
    public let displayFee: String?
    public let displayRecipientAmount: String?
    /// Secondary time-dependent wallet display of the gross amount.
    public let uiAmountEstimate: String?
    public let transferHook: String?
    public let permanentDelegate: String?

    init(_ ffi: TokenTransferFfi) {
        mint = ffi.mint
        gross = ffi.gross
        decimals = ffi.decimals
        fee = ffi.fee
        recipientAmount = ffi.recipientAmount
        feeIsEstimate = ffi.feeIsEstimate
        displayGross = ffi.displayGross
        displayFee = ffi.displayFee
        displayRecipientAmount = ffi.displayRecipientAmount
        uiAmountEstimate = ffi.uiAmountEstimate
        transferHook = ffi.transferHook
        permanentDelegate = ffi.permanentDelegate
    }
}

public enum TransactionCoverage: Sendable, Equatable {
    case complete, partial, unsupported
}

public struct SolanaTransactionPreview: Sendable, Equatable {
    /// Original bytes and account roles in message order, including unsupported steps.
    public let inputs: [SolanaInstructionInput]
    /// Optional reduced review. Show the original instructions when nil.
    public let summary: SolanaIntentSummary?
    public let instructions: [SolanaRenderOutcome]
    public let requiredAccounts: [String]
    public let missingAccounts: [String]

    /// Mints explicitly bound to amounts or transfers. Hosts can batch a
    /// metadata lookup without sending unrelated accounts to a token service.
    /// Supplemental swap routes can expose additional mints.
    public var tokenMints: Set<String> {
        var mints = Set<String>()
        for case let .rendered(step) in instructions {
            mints.formUnion(step.tokenMints)
        }
        for intent in summary?.intents ?? [] {
            for port in intent.inputs + intent.outputs where port.valueKind == .splToken {
                if let mint = port.mint { mints.insert(mint) }
            }
        }
        return mints
    }

    public var unsupportedIndices: [Int] {
        instructions.indices.filter { if case .unsupported = instructions[$0] { return true }; return false }
    }

    /// Measures top-level decoding only. This does not predict execution.
    public var coverage: TransactionCoverage {
        let count = unsupportedIndices.count
        if count == instructions.count { return .unsupported }
        return count == 0 ? .complete : .partial
    }

    public var warnings: [(instructionIndex: Int, diagnostic: SolanaDiagnostic)] {
        instructions.enumerated().flatMap { index, result -> [(Int, SolanaDiagnostic)] in
            guard case let .rendered(instruction) = result else { return [] }
            return instruction.diagnostics.filter { $0.severity == .warning }.map { (index, $0) }
        }
    }
}
