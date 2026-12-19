import SolanaClearsign
import SwiftUI

struct SimulationView: View {
    let packet: SimulationPacket
    let routes: [JupiterRoute]
    let tokens: ReviewTokens
    let minSlot: UInt64

    @State private var confirm = false
    @State private var job: Task<Void, Never>?
    @State private var effects: BalanceEffects?
    @State private var error: String?

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            if let effects {
                if effects.failed {
                    Label("Simulation failed at slot \(String(effects.slot)). No balance estimate.",
                          systemImage: "exclamationmark.triangle.fill").foregroundStyle(Color.reviewCaution)
                        .accessibilityIdentifier("simulationFailed")
                } else {
                    BalanceEffectsView(effects: effects, routes: routes, tokens: tokens, simulated: true)
                }
            }
            if let error { Text(error).font(.footnote).foregroundStyle(Color.reviewCaution) }
            if job != nil { ProgressView() }
            Button("Simulate on mainnet") { confirm = true }
                .buttonStyle(.bordered)
                .disabled(job != nil)
                .accessibilityIdentifier("simulateMainnet")
                .alert("Share this transaction with public RPC?", isPresented: $confirm) {
                    Button("Cancel", role: .cancel) {}
                    Button("Run simulation") { simulate() }
                } message: {
                    Text("Sends all instructions to api.mainnet-beta.solana.com. Outer signatures are cleared. Embedded data stays visible. Use public test data only. RPC replaces the blockhash for this estimate. Nothing is signed or broadcast.")
                }
        }
        .onDisappear {
            job?.cancel()
            job = nil
        }
    }

    private func simulate() {
        guard job == nil, let url = URL(string: "https://api.mainnet-beta.solana.com") else { return }
        effects = nil
        error = nil
        job = Task { @MainActor in
            defer { if !Task.isCancelled { job = nil } }
            do {
                try Task.checkCancellation()
                let result = try await SolanaRPCClient(endpoint: url).simulate(packet, minSlot: minSlot)
                try Task.checkCancellation()
                effects = packet.effects(result)
                if effects == nil { error = "Inconsistent account data. No balance estimate." }
            } catch {
                if !Task.isCancelled { self.error = "Simulation unavailable. No balance estimate." }
            }
        }
    }
}

struct BalanceEffectsView: View {
    let effects: BalanceEffects
    let routes: [JupiterRoute]
    let tokens: ReviewTokens
    let simulated: Bool

    private func missingBalance(_ asset: JupiterAsset) -> String {
        let display = SwapAssetDisplay(asset, history: effects.tokens, tokens: tokens)
        if display.conflict { return "Conflicting token data" }
        if effects.tokens[asset.account] == nil { return "No balance record for \(display.label)" }
        return "Incomplete balance data for \(display.label)"
    }

    private var endpoints: [JupiterAsset] {
        var seen = Set<String>()
        return routes.flatMap { [$0.input, $0.output] }.filter { seen.insert($0.account).inserted }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 7) {
            Text(simulated ? "Simulated account changes" : "Finalized account changes")
                .font(.headline).accessibilityIdentifier("balanceChanges")
            Text("Whole transaction · Slot \(String(effects.slot))").font(.caption).foregroundStyle(.secondary)
            ForEach(endpoints, id: \.account) { asset in
                VStack(alignment: .leading, spacing: 2) {
                    Text("\(asset.account.prefix(6))…\(asset.account.suffix(5))")
                        .font(.caption.monospaced()).foregroundStyle(.secondary)
                    Text(effects.delta(asset, metadata: tokens) ?? missingBalance(asset))
                        .font(.body.weight(.medium)).monospacedDigit()
                }
            }
            if let change = effects.payerChange {
                Text("Fee payer · \(change)").font(.subheadline).monospacedDigit()
            }
            if let fee = effects.fee {
                Text("Network fee included · \(String(fee)) lamports").font(.footnote).foregroundStyle(.secondary)
            }
            Text(simulated
                 ? "Selected accounts only. Balances can change before execution."
                 : "Selected accounts only. Changes include actions outside the swap.")
                .font(.footnote).foregroundStyle(.secondary)
        }
        .padding()
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(Color(uiColor: .secondarySystemGroupedBackground), in: RoundedRectangle(cornerRadius: 16))
    }
}
