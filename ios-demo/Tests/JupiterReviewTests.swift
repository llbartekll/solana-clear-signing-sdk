import SolanaClearsign
import XCTest
@testable import ClearsignDemo

final class JupiterReviewTests: XCTestCase {
    private struct Corpus: Decodable, SnapshotReader {
        struct Row: Decodable { let data: Data; let owner: String }
        struct Packet: Decodable {
            struct Expected: Decodable {
                let name: String
                let inputAmount: UInt64?
                let outputAmount: UInt64
                let inputMint: String
                let outputMint: String
                let unresolvedInputMint: Bool?
                let slippageBps: UInt16
                let platformFeeBps: UInt16
            }
            let wire: Data
            let signature: String
            let historical: RPCTransaction?
            let routes: [Expected]
        }
        let cases: [Packet]
        let tables: [String: Row]
        let tokens: [String: Row]
        let tableSlot: UInt64

        func snapshot(_ addresses: Set<String>, minSlot: UInt64) async throws -> AccountSnapshot {
            XCTAssertLessThanOrEqual(minSlot, tableSlot)
            let data = addresses.reduce(into: [String: SolanaAccountData]()) { map, key in
                if let row = tables[key] ?? tokens[key] {
                    map[key] = SolanaAccountData(owner: row.owner, data: row.data)
                }
            }
            return AccountSnapshot(slot: tableSlot, accounts: data)
        }
    }

    private func corpus() throws -> Corpus {
        let url = try XCTUnwrap(Bundle(for: Self.self).url(forResource: "jupiter-mainnet", withExtension: "json"))
        return try JSONDecoder().decode(Corpus.self, from: Data(contentsOf: url))
    }

    @MainActor
    func testPreSigningExampleNeedsExplicitResolution() async throws {
        let text = try PreviewWire.sample()
        let raw = try PreviewWire.bytes(text)
        XCTAssertEqual(raw[1..<65], Data(repeating: 0, count: 64))
        do {
            _ = try await PreviewWire.review(text)
            XCTFail("Unresolved lookup silently succeeded")
        } catch { XCTAssertEqual(error as? WireError, .MissingTable) }
        let result = try await PreviewWire.review(text, reader: corpus())
        XCTAssertEqual(result.lookupCount, 2)
        let route = try XCTUnwrap(result.routes.first)
        let card = JupiterReview(route: route, history: [:])
        XCTAssertEqual(card.input.amount(try XCTUnwrap(route.inputAmount)), "189840.322029 TwEp1d…Epump")
        XCTAssertEqual(card.output.amount(route.outputAmount), "8.262013 USDC")
        XCTAssertEqual(card.output.amount(try XCTUnwrap(route.estimatedThreshold)), "3.717905 USDC")
        XCTAssertEqual(route.steps.map(\.venue), ["PumpSwapSellV4", "BisonFiMarketBackedV3"])
        XCTAssertNil(result.preview.summary)
    }

    func testHistoricalRoutesWithMissingTablesOnlyUseFinalizedAddresses() async throws {
        let data = try corpus()
        let archived = data.cases.filter { $0.historical != nil }
        XCTAssertEqual(archived.count, 9)
        let client = SolanaClearSigningClient(idlSource: try BundledSrf39IdlSource.solanaCorePrograms())
        for packet in archived {
            let tx = try XCTUnwrap(packet.historical)
            let parsed = try TransactionParser.parse(tx)
            XCTAssertTrue(parsed.succeeded)
            XCTAssertEqual(parsed.signature, packet.signature)
            let preview = try await client.preview(parsed.instructions.map(\.input))
            let routes = preview.jupiterRoutes()
            let evidence = try XCTUnwrap(BalanceEffects(transaction: tx))
            XCTAssertEqual(routes.count, packet.routes.count)
            for (route, expected) in zip(routes, packet.routes) {
                XCTAssertEqual(route.instruction, expected.name)
                XCTAssertEqual(route.inputAmount, expected.inputAmount)
                XCTAssertEqual(route.outputAmount, expected.outputAmount)
                XCTAssertEqual(SwapAssetDisplay(route.input, history: evidence.tokens).mint, expected.inputMint)
                XCTAssertEqual(SwapAssetDisplay(route.output, history: evidence.tokens).mint, expected.outputMint)
                XCTAssertEqual(route.slippageBps, expected.slippageBps)
                XCTAssertEqual(route.platformFeeBps, expected.platformFeeBps)
                if route.mode == .tokenLedger {
                    XCTAssertNil(route.inputAmount)
                    XCTAssertNotNil(route.tokenLedger)
                }
            }
        }
    }

