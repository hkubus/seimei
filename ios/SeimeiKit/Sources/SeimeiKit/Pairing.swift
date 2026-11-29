import Foundation

/// The phone's identity: an EC P-256 key whose private half never leaves it.
public protocol DeviceKey {
    /// The public key as SubjectPublicKeyInfo DER.
    var publicKeyDER: Data { get }
    /// An ECDSA SHA-256 signature of the message, in ASN.1 DER.
    func sign(_ message: Data) throws -> Data
}

public enum PairCode {
    /// The code as the server compares it: upper case, letters and digits only.
    public static func normalize(_ typed: String) -> String {
        typed.uppercased().filter { $0.isASCII && ($0.isLetter || $0.isNumber) }
    }
}

/// Pairing and login with the device key, through the server's public device routes.
public struct Pairing {
    public let api: Api

    public init(api: Api) {
        self.api = api
    }

    /// Whether the address is a seimei server; it throws ApiError.wrongHost when its config names another origin.
    public func hello() async throws {
        let answer = try await api.get("api/hello")
        if answer["seimei"] == nil {
            throw ApiError.badAnswer
        }
    }

    /// Trades a pairing code and the key's public half for this device's id.
    public func claim(code: String, name: String, key: any DeviceKey) async throws -> String {
        let body: [String: Any] = [
            "code": PairCode.normalize(code),
            "name": name.trimmingCharacters(in: .whitespacesAndNewlines),
            "public_key": Base64URL.encode(key.publicKeyDER),
        ]
        let answer = try await api.post("api/devices/claim", body)
        guard let device = answer["device"] as? String, !device.isEmpty else { throw ApiError.badAnswer }
        return device
    }

    /// Signs the server's challenge (with Face ID on, the signature asks for it) and returns a 12-hour session token.
    /// It throws ApiError.unpaired once the server forgot the device.
    public func login(device: String, key: any DeviceKey) async throws -> String {
        let nonce: String
        do {
            let answer = try await api.post("api/devices/challenge", ["device": device])
            guard let n = answer["nonce"] as? String else { throw ApiError.badAnswer }
            nonce = n
        } catch ApiError.unauthorized {
            throw ApiError.unpaired
        }
        let signature = try key.sign(Pairing.loginMessage(nonce: nonce))
        let body = ["device": device, "nonce": nonce, "signature": Base64URL.encode(signature)]
        let answer = try await api.post("api/devices/login", body)
        guard let token = answer["token"] as? String, !token.isEmpty else { throw ApiError.badAnswer }
        return token
    }

    /// The bytes the key signs: a fixed line, then the nonce as the server sent it.
    public static func loginMessage(nonce: String) -> Data {
        Data(("seimei device login\n" + nonce).utf8)
    }
}
