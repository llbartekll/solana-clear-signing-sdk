import Foundation
import SolanaClearsign

protocol SolanaRPCServing: Sendable {
    func transaction(signature: String) async throws -> RPCTransaction
    func account(address: String) async throws -> RPCResolvedAccount?
}

/// Resolves a catalog's RPC declaration to a concrete endpoint. Only public,
/// keyless endpoints are supported.
enum RPCEndpoint {
    static func url(for spec: RPCSpec) -> URL? {
        guard spec.kind == "public" else { return nil }
        return spec.endpoint.flatMap { URL(string: $0) }
    }
}

struct RecentActivity: Decodable, Sendable {
    let signature: String
    let blockTime: Int64?
    let slot: UInt64
    let err: JSONValue?
}

struct AccountSnapshot: Sendable {
    let slot: UInt64
    let accounts: [String: SolanaAccountData]
}

protocol SnapshotReader: Sendable {
    func snapshot(_ addresses: Set<String>, minSlot: UInt64) async throws -> AccountSnapshot
}

actor SolanaRPCClient: SolanaRPCServing, SnapshotReader {
    private let endpoint: URL
    private let session: URLSession

    init(endpoint: URL, session: URLSession = .shared) {
        self.endpoint = endpoint
        self.session = session
    }

    func recentSignatures(address: String) async throws -> [RecentActivity] {
        let response: RPCResponse<[RecentActivity]> = try await request(
            method: "getSignaturesForAddress",
            params: [address, ["limit": 10, "commitment": "finalized"]]
        )
        guard let rows = response.result else { throw SolanaRPCError.missingResult("getSignaturesForAddress") }
        return try rows.prefix(10).map {
            guard TransactionParser.validateSignature($0.signature) == $0.signature else {
                throw TransactionParserError.invalidSignature
            }
            return $0
        }
    }

    func transaction(signature: String) async throws -> RPCTransaction {
        let response: RPCResponse<RPCTransaction> = try await request(
            method: "getTransaction",
            params: [
                signature,
                [
                    "commitment": "finalized",
                    "encoding": "json",
                    "maxSupportedTransactionVersion": 1,
                ],
            ]
        )
        guard let result = response.result else {
            throw SolanaRPCError.transactionNotFound(signature)
        }
        return result
    }

    func account(address: String) async throws -> RPCResolvedAccount? {
        let response: RPCResponse<RPCAccountResult> = try await request(
            method: "getAccountInfo",
            params: [address, ["commitment": "finalized", "encoding": "base64"]]
        )
        guard let result = response.result else {
            throw SolanaRPCError.missingResult("getAccountInfo")
        }
        return result.value.map {
            RPCResolvedAccount(
                owner: $0.owner,
                data: $0.data.bytes,
                contextSlot: result.context.slot
            )
        }
    }

    func snapshot(_ addresses: Set<String>, minSlot: UInt64) async throws -> AccountSnapshot {
        struct Batch: Decodable {
            let context: RPCContext
            let value: [RPCAccountInfo?]
        }
        let keys = addresses.sorted()
        guard (1...100).contains(keys.count), keys.allSatisfy(InspectRequest.validAddress) else {
            throw SolanaRPCError.missingResult("invalid account request")
        }
        let response: RPCResponse<Batch> = try await request(
            method: "getMultipleAccounts",
            params: [keys, ["commitment": "finalized", "encoding": "base64", "minContextSlot": minSlot,
                            "dataSlice": ["offset": 0, "length": 8249]]]
        )
        guard let batch = response.result, batch.value.count == keys.count, batch.context.slot >= minSlot else {
            throw SolanaRPCError.missingResult("getMultipleAccounts")
        }
        var values = [String: SolanaAccountData]()
        for (key, value) in zip(keys, batch.value) {
            guard let value else { continue }
            // Full ALTs occupy at most 56 + 256 * 32 bytes. Request one
            // extra byte so oversized arbitrary accounts cannot look complete.
            guard value.executable == false, value.data.bytes.count <= 8248,
                  value.space == nil || value.space == value.data.bytes.count else {
                throw SolanaRPCError.missingResult("invalid data account")
            }
            values[key] = SolanaAccountData(owner: value.owner, data: value.data.bytes)
        }
        return AccountSnapshot(slot: batch.context.slot, accounts: values)
    }

    /// Called only from the confirmation button. The packet has all its
    /// signature slots cleared before it enters the RPC layer.
    func simulate(_ packet: SimulationPacket, minSlot: UInt64) async throws -> RPCSimulation {
        let response: RPCResponse<RPCSimulation> = try await request(
            method: "simulateTransaction",
            params: [packet.unsigned.base64EncodedString(),
                     ["encoding": "base64", "commitment": "confirmed", "minContextSlot": minSlot,
                      "replaceRecentBlockhash": true, "sigVerify": false]]
        )
        guard let result = response.result, result.context.slot >= minSlot else {
            throw SolanaRPCError.missingResult("simulateTransaction")
        }
        return result
    }

    private func request<Result: Decodable>(
        method: String,
        params: [Any]
    ) async throws -> RPCResponse<Result> {
        var request = URLRequest(url: endpoint)
        request.httpMethod = "POST"
        request.setValue("application/json", forHTTPHeaderField: "Content-Type")
        request.timeoutInterval = 20
        request.httpBody = try JSONSerialization.data(withJSONObject: [
            "jsonrpc": "2.0",
            "id": 1,
            "method": method,
            "params": params,
        ])
        let (data, response) = try await session.data(for: request)
        guard let http = response as? HTTPURLResponse, 200 ..< 300 ~= http.statusCode else {
            throw SolanaRPCError.httpStatus((response as? HTTPURLResponse)?.statusCode ?? -1)
        }
        let decoded = try JSONDecoder().decode(RPCResponse<Result>.self, from: data)
        if let error = decoded.error {
            throw SolanaRPCError.server(code: error.code, message: error.message)
        }
        return decoded
    }
}

