import Foundation
import XCTest
@testable import SolanaClearsign

final class CoreProgramsTests: XCTestCase {
    private let systemProgram = "11111111111111111111111111111111"
    private let computeBudget = "ComputeBudget111111111111111111111111111111"

    func testBundledIdlsRenderEveryFixtureScenarioWithPinnedDigests() async throws {
        let client = SolanaClearSigningClient(idlSource: try BundledSrf39IdlSource.solanaCorePrograms())
        for fixtureName in ["system", "compute-budget"] {
            let fixture = try loadFixture(fixtureName)
            let expected = try loadExpected(fixtureName)
            let provenance = try loadProvenance(fixtureName)
            XCTAssertEqual(provenance.rootSha256, provenance.idl.sourceSha256, fixtureName)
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

    func testCoreProgramsAreOptIn() async throws {
        XCTAssertEqual(BundledSrf39IdlSource.solanaCoreProgramIds, [systemProgram, computeBudget])
        let core = try BundledSrf39IdlSource.solanaCorePrograms()
        for programId in BundledSrf39IdlSource.solanaCoreProgramIds {
            let document = try await core.idl(for: programId)
            XCTAssertEqual(document?.programId, programId)
            XCTAssertNotNil(document?.provenance.expectedSHA256)
        }
        let other = try await core.idl(for: "TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA")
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
