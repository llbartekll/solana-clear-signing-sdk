import Foundation
import XCTest
@testable import SolanaClearsign

final class CoreProgramsTests: XCTestCase {
    private let systemProgram = "11111111111111111111111111111111"
    private let computeBudget = "ComputeBudget111111111111111111111111111111"

    func testBundledIdlsRenderEveryFixtureScenarioWithPinnedDigests() async throws {
        let client = SolanaClearSigningClient(idlSource: try BundledSrf39IdlSource.solanaCorePrograms())
        for fixtureName in ["system", "compute-budget", "associated-token-account", "token", "token-2022", "stake", "memo"] {
            let fixture = try loadFixture(fixtureName)
            let expected = try loadExpected(fixtureName)
            let provenance = try loadProvenance(fixtureName)
            if fixtureName == "compute-budget" {
                XCTAssertEqual(provenance.rootSha256, provenance.idl.sourceSha256, fixtureName)
            } else {
                XCTAssertNotEqual(provenance.rootSha256, provenance.idl.sourceSha256, fixtureName)
            }
            for scenario in fixture.scenarios {
                let name = "\(fixtureName)/\(scenario.name)"
                let outcome = try await client.render(instruction: fixture.input(scenario))
                guard let display = try XCTUnwrap(expected[scenario.name], name) else {
                    guard case .unsupported = outcome else { return XCTFail("\(name): expected unsupported") }
                    continue
                }
                guard case let .rendered(rendered) = outcome else {
                    return XCTFail("\(name): expected rendered, got \(outcome)")
                }
                XCTAssertEqual(rendered.canonical, display.display, name)
                XCTAssertTrue(rendered.idl.digestPinned, name)
                XCTAssertEqual(rendered.idl.sha256, provenance.rootSha256, name)
                XCTAssertEqual(rendered.idl.provenance.origin, .bundled, name)
                XCTAssertEqual(rendered.idl.provenance.sourceId, "builtin:solana-core", name)
                XCTAssertFalse(rendered.diagnostics.contains { $0.code == "idl_digest_unpinned" }, name)
            }
        }
    }

    func testMemoNeverPromotesUntrustedTextToASentence() async throws {
        let client = SolanaClearSigningClient(idlSource: try BundledSrf39IdlSource.solanaCorePrograms())
        let fixture = try loadFixture("memo")
        for scenario in fixture.scenarios {
            let input = fixture.input(scenario)
            let preview = try await client.preview([input])
            guard case let .rendered(step) = preview.instructions.first else { return XCTFail(scenario.name) }
            XCTAssertNil(step.reliableSentence)
            XCTAssertEqual(preview.inputs, [input])
            if ["invalid", "nul"].contains(scenario.name) {
                XCTAssertTrue(step.diagnostics.contains { $0.code == "decoded_text_altered" }, scenario.name)
            }
            if scenario.name == "bidi" { XCTAssertFalse(preview.warnings.isEmpty) }
        }
    }

    func testStakeLegacyAuthorityPositions() async throws {
        let client = SolanaClearSigningClient(idlSource: try BundledSrf39IdlSource.solanaCorePrograms())
        let fixture = try loadFixture("stake")
        for (name, index, count) in [("delegateStake", 2, 3), ("authorizeChecked", 1, 1), ("withdraw", 2, 2)] {
            let scenario = try XCTUnwrap(fixture.scenarios.first { $0.name == name })
            let modern = fixture.input(scenario)
            var accounts = modern.accounts
            let sysvars = ["SysvarC1ock11111111111111111111111111111111",
                           "SysvarStakeHistory1111111111111111111111111",
                           "StakeConfig11111111111111111111111111111111"]
            accounts.insert(contentsOf: sysvars.prefix(count).map {
                SolanaAccountMeta(pubkey: $0, isSigner: false, isWritable: false)
            }, at: index)
            let legacy = SolanaInstructionInput(programId: modern.programId, instructionData: modern.instructionData,
                                                accounts: accounts, feePayer: modern.feePayer)
            let preview = try await client.preview([modern, legacy])
            XCTAssertEqual(preview.inputs, [modern, legacy])
            guard case let .rendered(a) = preview.instructions[0], case let .rendered(b) = preview.instructions[1]
            else { return XCTFail(name) }
            XCTAssertEqual(a.canonical, b.canonical, name)
            if name == "authorizeChecked" {
                XCTAssertTrue(b.diagnostics.contains { $0.code == "authority_change" })
            }
        }
    }

