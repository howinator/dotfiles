import Foundation
import Security

struct Pane: Identifiable, Decodable {
    let id: String
    let name: String
    let state: String
    let host: String
}

struct DropError: LocalizedError {
    let errorDescription: String?
    init(_ text: String) { errorDescription = text }
}

final class Bridge: NSObject, URLSessionTaskDelegate, @unchecked Sendable {
    static let shared = Bridge()
    private let host = Bundle.main.object(forInfoDictionaryKey: "RexHost") as? String ?? ""
    private lazy var session = URLSession(configuration: .ephemeral, delegate: self, delegateQueue: nil)
    private var key: [String: Any] {
        [kSecClass as String: kSecClassGenericPassword,
         kSecAttrService as String: "RexDrop",
         kSecAttrAccount as String: host,
         kSecAttrAccessGroup as String: Bundle.main.object(forInfoDictionaryKey: "RexGroup") as? String ?? ""]
    }

    private var token: String? {
        var query = key
        query[kSecReturnData as String] = true
        var result: CFTypeRef?
        guard SecItemCopyMatching(query as CFDictionary, &result) == errSecSuccess,
              let bytes = result as? Data else { return nil }
        return String(data: bytes, encoding: .utf8)
    }

    var paired: Bool { token != nil }

    func pair(code: String) async throws {
        var bytes = [UInt8](repeating: 0, count: 32)
        guard SecRandomCopyBytes(kSecRandomDefault, 32, &bytes) == errSecSuccess else {
            throw DropError("Couldn’t create a device key.")
        }
        let credential = bytes.map { String(format: "%02x", $0) }.joined()
        let body = try JSONEncoder().encode(["code": code])
        _ = try await request("pair", pairing: (credential, body))
        var item = key
        item[kSecValueData as String] = Data(credential.utf8)
        item[kSecAttrAccessible as String] = kSecAttrAccessibleWhenUnlockedThisDeviceOnly
        SecItemDelete(key as CFDictionary)
        guard SecItemAdd(item as CFDictionary, nil) == errSecSuccess else {
            throw DropError("Couldn’t save the device key. Generate a new code and retry.")
        }
    }

    func urlSession(_ session: URLSession, task: URLSessionTask, willPerformHTTPRedirection response: HTTPURLResponse,
                    newRequest request: URLRequest, completionHandler: @escaping (URLRequest?) -> Void) {
        completionHandler(nil)
    }

    private func request(_ route: String, file: URL? = nil, pairing: (String, Data)? = nil) async throws -> Data {
        guard !host.isEmpty, let url = URL(string: "https://\(host)/v1/\(route)"),
              url.host == host, let credential = pairing?.0 ?? token else {
            throw DropError("Open RexDrop and pair this device first.")
        }
        var request = URLRequest(url: url, timeoutInterval: file == nil ? 12 : 90)
        request.setValue("Bearer " + credential, forHTTPHeaderField: "Authorization")
        let result: (Data, URLResponse)
        if let file {
            request.httpMethod = "POST"
            request.setValue("application/octet-stream", forHTTPHeaderField: "Content-Type")
            result = try await session.upload(for: request, fromFile: file)
        } else {
            if let pairing {
                request.httpMethod = "POST"
                request.setValue("application/json", forHTTPHeaderField: "Content-Type")
                request.httpBody = pairing.1
            }
            result = try await session.data(for: request)
        }
        guard let response = result.1 as? HTTPURLResponse, response.statusCode == 200 else {
            if (result.1 as? HTTPURLResponse)?.statusCode == 401 && pairing == nil {
                SecItemDelete(key as CFDictionary)
            }
            throw DropError(String(decoding: result.0.prefix(180), as: UTF8.self))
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
