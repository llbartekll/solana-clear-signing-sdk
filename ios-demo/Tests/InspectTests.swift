import SolanaClearsign
import XCTest
@testable import ClearsignDemo

final class InspectTests: XCTestCase {
    func testLiveReadOnlyMainnet() async throws {
        try XCTSkipUnless(ProcessInfo.processInfo.environment["RUN_MAINNET_READS"] == "1")
        let endpoint = try XCTUnwrap(URL(string: "https://api.mainnet-beta.solana.com"))
        let rpc = SolanaRPCClient(endpoint: endpoint)
        let signatures = try await rpc.recentSignatures(address: "Stake11111111111111111111111111111111111111")
        let signature = try XCTUnwrap(signatures.first?.signature)
        let transaction = try await rpc.transaction(signature: signature)
        let parsed = try TransactionParser.parse(transaction)
        XCTAssertEqual(parsed.signature, signature)
        XCTAssertFalse(parsed.instructions.isEmpty)
    }

    func testReadOnlyLinks() throws {
        let address = String(repeating: "1", count: 32)
        let url = "solanaclear://account?address=" + address
        XCTAssertEqual(InspectRequest.parse(try XCTUnwrap(URL(string: url)))?.1, address)
        for bad in [url + "&rpc=evil", url + "&address=" + address, url + "0", url + "1",
                    "https://account?address=" + address, "solanaclear://sign?transaction=AQ=="] {
            XCTAssertNil(InspectRequest.parse(try XCTUnwrap(URL(string: bad))))
        }
    }

    func testLegacyMessagesAndUnsignedV0() throws {
        for example in try LegacyMessageExample.load() {
            let count = try XCTUnwrap(example.message.first)
            let prefix = Data([count]) + Data(repeating: 0, count: Int(count) * 64)
            let legacy = prefix + example.message
            let expected = try example.inputs()
            XCTAssertEqual(try SolanaTransactionWire.resolve(legacy).inputs, expected)
            let versioned = prefix + Data([128]) + example.message
            XCTAssertEqual(try SolanaTransactionWire.resolve(versioned + Data([0])).inputs, expected)
            for bad in [versioned + Data([1]), legacy + Data([0]), Data([129, 0]) + legacy.dropFirst(),
                        prefix + Data([129]) + example.message] {
                XCTAssertThrowsError(try SolanaTransactionWire.resolve(bad))
            }
            for i in legacy.indices {
                XCTAssertThrowsError(try SolanaTransactionWire.resolve(legacy.prefix(i)))
            }
        }
        XCTAssertThrowsError(try PreviewWire.bytes(String(repeating: "A", count: 5465)))
    }

    func testMainnetReplays() async throws {
        let url = try XCTUnwrap(Bundle.main.url(forResource: "mainnet-replays", withExtension: "json"))
        let cases = try JSONDecoder().decode([RPCTransaction].self, from: Data(contentsOf: url))
        let client = SolanaClearSigningClient(idlSource: try BundledSrf39IdlSource.solanaCorePrograms())
        var routes = 0, stakes = 0, memos = 0
        XCTAssertEqual(cases.count, 18)
        for tx in cases {
            let parsed = try TransactionParser.parse(tx)
            let inputs = parsed.instructions.map(\.input)
            let result = try await client.preview(inputs)
            XCTAssertTrue(parsed.succeeded)
            XCTAssertEqual(result.inputs, inputs)
            for (i, input) in inputs.enumerated() {
                switch input.programId {
                case "JUP6LkbZbjS1jKKwapdHNy74zcZ3tLUZoi5QNyVTaV4":
                    routes += 1
                    XCTAssertTrue(result.jupiterRoutes().contains { $0.instructionIndex == UInt32(i) })
                    XCTAssertNotEqual(result.coverage, .complete)
                    XCTAssertNil(result.summary)
                    if case .rendered = result.instructions[i] { XCTFail("Unverified Jupiter route") }
                case "Stake11111111111111111111111111111111111111":
                    stakes += 1
                    guard case let .rendered(step) = result.instructions[i] else { return XCTFail(parsed.signature) }
                    if input.instructionData.first != 0 {
                        let authority = try XCTUnwrap(input.accounts.last)
                        XCTAssertTrue(authority.isSigner)
                        XCTAssertTrue(step.canonical.fields.contains { $0.value == authority.pubkey }, parsed.signature)
                    }
                case "MemoSq4gqABAXKb96qnH8TysNcWxMyWCqXgDLGmfcHr":
                    memos += 1
                    guard case let .rendered(step) = result.instructions[i] else { return XCTFail(parsed.signature) }
                    XCTAssertEqual(step.canonical.intent, "Add memo")
                    XCTAssertNil(step.reliableSentence)
                default: break
                }
            }
        }
        XCTAssertEqual(routes, 8)
        XCTAssertEqual(stakes, 14)
        XCTAssertEqual(memos, 3)
    }
}
