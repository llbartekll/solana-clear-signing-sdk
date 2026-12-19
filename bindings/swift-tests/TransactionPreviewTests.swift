import Foundation
import XCTest
@testable import SolanaClearsign

final class TransactionPreviewTests: XCTestCase {
    private let programs = BundledSrf39IdlSource.solanaCoreProgramIds
    private let sender = "7ktZK7a28phex41kcsct6YBHQt38MMezsoecq1UuiKFh"
    private let vault = "7porTR32j7zt69GG4AwoPQx3f3FL2RLpSDKGtPXWTeaQ"
    private let destination = "7tj9biW3KRJ7EEWmVUGigHiouCTXhV2dzcyvwma7Cyu7"
    private let mint = "So11111111111111111111111111111111111111112"

    private func client(_ provider: (any SolanaAccountDataProvider)? = nil) throws -> SolanaClearSigningClient {
        SolanaClearSigningClient(idlSource: try BundledSrf39IdlSource.solanaCorePrograms(),
                                 accountDataProvider: provider)
    }

    private func input(
        _ program: Int, _ data: [UInt8], _ accounts: [String]
    ) -> SolanaInstructionInput {
        SolanaInstructionInput(
            programId: programs[program], instructionData: Data(data),
            accounts: accounts.enumerated().map { index, key in
                let checkedMint = program >= 3 && (data.first == 12 || data.first == 26) && index == 1
                return SolanaAccountMeta(pubkey: key, isSigner: key == sender,
                                         isWritable: key != mint && !checkedMint && !programs.contains(key))
            }, feePayer: sender
        )
    }

    private func sol(_ from: String, _ to: String) -> SolanaInstructionInput {
        input(0, [2,0,0,0,0,101,205,29,0,0,0,0], [from, to])
    }

    func testMetaIntentKeepsIndicesRawBytesFeesAndSignerIndependent() async throws {
        let instructions = [
            input(1, [2,64,13,3,0], []), sol(sender, vault), sol(vault, destination)
        ]
        let result = try await client().preview(instructions)
        let summary = try XCTUnwrap(result.summary)
        XCTAssertEqual(result.inputs, instructions)
        XCTAssertEqual(result.instructions.count, 3)
        XCTAssertTrue(result.tokenMints.isEmpty)
        XCTAssertEqual(summary.intents.map(\.instructionIndices), [[0], [1,2]])
        let intent = summary.intents[1]
        XCTAssertEqual(intent.inputs.first?.account, sender)
        XCTAssertEqual(intent.inputs.first?.valueKind, .native)
        XCTAssertEqual(intent.outputs.first?.account, destination)
        XCTAssertEqual(intent.outputs.first?.amount, 500_000_000)
        XCTAssertEqual(intent.outputs.first?.displayAmount, "0.5 SOL")
        XCTAssertTrue(intent.fields.contains { $0.value == sender })
        XCTAssertFalse(intent.fields.contains { $0.value == vault })
        XCTAssertFalse(try XCTUnwrap(intent.sentence).contains(vault))
        let partial = try await client().preview(instructions + [input(4, [255], [])])
        XCTAssertNil(partial.summary)
        XCTAssertEqual(partial.unsupportedIndices, [3])
        XCTAssertEqual(partial.inputs.last?.instructionData, Data([255]))
    }

    func testAssociatedAccountAndWrapRequireExplicitSignerAndNativeExcess() async throws {
        let create = input(2, [1], [sender, vault, sender, mint, programs[0], programs[3]])
        let instructions = [create, sol(sender, vault), input(3, [17], [vault])]
        let sdk = try client()
        let plain = try await sdk.preview(instructions)
        XCTAssertEqual(plain.summary?.intents.count, 3)
        let tokenOnly = SolanaTokenAccountState(address: vault, mint: mint, owner: sender, preBalance: 0)
        let missing = try await sdk.preview(instructions, options: .init(signer: sender, tokenAccounts: [tokenOnly]))
        XCTAssertEqual(missing.summary?.hiddenIndices, [0])
        XCTAssertEqual(missing.summary?.intents.count, 2)
        let state = SolanaTokenAccountState(address: vault, mint: mint, owner: sender,
                                            preBalance: 0, nativePreBalance: 0)
        let checked = try await sdk.preview(instructions, options: .init(signer: sender, tokenAccounts: [state]))
        XCTAssertEqual(checked.summary?.hiddenIndices, [0])
        XCTAssertEqual(checked.summary?.intents.map(\.instructionIndices), [[1,2]])
        XCTAssertEqual(checked.summary?.intents.first?.inputs.first?.amount, 500_000_000)
        do {
            _ = try await sdk.preview(instructions, options: .init(tokenAccounts: [state, state]))
            XCTFail("Duplicate account evidence must be rejected")
        } catch let error as SolanaClearSigningError {
            guard case .invalidInput = error else { return XCTFail("Unexpected error \(error)") }
        }
    }

