import SwiftUI
import SolanaClearsign

struct InstructionTokens: View {
    let instruction: SolanaRenderedInstruction
    let tokens: ReviewTokens

    var body: some View {
        ForEach(instruction.reviewMints.sorted(), id: \.self) { mint in
            if let token = tokens[mint], instruction.accepts(token) {
                TokenIdentityView(token: token)
            }
        }
    }
}

/// The label identifies the mint. A badge never describes a transaction,
/// authority or destination. Keep the address visible even for verified assets.
struct TokenIdentityView: View {
    let token: ReviewToken
    @State private var icon: CGImage?
    @Environment(\.colorScheme) private var colorScheme

    private var statusColor: Color {
        if token.source == .demo { return .secondary }
        if token.flagged { return colorScheme == .dark ? .red : Color(red: 0.72, green: 0.11, blue: 0.12) }
        guard token.metadata.isVerified == true else { return .reviewCaution }
        return colorScheme == .dark ? Color(red: 0.38, green: 0.76, blue: 1)
            : Color(red: 0.03, green: 0.31, blue: 0.65)
    }

    private var title: String {
        if token.flagged { return "Suspicious token" }
        let symbol = token.metadata.symbol
        guard let name = token.metadata.name, name != symbol else { return symbol }
        return "\(name) · \(symbol)"
    }

    private var status: String {
        if token.source == .demo { return "Demo token" }
        if token.flagged { return "Flagged by Jupiter" }
        guard let verified = token.metadata.isVerified else { return "No Jupiter verification" }
        guard verified else { return "Not verified by Jupiter" }
        if case let .snapshot(date) = token.source { return "Jupiter verified · \(date)" }
        return "Jupiter verified"
    }

    var body: some View {
        let demo = token.source == .demo
        let positive = token.metadata.isVerified == true && !demo
        HStack(spacing: 12) {
            ZStack {
                Circle().fill(Color(uiColor: .tertiarySystemFill))
                if let icon {
                    Image(decorative: icon, scale: 1).resizable().scaledToFit()
                } else if demo || token.flagged {
                    Image(systemName: demo ? "testtube.2" : "exclamationmark.triangle")
                        .foregroundStyle(.secondary)
                } else {
                    Text(token.metadata.symbol.prefix(2).uppercased())
                        .font(.subheadline.bold()).foregroundStyle(.secondary)
                }
            }
            .frame(width: 44, height: 44).clipShape(Circle()).accessibilityHidden(true)
            .task(id: token.metadata.iconURL) {
                icon = nil
                guard let url = token.metadata.iconURL,
                      let image = await JupiterTokens.shared.icon(url, online: token.onlineIcon),
                      !Task.isCancelled else { return }
                icon = image
            }

            VStack(alignment: .leading, spacing: 4) {
                ViewThatFits(in: .horizontal) {
                    HStack(spacing: 8) {
                        identity
                    }.fixedSize(horizontal: true, vertical: false)
                    VStack(alignment: .leading, spacing: 3) { identity }
                }
                Label(status, systemImage: demo ? "info.circle" :
                      positive ? "checkmark.seal.fill" : "exclamationmark.triangle.fill")
                    .font(.caption.weight(.medium))
                    .foregroundStyle(statusColor)
                    .accessibilityIdentifier("tokenStatus")
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    @ViewBuilder private var identity: some View {
        Text(title).font(.subheadline.weight(.semibold))
            .fixedSize(horizontal: false, vertical: true)
            .accessibilityIdentifier("tokenName")
        Text(token.shortMint).font(.caption.monospaced()).foregroundStyle(Color.primary.opacity(0.68))
            .accessibilityLabel("Mint \(token.mint)")
    }
}
