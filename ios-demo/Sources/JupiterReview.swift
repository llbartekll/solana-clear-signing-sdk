import SolanaClearsign
import SwiftUI

/// Mainnet identity is bound to the entire mint key. Other tokens keep a
/// visible identifier even when the amount can be scaled from on-chain data.
struct SwapAssetDisplay {
    let asset: JupiterAsset
    let mint: String?
    let owner: String?
    let decimals: UInt8?
    let label: String
    let token: ReviewToken?
    let conflict: Bool
    let verifiedAccount: Bool

    init(_ asset: JupiterAsset, history: [String: RPCTokenBalance], tokens: ReviewTokens = ReviewTokens()) {
        self.asset = asset
        let balance = history[asset.account]
        let key = asset.mint ?? balance?.mint
        mint = key
        owner = asset.owner ?? balance?.owner
        let known = key.flatMap { JupiterToken.known[$0] }
        let candidate = tokens[key]
        let scales = Set(history.values.filter { $0.mint == key }.map { $0.uiTokenAmount.decimals })
        let scale = asset.decimals ?? scales.first
        let mismatch = asset.source == .conflict || scales.count > 1
            || (asset.decimals != nil && !scales.isEmpty && scales.first != asset.decimals)
            || (balance?.programId != nil && asset.tokenProgram != nil && balance?.programId != asset.tokenProgram)
            || (asset.owner != nil && balance?.owner != nil && asset.owner != balance?.owner)
            || (balance != nil && balance?.mint != key)
            || (known != nil && scale != nil && known?.1 != scale)
            || (known != nil && (asset.tokenProgram ?? balance?.programId).map {
                $0 != "TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA"
            } == true)
        let consistent = candidate?.matches(decimals: scale, program: asset.tokenProgram ?? balance?.programId) ?? true
        conflict = mismatch || !consistent
        token = conflict ? nil : candidate
        verifiedAccount = !conflict && (asset.source == .tokenAccount || balance != nil)
        decimals = conflict ? nil : (scale ?? known?.1).flatMap { $0 <= 19 ? $0 : nil }
        if conflict { label = "Unverified" }
        else if let token, token.unit == nil { label = token.shortMint }
        else if let token, token.canLabelAmount { label = token.metadata.symbol }
        else if let known { label = known.0 }
        else if let token { label = "\(token.metadata.symbol) · \(token.shortMint)" }
        else if let key { label = "\(key.prefix(6))…\(key.suffix(5))" }
        else { label = "Unknown mint" }
    }

    func amount(_ raw: UInt64) -> String { format(raw, label: label) }

    /// The adjacent identity row already shows the mint and verification.
    func headline(_ raw: UInt64) -> String {
        guard let unit = token?.unit else { return amount(raw) }
        return format(raw, label: unit)
    }

    private func format(_ raw: UInt64, label: String) -> String {
        guard let decimals else { return "\(raw) base units · \(label)" }
        return "\(Self.scale(raw, places: Int(decimals))) \(label)"
    }

    static func scale(_ value: UInt64, places: Int) -> String {
        guard places > 0 else { return String(value) }
        let digits = String(value)
        let padded = String(repeating: "0", count: max(0, places + 1 - digits.count)) + digits
        var fraction = String(padded.suffix(places))
        while fraction.last == "0" { fraction.removeLast() }
        return String(padded.dropLast(places)) + (fraction.isEmpty ? "" : "." + fraction)
    }
}

