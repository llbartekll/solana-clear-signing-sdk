import SolanaClearsign
import XCTest
@testable import ClearsignDemo

final class ReviewExamplesTests: XCTestCase {
    func testEveryOfflineExampleReachesNativePreview() async throws {
        for example in ReviewExample.allCases {
            let result = try await example.load()
            let preview = result.preview
            XCTAssertFalse(preview.inputs.isEmpty)
            XCTAssertEqual(preview.inputs.count, preview.instructions.count)
            XCTAssertEqual(preview.coverage, example == .partial ? .partial : .complete, example.id)
            XCTAssertFalse(preview.warnings.contains { $0.diagnostic.code == "idl_digest_unpinned" })
            XCTAssertFalse(preview.warnings.contains { $0.diagnostic.code == "token_metadata_not_found" }, example.id)
            for case let .rendered(instruction) in preview.instructions {
                guard let transfer = instruction.transfer else { continue }
                let identity = try XCTUnwrap(result.tokens[transfer.mint], example.id)
                XCTAssertTrue(instruction.accepts(identity), example.id)
                if [.signedFee, .recipientATA, .hook].contains(example) {
                    XCTAssertEqual(identity.source, .demo)
                    XCTAssertNil(identity.metadata.isVerified)
                    XCTAssertNil(ReviewTokens.offline[transfer.mint])
                } else {
                    XCTAssertEqual(identity.metadata.symbol, example == .scaled ? "AAPLx" : "BERN")
                    XCTAssertEqual(identity.metadata.isVerified, true)
                }
            }
        }
    }

    func testWrappedSwapPreservesEconomicsAndLeavesFiveOriginalSteps() async throws {
        let result = try await ReviewExample.swap.load()
        let preview = result.preview
        let summary = try XCTUnwrap(preview.summary)
        XCTAssertEqual(preview.inputs.count, 5)
        XCTAssertEqual(summary.hiddenIndices, [0,4])
        XCTAssertEqual(summary.intents.count, 1)
        let swap = try XCTUnwrap(summary.intents.first)
        XCTAssertEqual(swap.survivorIndex, 3)
        XCTAssertEqual(swap.instructionIndices, [1,2,3])
        XCTAssertEqual(swap.inputs.first?.valueKind, .native)
        XCTAssertEqual(swap.inputs.first?.displayAmount, "0.0001 SOL")
        XCTAssertEqual(swap.outputs.first?.displayAmount, "7.309696 DEMO")
        XCTAssertTrue(swap.fields.contains { $0.label == "Platform fee (bps)" && $0.value == "96" })
        XCTAssertEqual(swap.sentence, "Swap 0.0001 SOL for at least 7.309696 DEMO")
        XCTAssertTrue(swap.fields.contains { $0.label == "From" && $0.value == preview.inputs[1].accounts[0].pubkey })
        XCTAssertFalse(swap.fields.contains { $0.value == preview.inputs[2].accounts[0].pubkey })
        guard case let .rendered(raw) = preview.instructions[3] else { return XCTFail("Missing swap") }
        XCTAssertTrue(raw.canonical.fields.contains { $0.value == preview.inputs[2].accounts[0].pubkey })
    }

