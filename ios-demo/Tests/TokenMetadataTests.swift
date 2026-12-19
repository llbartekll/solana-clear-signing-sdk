import Foundation
import SolanaClearsign
import XCTest
@testable import ClearsignDemo

final class TokenMetadataTests: XCTestCase {
    private let pepe = "B5WTLaRwaUQpKk7ir1wniNB6m5o8GgMrimhKMYan2R6B"
    private let usdc = "EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v"
    private let meme = "TwEp1d7VrdUwxSMpodNg8PtFEm96ybxehiTd4kEpump"
    private let icon = "https://static.datapi.jup.ag/token-icons/" +
        "ca393c005a0076751e90ca7f060647ceaf46e00cd884146a9c8a6daa953ed15e.webp"

    private actor Server {
        var requests: [URL] = []
        let reply: Data
        init(_ text: String) { reply = Data(text.utf8) }
        func fetch(_ url: URL, _ limit: Int) async throws -> Data {
            requests.append(url)
            try await Task.sleep(nanoseconds: 5_000_000)
            return reply
        }
    }

    private func directory() throws -> URL {
        let path = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: path, withIntermediateDirectories: true)
        addTeardownBlock { try? FileManager.default.removeItem(at: path) }
        return path
    }

    private func row(_ id: String, _ symbol: String, verified: Bool = true) -> String {
        """
        {"id":"\(id)","symbol":"\(symbol)","name":"Example","decimals":6,
         "tokenProgram":"\(JupiterToken.original)","icon":"\(icon)","isVerified":\(verified)}
        """
    }

    private func listing(_ symbol: String = "Sample", name: String = "A token", id: String? = nil,
                         decimals: UInt8 = 6, program: String = JupiterToken.original,
                         verified: Bool? = true, flagged: Bool = false) -> JupiterToken {
        JupiterToken(id: id ?? pepe, symbol: symbol, name: name, decimals: decimals,
                     tokenProgram: program, icon: icon, isVerified: verified, audit: .init(isSus: flagged))
    }

    func testOfflineAndConcurrentBatchesOnlyQueryRequestedMints() async throws {
        let server = Server("[\(row(pepe, "Pepe")),\(row(usdc, "USDC")),\(row(meme, "Other"))]")
        let store = JupiterTokens(directory: nil, spacing: 0, fetch: { try await server.fetch($0, $1) })
        let keys: Set = [pepe, usdc, "bad,query", "https://example.com"]
        let offline = await store.lookup(keys, online: false)
        XCTAssertTrue(offline.entries.isEmpty)
        let before = await server.requests
        XCTAssertTrue(before.isEmpty)
        async let left = store.lookup(keys, online: true)
        async let right = store.lookup(keys, online: true)
        let (first, second) = await (left, right)
        XCTAssertEqual(first.entries.count, 2)
        XCTAssertEqual(second[usdc]?.metadata.symbol, "USDC")
        XCTAssertTrue(first[pepe]?.onlineIcon == true)
        let local = await store.lookup([pepe, meme], online: false)
        XCTAssertFalse(try XCTUnwrap(local[pepe]).onlineIcon)
        XCTAssertNil(local[meme])
        let requests = await server.requests
        XCTAssertEqual(requests.map(\.absoluteString), [
            "https://api.jup.ag/tokens/v2/search?query=\(pepe),\(usdc)"
        ])
    }

    func testPersistentCacheExpiresAndRefreshCanRevokeVerification() async throws {
        let path = try directory()
        let start = Date(timeIntervalSince1970: 1_798_000_000)
        let initial = Server("[\(row(pepe, "Pepe"))]")
        let first = JupiterTokens(directory: path, spacing: 0, now: { start },
                                  fetch: { try await initial.fetch($0, $1) })
        _ = await first.lookup([pepe, meme], online: true)
        let fresh = Server("[\(row(pepe, "Pepe", verified: false)),\(row(meme, "Test"))]")
        func reopen(_ age: TimeInterval) -> JupiterTokens {
            JupiterTokens(directory: path, spacing: 0, now: { start.addingTimeInterval(age) },
                          fetch: { try await fresh.fetch($0, $1) })
        }
        let cached = await reopen(299).lookup([pepe, meme], online: true)
        XCTAssertTrue(cached[pepe]?.metadata.isVerified == true)
        XCTAssertNil(cached[meme])
        let retry = await reopen(300).lookup([pepe, meme], online: true)
        XCTAssertNotNil(retry[meme])
        XCTAssertTrue(retry[pepe]?.metadata.isVerified == true)
        let offline = await reopen(3_600).lookup([pepe], online: false)
        XCTAssertNil(offline[pepe])
        let revoked = await reopen(3_600).lookup([pepe], online: true)
        XCTAssertEqual(revoked[pepe]?.metadata.isVerified, false)
        let forSDK = await revoked.tokenMetadata(for: pepe)
        XCTAssertNil(forSDK)
        let requests = await fresh.requests
        XCTAssertEqual(requests.map(\.query), ["query=\(meme)", "query=\(pepe)"])
    }

    func testMalformedResponsesDoNotPoisonOtherRowsOrCacheNetworkFailures() async throws {
        let broken = Server("service unavailable")
        let path = try directory()
        let failing = JupiterTokens(directory: path, spacing: 0, fetch: { try await broken.fetch($0, $1) })
        for _ in 0..<2 {
            let empty = await failing.lookup([pepe], online: true)
            XCTAssertNil(empty[pepe], "A replay snapshot must not revive a live badge")
        }
        let requests = await broken.requests
        XCTAssertEqual(requests.count, 2)
        let rows = Server("""
        [null,{"decimals":-1},\(row(pepe, "Pepe")),\(row(pepe, "Fake")),
         \(row(meme, "USDC")),\(row(usdc, "USDC"))]
        """)
        let store = JupiterTokens(directory: path, spacing: 0, fetch: { try await rows.fetch($0, $1) })
        let result = await store.lookup([pepe, meme, usdc], online: true)
        XCTAssertEqual(Set(result.entries.keys), [usdc])
    }

    func testTickerImpersonationAndUnsafeText() throws {
        for symbol in ["USDC", "usdt", "sOl", "WSOL", "RENDER", "USDС", "Pay\nApprove", "✅", "A\u{202e}B"] {
            XCTAssertNil(listing(symbol).display(), symbol)
        }
        XCTAssertNil(listing("USDC", id: usdc, decimals: 9).display())
        XCTAssertNil(listing("USDC", id: usdc, program: JupiterToken.extensions).display())
        XCTAssertNil(listing("Other", id: usdc).display())
        XCTAssertNil(listing(id: "non-address").display())
        XCTAssertNil(listing(decimals: 20).display())
        XCTAssertNil(listing(program: pepe).display())
        XCTAssertNil(try XCTUnwrap(listing(name: "Approve\u{202e} 1000").display()).metadata.name)
        let wsol = listing("SOL", id: "So11111111111111111111111111111111111111112", decimals: 9)
        XCTAssertEqual(wsol.display()?.metadata.symbol, "WSOL")
    }

    func testBadgesCannotOverrideWarningsScaleOrProgram() async throws {
        let real = try XCTUnwrap(listing("Pepe").display())
        let tokens = ReviewTokens([real])
        var asset = JupiterAsset(account: meme, mint: pepe, source: .instruction,
                                 decimals: nil, tokenProgram: JupiterToken.original, owner: nil, warnings: [])
        let raw = SwapAssetDisplay(asset, history: [:], tokens: tokens)
        XCTAssertEqual(raw.amount(125), "125 base units · Pepe")
        XCTAssertFalse(raw.verifiedAccount)
        asset.decimals = 6
        XCTAssertEqual(SwapAssetDisplay(asset, history: [:], tokens: tokens).amount(125), "0.000125 Pepe")
        asset.decimals = 8
        let mismatch = SwapAssetDisplay(asset, history: [:], tokens: tokens)
        XCTAssertTrue(mismatch.conflict)
        XCTAssertNil(mismatch.token)
        XCTAssertNil(mismatch.decimals)
        XCTAssertFalse(mismatch.amount(125).contains("Pepe"))
        asset.decimals = 6
        asset.tokenProgram = JupiterToken.extensions
        XCTAssertTrue(SwapAssetDisplay(asset, history: [:], tokens: tokens).conflict)
        asset.tokenProgram = JupiterToken.original
        for item in [listing(verified: nil), listing(verified: false), listing(flagged: true)] {
            let entry = try XCTUnwrap(item.display())
            XCTAssertFalse(entry.canLabelAmount)
            let registry = ReviewTokens([entry])
            let callback = await registry.tokenMetadata(for: entry.mint)
            XCTAssertNil(callback)
            let display = SwapAssetDisplay(asset, history: [:], tokens: registry)
            XCTAssertTrue(display.amount(123).contains(entry.shortMint))
            if entry.flagged {
                XCTAssertNil(entry.metadata.iconURL)
                XCTAssertFalse(display.amount(123).contains("Sample"))
                XCTAssertEqual(entry.metadata.isVerified, false)
            }
        }
    }

    func testEmptyFlaggedListingAndDescriptiveTickerNeverBecomeUnits() async throws {
        for symbol in ["", "USDС", "USDC"] {
            let item = try XCTUnwrap(listing(symbol, flagged: true).display())
            XCTAssertTrue(item.flagged)
            XCTAssertNil(item.unit)
            XCTAssertNil(item.metadata.iconURL)
            XCTAssertNil(item.metadata.name)
            XCTAssertFalse(item.canLabelAmount)
        }
        let title = try XCTUnwrap(listing("Wen 1/1", name: "one of one ").display())
        XCTAssertEqual(title.metadata.name, "one of one")
        XCTAssertNil(title.unit)
        let metadata = await ReviewTokens([title]).tokenMetadata(for: title.mint)
        XCTAssertNil(metadata)
        XCTAssertNil(listing("USDC 1/1").display())
    }

    func testIconSourceAndOfflineRules() async throws {
        let server = Server("not an image")
        let store = JupiterTokens(directory: nil, spacing: 0, fetch: { try await server.fetch($0, $1) })
        for unsafe in [icon + "?tracking=1", icon.replacingOccurrences(of: "https:", with: "http:"),
                       icon.replacingOccurrences(of: "jup.ag", with: "jup.ag.example.org"),
                       "file:///tmp/icon.webp", icon.replacingOccurrences(of: "ca393", with: "../ca")] {
            XCTAssertNil(JupiterToken.iconURL(unsafe))
            if let url = URL(string: unsafe) {
                let image = await store.icon(url, online: true)
                XCTAssertNil(image)
            }
        }
        let url = try XCTUnwrap(JupiterToken.iconURL(icon))
        let offline = await store.icon(url, online: false)
        XCTAssertNil(offline)
        let invalid = await store.icon(url, online: true)
        XCTAssertNil(invalid)
        let requests = await server.requests
        XCTAssertEqual(requests, [url])
    }

    func testEveryBundledTokenHasAnOfflineThumbnail() async throws {
        let registry = ReviewTokens.offline
        XCTAssertEqual(registry.entries.count, 8)
        let store = JupiterTokens(directory: nil, fetch: { _, _ in
            XCTFail("An example loaded an external asset")
            throw URLError(.notConnectedToInternet)
        })
        for item in registry.entries.values {
            guard case .snapshot = item.source else { return XCTFail(item.mint) }
            let url = try XCTUnwrap(item.metadata.iconURL)
            let thumbnail = await store.icon(url, online: false)
            let image = try XCTUnwrap(thumbnail, item.mint)
            XCTAssertLessThanOrEqual(max(image.width, image.height), 144)
        }
    }

    func testCheckedSPLTransferOnlySharesMintAndPreservesCanonicalBytes() async throws {
        let client = SolanaClearSigningClient(idlSource: try BundledSrf39IdlSource.solanaCorePrograms())
        let owner = "7ktZK7a28phex41kcsct6YBHQt38MMezsoecq1UuiKFh"
        let instruction = SolanaInstructionInput(
            programId: JupiterToken.original,
            instructionData: Data([12, 64, 66, 15, 0, 0, 0, 0, 0, 6]),
            accounts: [
                .init(pubkey: meme, isSigner: false, isWritable: true),
                .init(pubkey: usdc, isSigner: false, isWritable: false),
                .init(pubkey: pepe, isSigner: false, isWritable: true),
                .init(pubkey: owner, isSigner: true, isWritable: false)
            ])
        let preview = try await client.preview([instruction])
        var review = ReviewResult(preview: preview, signature: nil, epoch: nil, mintSlot: nil)
        XCTAssertEqual(review.requestedMints, [usdc])
        let server = Server("[\(row(usdc, "USDC"))]")
        let store = JupiterTokens(directory: nil, spacing: 0, fetch: { try await server.fetch($0, $1) })
        try await review.enrichTokens(online: false, store: store)
        XCTAssertTrue(review.tokens.entries.isEmpty)
        let offline = await server.requests
        XCTAssertTrue(offline.isEmpty)
        try await review.enrichTokens(online: true, store: store)
        let requests = await server.requests
        XCTAssertEqual(requests.map(\.query), ["query=\(usdc)"])
        XCTAssertEqual(review.preview.inputs, preview.inputs)
        guard case let .rendered(raw) = preview.instructions[0],
              case let .rendered(step) = review.preview.instructions[0] else { return XCTFail("No transfer") }
        XCTAssertEqual(step.canonical, raw.canonical)
        let display = InstructionPreview(rendered: step)
        let amount = try XCTUnwrap(display.fields.first { $0.isAmount })
        XCTAssertEqual(display.unit(for: amount), "USDC")
        XCTAssertTrue(step.presentation.annotations.contains { annotation in
            if case let .tokenAmount(symbol, _, address, applies) = annotation.kind {
                return symbol == "USDC" && address == usdc && applies
            }
            return false
        })
        XCTAssertFalse(step.diagnostics.contains { $0.code == "token_metadata_not_found" })
    }

    func testResolvedCheckedTransferKeepsMintEvidenceWhenAddingLabels() async throws {
        struct Read: SnapshotReader {
            let mint: String
            let decimals: UInt8
            func snapshot(_ addresses: Set<String>, minSlot: UInt64) async throws -> AccountSnapshot {
                XCTAssertEqual(addresses, [mint])
                var bytes = Data(repeating: 0, count: 82)
                bytes[44] = decimals
                bytes[45] = 1
                return AccountSnapshot(slot: 42, accounts: [
                    mint: SolanaAccountData(owner: JupiterToken.original, data: bytes)
                ])
            }
        }
        let example = try XCTUnwrap(try LegacyMessageExample.load().first { $0.family == "token" && $0.index == 1 })
        let mint = try XCTUnwrap(try example.inputs().last?.accounts[1].pubkey)
        let wire = (Data([1]) + Data(repeating: 0, count: 64) + example.message).base64EncodedString()
        let server = Server("[\(row(mint, "DEMO"))]")
        let store = JupiterTokens(directory: nil, spacing: 0, fetch: { try await server.fetch($0, $1) })
        for decimals: UInt8 in [6, 9] {
            var review = try await PreviewWire.review(wire, reader: Read(mint: mint, decimals: decimals))
            XCTAssertEqual(review.snapshotSlot, 42)
            try await review.enrichTokens(online: true, store: store)
            guard case let .rendered(record) = review.preview.instructions.last else { return XCTFail("No transfer") }
            let display = InstructionPreview(rendered: record)
            let amount = try XCTUnwrap(display.fields.first { $0.isAmount })
            XCTAssertEqual(record.diagnostics.contains { $0.code == "invalid_mint" }, decimals != 6)
            XCTAssertEqual(amount.isRaw, decimals != 6)
            XCTAssertEqual(display.unit(for: amount), decimals == 6 ? "DEMO" : nil)
            XCTAssertEqual(record.accepts(try XCTUnwrap(review.tokens[mint])), decimals == 6)
        }
    }

    func testLiveJupiterMetadataAndIconSurviveOfflineRestart() async throws {
        try XCTSkipUnless(ProcessInfo.processInfo.environment["RUN_MAINNET_READS"] == "1")
        let path = try directory()
        let live = JupiterTokens(directory: path)
        let keys: Set = [pepe, usdc, meme]
        let result = await live.lookup(keys, online: true)
        XCTAssertEqual(Set(result.entries.keys), keys)
        XCTAssertEqual(result[usdc]?.metadata.isVerified, true)
        XCTAssertEqual(result[usdc]?.metadata.symbol, "USDC")
        XCTAssertEqual(result[pepe]?.metadata.symbol, "Pepe")
        XCTAssertEqual(result[meme]?.metadata.name, "The Meme Virus")
        let url = try XCTUnwrap(result[meme]?.metadata.iconURL)
        let image = await live.icon(url, online: true)
        XCTAssertNotNil(image)
        let reopened = JupiterTokens(directory: path, fetch: { _, _ in
            XCTFail("Cold start should use the existing disk cache")
            throw URLError(.notConnectedToInternet)
        })
        let cached = await reopened.lookup(keys, online: false)
        XCTAssertEqual(cached[meme]?.metadata, result[meme]?.metadata)
        let local = await reopened.icon(url, online: false)
        XCTAssertEqual(try XCTUnwrap(local).width, image?.width)
    }
}