    func testSolTransferAndComputeBudgetReadWithoutTokenMetadata() async throws {
        let client = SolanaClearSigningClient(idlSource: try BundledSrf39IdlSource.solanaCorePrograms())
        let system = try loadFixture("system")
        let transfer = try await client.render(
            instruction: system.input(try XCTUnwrap(system.scenarios.first { $0.name == "transferSol" }))
        )
        guard case let .rendered(rendered) = transfer else { return XCTFail("Expected a rendered transfer") }
        XCTAssertEqual(rendered.idl.programName, "system")
        XCTAssertEqual(rendered.canonical.intent, "Transfer SOL")
        XCTAssertEqual(rendered.canonical.fields.first, DisplayField(label: "Amount", value: "0.5 SOL"))
        XCTAssertEqual(rendered.hints.amounts.first?.decimals, .literal(9))
        XCTAssertEqual(rendered.hints.amounts.first?.unit, .literal("SOL"))
        XCTAssertEqual(rendered.diagnostics, [])
        XCTAssertEqual(rendered.presentation.annotations, [])

        let budget = try loadFixture("compute-budget")
        let price = try await client.render(
            instruction: budget.input(try XCTUnwrap(budget.scenarios.first { $0.name == "setComputeUnitPrice" }))
        )
        guard case let .rendered(priced) = price else { return XCTFail("Expected a rendered price") }
        // The unit price is shown as authored; no fee is derived from it.
        XCTAssertEqual(priced.canonical.fields, [DisplayField(label: "CU Price", value: "25000 micro-lamports/CU")])
        XCTAssertEqual(priced.hints.amounts.first?.rawValue, "25000")
        XCTAssertEqual(priced.diagnostics, [])
    }

    func testTransactionPreviewPreservesUnknownInstructionsAndWarnings() async throws {
        let client = SolanaClearSigningClient(idlSource: try BundledSrf39IdlSource.solanaCorePrograms())
        func input(_ program: String, _ name: String) throws -> SolanaInstructionInput {
            let fixture = try loadFixture(program)
            return fixture.input(try XCTUnwrap(fixture.scenarios.first { $0.name == name }))
        }
        let approval = try input("token", "approveMax")
        let transfer = try input("token-2022", "transferChecked")
        let unknown = try input("associated-token-account", "unknown")
        let preview = try await client.preview([approval, unknown, transfer, transfer])
        XCTAssertEqual(preview.coverage, .partial)
        XCTAssertEqual(preview.unsupportedIndices, [1])
        XCTAssertEqual(preview.instructions.count, 4)
        XCTAssertEqual(preview.missingAccounts, [transfer.accounts[1].pubkey])
        XCTAssertTrue(preview.warnings.contains { $0.instructionIndex == 0 && $0.diagnostic.code == "unlimited_approval" })
        XCTAssertTrue(preview.warnings.contains { $0.instructionIndex == 2 && $0.diagnostic.code == "possible_transfer_fee" })
        XCTAssertNil(token2022TransferFee(owner: transfer.programId, data: Data(), gross: 1, epoch: 0))
    }

    func testCoreProgramsAreOptIn() async throws {
        XCTAssertEqual(BundledSrf39IdlSource.solanaCoreProgramIds, [systemProgram, computeBudget, "ATokenGPvbdGVxr1b2hvZbsiqW5xWH25efTNsLJA8knL", "TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA", "TokenzQdBNbLqP5VEhdkAS6EPFLC1PHnBqCXEpPxuEb", "Stake11111111111111111111111111111111111111", "MemoSq4gqABAXKb96qnH8TysNcWxMyWCqXgDLGmfcHr"])
        let core = try BundledSrf39IdlSource.solanaCorePrograms()
        for programId in BundledSrf39IdlSource.solanaCoreProgramIds {
            let document = try await core.idl(for: programId)
            XCTAssertEqual(document?.programId, programId)
            XCTAssertNotNil(document?.provenance.expectedSHA256)
        }
        let other = try await core.idl(for: "So11111111111111111111111111111111111111112")
        XCTAssertNil(other)
    }

