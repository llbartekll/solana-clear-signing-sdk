import Foundation

extension BundledSrf39IdlSource {
    /// Programs covered by `solanaCorePrograms()`: System and Compute Budget.
    public static let solanaCoreProgramIds: [String] = [
        "11111111111111111111111111111111",
        "ComputeBudget111111111111111111111111111111",
    ]

    /// The System and Compute Budget IDLs shipped with the SDK.
    ///
    /// Both are the upstream `solana-program` documents byte for byte, display
    /// metadata included, pinned by digest in the bundled manifest. Nothing
    /// uses this source unless the host passes it to a client, usually behind
    /// its own sources in an `Srf39IdlSourceChain`.
    public static func solanaCorePrograms() throws -> BundledSrf39IdlSource {
        guard let manifestURL = Bundle.module.url(
            forResource: "srf39-manifest", withExtension: "json", subdirectory: "Srf39Core"
        ) else {
            throw CocoaError(.fileNoSuchFile)
        }
        return try BundledSrf39IdlSource(manifestURL: manifestURL)
    }
}

/// Asks several sources in order and returns the first document found.
///
/// A source that returns `nil` hands over to the next one. A source that
/// throws ends the lookup with that error: a failing source is never masked by
/// a later one that happens to know the program.
public final class Srf39IdlSourceChain: Srf39IdlSource {
    private let sources: [any Srf39IdlSource]

    public init(_ sources: [any Srf39IdlSource]) {
        self.sources = sources
    }

    public func idl(for programId: String) async throws -> ResolvedSrf39Idl? {
        for source in sources {
            if let document = try await source.idl(for: programId) {
                return document
            }
        }
        return nil
    }
}