    func testFailedMintRefreshDiscardsPartialDataAndKeepsRawIntent() async throws {
        struct TruncatedRead: SnapshotReader {
            let data: Corpus
            let missing: String
            func snapshot(_ addresses: Set<String>, minSlot: UInt64) async throws -> AccountSnapshot {
                if addresses.contains(missing) { throw SolanaRPCError.missingResult("incomplete mint batch") }
                return try await data.snapshot(addresses, minSlot: minSlot)
            }
        }
        let data = try corpus()
        let packet = try XCTUnwrap(data.cases.first)
        let mint = try XCTUnwrap(packet.routes.first?.inputMint)
        let review = try await PreviewWire.review(packet.wire.base64EncodedString(),
                                                 reader: TruncatedRead(data: data, missing: mint))
        let route = try XCTUnwrap(review.routes.first)
        XCTAssertNotNil(review.lookupWarning)
        XCTAssertNil(route.input.mint)
        XCTAssertNil(route.input.decimals)
        XCTAssertNil(route.output.decimals)
        XCTAssertEqual(route.inputAmount, 189_840_322_029)
        XCTAssertEqual(route.outputAmount, 8_262_013)
        XCTAssertNil(review.preview.summary)
    }

    func testSeparateBurnAndTransfersStayVisible() async throws {
        let data = try corpus()
        let exact = try await PreviewWire.review(data.cases[9].wire.base64EncodedString(), reader: data)
        let route = try XCTUnwrap(exact.routes.first)
        XCTAssertEqual(route.mode, .exactOut)
        XCTAssertEqual(route.estimatedThreshold, 1_031_401)
        XCTAssertTrue(exact.otherActions.contains { $0.contains("Burn") && $0.contains("0.96812313 RENDER") }, "\(exact.otherActions)")
        let shared = try await PreviewWire.review(data.cases[14].wire.base64EncodedString(), reader: data)
        XCTAssertEqual(shared.priorityFee, 1292)
        XCTAssertTrue(shared.otherActions.contains { $0.contains("0.254109 USDC") }, "\(shared.otherActions)")
        XCTAssertTrue(shared.otherActions.contains { $0.contains("0.00001 SOL") }, "\(shared.otherActions)")
    }

    func testExactScalingAndUntrustedMetadata() async throws {
        XCTAssertEqual(SwapAssetDisplay.scale(UInt64.max, places: 19), "1.8446744073709551615")
        XCTAssertEqual(SwapAssetDisplay.scale(0, places: 9), "0")
        XCTAssertEqual(SwapAssetDisplay.scale(1, places: 9), "0.000000001")
        let data = try corpus()
        let result = try await PreviewWire.review(data.cases[14].wire.base64EncodedString())
        let route = try XCTUnwrap(result.routes.first)
        let raw = SwapAssetDisplay(route.output, history: [:])
        XCTAssertNil(raw.decimals)
        XCTAssertTrue(raw.amount(route.outputAmount).contains("base units"))
        var wrong = route.input
        wrong.decimals = 9
        let conflict = SwapAssetDisplay(wrong, history: [:])
        XCTAssertTrue(conflict.conflict)
        XCTAssertNil(conflict.decimals)
        XCTAssertFalse(conflict.amount(100).contains("USDC"))
        wrong = route.input
        wrong.tokenProgram = "TokenzQdBNbLqP5VEhdkAS6EPFLC1PHnBqCXEpPxuEb"
        XCTAssertTrue(SwapAssetDisplay(wrong, history: [:]).conflict)
        wrong = route.input
        wrong.mint = "EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1w"
        XCTAssertFalse(SwapAssetDisplay(wrong, history: [:]).amount(100).contains("USDC"))
    }

    func testOfflineIdentitiesRespectMissingAndConflictingRouteAccounts() async throws {
        try await checkMainnetRoutes(corpus(), listings: .offline)
    }