    func testChainAsksSourcesInOrderAndNeverMasksAFailure() async throws {
        let first = StubSource(answers: ["A": .document("first")])
        let second = StubSource(answers: ["A": .document("second"), "B": .document("second")])
        let chain = Srf39IdlSourceChain([first, second])

        let fromFirst = try await chain.idl(for: "A")
        XCTAssertEqual(fromFirst?.json, "first")
        let fromSecond = try await chain.idl(for: "B")
        XCTAssertEqual(fromSecond?.json, "second")
        let missing = try await chain.idl(for: "C")
        XCTAssertNil(missing)
        let secondCalls = await second.calls
        XCTAssertEqual(secondCalls, ["B", "C"], "a hit in an earlier source ends the lookup")

        let failing = Srf39IdlSourceChain([StubSource(answers: ["A": .failure]), second])
        do {
            _ = try await failing.idl(for: "A")
            XCTFail("Expected the first source's failure")
        } catch let error as Srf39IdlSourceError {
            XCTAssertEqual(error, .unavailable(detail: "down", retryable: true))
        }
        let empty = try await Srf39IdlSourceChain([]).idl(for: "A")
        XCTAssertNil(empty)
    }

    // MARK: - Helpers

    private func loadFixture(_ name: String) throws -> Fixture {
        try decode(Fixture.self, name, "cases.json")
    }

    private func loadExpected(_ name: String) throws -> [String: ExpectedDisplay?] {
        try decode([String: ExpectedDisplay?].self, name, "expected.json")
    }

    private func loadProvenance(_ name: String) throws -> Provenance {
        try decode(Provenance.self, name, "provenance.json")
    }

    private func decode<Value: Decodable>(_: Value.Type, _ fixture: String, _ file: String) throws -> Value {
        let url = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .appendingPathComponent("conformance/fixtures/\(fixture)/\(file)")
        return try JSONDecoder().decode(Value.self, from: Data(contentsOf: url))
    }
}

private actor StubSource: Srf39IdlSource {
    enum Answer {
        case document(String)
        case failure
    }

    private let answers: [String: Answer]
    private(set) var calls: [String] = []

    init(answers: [String: Answer]) {
        self.answers = answers
    }

    func idl(for programId: String) async throws -> ResolvedSrf39Idl? {
        calls.append(programId)
        switch answers[programId] {
        case let .document(json):
            return ResolvedSrf39Idl(
                programId: programId, json: json,
                provenance: Srf39IdlProvenance(sourceId: "stub", origin: .other("test"))
            )
        case .failure:
            throw Srf39IdlSourceError.unavailable(detail: "down", retryable: true)
        case nil:
            return nil
        }
    }
}

private struct Fixture: Decodable {
    let programAddress: String
    let dataBase64: String
    let accounts: [FixtureAccount]
    let scenarios: [FixtureScenario]

    func input(_ scenario: FixtureScenario) -> SolanaInstructionInput {
        SolanaInstructionInput(
            programId: programAddress,
            instructionData: Data(base64Encoded: scenario.dataBase64 ?? dataBase64) ?? Data(),
            accounts: (scenario.accounts ?? accounts).map {
                SolanaAccountMeta(
                    pubkey: $0.address,
                    isSigner: $0.role.lowercased().contains("signer"),
                    isWritable: $0.role.lowercased().contains("writable")
                )
            }
        )
    }
}

private struct FixtureScenario: Decodable {
    let name: String
    let dataBase64: String?
    let accounts: [FixtureAccount]?
}

private struct FixtureAccount: Decodable {
    let address: String
    let role: String
}

private struct Provenance: Decodable {
    struct Idl: Decodable {
        let sourceSha256: String
    }

    let idl: Idl
    let rootSha256: String
}

private struct ExpectedDisplay: Decodable {
    struct Field: Decodable {
        let label: String
        let value: String
    }

    let intent: String
    let interpolatedIntent: String?
    let fields: [Field]

    var display: InstructionDisplay {
        InstructionDisplay(
            intent: intent,
            interpolatedIntent: interpolatedIntent,
            fields: fields.map { DisplayField(label: $0.label, value: $0.value) }
        )
    }
}
