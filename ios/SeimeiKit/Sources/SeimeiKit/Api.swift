import Foundation

#if canImport(FoundationNetworking)
import FoundationNetworking
#endif

public enum ApiError: Error, Equatable {
    /// 401: no session, or an expired one.
    case unauthorized
    /// 421: the server's config names another origin.
    case wrongHost
    /// The server no longer knows this device.
    case unpaired
    /// A success that is not the JSON the call expects.
    case badAnswer
    /// Any other failure status, with the server's own words.
    case status(Int, String)
    case network(String)

    static func of(status: Int, body: Data) -> ApiError {
        switch status {
        case 401: return .unauthorized
        case 421: return .wrongHost
        default: return .status(status, text(body))
        }
    }

    /// The "error" of a JSON answer, else the start of the text.
    static func text(_ body: Data) -> String {
        let object = try? JSONSerialization.jsonObject(with: body) as? [String: Any]
        if let error = object?["error"] as? String {
            return error
        }
        return String(String(decoding: body, as: UTF8.self).prefix(200)).trimmingCharacters(in: .whitespacesAndNewlines)
    }
}

/// A POST the app sends: a path under the server and its JSON body.
public struct Post {
    public let path: String
    public let body: [String: Any]
}

/// The server's HTTP API as the app calls it: JSON both ways, with the bearer token once logged in.
public struct Api {
    public let server: String
    public let token: String?
    let session: URLSession

    public init(server: String, token: String? = nil, session: URLSession) {
        self.server = server
        self.token = token
        self.session = session
    }

    public func get(_ path: String) async throws -> [String: Any] {
        try await call(path, method: "GET", body: nil)
    }

    public func post(_ path: String, _ body: [String: Any] = [:]) async throws -> [String: Any] {
        try await call(path, method: "POST", body: body)
    }

    /// A path segment with all but the unreserved characters percent-encoded.
    public static func escape(_ segment: String) -> String {
        segment.addingPercentEncoding(withAllowedCharacters: unreserved) ?? segment
    }

    private static let unreserved = CharacterSet(
        charactersIn: "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-._~")

    private func call(_ path: String, method: String, body: [String: Any]?) async throws -> [String: Any] {
        guard let url = URL(string: server + "/" + path) else { throw ApiError.network("Not an address: \(path)") }
        var request = URLRequest(url: url, timeoutInterval: 30)
        request.httpMethod = method
        if let token {
            request.setValue("Bearer " + token, forHTTPHeaderField: "Authorization")
        }
        if let body {
            // The server takes only JSON in a POST, an empty body included.
            request.setValue("application/json", forHTTPHeaderField: "Content-Type")
            request.httpBody = try JSONSerialization.data(withJSONObject: body)
        }
        let (status, data) = try await send(request)
        guard (200..<300).contains(status) else { throw ApiError.of(status: status, body: data) }
        guard let object = try? JSONSerialization.jsonObject(with: data) as? [String: Any] else {
            throw ApiError.badAnswer
        }
        return object
    }

    private func send(_ request: URLRequest) async throws -> (Int, Data) {
        try await withCheckedThrowingContinuation { done in
            let task = session.dataTask(with: request) { data, response, error in
                if let error {
                    done.resume(throwing: ApiError.network(error.localizedDescription))
                } else if let http = response as? HTTPURLResponse {
                    done.resume(returning: (http.statusCode, data ?? Data()))
                } else {
                    done.resume(throwing: ApiError.network("No answer"))
                }
            }
            task.resume()
        }
    }
}