enum SolanaRPCError: Error, LocalizedError, Equatable {
    case httpStatus(Int)
    case server(code: Int, message: String)
    case missingResult(String)
    case transactionNotFound(String)

    var errorDescription: String? {
        switch self {
        case let .httpStatus(status):
            return "RPC returned HTTP \(status)."
        case let .server(code, message):
            return "RPC error \(code): \(message)"
        case let .missingResult(method):
            return "RPC returned no result for \(method)."
        case let .transactionNotFound(signature):
            return "Transaction \(signature) was not found."
        }
    }
}

struct RPCResponse<Result: Decodable>: Decodable {
    let result: Result?
    let error: RPCServerError?
}

struct RPCServerError: Decodable {
    let code: Int
    let message: String
}

struct RPCTransaction: Decodable, Sendable {
    let slot: UInt64
    let blockTime: Int64?
    let meta: RPCTransactionMeta
    let transaction: RPCTransactionContainer
    let version: RPCTransactionVersion
}

struct RPCTransactionMeta: Decodable, Sendable {
    let err: JSONValue?
    let loadedAddresses: RPCLoadedAddresses?
    let innerInstructions: [RPCInnerInstructionGroup]?
    var preTokenBalances: [RPCTokenBalance]?
    var postTokenBalances: [RPCTokenBalance]?
    var preBalances: [UInt64]?
    var postBalances: [UInt64]?
    var fee: UInt64?
}

struct RPCTokenBalance: Decodable, Sendable {
    struct Amount: Decodable, Sendable {
        let amount: String
        let decimals: UInt8
    }
    let accountIndex: Int
    let mint: String
    let owner: String?
    let programId: String?
    let uiTokenAmount: Amount
}

extension RPCTransactionMeta {
    private enum Field: CodingKey {
        case err, loadedAddresses, innerInstructions, preTokenBalances, postTokenBalances
        case preBalances, postBalances, fee
    }

