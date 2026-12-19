import SwiftUI
import SolanaClearsign
import SolanaSwift

struct ReviewExamplesView: View {
    @Environment(\.dynamicTypeSize) private var textSize
    @State private var example = ReviewExample(rawValue: UserDefaults.standard.string(forKey: "review") ?? "") ?? .bern
    @State private var showAll = UserDefaults.standard.bool(forKey: "reviewDetails")
    @State private var result: ReviewResult?
    @State private var failure: String?

    var body: some View {
        NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: 16) {
                    Menu {
                        Picker("Example", selection: Binding(
                            get: { example },
                            set: { newValue in
                                guard newValue != example else { return }
                                result = nil
                                failure = nil
                                example = newValue
                            }
                        )) {
                            ForEach(ReviewExample.allCases) { item in
                                Text(item.title).tag(item)
                            }
                        }
                    } label: {
                        HStack(spacing: 12) {
                            if !textSize.isAccessibilitySize {
                                Image(systemName: "square.stack.3d.up").font(.title3)
                            }
                            VStack(alignment: .leading, spacing: 3) {
                                Text(example.source).font(.caption).foregroundStyle(.secondary)
                                Text(example.title).font(.headline).foregroundStyle(.primary)
                                    .multilineTextAlignment(.leading)
                            }
                            Spacer(minLength: 4)
                            Image(systemName: "chevron.up.chevron.down")
                                .font(.system(size: 16, weight: .semibold))
                        }
                        .padding()
                        .background(Color(uiColor: .secondarySystemGroupedBackground), in: RoundedRectangle(cornerRadius: 16))
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel("Choose example, \(example.title)")
                    .accessibilityIdentifier("examplePicker")

                    if let result {
                        ReviewContent(result: result, showAll: $showAll)
                            .id(example)
                    } else if let failure {
                        Label(failure, systemImage: "exclamationmark.triangle")
                            .foregroundStyle(.red)
                    } else {
                        ProgressView("Preparing preview")
                    }
                    Label("Offline demo · Nothing is signed or submitted", systemImage: "eye")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }
                .padding()
                .frame(maxWidth: 700, alignment: .leading)
                .frame(maxWidth: .infinity)
            }
            .background(Color(uiColor: .systemGroupedBackground))
            .navigationTitle("Clear signing")
            .navigationBarTitleDisplayMode(.inline)
        }
        .task(id: example) {
            let selected = example
            do {
                let loaded = try await selected.load()
                guard !Task.isCancelled, selected == example else { return }
                result = loaded
            } catch {
                guard !Task.isCancelled, selected == example else { return }
                failure = error.localizedDescription
            }
        }
    }
}

extension Color {
    // System orange has low contrast against a white card.
    static let reviewCaution = Color(uiColor: UIColor { traits in
        traits.userInterfaceStyle == .dark ? .systemOrange
            : UIColor(red: 0.57, green: 0.26, blue: 0, alpha: 1)
    })
}

struct ReviewContent: View {
    let result: ReviewResult
    @Binding var showAll: Bool
    private var preview: SolanaTransactionPreview { result.preview }

