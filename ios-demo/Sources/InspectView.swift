import SwiftUI
import SolanaClearsign
import SolanaSwift

enum InspectRequest: String, CaseIterable {
    case account = "Address", transaction = "Signature", preview = "Base64"

    static func parse(_ url: URL) -> (Self, String)? {
        guard url.absoluteString.utf8.count <= 16500,
              let parts = URLComponents(url: url, resolvingAgainstBaseURL: false),
              parts.scheme == "solanaclear", parts.user == nil, parts.password == nil,
              parts.port == nil, parts.path.isEmpty, parts.fragment == nil,
              let items = parts.queryItems, items.count == 1, let value = items[0].value else { return nil }
        switch (parts.host, items[0].name) {
        case ("account", "address") where validAddress(value): return (.account, value)
        case ("transaction", "signature") where TransactionParser.validateSignature(value) == value:
            return (.transaction, value)
        case ("preview", "transaction") where !value.isEmpty && value.utf8.count <= 5464:
            return (.preview, value)
        default: return nil
        }
    }

    static func validAddress(_ value: String) -> Bool {
        (32...44).contains(value.utf8.count) && value.utf8.allSatisfy { $0 < 128 }
            && Base58.decode(value).count == 32 && Base58.encode(Data(Base58.decode(value))) == value
    }
}

struct InspectView: View {
    let link: URL?
    @State private var mode = InspectRequest.account
    @State private var text = ""
    @State private var previous: [RecentActivity]?
    @State private var history: [RecentActivity]?
    @State private var details = ""
    @State private var result: ReviewResult?
    @State private var error: String?
    @State private var neededTables = 0
    @State private var showAll = false
    @State private var job: Task<Void, Never>?
    @State private var opened = false
    @State private var resolved = false
    private let resolveNotice = "Resolve sends public table and token addresses to mainnet RPC and token mints to Jupiter."
    @State private var generation = UUID()

