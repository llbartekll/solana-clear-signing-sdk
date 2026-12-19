import Foundation
import SolanaClearsign
import XCTest

final class JupiterTests: XCTestCase {
    struct Corpus: Decodable {
        struct Snapshot: Decodable {
            let data: Data
            let owner: String
            var account: SolanaAccountData { .init(owner: owner, data: data) }
        }
        struct Packet: Decodable {
            struct Expected: Decodable {
                let name: String
                let inputAmount: UInt64?
                let unresolvedInputMint: Bool?
                let outputAmount: UInt64
                let inputMint: String
                let outputMint: String
            }
            let wire: Data
            let lookupTables: [String]
            let routes: [Expected]
            let priorityFee: UInt64?
        }
        let cases: [Packet]
        let tableSlot: UInt64
        let tables: [String: Snapshot]
        let tokens: [String: Snapshot]
    }

    private func corpus() throws -> Corpus {
        let url = URL(fileURLWithPath: #filePath).deletingLastPathComponent()
            .deletingLastPathComponent().deletingLastPathComponent()
            .appendingPathComponent("conformance/captures/jupiter-mainnet.json")
        return try JSONDecoder().decode(Corpus.self, from: Data(contentsOf: url))
    }

    func testMainnetRouteInputsAndMintsSurviveFFI() async throws {
        let data = try corpus()
        let client = SolanaClearSigningClient(idlSource: try BundledSrf39IdlSource.solanaCorePrograms())
        for packet in data.cases {
            XCTAssertEqual(try SolanaTransactionWire.lookupTableAddresses(in: packet.wire), packet.lookupTables)
            if packet.lookupTables.contains(where: { data.tables[$0] == nil }) {
                XCTAssertThrowsError(try SolanaTransactionWire.resolve(packet.wire, tables: data.tables.mapValues(\.account),
                                                                        contextSlot: data.tableSlot)) {
                    XCTAssertEqual($0 as? WireError, .MissingTable)
                }
                continue
            }
            let tx = try SolanaTransactionWire.resolve(packet.wire, tables: data.tables.mapValues(\.account),
                                                       contextSlot: data.tableSlot)
            XCTAssertEqual(tx.config?.priorityFee, packet.priorityFee)
            let unsigned = try SolanaTransactionWire.withoutSignatures(packet.wire)
            XCTAssertNotEqual(unsigned, packet.wire)
            XCTAssertEqual(try SolanaTransactionWire.withoutSignatures(unsigned), unsigned)
            let restored = try SolanaTransactionWire.resolve(unsigned, tables: data.tables.mapValues(\.account),
                                                             contextSlot: data.tableSlot)
            XCTAssertEqual(tx, restored)
            XCTAssertEqual(tx.keys.first?.pubkey, tx.feePayer)
            XCTAssertTrue(tx.keys.dropFirst(Int(tx.staticKeyCount)).allSatisfy { !$0.isSigner })
            let preview = try await client.preview(tx.inputs)
            let routes = preview.jupiterRoutes(accounts: data.tokens.mapValues(\.account))
            XCTAssertEqual(routes.count, packet.routes.count)
            for (route, expected) in zip(routes, packet.routes) {
                XCTAssertEqual(route.instruction, expected.name)
                if expected.unresolvedInputMint == true {
                    XCTAssertNil(route.input.mint)
                    XCTAssertNil(route.input.decimals)
                } else {
                    XCTAssertEqual(route.input.mint, expected.inputMint)
                    XCTAssertNotNil(route.input.decimals, packet.routes[0].inputMint)
                }
                XCTAssertEqual(route.output.mint, expected.outputMint)
                XCTAssertEqual(route.inputAmount, expected.inputAmount)
                XCTAssertEqual(route.outputAmount, expected.outputAmount)
                XCTAssertNotNil(route.output.decimals)
                XCTAssertTrue(preview.unsupportedIndices.contains(Int(route.instructionIndex)))
                XCTAssertNil(preview.summary)
            }
        }
    }

    func testNoGuessingWhenLookupOrTokenEvidenceIsMissingOrWrong() async throws {
        let data = try corpus()
        let packet = try XCTUnwrap(data.cases.first)
        XCTAssertThrowsError(try SolanaTransactionWire.resolve(packet.wire)) {
            XCTAssertEqual($0 as? WireError, .MissingTable)
        }
        let tx = try SolanaTransactionWire.resolve(packet.wire, tables: data.tables.mapValues(\.account),
                                                   contextSlot: data.tableSlot)
        let client = SolanaClearSigningClient(idlSource: try BundledSrf39IdlSource.solanaCorePrograms())
        let preview = try await client.preview(tx.inputs)
        let route = try XCTUnwrap(preview.jupiterRoutes().first)
        XCTAssertNil(route.input.mint)
        XCTAssertNil(route.input.decimals)
        var accounts = data.tokens.mapValues(\.account)
        accounts[route.output.account] = try XCTUnwrap(accounts[route.input.account])
        let conflicting = try XCTUnwrap(preview.jupiterRoutes(accounts: accounts).first)
        XCTAssertEqual(conflicting.output.source, .conflict)
        XCTAssertNil(conflicting.output.decimals)
        XCTAssertFalse(conflicting.output.warnings.isEmpty)
    }
}