    var body: some View {
        let count = preview.inputs.count
        Picker("Review mode", selection: $showAll) {
            Text("Overview").tag(false)
            Text("Instructions (\(count))").tag(true)
        }
        .pickerStyle(.segmented)
        .accessibilityIdentifier("reviewMode")

        if let fee = result.priorityFee {
            let hasComputeBudget = preview.inputs.contains { $0.programId == "ComputeBudget111111111111111111111111111111" }
            Text("v1 priority fee · \(String(fee)) lamports" + (hasComputeBudget
                 ? ". Compute Budget instructions have no effect." : "")).font(.footnote)
        }
        if let warning = result.lookupWarning {
            Label(warning, systemImage: "exclamationmark.triangle").foregroundStyle(Color.reviewCaution)
        }
        if preview.coverage != .complete {
            CoverageWarning(preview: preview, routes: result.routes)
        }
        if !result.routes.isEmpty {
            let actions = result.otherActions
            if !actions.isEmpty {
                VStack(alignment: .leading, spacing: 4) {
                    Label("Also in this transaction", systemImage: "exclamationmark.triangle.fill")
                        .foregroundStyle(Color.reviewCaution).font(.subheadline.bold())
                    ForEach(actions, id: \.self) { action in
                        Text(action).font(.footnote.weight(.medium)).monospacedDigit()
                    }
                }
            }
        }
        ForEach(result.routes, id: \.instructionIndex) { route in
            JupiterReview(route: route, history: result.historicalTokens, tokens: result.tokens)
        }
        if !result.routes.isEmpty {
            if let effects = result.effects, !effects.failed {
                BalanceEffectsView(effects: effects, routes: result.routes, tokens: result.tokens, simulated: false)
            } else if let packet = result.simulation {
                SimulationView(packet: packet, routes: result.routes, tokens: result.tokens, minSlot: result.snapshotSlot ?? 0)
            }
        }
        if let slot = result.snapshotSlot {
            Text("Mainnet RPC · \(result.lookupCount) address tables · Latest snapshot slot \(String(slot))")
                .font(.caption).foregroundStyle(.secondary)
        }
        if showAll {
            ForEach(preview.inputs.indices, id: \.self) { i in
                InstructionInspectionCard(item: inspected(i), tokens: result.tokens)
            }
        } else if let summary = preview.summary {
            WarningList(preview: preview)
            if let comparison = result.comparison {
                VStack(alignment: .leading, spacing: 10) {
                    Text("Swap \(comparison.sent)").font(.headline)
                    if let token = comparison.token {
                        TokenIdentityView(token: token)
                    }
                    Text("Quoted output").font(.subheadline).foregroundStyle(.secondary)
                    Text(comparison.quoted).font(.title2.bold()).monospacedDigit()
                        .accessibilityIdentifier("swapQuote")
                    Divider()
                    Text("Received after execution").font(.subheadline).foregroundStyle(.secondary)
                    Text(comparison.credited).font(.title2.bold()).monospacedDigit()
                        .accessibilityIdentifier("swapCredit")
                    ValueRow(label: "Output mint", value: comparison.mint)
                    Text("The signed message contains a quote. The amount received comes from finalized balances.")
                        .font(.footnote).foregroundStyle(.secondary)
                }
                .padding()
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(Color(uiColor: .secondarySystemGroupedBackground), in: RoundedRectangle(cornerRadius: 16))
            }
            IntentReview(summary: summary, preview: preview, tokens: result.tokens, comparison: result.comparison)
        } else {
            ForEach(preview.instructions.indices, id: \.self) { index in
                if case let .rendered(instruction) = preview.instructions[index] {
                    if let transfer = instruction.transfer {
                        TransferReview(transfer: transfer, token: instruction.transferToken(in: result.tokens))
                    }
                    WarningList(preview: preview, instruction: index)
                    ReviewFields(instruction: instruction, tokens: result.tokens)
                } else {
                    InstructionInspectionCard(item: inspected(index))
                }
            }
        }

        if result.signature != nil || result.mintSlot != nil {
            DisclosureGroup("Source details") {
                VStack(alignment: .leading, spacing: 8) {
                    if let signature = result.signature {
                        ValueRow(label: "Transaction signature", value: signature)
                    }
                    if let slot = result.mintSlot {
                        ValueRow(label: "Mint snapshot slot", value: String(slot))
                    }
                    if let epoch = result.epoch {
                        ValueRow(label: "Example epoch", value: String(epoch))
                    }
                }
                .padding(.top, 8)
            }
            .font(.subheadline)
        }
    }

    private func inspected(_ index: Int) -> InspectedInstruction {
        let input = preview.inputs[index]
        let parsed = ParsedInstruction(id: index, dataBase58: Base58.encode(input.instructionData), input: input)
        switch preview.instructions[index] {
        case let .rendered(r): return InspectedInstruction(instruction: parsed, result: .rendered(r))
        case let .unsupported(reason): return InspectedInstruction(instruction: parsed, result: .unsupported(reason))
        }
    }
}

struct CoverageWarning: View {
    let preview: SolanaTransactionPreview

    var routes: [JupiterRoute] = []

    var body: some View {
        let decoded = Set(routes.map { Int($0.instructionIndex) })
        let remaining = preview.unsupportedIndices.filter { !decoded.contains($0) }
        let numbers = remaining.map { "#\($0 + 1)" }.joined(separator: ", ")
        Label(remaining.isEmpty
              ? "Inner program calls are unverified."
              : "Incomplete review. Check the raw data for \(numbers).",
              systemImage: "exclamationmark.triangle.fill")
            .font(remaining.isEmpty ? .footnote.weight(.medium) : .callout.weight(.medium))
            .foregroundStyle(remaining.isEmpty ? Color.primary : Color.red)
            .padding(remaining.isEmpty ? 0 : 14)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(Color.red.opacity(remaining.isEmpty ? 0 : 0.09), in: RoundedRectangle(cornerRadius: 14))
    }
}

