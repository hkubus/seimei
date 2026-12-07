import Foundation

/// Compile-time metadata for this iOS build, compared against the server on connect.
enum AppInfo {
    /// Wire/UI protocol level implemented by this iOS build; matches the server's `CLIENT_PROTOCOL`.
    static let clientProtocol = 2

    /// Optional short git commit embedded in Info.plist (`SeimeiBuildCommit`) during Xcode builds.
    static let buildCommit: String? = {
        let raw = (Bundle.main.object(forInfoDictionaryKey: "SeimeiBuildCommit") as? String)?
            .trimmingCharacters(in: .whitespacesAndNewlines)
        return raw.flatMap { ($0.isEmpty || $0 == "unknown") ? nil : $0 }
    }()
}
