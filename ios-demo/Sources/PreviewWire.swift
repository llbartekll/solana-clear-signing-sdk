import Foundation
import SolanaClearsign

/// Resolution requests only public accounts. The separate simulation
/// confirmation in SimulationView controls sharing the unsigned message.
enum PreviewWire {
    static func bytes(_ text: String) throws -> Data {
        guard text.utf8.count <= 5464, let data = Data(base64Encoded: text),
              data.count <= 4096 else { throw WireError.Malformed }
        return data
    }

    /// Reuse a real packet while removing the signatures. The app never
    /// signs it, broadcasts it or treats the expired blockhash as current.
    static func sample() throws -> String {
        guard let url = Bundle.main.url(forResource: "jupiter-unsigned", withExtension: "txt") else {
            throw WireError.Malformed
        }
        let value = try String(contentsOf: url, encoding: .utf8).trimmingCharacters(in: .whitespacesAndNewlines)
        return try SolanaTransactionWire.withoutSignatures(bytes(value)).base64EncodedString()
    }

    static func review(_ text: String, reader: (any SnapshotReader)? = nil) async throws -> ReviewResult {
        let data = try bytes(text)
        let keys = try SolanaTransactionWire.lookupTableAddresses(in: data)
        var tables = AccountSnapshot(slot: 0, accounts: [:])
        if !keys.isEmpty {
            guard let reader else { throw WireError.MissingTable }
            tables = try await reader.snapshot(Set(keys), minSlot: 0)
            try Task.checkCancellation()
        }
        let tx = try SolanaTransactionWire.resolve(data, tables: tables.accounts, contextSlot: tables.slot)
        let client = SolanaClearSigningClient(idlSource: try BundledSrf39IdlSource.solanaCorePrograms())
        let preview = try await client.preview(tx.inputs)
        var review = ReviewResult(preview: preview, signature: nil, epoch: nil, mintSlot: nil)
        review.lookupCount = keys.count
        review.snapshotSlot = keys.isEmpty ? nil : tables.slot
        review.priorityFee = tx.config.map { $0.priorityFee ?? 0 }
        review.routes = preview.jupiterRoutes()
        if !review.routes.isEmpty { review.simulation = try SimulationPacket(data, resolved: tx) }
        guard let reader else { return review }
        let tokenState = review.tokenStateAddresses
        guard !review.routes.isEmpty || !tokenState.isEmpty else { return review }

        do {
            // A direct v1 route omits its input mint. If it is discovered
            // from the source account, refetch the whole set at a single slot.
            var addresses = Set(review.routes.flatMap(\.accountAddresses)).union(tokenState)
            var state = try await reader.snapshot(addresses, minSlot: tables.slot)
            try Task.checkCancellation()
            let discovered = preview.jupiterRoutes(accounts: state.accounts)
            let additional = Set(discovered.flatMap(\.accountAddresses)).subtracting(addresses)
            if !additional.isEmpty {
                addresses.formUnion(additional)
                state = try await reader.snapshot(addresses, minSlot: state.slot)
                try Task.checkCancellation()
            }
            review.routes = preview.jupiterRoutes(accounts: state.accounts)
            review.snapshotSlot = state.slot
            if !tokenState.isEmpty {
                let accounts = ReviewAccounts(state.accounts)
                let withState = SolanaClearSigningClient(
                    idlSource: try BundledSrf39IdlSource.solanaCorePrograms(), accountDataProvider: accounts
                )
                review.preview = try await withState.preview(tx.inputs)
                review.accounts = accounts
            }
        } catch {
            try Task.checkCancellation()
            // Never mix partial RPC results. The signed route remains useful
            // in raw units. Failed address resolution above is always fatal.
            review.lookupWarning = "Token lookup failed. Check the mint and raw units."
        }
        return review
    }

    static func message(_ error: WireError) -> String {
        switch error {
        case .Malformed: return "Expected a complete legacy, v0 or v1 transaction in Base64, including signature slots."
        case .UnsupportedVersion: return "This transaction version is unsupported."
        case .MissingTable: return "Address tables are required. If a table has closed, only historical review is possible."
        case .InvalidTable, .InactiveTable, .UnavailableIndex:
            return "A lookup table or address is invalid, inactive or too new. No preview was built."
        case .DuplicateKey: return "The transaction includes duplicate account keys."
        }
    }
}
