import Foundation
import LocalAuthentication
import Observation
import SeimeiKit
import SwiftUI
import UIKit
import UserNotifications

/// Back after this long in the background, the app locks and asks for Face ID again.
private let lockAfter: TimeInterval = 5 * 60

/// What a notification's action sends once the app is unlocked.
struct Answer {
    let post: Post
    /// What the user is told when it does not land.
    let failed: String
}

/// The app's state: the pairing in UserDefaults, the session token in memory only.
@MainActor
@Observable
final class Model {
    static let shared = Model()

    enum Phase {
        case unpaired, locked, open
    }

    private(set) var phase: Phase
    private(set) var server: String
    private(set) var name: String
    private(set) var faceID: Bool
    private(set) var token: String?
    private(set) var busy = false
    var error: String?
    /// A notification's answer that did not land, shown over the page.
    var notice: String?
    /// Drives the notice's alert: dismissing it clears the notice.
    var noticeShown: Bool {
        get { notice != nil }
        set {
            if !newValue {
                notice = nil
            }
        }
    }
    /// False in the background: the page goes blank, so its stream no longer holds this phone's notifications.
    private(set) var shown = true
    /// Where the page opens: a side thread after a tap on its notification.
    private(set) var link = ""

    private var device: String?
    private var pending: [Answer] = []
    /// When the app left the screen; distant past at launch, so the first time on screen unlocks.
    private var away: Date? = .distantPast
    private let http = URLSession(configuration: .ephemeral)

    private init() {
        let defaults = UserDefaults.standard
        let device = defaults.string(forKey: "device")
        self.device = device
        server = defaults.string(forKey: "server") ?? ""
        name = defaults.string(forKey: "name") ?? ""
        faceID = defaults.object(forKey: "faceID") as? Bool ?? true
        phase = device == nil ? .unpaired : .locked
    }

    static var canFaceID: Bool {
        LAContext().canEvaluatePolicy(.deviceOwnerAuthenticationWithBiometrics, error: nil)
    }

    private var api: Api {
        Api(server: server, token: token, session: http)
    }

    func scene(_ scene: ScenePhase) {
        switch scene {
        case .background:
            away = Date()
            shown = false
            link = ""
        case .active:
            shown = true
            UNUserNotificationCenter.current().removeAllDeliveredNotifications()
            guard away != nil else { return }
            lockIfStale()
            away = nil
            unlock()
        default:
            break
        }
    }

    private func lockIfStale() {
        if phase == .open, let since = away, Date().timeIntervalSince(since) > lockAfter {
            lock()
        }
    }

    func pair(server typed: String, code: String, name: String, faceID: Bool) {
        guard !busy else { return }
        let origin: String
        do {
            origin = try Server.normalize(typed)
        } catch {
            self.error = (error as? Server.Refusal)?.why
            return
        }
        if PairCode.normalize(code).isEmpty {
            error = "Type the pairing code"
            return
        }
        if faceID && !Model.canFaceID {
            error = "Set up Face ID on this iPhone first, or turn off Unlock with Face ID."
            return
        }
        error = nil
        busy = true
        Task {
            let place = Server.shown(origin)
            let pairing = Pairing(api: Api(server: origin, session: http))
            do {
                try await pairing.hello()
            } catch {
                busy = false
                switch error as? ApiError {
                case .wrongHost:
                    self.error =
                        "\(place) is seimei, but its config.toml gives another address as origin. Use that one."
                case .network:
                    self.error = "Couldn't reach \(place)"
                default:
                    self.error = "\(place) answers, but it isn't seimei"
                }
                return
            }
            do {
                let key = try PhoneKey.create(faceID: faceID)
                let device = try await pairing.claim(code: code, name: name, key: key)
                remember(server: origin, device: device, name: name, faceID: faceID)
            } catch {
                PhoneKey.delete()
                busy = false
                switch error as? ApiError {
                case .unauthorized:
                    self.error = "Wrong or expired code"
                case .network:
                    self.error = "Couldn't reach \(place)"
                case .status(_, let said):
                    self.error = "The server said: \(said)"
                case nil:
                    self.error = "Couldn't make this iPhone's key: \(error.localizedDescription)"
                default:
                    self.error = "The server's answer made no sense. Is this seimei?"
                }
                return
            }
            busy = false
            phase = .locked
            unlock()
        }
    }