    func testCloseOfExistingWrappedAccountAndRedirectionRemainVisible() async throws {
        let create = input(2, [1], [sender, vault, sender, mint, programs[0], programs[3]])
        let close = input(3, [9], [vault, sender, sender])
        let redirected = input(3, [9], [vault, destination, sender])
        let wrap = [create, sol(sender, vault), input(3, [17], [vault])]
        let sdk = try client()
        let balances: [(UInt64?, UInt64?)] = [(nil, nil), (nil, 0), (0, nil), (7, 0), (0, 1)]
        for (tokens, excess) in balances {
            let state = SolanaTokenAccountState(address: vault, mint: mint, owner: sender,
                                                preBalance: tokens, nativePreBalance: excess)
            let tx = try await sdk.preview(wrap + [close], options: .init(signer: sender, tokenAccounts: [state]))
            XCTAssertEqual(tx.summary?.intents.last?.instructionIndices, [3])
            XCTAssertFalse(try XCTUnwrap(tx.summary).hiddenIndices.contains(3))
        }
        let state = SolanaTokenAccountState(address: vault, mint: mint, owner: sender,
                                            preBalance: 0, nativePreBalance: 0)
        let attack = try await sdk.preview(wrap + [redirected],
                                           options: .init(signer: sender, tokenAccounts: [state]))
        let summary = try XCTUnwrap(attack.summary)
        XCTAssertEqual(summary.intents.last?.outputs.first?.account, destination)
        XCTAssertFalse(summary.hiddenIndices.contains(3))
        XCTAssertTrue(attack.warnings.contains {
            $0.instructionIndex == 3 && $0.diagnostic.code == "recipient_not_authority"
        })
    }

    func testSignedFeeAndUncertainTransferNeverRelayGross() async throws {
        let fee: [UInt8] = [26,1,96,227,22,0,0,0,0,0,6,76,29,0,0,0,0,0,0]
        let instructions = [
            input(4, fee, [sender, mint, vault, sender]),
            input(4, [12,96,227,22,0,0,0,0,0,6], [vault, mint, destination, sender])
        ]
        let preview = try await client().preview(instructions)
        XCTAssertEqual(preview.coverage, .complete)
        XCTAssertNil(preview.summary)
        guard case let .rendered(first) = preview.instructions[0],
              case let .rendered(second) = preview.instructions[1] else { return XCTFail("No transfer") }
        let details = try XCTUnwrap(first.transfer)
        XCTAssertEqual(first.tokenMints, [details.mint])
        XCTAssertEqual(preview.tokenMints, [details.mint])
        XCTAssertEqual(first.diagnostics.filter { $0.code == "token_metadata_not_found" }.count, 1)
        XCTAssertEqual(details.fee, 7_500)
        XCTAssertFalse(details.feeIsEstimate)
        XCTAssertEqual(details.displayGross, "1.5")
        XCTAssertEqual(details.displayFee, "0.0075")
        XCTAssertEqual(details.displayRecipientAmount, "1.4925")
        XCTAssertNil(second.transfer?.recipientAmount)
        XCTAssertTrue(preview.warnings.contains {
            $0.instructionIndex == 1 && $0.diagnostic.code == "possible_transfer_fee"
        })
    }

