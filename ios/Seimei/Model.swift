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

/// Top-level native destinations in the app's navigation drawer.
enum Destination: Hashable {
    case chat
    case trajectory
    case agents
    case threads
    case tasks
    case search
    case usage
    case watches
    case settings
}

/// Pushed detail route inside the main navigation stack.
enum DetailRoute: Hashable {
    case thread(String)
    case worker(String)
}

/// A pending outgoing message before the server echoes it back on the stream.
struct PendingMessage: Identifiable, Equatable {
    let id: String
    let text: String
    var failed = false
}

/// The app's state: pairing in UserDefaults, session token in memory, live SSE stream and native screen models.
@MainActor
@Observable
final class Model {
    static let shared = Model()

    enum Phase: Equatable {
        case unpaired, locked, open
    }

    // Auth & lifecycle
    private(set) var phase: Phase
    private(set) var server: String
    private(set) var name: String
    private(set) var brand: String
    private(set) var faceID: Bool
    private(set) var token: String?
    private(set) var busy = false
    var error: String?
    var notice: String?
    var noticeShown: Bool {
        get { notice != nil }
        set { if !newValue { notice = nil } }
    }

    // Navigation & appearance
    var destination: Destination = .chat
    var navPath: [DetailRoute] = []
    var themeId: String {
        didSet { UserDefaults.standard.set(themeId, forKey: "themeId") }
    }
    var theme: SeimeiTheme { SeimeiTheme.named(themeId) }

    // Live connection & dispatcher state
    private(set) var online = false
    private(set) var dispatcherConnected = false
    private(set) var dispatcherBusy = false
    private(set) var harness = ""
    private(set) var liveText = ""
    private(set) var liveLane = "c"

    // Chat & trajectory feeds
    private(set) var chatItems: [ChatItem] = []
    private(set) var trajectoryItems: [ChatItem] = []
    private(set) var pendingMessages: [PendingMessage] = []
    private(set) var hasOlder = false
    private(set) var loadingOlder = false
    private(set) var waitingApprovals = 0
    var replyTo: ReplyTo?

    // Live detail feed for an open side thread or shikigami worker
    private(set) var detailKind: String?
    private(set) var detailId: String?
    private(set) var detailItems: [ChatItem] = []
    private(set) var detailPending: [PendingMessage] = []
    private(set) var detailLoading = false

    // Secondary screens
    private(set) var workers: [WorkerInfo] = []
    private(set) var threads: [ThreadInfo] = []
    private(set) var tasks: [TaskItem] = []
    private(set) var watches: [WatchRule] = []
    private(set) var secrets: [SecretEntry] = []
    private(set) var usageJSON: [String: Any] = [:]
    private(set) var searchHits: [SearchHit] = []
    private(set) var searching = false

    // Internal stream & log state
    private var device: String?
    private var pendingAnswers: [Answer] = []
    private var away: Date? = .distantPast
    private let http = URLSession(configuration: .ephemeral)
    private var streamTask: Task<Void, Never>?
    private var rawEvents: [[String: Any]] = []
    private var lastEventId: Int64 = 0
    private var firstEventId: Int64 = 0
    private var chatLog = ChatLog(lane: "c")
    private var trajLog = ChatLog(lane: "t")
    private var asks = AsksTracker()
    private var detailLog = ChatLog(lane: "c")
    private var detailRawEvents: [[String: Any]] = []
    private var detailLastEventId: Int64 = 0
    private var detailGapAt: Int64 = 0

    private init() {
        let defaults = UserDefaults.standard
        let device = defaults.string(forKey: "device")
        self.device = device
        server = defaults.string(forKey: "server") ?? ""
        name = defaults.string(forKey: "name") ?? ""
        brand = Brand.normalize(defaults.string(forKey: "brand"))
        faceID = defaults.object(forKey: "faceID") as? Bool ?? true
        themeId = defaults.string(forKey: "themeId") ?? "catppuccin"
        phase = device == nil ? .unpaired : .locked
    }

    static var canFaceID: Bool {
        LAContext().canEvaluatePolicy(.deviceOwnerAuthenticationWithBiometrics, error: nil)
    }

    var api: Api {
        Api(server: server, token: token, session: http)
    }

    // MARK: - Scene lifecycle