    func testLiveTokenListingsAcrossMainnetCorpus() async throws {
        try XCTSkipUnless(ProcessInfo.processInfo.environment["RUN_MAINNET_READS"] == "1")
        let data = try corpus()
        let mints = Set(data.cases.flatMap { $0.routes.flatMap { [$0.inputMint, $0.outputMint] } })
        let listings = await JupiterTokens(directory: nil).lookup(mints, online: true)
        XCTAssertEqual(mints.count, 50)
        XCTAssertTrue(Set(listings.entries.keys).isSubset(of: mints))
        XCTAssertTrue(JupiterToken.known.keys.allSatisfy { listings[$0] != nil })
        print("Mainnet API returned \(listings.entries.count)/\(mints.count) listings")
        try await checkMainnetRoutes(data, listings: listings)
    }

    private func checkMainnetRoutes(_ data: Corpus, listings: ReviewTokens) async throws {
        let client = SolanaClearSigningClient(idlSource: try BundledSrf39IdlSource.solanaCorePrograms())
        var total = 0
        var unresolved = 0
        var conflicts = 0
        for packet in data.cases {
            let review: ReviewResult
            if let history = packet.historical {
                let parsed = try TransactionParser.parse(history)
                let preview = try await client.preview(parsed.instructions.map(\.input))
                review = ReviewResult(preview: preview, signature: packet.signature, epoch: nil, mintSlot: nil,
                                      routes: preview.jupiterRoutes(), effects: BalanceEffects(transaction: history))
            } else {
                review = try await PreviewWire.review(packet.wire.base64EncodedString(), reader: data)
            }
            XCTAssertEqual(review.routes.count, packet.routes.count, packet.signature)
            for (route, expected) in zip(review.routes, packet.routes) {
                total += 1
                for (asset, mint) in [(route.input, expected.inputMint), (route.output, expected.outputMint)] {
                    let display = SwapAssetDisplay(asset, history: review.historicalTokens, tokens: listings)
                    if asset == route.input, expected.unresolvedInputMint == true {
                        // This source account closed. Do not recover its mint
                        // from the historical oracle or from a token listing.
                        unresolved += 1
                        XCTAssertNil(display.mint)
                        XCTAssertNil(display.token)
                        XCTAssertNil(display.decimals)
                        XCTAssertFalse(review.requestedMints.contains(mint))
                        continue
                    }
                    XCTAssertTrue(review.requestedMints.contains(mint), packet.signature)
                    XCTAssertEqual(display.mint, mint, packet.signature)
                    if let row = review.historicalTokens[asset.account], row.mint != mint {
                        // One leg declares USDC but selects a WSOL account.
                        conflicts += 1
                        XCTAssertTrue(display.conflict)
                        XCTAssertNil(display.token)
                        XCTAssertNil(display.decimals)
                        XCTAssertFalse(display.amount(1).contains("USDC"))
                        continue
                    }
                    XCTAssertFalse(display.conflict, packet.signature)
                    XCTAssertEqual(display.token?.mint, listings[mint]?.mint, packet.signature)
                    if display.token?.canLabelAmount == false {
                        XCTAssertTrue(display.amount(1).contains(try XCTUnwrap(display.token).shortMint))
                    }
                }
            }
        }
        XCTAssertEqual(total, 102)
        XCTAssertEqual(unresolved, 1)
        XCTAssertEqual(conflicts, 1)
    }

    func testLiveUnsignedSwapWithoutSendingTransaction() async throws {
        try XCTSkipUnless(ProcessInfo.processInfo.environment["RUN_MAINNET_READS"] == "1")
        let endpoint = try XCTUnwrap(URL(string: "https://api.mainnet-beta.solana.com"))
        let rpc = SolanaRPCClient(endpoint: endpoint)
        let result = try await PreviewWire.review(PreviewWire.sample(), reader: rpc)
        let route = try XCTUnwrap(result.routes.first)
        XCTAssertEqual(route.outputAmount, 8_262_013)
        XCTAssertEqual(result.lookupCount, 2)
        XCTAssertNotNil(result.snapshotSlot)
        XCTAssertNil(result.lookupWarning)
    }

    // Captured endpoint rows from getTransaction and simulateTransaction.
    // The test uses public packets and the same ALT order as the live view.
    private func captures() throws -> [String: RPCSimulation] {
        let url = try XCTUnwrap(Bundle(for: Self.self).url(forResource: "jupiter-effects", withExtension: "json"))
        return try JSONDecoder().decode([String: RPCSimulation].self, from: Data(contentsOf: url))
    }