    func testMainnetQuotePreservesSlippageAndDiffersFromHistoricalCredit() async throws {
        let result = try await ReviewExample.quote.load()
        let preview = result.preview
        let summary = try XCTUnwrap(preview.summary)
        XCTAssertEqual(preview.inputs.count, 7)
        XCTAssertEqual(summary.hiddenIndices, [2, 6])
        XCTAssertEqual(summary.intents.map(\.instructionIndices), [[0], [1], [3, 4, 5]])
        let swap = try XCTUnwrap(summary.intents.last)
        XCTAssertEqual(swap.survivorIndex, 5)
        XCTAssertEqual(swap.inputs.first?.account, preview.inputs[0].feePayer)
        XCTAssertEqual(swap.inputs.first?.displayAmount, "0.0001 SOL")
        let route = preview.inputs[5]
        // The optional destination is a sentinel. Use the actual token
        // account and resolve the native mint from the address table.
        XCTAssertEqual(route.accounts[4].pubkey, route.programId)
        XCTAssertEqual(swap.outputs.first?.account, route.accounts[3].pubkey)
        XCTAssertEqual(swap.outputs.first?.amount, 8_121_885)
        XCTAssertEqual(swap.sentence, "Quoted at 8.121885 tokens for 0.0001 SOL")
        XCTAssertTrue(swap.fields.contains { $0.label == "Slippage tolerance" && $0.value == "10 %" })
        XCTAssertTrue(swap.fields.contains { $0.label == "Platform fee" && $0.value == "0.96 %" })
        XCTAssertEqual(result.comparison?.sent, "0.0001 SOL")
        XCTAssertEqual(result.comparison?.mint, route.accounts[5].pubkey)
        XCTAssertTrue(preview.tokenMints.contains(route.accounts[5].pubkey))
        XCTAssertEqual(result.tokens[result.comparison?.mint]?.metadata.symbol, "Pepe")
        XCTAssertEqual(result.comparison?.quoted, "8.121885 Pepe")
        XCTAssertEqual(result.comparison?.credited, "8.121822 Pepe")
        XCTAssertEqual(preview.inputs[2].accounts[3].pubkey, "So11111111111111111111111111111111111111112")
        XCTAssertFalse(preview.inputs[2].accounts[3].isWritable)
        XCTAssertTrue(route.accounts[12].isWritable)
        XCTAssertFalse(route.accounts[12].isSigner)

        let core = SolanaClearSigningClient(idlSource: try BundledSrf39IdlSource.solanaCorePrograms())
        let ordinary = try await core.preview(preview.inputs)
        XCTAssertEqual(ordinary.unsupportedIndices, [5])
        XCTAssertNil(ordinary.summary)
    }

    func testRecipientAccountAndExplicitFeeStayVisibleTogether() async throws {
        let result = try await ReviewExample.recipientATA.load()
        let preview = result.preview
        let summary = try XCTUnwrap(preview.summary)
        XCTAssertEqual(preview.inputs.count, 3)
        XCTAssertEqual(summary.intents.map(\.instructionIndices), [[0], [1], [2]])
        XCTAssertTrue(summary.hiddenIndices.isEmpty)
        let creation = preview.inputs[1].accounts
        XCTAssertNotEqual(creation[2].pubkey, preview.inputs[1].feePayer)
        XCTAssertEqual(creation[1].pubkey, preview.inputs[2].accounts[2].pubkey)
        guard case let .rendered(send) = preview.instructions[2] else { return XCTFail("Missing send") }
        let transfer = try XCTUnwrap(send.transfer)
        XCTAssertFalse(transfer.feeIsEstimate)
        XCTAssertEqual(transfer.recipientAmount, transfer.gross - (try XCTUnwrap(transfer.fee)))
    }

    func testFeeEvidenceAndUnverifiedExamplesStayDistinct() async throws {
        func transfer(_ example: ReviewExample) async throws -> SolanaTokenTransfer {
            let result = try await example.load()
            guard case let .rendered(r) = result.preview.instructions.first else {
                throw CocoaError(.fileReadCorruptFile)
            }
            return try XCTUnwrap(r.transfer)
        }
        let bern = try await transfer(.bern)
        let tiny = try await transfer(.tiny)
        let signed = try await transfer(.signedFee)
        let missing = try await transfer(.missingState)
        XCTAssertTrue(bern.feeIsEstimate)
        XCTAssertEqual(bern.displayRecipientAmount, "50.92034")
        XCTAssertEqual(tiny.displayRecipientAmount, "0")
        XCTAssertFalse(signed.feeIsEstimate)
        XCTAssertEqual(signed.displayRecipientAmount, "200000")
        XCTAssertNil(missing.displayRecipientAmount)
        XCTAssertNil(missing.fee)
        let hook = try await transfer(.hook)
        XCTAssertNotNil(hook.transferHook)
        let scaled = try await transfer(.scaled)
        XCTAssertNil(scaled.transferHook)
        XCTAssertNotNil(scaled.permanentDelegate)
        XCTAssertNotNil(scaled.uiAmountEstimate)
    }

    func testSecurityWarningsSurvivePartialCoverage() async throws {
        let partial = try await ReviewExample.partial.load()
        XCTAssertEqual(partial.preview.unsupportedIndices, [1])
        XCTAssertNil(partial.preview.summary)
        XCTAssertTrue(partial.preview.warnings.contains {
            $0.instructionIndex == 0 && $0.diagnostic.code == "unlimited_approval"
        })
        let change = try await ReviewExample.authority.load()
        XCTAssertTrue(change.preview.warnings.contains { $0.diagnostic.code == "authority_change" })
    }
}