    var body: some View {
        NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: 14) {
                    Picker("Input", selection: Binding(get: { mode }, set: {
                        reset()
                        mode = $0
                        text = ""
                    })) {
                        ForEach(InspectRequest.allCases, id: \.self) { Text($0.rawValue) }
                    }.pickerStyle(.segmented)
                    if let result {
                        HStack(alignment: .firstTextBaseline) {
                            Text(details).font(.headline)
                            Spacer()
                            Button("Edit") { reset() }
                        }
                        if mode == .preview, !resolved || result.lookupWarning != nil,
                           !result.routes.isEmpty || !result.requestedMints.isEmpty || !result.tokenStateAddresses.isEmpty {
                            Text(resolveNotice)
                                .font(.footnote).foregroundStyle(.secondary)
                            resolveButton
                        }
                    } else {
                        inputForm
                    }
                    if job != nil { ProgressView() }
                    if let error { Label(error, systemImage: "exclamationmark.triangle").foregroundStyle(.red) }
                    if let history {
                        Text(history.isEmpty ? "No finalized transactions" : "Recent activity · Newest first").font(.headline)
                        ForEach(history.indices, id: \.self) { i in
                            Button {
                                start(.transaction, history[i].signature, keepHistory: true)
                            } label: {
                                ActivityRow(entry: history[i])
                            }
                        }
                    }
                    if let result {
                        if let previous {
                            Button("Back to recent activity") {
                                reset()
                                history = previous
                            }
                        }
                        Text(mode == .preview
                             ? "Top-level only · Signatures unchecked"
                             : "Top-level instructions · No signing").font(.footnote)
                        ReviewContent(result: result, showAll: $showAll).id(generation)
                    }
                }.padding().frame(maxWidth: 700, alignment: .leading).frame(maxWidth: .infinity)
            }
            .background(Color(uiColor: .systemGroupedBackground))
            .navigationTitle(mode == .preview ? "Before signing" : "Mainnet")
            .navigationBarTitleDisplayMode(.inline)
        }
        .task(id: link) {
            guard !opened, let link else { return }
            opened = true
            guard let request = InspectRequest.parse(link) else { error = "Invalid preview link."; return }
            mode = request.0
            text = request.1
            if mode == .preview { start(mode, text) }
        }
        .onDisappear { job?.cancel(); job = nil }
    }

    private var resolveButton: some View {
        Button("Resolve on mainnet") { start(mode, text, resolve: true) }
            .accessibilityIdentifier("resolveMainnet")
            .buttonStyle(.borderedProminent).disabled(text.isEmpty || job != nil)
    }

    @ViewBuilder private var inputForm: some View {
        TextField(mode == .preview ? "Serialized transaction" : "Public " + mode.rawValue.lowercased(),
                  text: Binding(get: { text }, set: { reset(); text = $0 }), axis: .vertical)
            .lineLimit(1...3).textFieldStyle(.roundedBorder)
            .textInputAutocapitalization(.never).autocorrectionDisabled().font(.footnote.monospaced())
        if mode == .preview {
            Text("No signing or signature checks. \(resolveNotice)")
                .font(.footnote).foregroundStyle(.secondary)
            if text.isEmpty {
                Button("Load unsigned Jupiter example") {
                    do {
                        text = try PreviewWire.sample()
                        start(.preview, text)
                    }
                    catch { self.error = "Unable to load the example." }
                }
            }
            if neededTables > 0 {
                Label(neededTables == 1 ? "This transaction needs 1 address table."
                      : "This transaction needs \(neededTables) address tables.", systemImage: "tablecells")
                    .font(.subheadline).accessibilityIdentifier("tableCount")
            }
            resolveButton
            Button("Preview offline") { start(mode, text) }
                .buttonStyle(.bordered).disabled(text.isEmpty || job != nil)
        } else {
            Text("Read only · Sends this public value to api.mainnet-beta.solana.com. Opening a transaction shares its token mints with Jupiter.")
                .font(.footnote).foregroundStyle(.secondary)
            Button(mode == .account ? "Load recent transactions" : "Load transaction") { start(mode, text) }
                .buttonStyle(.borderedProminent).disabled(text.isEmpty || job != nil)
        }
    }

    private func reset() {
        job?.cancel()
        job = nil
        generation = UUID()
        error = nil
        neededTables = 0
        previous = nil
        history = nil
        result = nil
        showAll = false
        resolved = false
    }

    private func start(_ action: InspectRequest, _ input: String, keepHistory: Bool = false, resolve: Bool = false) {
        let recent = history
        reset()
        if keepHistory { history = recent }
        let current = generation
        let value = input.trimmingCharacters(in: .whitespacesAndNewlines)
        job = Task { @MainActor in
            defer { if current == generation { job = nil } }
            do {
                try Task.checkCancellation()
                guard let endpoint = URL(string: "https://api.mainnet-beta.solana.com") else { return }
                let rpc = SolanaRPCClient(endpoint: endpoint)
                var review: ReviewResult
                let title: String
                switch action {
                case .preview:
                    review = try await PreviewWire.review(value, reader: resolve ? rpc : nil)
                    title = "Imported transaction"
                case .account:
                    guard InspectRequest.validAddress(value) else { error = "Enter a public Solana address."; return }
                    let entries = try await rpc.recentSignatures(address: value)
                    try Task.checkCancellation()
                    history = entries
                    return
                case .transaction:
                    guard TransactionParser.validateSignature(value) == value else { throw TransactionParserError.invalidSignature }
                    let tx = try await rpc.transaction(signature: value)
                    let parsed = try TransactionParser.parse(tx)
                    guard parsed.signature == value else { throw TransactionParserError.invalidSignature }
                    title = (parsed.succeeded ? "Finalized" : "Failed · Attempted instructions") + " · Slot \(parsed.slot)"
                    let client = SolanaClearSigningClient(idlSource: try BundledSrf39IdlSource.solanaCorePrograms())
                    let preview = try await client.preview(parsed.instructions.map(\.input))
                    review = ReviewResult(preview: preview, signature: value, epoch: nil, mintSlot: nil,
                                          routes: preview.jupiterRoutes(), effects: BalanceEffects(transaction: tx),
                                          priorityFee: tx.transaction.message.transactionConfig.map { $0.priorityFee ?? 0 })
                }
                try await review.enrichTokens(online: resolve || action == .transaction)
                try Task.checkCancellation()
                guard current == generation else { return }
                resolved = resolve
                details = title
                result = review
                previous = history
                history = nil
            } catch {
                if !Task.isCancelled {
                    if let wire = error as? WireError, wire == .MissingTable && !resolve {
                        neededTables = (try? SolanaTransactionWire.lookupTableAddresses(in: PreviewWire.bytes(value)).count) ?? 0
                    } else {
                        self.error = (error as? WireError).map(PreviewWire.message) ?? error.localizedDescription
                    }
                }
            }
        }
    }
}

private struct ActivityRow: View {
    let entry: RecentActivity

    var body: some View {
        HStack {
            VStack(alignment: .leading, spacing: 5) {
                HStack {
                    if let time = entry.blockTime {
                        Text(Date(timeIntervalSince1970: Double(time)),
                             format: .dateTime.month().day().hour().minute().second())
                    } else {
                        Text("Slot " + String(entry.slot))
                    }
                    Spacer()
                    Text(entry.err == nil ? "Succeeded" : "Failed")
                        .foregroundStyle(entry.err == nil ? Color.secondary : Color.red)
                }.font(.caption).foregroundStyle(.primary)
                Text(entry.signature).lineLimit(1).truncationMode(.middle).font(.body.monospaced())
            }
            Image(systemName: "chevron.right")
        }.padding(.vertical, 7).contentShape(Rectangle())
    }
}
