import CryptoKit
import Foundation
import SolanaClearsign
import SolanaSwift

/// Synthetic legacy messages without a transaction signature prefix.
struct LegacyMessageExample: Decodable {
    let family: String
    let index: Int
    let message: Data
    let sha256: String

    static func load(_ bundle: Bundle = .main) throws -> [Self] {
        struct Corpus: Decodable {
            let cases: [LegacyMessageExample]
        }
        guard let url = bundle.url(forResource: "legacy-messages", withExtension: "json") else {
            throw CocoaError(.fileNoSuchFile)
        }
        return try JSONDecoder().decode(Corpus.self, from: Data(contentsOf: url)).cases
    }

    func inputs() throws -> [SolanaInstructionInput] {
        let digest = SHA256.hash(data: message).map { String(format: "%02x", $0) }.joined()
        guard digest == sha256 else { throw CocoaError(.fileReadCorruptFile) }
        let wire = try VersionedTransaction.deserialize(data: Data([0]) + message)
        guard case let .legacy(parsed) = wire.message, try parsed.serialize() == message else {
            throw CocoaError(.fileReadCorruptFile)
        }
        let keys = parsed.accountKeys.map(\.base58EncodedString)
        guard let payer = keys.first else { throw CocoaError(.fileReadCorruptFile) }
        return try parsed.instructions.map { instruction in
            let program = Int(instruction.programIdIndex)
            guard keys.indices.contains(program), instruction.accounts.allSatisfy(keys.indices.contains) else {
                throw CocoaError(.fileReadCorruptFile)
            }
            return SolanaInstructionInput(
                programId: keys[program],
                instructionData: Data(instruction.data),
                accounts: instruction.accounts.map { index in
                    SolanaAccountMeta(pubkey: keys[index], isSigner: parsed.isAccountSigner(index: index),
                                      isWritable: parsed.isAccountWritable(index: index))
                },
                feePayer: payer
            )
        }
    }
}