extension ReviewResult {
    /// Keep separate movements and authority changes visible beside the quote.
    /// A wrap transfer can fund the swap, so these rows must not be added up.
    var otherActions: [String] {
        let assets = routes.flatMap { [$0.input, $0.output] }
        return preview.instructions.enumerated().compactMap { i, outcome in
            guard case let .rendered(step) = outcome else { return nil }
            let ix = preview.inputs[i]
            let name = step.hints.instructionName
            let system = ix.programId == "11111111111111111111111111111111"
            let token = ix.programId == "TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA"
                || ix.programId == "TokenzQdBNbLqP5VEhdkAS6EPFLC1PHnBqCXEpPxuEb"
            guard system || token else { return nil }
            let title = "#\(i + 1) \(step.canonical.intent)"
            if token, name == "closeAccount", ix.accounts.count >= 2 {
                let destination = ix.accounts[1].pubkey
                return "\(title) → \(destination.prefix(6))…\(destination.suffix(5))"
            }
            guard let hint = step.hints.amounts.first(where: { $0.argument == "amount" }),
                  let raw = UInt64(hint.rawValue) else {
                return ["setAuthority", "approve", "approveChecked", "revoke", "freezeAccount"].contains(name)
                    ? title : nil
            }
            if system { return "\(title) · \(SwapAssetDisplay.scale(raw, places: 9)) SOL" }
            guard name != "amountToUiAmount" else { return nil }
            if let asset = assets.first(where: { $0.account == ix.accounts.first?.pubkey }) {
                let display = SwapAssetDisplay(asset, history: historicalTokens, tokens: tokens)
                if let mint = hint.token?.mint, mint != display.mint {
                    return "\(title) · \(raw) base units · Check mint"
                }
                return "\(title) · \(display.amount(raw))"
            }
            return "\(title) · \(raw) base units"
        }
    }
}

struct JupiterReview: View {
    let route: JupiterRoute
    let input: SwapAssetDisplay
    let output: SwapAssetDisplay

    init(route: JupiterRoute, history: [String: RPCTokenBalance], tokens: ReviewTokens = ReviewTokens()) {
        self.route = route
        input = SwapAssetDisplay(route.input, history: history, tokens: tokens)
        output = SwapAssetDisplay(route.output, history: history, tokens: tokens)
    }