    func testMintFeeSnapshotAndZeroNetCrossTheBridge() async throws {
        let file = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent()
            .deletingLastPathComponent().appendingPathComponent("conformance/captures/token-2022/token-2022-snapshots.json")
        let capture = try JSONDecoder().decode(MintSnapshots.self, from: Data(contentsOf: file))
        let (address, snapshot) = try XCTUnwrap(capture.mints.first { $0.value.label == "BERN" })
        let provider = SnapshotProvider(address: address, account: SolanaAccountData(
            owner: snapshot.programAddress, data: try XCTUnwrap(Data(base64Encoded: snapshot.dataBase64))
        ))
        let instructions = [
            input(4, [12,157,216,79,0,0,0,0,0,5], [vault, address, destination, sender]),
            input(4, [12,1,0,0,0,0,0,0,0,5], [vault, address, destination, sender])
        ]
        let result = try await client(provider).preview(instructions, options: .init(epoch: 1115))
        XCTAssertEqual(result.requiredAccounts, [address])
        XCTAssertEqual(result.missingAccounts, [])
        let requests = await provider.requests
        XCTAssertEqual(requests, 1)
        guard case let .rendered(first) = result.instructions[0],
              case let .rendered(second) = result.instructions[1] else { return XCTFail("No transfer") }
        let t = try XCTUnwrap(first.transfer)
        XCTAssertTrue(t.feeIsEstimate)
        XCTAssertEqual(t.displayGross, "52.32797")
        XCTAssertEqual(t.displayFee, "1.40763")
        XCTAssertEqual(t.displayRecipientAmount, "50.92034")
        XCTAssertEqual(second.transfer?.recipientAmount, 0)
        XCTAssertTrue(result.warnings.contains {
            $0.instructionIndex == 1 && $0.diagnostic.code == "zero_recipient_amount"
        })
    }

    func testInterestEstimateDoesNotReplaceSignedBaseUnits() async throws {
        // SPL Token-2022 interface v4. One ULP of exponential rounding
        // changes the UI amount for this vector.
        let now: Int64 = 1_787_568_000
        var data = Data(repeating: 0, count: 166)
        data[45] = 1
        data[165] = 1
        data.append(contentsOf: [10, 0, 52, 0])
        data.append(Data(repeating: 0, count: 32))
        func append<T: FixedWidthInteger>(_ n: T) {
            withUnsafeBytes(of: n.littleEndian) { data.append(contentsOf: $0) }
        }
        append(now - 59_000_000)
        append(Int16(500))
        append(now - 31_000_000)
        append(Int16(-250))
        let provider = SnapshotProvider(address: destination, account: .init(owner: programs[4], data: data))
        let checked = input(4, [12] + [UInt8](repeating: 255, count: 8) + [0], [vault, destination, mint, sender])
        let tx = try await client(provider).preview([checked], options: .init(unixTimestamp: now + 1))
        guard case let .rendered(record) = tx.instructions[0] else { return XCTFail("No transfer") }
        let transfer = try XCTUnwrap(record.transfer)
        XCTAssertEqual(transfer.gross, UInt64.max)
        XCTAssertEqual(transfer.displayGross, "18446744073709551615")
        XCTAssertEqual(transfer.recipientAmount, UInt64.max)
        XCTAssertEqual(transfer.uiAmountEstimate, "18815734819827720192")
        XCTAssertTrue(tx.warnings.contains { $0.diagnostic.code == "interest_bearing" })
    }

    func testCheckedTransfersRejectAnotherProgramsTickerEvenWithMatchingDecimals() async throws {
        for program in [3, 4] {
            let other = programs[program == 3 ? 4 : 3]
            let registry = try LocalTokenRegistry(data: Data("""
                {"schemaVersion":1,"cluster":"test","tokens":[
                    {"mint":"\(mint)","symbol":"SAMPLE","decimals":9,"tokenProgram":"\(other)"}
                ]}
                """.utf8))
            let sdk = SolanaClearSigningClient(
                idlSource: try BundledSrf39IdlSource.solanaCorePrograms(),
                presentationProvider: registry
            )
            let checked = input(program, [12,1,0,0,0,0,0,0,0,9], [vault, mint, destination, sender])
            let tx = try await sdk.preview([checked])
            guard case let .rendered(record) = tx.instructions[0] else { return XCTFail("No transfer") }
            XCTAssertNil(record.reliableSentence)
            XCTAssertTrue(tx.warnings.contains { $0.diagnostic.code == "token_registry_owner_mismatch" })
            XCTAssertEqual(record.presentation.tokenAmounts.first?.value, "1 (raw)")
            XCTAssertTrue(record.presentation.annotations.isEmpty)
        }
    }

