import Foundation
import CryptoKit
import Security

struct Pane: Identifiable, Decodable {
    let id: String
    let name: String
    let state: String
}

struct DropError: LocalizedError {
    let errorDescription: String?
    init(_ text: String) { errorDescription = text }
}

final class Bridge: NSObject, URLSessionDelegate, URLSessionTaskDelegate, @unchecked Sendable {
    static let shared = Bridge()
    private let host = Bundle.main.object(forInfoDictionaryKey: "RexHost") as? String ?? ""
    private let pin = Bundle.main.object(forInfoDictionaryKey: "RexPin") as? String ?? ""
    private lazy var session: URLSession = {
        let config = URLSessionConfiguration.ephemeral
        config.tlsMinimumSupportedProtocolVersion = .TLSv12
        return URLSession(configuration: config, delegate: self, delegateQueue: nil)
    }()

    func urlSession(_ session: URLSession, didReceive challenge: URLAuthenticationChallenge,
                    completionHandler: @escaping (URLSession.AuthChallengeDisposition, URLCredential?) -> Void) {
        guard challenge.protectionSpace.protocol == "https",
              challenge.protectionSpace.host == host,
              let trust = challenge.protectionSpace.serverTrust,
              let leaf = (SecTrustCopyCertificateChain(trust) as? [SecCertificate])?.first,
              SHA256.hash(data: SecCertificateCopyData(leaf) as Data).map({ String(format: "%02x", $0) }).joined() == pin,
              SecTrustSetAnchorCertificates(trust, [leaf] as CFArray) == errSecSuccess,
              SecTrustEvaluateWithError(trust, nil) else {
            completionHandler(.cancelAuthenticationChallenge, nil)
            return
        }
        completionHandler(.useCredential, URLCredential(trust: trust))
    }

    func urlSession(_ session: URLSession, task: URLSessionTask, willPerformHTTPRedirection response: HTTPURLResponse,
                    newRequest request: URLRequest, completionHandler: @escaping (URLRequest?) -> Void) {
        completionHandler(nil)
    }

    private func request(_ route: String, file: URL? = nil) async throws -> Data {
        guard !host.isEmpty, pin.count == 64, let url = URL(string: "https://\(host):47831/\(route)") else {
            throw DropError("This build isn’t paired with a Mac.")
        }
        var request = URLRequest(url: url, timeoutInterval: file == nil ? 10 : 90)
        request.setValue("1", forHTTPHeaderField: "X-RexDrop")
        let result: (Data, URLResponse)
        if let file {
            request.httpMethod = "POST"
            request.setValue("application/octet-stream", forHTTPHeaderField: "Content-Type")
            result = try await session.upload(for: request, fromFile: file)
        } else {
            result = try await session.data(for: request)
        }
        guard let response = result.1 as? HTTPURLResponse, response.statusCode == 200 else {
            throw DropError(String(decoding: result.0, as: UTF8.self))
        }
        return result.0
    }

    func panes() async throws -> [Pane] {
        try await JSONDecoder().decode([Pane].self, from: request("panes"))
    }

    func send(_ file: URL, to pane: Pane, transfer: UUID) async throws -> String {
        let data = try await request("drop/\(pane.id)/\(transfer.uuidString.lowercased())", file: file)
        return String(decoding: data, as: UTF8.self)
    }
}
