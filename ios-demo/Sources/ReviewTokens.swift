import Foundation
import SolanaClearsign

/// Identity is always keyed by the full mainnet mint, never the ticker.
struct ReviewToken: Sendable {
    enum Source: Equatable, Sendable {
        case jupiter
        case snapshot(String)
        case demo
    }

    let mint: String
    let metadata: SolanaTokenMetadata
    let source: Source
    var flagged = false
    var onlineIcon = false

    /// Descriptive tickers such as "Wen 1/1" are only safe in the title.
    var unit: String? {
        !flagged && SolanaSymbolPolicy.isAcceptable(metadata.symbol) ? metadata.symbol : nil
    }

    var canLabelAmount: Bool {
        unit != nil && (source == .demo || metadata.isVerified == true)
    }

    func matches(decimals: UInt8?, program: String?) -> Bool {
        (decimals == nil || metadata.decimals == decimals)
            && (program == nil || metadata.tokenProgram == program)
    }

    var shortMint: String { String(mint.prefix(6)) + "…" + mint.suffix(5) }
}

/// Immutable metadata for one review. An unverified listing cannot supply
/// a scale or a ticker to the SDK. No network calls from SDK callbacks.
final class ReviewTokens: SolanaPresentationMetadataProvider, Sendable {
    let entries: [String: ReviewToken]

    init(_ tokens: [ReviewToken] = []) {
        entries = Dictionary(tokens.map { ($0.mint, $0) }, uniquingKeysWith: { first, _ in first })
    }

    subscript(mint: String?) -> ReviewToken? { mint.flatMap { entries[$0] } }

    func tokenMetadata(for mint: String) async -> SolanaTokenMetadata? {
        guard let token = entries[mint], token.canLabelAmount else { return nil }
        return token.metadata
    }

    func addressLabel(for address: String) async -> SolanaAddressLabel? { nil }

    static let offline: ReviewTokens = {
        struct Snapshot: Decodable {
            let capturedAt: String
            let tokens: [JupiterToken]
        }
        guard let url = Bundle.main.url(forResource: "tokens", withExtension: "json", subdirectory: "TokenExamples"),
              let data = try? Data(contentsOf: url),
              let snapshot = try? JSONDecoder().decode(Snapshot.self, from: data) else { return ReviewTokens() }
        return ReviewTokens(snapshot.tokens.compactMap { $0.display(source: .snapshot(snapshot.capturedAt)) })
    }()

    static func demo(mint: String, decimals: UInt8) -> ReviewTokens {
        let metadata = SolanaTokenMetadata(symbol: "DEMO", name: "Example token", decimals: decimals,
                                           tokenProgram: JupiterToken.extensions)
        return ReviewTokens([ReviewToken(mint: mint, metadata: metadata, source: .demo)])
    }
}

struct JupiterToken: Codable, Sendable {
    static let original = "TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA"
    static let extensions = "TokenzQdBNbLqP5VEhdkAS6EPFLC1PHnBqCXEpPxuEb"
    static let known: [String: (symbol: String, decimals: UInt8)] = [
        "So11111111111111111111111111111111111111112": ("WSOL", 9),
        "EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v": ("USDC", 6),
        "Es9vMFrzaCERmJfrF4H2FYD4KCoNkY11McCe8BenwNYB": ("USDT", 6),
        "rndrizKT3MK1iimdxRdWabcF7Zg7AR5T4nud4EkHBof": ("RENDER", 8),
    ]
    struct Audit: Codable, Sendable { let isSus: Bool? }

    let id: String
    let symbol: String?
    let name: String?
    let decimals: UInt8
    let tokenProgram: String
    let icon: String?
    let isVerified: Bool?
    let audit: Audit?

    func display(source: ReviewToken.Source = .jupiter) -> ReviewToken? {
        guard InspectRequest.validAddress(id), decimals <= 19,
              tokenProgram == Self.original || tokenProgram == Self.extensions else { return nil }
        // Keep a warning even for listings with no ticker or unsafe branding.
        if audit?.isSus == true {
            let metadata = SolanaTokenMetadata(symbol: "", decimals: decimals,
                                               tokenProgram: tokenProgram, isVerified: false)
            return ReviewToken(mint: id, metadata: metadata, source: source, flagged: true)
        }
        guard let symbol, Self.safeTicker(symbol) else { return nil }
        // Keep wrapped SOL distinct from native SOL. Prevent an unrelated
        // mint claiming the symbol of a pinned asset, even with a badge.
        let pinned = Self.known[id]
        if let pinned {
            guard tokenProgram == Self.original, pinned.decimals == decimals,
                  symbol == pinned.symbol || (pinned.symbol == "WSOL" && symbol == "SOL") else { return nil }
        } else if symbol.uppercased() == "SOL" ||
                    Self.known.values.contains(where: { $0.symbol == symbol.uppercased() }) {
            return nil
        }
        let metadata = SolanaTokenMetadata(
            symbol: pinned?.symbol ?? symbol, name: name.flatMap(Self.safeName),
            decimals: decimals, tokenProgram: tokenProgram,
            iconURL: icon.flatMap(Self.iconURL), isVerified: isVerified
        )
        return ReviewToken(mint: id, metadata: metadata, source: source)
    }