    /// Logs in with the device key; with Face ID on, signing the server's challenge is what asks for it.
    func unlock() {
        guard phase == .locked, !busy, let device else { return }
        // The Keychain may be shut in the background, and a missing key would unpair; the next time on screen tries.
        guard UIApplication.shared.applicationState != .background else { return }
        guard let key = PhoneKey.load() else {
            forget(why: "This iPhone's key is gone. Pair it again with a new code.")
            return
        }
        error = nil
        busy = true
        Task {
            do {
                token = try await Pairing(api: api).login(device: device, key: key)
                busy = false
                phase = .open
                registerPush()
                sendPending()
            } catch {
                busy = false
                switch error as? ApiError {
                case .unpaired:
                    forget(why: "This iPhone was unpaired on the server. Pair it again with a new code.")
                case .network:
                    self.error = "Couldn't reach \(Server.shown(server))"
                case nil:
                    self.error =
                        "Face ID didn't unlock the key. If Face ID changed since pairing, unpair and pair again."
                default:
                    self.error = "Login failed. Try again, or unpair and pair again."
                }
            }
        }
    }

    /// Ends the session on the server too: the page and its cookie go with the web view.
    private func lock() {
        if let token {
            let old = Api(server: server, token: token, session: http)
            // When this does not land, the session expires on its own; nothing on the phone holds it any more.
            Task { _ = try? await old.post("api/auth/logout") }
        }
        token = nil
        phase = .locked
    }

    private func relogin() {
        lock()
        unlock()
    }

    /// After each page load: an expired session logs in again, where the page itself would show its login screen.
    func checkSession() {
        guard phase == .open, let token else { return }
        Task {
            do {
                _ = try await api.get("api/auth/me")
            } catch ApiError.unauthorized {
                if self.token == token {
                    relogin()
                }
            } catch {
                // Offline: the page says so itself.
            }
        }
    }

    /// Unpairs from the lock screen. The server forgets the device when a login still works; the phone forgets it all.
    func unpair() {
        guard !busy else { return }
        guard let device, let key = PhoneKey.load() else {
            forget(why: nil)
            return
        }
        busy = true
        Task {
            if let token = try? await Pairing(api: api).login(device: device, key: key) {
                let own = Api(server: server, token: token, session: http)
                _ = try? await own.post("api/devices/\(Api.escape(device))/revoke")
            }
            busy = false
            forget(why: nil)
        }
    }

    private func forget(why: String?) {
        PhoneKey.delete()
        remember(server: server, device: nil, name: name, faceID: faceID)
        token = nil
        pending = []
        phase = .unpaired
        error = why
        UNUserNotificationCenter.current().removeAllDeliveredNotifications()
    }

    private func remember(server: String, device: String?, name: String, faceID: Bool) {
        self.server = server
        self.device = device
        self.name = name
        self.faceID = faceID
        let defaults = UserDefaults.standard
        defaults.set(server, forKey: "server")
        defaults.set(device, forKey: "device")
        defaults.set(name, forKey: "name")
        defaults.set(faceID, forKey: "faceID")
    }

    private func registerPush() {
        // The system asks the user only the first time; later calls return that answer.
        UNUserNotificationCenter.current().requestAuthorization(options: [.alert, .sound]) { _, _ in }
        UIApplication.shared.registerForRemoteNotifications()
    }

    /// The APNs token, which comes after each login's registration.
    func pushToken(_ deviceToken: Data) {
        guard phase == .open else { return }
        // A debug build is signed for the APNs sandbox; Xcode signs an App Store or Ad Hoc export for production.
        #if DEBUG
        let sandbox = true
        #else
        let sandbox = false
        #endif
        let body = PushNote.registration(deviceToken: deviceToken, sandbox: sandbox)
        Task {
            // On failure the server keeps the last token it had; the next login sends it again.
            _ = try? await api.post("api/devices/push", body)
        }
    }

    /// An action on a notification: Allow or Deny on a card, a reply, or a tap.
    func act(on note: PushNote, action: String, text: String?) {
        switch action {
        case "allow", "deny":
            guard let post = note.decision(action == "allow") else { return }
            answer(Answer(post: post, failed: "Couldn't send your answer. Answer the card on the page."))
        case "reply":
            let said = (text ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
            if !said.isEmpty {
                answer(Answer(post: note.replyRequest(text: said), failed: "Couldn't send your reply: \(said)"))
            }
        default:
            link = note.link
        }
    }

    /// While the app is locked a notification's answer waits for the next login, so it never skips the lock.
    private func answer(_ answer: Answer) {
        guard phase != .unpaired else { return }
        lockIfStale()
        pending.append(answer)
        if phase == .open {
            sendPending()
        } else if UIApplication.shared.applicationState == .active {
            unlock()
        }
    }

    /// Sends the answers that waited; a card settled meanwhile (409) counts as answered.
    private func sendPending() {
        guard phase == .open, !pending.isEmpty else { return }
        let list = pending
        pending = []
        Task {
            for (i, answer) in list.enumerated() {
                do {
                    _ = try await api.post(answer.post.path, answer.post.body)
                } catch ApiError.status(409, _) {
                    continue
                } catch ApiError.unauthorized {
                    pending.append(contentsOf: list[i...])
                    relogin()
                    return
                } catch {
                    notice = answer.failed
                }
            }
        }
    }
}