struct TransferReview: View {
    @Environment(\.dynamicTypeSize) private var textSize
    let transfer: SolanaTokenTransfer
    let token: ReviewToken?
    var instructionIndex: Int?

    private var symbol: String? {
        guard let token, token.canLabelAmount, transfer.decimals != nil else { return nil }
        return token.metadata.symbol
    }

    private var amount: String {
        labelled(transfer.displayRecipientAmount) ?? "Cannot estimate"
    }

    private func labelled(_ value: String?) -> String? {
        guard let value, let symbol else { return value }
        return "\(value) \(symbol)"
    }

    var body: some View {
        let caution = transfer.recipientAmount == nil || transfer.recipientAmount == 0
        VStack(alignment: .leading, spacing: 14) {
            if let token { TokenIdentityView(token: token) }
            HStack(alignment: .firstTextBaseline) {
                Label(transfer.feeIsEstimate ? "Estimated recipient amount" : "Recipient amount",
                      systemImage: "arrow.down.left.circle.fill")
                if let instructionIndex {
                    Spacer(minLength: 4)
                    Text("#\(instructionIndex + 1)").font(.footnote.weight(.medium))
                }
            }
            .font(.subheadline.weight(.medium))
            .foregroundStyle(.secondary)
            Text(amount)
                .font(.system(textSize.isAccessibilitySize ? .title2 : .largeTitle, design: .rounded).bold())
                .fixedSize(horizontal: false, vertical: true)
                .monospacedDigit()
                .foregroundStyle(caution ? Color.reviewCaution : Color.primary)
                .textSelection(.enabled)
                .accessibilityIdentifier("recipientAmount")
            Divider()
            amountRow("Sent", transfer.displayGross)
            amountRow(transfer.feeIsEstimate ? "Estimated fee" : "Transfer fee", transfer.displayFee)
            if let estimate = transfer.uiAmountEstimate {
                amountRow("Wallet display ≈", estimate)
            }
            if symbol == nil {
                ValueRow(label: "Mint", value: transfer.mint)
            }
        }
        .padding(18)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(Color(uiColor: .secondarySystemGroupedBackground), in: RoundedRectangle(cornerRadius: 20))
    }

    private func amountRow(_ label: String, _ amount: String?) -> some View {
        let layout = textSize.isAccessibilitySize
            ? AnyLayout(VStackLayout(alignment: .leading, spacing: 2))
            : AnyLayout(HStackLayout(alignment: .firstTextBaseline, spacing: 12))
        return layout {
            Text(label).foregroundStyle(.secondary)
            if !textSize.isAccessibilitySize { Spacer(minLength: 0) }
            Text(labelled(amount) ?? "Unavailable")
                .monospacedDigit().fontWeight(.semibold)
                .fixedSize(horizontal: false, vertical: true).textSelection(.enabled)
        }
        .font(.subheadline)
    }
}

struct WarningList: View {
    let preview: SolanaTransactionPreview
    var instruction: Int?

    var body: some View {
        let warnings = preview.warnings.filter { instruction == nil || instruction == $0.instructionIndex }
        if !warnings.isEmpty {
            VStack(alignment: .leading, spacing: 10) {
                Label("Check before signing", systemImage: "exclamationmark.triangle.fill")
                    .font(.subheadline.bold())
                ForEach(Array(warnings.enumerated()), id: \.offset) { _, item in
                    let prefix = preview.inputs.count > 1 ? "#\(item.instructionIndex + 1)  " : ""
                    let text = item.diagnostic.code == "token_metadata_not_found"
                        ? "No trusted token label. Check the mint address before signing."
                        : item.diagnostic.message
                    ReviewText(value: prefix + text, style: .subheadline, monospaced: false)
                }
            }
            .padding()
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(Color.orange.opacity(0.15), in: RoundedRectangle(cornerRadius: 16))
        }
    }
}

private struct ReviewFields: View {
    let instruction: SolanaRenderedInstruction
    let tokens: ReviewTokens

    var body: some View {
        let display = InstructionPreview(rendered: instruction)
        VStack(alignment: .leading, spacing: 12) {
            Text(instruction.canonical.intent).font(.headline)
            if instruction.transfer != nil {
                TransferAccounts(instruction: instruction)
            } else {
                InstructionTokens(instruction: instruction, tokens: tokens)
                ForEach(display.fields) { field in
                    PreviewValueRow(field: field, unit: display.unit(for: field))
                }
            }
        }
        .padding()
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(Color(uiColor: .secondarySystemGroupedBackground), in: RoundedRectangle(cornerRadius: 16))
    }
}

