import SolanaClearsign
import XCTest
@testable import ClearsignDemo

/// Check the complete message including Compute Budget, ATA and
/// Memo instructions. The synthetic messages stay offline.
final class LegacyMessageTests: XCTestCase {
    func testCompleteLegacyMessages() async throws {
        let vectors = try LegacyMessageExample.load()
        let client = SolanaClearSigningClient(idlSource: try BundledSrf39IdlSource.solanaCorePrograms())
        let ata = "ATokenGPvbdGVxr1b2hvZbsiqW5xWH25efTNsLJA8knL"
        let memo = "MemoSq4gqABAXKb96qnH8TysNcWxMyWCqXgDLGmfcHr"
        XCTAssertEqual(vectors.count, 14)
        var instructions = 0, creations = 0, fees = 0, memos = 0
        for vector in vectors {
            let name = "\(vector.family)[\(vector.index)]"
            let inputs = try vector.inputs()
            let payer = try XCTUnwrap(inputs.first?.feePayer)
            let preview = try await client.preview(inputs, options: .init(signer: payer))
            instructions += inputs.count
            XCTAssertEqual(preview.inputs, inputs, name)
            XCTAssertEqual(preview.coverage, .complete, name)
            for i in inputs.indices where inputs[i].programId == memo {
                memos += 1
                guard case let .rendered(step) = preview.instructions[i] else { return XCTFail(name) }
                XCTAssertEqual(step.canonical.intent, "Add memo")
                XCTAssertNil(step.reliableSentence)
            }
            if let i = inputs.firstIndex(where: { $0.programId == ata }) {
                creations += 1
                XCTAssertTrue(inputs[i].instructionData.isEmpty, name)
                XCTAssertNotEqual(inputs[i].accounts[2].pubkey, payer, name)
                let summary = try XCTUnwrap(preview.summary, name)
                XCTAssertTrue(summary.intents.contains { $0.instructionIndices == [i] }, name)
            }
            if vector.family == "token-2022" {
                guard case let .rendered(last) = preview.instructions.last else { return XCTFail(name) }
                let transfer = try XCTUnwrap(last.transfer, name)
                let fee = try XCTUnwrap(transfer.fee, name)
                XCTAssertFalse(transfer.feeIsEstimate, name)
                XCTAssertEqual(fee, (transfer.gross * 4 + 99) / 100, name)
                XCTAssertEqual(transfer.recipientAmount, transfer.gross - fee, name)
                fees += 1
            }
        }
        XCTAssertEqual(instructions, 35)
        XCTAssertEqual(creations, 5)
        XCTAssertEqual(fees, 5)
        XCTAssertEqual(memos, 2)
    }
}