    private var exactOut: Bool { route.mode == .exactOut }
    private var cycle: Bool { route.input.account == route.output.account }
    private func percent(_ value: UInt16) -> String {
        SwapAssetDisplay.scale(UInt64(value), places: 2) + "%"
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Label("Jupiter v6 · Instruction #\(route.instructionIndex + 1)", systemImage: "arrow.triangle.swap")
                .font(.subheadline.bold()).foregroundStyle(.secondary)
                .accessibilityIdentifier("jupiterRoute")
            amounts
            warnings
            Divider()
            Text("Slippage \(percent(route.slippageBps)) · Platform fee \(percent(route.platformFeeBps))")
                .font(.subheadline).monospacedDigit()
            if let positive = route.positiveSlippageBps, positive > 0 {
                Text("Positive slippage setting \(percent(positive))").font(.subheadline)
            }
            Text("Limits use the quote and slippage. Fees and other instructions can change the final balance.")
                .font(.footnote).foregroundStyle(.secondary)
            routePlan
            DisclosureGroup("Mints and accounts") {
                VStack(alignment: .leading, spacing: 10) {
                    ValueRow(label: "Transfer authority", value: route.authority)
                    identifiers("Input", input)
                    identifiers("Output", output)
                    if let intermediate = route.intermediateAccount {
                        ValueRow(label: "Intermediate account", value: intermediate)
                    }
                    if let fee = route.feeAccount { ValueRow(label: "Fee account", value: fee) }
                    if let account = route.tokenLedger { ValueRow(label: "Input tracking account", value: account) }
                    ValueRow(label: "Instruction", value: route.instruction)
                }.padding(.top, 8)
            }
        }
        .padding()
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(Color(uiColor: .secondarySystemGroupedBackground), in: RoundedRectangle(cornerRadius: 16))
    }

    private var amounts: some View {
        VStack(alignment: .leading, spacing: 6) {
            identity(input)
            Text(exactOut ? "Quoted input" : cycle ? "Route input" : "Swap input").font(.caption).foregroundStyle(.secondary)
            Text(exactOut && route.inputAmount == 0 ? "No quote · \(input.label)"
                : route.inputAmount.map(input.headline) ?? "Variable · \(input.label)")
                .font(.title3.bold()).monospacedDigit().accessibilityIdentifier("swapInput")
            Divider().padding(.vertical, 5)
            identity(output)
            Text(exactOut ? "Requested output" : "Quoted output").font(.caption).foregroundStyle(.secondary)
            Text(!exactOut && route.outputAmount == 0 ? "No quote · \(output.label)" : output.headline(route.outputAmount))
                .font(.title3.bold()).monospacedDigit().accessibilityIdentifier("swapOutput")
            if let bound = route.estimatedThreshold, !input.conflict, !output.conflict {
                Text((exactOut ? "Estimated maximum input " : "Estimated minimum output ")
                    + (exactOut ? input : output).amount(bound))
                    .font(.subheadline.weight(.medium)).monospacedDigit().accessibilityIdentifier("swapLimit")
            }
        }
    }

    @ViewBuilder private func identity(_ display: SwapAssetDisplay) -> some View {
        if let token = display.token {
            TokenIdentityView(token: token)
        } else if let mint = display.mint, !display.conflict {
            Label("Verification unavailable · \(InstructionPreview.shortAddress(mint))",
                  systemImage: "questionmark.circle")
                .font(.caption.weight(.medium)).foregroundStyle(Color.reviewCaution)
        }
    }

    @ViewBuilder private var warnings: some View {
        if input.conflict || output.conflict {
            warning("Token data conflicts with this route. Do not rely on these amounts.")
        } else if input.mint == nil {
            warning("The input mint is unknown. Verify the source token account.")
        } else if (!input.verifiedAccount && input.asset.source != .associatedAccount)
                    || (!output.verifiedAccount && output.asset.source != .associatedAccount) {
            warning("At least one account is unverified. Check the declared mints and destination.")
        }
        if input.owner != nil && input.owner != route.authority {
            warning("The input account owner differs from the transfer authority.")
        }
        if output.owner != nil && output.owner != route.authority {
            warning("Output goes to an account owned by a different address.")
        }
        if route.intermediateAccount != nil { warning("The route specifies a separate destination account.") }
        if cycle { warning("This route returns to the source account. These amounts are not net balance changes.") }
        if route.mode == .tokenLedger { warning("The program determines the input at execution. No fixed debit is encoded.") }
        if route.estimatedThreshold == nil { warning("No usable slippage limit could be determined.") }
        if route.slippageBps >= 500 { warning("High slippage · \(percent(route.slippageBps))") }
        if route.hasAttestation { warning("The attached attestation has not been verified.") }
        ForEach(Array((input.asset.warnings + output.asset.warnings).enumerated()), id: \.offset) { _, text in
            warning(text)
        }
    }

    private func warning(_ text: String) -> some View {
        Label(text, systemImage: "exclamationmark.triangle.fill")
            .font(.footnote.weight(.medium)).foregroundStyle(Color.reviewCaution)
    }

    private var routePlan: some View {
        DisclosureGroup("Route plan (\(route.steps.count))") {
            VStack(alignment: .leading, spacing: 8) {
                ForEach(Array(route.steps.enumerated()), id: \.offset) { _, step in
                    Text("\(step.inputIndex) → \(step.outputIndex) · \(step.venue) · \(percent(step.bps))")
                        .font(.subheadline).monospacedDigit()
                    if !step.candidates.isEmpty {
                        let venues = step.candidates.map(\.venue).joined(separator: ", ")
                        Text("Candidates · \(venues)").font(.footnote)
                        Text("The venue is selected during execution.").font(.caption).foregroundStyle(.secondary)
                    }
                }
                Text("Each share applies to its input leg. Program calls inside the route are unverified.")
                    .font(.footnote).foregroundStyle(.secondary)
            }.frame(maxWidth: .infinity, alignment: .leading).padding(.top, 8)
        }
    }

    @ViewBuilder private func identifiers(_ side: String, _ token: SwapAssetDisplay) -> some View {
        ValueRow(label: "\(side) mint", value: token.mint ?? "Unknown")
        ValueRow(label: "\(side) token account", value: token.asset.account)
        ValueRow(label: "\(side) owner", value: token.owner ?? "Unknown")
    }
}