    func testBadHostEvidenceFailsEvenWithoutValueFlow() async throws {
        let sdk = try client()
        let compute = input(1, [2,64,13,3,0], [])
        let invalid = SolanaTokenAccountState(address: "invalid")
        let state = SolanaTokenAccountState(address: vault, mint: mint)
        let badOptions: [SolanaPreviewOptions] = [
            .init(signer: "invalid"), .init(tokenAccounts: [invalid]), .init(tokenAccounts: [state, state])
        ]
        for options in badOptions {
            do {
                _ = try await sdk.preview([compute], options: options)
                XCTFail("Invalid evidence should fail before rendering")
            } catch let error as SolanaClearSigningError {
                guard case .invalidInput = error else { return XCTFail("Unexpected error \(error)") }
            }
        }
    }

    func testAccountSetupReadsToken2022DefaultStateAndKeepsWarning() async throws {
        var bytes = Data(repeating: 0, count: 166)
        bytes[44] = 6
        bytes[45] = 1
        bytes[165] = 1
        bytes.append(contentsOf: [6, 0, 1, 0, 2])
        let provider = SnapshotProvider(address: destination,
                                        account: SolanaAccountData(owner: programs[4], data: bytes))
        let sdk = try client(provider)
        let token2022 = input(2, [1], [sender, vault, sender, destination, programs[0], programs[4]])
        let close = input(4, [9], [vault, sender, sender])
        let tx = try await sdk.preview([token2022, close], options: .init(signer: sender))
        XCTAssertEqual(tx.requiredAccounts, [destination])
        XCTAssertTrue(tx.warnings.contains {
            $0.instructionIndex == 0 && $0.diagnostic.code == "mint_frozen"
        })
        XCTAssertEqual(tx.summary?.hiddenIndices, [])
        let legacy = input(2, [1], [sender, vault, sender, destination, programs[0], programs[3]])
        let legacyPreview = try await sdk.preview([legacy])
        XCTAssertEqual(legacyPreview.requiredAccounts, [])
    }

    func testSelfTransfersAndCloseToAnotherSignerHaveWarnings() async throws {
        let checked = input(3, [12, 1, 0, 0, 0, 0, 0, 0, 0, 9], [vault, mint, vault, sender])
        let unchecked = input(4, [3, 1, 0, 0, 0, 0, 0, 0, 0], [vault, vault, sender])
        let close = input(3, [9], [vault, destination, destination])
        let tx = try await client().preview([checked, unchecked, close], options: .init(signer: sender))
        let selfTransfers = tx.warnings.filter { $0.diagnostic.code == "self_transfer" }
        XCTAssertEqual(selfTransfers.map { $0.instructionIndex }, [0, 1])
        XCTAssertTrue(tx.warnings.contains { $0.diagnostic.code == "recipient_not_signer" })
        for i in [0, 1] {
            guard case let .rendered(record) = tx.instructions[i] else { return XCTFail("No transfer") }
            XCTAssertNil(record.reliableSentence)
        }
    }

    func testAuthorityChangesUnlimitedApprovalsAndCpiGuardRemainVisible() async throws {
        let data = [UInt8](repeating: 255, count: 8)
        let steps = [
            input(3, [4] + data, [vault, destination, sender]),
            input(3, [6, 2, 1] + [UInt8](repeating: 7, count: 32), [vault, sender]),
            input(4, [34, 1], [vault, sender]),
            input(3, [45, 0], [vault, destination, sender])
        ]
        let preview = try await client().preview(steps)
        let codes = Set(preview.warnings.map { $0.diagnostic.code })
        for code in ["unlimited_approval", "authority_change", "cpi_guard_disabled",
                     "entire_balance", "recipient_not_authority"] {
            XCTAssertTrue(codes.contains(code), code)
        }
    }
}

private struct MintSnapshots: Decodable {
    let mints: [String: Mint]
    struct Mint: Decodable {
        let label: String
        let programAddress: String
        let dataBase64: String
    }
}

private actor SnapshotProvider: SolanaAccountDataProvider {
    let address: String
    let account: SolanaAccountData
    private(set) var requests = 0

    init(address: String, account: SolanaAccountData) {
        self.address = address
        self.account = account
    }

    func accountData(for address: String) async -> SolanaAccountData? {
        requests += 1
        return address == self.address ? account : nil
    }
}