    func testQuoteSimulationAndFinalizedResultsRemainSeparate() async throws {
        let db = try corpus()
        let examples = try captures()
        let review = try await PreviewWire.review(db.cases[0].wire.base64EncodedString(), reader: db)
        let route = try XCTUnwrap(review.routes.first)
        let packet = try XCTUnwrap(review.simulation)
        XCTAssertEqual(packet.unsigned, try PreviewWire.bytes(PreviewWire.sample()))
        let simulated = try XCTUnwrap(packet.effects(try XCTUnwrap(examples["simulation0"])))
        let executed = try XCTUnwrap(packet.effects(try XCTUnwrap(examples["history0"])))
        XCTAssertEqual(route.outputAmount, 8_262_013)
        XCTAssertEqual(executed.delta(route.input), "−189840.322029 TwEp1d…Epump")
        XCTAssertEqual(executed.delta(route.output), "+8.261827 USDC")
        XCTAssertEqual(simulated.delta(route.output), "+8.006414 USDC")
        XCTAssertEqual(simulated.fee, 19_000)
        XCTAssertNotEqual(simulated.slot, executed.slot)
    }

    func testBurnAndNewAccountChangeTheNetResult() async throws {
        let db = try corpus()
        let examples = try captures()
        let burn = try await PreviewWire.review(db.cases[9].wire.base64EncodedString(), reader: db)
        let route = try XCTUnwrap(burn.routes.first)
        let packet = try XCTUnwrap(burn.simulation)
        for label in ["simulation9", "history9"] {
            let result = try XCTUnwrap(packet.effects(try XCTUnwrap(examples[label])))
            XCTAssertEqual(result.delta(route.output), "0 RENDER")
        }
        let shared = try await PreviewWire.review(db.cases[14].wire.base64EncodedString(), reader: db)
        let target = try XCTUnwrap(shared.routes.first?.output)
        let v1 = try XCTUnwrap(shared.simulation)
        let actual = try XCTUnwrap(v1.effects(try XCTUnwrap(examples["history14"])))
        XCTAssertEqual(actual.delta(target), "+1158154.202268 DcobMY…U5ZYu")
        let failed = try XCTUnwrap(v1.effects(try XCTUnwrap(examples["simulation14"])))
        XCTAssertTrue(failed.failed)
        XCTAssertNil(failed.delta(target))
        XCTAssertNil(failed.payerChange)
    }

    func testInconsistentSimulationCannotShowAChange() async throws {
        let db = try corpus()
        let review = try await PreviewWire.review(db.cases[0].wire.base64EncodedString(), reader: db)
        let packet = try XCTUnwrap(review.simulation)
        let record = try XCTUnwrap(captures()["simulation0"])
        var meta = record.value
        meta.preBalances = []
        XCTAssertNil(packet.effects(.init(context: record.context, value: meta)))
        meta = record.value
        meta.postTokenBalances = []
        let delta = try XCTUnwrap(packet.effects(.init(context: record.context, value: meta)))
        XCTAssertNil(delta.delta(try XCTUnwrap(review.routes.first?.input)))
        meta = record.value
        meta.postTokenBalances = (meta.postTokenBalances ?? []) + (meta.postTokenBalances ?? [])
        XCTAssertNil(packet.effects(.init(context: record.context, value: meta)))
        let wrong = try XCTUnwrap(captures()["history9"])
        XCTAssertNil(packet.effects(wrong))
        XCTAssertThrowsError(try JSONDecoder().decode(RPCTransactionMeta.self, from: Data("{}".utf8)))
    }

    func testLivePublicSimulationOnly() async throws {
        try XCTSkipUnless(ProcessInfo.processInfo.environment["RUN_MAINNET_SIMULATION"] == "1")
        let endpoint = try XCTUnwrap(URL(string: "https://api.mainnet-beta.solana.com"))
        let rpc = SolanaRPCClient(endpoint: endpoint)
        let review = try await PreviewWire.review(PreviewWire.sample(), reader: rpc)
        let packet = try XCTUnwrap(review.simulation)
        let result = try await rpc.simulate(packet, minSlot: review.snapshotSlot ?? 0)
        let effects = try XCTUnwrap(packet.effects(result))
        let route = try XCTUnwrap(review.routes.first)
        if effects.failed {
            XCTAssertNil(effects.delta(route.input))
            XCTAssertNil(effects.delta(route.output))
        } else {
            XCTAssertEqual(effects.delta(route.input), "−189840.322029 TwEp1d…Epump")
            XCTAssertTrue(effects.delta(route.output)?.hasSuffix(" USDC") == true)
        }
    }
}