    func scene(_ scene: ScenePhase) {
        switch scene {
        case .background:
            away = Date()
            stopStream()
            sendPresence(here: false)
        case .active:
            UNUserNotificationCenter.current().removeAllDeliveredNotifications()
            guard away != nil else { return }
            lockIfStale()
            away = nil
            if phase == .locked {
                unlock()
            } else if phase == .open {
                startStream()
            }
        default:
            break
        }
    }

    private func lockIfStale() {
        if phase == .open, let since = away, Date().timeIntervalSince(since) > lockAfter {
            lock()
        }
    }

    // MARK: - Pairing, Login, Lock, Unpair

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
            let serverBrand: String
            do {
                serverBrand = try await pairing.hello()
            } catch {
                busy = false
                switch error as? ApiError {
                case .wrongHost:
                    self.error =
                        "\(place) is \(brand), but its config.toml gives another address as origin. Use that one."
                case .network:
                    self.error = "Couldn't reach \(place)"
                default:
                    self.error = "\(place) answers, but it isn't \(brand)"
                }
                return
            }
            setBrand(serverBrand)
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
                    self.error = "The server's answer made no sense. Is this \(brand)?"
                }
                return
            }
            busy = false
            phase = .locked
            unlock()
        }
    }

    func unlock() {
        guard phase == .locked, !busy, let device else { return }
        guard UIApplication.shared.applicationState != .background else { return }
        guard let key = PhoneKey.load(brand: brand) else {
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
                sendPendingAnswers()
                startStream()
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

    func lock() {
        stopStream()
        if let token {
            let old = Api(server: server, token: token, session: http)
            Task { _ = try? await old.post("api/auth/logout") }
        }
        token = nil
        online = false
        phase = .locked
    }

    func unpair() {
        guard !busy else { return }
        stopStream()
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
        setBrand(nil)
        remember(server: server, device: nil, name: name, faceID: faceID)
        token = nil
        pendingAnswers = []
        rawEvents = []
        chatItems = []
        trajectoryItems = []
        detailKind = nil
        detailId = nil
        detailItems = []
        detailPending = []
        detailRawEvents = []
        detailLastEventId = 0
        detailGapAt = 0
        detailLoading = false
        navPath = []
        workers = []
        threads = []
        tasks = []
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

    private func setBrand(_ raw: String?) {
        let next = Brand.normalize(raw)
        if next != brand {
            brand = next
        }
        UserDefaults.standard.set(next, forKey: "brand")
    }

    // MARK: - Live SSE Stream & History

    func startStream() {
        guard phase == .open, token != nil else { return }
        stopStream()
        streamTask = Task { [weak self] in
            var backoff: UInt64 = 1
            while !Task.isCancelled {
                guard let self else { return }
                do {
                    try await self.loadHistory()
                    let after = self.lastEventId
                    let currentApi = self.api
                    try await currentApi.stream(
                        after: after,
                        onOpen: {
                            Task { @MainActor [weak self] in
                                guard let self else { return }
                                self.online = true
                                self.sendPresence(here: true)
                                self.refreshTasks()
                                if self.detailId != nil {
                                    await self.refreshDetail(reset: false)
                                }
                            }
                        },
                        onEvent: { ev in
                            Task { @MainActor [weak self] in
                                self?.handleEvent(ev)
                            }
                        }
                    )
                    backoff = 1
                } catch ApiError.unauthorized {
                    self.lock()
                    self.unlock()
                    return
                } catch is CancellationError {
                    return
                } catch {
                    self.online = false
                    try? await Task.sleep(nanoseconds: backoff * 1_000_000_000)
                    backoff = min(backoff * 2, 10)
                }
            }
        }
    }

    private func stopStream() {
        streamTask?.cancel()
        streamTask = nil
        online = false
    }

    private func loadHistory() async throws {
        let r = try await api.get("api/history?limit=200")
        if let serverBrand = r["name"] as? String { setBrand(serverBrand) }
        let evs = (r["events"] as? [[String: Any]]) ?? []
        rawEvents = evs
        lastEventId = jsonInt64(r, "last")
        firstEventId = evs.first.map { jsonInt64($0, "id") } ?? 0
        hasOlder = firstEventId > 1
        if let st = r["state"] as? [String: Any] { applyState(st) }
        if let ws = r["workers"] as? [[String: Any]] { workers = ws.compactMap(WorkerInfo.init) }
        if let th = r["threads"] as? [String: Any] { applyThreads(th) }
        let echoed = Set(evs.map { jsonStr($0, "cid") }.filter { !$0.isEmpty })
        pendingMessages.removeAll { echoed.contains($0.id) }
        rebuildLogs()
    }

    func loadOlder() {
        guard !loadingOlder, hasOlder, firstEventId > 1 else { return }
        loadingOlder = true
        Task {
            defer { loadingOlder = false }
            if let r = try? await api.get("api/history?before=\(firstEventId)&limit=200"),
               let evs = r["events"] as? [[String: Any]], !evs.isEmpty {
                rawEvents.insert(contentsOf: evs, at: 0)
                firstEventId = jsonInt64(rawEvents[0], "id")
                hasOlder = firstEventId > 1
                rebuildLogs()
            } else {
                hasOlder = false
            }
        }
    }

    private func rebuildLogs() {
        asks = AsksTracker()
        chatLog = ChatLog(lane: "c", asks: asks)
        trajLog = ChatLog(lane: "t", asks: asks)
        for ev in rawEvents {
            routeEvent(ev)
        }
        publishLogs()
    }

    private func routeEvent(_ ev: [String: Any]) {
        if jsonStr(ev, "lane") == "t" {
            trajLog.add(ev)
            chatLog.fold(ev)
        } else {
            chatLog.add(ev)
            trajLog.add(ev)
        }
    }

    private func publishLogs() {
        chatItems = chatLog.items
        trajectoryItems = trajLog.items
        waitingApprovals = chatLog.waitingApprovals
    }

    private func applyState(_ st: [String: Any]) {
        dispatcherConnected = (st["connected"] as? Bool) ?? false
        dispatcherBusy = (st["busy"] as? Bool) ?? false
        harness = jsonStr(st, "harness")
        if !dispatcherBusy { liveText = "" }
    }

    private func applyThreads(_ obj: [String: Any]) {
        let list = (obj["list"] as? [[String: Any]]) ?? (obj["threads"] as? [[String: Any]]) ?? []
        threads = list.compactMap(ThreadInfo.init)
    }

    private func handleEvent(_ ev: [String: Any]) {
        let type = jsonStr(ev, "type")
        if ev["id"] != nil {
            let id = jsonInt64(ev, "id")
            if id <= lastEventId { return }
            lastEventId = id
            if type == "assistant" { liveText = "" }
            if type == "user" {
                let cid = jsonStr(ev, "cid")
                if !cid.isEmpty { pendingMessages.removeAll { $0.id == cid } }
            }
            rawEvents.append(ev)
            routeEvent(ev)
            publishLogs()
            return
        }
        switch type {
        case "state":
            applyState(ev)
        case "delta":
            if liveText.isEmpty { liveLane = jsonStr(ev, "lane") == "t" ? "t" : "c" }
            liveText += jsonStr(ev, "text")
        case "workers":
            if let list = ev["list"] as? [[String: Any]] {
                workers = list.compactMap(WorkerInfo.init)
            }
        case "w":
            handleWorkerEvent(ev)
        case "threads":
            applyThreads(ev)
        case "tasks":
            if let list = ev["tasks"] as? [[String: Any]] {
                tasks = list.compactMap(TaskItem.init)
            }
        case "usage":
            usageJSON = ev
        default:
            break
        }
    }

    // MARK: - Live Side Thread & Worker Detail

    func navigate(to dest: Destination) {
        navPath = []
        destination = dest
    }

    func openThread(_ id: String) {
        destination = .threads
        navPath = [.thread(id)]
    }

    func openWorker(_ id: String) {
        destination = .agents
        navPath = [.worker(id)]
    }

    func thread(id: String) -> ThreadInfo? {
        threads.first { $0.id == id }
    }

    func worker(id: String) -> WorkerInfo? {
        workers.first { $0.id == id }
    }

    func openDetail(kind: String, id: String) async {
        detailKind = kind
        detailId = id
        detailItems = []
        detailPending = []
        detailRawEvents = []
        detailLastEventId = 0
        detailGapAt = 0
        detailLog = ChatLog(lane: "c")
        detailLoading = true
        await refreshDetail(reset: true)
    }

    func closeDetail(id: String) {
        guard detailId == id else { return }
        detailKind = nil
        detailId = nil
        detailItems = []
        detailPending = []
        detailRawEvents = []
        detailLastEventId = 0
        detailGapAt = 0
        detailLoading = false
    }

    func refreshDetail(after: Int64? = nil, reset: Bool = false) async {
        guard let kind = detailKind, let id = detailId else { return }
        let base = kind == "thread" ? "api/threads/\(Api.escape(id))" : "api/workers/\(Api.escape(id))"
        let path: String
        if reset {
            path = base
        } else {
            let cursor = after ?? detailLastEventId
            path = cursor > 0 ? "\(base)?after=\(cursor)" : base
        }
        defer {
            if detailKind == kind && detailId == id {
                detailLoading = false
            }
        }
        guard let r = try? await api.get(path), detailKind == kind && detailId == id else { return }
        if kind == "thread", let row = r["thread"] as? [String: Any], let updated = ThreadInfo(json: row) {
            upsertThread(updated)
        } else if kind == "worker", let row = r["worker"] as? [String: Any], let updated = WorkerInfo(json: row) {
            upsertWorker(updated)
        }
        let evs = (r["events"] as? [[String: Any]]) ?? []
        let serverReset = (r["reset"] as? Bool) ?? false
        applyDetailEvents(evs, reset: reset || serverReset)
        if kind == "thread" && detailLastEventId > 0 {
            markThreadSeen(id: id, last: detailLastEventId)
        }
    }

    func sendDetailMessage(kind: String, id: String, text: String) {
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return }
        let cid = UUID().uuidString
        if detailKind == kind && detailId == id {
            detailPending.append(PendingMessage(id: cid, text: trimmed))
        }
        let path = kind == "thread" ? "api/threads/\(Api.escape(id))/send" : "api/workers/\(Api.escape(id))/send"
        Task {
            do {
                _ = try await api.post(path, ["text": trimmed])
                if detailKind == kind && detailId == id {
                    await refreshDetail(reset: false)
                }
            } catch {
                if let idx = detailPending.firstIndex(where: { $0.id == cid }) {
                    detailPending[idx].failed = true
                }
            }
        }
    }

    func stopDetail(kind: String, id: String) {
        let path = kind == "thread" ? "api/threads/\(Api.escape(id))/stop" : "api/workers/\(Api.escape(id))/stop"
        Task { _ = try? await api.post(path) }
    }

    func refreshThreads() async {
        if let r = try? await api.get("api/threads") {
            applyThreads(r)
        }
    }

    @discardableResult
    func createThread(text: String) async -> ThreadInfo? {
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return nil }
        guard let r = try? await api.post("api/threads", ["text": trimmed]),
              let row = r["thread"] as? [String: Any],
              let created = ThreadInfo(json: row) else {
            notice = "Couldn't start side thread."
            return nil
        }
        upsertThread(created)
        return created
    }

    private func markThreadSeen(id: String, last: Int64) {
        guard last > 0 else { return }
        Task { _ = try? await api.post("api/threads/\(Api.escape(id))/seen", ["last": last]) }
    }

    private func upsertThread(_ row: ThreadInfo) {
        if let idx = threads.firstIndex(where: { $0.id == row.id }) {
            threads[idx] = row
        } else {
            threads.insert(row, at: 0)
        }
    }

    private func upsertWorker(_ row: WorkerInfo) {
        if let idx = workers.firstIndex(where: { $0.id == row.id }) {
            workers[idx] = row
        } else {
            workers.insert(row, at: 0)
        }
    }

    private func handleWorkerEvent(_ ev: [String: Any]) {
        guard let openId = detailId,
              jsonStr(ev, "worker") == openId,
              let inner = ev["ev"] as? [String: Any] else {
            return
        }
        let prev = detailLastEventId
        let hasId = inner["id"] != nil
        let eid = hasId ? jsonInt64(inner, "id") : 0
        if hasId && eid > 0 && eid <= prev { return }
        let gapped = hasId && prev > 0 && eid > prev + 1 && detailGapAt != eid
        applyDetailEvents([inner], reset: false)
        if detailKind == "thread" && detailLastEventId > 0 {
            markThreadSeen(id: openId, last: detailLastEventId)
        }
        if gapped {
            detailGapAt = eid
            Task { await refreshDetail(after: prev, reset: false) }
        }
    }

    private func applyDetailEvents(_ evs: [[String: Any]], reset: Bool) {
        if reset {
            detailRawEvents = evs
            detailLastEventId = 0
            detailGapAt = 0
            detailLog = ChatLog(lane: "c")
            for e in evs {
                let eid = jsonInt64(e, "id")
                if eid > detailLastEventId { detailLastEventId = eid }
                clearMatchingDetailPending(for: e)
                detailLog.add(e)
            }
            detailItems = detailLog.items
            return
        }
        guard !evs.isEmpty else { return }
        var byId: [Int64: Int] = [:]
        for (idx, existing) in detailRawEvents.enumerated() {
            let eid = jsonInt64(existing, "id")
            if eid > 0 { byId[eid] = idx }
        }
        var fresh: [[String: Any]] = []
        var replaced = false
        var outOfOrder = false
        for e in evs {
            clearMatchingDetailPending(for: e)
            let eid = jsonInt64(e, "id")
            if eid > 0, let pos = byId[eid] {
                let prev = detailRawEvents[pos]
                if jsonStr(e, "text") != jsonStr(prev, "text")
                    || jsonStr(e, "summary") != jsonStr(prev, "summary")
                    || jsonStr(e, "command") != jsonStr(prev, "command") {
                    detailRawEvents[pos] = e
                    replaced = true
                }
            } else {
                if eid > 0 {
                    if eid < detailLastEventId { outOfOrder = true }
                    if eid > detailLastEventId { detailLastEventId = eid }
                    byId[eid] = detailRawEvents.count
                }
                detailRawEvents.append(e)
                fresh.append(e)
            }
        }
        if outOfOrder {
            detailRawEvents.sort { jsonInt64($0, "id") < jsonInt64($1, "id") }
        }
        if outOfOrder || replaced {
            detailLog = ChatLog(lane: "c")
            for e in detailRawEvents { detailLog.add(e) }
        } else {
            for e in fresh { detailLog.add(e) }
        }
        detailItems = detailLog.items
    }

    private func clearMatchingDetailPending(for ev: [String: Any]) {
        guard jsonStr(ev, "type") == "user", !detailPending.isEmpty else { return }
        let txt = jsonStr(ev, "text")
        if let idx = detailPending.firstIndex(where: { $0.text == txt }) {
            detailPending.remove(at: idx)
        } else {
            detailPending.removeFirst()
        }
    }

    private func sendPresence(here: Bool) {
        guard phase == .open, token != nil else { return }
        let currentApi = api
        Task { _ = try? await currentApi.post("api/presence", ["here": here]) }
    }

    // MARK: - Chat Actions

    func sendMessage(text: String, images: [Data] = [], files: [(name: String, data: Data)] = []) {
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty || !images.isEmpty || !files.isEmpty else { return }
        let cid = UUID().uuidString
        let reply = replyTo
        replyTo = nil
        pendingMessages.append(PendingMessage(id: cid, text: trimmed))

        Task {
            do {
                var uploadedIds: [String] = []
                for f in files {
                    let res = try await api.upload(name: f.name, data: f.data)
                    let fid = jsonStr(res, "id")
                    if !fid.isEmpty { uploadedIds.append(fid) }
                }
                let encodedImages: [[String: String]] = images.map { data in
                    ["data": "data:image/jpeg;base64," + data.base64EncodedString()]
                }
                var body: [String: Any] = [
                    "text": trimmed,
                    "cid": cid,
                    "images": encodedImages,
                    "files": uploadedIds,
                ]
                if let reply { body["reply"] = reply.id }
                _ = try await api.post("api/send", body)
            } catch {
                if let idx = pendingMessages.firstIndex(where: { $0.id == cid }) {
                    pendingMessages[idx].failed = true
                }
            }
        }
    }

    func interrupt() {
        Task { _ = try? await api.post("api/interrupt") }
    }

    func decideApproval(aid: String, approve: Bool, option: String? = nil, note: String? = nil) {
        var body: [String: Any] = ["decision": approve ? "approve" : "deny"]
        if let option { body["option"] = option }
        if let note, !note.isEmpty { body["note"] = note }
        Task {
            do {
                _ = try await api.post("api/approvals/\(Api.escape(aid))", body)
            } catch {
                notice = "Couldn't send your answer."
            }
        }
    }

    func submitSecret(aid: String, value: String) {
        Task {
            do {
                _ = try await api.post("api/approvals/\(Api.escape(aid))/secret", ["value": value])
            } catch {
                notice = "Couldn't send the secret."
            }
        }
    }

    // MARK: - Secondary Screens

    func refreshTasks() {
        Task {
            if let r = try? await api.get("api/tasks"), let list = r["tasks"] as? [[String: Any]] {
                tasks = list.compactMap(TaskItem.init)
            }
        }
    }

    func toggleTask(_ task: TaskItem) {
        let nextDone = !task.isDone
        let cleanId = task.id.hasPrefix("#") ? String(task.id.dropFirst()) : task.id
        Task {
            _ = try? await api.post("api/tasks/\(Api.escape(cleanId))/tick", ["done": nextDone])
            refreshTasks()
        }
    }

    func refreshUsage() {
        Task {
            if let r = try? await api.get("api/usage") { usageJSON = r }
        }
    }

    func refreshWatches() {
        Task {
            if let r = try? await api.get("api/watches"), let list = r["watches"] as? [[String: Any]] {
                watches = list.compactMap(WatchRule.init)
            }
        }
    }

    func removeWatch(_ id: String) {
        Task {
            _ = try? await api.post("api/watches/\(Api.escape(id))/remove")
            refreshWatches()
        }
    }

    func refreshSecrets() {
        Task {
            if let r = try? await api.get("api/secrets"), let list = r["secrets"] as? [[String: Any]] {
                secrets = list.compactMap(SecretEntry.init)
            }
        }
    }

    func deleteSecret(_ name: String) {
        Task {
            _ = try? await api.post("api/secrets/\(Api.escape(name))/delete")
            refreshSecrets()
        }
    }

    func search(query: String) {
        let q = query.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !q.isEmpty else {
            searchHits = []
            return
        }
        searching = true
        Task {
            defer { searching = false }
            if let r = try? await api.get("api/search?q=" + Api.escape(q)),
               let list = r["hits"] as? [[String: Any]] ?? r["results"] as? [[String: Any]] {
                searchHits = list.compactMap(SearchHit.init)
            }
        }
    }

    func downloadExport() async throws -> URL {
        let (data, response) = try await api.bytes("api/export")
        let suggested = response.suggestedFilename ?? "\(Brand.slug(brand))-export.jsonl.gz"
        let url = URL.temporaryDirectory.appendingPathComponent(suggested)
        try data.write(to: url, options: .atomic)
        return url
    }

    // MARK: - Push & Notification Actions

    private func registerPush() {
        UNUserNotificationCenter.current().requestAuthorization(options: [.alert, .sound]) { _, _ in }
        UIApplication.shared.registerForRemoteNotifications()
    }

    func pushToken(_ deviceToken: Data) {
        guard phase == .open else { return }
        #if DEBUG
        let sandbox = true
        #else
        let sandbox = false
        #endif
        let body = PushNote.registration(deviceToken: deviceToken, sandbox: sandbox)
        Task { _ = try? await api.post("api/devices/push", body) }
    }

    func act(on note: PushNote, action: String, text: String?) {
        switch action {
        case "allow", "deny":
            guard let post = note.decision(action == "allow") else { return }
            answer(Answer(post: post, failed: "Couldn't send your answer. Answer the card in the chat."))
        case "reply":
            let said = (text ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
            guard !said.isEmpty else { return }
            answer(Answer(post: note.replyRequest(text: said), failed: "Couldn't send your reply."))
        default:
            if let thread = note.thread {
                openThread(thread)
            } else {
                navigate(to: .chat)
            }
        }
    }

    private func answer(_ item: Answer) {
        pendingAnswers.append(item)
        if phase == .open {
            sendPendingAnswers()
        } else {
            unlock()
        }
    }

    private func sendPendingAnswers() {
        guard phase == .open, !pendingAnswers.isEmpty else { return }
        let items = pendingAnswers
        pendingAnswers = []
        Task {
            for item in items {
                do {
                    _ = try await api.post(item.post.path, item.post.body)
                } catch ApiError.unauthorized {
                    pendingAnswers.append(item)
                    lock()
                    unlock()
                    return
                } catch {
                    notice = item.failed
                }
            }
        }
    }
}
