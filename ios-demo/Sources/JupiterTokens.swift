import CryptoKit
import Foundation
import ImageIO

/// A mainnet-only, keyless client. Results contain presentation hints, never
/// transaction bytes or token-account state. Failures leave the review usable.
actor JupiterTokens {
    typealias Fetch = @Sendable (URL, Int) async throws -> Data
    static let shared = JupiterTokens(directory: FileManager.default.urls(for: .cachesDirectory, in: .userDomainMask)
        .first?.appendingPathComponent("mainnet-tokens-v1", isDirectory: true))

    private struct Entry: Codable {
        let fetched: Date
        let token: JupiterToken?
        func fresh(_ now: Date) -> Bool {
            let age = now.timeIntervalSince(fetched)
            return age >= 0 && age < (token == nil ? 300 : 3600)
        }
    }

    private struct ResultRow: Decodable {
        let value: JupiterToken?
        init(from decoder: Decoder) { value = try? JupiterToken(from: decoder) }
    }

    private let directory: URL?
    private let fetch: Fetch
    private let spacing: TimeInterval
    private let now: @Sendable () -> Date
    private var entries: [String: Entry] = [:]
    private var active: Task<Void, Never>?
    private var nextRequest = Date.distantPast
    private var images: [URL: Task<CGImage?, Never>] = [:]
    private let thumbnails = NSCache<NSURL, CGImage>()

    init(directory: URL?, spacing: TimeInterval = 2.1, now: @escaping @Sendable () -> Date = { Date() },
         fetch: @escaping Fetch = { try await TokenHTTP.get($0, limit: $1) }) {
        self.directory = directory
        thumbnails.countLimit = 64
        self.spacing = spacing
        self.now = now
        self.fetch = fetch
        guard let directory else { return }
        try? FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        if let data = try? Data(contentsOf: directory.appendingPathComponent("tokens.json")),
           data.count <= 512_000,
           let saved = try? JSONDecoder().decode([String: Entry].self, from: data) {
            entries = saved.filter { key, entry in
                entry.fresh(now()) && InspectRequest.validAddress(key)
                    && (entry.token == nil || entry.token?.id == key)
            }
        }
    }

    func lookup(_ mints: Set<String>, online: Bool) async -> ReviewTokens {
        let keys = mints.filter(InspectRequest.validAddress)
        guard !keys.isEmpty else { return ReviewTokens() }
        if online {
            // Serialize overlapping batches and recheck the cache after a
            // concurrent caller finishes. A failed request is never a miss.
            while let pending = active { await pending.value }
            let missing = keys.filter { entries[$0]?.fresh(now()) != true }.sorted()
            if !missing.isEmpty, !Task.isCancelled {
                let task = Task { await self.refresh(missing) }
                active = task
                await task.value
            }
        }
        let current = now()
        return ReviewTokens(keys.compactMap { key in
            if let entry = entries[key], entry.fresh(current) {
                var token = entry.token?.display()
                token?.onlineIcon = online
                return token
            }
            // A live request must never revive a badge from a bundled
            // example when a listing expires or the service is unreachable.
            return nil
        })
    }

    private func refresh(_ missing: [String]) async {
        defer { active = nil }
        // Keep GET URLs short even for unusual multi-route transactions.
        for start in stride(from: 0, to: missing.count, by: 40) {
            let batch = Set(missing[start..<min(start + 40, missing.count)])
            let query = batch.sorted().joined(separator: ",")
            guard let url = URL(string: "https://api.jup.ag/tokens/v2/search?query=" + query) else { return }
            do {
                let delay = min(spacing, nextRequest.timeIntervalSince(now()))
                if delay > 0 { try await Task.sleep(nanoseconds: UInt64(delay * 1_000_000_000)) }
                nextRequest = now().addingTimeInterval(spacing)
                let data = try await fetch(url, 512_000)
                let rows = try JSONDecoder().decode([ResultRow].self, from: data).compactMap(\.value)
                let matches = Dictionary(grouping: rows.filter { batch.contains($0.id) }, by: \.id)
                let current = now()
                for key in batch {
                    let found = matches[key] ?? []
                    let token = found.count == 1 && found[0].display() != nil ? found[0] : nil
                    entries[key] = Entry(fetched: current, token: token)
                }
                persist(current)
            } catch { return }
        }
    }

    private func persist(_ current: Date) {
        entries = entries.filter { $0.value.fresh(current) }
        if entries.count > 256 {
            let oldest = entries.sorted { $0.value.fetched < $1.value.fetched }.prefix(entries.count - 256)
            for entry in oldest { entries.removeValue(forKey: entry.key) }
        }
        guard let directory, let data = try? JSONEncoder().encode(entries) else { return }
        try? data.write(to: directory.appendingPathComponent("tokens.json"), options: .atomic)
        let keep = Set(entries.values.compactMap { $0.token?.display()?.metadata.iconURL?.lastPathComponent })
        for file in (try? FileManager.default.contentsOfDirectory(at: directory, includingPropertiesForKeys: nil)) ?? []
            where file.pathExtension == "webp" && !keep.contains(file.lastPathComponent) {
            try? FileManager.default.removeItem(at: file)
        }
    }

    func icon(_ url: URL, online: Bool) async -> CGImage? {
        guard JupiterToken.iconURL(url.absoluteString) == url else { return nil }
        if let cached = thumbnails.object(forKey: url as NSURL) { return cached }
        let file = directory?.appendingPathComponent(url.lastPathComponent)
        let bundled = Bundle.main.url(forResource: url.lastPathComponent, withExtension: nil,
                                      subdirectory: "TokenExamples")
        if let local = bundled ?? file, let data = try? Data(contentsOf: local),
           let image = Self.thumbnail(data, url: url) {
            thumbnails.setObject(image, forKey: url as NSURL)
            return image
        }
        guard online, !Task.isCancelled else { return nil }
        if let task = images[url] { return await task.value }
        let task = Task<CGImage?, Never> { [fetch] in
            guard let data = try? await fetch(url, 262_144),
                  let image = Self.thumbnail(data, url: url) else { return nil }
            if let file { try? data.write(to: file, options: .atomic) }
            return image
        }
        images[url] = task
        let image = await task.value
        images[url] = nil
        if let image { thumbnails.setObject(image, forKey: url as NSURL) }
        return image
    }

    private static func thumbnail(_ data: Data, url: URL) -> CGImage? {
        guard data.count <= 262_144, data.starts(with: "RIFF".utf8),
              data.dropFirst(8).starts(with: "WEBP".utf8),
              SHA256.hash(data: data).map({ String(format: "%02x", $0) }).joined()
                == url.deletingPathExtension().lastPathComponent.lowercased(),
              let source = CGImageSourceCreateWithData(data as CFData, nil),
              CGImageSourceGetCount(source) == 1,
              let info = CGImageSourceCopyPropertiesAtIndex(source, 0, nil) as? [CFString: Any],
              let width = info[kCGImagePropertyPixelWidth] as? Int, (1...4096).contains(width),
              let height = info[kCGImagePropertyPixelHeight] as? Int, (1...4096).contains(height)
        else { return nil }
        return CGImageSourceCreateThumbnailAtIndex(source, 0, [
            kCGImageSourceCreateThumbnailFromImageAlways: true,
            kCGImageSourceThumbnailMaxPixelSize: 144,
            kCGImageSourceShouldCacheImmediately: true,
        ] as CFDictionary)
    }
}

private enum TokenHTTP {
    private final class NoRedirect: NSObject, URLSessionTaskDelegate {
        func urlSession(_ session: URLSession, task: URLSessionTask,
                        willPerformHTTPRedirection response: HTTPURLResponse,
                        newRequest request: URLRequest,
                        completionHandler: @escaping (URLRequest?) -> Void) {
            completionHandler(nil)
        }
    }

    private static let session: URLSession = {
        let config = URLSessionConfiguration.ephemeral
        config.httpCookieStorage = nil
        config.urlCache = nil
        config.urlCredentialStorage = nil
        config.timeoutIntervalForRequest = 5
        config.timeoutIntervalForResource = 8
        return URLSession(configuration: config, delegate: NoRedirect(), delegateQueue: nil)
    }()

    static func get(_ url: URL, limit: Int) async throws -> Data {
        let (bytes, response) = try await session.bytes(from: url)
        defer { bytes.task.cancel() }
        guard let http = response as? HTTPURLResponse, http.statusCode == 200,
              http.expectedContentLength <= limit else { throw URLError(.badServerResponse) }
        var body = Data()
        for try await byte in bytes {
            guard body.count < limit else { throw URLError(.dataLengthExceedsMaximum) }
            body.append(byte)
        }
        return body
    }
}