/// The receipt card already shows the signed debit and fee. Use the same
/// account review for standalone and transaction-level transfers.
private struct TransferAccounts: View {
    let instruction: SolanaRenderedInstruction

    var body: some View {
        if let hook = instruction.transfer?.transferHook {
            ValueRow(label: "Transfer hook program", value: hook)
        }
        if let delegate = instruction.transfer?.permanentDelegate {
            ValueRow(label: "Permanent delegate", value: delegate)
        }
        ForEach(InstructionPreview(rendered: instruction).fields) { field in
            if !field.isAmount { PreviewValueRow(field: field) }
        }
    }
}

struct IntentReview: View {
    let summary: SolanaIntentSummary
    let preview: SolanaTransactionPreview
    let tokens: ReviewTokens
    let comparison: MainnetSwap.Comparison?

    /// Surface a single receipt before the setup details, keeping every
    /// intent in message order. Never pick a favorite of multiple transfers.
    private var receipt: (index: Int, transfer: SolanaTokenTransfer)? {
        guard preview.inputs.count > 1 else { return nil }
        var result: (Int, SolanaTokenTransfer)?
        for (index, step) in preview.instructions.enumerated() {
            if case let .rendered(instruction) = step, let transfer = instruction.transfer {
                guard result == nil else { return nil }
                result = (index, transfer)
            }
        }
        return result
    }

    var body: some View {
        let featured = receipt
        if let featured, case let .rendered(step) = preview.instructions[featured.index] {
            TransferReview(transfer: featured.transfer, token: step.transferToken(in: tokens),
                           instructionIndex: featured.index)
        }
        ForEach(summary.intents, id: \.survivorIndex) { intent in
            VStack(alignment: .leading, spacing: 12) {
                HStack(alignment: .firstTextBaseline) {
                    Text(intent.intent).font(.title2.bold())
                    Spacer(minLength: 4)
                    let positions = intent.instructionIndices.map { "#\($0 + 1)" }.joined(separator: ", ")
                    Text(positions).font(.footnote.weight(.medium)).foregroundStyle(.secondary)
                }
                if case let .rendered(instruction) = preview.instructions[intent.survivorIndex],
                   let transfer = instruction.transfer {
                    if featured?.index != intent.survivorIndex {
                        TransferReview(transfer: transfer, token: instruction.transferToken(in: tokens))
                    }
                    TransferAccounts(instruction: instruction)
                } else {
                    // The pinned replay has its own headline and amount.
                    // Keep the canonical instruction and all other fields intact.
                    let quote = comparison.flatMap { value in
                        intent.survivorIndex == value.survivorIndex && intent.outputs.first?.mint == value.mint ? value : nil
                    }
                    if quote == nil, case let .rendered(step) = preview.instructions[intent.survivorIndex] {
                        InstructionTokens(instruction: step, tokens: tokens)
                    }
                    if let sentence = intent.sentence, quote == nil {
                        ReviewText(value: sentence, style: .callout, monospaced: false)
                    }
                    let amounts = Set((intent.inputs + intent.outputs).map(\.displayAmount))
                    ForEach(Array(intent.fields.enumerated()), id: \.offset) { _, field in
                        if amounts.contains(field.value) {
                            VStack(alignment: .leading, spacing: 3) {
                                Text(field.label).font(.caption.weight(.medium)).foregroundStyle(.secondary)
                                Text(field.value == intent.outputs.first?.displayAmount
                                     ? quote?.quoted ?? field.value : field.value)
                                    .font(.title3.weight(.semibold))
                                    .monospacedDigit().textSelection(.enabled)
                            }
                        } else {
                            ValueRow(label: field.label, value: field.value)
                        }
                    }
                }
            }
            .padding()
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(Color(uiColor: .secondarySystemGroupedBackground), in: RoundedRectangle(cornerRadius: 16))
        }
        if !summary.hiddenIndices.isEmpty {
            let positions = summary.hiddenIndices.map { "#\($0 + 1)" }.joined(separator: ", ")
            Label("Setup and cleanup \(positions) are available in Instructions.", systemImage: "info.circle")
                .font(.footnote).foregroundStyle(.secondary)
        }
    }
}