    init(from decoder: Decoder) throws {
        let fields = try decoder.container(keyedBy: Field.self)
        // Missing execution status cannot establish success.
        err = try fields.decodeNil(forKey: .err) ? nil : fields.decode(JSONValue.self, forKey: .err)
        loadedAddresses = try fields.decodeIfPresent(RPCLoadedAddresses.self, forKey: .loadedAddresses)
        innerInstructions = try fields.decodeIfPresent([RPCInnerInstructionGroup].self, forKey: .innerInstructions)
        preTokenBalances = try fields.decodeIfPresent([RPCTokenBalance].self, forKey: .preTokenBalances)
        postTokenBalances = try fields.decodeIfPresent([RPCTokenBalance].self, forKey: .postTokenBalances)
        preBalances = try fields.decodeIfPresent([UInt64].self, forKey: .preBalances)
        postBalances = try fields.decodeIfPresent([UInt64].self, forKey: .postBalances)
        fee = try fields.decodeIfPresent(UInt64.self, forKey: .fee)
    }
}

struct RPCSimulation: Decodable, Sendable {
    let context: RPCContext
    let value: RPCTransactionMeta
}

struct RPCLoadedAddresses: Decodable, Sendable {
    let writable: [String]
    let readonly: [String]
}

struct RPCInnerInstructionGroup: Decodable, Sendable {
    let index: Int
}

struct RPCTransactionContainer: Decodable, Sendable {
    let message: RPCMessage
    let signatures: [String]
}

struct RPCMessage: Decodable, Sendable {
    let accountKeys: [String]
    let header: RPCMessageHeader
    let instructions: [RPCCompiledInstruction]
    var transactionConfig: RPCConfig?
}

struct RPCConfig: Decodable, Sendable {
    let priorityFee: UInt64?
}

struct RPCMessageHeader: Decodable, Sendable {
    let numReadonlySignedAccounts: Int
    let numReadonlyUnsignedAccounts: Int
    let numRequiredSignatures: Int
}

struct RPCCompiledInstruction: Decodable, Sendable {
    let accounts: [Int]
    let data: String
    let programIdIndex: Int
}

enum RPCTransactionVersion: Decodable, Sendable, Equatable {
    case legacy
    case numbered(Int)

    init(from decoder: Decoder) throws {
        let container = try decoder.singleValueContainer()
        if let number = try? container.decode(Int.self) {
            guard number == 0 || number == 1 else {
                throw DecodingError.dataCorruptedError(
                    in: container,
                    debugDescription: "Only legacy, v0 and v1 transactions are supported"
                )
            }
            self = .numbered(number)
        } else {
            guard try container.decode(String.self) == "legacy" else {
                throw DecodingError.dataCorruptedError(
                    in: container,
                    debugDescription: "Only legacy, v0 and v1 transactions are supported"
                )
            }
            self = .legacy
        }
    }

    var displayName: String {
        switch self {
        case .legacy: return "Legacy"
        case let .numbered(number): return "v\(number)"
        }
    }
}

struct RPCAccountResult: Decodable, Sendable {
    let context: RPCContext
    let value: RPCAccountInfo?
}

struct RPCContext: Decodable, Sendable {
    let slot: UInt64
}

struct RPCAccountInfo: Decodable, Sendable {
    var executable: Bool?
    var space: Int?
    let data: RPCBase64Data
    let owner: String
}

struct RPCResolvedAccount: Sendable, Equatable {
    let owner: String
    let data: Data
    let contextSlot: UInt64
}

struct RPCBase64Data: Decodable, Sendable {
    let bytes: Data

    init(from decoder: Decoder) throws {
        var container = try decoder.unkeyedContainer()
        let encoded = try container.decode(String.self)
        let encoding = try container.decode(String.self)
        guard encoding == "base64", let bytes = Data(base64Encoded: encoded) else {
            throw DecodingError.dataCorruptedError(
                in: container,
                debugDescription: "Expected [base64, base64] account data"
            )
        }
        self.bytes = bytes
    }
}

enum JSONValue: Decodable, Sendable {
    case bool(Bool)
    case number(Double)
    case string(String)
    case array([JSONValue])
    case object([String: JSONValue])

    init(from decoder: Decoder) throws {
        let container = try decoder.singleValueContainer()
        if let value = try? container.decode(Bool.self) { self = .bool(value) }
        else if let value = try? container.decode(Double.self) { self = .number(value) }
        else if let value = try? container.decode(String.self) { self = .string(value) }
        else if let value = try? container.decode([JSONValue].self) { self = .array(value) }
        else { self = .object(try container.decode([String: JSONValue].self)) }
    }
}