    private static func safeTicker(_ text: String) -> Bool {
        guard text.utf8.count <= 16 else { return false }
        if SolanaSymbolPolicy.isAcceptable(text) { return true }
        let parts = text.split(whereSeparator: { $0 == " " || $0 == "/" })
        return parts.count > 1 && text == text.trimmingCharacters(in: .whitespaces)
            && parts.allSatisfy { part in
                SolanaSymbolPolicy.isAcceptable(String(part)) && part.uppercased() != "SOL"
                    && !Self.known.values.contains { $0.symbol == part.uppercased() }
            }
    }

    private static func safeName(_ text: String) -> String? {
        // Names are decorative. Drop controls, invisible text, emoji badges
        // and look-alike alphabets without losing a usable mint or symbol.
        guard (1...64).contains(text.utf8.count),
              text.utf8.allSatisfy({ (32...126).contains($0) }) else { return nil }
        let trimmed = text.trimmingCharacters(in: .whitespaces)
        return trimmed.isEmpty ? nil : trimmed
    }

    static func iconURL(_ text: String) -> URL? {
        // Most token icons are mirrored on a content-addressed CDN. Never
        // contact arbitrary hosts supplied by a mint creator.
        let base = "https://static.datapi.jup.ag/token-icons/"
        guard text.utf8.count == base.utf8.count + 69, text.hasPrefix(base), text.hasSuffix(".webp"),
              text.dropFirst(base.count).dropLast(5).allSatisfy({ $0.isASCII && $0.isHexDigit })
        else { return nil }
        return URL(string: text)
    }
}

extension SolanaRenderedInstruction {
    private var isTokenInstruction: Bool {
        idl.programId == JupiterToken.original || idl.programId == JupiterToken.extensions
    }

    private var isAssociatedAccountInstruction: Bool {
        idl.programId == "ATokenGPvbdGVxr1b2hvZbsiqW5xWH25efTNsLJA8knL"
    }

    /// The bundled core IDLs also name the mint on non-amount actions, e.g.
    /// associated account creation. Arbitrary remaining accounts stay private.
    var reviewMints: Set<String> {
        var mints = tokenMints
        if isTokenInstruction || isAssociatedAccountInstruction {
            mints.formUnion(hints.accounts.filter { $0.name == "mint" }.compactMap(\.address))
        }
        return mints
    }

    /// The SDK's initial account plan intentionally excludes secondary
    /// token bindings. Include those reads and explicit checked mints when
    /// requesting a single RPC snapshot for a mainnet import.
    var tokenStateAddresses: Set<String> {
        guard isTokenInstruction || isAssociatedAccountInstruction else { return [] }
        var keys = reviewMints
        for read in presentation.bindingAccountReads + hints.linkedAccountReads { keys.insert(read.address) }
        return keys
    }

    func accepts(_ token: ReviewToken) -> Bool {
        let program = isTokenInstruction ? idl.programId
            : hints.accounts.first(where: { $0.name == "tokenProgram" })?.address
        guard reviewMints.contains(token.mint),
              token.matches(decimals: transfer?.decimals, program: program) else { return false }
        for amount in hints.amounts where amount.token?.mint == token.mint {
            if case let .argument(_, scale) = amount.decimals, !token.matches(decimals: scale, program: nil) {
                return false
            }
        }
        return !diagnostics.contains {
            $0.code == "invalid_mint" || $0.code.hasSuffix("_mismatch")
                || $0.code == "token_amount_scale_conflict" || $0.code == "token_decimals_out_of_range"
        }
    }

    func transferToken(in tokens: ReviewTokens) -> ReviewToken? {
        guard let token = tokens[transfer?.mint], accepts(token) else { return nil }
        return token
    }
}

final class ReviewAccounts: SolanaAccountDataProvider, Sendable {
    let accounts: [String: SolanaAccountData]
    init(_ accounts: [String: SolanaAccountData]) { self.accounts = accounts }
    func accountData(for address: String) async -> SolanaAccountData? { accounts[address] }
}

extension ReviewResult {
    var tokenStateAddresses: Set<String> {
        var addresses = Set<String>()
        for case let .rendered(step) in preview.instructions { addresses.formUnion(step.tokenStateAddresses) }
        return addresses
    }

    var requestedMints: Set<String> {
        var mints = preview.tokenMints
        for case let .rendered(step) in preview.instructions { mints.formUnion(step.reviewMints) }
        for route in routes {
            for asset in [route.input, route.output] {
                if let mint = asset.mint ?? historicalTokens[asset.account]?.mint { mints.insert(mint) }
            }
        }
        return mints
    }

    /// Only for mainnet imports and finalized history. Local previews can
    /// read the cache, but neither a preview link nor its icons start HTTP.
    mutating func enrichTokens(online: Bool, store: JupiterTokens = .shared) async throws {
        try Task.checkCancellation()
        let mints = requestedMints
        guard !mints.isEmpty else { return }
        tokens = await store.lookup(mints, online: online)
        try Task.checkCancellation()
        guard !tokens.entries.isEmpty else { return }
        let client = SolanaClearSigningClient(idlSource: try BundledSrf39IdlSource.solanaCorePrograms(),
                                              accountDataProvider: accounts, presentationProvider: tokens)
        preview = try await client.preview(preview.inputs)
    }
}
