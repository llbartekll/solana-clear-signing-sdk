import Foundation

/// Read-only, deterministic parsing. Supply table snapshots from one trusted
/// bank context. Neither operation checks signatures or performs network I/O.
public enum SolanaTransactionWire {
    /// Zeros every outer signature. The message, including any embedded
    /// signatures or private instruction data, remains intact.
    public static func withoutSignatures(_ data: Data) throws -> Data {
        try transactionWithoutSignaturesFfi(data: data)
    }

    public static func lookupTableAddresses(in data: Data) throws -> [String] {
        try lookupTableAddressesFfi(data: data)
    }

    public static func resolve(_ data: Data, tables: [String: SolanaAccountData],
                               contextSlot: UInt64) throws -> ResolvedSolanaTransaction {
        try resolveTransactionFfi(data: data, tables: tables.mapValues(\.wireAccount), slot: contextSlot)
    }

    /// Offline shorthand for legacy, v1 or v0 without lookups.
    public static func resolve(_ data: Data) throws -> ResolvedSolanaTransaction {
        try resolve(data, tables: [:], contextSlot: 0)
    }
}

private extension SolanaAccountData {
    var wireAccount: Srf39AccountDataFfi { .init(owner: owner, data: data) }
}

public extension ResolvedSolanaTransaction {
    var inputs: [SolanaInstructionInput] {
        instructions.map { ix in
            SolanaInstructionInput(
                programId: ix.programId,
                instructionData: ix.instructionData,
                accounts: ix.accounts.map {
                    SolanaAccountMeta(pubkey: $0.pubkey, isSigner: $0.isSigner, isWritable: $0.isWritable)
                },
                feePayer: feePayer
            )
        }
    }
}

public extension SolanaTransactionPreview {
    /// Supplemental signed intent only. Unknown steps and non-Jupiter
    /// instructions stay in the original preview. Inspect coverage separately.
    func jupiterRoutes(accounts: [String: SolanaAccountData] = [:]) -> [JupiterRoute] {
        jupiterRoutesFfi(inputs: inputs.map(\.ffi), accounts: accounts.mapValues(\.wireAccount))
    }
}

public extension JupiterRoute {
    /// A v1 route may omit its input mint. After fetching token accounts,
    /// call jupiterRoutes again to discover any additional mint addresses.
    var accountAddresses: Set<String> {
        Set([input.account, output.account, input.mint, output.mint].compactMap { $0 })
    }
}
