import Foundation

/// A file stored on the server (`uploads.rs`), downloaded only when tapped.
public struct FileRef: Equatable, Hashable, Sendable {
    public let id: String
    public let name: String
    public let size: Int64
    public let kind: String

    public init(id: String, name: String, size: Int64, kind: String) {
        self.id = id
        self.name = name
        self.size = size
        self.kind = kind
    }

    public var sizeText: String {
        if size >= (1 << 20) {
            return String(format: "%.1f MB", Double(size) / 1_048_576.0)
        }
        return "\(max(1, Int64((Double(size) / 1024.0).rounded()))) KB"
    }

    public static let playableAudioExtensions: Set<String> = [
        "flac", "mp3", "wav", "m4a", "aac", "ogg", "oga", "opus", "weba",
    ]

    public var audioExtension: String? {
        guard let dot = name.lastIndex(of: "."), dot > name.startIndex else { return nil }
        let ext = name[name.index(after: dot)...].lowercased()
        return Self.playableAudioExtensions.contains(ext) ? ext : nil
    }

    public var isPlayableAudio: Bool {
        audioExtension != nil
    }

    public static func formatAudioTime(_ seconds: Double) -> String {
        guard seconds.isFinite, seconds >= 0 else { return "0:00" }
        let total = Int(seconds)
        let h = total / 3600
        let m = (total % 3600) / 60
        let s = total % 60
        if h > 0 {
            return String(format: "%d:%02d:%02d", h, m, s)
        }
        return String(format: "%d:%02d", m, s)
    }
}

/// A chip quoting another message; a tap jumps to it.
public struct Anchor: Equatable, Sendable {
    public let text: String
    public let goto: String
    public let lane: String
}

/// One choice on a permission card: kind once, rule, dir, mode or deny.
public struct ApprovalOption: Identifiable, Equatable, Sendable {
    public let id: String
    public let label: String
    public let kind: String
    public let rule: String
    public let whereText: String
    public let broad: Bool
}

/// What a secret card asks for: the file name it is saved as, what it is and why.
public struct SecretRequest: Equatable, Sendable {
    public let name: String
    public let label: String
    public let reason: String
    public let multiline: Bool
    public let replaces: Bool
}

/// How an approval card settled.
public struct ApprovalDone: Equatable, Sendable {
    public let outcome: String
    public let chosen: String
    public let note: String
    public let by: String
}

/// One tool call inside a collapsed activity group.
public struct ToolCall: Identifiable, Equatable, Sendable {
    public let id: String
    public let name: String
    public let summary: String
    public var running: Bool
    public var error: Bool
    public var out: String
    public let command: String
}

/// One step inside an activity group or compacted turn trace: a tool call, thought, or interim reply.
public enum ActivityStep: Equatable, Sendable {
    case tool(ToolCall)
    case thought(String)
    case interim(id: Int64, text: String)
}

/// Compacted trace of a completed multi-step turn, attached to its final reply.
public struct TurnTrace: Equatable, Sendable {
    public let steps: Int
    public let thoughts: Int
    public let duration: Double
    public let failed: Int
    public let items: [ActivityStep]

    public init(steps: Int, thoughts: Int, duration: Double, failed: Int, items: [ActivityStep]) {
        self.steps = steps
        self.thoughts = thoughts
        self.duration = duration
        self.failed = failed
        self.items = items
    }
}

/// What the next message answers: an event id, its preview text, and its lane.
public struct ReplyTo: Equatable, Sendable {
    public let id: Int64
    public let text: String
    public let lane: String

    public init(id: Int64, text: String, lane: String) {
        self.id = id
        self.text = text
        self.lane = lane
    }
}

/// Subtle lane badge shown on Queued and Steered messages.
public enum MessageTag: String, Equatable, Sendable {
    case queued
    case steered
}

/// Kind of off-screen row change eligible for an unread-above ping.
public enum OffscreenPingKind: String, Equatable, Sendable {
    case updated
    case finished
}

/// Live row mutation emitted by ChatLog when a message is edited in place or a turn finishes.
public struct ChatRowUpdate: Equatable, Sendable {
    public let key: String
    public let kind: OffscreenPingKind

    public init(key: String, kind: OffscreenPingKind) {
        self.key = key
        self.kind = kind
    }
}

/// One off-screen row above the viewport waiting to be viewed.
public struct OffscreenPing: Equatable, Sendable {
    public let key: String
    public let kind: OffscreenPingKind

    public init(key: String, kind: OffscreenPingKind) {
        self.key = key
        self.kind = kind
    }
}

/// One row of the chat or trajectory, built from logged events.
public enum ChatItem: Identifiable, Equatable, Sendable {
    case day(key: String, t: Double)
    case msg(
        key: String, role: String, text: String, images: [String], t: Double,
        files: [FileRef], anchor: Anchor?, reply: Int64,
        thread: String, threadName: String, sender: String, offer: Bool, voiced: Bool,
        trace: TurnTrace? = nil, tag: MessageTag? = nil
    )
    case trig(key: String, text: String)
    case note(key: String, text: String, level: String, count: Int, t: Double)
    case activity(key: String, steps: [ActivityStep])
    case worker(
        key: String, event: String, name: String, worker: String,
        text: String, model: String, cwd: String, effort: String, settled: String?,
        swarmId: String = "", swarmTitle: String = ""
    )
    case approval(
        key: String, aid: String, who: String, action: String, target: String,
        detail: String, expires: Double, outcome: String?,
        options: [ApprovalOption], sub: String, subagent: Bool,
        done: ApprovalDone?, secret: SecretRequest?,
        worker: String = "", swarmId: String = "", swarmTitle: String = ""
    )
    case swarm(
        key: String, event: String, swarm: String, title: String,
        text: String, from: String, hop: Int
    )
    case shown(key: String, file: String, caption: String, w: Int, h: Int, from: String, worker: String)
    case sent(key: String, file: FileRef, caption: String, t: Double, from: String, worker: String)

    public var id: String {
        switch self {
        case .day(let k, _),
             .msg(let k, _, _, _, _, _, _, _, _, _, _, _, _, _, _),
             .trig(let k, _),
             .note(let k, _, _, _, _),
             .activity(let k, _),
             .worker(let k, _, _, _, _, _, _, _, _, _, _),
             .approval(let k, _, _, _, _, _, _, _, _, _, _, _, _, _, _, _),
             .swarm(let k, _, _, _, _, _, _),
             .shown(let k, _, _, _, _, _, _),
             .sent(let k, _, _, _, _, _):
            return k
        }
    }

    public func quote(lane: String) -> ReplyTo? {
        guard id.hasPrefix("e"), let eventId = Int64(id.dropFirst()) else { return nil }
        switch self {
        case .msg(_, let role, let text, _, _, _, _, _, _, _, _, _, _, _, _) where role == "assistant":
            return ReplyTo(id: eventId, text: text, lane: lane)
        case .worker(_, let event, let name, _, let text, _, _, _, _, _, _):
            let verbs = ["done": "finished", "failed": "failed", "asking": "asks"]
            guard let verb = verbs[event] else { return nil }
            let first = text.split(separator: "\n", omittingEmptySubsequences: true).first.map(String.init) ?? ""
            let clean = first.trimmingCharacters(in: CharacterSet(charactersIn: "#>*- \t"))
            return ReplyTo(id: eventId, text: "\(name) \(verb): \(clean)", lane: lane)
        case .approval(_, _, let who, _, let target, _, _, _, _, _, _, _, _, _, _, _):
            return ReplyTo(id: eventId, text: "\(who) wants to \(target)", lane: lane)
        default:
            return nil
        }
    }
}

/// Active states for a shikigami worker.
public let activeWorkerStates: Set<String> = ["running", "starting", "asking"]

public extension ChatItem {
    /// An approval card still awaiting an answer, or a worker card asking for one.
    /// These are the jump-to-attention targets, matching web's `.wcard.approval:not(.settled), .wcard.asking`.
    var isUnsettledAttention: Bool {
        switch self {
        case .approval(_, _, _, _, _, _, _, let outcome, _, _, _, _, _, _, _, _):
            return outcome == nil
        case .worker(_, let event, _, _, _, _, _, _, _, _, _):
            return event == "asking"
        default:
            return false
        }
    }
}

/// Parses context cap strings like "200k" or "1m" into a token count.
public func parseContextCap(_ raw: String) -> Int64 {
    let s = raw.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
    guard !s.isEmpty else { return 0 }
    if s.hasSuffix("m"), let v = Double(s.dropLast()) { return Int64(v * 1_000_000) }
    if s.hasSuffix("k"), let v = Double(s.dropLast()) { return Int64(v * 1_000) }
    return Int64(s) ?? 0
}

/// Parses a numeric percentage (0...100) from a server `"context"` field, ignoring booleans and strings.
private func jsonContextPercent(_ obj: [String: Any]) -> Int? {
    guard let raw = obj["context"], !(raw is NSNull) else { return nil }
    #if os(macOS) || os(iOS) || os(tvOS) || os(watchOS)
    if let n = raw as? NSNumber, type(of: n) === type(of: NSNumber(value: true)) { return nil }
    #else
    if raw is Bool { return nil }
    #endif
    if let i = raw as? Int { return min(100, max(0, i)) }
    if let i = raw as? Int64 { return min(100, max(0, Int(i))) }
    if let d = raw as? Double { return min(100, max(0, Int(d.rounded()))) }
    if let n = raw as? NSNumber {
        let v = Int(n.doubleValue.rounded())
        return min(100, max(0, v))
    }
    return nil
}

/// Summary of a shikigami worker from `api/workers` or SSE `workers`.
public struct WorkerInfo: Identifiable, Equatable, Hashable, Sendable {
    public let id: String
    public let name: String
    public let state: String
    public let model: String
    public let effort: String
    public let harness: String
    public let cwd: String
    public let project: String
    public let task: String
    public let summary: String
    public let question: String
    public let doing: String
    public let created: Double
    public let updated: Double
    public let tokens: Int64
    public let contextCap: String
    public let context: Int?
    public let archived: Bool
    /// The swarm this worker sits in, when the server tagged it (workers/mod.rs row()).
    public let swarmId: String
    public let swarmTitle: String
    /// The project thread owning this worker, empty for Main-owned workers.
    public let ownerThread: String
    public let ownerThreadName: String

    public var isActive: Bool { activeWorkerStates.contains(state) }

    public var contextPercent: Int? { computeContextPercent(context: context, contextCap: contextCap, tokens: tokens) }

    public init?(json: [String: Any]) {
        guard let id = json["id"] as? String ?? json["worker"] as? String, !id.isEmpty else { return nil }
        self.id = id
        self.name = jsonStr(json, "name").isEmpty ? id : jsonStr(json, "name")
        self.state = jsonStr(json, "state")
        self.model = jsonStr(json, "model")
        self.effort = jsonStr(json, "effort")
        self.harness = jsonStr(json, "harness")
        let cwd = jsonStr(json, "cwd")
        self.cwd = cwd
        let proj = jsonStr(json, "project")
        self.project = !proj.isEmpty ? proj : (cwd.isEmpty ? "" : URL(fileURLWithPath: cwd).lastPathComponent)
        let rawTask = jsonStr(json, "task")
        if !rawTask.isEmpty {
            self.task = rawTask
        } else if let nowObj = json["now"] as? [String: Any] {
            self.task = jsonStr(nowObj, "title")
        } else {
            self.task = ""
        }
        self.summary = jsonStr(json, "summary")
        self.question = jsonStr(json, "question")
        self.doing = doingText(json["doing"])
        self.created = jsonDouble(json, "created")
        self.updated = jsonDouble(json, "updated")
        self.tokens = jsonInt64(json, "tokens")
        self.contextCap = jsonStr(json, "context_cap")
        self.context = jsonContextPercent(json)
        self.archived = (json["archived"] as? Bool) ?? false
        self.swarmId = jsonStr(json, "swarm_id")
        self.swarmTitle = jsonStr(json, "swarm_title")
        self.ownerThread = jsonStr(json, "owner_thread")
        self.ownerThreadName = jsonStr(json, "owner_thread_name")
    }

    public func preservingContext(from previous: WorkerInfo?) -> WorkerInfo {
        guard context == nil, let prevContext = previous?.context else { return self }
        return WorkerInfo(
            id: id, name: name, state: state, model: model, effort: effort, harness: harness,
            cwd: cwd, project: project, task: task, summary: summary, question: question,
            doing: doing, created: created, updated: updated, tokens: tokens,
            contextCap: contextCap, context: prevContext, archived: archived,
            swarmId: swarmId, swarmTitle: swarmTitle,
            ownerThread: ownerThread, ownerThreadName: ownerThreadName
        )
    }

    private init(
        id: String, name: String, state: String, model: String, effort: String, harness: String,
        cwd: String, project: String, task: String, summary: String, question: String,
        doing: String, created: Double, updated: Double, tokens: Int64,
        contextCap: String, context: Int?, archived: Bool,
        swarmId: String, swarmTitle: String,
        ownerThread: String, ownerThreadName: String
    ) {
        self.id = id; self.name = name; self.state = state; self.model = model
        self.effort = effort; self.harness = harness; self.cwd = cwd; self.project = project
        self.task = task; self.summary = summary; self.question = question; self.doing = doing
        self.created = created; self.updated = updated; self.tokens = tokens
        self.contextCap = contextCap; self.context = context; self.archived = archived
        self.swarmId = swarmId; self.swarmTitle = swarmTitle
        self.ownerThread = ownerThread; self.ownerThreadName = ownerThreadName
    }
}

private func computeContextPercent(context: Int?, contextCap: String, tokens: Int64) -> Int? {
    if let context { return context }
    let cap = parseContextCap(contextCap)
    guard cap > 0, tokens > 0 else { return nil }
    return min(100, max(1, Int((Double(tokens) / Double(cap) * 100.0).rounded())))
}

/// Summary of a user terminal session from SSE `sessions` or `api/history`.
public struct SessionInfo: Identifiable, Equatable, Hashable, Sendable {
    public let pid: Int64
    public let name: String
    public let status: String
    public let cwd: String
    public let project: String
    public let updated: Double
    public let tokens: Int64
    public let contextCap: String
    public let context: Int?
    public let waitingFor: String
    public let waitingText: String
    public let question: Bool
    public let ask: String
    public let doing: String
    public let model: String
    public let line: String
    public let kind: String
    public let reach: String?
    public let via: String?
    public let archived: Bool

    public var id: String { "\(pid)" }

    public var uiState: String {
        if question || status == "waiting" || !waitingFor.isEmpty { return "ask" }
        if status == "busy" || status == "running" { return "work" }
        return "idle"
    }

    public var contextPercent: Int? { computeContextPercent(context: context, contextCap: contextCap, tokens: tokens) }

    public init?(json: [String: Any]) {
        let pid = jsonInt64(json, "pid")
        guard pid > 0 else { return nil }
        self.pid = pid
        let rawName = jsonStr(json, "name")
        self.name = rawName.isEmpty ? "session-\(pid)" : rawName
        self.status = jsonStr(json, "status")
        let cwd = jsonStr(json, "cwd")
        self.cwd = cwd
        let proj = jsonStr(json, "project")
        self.project = !proj.isEmpty ? proj : (cwd.isEmpty ? "" : URL(fileURLWithPath: cwd).lastPathComponent)
        let rawUpd = jsonDouble(json, "updated")
        let upd = rawUpd > 0 ? rawUpd : (jsonDouble(json, "active") > 0 ? jsonDouble(json, "active") : jsonDouble(json, "since"))
        self.updated = upd > 1e12 ? upd / 1000.0 : upd
        self.tokens = jsonInt64(json, "tokens")
        self.contextCap = jsonStr(json, "context_cap")
        self.context = jsonContextPercent(json)
        let wait = jsonStr(json, "waitingFor")
        self.waitingFor = wait.isEmpty ? jsonStr(json, "waiting_for") : wait
        self.waitingText = jsonStr(json, "waiting_text")
        self.question = (json["question"] as? Bool) ?? !self.waitingFor.isEmpty
        self.ask = jsonStr(json, "ask")
        self.doing = doingText(json["doing"])
        self.model = jsonStr(json, "model")
        self.line = jsonStr(json, "line")
        self.kind = jsonStr(json, "kind")
        let r = jsonStr(json, "reach")
        self.reach = r.isEmpty ? nil : r
        let v = jsonStr(json, "via")
        self.via = v.isEmpty ? nil : v
        self.archived = (json["archived"] as? Bool) ?? false
    }
}

/// One changed file in a compact session diff summary.
public struct SessionDiffFile: Equatable, Hashable, Sendable, Identifiable {
    public let path: String
    public let kind: String?
    public let additions: Int
    public let deletions: Int
    public let binary: Bool

    public var id: String { path }

    public init(path: String, kind: String? = nil, additions: Int, deletions: Int, binary: Bool = false) {
        self.path = path
        self.kind = kind
        self.additions = additions
        self.deletions = deletions
        self.binary = binary
    }

    public init?(json: [String: Any]) {
        let p = jsonStr(json, "path")
        guard !p.isEmpty else { return nil }
        self.path = p
        let k = jsonStr(json, "kind")
        self.kind = k.isEmpty ? nil : k
        self.additions = Int(jsonInt64(json, "additions"))
        self.deletions = Int(jsonInt64(json, "deletions"))
        self.binary = (json["binary"] as? Bool) ?? false
    }
}

/// Compact diff stat and UI-file summary attached to a session page.
public struct SessionDiffSummary: Equatable, Hashable, Sendable {
    public let branch: String?
    public let source: String
    public let totalFiles: Int
    public let totalAdditions: Int
    public let totalDeletions: Int
    public let files: [SessionDiffFile]
    public let truncatedFiles: Int
    public let uiFilesChanged: [String]
    public let uiFilesTruncated: Int

    public var totalUIFiles: Int { uiFilesChanged.count + uiFilesTruncated }

    public init?(json: [String: Any]) {
        let total = Int(jsonInt64(json, "total_files"))
        let br = jsonStr(json, "branch")
        guard total > 0 || !br.isEmpty else { return nil }
        self.branch = br.isEmpty ? nil : br
        let src = jsonStr(json, "source")
        self.source = src.isEmpty ? "checkpoint" : src
        self.totalFiles = total
        self.totalAdditions = Int(jsonInt64(json, "total_additions"))
        self.totalDeletions = Int(jsonInt64(json, "total_deletions"))
        let rawFiles = (json["files"] as? [[String: Any]]) ?? []
        self.files = rawFiles.compactMap(SessionDiffFile.init(json:))
        self.truncatedFiles = Int(jsonInt64(json, "truncated_files"))
        self.uiFilesChanged = (json["ui_files_changed"] as? [String]) ?? []
        self.uiFilesTruncated = Int(jsonInt64(json, "ui_files_truncated"))
    }
}

/// Shared project thread icon keys and their iOS 17+ SF Symbol names.
public struct ProjectIconOption: Identifiable, Equatable, Hashable, Sendable {
    public let key: String
    public let label: String
    public let symbol: String
    public var id: String { key }

    public init(key: String, label: String, symbol: String) {
        self.key = key
        self.label = label
        self.symbol = symbol
    }
}

/// Catalog of the 16 shared project thread icons (default `"folder"` when unset or unknown).
public enum ProjectIcons {
    public static let defaultKey = "folder"

    public static let all: [ProjectIconOption] = [
        ProjectIconOption(key: "folder", label: "Folder", symbol: "folder"),
        ProjectIconOption(key: "code", label: "Code", symbol: "chevron.left.forwardslash.chevron.right"),
        ProjectIconOption(key: "terminal", label: "Terminal", symbol: "terminal"),
        ProjectIconOption(key: "server", label: "Server", symbol: "server.rack"),
        ProjectIconOption(key: "music", label: "Music", symbol: "music.note"),
        ProjectIconOption(key: "globe", label: "Globe", symbol: "globe"),
        ProjectIconOption(key: "bot", label: "Bot", symbol: "sparkles"),
        ProjectIconOption(key: "database", label: "Database", symbol: "cylinder.split.1x2"),
        ProjectIconOption(key: "flask", label: "Flask", symbol: "flask"),
        ProjectIconOption(key: "wrench", label: "Wrench", symbol: "wrench.and.screwdriver"),
        ProjectIconOption(key: "rocket", label: "Rocket", symbol: "paperplane"),
        ProjectIconOption(key: "book", label: "Book", symbol: "book"),
        ProjectIconOption(key: "cart", label: "Cart", symbol: "cart"),
        ProjectIconOption(key: "home", label: "Home", symbol: "house"),
        ProjectIconOption(key: "cpu", label: "CPU", symbol: "cpu"),
        ProjectIconOption(key: "shield", label: "Shield", symbol: "shield"),
    ]

    private static let byKey: [String: ProjectIconOption] = Dictionary(
        uniqueKeysWithValues: all.map { ($0.key, $0) }
    )

    public static func normalizedKey(_ raw: String?) -> String {
        guard let trimmed = raw?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased(),
              !trimmed.isEmpty,
              byKey[trimmed] != nil else {
            return defaultKey
        }
        return trimmed
    }

    public static func symbolName(for raw: String?) -> String {
        byKey[normalizedKey(raw)]?.symbol ?? "folder"
    }

    public static func label(for raw: String?) -> String {
        byKey[normalizedKey(raw)]?.label ?? "Folder"
    }

    /// Wire value for PATCH/POST: empty string means default/unset.
    public static func wireValue(for raw: String?) -> String {
        let key = normalizedKey(raw)
        return key == defaultKey ? "" : key
    }
}

/// Summary of a persistent per-project thread from `api/threads` or SSE `threads`.
public struct ThreadInfo: Identifiable, Equatable, Hashable, Sendable {
    public let id: String
    public let name: String
    public let icon: String?
    public let state: String
    public let busy: Bool
    public let connected: Bool
    public let queued: Int
    public let pendingCards: Int
    public let pinned: Bool
    public let project: String
    public let instructions: String
    public let goal: String
    public let workerBudget: Int?
    public let spawnedBy: String
    public let unreadCount: Int
    public let unread: Bool
    public let archived: Bool
    public let model: String
    public let effort: String
    public let mode: String
    public let cwd: String
    public let card: String
    public let harness: String
    public let created: Double
    public let updated: Double
    public let tokens: Int64
    public let contextCap: String
    public let context: Int?
    public let last: String
    public let doing: String
    public let turnStarted: Double
    public let turnSteps: Int
    public let turnDoing: String

    public var iconSymbolName: String {
        ProjectIcons.symbolName(for: icon)
    }

    public var contextPercent: Int? { computeContextPercent(context: context, contextCap: contextCap, tokens: tokens) }

    public init?(json: [String: Any]) {
        guard let id = json["id"] as? String, !id.isEmpty else { return nil }
        self.id = id
        self.name = jsonStr(json, "name").isEmpty ? id : jsonStr(json, "name")
        let rawIcon = jsonStr(json, "icon").trimmingCharacters(in: .whitespacesAndNewlines)
        self.icon = rawIcon.isEmpty ? nil : rawIcon
        let st = jsonStr(json, "state")
        self.state = st
        if let b = json["busy"] as? Bool {
            self.busy = b
        } else {
            self.busy = st == "running" || st == "starting"
        }
        self.connected = (json["connected"] as? Bool) ?? false
        self.queued = max(0, Int(jsonInt64(json, "queued")))
        self.pendingCards = max(0, Int(jsonInt64(json, "pending_cards")))
        self.pinned = (json["pinned"] as? Bool) ?? false
        self.project = jsonStr(json, "project")
        self.instructions = jsonStr(json, "instructions")
        self.goal = jsonStr(json, "goal")
        let wb = Int(jsonInt64(json, "worker_budget"))
        self.workerBudget = wb > 0 ? wb : nil
        self.spawnedBy = jsonStr(json, "spawned_by")
        let count: Int
        if let n = json["unread"] as? Int {
            count = max(0, n)
        } else if let b = json["unread"] as? Bool {
            count = b ? 1 : 0
        } else if let n = json["unread"] as? NSNumber {
            count = max(0, n.intValue)
        } else {
            count = 0
        }
        self.unreadCount = count
        self.unread = count > 0
        self.archived = (json["archived"] as? Bool) ?? false
        self.model = jsonStr(json, "model")
        self.effort = jsonStr(json, "effort")
        self.mode = jsonStr(json, "mode")
        self.cwd = jsonStr(json, "cwd")
        self.card = jsonStr(json, "card")
        self.harness = jsonStr(json, "harness")
        self.created = jsonDouble(json, "created")
        self.updated = jsonDouble(json, "updated")
        self.tokens = jsonInt64(json, "tokens")
        self.contextCap = jsonStr(json, "context_cap")
        self.context = jsonContextPercent(json)
        self.last = jsonStr(json, "last")
        self.doing = doingText(json["doing"])
        self.turnStarted = jsonDouble(json, "turn_started")
        self.turnSteps = max(0, Int(jsonInt64(json, "turn_steps")))
        self.turnDoing = jsonStr(json, "turn_doing")
    }

    /// Builds a JSON body for `POST /api/threads`; omits `"icon"` when unset or default.
    public static func createPayload(
        name: String,
        cwd: String = "",
        project: String = "",
        harness: String = "",
        model: String = "",
        effort: String = "",
        mode: String = "default",
        instructions: String = "",
        icon: String? = nil
    ) -> [String: Any] {
        let cleanName = name.trimmingCharacters(in: .whitespacesAndNewlines)
        let cleanCwd = cwd.trimmingCharacters(in: .whitespacesAndNewlines)
        let cleanProject = project.trimmingCharacters(in: .whitespacesAndNewlines)
        var body: [String: Any] = [
            "name": cleanName.isEmpty ? cleanProject : cleanName,
            "cwd": cleanCwd,
            "project": cleanProject,
            "mode": mode.isEmpty ? "default" : mode,
        ]
        if !harness.isEmpty { body["harness"] = harness }
        if !model.isEmpty { body["model"] = model }
        if !effort.isEmpty { body["effort"] = effort }
        let cleanInstr = instructions.trimmingCharacters(in: .whitespacesAndNewlines)
        if !cleanInstr.isEmpty { body["instructions"] = cleanInstr }
        let wireIcon = ProjectIcons.wireValue(for: icon)
        if !wireIcon.isEmpty { body["icon"] = wireIcon }
        return body
    }

    /// Builds a JSON body for `PATCH /api/threads/{id}`; sends `""` to clear `"icon"`.
    public static func patchPayload(
        name: String,
        cwd: String,
        project: String,
        harness: String = "",
        model: String = "",
        effort: String = "",
        mode: String = "default",
        instructions: String = "",
        icon: String? = nil
    ) -> [String: Any] {
        let cleanInstr = instructions.trimmingCharacters(in: .whitespacesAndNewlines)
        var body: [String: Any] = [
            "name": name.trimmingCharacters(in: .whitespacesAndNewlines),
            "cwd": cwd.trimmingCharacters(in: .whitespacesAndNewlines),
            "project": project.trimmingCharacters(in: .whitespacesAndNewlines),
            "mode": mode.isEmpty ? "default" : mode,
            "icon": ProjectIcons.wireValue(for: icon),
        ]
        body["instructions"] = cleanInstr.isEmpty ? NSNull() : cleanInstr
        if !harness.isEmpty { body["harness"] = harness }
        if !model.isEmpty { body["model"] = model }
        if !effort.isEmpty { body["effort"] = effort }
        return body
    }
}

/// One step of a worker's plan for a task.
public struct TaskStep: Equatable, Hashable, Sendable {
    public let title: String
    public let state: String

    public init(title: String, state: String) {
        self.title = title
        self.state = state
    }
}

/// One task on the task board (`api/tasks`).
public struct TaskItem: Identifiable, Equatable, Sendable {
    public let id: String
    public let title: String
    public let note: String
    public let project: String
    public let owner: String
    public let state: String
    public let worker: String?
    public let pos: Int
    public let steps: [TaskStep]
    public let doneAt: Double
    public let stale: Int
    /// The swarm this task belongs to, when the server tagged it (tasks.rs tag_current).
    public let swarmId: String
    public let swarmTitle: String

    public var isDone: Bool { state == "done" }
    public var isYou: Bool { owner == "you" }
    public var isMine: Bool { isYou && state == "open" }
    public var stepsDone: Int { steps.filter { $0.state == "completed" }.count }
    public var currentStep: String? { steps.first { $0.state == "in_progress" }?.title }

    public init?(json: [String: Any], heldProjects: Set<String> = [], now: Double = Date().timeIntervalSince1970) {
        guard let id = json["id"] as? String, !id.isEmpty else { return nil }
        self.id = id
        self.title = jsonStr(json, "title")
        self.note = jsonStr(json, "note")
        let proj = jsonStr(json, "project")
        self.project = proj
        self.owner = jsonStr(json, "owner")
        let st = jsonStr(json, "state")
        self.state = st
        let w = jsonStr(json, "worker")
        self.worker = w.isEmpty ? nil : w
        self.pos = Int(jsonInt64(json, "pos"))
        let rawSteps = (json["steps"] as? [[String: Any]]) ?? []
        self.steps = rawSteps.map { TaskStep(title: jsonStr($0, "title"), state: jsonStr($0, "state")) }
        self.doneAt = jsonDouble(json, "done_at")
        let since = max(jsonDouble(json, "since"), jsonDouble(json, "updated"))
        let idle = since > 0 ? (now - since) : 0
        let parked = st != "done" && (st == "paused" || heldProjects.contains(proj))
        self.stale = (parked && idle >= 3 * 86400.0) ? Int(idle / 86400.0) : 0
        self.swarmId = jsonStr(json, "swarm_id")
        self.swarmTitle = jsonStr(json, "swarm_title")
    }
}

/// A project group on the All tasks view.
public struct TaskProject: Identifiable, Equatable, Sendable {
    public let name: String
    public let paused: Bool
    public let live: [TaskItem]
    public let done: [TaskItem]
    public var id: String { name }

    public var summaryParts: [(text: String, tone: String)] {
        var asks = 0, rev = 0, mine = 0, run = 0, open = 0, maxStale = 0
        for item in live {
            if item.state == "asks" { asks += 1 }
            else if item.state == "review" { rev += 1 }
            else if item.state == "running" { run += 1 }
            else if item.state == "open" && !item.isYou { open += 1 }
            if item.isMine { mine += 1 }
            if item.stale > maxStale { maxStale = item.stale }
        }
        var out: [(String, String)] = []
        if asks > 0 { out.append((asks == 1 ? "1 question" : "\(asks) questions", "warn")) }
        if rev > 0 { out.append(("\(rev) review", "warn")) }
        if mine > 0 { out.append(("\(mine) for you", "warn")) }
        if run > 0 { out.append(("\(run) running", "run")) }
        if open > 0 { out.append(("\(open) open", "")) }
        if maxStale > 0 { out.append(("untouched \(maxStale) days", "warn")) }
        return out
    }
}

/// The Now slice of the task board.
public struct TaskNow: Equatable, Sendable {
    public let asks: [TaskItem]
    public let review: [TaskItem]
    public let mine: [TaskItem]
    public let running: [TaskItem]
    public let next: [TaskItem]

    public var needsCount: Int { asks.count + review.count + mine.count }
}

/// Full parsed task board from `api/tasks` or SSE `tasks`.
public struct TaskBoard: Equatable, Sendable {
    public let tasks: [TaskItem]
    public let projects: [TaskProject]
    public let folded: [String]
    public let archived: Int

    public var done: [TaskItem] { tasks.filter(\.isDone) }
    public var active: [TaskItem] {
        projects.filter { !$0.paused }.flatMap { $0.live.filter { $0.state != "paused" } }
    }
    public var nextIds: Set<String> { Set(TaskBoard.nextOf(active).map(\.id)) }

    public func now() -> TaskNow {
        let ts = active.sorted { $0.pos < $1.pos }
        var asks: [TaskItem] = []
        var review: [TaskItem] = []
        var mine: [TaskItem] = []
        var running: [TaskItem] = []
        var next: [TaskItem] = []
        var seenOwners = Set<String>()
        for t in ts {
            if t.state == "asks" { asks.append(t) }
            if t.state == "review" { review.append(t) }
            if t.isMine { mine.append(t) }
            if t.state == "running" { running.append(t) }
            if t.state == "open" && !t.isYou && seenOwners.insert(t.owner).inserted {
                next.append(t)
            }
        }
        return TaskNow(asks: asks, review: review, mine: mine, running: running, next: next)
    }

    public static func nextOf(_ ts: [TaskItem]) -> [TaskItem] {
        var seen = Set<String>()
        var out: [TaskItem] = []
        for t in ts.sorted(by: { $0.pos < $1.pos }) where t.state == "open" && !t.isYou {
            if seen.insert(t.owner).inserted {
                out.append(t)
            }
        }
        return out
    }

    /// Returns a board filtered to a single project (case-insensitive), or self when nil/empty.
    public func filtered(project: String?) -> TaskBoard {
        guard let p = project?.trimmingCharacters(in: .whitespacesAndNewlines), !p.isEmpty else {
            return self
        }
        let matchingTasks = tasks.filter { $0.project.caseInsensitiveCompare(p) == .orderedSame }
        let matchingProjects = projects.filter { $0.name.caseInsensitiveCompare(p) == .orderedSame }
        let matchingFolded = folded.filter { $0.caseInsensitiveCompare(p) == .orderedSame }
        return TaskBoard(tasks: matchingTasks, projects: matchingProjects, folded: matchingFolded, archived: 0)
    }

    private init(tasks: [TaskItem], projects: [TaskProject], folded: [String], archived: Int) {
        self.tasks = tasks
        self.projects = projects
        self.folded = folded
        self.archived = archived
    }

    public init(json: [String: Any], now: Double = Date().timeIntervalSince1970) {
        let rawProjects = (json["projects"] as? [[String: Any]]) ?? []
        var held = Set<String>()
        var projMeta: [(String, Bool)] = []
        for p in rawProjects {
            let name = jsonStr(p, "name")
            guard !name.isEmpty else { continue }
            let paused = (p["paused"] as? Bool) ?? false
            if paused { held.insert(name) }
            projMeta.append((name, paused))
        }
        let rawTasks = (json["tasks"] as? [[String: Any]]) ?? []
        let parsed = rawTasks.compactMap { TaskItem(json: $0, heldProjects: held, now: now) }
        self.tasks = parsed

        // Include any project names present on tasks even if not listed in projects[].
        var seenNames = Set(projMeta.map(\.0))
        for t in parsed where !t.project.isEmpty && !seenNames.contains(t.project) {
            seenNames.insert(t.project)
            projMeta.append((t.project, false))
        }

        let order = ["review": 0, "asks": 1, "running": 1, "open": 2]
        func rank(_ ts: [TaskItem]) -> Int {
            if ts.isEmpty { return 4 }
            if ts.contains(where: { $0.state == "asks" }) { return 0 }
            if ts.contains(where: { $0.state == "review" }) { return 1 }
            if ts.contains(where: { $0.state == "running" }) { return 2 }
            return 3
        }
        let built: [(Int, TaskProject)] = projMeta.enumerated().compactMap { idx, entry in
            let (name, paused) = entry
            let ts = parsed.filter { $0.project == name }
            if ts.isEmpty { return nil }
            let live = ts.filter { !$0.isDone }.sorted {
                let l = order[$0.state] ?? 3
                let r = order[$1.state] ?? 3
                return l != r ? l < r : $0.pos < $1.pos
            }
            let done = ts.filter(\.isDone).sorted { $0.doneAt > $1.doneAt }
            return (idx, TaskProject(name: name, paused: paused, live: live, done: done))
        }
        let sorted = built.sorted {
            let l = rank($0.1.live)
            let r = rank($1.1.live)
            return l != r ? l < r : $0.0 < $1.0
        }.map(\.1)

        self.projects = sorted.filter { !$0.live.isEmpty }
        self.folded = sorted.filter { $0.live.isEmpty }.map(\.name)
        self.archived = Int(jsonInt64(json, "archived"))
    }
}

/// One search match from `api/search` matching `crates/core/src/search.rs`.
public struct SearchHit: Identifiable, Equatable, Sendable {
    public let id: String
    /// Where the hit came from: "chat", "thread", or "worker".
    public let place: String
    public let log: String
    public let name: String
    public let eventId: Int64
    public let t: Double
    public let type: String
    public let lane: String
    public let who: String
    /// Alternating non-match and match segments; odd indices are highlighted.
    public let parts: [String]

    public var isUser: Bool {
        type == "user" || (type == "voice" && who == "user")
    }

    public var tag: String {
        switch place {
        case "thread": return "Thread"
        case "worker": return "Shikigami"
        default: return lane == "t" ? "Trajectory" : ""
        }
    }

    public var text: String { parts.joined() }

    public init?(json: [String: Any]) {
        let rawParts: [String]
        if let arr = json["parts"] as? [String], !arr.isEmpty {
            rawParts = arr
        } else {
            let fallback = jsonStr(json, "text")
            if fallback.isEmpty { return nil }
            rawParts = [fallback]
        }
        let place = jsonStr(json, "in").isEmpty ? jsonStr(json, "kind") : jsonStr(json, "in")
        let log = jsonStr(json, "log").isEmpty ? jsonStr(json, "ref") : jsonStr(json, "log")
        let eventId = jsonInt64(json, "id")
        let t = jsonDouble(json, "t")
        let resolvedPlace = place.isEmpty ? "chat" : place
        self.id = "\(resolvedPlace):\(log):\(eventId):\(t)"
        self.place = resolvedPlace
        self.log = log
        let rawName = jsonStr(json, "name")
        self.name = rawName.isEmpty ? jsonStr(json, "where") : rawName
        self.eventId = eventId
        self.t = t
        self.type = jsonStr(json, "type")
        let rawLane = jsonStr(json, "lane")
        self.lane = rawLane.isEmpty ? "c" : rawLane
        self.who = jsonStr(json, "who")
        self.parts = rawParts
    }
}

/// One watch rule from `api/watches` matching `crates/core/src/watches.rs`.
public struct WatchRule: Identifiable, Equatable, Sendable {
    public let id: String
    public let group: String
    public let title: String
    public let sub: String
    public let at: Double
    public let every: String
    public let running: Bool
    public let ownerThread: String
    public let ownerThreadName: String

    public init?(json: [String: Any]) {
        guard let id = json["id"] as? String, !id.isEmpty else { return nil }
        self.id = id
        let g = jsonStr(json, "group")
        self.group = g.isEmpty ? (jsonStr(json, "trigger").isEmpty ? "ping" : jsonStr(json, "trigger")) : g
        self.title = jsonStr(json, "title")
        let sub = jsonStr(json, "sub")
        self.sub = sub.isEmpty ? jsonStr(json, "target") : sub
        self.at = jsonDouble(json, "at")
        self.every = jsonStr(json, "every")
        self.running = (json["running"] as? Bool) ?? false
        self.ownerThread = jsonStr(json, "owner_thread")
        self.ownerThreadName = jsonStr(json, "owner_thread_name")
    }
}

/// One stored secret's metadata from `api/secrets` (never its value).
public struct SecretEntry: Identifiable, Equatable, Sendable {
    public let name: String
    public let label: String
    public let when: Double
    public let by: String

    public var id: String { name }

    public init?(json: [String: Any]) {
        guard let name = json["name"] as? String, !name.isEmpty else { return nil }
        self.name = name
        let lbl = jsonStr(json, "label")
        self.label = lbl.isEmpty ? name : lbl
        let t = jsonDouble(json, "t")
        self.when = t > 0 ? t : jsonDouble(json, "when")
        let by = jsonStr(json, "by")
        self.by = by.isEmpty ? jsonStr(json, "from") : by
    }
}

/// One image or file in `api/gallery`.
public struct GalleryItem: Identifiable, Equatable, Sendable {
    public let id: String
    public let type: String
    public let file: String
    public let name: String
    public let bytes: Int64
    public let kind: String
    public let from: String
    public let t: Double

    public var isImage: Bool { type == "image" }

    public var fileRef: FileRef {
        FileRef(id: file, name: name.isEmpty ? file : name, size: bytes, kind: kind)
    }

    public init?(json: [String: Any]) {
        let file = jsonStr(json, "file")
        guard !file.isEmpty else { return nil }
        let type = jsonStr(json, "type").isEmpty ? jsonStr(json, "kind") : jsonStr(json, "type")
        let t = jsonDouble(json, "t")
        self.id = "\(type):\(file):\(t)"
        self.type = type
        self.file = file
        self.name = jsonStr(json, "name")
        let b = jsonInt64(json, "bytes")
        self.bytes = b > 0 ? b : jsonInt64(json, "size")
        self.kind = jsonStr(json, "kind")
        self.from = jsonStr(json, "from")
        self.t = t
    }
}

/// One tool call from `api/audit`.
public struct AuditEntry: Identifiable, Equatable, Sendable {
    public let id: String
    public let t: Double
    public let who: String
    public let tool: String
    public let input: String
    public let failed: Bool
    public let shortTool: String
    public let what: String

    private static let whatKeys = [
        "command", "file_path", "path", "pattern", "url", "query",
        "description", "prompt", "to", "task", "worker", "session", "window",
    ]

    private static func computeShortTool(_ tool: String) -> String {
        guard tool.hasPrefix("mcp__") else { return tool }
        let afterPrefix = tool.index(tool.startIndex, offsetBy: 5)
        if let sep = tool[afterPrefix...].range(of: "__"), sep.lowerBound > afterPrefix {
            return String(tool[sep.upperBound...])
        }
        return tool
    }

    private static func computeWhat(_ input: String) -> String {
        guard let data = input.data(using: .utf8),
              let obj = try? JSONSerialization.jsonObject(with: data) as? [String: Any] else {
            return input == "{}" ? "" : input
        }
        for k in whatKeys {
            if let v = obj[k] as? String {
                let line = v.trimmingCharacters(in: .whitespacesAndNewlines)
                    .split(separator: "\n", maxSplits: 1).first.map(String.init) ?? ""
                if !line.isEmpty { return line }
            }
        }
        return input == "{}" ? "" : input
    }

    public init?(json: [String: Any], index: Int) {
        let tool = jsonStr(json, "tool")
        let who = jsonStr(json, "who")
        if tool.isEmpty && who.isEmpty { return nil }
        let t = jsonDouble(json, "t")
        let input = jsonStr(json, "input")
        self.id = "\(index):\(t):\(tool)"
        self.t = t
        self.who = who
        self.tool = tool
        self.input = input
        self.failed = (json["failed"] as? Bool) ?? false
        self.shortTool = AuditEntry.computeShortTool(tool)
        self.what = AuditEntry.computeWhat(input)
    }
}

/// Tracks open "asks" cards across chat and trajectory lanes.
public final class AsksTracker {
    var open: [String: (ChatLog, String)] = [:]
    public init() {}
}

/// Pure event-log reducer for one lane (chat `"c"` or trajectory `"t"`), matching `Chat.kt`.
public final class ChatLog {
    public private(set) var revision: UInt64 = 0
    public private(set) var items: [ChatItem] = [] {
        didSet { revision &+= 1 }
    }
    public private(set) var said: [Int64: String] = [:]

    private let lane: String
    private let asks: AsksTracker
    private let calendar: Calendar
    private let compactTurns: Bool

    private var lastUser: Int64 = 0
    private var between = false
    private var turn: Int64 = 0
    private var dayKey: String?
    private var activityKey: String?
    private var activityTurnId: Int64 = 0
    private struct WatchEntry {
        var msgKey: String
        var msgId: Int64
        var trigKey: String?
        var baseWhy: String
        var count: Int
        var countedTurns: Set<Int64>
        var updatedAt: Double
        var appliedIds: Set<Int64>
    }

    private var liveActivityByTurn: [Int64: String] = [:]
    private var seenFrom: [Int64: String] = [:]
    private var watchEntries: [String: WatchEntry] = [:]
    private var watchByMsgId: [Int64: String] = [:]
    private var turnWatchId: [Int64: String] = [:]
    private var turnWhy: [Int64: String] = [:]
    private var msgRootId: [Int64: Int64] = [:]
    private var appliedMsgIds: [Int64: Set<Int64>] = [:]
    private var msgTrigKey: [Int64: String] = [:]
    private var detachedInterimByTurn: [Int64: [ActivityStep]] = [:]
    private struct ToolLocation {
        let itemKey: String
        let stepIdx: Int
    }
    private var tools: [String: ToolLocation] = [:]
    private var notes: [String: String] = [:]
    private var approvals: [String: String] = [:]
    private var outcomes: [String: ApprovalDone] = [:]
    private var msgAt: [Int64: String] = [:]
    private var itemTurnId: [String: Int64] = [:]
    private var turnItemKeys: [Int64: [String]] = [:]
    private var keyIndex: [String: Int] = [:]
    private var openApprovalCount = 0
    private var spoken: Set<Int64> = []
    private var seenIds: Set<Int64> = []
    private var seq = 0
    private var lastSaid: String?
    private var pendingUpdates: [ChatRowUpdate] = []

    public static let repeatSeconds: Double = 900.0
    private static let endedVerbs = [
        "done": "finished", "failed": "failed", "stopped": "was stopped", "interrupted": "was interrupted",
    ]
    private static let workerCards: Set<String> = ["summoned", "done", "failed", "asking"]

    public init(
        lane: String = "c",
        asks: AsksTracker = AsksTracker(),
        calendar: Calendar = .current,
        compactTurns: Bool = false
    ) {
        self.lane = lane
        self.asks = asks
        self.calendar = calendar
        self.compactTurns = compactTurns
    }

    public var waitingApprovals: Int {
        openApprovalCount
    }

    /// O(1) index lookup for a rendered item key.
    public func indexOfKey(_ key: String) -> Int? {
        keyIndex[key]
    }

    /// Unsettled approval items in display order, resolved from the approval index without scanning all rows.
    public var openApprovalItems: [ChatItem] {
        guard openApprovalCount > 0 else { return [] }
        var indexed: [(Int, ChatItem)] = []
        indexed.reserveCapacity(openApprovalCount)
        for (aid, itemKey) in approvals where outcomes[aid] == nil {
            guard let idx = keyIndex[itemKey], idx < items.count else { continue }
            let item = items[idx]
            if case .approval(_, _, _, _, _, _, _, let outcome, _, _, _, _, _, _, _, _) = item, outcome == nil {
                indexed.append((idx, item))
            }
        }
        indexed.sort { $0.0 < $1.0 }
        return indexed.map(\.1)
    }

    /// Drops the oldest items when `items.count > maxItems` and prunes dead entries across index maps.
    /// Returns true if any leading items were removed.
    @discardableResult
    public func trimHead(keepingLast maxItems: Int) -> Bool {
        guard maxItems > 0, items.count > maxItems else { return false }
        let dropCount = items.count - maxItems
        items.removeFirst(dropCount)
        keyIndex.removeAll(keepingCapacity: true)
        var minKeptEventId: Int64 = Int64.max
        for i in items.indices {
            let k = items[i].id
            keyIndex[k] = i
            if k.hasPrefix("e"), let eid = Int64(k.dropFirst()), eid > 0, eid < minKeptEventId {
                minKeptEventId = eid
            }
        }
        if let ak = activityKey, keyIndex[ak] == nil {
            activityKey = nil
            activityTurnId = 0
        }
        liveActivityByTurn = liveActivityByTurn.filter { keyIndex[$0.value] != nil }
        itemTurnId = itemTurnId.filter { keyIndex[$0.key] != nil }
        turnItemKeys.removeAll(keepingCapacity: true)
        for (k, tid) in itemTurnId {
            turnItemKeys[tid, default: []].append(k)
        }
        let activeTurns = Set(turnItemKeys.keys).union(liveActivityByTurn.keys)
        watchEntries = watchEntries.filter { keyIndex[$0.value.msgKey] != nil }
        watchByMsgId = watchByMsgId.filter { watchEntries[$0.value] != nil }
        turnWatchId = turnWatchId.filter { watchEntries[$0.value] != nil || activeTurns.contains($0.key) }
        turnWhy = turnWhy.filter { activeTurns.contains($0.key) }
        detachedInterimByTurn = detachedInterimByTurn.filter { activeTurns.contains($0.key) }
        seenFrom = seenFrom.filter {
            !$0.value.isEmpty ? keyIndex[$0.value] != nil : activeTurns.contains($0.key)
        }
        tools = tools.filter { keyIndex[$0.value.itemKey] != nil }
        notes = notes.filter { keyIndex[$0.value] != nil }
        approvals = approvals.filter { keyIndex[$0.value] != nil }
        if outcomes.count > maxItems {
            outcomes = outcomes.filter { approvals[$0.key] != nil }
        }
        msgAt = msgAt.filter { keyIndex[$0.value] != nil }
        for mid in msgAt.keys where mid > 0 && mid < minKeptEventId {
            minKeptEventId = mid
        }
        msgRootId = msgRootId.filter { msgAt[$0.value] != nil }
        appliedMsgIds = appliedMsgIds.filter { msgAt[$0.key] != nil }
        msgTrigKey = msgTrigKey.filter { msgAt[$0.key] != nil && keyIndex[$0.value] != nil }
        let threshold = minKeptEventId == Int64.max ? 0 : minKeptEventId
        if threshold > 0 {
            said = said.filter { $0.key >= threshold || msgAt[$0.key] != nil }
            spoken = spoken.filter { $0 >= threshold || msgAt[$0] != nil }
            seenIds = seenIds.filter { $0 >= threshold }
        }
        asks.open = asks.open.filter { !($0.value.0 === self && keyIndex[$0.value.1] == nil) }
        pendingUpdates.removeAll { keyIndex[$0.key] == nil }
        var openCount = 0
        for (aid, itemKey) in approvals where outcomes[aid] == nil {
            if let idx = keyIndex[itemKey], idx < items.count,
               case .approval(_, _, _, _, _, _, _, let outcome, _, _, _, _, _, _, _, _) = items[idx],
               outcome == nil {
                openCount += 1
            }
        }
        openApprovalCount = openCount
        return true
    }

    /// Returns and clears row updates produced since the last drain; history replay discards them.
    public func drainUpdates() -> [ChatRowUpdate] {
        guard !pendingUpdates.isEmpty else { return [] }
        let out = pendingUpdates
        pendingUpdates.removeAll(keepingCapacity: true)
        return out
    }

    @discardableResult
    private func put(_ item: ChatItem) -> Int {
        items.append(item)
        let idx = items.count - 1
        keyIndex[item.id] = idx
        lastSaid = nil
        return idx
    }

    @discardableResult
    private func addTrig(key: String, why: String) -> String? {
        if !why.isEmpty && why == lastSaid { return nil }
        put(.trig(key: key, text: why.isEmpty ? "on its own" : "after \(why)"))
        return key
    }

    private func addNote(text: String, level: String, t: Double, key: String) {
        if let itemKey = notes[text], let idx = keyIndex[itemKey],
           case .note(let k, let txt, let lvl, let n, let prevT) = items[idx],
           t - prevT < ChatLog.repeatSeconds {
            items[idx] = .note(key: k, text: txt, level: lvl, count: n + 1, t: t > 0 ? t : prevT)
            return
        }
        notes[text] = key
        put(.note(key: key, text: text, level: level, count: 1, t: t))
    }

    public func local(_ text: String, level: String = "error") {
        activityKey = nil
        seq += 1
        put(.note(key: "local\(seq)", text: text, level: level, count: 1, t: Date().timeIntervalSince1970))
    }

    private func keyOf(_ ev: [String: Any]) -> String {
        if let n = ev["id"] as? NSNumber {
            return "e\(n.int64Value)"
        }
        if let s = ev["id"] as? String {
            return "s\(s)"
        }
        seq += 1
        return "x\(seq)"
    }

    private func daily(_ t: Double) {
        guard t > 0 else { return }
        let comps = calendar.dateComponents([.year, .month, .day], from: Date(timeIntervalSince1970: t))
        let k = "\(comps.year ?? 0)-\(comps.month ?? 0)-\(comps.day ?? 0)"
        if k != dayKey {
            dayKey = k
            put(.day(key: "d\(k)", t: t))
        }
    }

    func settleAsk(atKey key: String, word: String) {
        guard let index = keyIndex[key], index < items.count,
              case .worker(let k, let ev, let name, let w, let txt, let m, let cwd, let eff, _, let sid, let stitle) = items[index] else {
            return
        }
        items[index] = .worker(key: k, event: ev, name: name, worker: w, text: txt, model: m, cwd: cwd, effort: eff, settled: word,
            swarmId: sid, swarmTitle: stitle)
    }

    private func setItemTurn(_ key: String, _ turnId: Int64) {
        if let old = itemTurnId[key] {
            if old == turnId { return }
            if var keys = turnItemKeys[old] {
                keys.removeAll { $0 == key }
                if keys.isEmpty { turnItemKeys.removeValue(forKey: old) } else { turnItemKeys[old] = keys }
            }
        }
        itemTurnId[key] = turnId
        turnItemKeys[turnId, default: []].append(key)
    }

    private func removeItemTurn(_ key: String) {
        guard let old = itemTurnId.removeValue(forKey: key) else { return }
        if var keys = turnItemKeys[old] {
            keys.removeAll { $0 == key }
            if keys.isEmpty { turnItemKeys.removeValue(forKey: old) } else { turnItemKeys[old] = keys }
        }
    }

    private func activityIndex(for key: String?) -> Int? {
        guard let key, let idx = keyIndex[key], idx < items.count, case .activity = items[idx] else {
            return nil
        }
        return idx
    }

    private func msgIndex(_ id: Int64) -> Int? {
        guard let key = msgAt[id], let idx = keyIndex[key] else { return nil }
        return idx
    }

    private func refreshKeyIndex(from start: Int) {
        if start <= 0 {
            keyIndex.removeAll(keepingCapacity: true)
        }
        let first = max(0, start)
        guard first < items.count else { return }
        for i in first..<items.count {
            keyIndex[items[i].id] = i
        }
    }

    @discardableResult
    private func removeItems(_ keys: Set<String>) -> Int? {
        guard !keys.isEmpty else { return nil }
        var start: Int?
        for k in keys {
            if let idx = keyIndex[k] { start = min(start ?? idx, idx) }
        }
        guard let first = start else { return nil }
        items.removeAll { keys.contains($0.id) }
        for k in keys {
            keyIndex.removeValue(forKey: k)
            removeItemTurn(k)
        }
        refreshKeyIndex(from: first)
        return first
    }

    @discardableResult
    private func removeItemKey(_ key: String) -> Int? {
        guard let idx = keyIndex[key] else { return nil }
        items.remove(at: idx)
        keyIndex.removeValue(forKey: key)
        removeItemTurn(key)
        refreshKeyIndex(from: idx)
        return idx
    }

    /// Diagnostic system notices (cache invalidation, compaction) stay in the trajectory and out of chat.
    private func isQuietSystem(_ ev: [String: Any]) -> Bool {
        guard jsonStr(ev, "type") == "system" else { return false }
        if (ev["quiet"] as? Bool) ?? false { return true }
        let text = jsonStr(ev, "text")
        return text.hasPrefix("cache invalidated:")
            || text == "Older context was compacted"
            || text == "Context compacted."
            || text.hasPrefix("Compacting older context")
    }

    public func add(_ ev: [String: Any]) {
        let type = jsonStr(ev, "type")
        if type == "voice" {
            var copy = ev
            copy["type"] = jsonStr(ev, "who") == "user" ? "user" : "assistant"
            copy["voice"] = true
            add(copy)
            return
        }
        let eventId = jsonInt64(ev, "id")
        if eventId > 0 {
            if seenIds.contains(eventId) { return }
            seenIds.insert(eventId)
        }
        if lane != "t" && isQuietSystem(ev) { return }
        let t = jsonDouble(ev, "t")
        let key = keyOf(ev)

        if type == "approval_done" {
            let aid = jsonStr(ev, "aid")
            let done = ApprovalDone(
                outcome: jsonStr(ev, "outcome"),
                chosen: jsonStr(ev, "chosen"),
                note: jsonStr(ev, "note"),
                by: jsonStr(ev, "by")
            )
            if outcomes[aid] == nil, approvals[aid] != nil {
                openApprovalCount = max(0, openApprovalCount - 1)
            }
            outcomes[aid] = done
            if let itemKey = approvals[aid], let idx = keyIndex[itemKey],
               case .approval(let k, let a, let who, let act, let tgt, let det, let exp, _, let opts, let sub, let suba, _, let sec, let w, let sid, let stitle) = items[idx] {
                items[idx] = .approval(
                    key: k, aid: a, who: who, action: act, target: tgt, detail: det, expires: exp,
                    outcome: done.outcome, options: opts, sub: sub, subagent: suba, done: done, secret: sec, worker: w,
                    swarmId: sid, swarmTitle: stitle
                )
            }
            return
        }

        if type == "offer" {
            let re = jsonInt64(ev, "re")
            if let idx = msgIndex(re),
               case .msg(let k, let role, let txt, let imgs, let mt, let files, let anc, let rep, let th, let tn, let snd, _, let v, let tr, let tag) = items[idx] {
                items[idx] = .msg(
                    key: k, role: role, text: txt, images: imgs, t: mt, files: files, anchor: anc,
                    reply: rep, thread: th, threadName: tn, sender: snd, offer: true, voiced: v, trace: tr, tag: tag
                )
            }
            return
        }

        if type == "turn_done" {
            if compactTurns {
                let merged = (ev["merged_turn_ids"] as? [NSNumber])?.map(\.int64Value) ?? []
                compactTrackedTurn(
                    turnId: jsonInt64(ev, "turn_id"),
                    mergedTurnIds: merged,
                    finalId: jsonInt64(ev, "final_id"),
                    steps: Int(jsonInt64(ev, "steps")),
                    thoughts: Int(jsonInt64(ev, "thoughts")),
                    duration: jsonDouble(ev, "duration"),
                    watchId: jsonStr(ev, "watch_id"),
                    replaces: jsonInt64(ev, "replaces"),
                    evT: t
                )
            }
            return
        }

        let fId = jsonInt64(ev, "from")
        let evTurnId = jsonInt64(ev, "turn_id")
        let evWatchId = jsonStr(ev, "watch_id")
        let evWhy = jsonStr(ev, "why")
        let replaces = jsonInt64(ev, "replaces")
        if !evWatchId.isEmpty {
            if evTurnId > 0 { turnWatchId[evTurnId] = evWatchId }
            if fId > 0 { turnWatchId[fId] = evWatchId }
        }
        if !evWhy.isEmpty {
            if evTurnId > 0 { turnWhy[evTurnId] = evWhy }
            if fId > 0 { turnWhy[fId] = evWhy }
        }

        let willReplaceInPlace: Bool = {
            guard type == "assistant" && compactTurns && replaces > 0 else { return false }
            if !evWatchId.isEmpty {
                let resolvedWid = watchEntries[evWatchId] != nil ? evWatchId : (watchByMsgId[replaces] ?? evWatchId)
                if let entry = watchEntries[resolvedWid], msgIndex(entry.msgId) != nil { return true }
            }
            return resolveRootMsgId(replaces) != nil
        }()
        let hidden = type == "tool_result"
            || (type == "tool" && (jsonStr(ev, "name") == "mcp__seimei__summon" || jsonStr(ev, "name") == "AskUserQuestion"))
            || ((type == "update" || type == "reasoning") && jsonStr(ev, "text").trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
            || type == "voice_end" || type == "voice_summary"
            || (type == "worker" && (jsonStr(ev, "event") == "replied" || jsonStr(ev, "event") == "settled"))
        if !willReplaceInPlace && !hidden { daily(t) }

        let turnId = jsonInt64(ev, "turn")
        if lane == "t" && turnId > 0 && turnId != turn && type != "tool_result" {
            turn = turnId
            activityKey = nil
            addTrig(key: "g\(key)", why: jsonStr(ev, "why"))
        } else if lane == "t" && turnId == 0 {
            turn = 0
        }

        if lane == "c" && fId > 0 && type != "tool_result" && type != "user" {
            if seenFrom[fId] == nil && !willReplaceInPlace {
                activityKey = nil
                if let tk = addTrig(key: "from\(key)", why: evWhy) {
                    seenFrom[fId] = tk
                } else {
                    seenFrom[fId] = ""
                }
            }
        }

        if type == "tool" && (jsonStr(ev, "name") == "mcp__seimei__summon" || jsonStr(ev, "name") == "AskUserQuestion") {
            return
        }

        if type == "tool" {
            let call = ToolCall(
                id: jsonStr(ev, "tool_id"),
                name: jsonStr(ev, "name"),
                summary: jsonStr(ev, "summary"),
                running: true,
                error: false,
                out: "",
                command: jsonStr(ev, "command")
            )
            let step = ActivityStep.tool(call)
            let existingIdx: Int?
            if evTurnId > 0 {
                existingIdx = liveActivityByTurn[evTurnId].flatMap { activityIndex(for: $0) }
            } else {
                existingIdx = activityTurnId == 0 ? activityIndex(for: activityKey) : nil
            }
            if let idx = existingIdx, case .activity(let k, var steps) = items[idx] {
                items[idx] = .day(key: "", t: 0)
                steps.append(step)
                items[idx] = .activity(key: k, steps: steps)
                tools[call.id] = ToolLocation(itemKey: k, stepIdx: steps.count - 1)
            } else {
                put(.activity(key: key, steps: [step]))
                if evTurnId > 0 {
                    setItemTurn(key, evTurnId)
                    liveActivityByTurn[evTurnId] = key
                } else {
                    activityTurnId = 0
                    activityKey = key
                }
                tools[call.id] = ToolLocation(itemKey: key, stepIdx: 0)
            }
            return
        }

        if type == "tool_result" {
            let tid = jsonStr(ev, "tool_id")
            guard let loc = tools[tid], let idx = keyIndex[loc.itemKey],
                  case .activity(let k, var steps) = items[idx],
                  loc.stepIdx < steps.count,
                  case .tool(var c) = steps[loc.stepIdx], c.id == tid, c.running else { return }
            let isErr = (ev["error"] as? Bool) ?? false
            let outText = jsonStr(ev, "text")
            c.running = false
            c.error = isErr
            c.out = (!outText.isEmpty || !c.command.isEmpty) ? outText : "No output"
            items[idx] = .day(key: "", t: 0)
            steps[loc.stepIdx] = .tool(c)
            items[idx] = .activity(key: k, steps: steps)
            return
        }

        if type == "update" || type == "reasoning" {
            let text = jsonStr(ev, "text").trimmingCharacters(in: .whitespacesAndNewlines)
            if text.isEmpty { return }
            let step = ActivityStep.thought(text)
            let existingIdx: Int?
            if evTurnId > 0 {
                existingIdx = liveActivityByTurn[evTurnId].flatMap { activityIndex(for: $0) }
            } else {
                existingIdx = activityTurnId == 0 ? activityIndex(for: activityKey) : nil
            }
            if let idx = existingIdx, case .activity(let k, var steps) = items[idx] {
                items[idx] = .day(key: "", t: 0)
                steps.append(step)
                items[idx] = .activity(key: k, steps: steps)
            } else {
                put(.activity(key: key, steps: [step]))
                if evTurnId > 0 {
                    setItemTurn(key, evTurnId)
                    liveActivityByTurn[evTurnId] = key
                } else {
                    activityTurnId = 0
                    activityKey = key
                }
            }
            return
        }

        let isQueued = (ev["queued"] as? Bool) ?? false
        activityKey = nil
        let id = eventId
        if type == "voice_end" || type == "voice_summary" { return }

        if type == "user" || type == "assistant" {
            let text = jsonStr(ev, "text")
            if id > 0 { said[id] = text }
            let re = jsonInt64(ev, "re")
            if type == "assistant" && evTurnId > 0 {
                liveActivityByTurn.removeValue(forKey: evTurnId)
            }
            if type == "assistant" && compactTurns && !evWatchId.isEmpty && replaces > 0 {
                let resolvedWid = watchEntries[evWatchId] != nil ? evWatchId : (watchByMsgId[replaces] ?? evWatchId)
                if var entry = watchEntries[resolvedWid], !entry.appliedIds.contains(id),
                   let rootIdx = msgIndex(entry.msgId),
                   case .msg(let rk, let rRole, let rText, let rImgs, _, let rFiles, let rAnc, let rRep, let rTh, let rTn, let rSnd, let rOffer, let rVoiced, let rTrace, let rTag) = items[rootIdx] {
                    let sameTurn = evTurnId > 0 && itemTurnId[rk] == evTurnId
                    if sameTurn {
                        let trimmed = rText.trimmingCharacters(in: .whitespacesAndNewlines)
                        if !trimmed.isEmpty {
                            detachedInterimByTurn[evTurnId, default: []].append(.interim(id: replaces, text: rText))
                        }
                    }
                    items[rootIdx] = .msg(
                        key: rk, role: rRole, text: text, images: rImgs, t: t > 0 ? t : entry.updatedAt,
                        files: rFiles, anchor: rAnc, reply: rRep, thread: rTh, threadName: rTn,
                        sender: rSnd, offer: rOffer, voiced: rVoiced, trace: sameTurn ? rTrace : nil, tag: rTag
                    )
                    said[entry.msgId] = text
                    if evTurnId == 0 || !entry.countedTurns.contains(evTurnId) {
                        entry.count += 1
                        if evTurnId > 0 { entry.countedTurns.insert(evTurnId) }
                    }
                    if evTurnId > 0 { setItemTurn(rk, evTurnId) }
                    if t > 0 { entry.updatedAt = t }
                    if id > 0 {
                        entry.appliedIds.insert(id)
                        watchByMsgId[id] = resolvedWid
                        msgRootId[id] = entry.msgId
                    }
                    if fId > 0, let dupKey = seenFrom[fId], !dupKey.isEmpty, dupKey != entry.trigKey {
                        removeItemKey(dupKey)
                    }
                    updateWatchTrig(entry: &entry)
                    watchEntries[resolvedWid] = entry
                    if lane == "c" { pendingUpdates.append(ChatRowUpdate(key: rk, kind: .updated)) }
                    return
                }
            }
            if type == "assistant" && compactTurns && replaces > 0,
               let rootId = resolveRootMsgId(replaces),
               !(appliedMsgIds[rootId]?.contains(id) ?? false),
               let rootIdx = msgIndex(rootId),
               case .msg(let rk, let rRole, let rText, let rImgs, let rT, let rFiles, let rAnc, let rRep, let rTh, let rTn, let rSnd, let rOffer, let rVoiced, let rTrace, let rTag) = items[rootIdx] {
                let sameTurn = evTurnId > 0 && itemTurnId[rk] == evTurnId
                if sameTurn {
                    let trimmed = rText.trimmingCharacters(in: .whitespacesAndNewlines)
                    if !trimmed.isEmpty {
                        detachedInterimByTurn[evTurnId, default: []].append(.interim(id: replaces, text: rText))
                    }
                }
                items[rootIdx] = .msg(
                    key: rk, role: rRole, text: text, images: rImgs, t: t > 0 ? t : rT,
                    files: rFiles, anchor: rAnc, reply: rRep, thread: rTh, threadName: rTn,
                    sender: rSnd, offer: rOffer, voiced: rVoiced, trace: rTrace, tag: rTag
                )
                said[rootId] = text
                if id > 0 {
                    msgRootId[id] = rootId
                    appliedMsgIds[rootId, default: [rootId]].insert(id)
                }
                if evTurnId > 0 { setItemTurn(rk, evTurnId) }
                if fId > 0, let dupKey = seenFrom[fId], !dupKey.isEmpty, dupKey != msgTrigKey[rootId] {
                    removeItemKey(dupKey)
                }
                if lane == "c" { pendingUpdates.append(ChatRowUpdate(key: rk, kind: .updated)) }
                return
            }
            let anchor: Anchor?
            if type == "user" && !jsonStr(ev, "quote").isEmpty {
                let qLane = jsonStr(ev, "quote_lane")
                anchor = Anchor(
                    text: anchorText(jsonStr(ev, "quote")),
                    goto: "e\(jsonInt64(ev, "quote_id"))",
                    lane: qLane.isEmpty ? "t" : qLane
                )
            } else if type == "assistant" && re > 0
                        && ((ev["re_pin"] as? Bool ?? false) || re != lastUser || between)
                        && (said[re] != nil || !jsonStr(ev, "re_text").isEmpty) {
                anchor = Anchor(text: anchorText(said[re] ?? jsonStr(ev, "re_text")), goto: "e\(re)", lane: "c")
            } else {
                anchor = nil
            }
            if type == "user" {
                lastUser = id
                between = false
            } else if anchor != nil {
                between = false
            }
            let isVoice = (ev["voice"] as? Bool) ?? false
            if type == "user" && isVoice { spoken.insert(id) }
            let voiced = isVoice || (type == "assistant" && spoken.contains(re))
            let images = (ev["images"] as? [String]) ?? []
            let files = ((ev["files"] as? [[String: Any]]) ?? []).map { jsonFileRef($0) }
            let sender = (ev["from"] as? String) ?? ""
            let tag: MessageTag? = isQueued ? .queued : nil
            put(.msg(
                key: key, role: type, text: text, images: images, t: t, files: files,
                anchor: anchor, reply: (lane == "t" && type == "assistant") ? id : 0,
                thread: jsonStr(ev, "thread"), threadName: jsonStr(ev, "thread_name"),
                sender: sender, offer: false, voiced: voiced, trace: nil, tag: tag
            ))
            if id > 0 { msgAt[id] = key }
            if type == "assistant" && id > 0 {
                appliedMsgIds[id] = [id]
                if fId > 0, let tk = seenFrom[fId], !tk.isEmpty {
                    msgTrigKey[id] = tk
                }
            }
            if type == "assistant" && evTurnId > 0 { setItemTurn(key, evTurnId) }
            if type == "assistant" && compactTurns && !evWatchId.isEmpty && watchEntries[evWatchId] == nil && evTurnId == 0 {
                let trigKey = (fId > 0 ? seenFrom[fId] : nil).flatMap { $0.isEmpty ? nil : $0 }
                watchEntries[evWatchId] = WatchEntry(
                    msgKey: key, msgId: id, trigKey: trigKey,
                    baseWhy: evWhy, count: 1, countedTurns: [], updatedAt: t,
                    appliedIds: id > 0 ? [id] : []
                )
                if id > 0 { watchByMsgId[id] = evWatchId }
            }
            if lane == "c" && type == "assistant" {
                pendingUpdates.append(ChatRowUpdate(key: key, kind: .finished))
            }
            return
        }

        if jsonStr(ev, "lane") != "c" {
            between = true
        }

        switch type {
        case "system":
            addNote(text: noteText(ev), level: jsonStr(ev, "level"), t: t, key: key)
        case "worker":
            let event = jsonStr(ev, "event")
            let wid = jsonStr(ev, "worker")
            if event != "summoned", let (owner, itemKey) = asks.open.removeValue(forKey: wid) {
                let word: String
                if event == "settled" && jsonStr(ev, "by") == "user" {
                    word = "Done"
                } else if event == "replied" || event == "done" || event == "settled" {
                    word = "Answered"
                } else {
                    word = "Closed"
                }
                owner.settleAsk(atKey: itemKey, word: word)
            }
            if event == "replied" || event == "settled" {
                break
            } else if ChatLog.workerCards.contains(event) {
                if event == "asking" { asks.open[wid] = (self, key) }
                put(.worker(
                    key: key, event: event, name: jsonStr(ev, "name"), worker: wid,
                    text: jsonStr(ev, "text"), model: jsonStr(ev, "model"),
                    cwd: jsonStr(ev, "cwd"), effort: jsonStr(ev, "effort"), settled: nil,
                    swarmId: jsonStr(ev, "swarm_id"), swarmTitle: jsonStr(ev, "swarm_title")
                ))
                lastSaid = "\(jsonStr(ev, "name")) \(ChatLog.endedVerbs[event] ?? event)"
            } else {
                let what = event == "stopped" ? "was stopped" : "was interrupted by a restart"
                put(.note(key: key, text: "\(jsonStr(ev, "name")) \(what)", level: "", count: 1, t: t))
            }
        case "image":
            put(.shown(
                key: key, file: jsonStr(ev, "file"), caption: jsonStr(ev, "caption"),
                w: (ev["w"] as? Int) ?? 0, h: (ev["h"] as? Int) ?? 0,
                from: jsonStr(ev, "from"), worker: jsonStr(ev, "worker")
            ))
        case "file":
            put(.sent(
                key: key, file: jsonFileRef(ev, idOverride: jsonStr(ev, "file")),
                caption: jsonStr(ev, "caption"), t: t,
                from: jsonStr(ev, "from"), worker: jsonStr(ev, "worker")
            ))
        case "approval":
            let aid = jsonStr(ev, "aid")
            let rawOpts = (ev["options"] as? [[String: Any]]) ?? []
            let opts = rawOpts.map { o in
                let w = jsonStr(o, "where")
                return ApprovalOption(
                    id: jsonStr(o, "id"), label: jsonStr(o, "label"), kind: jsonStr(o, "kind"),
                    rule: jsonStr(o, "rule"), whereText: w.isEmpty ? jsonStr(o, "sub") : w,
                    broad: (o["broad"] as? Bool) ?? false
                )
            }
            let sec: SecretRequest? = (ev["secret"] as? [String: Any]).map { s in
                SecretRequest(
                    name: jsonStr(s, "name"), label: jsonStr(s, "label"), reason: jsonStr(s, "reason"),
                    multiline: (s["multiline"] as? Bool) ?? false, replaces: (s["replaces"] as? Bool) ?? false
                )
            }
            let done = outcomes[aid]
            if approvals[aid] == nil && done == nil { openApprovalCount += 1 }
            approvals[aid] = key
            put(.approval(
                key: key, aid: aid, who: jsonStr(ev, "who"), action: jsonStr(ev, "action"),
                target: jsonStr(ev, "target"), detail: jsonStr(ev, "detail"),
                expires: jsonDouble(ev, "expires"), outcome: done?.outcome,
                options: opts, sub: jsonStr(ev, "sub"), subagent: (ev["subagent"] as? Bool) ?? false,
                done: done, secret: sec, worker: jsonStr(ev, "worker"),
                swarmId: jsonStr(ev, "swarm_id"), swarmTitle: jsonStr(ev, "swarm_title")
            ))
        case "swarm":
            // A swarm lifecycle or board event (swarm.rs): the card opens the swarm's page.
            put(.swarm(
                key: key, event: jsonStr(ev, "event"), swarm: jsonStr(ev, "swarm"),
                title: jsonStr(ev, "title"), text: jsonStr(ev, "text"),
                from: jsonStr(ev, "from"), hop: Int(jsonInt64(ev, "hop"))
            ))
        case "rate_limit":
            put(.note(
                key: key, text: limitText(ev),
                level: jsonStr(ev, "status") == "rejected" ? "error" : "warn",
                count: 1, t: t
            ))
        default:
            break
        }
    }

    /// Updates (or inserts) the living trigger header for a recurring watch entry; returns true if indices shifted.
    @discardableResult
    private func updateWatchTrig(entry: inout WatchEntry) -> Bool {
        let label = watchHeaderText(why: entry.baseWhy, updatedAt: entry.updatedAt, count: entry.count)
        if let tk = entry.trigKey, let tIdx = keyIndex[tk], tIdx < items.count, items[tIdx].id == tk {
            items[tIdx] = .trig(key: tk, text: label)
            return false
        }
        if entry.count > 1, let mIdx = keyIndex[entry.msgKey], mIdx < items.count, items[mIdx].id == entry.msgKey {
            let tk = "from\(entry.msgKey)"
            items.insert(.trig(key: tk, text: label), at: mIdx)
            entry.trigKey = tk
            keyIndex[tk] = mIdx
            refreshKeyIndex(from: mIdx)
            return true
        }
        return false
    }

    /// Resolves any event id in a replacement chain (`R1 <- R2 <- R3`) to its mounted root message id.
    private func resolveRootMsgId(_ id: Int64) -> Int64? {
        guard id > 0 else { return nil }
        let root = msgRootId[id] ?? id
        return msgIndex(root) != nil ? root : nil
    }

    /// Folds activity blocks and interim replies from a tracked turn (and any merged pre-steer turns) into a TurnTrace on its final reply.
    /// Any chat-lane turn carrying `replaces` (recurring watches or autonomous continuation turns) edits its target bubble in place.
    private func compactTrackedTurn(
        turnId: Int64, mergedTurnIds: [Int64] = [], finalId: Int64,
        steps: Int, thoughts: Int, duration: Double,
        watchId: String = "", replaces: Int64 = 0, evT: Double = 0
    ) {
        guard turnId > 0, finalId > 0 else { return }
        let resolvedWatchId = !watchId.isEmpty
            ? watchId
            : (turnWatchId[turnId] ?? (replaces > 0 ? (watchByMsgId[replaces] ?? "") : ""))
        let existingEntry = resolvedWatchId.isEmpty ? nil : watchEntries[resolvedWatchId]
        let replacedRootId: Int64? = {
            if !resolvedWatchId.isEmpty {
                if existingEntry == nil && msgIndex(finalId) == nil {
                    return resolveRootMsgId(finalId)
                }
                return nil
            }
            if replaces > 0 {
                return resolveRootMsgId(replaces)
            }
            return msgIndex(finalId) == nil ? resolveRootMsgId(finalId) : nil
        }()
        let isNonWatchReplace = resolvedWatchId.isEmpty && replaces > 0 && replacedRootId != nil
        let alreadyApplied: Bool = {
            if let existingEntry { return existingEntry.appliedIds.contains(finalId) }
            if let rootId = replacedRootId { return appliedMsgIds[rootId]?.contains(finalId) ?? false }
            return false
        }()
        guard alreadyApplied || msgIndex(finalId) != nil else { return }

        let fk = "e\(finalId)"
        let targetRootId = existingEntry?.msgId ?? replacedRootId ?? finalId
        let targetKey = "e\(targetRootId)"
        let orderedTurns = mergedTurnIds + [turnId]
        let allTurns = Set(orderedTurns)
        var detachedInterims: [ActivityStep] = []
        for tid in orderedTurns {
            if let saved = detachedInterimByTurn.removeValue(forKey: tid) {
                detachedInterims.append(contentsOf: saved)
            }
        }
        var traceItems: [ActivityStep] = []
        var removeKeys: Set<String> = []
        var candidateIndices: Set<Int> = []
        if let targetIdx = keyIndex[targetKey] { candidateIndices.insert(targetIdx) }
        for tid in allTurns {
            for k in turnItemKeys[tid] ?? [] {
                if let idx = keyIndex[k] { candidateIndices.insert(idx) }
            }
        }
        for idx in candidateIndices.sorted() where idx < items.count {
            let item = items[idx]
            let k = item.id
            if k == targetKey {
                if !detachedInterims.isEmpty {
                    traceItems.append(contentsOf: detachedInterims)
                    detachedInterims.removeAll()
                }
                continue
            }
            guard k != fk, let itTurn = itemTurnId[k], allTurns.contains(itTurn) else { continue }
            switch item {
            case .activity(_, let actSteps):
                traceItems.append(contentsOf: actSteps)
                removeKeys.insert(k)
            case .msg(_, "assistant", let txt, let imgs, _, let files, _, _, _, _, _, _, _, let existingTrace, _):
                guard imgs.isEmpty && files.isEmpty else { continue }
                if let existingTrace { traceItems.append(contentsOf: existingTrace.items) }
                let trimmed = txt.trimmingCharacters(in: .whitespacesAndNewlines)
                if !trimmed.isEmpty {
                    let evId = k.hasPrefix("e") ? (Int64(k.dropFirst()) ?? 0) : 0
                    traceItems.append(.interim(id: evId, text: txt))
                }
                removeKeys.insert(k)
            default:
                break
            }
        }
        if !detachedInterims.isEmpty {
            traceItems.append(contentsOf: detachedInterims)
        }

        let toolSteps = traceItems.reduce(0) { acc, s in
            if case .tool = s { return acc + 1 }
            return acc
        }
        let interimSteps = traceItems.reduce(0) { acc, s in
            if case .interim = s { return acc + 1 }
            return acc
        }
        let thoughtSteps = traceItems.reduce(0) { acc, s in
            if case .thought = s { return acc + 1 }
            return acc
        }
        let failedCount = traceItems.reduce(0) { acc, s in
            if case .tool(let c) = s, c.error { return acc + 1 }
            return acc
        }
        let totalSteps = steps > 0 ? steps : (toolSteps + interimSteps)
        let totalThoughts = thoughts > 0 ? thoughts : thoughtSteps
        let trace: TurnTrace? = (!traceItems.isEmpty || totalSteps > 0 || totalThoughts > 0)
            ? TurnTrace(
                steps: totalSteps, thoughts: totalThoughts, duration: duration, failed: failedCount, items: traceItems
            )
            : nil

        for tid in allTurns { liveActivityByTurn.removeValue(forKey: tid) }

        if var entry = existingEntry, let rootIdx = msgIndex(entry.msgId),
           case .msg(let rk, let rRole, let rText, let rImgs, let rT, let rFiles, let rAnc, let rRep, let rTh, let rTn, let rSnd, let rOffer, let rVoiced, _, let rTag) = items[rootIdx] {
            var nextText = rText
            var nextImgs = rImgs
            var nextT = rT
            var nextFiles = rFiles
            if !alreadyApplied, let finalIdx = msgIndex(finalId),
               case .msg(_, "assistant", let fText, let fImgs, let fT, let fFiles, _, _, _, _, _, _, _, _, _) = items[finalIdx] {
                nextText = fText
                nextImgs = fImgs
                nextT = fT > 0 ? fT : (evT > 0 ? evT : rT)
                nextFiles = fFiles
                said[entry.msgId] = fText
                if !entry.countedTurns.contains(turnId) {
                    entry.count += 1
                    entry.countedTurns.insert(turnId)
                }
                if nextT > 0 { entry.updatedAt = nextT }
                entry.appliedIds.insert(finalId)
                if fk != rk { removeKeys.insert(fk) }
                watchByMsgId[finalId] = resolvedWatchId
                msgRootId[finalId] = entry.msgId
            }
            items[rootIdx] = .msg(
                key: rk, role: rRole, text: nextText, images: nextImgs, t: nextT, files: nextFiles,
                anchor: rAnc, reply: rRep, thread: rTh, threadName: rTn, sender: rSnd,
                offer: rOffer, voiced: rVoiced, trace: trace, tag: rTag
            )
            for tid in allTurns {
                if let dupTrig = seenFrom[tid], !dupTrig.isEmpty, dupTrig != entry.trigKey {
                    removeKeys.insert(dupTrig)
                }
            }
            removeItems(removeKeys)
            updateWatchTrig(entry: &entry)
            watchEntries[resolvedWatchId] = entry
            if lane == "c" { pendingUpdates.append(ChatRowUpdate(key: rk, kind: .updated)) }
            return
        }

        if isNonWatchReplace, let rootId = replacedRootId, let rootIdx = msgIndex(rootId),
           case .msg(let rk, let rRole, let rText, let rImgs, let rT, let rFiles, let rAnc, let rRep, let rTh, let rTn, let rSnd, let rOffer, let rVoiced, let rTrace, let rTag) = items[rootIdx] {
            var nextText = rText
            var nextImgs = rImgs
            var nextT = rT
            var nextFiles = rFiles
            if !alreadyApplied, let finalIdx = msgIndex(finalId),
               case .msg(_, "assistant", let fText, let fImgs, let fT, let fFiles, _, _, _, _, _, _, _, _, _) = items[finalIdx] {
                nextText = fText
                nextImgs = fImgs
                nextT = fT > 0 ? fT : (evT > 0 ? evT : rT)
                nextFiles = fFiles
                said[rootId] = fText
                appliedMsgIds[rootId, default: [rootId]].insert(finalId)
                msgRootId[finalId] = rootId
                if fk != rk { removeKeys.insert(fk) }
            }
            let mergedTrace: TurnTrace?
            if let newTrace = trace {
                if let existingTrace = rTrace {
                    mergedTrace = TurnTrace(
                        steps: existingTrace.steps + newTrace.steps,
                        thoughts: existingTrace.thoughts + newTrace.thoughts,
                        duration: existingTrace.duration + newTrace.duration,
                        failed: existingTrace.failed + newTrace.failed,
                        items: existingTrace.items + newTrace.items
                    )
                } else {
                    mergedTrace = newTrace
                }
            } else {
                mergedTrace = rTrace
            }
            items[rootIdx] = .msg(
                key: rk, role: rRole, text: nextText, images: nextImgs, t: nextT, files: nextFiles,
                anchor: rAnc, reply: rRep, thread: rTh, threadName: rTn, sender: rSnd,
                offer: rOffer, voiced: rVoiced, trace: mergedTrace, tag: rTag
            )
            for tid in allTurns {
                if let dupTrig = seenFrom[tid], !dupTrig.isEmpty, dupTrig != msgTrigKey[rootId] {
                    removeKeys.insert(dupTrig)
                }
            }
            removeItems(removeKeys)
            if lane == "c" { pendingUpdates.append(ChatRowUpdate(key: rk, kind: .updated)) }
            return
        }

        guard let finalIdx = msgIndex(targetRootId),
              case .msg(
                _, let fRole, let fText, let fImgs, let fT, let fFiles, let fAnc,
                let fRep, let fTh, let fTn, let fSnd, let fOffer, let fVoiced, _, let fTag
              ) = items[finalIdx], fRole == "assistant" else {
            return
        }
        if resolvedWatchId.isEmpty && trace == nil {
            if lane == "c" { pendingUpdates.append(ChatRowUpdate(key: targetKey, kind: .finished)) }
            return
        }

        items[finalIdx] = .msg(
            key: targetKey, role: fRole, text: fText, images: fImgs, t: fT, files: fFiles, anchor: fAnc,
            reply: fRep, thread: fTh, threadName: fTn, sender: fSnd, offer: fOffer, voiced: fVoiced,
            trace: trace, tag: fTag
        )

        removeItems(removeKeys)
        // Keep a promoted watch/event turn's trigger header directly above its compacted final reply.
        var foundTrigKey: String? = nil
        for tid in allTurns {
            if let trigKey = seenFrom[tid], !trigKey.isEmpty,
               let tIdx = keyIndex[trigKey],
               let targetIdxBefore = keyIndex[targetKey] {
                foundTrigKey = trigKey
                if tIdx + 1 != targetIdxBefore {
                    let trigItem = items.remove(at: tIdx)
                    keyIndex.removeValue(forKey: trigKey)
                    let adjusted = tIdx < targetIdxBefore ? targetIdxBefore - 1 : targetIdxBefore
                    let insertAt = min(adjusted, items.count)
                    items.insert(trigItem, at: insertAt)
                    keyIndex[trigKey] = insertAt
                    refreshKeyIndex(from: min(tIdx, insertAt))
                }
            }
        }
        if let foundTrigKey, msgTrigKey[targetRootId] == nil {
            msgTrigKey[targetRootId] = foundTrigKey
        }
        if !resolvedWatchId.isEmpty {
            let baseWhy = turnWhy[turnId] ?? ""
            let applied: Set<Int64> = Set([targetRootId, finalId].filter { $0 > 0 })
            watchEntries[resolvedWatchId] = WatchEntry(
                msgKey: targetKey, msgId: targetRootId, trigKey: foundTrigKey,
                baseWhy: baseWhy, count: 1, countedTurns: [turnId], updatedAt: fT > 0 ? fT : evT,
                appliedIds: applied
            )
            for mid in applied { watchByMsgId[mid] = resolvedWatchId }
        }
        if lane == "c" { pendingUpdates.append(ChatRowUpdate(key: targetKey, kind: .finished)) }
    }

    /// Compacts pre-turn_done historical turns (user and promoted watch/event turns) that have activity steps before a final reply.
    public func compactLegacy(includeLast: Bool = true) {
        guard compactTurns else { return }
        var ranges: [(start: Int, end: Int, startT: Double)] = []
        var segStart = 0
        var segT: Double = 0
        for (i, item) in items.enumerated() {
            switch item {
            case .msg(_, "user", _, _, let t, _, _, _, _, _, _, _, _, _, _):
                if i > segStart { ranges.append((segStart, i, segT)) }
                segStart = i + 1
                segT = t
            case .trig:
                if i > segStart { ranges.append((segStart, i, segT)) }
                segStart = i + 1
                segT = 0
            default:
                break
            }
        }
        if items.count > segStart { ranges.append((segStart, items.count, segT)) }
        if !includeLast && !ranges.isEmpty { ranges.removeLast() }

        var removeKeys: Set<String> = []
        var traceByFinalKey: [String: TurnTrace] = [:]

        for range in ranges {
            let slice = items[range.start..<range.end]
            if slice.contains(where: { itemTurnId[$0.id] != nil }) { continue }
            let broken = slice.contains { item in
                if case .note(_, let text, let level, _, _) = item {
                    return level == "error" || text.contains("Stopped")
                }
                return false
            }
            if broken { continue }

            var hasActivity = false
            var lastFinalKey: String?
            var lastFinalT: Double = 0
            for item in slice {
                switch item {
                case .activity:
                    hasActivity = true
                case .msg(let k, "assistant", _, let imgs, let mt, let files, _, _, _, _, _, _, _, let existingTrace, _):
                    if imgs.isEmpty && files.isEmpty && existingTrace == nil {
                        lastFinalKey = k
                        lastFinalT = mt
                    }
                default:
                    break
                }
            }
            guard hasActivity, let finalKey = lastFinalKey else { continue }

            var traceItems: [ActivityStep] = []
            var segRemovals: [String] = []
            for item in slice {
                let k = item.id
                if k == finalKey { continue }
                switch item {
                case .activity(_, let actSteps):
                    traceItems.append(contentsOf: actSteps)
                    segRemovals.append(k)
                case .msg(_, "assistant", let txt, let imgs, _, let files, _, _, _, _, _, _, _, let existingTrace, _):
                    guard imgs.isEmpty && files.isEmpty && existingTrace == nil else { continue }
                    let trimmed = txt.trimmingCharacters(in: .whitespacesAndNewlines)
                    if !trimmed.isEmpty {
                        let evId = k.hasPrefix("e") ? (Int64(k.dropFirst()) ?? 0) : 0
                        traceItems.append(.interim(id: evId, text: txt))
                    }
                    segRemovals.append(k)
                default:
                    break
                }
            }
            guard !traceItems.isEmpty else { continue }

            let steps = traceItems.reduce(0) { acc, s in
                switch s {
                case .tool, .interim: return acc + 1
                case .thought: return acc
                }
            }
            let thoughts = traceItems.reduce(0) { acc, s in
                if case .thought = s { return acc + 1 }
                return acc
            }
            let failed = traceItems.reduce(0) { acc, s in
                if case .tool(let c) = s, c.error { return acc + 1 }
                return acc
            }
            let dur = (range.startT > 0 && lastFinalT > range.startT) ? (lastFinalT - range.startT) : 0
            traceByFinalKey[finalKey] = TurnTrace(
                steps: steps, thoughts: thoughts, duration: dur, failed: failed, items: traceItems
            )
            for k in segRemovals { removeKeys.insert(k) }
        }

        guard !traceByFinalKey.isEmpty else { return }
        for i in items.indices {
            if case .msg(
                let k, let role, let txt, let imgs, let mt, let files, let anc,
                let rep, let th, let tn, let snd, let offer, let voiced, _, let tag
            ) = items[i], let trace = traceByFinalKey[k] {
                items[i] = .msg(
                    key: k, role: role, text: txt, images: imgs, t: mt, files: files, anchor: anc,
                    reply: rep, thread: th, threadName: tn, sender: snd, offer: offer, voiced: voiced,
                    trace: trace, tag: tag
                )
            }
        }
        removeItems(removeKeys)
        if lane == "c" {
            for item in items where traceByFinalKey[item.id] != nil {
                pendingUpdates.append(ChatRowUpdate(key: item.id, kind: .finished))
            }
        }
    }

}

// MARK: - Helpers

public func jsonStr(_ obj: [String: Any], _ key: String) -> String {
    guard let s = obj[key] as? String, s != "null" else { return "" }
    return s
}

public func jsonInt64(_ obj: [String: Any], _ key: String) -> Int64 {
    (obj[key] as? NSNumber)?.int64Value ?? 0
}

public func jsonDouble(_ obj: [String: Any], _ key: String) -> Double {
    let d = (obj[key] as? NSNumber)?.doubleValue ?? 0.0
    return d.isNaN ? 0.0 : d
}

public func jsonFileRef(_ obj: [String: Any], idOverride: String? = nil) -> FileRef {
    FileRef(
        id: idOverride ?? jsonStr(obj, "id"),
        name: jsonStr(obj, "name"),
        size: jsonInt64(obj, "size"),
        kind: jsonStr(obj, "kind")
    )
}

/// Readable activity text from a worker, session, or side thread's `doing` payload.
public func doingText(_ value: Any?) -> String {
    if let s = value as? String {
        return s
    }
    if let obj = value as? [String: Any] {
        let summary = jsonStr(obj, "summary")
        if !summary.isEmpty { return summary }
        let text = jsonStr(obj, "text")
        if !text.isEmpty { return text }
        let what = jsonStr(obj, "what")
        let tool = jsonStr(obj, "tool")
        if !tool.isEmpty {
            let formatted = liveToolDetail(name: tool, summary: what)
            if !formatted.isEmpty { return formatted }
        }
        if !what.isEmpty { return what }
        let name = jsonStr(obj, "name")
        if !name.isEmpty { return toolPhrase(name, count: 1) }
    }
    return ""
}

public func anchorText(_ text: String) -> String {
    let flat = text.split(whereSeparator: \.isWhitespace).joined(separator: " ")
    if flat.count > 60 {
        return String(flat.prefix(60)) + "\u{2026}"
    }
    return flat
}

public func noteText(_ ev: [String: Any]) -> String {
    var text = jsonStr(ev, "text")
    guard let pairs = ev["clock"] as? [[Any]] else { return text }
    for pair in pairs where pair.count >= 2 {
        if let ts = (pair[0] as? NSNumber)?.doubleValue, let raw = pair[1] as? String {
            text = text.replacingOccurrences(of: raw, with: shortClock(ts))
        }
    }
    return text
}

public func limitText(_ ev: [String: Any]) -> String {
    let win = jsonStr(ev, "window")
    let name = win == "five_hour" ? "5-hour" : (win == "seven_day" ? "Weekly" : win)
    let status = jsonStr(ev, "status")
    let used: String
    if let u = (ev["utilization"] as? NSNumber)?.doubleValue {
        used = "\(Int((u * 100).rounded()))% used, "
    } else {
        used = ""
    }
    let what: String
    switch status {
    case "rejected": what = "limit reached"
    case "allowed": what = "limit cleared"
    default: what = "\(used)ahead of pace"
    }
    let resets = jsonDouble(ev, "resets_at")
    let tail = (resets > 0 && status != "allowed") ? ", resets \(resetsAtLabel(resets))" : ""
    return "\(name) \(what)\(tail)"
}

private final class DateFormatterCache: @unchecked Sendable {
    static let shared = DateFormatterCache()
    private let lock = NSLock()
    private let clock: DateFormatter = {
        let f = DateFormatter()
        f.timeStyle = .short
        f.dateStyle = .none
        return f
    }()
    private let weekday: DateFormatter = {
        let f = DateFormatter()
        f.dateFormat = "EEE"
        return f
    }()
    private let monthDay: DateFormatter = {
        let f = DateFormatter()
        f.dateFormat = "d MMM"
        return f
    }()
    private let fullDay: DateFormatter = {
        let f = DateFormatter()
        f.dateFormat = "EEEE, d MMMM"
        return f
    }()

    func formatClock(_ d: Date) -> String {
        lock.lock()
        defer { lock.unlock() }
        return clock.string(from: d).replacingOccurrences(of: "\u{202F}", with: " ")
    }

    func formatWeekday(_ d: Date) -> String {
        lock.lock()
        defer { lock.unlock() }
        return weekday.string(from: d)
    }

    func formatMonthDay(_ d: Date) -> String {
        lock.lock()
        defer { lock.unlock() }
        return monthDay.string(from: d)
    }

    func formatFullDay(_ d: Date) -> String {
        lock.lock()
        defer { lock.unlock() }
        return fullDay.string(from: d)
    }
}

public func shortClock(_ t: Double) -> String {
    DateFormatterCache.shared.formatClock(Date(timeIntervalSince1970: t))
}

/// Reset time label: clock if today, else short weekday + clock ("Thu 4:00 PM").
public func resetsAtLabel(_ t: Double) -> String {
    guard t > 0, !t.isNaN else { return "" }
    let d = Date(timeIntervalSince1970: t)
    if Calendar.current.isDateInToday(d) { return shortClock(t) }
    return "\(DateFormatterCache.shared.formatWeekday(d)) \(shortClock(t))"
}

/// Timer due label: clock today, weekday + clock otherwise.
public func dueLabel(_ t: Double) -> String {
    resetsAtLabel(t)
}

/// "in 28m" for a future timestamp.
public func aheadLabel(_ t: Double, now: Double = Date().timeIntervalSince1970) -> String {
    let s = t - now
    if s <= 0 { return "due" }
    if s < 3600 { return "in \(max(1, Int((s / 60.0).rounded())))m" }
    if s < 86400 { return "in \(Int((s / 3600.0).rounded()))h" }
    return "in \(Int((s / 86400.0).rounded()))d"
}

/// Compact relative age ("now", "5m", "2h", "3d").
public func shortAge(_ t: Double, now: Double = Date().timeIntervalSince1970) -> String {
    guard t > 0, !t.isNaN else { return "" }
    let s = max(0, now - t)
    if s < 60 { return "now" }
    if s < 3600 { return "\(Int(s / 60.0))m" }
    if s < 86400 { return "\(Int(s / 3600.0))h" }
    return "\(Int(s / 86400.0))d"
}

/// Friendly timestamp: clock today, "Yesterday" or "d MMM" earlier.
public func whenText(_ t: Double) -> String {
    guard t > 0, !t.isNaN else { return "" }
    let d = Date(timeIntervalSince1970: t)
    if Calendar.current.isDateInToday(d) { return shortClock(t) }
    if Calendar.current.isDateInYesterday(d) { return "Yesterday" }
    return DateFormatterCache.shared.formatMonthDay(d)
}

/// Uploads expire on the server after 30 days.
public func expiredUpload(_ t: Double, now: Double = Date().timeIntervalSince1970) -> Bool {
    t > 0 && (now - t) > 30 * 86400.0
}

/// An approval card past its expiry; `expires` is a unix timestamp, 0 meaning no expiry.
public func approvalExpired(expires: Double, now: Double = Date().timeIntervalSince1970) -> Bool {
    expires > 0 && expires <= now
}

public func dayLabel(_ t: Double) -> String {
    let d = Date(timeIntervalSince1970: t)
    if Calendar.current.isDateInToday(d) { return "Today" }
    if Calendar.current.isDateInYesterday(d) { return "Yesterday" }
    return DateFormatterCache.shared.formatFullDay(d)
}

/// Active-tense phrase for a currently running tool call.
public func doingPhrase(_ tool: String) -> String {
    let normalized = normalizeToolName(tool)
    switch normalized {
    case "Bash": return "Running a command"
    case "Read": return "Reading a file"
    case "Edit", "Write", "MultiEdit", "NotebookEdit": return "Editing a file"
    case "Grep", "Glob": return "Searching files"
    case "WebSearch": return "Searching the web"
    case "WebFetch": return "Opening a page"
    case "Agent", "Task": return "Running a subagent"
    case "TodoWrite", "TaskCreate", "TaskUpdate", "TaskList", "TaskGet": return "Updating steps"
    case "mcp__seimei__browser_tabs": return "Checking browser tabs"
    case "mcp__seimei__browser_read": return "Reading a browser page"
    case "mcp__seimei__browser_open": return "Opening a page in the browser"
    case "mcp__seimei__browser_switch": return "Switching browser tabs"
    case "mcp__seimei__browser_close": return "Closing a browser tab"
    case "mcp__seimei__browser_download", "mcp__seimei__browser_downloads": return "Checking browser downloads"
    default:
        let short = normalized.hasPrefix("mcp__")
            ? (normalized.components(separatedBy: "__").last ?? normalized).replacingOccurrences(of: "_", with: " ")
            : normalized
        return "Using \(short)"
    }
}

private let pluginToolPrefixes = [
    "mcp__desktop__", "mcp__browser__", "mcp__music__", "mcp__queue__",
]

private func normalizeToolName(_ tool: String) -> String {
    guard tool.hasPrefix("mcp__") else { return tool }
    for prefix in pluginToolPrefixes where tool.hasPrefix(prefix) {
        return "mcp__seimei__" + tool.dropFirst(prefix.count)
    }
    return tool
}

/// Human-readable summary of a group of tool calls ("ran 3 commands", "read a file").
public func toolPhrase(_ tool: String, count n: Int) -> String {
    let plural = { (one: String, many: String) in n == 1 ? one : "\(n) \(many)" }
    let normalized = normalizeToolName(tool)
    switch normalized {
    case "Bash": return "ran \(plural("a command", "commands"))"
    case "Read": return "read \(plural("a file", "files"))"
    case "Edit", "Write", "MultiEdit", "NotebookEdit": return "edited \(plural("a file", "files"))"
    case "Grep", "Glob": return n == 1 ? "searched the files" : "searched \(n) times"
    case "WebSearch": return "searched the web"
    case "WebFetch": return "opened \(plural("a page", "pages"))"
    case "Agent", "Task": return "started \(plural("a subagent", "subagents"))"
    case "TodoWrite", "TaskCreate", "TaskUpdate", "TaskList", "TaskGet": return "updated its steps"
    case "ToolSearch": return "loaded tools"
    case "AskUserQuestion": return n == 1 ? "asked you a question" : "asked you \(n) questions"
    case "mcp__seimei__workers": return "checked the shikigami"
    case "mcp__seimei__peek": return n == 1 ? "looked in on a shikigami" : "looked in on shikigami \(n) times"
    case "mcp__seimei__message": return n == 1 ? "messaged a shikigami" : "sent \(n) shikigami messages"
    case "mcp__seimei__stop": return "stopped a shikigami"
    case "mcp__seimei__show_image": return n == 1 ? "showed you an image" : "showed you \(n) images"
    case "mcp__seimei__send_file": return n == 1 ? "sent you a file" : "sent you \(n) files"
    case "mcp__seimei__browser_tabs": return "checked browser tabs"
    case "mcp__seimei__browser_read": return "read \(plural("a browser page", "browser pages"))"
    case "mcp__seimei__browser_open": return "opened \(plural("a page", "pages")) in the browser"
    case "mcp__seimei__browser_switch": return "switched browser tabs"
    case "mcp__seimei__browser_close": return "closed \(plural("a browser tab", "browser tabs"))"
    case "mcp__seimei__browser_download", "mcp__seimei__browser_downloads": return "checked browser downloads"
    default:
        let short = normalized.hasPrefix("mcp__")
            ? (normalized.components(separatedBy: "__").last ?? normalized).replacingOccurrences(of: "_", with: " ")
            : normalized
        return n == 1 ? "used \(short)" : "used \(short) \(n) times"
    }
}

/// Summarizes an activity group's steps properly by grouping tool names instead of miscounting mixed tools.
public func activitySummary(steps: [ActivityStep]) -> String {
    let calls = steps.compactMap { step -> ToolCall? in
        if case .tool(let c) = step { return c }
        return nil
    }
    if let running = calls.last(where: \.running) {
        let base = doingPhrase(running.name)
        return running.summary.isEmpty ? "\(base)\u{2026}" : "\(base): \(running.summary)"
    }
    if calls.isEmpty {
        return "Thinking"
    }
    var order: [String] = []
    var counts: [String: Int] = [:]
    for c in calls {
        let key: String
        switch normalizeToolName(c.name) {
        case "Edit", "Write", "MultiEdit", "NotebookEdit": key = "Edit"
        case "Grep", "Glob": key = "Grep"
        case "Agent", "Task": key = "Agent"
        case "TodoWrite", "TaskCreate", "TaskUpdate", "TaskList", "TaskGet": key = "TodoWrite"
        default: key = c.name
        }
        if counts[key] == nil { order.append(key) }
        counts[key, default: 0] += 1
    }
    let parts = order.prefix(3).map { toolPhrase($0, count: counts[$0] ?? 1) }
    var joined = parts.joined(separator: ", ")
    if order.count > 3 {
        joined += ", and more"
    }
    guard let first = joined.first else { return "Activity" }
    return first.uppercased() + joined.dropFirst()
}

/// Formats a completed turn's duration as "4s", "1m 42s", or "1h 5m".
public func formatTraceDuration(_ seconds: Double) -> String {
    guard seconds > 0, !seconds.isNaN else { return "" }
    let s = Int(seconds.rounded())
    if s < 1 { return "" }
    if s < 60 { return "\(s)s" }
    let m = s / 60
    let rem = s % 60
    if m < 60 { return rem > 0 ? "\(m)m \(rem)s" : "\(m)m" }
    let h = m / 60
    let rm = m % 60
    return rm > 0 ? "\(h)h \(rm)m" : "\(h)h"
}

/// Trigger header text for a watch/event turn; appends update time and count on recurring edits.
public func watchHeaderText(why: String, updatedAt: Double, count: Int) -> String {
    let head = why.isEmpty ? "on its own" : "after \(why)"
    guard count > 1 else { return head }
    var parts = [head]
    if updatedAt > 0 { parts.append("updated \(shortClock(updatedAt))") }
    parts.append("\u{00D7}\(count)")
    return parts.joined(separator: " \u{00B7} ")
}

/// Compact pill label for a completed multi-step turn (e.g. "24 steps" and duration).
public func turnTraceSummary(_ trace: TurnTrace) -> String {
    var parts: [String] = []
    if trace.steps > 0 {
        parts.append(trace.steps == 1 ? "1 step" : "\(trace.steps) steps")
    } else if trace.thoughts > 0 {
        parts.append("Thought")
    } else {
        parts.append("Details")
    }
    let dur = formatTraceDuration(trace.duration)
    if !dur.isEmpty { parts.append(dur) }
    if trace.failed > 0 { parts.append("\(trace.failed) failed") }
    return parts.joined(separator: " \u{00B7} ")
}

/// Pure scroll-pinning state machine for bottom-anchored chat feeds.
public struct BottomPinState: Equatable, Sendable {
    public var pinned: Bool
    public var userInteracting: Bool
    public var hasGeometry: Bool
    public var lastDistance: Double
    public var settleUntil: Double

    public static let repinThreshold: Double = 16
    public static let unpinThreshold: Double = 40
    public static let externalUnpinThreshold: Double = 64
    public static let reattachThreshold: Double = 24

    /// True distance from the bottom scroll limit, accounting for top and bottom content insets.
    public static func distanceFromBottom(
        contentHeight: Double,
        contentInsetTop: Double,
        contentInsetBottom: Double,
        containerHeight: Double,
        contentOffsetY: Double
    ) -> Double {
        let maxOffsetY = max(-contentInsetTop, contentHeight + contentInsetBottom - containerHeight)
        return max(0, (maxOffsetY - contentOffsetY).rounded())
    }

    /// Visible content viewport height excluding top and bottom content insets.
    public static func visibleViewportHeight(
        containerHeight: Double,
        contentInsetTop: Double,
        contentInsetBottom: Double
    ) -> Double {
        max(0, (containerHeight - contentInsetTop - contentInsetBottom).rounded())
    }

    public init(pinned: Bool = true) {
        self.pinned = pinned
        self.userInteracting = false
        self.hasGeometry = false
        self.lastDistance = 0
        self.settleUntil = 0
    }

    public func isSettling(at now: Double) -> Bool {
        pinned && now < settleUntil
    }

    public mutating func beginPin(now: Double, settleFor: Double = 0.9) {
        pinned = true
        userInteracting = false
        if settleFor > 0 {
            settleUntil = max(settleUntil, now + settleFor)
        }
    }

    public mutating func unpin() {
        pinned = false
        settleUntil = 0
    }

    public mutating func setUserInteracting(_ active: Bool, now: Double? = nil) {
        userInteracting = active
        if active {
            settleUntil = 0
        } else if hasGeometry {
            if let now, pinned, now < settleUntil {
                return
            }
            pinned = lastDistance <= Self.reattachThreshold
        }
    }

    /// Processes a scroll geometry update; returns true when the view should re-scroll to bottom.
    public mutating func updateGeometry(
        oldContentHeight: Double,
        newContentHeight: Double,
        oldViewportHeight: Double,
        newViewportHeight: Double,
        distanceFromBottom: Double,
        loadingOlder: Bool,
        now: Double
    ) -> Bool {
        let dist = max(0, distanceFromBottom)
        let hadGeometry = hasGeometry
        let prevDistance = lastDistance
        hasGeometry = true
        lastDistance = dist
        if userInteracting {
            if dist > Self.unpinThreshold {
                pinned = false
            } else if dist <= Self.reattachThreshold {
                pinned = true
            }
            return false
        }
        if loadingOlder {
            return false
        }
        let sizeChanged = abs(newContentHeight - oldContentHeight) > 1
            || abs(newViewportHeight - oldViewportHeight) > 1
        let settling = now < settleUntil
        if pinned {
            if dist > Self.repinThreshold {
                if sizeChanged {
                    return true
                }
                if settling && (!hadGeometry || dist >= prevDistance - 1) {
                    return true
                }
            }
            if !sizeChanged && !settling && dist > Self.externalUnpinThreshold {
                pinned = false
            }
            return false
        }
        if !sizeChanged && dist <= 24 {
            pinned = true
        }
        return false
    }
}

/// Pure event-driven tracker for live message edits and finished turns scrolled above the viewport.
public struct OffscreenPingState: Equatable, Sendable {
    public private(set) var entries: [OffscreenPing] = []

    public init() {}

    public var isEmpty: Bool { entries.isEmpty }
    public var count: Int { entries.count }

    public var label: String {
        guard let first = entries.first else { return "" }
        if entries.count == 1 {
            return first.kind == .finished ? "task finished" : "updated above"
        }
        let allFinished = entries.allSatisfy { $0.kind == .finished }
        return allFinished ? "\(entries.count) tasks finished" : "\(entries.count) updated above"
    }

    /// Records a live update only when `key` sits strictly above the visible viewport slice.
    @discardableResult
    public mutating func record(
        key: String,
        kind: OffscreenPingKind,
        orderedIds: [String],
        visibleKeys: Set<String>
    ) -> Bool {
        guard !key.isEmpty, !visibleKeys.isEmpty, !visibleKeys.contains(key) else { return false }
        var targetIdx: Int?
        var minVisibleIdx: Int?
        for (i, id) in orderedIds.enumerated() {
            if id == key { targetIdx = i }
            if minVisibleIdx == nil && visibleKeys.contains(id) { minVisibleIdx = i }
        }
        guard let tIdx = targetIdx, let minVis = minVisibleIdx, tIdx < minVis else { return false }
        if let existingIdx = entries.firstIndex(where: { $0.key == key }) {
            let nextKind: OffscreenPingKind = (entries[existingIdx].kind == .updated || kind == .updated) ? .updated : .finished
            let updated = OffscreenPing(key: key, kind: nextKind)
            if entries[existingIdx] == updated { return false }
            entries[existingIdx] = updated
            return true
        }
        entries.append(OffscreenPing(key: key, kind: kind))
        return true
    }

    /// Clears `key` when it enters the viewport, plus any queued row now below the visible range.
    @discardableResult
    public mutating func markVisible(
        key: String,
        orderedIds: [String],
        visibleKeys: Set<String>
    ) -> Bool {
        guard !entries.isEmpty else { return false }
        let before = entries
        var maxVisibleIdx: Int?
        var indexById: [String: Int] = [:]
        for (i, id) in orderedIds.enumerated() {
            indexById[id] = i
            if visibleKeys.contains(id) || id == key {
                maxVisibleIdx = i
            }
        }
        entries.removeAll { entry in
            if entry.key == key || visibleKeys.contains(entry.key) { return true }
            guard let idx = indexById[entry.key] else { return true }
            if let maxVis = maxVisibleIdx, idx > maxVis { return true }
            return false
        }
        return entries != before
    }

    /// Drops entries whose rows were removed from the feed or are no longer above the viewport.
    @discardableResult
    public mutating func prune(orderedIds: [String], visibleKeys: Set<String>) -> Bool {
        guard !entries.isEmpty else { return false }
        let before = entries
        var indexById: [String: Int] = [:]
        var minVisibleIdx: Int?
        for (i, id) in orderedIds.enumerated() {
            indexById[id] = i
            if minVisibleIdx == nil && visibleKeys.contains(id) { minVisibleIdx = i }
        }
        entries.removeAll { entry in
            guard let idx = indexById[entry.key] else { return true }
            if visibleKeys.contains(entry.key) { return true }
            if let minVis = minVisibleIdx, idx >= minVis { return true }
            return false
        }
        return entries != before
    }

    /// Pops the queued entry closest above the viewport so repeated taps step upward in order.
    public mutating func popTarget(orderedIds: [String]) -> OffscreenPing? {
        guard !entries.isEmpty else { return nil }
        var indexById: [String: Int] = [:]
        for (i, id) in orderedIds.enumerated() { indexById[id] = i }
        var bestPos = entries.count - 1
        var bestOrder = -1
        for (pos, entry) in entries.enumerated() {
            let ord = indexById[entry.key] ?? -1
            if ord >= bestOrder {
                bestOrder = ord
                bestPos = pos
            }
        }
        return entries.remove(at: bestPos)
    }

    /// Records a live update using an O(1) key-index lookup instead of scanning all row IDs.
    @discardableResult
    public mutating func record(
        key: String,
        kind: OffscreenPingKind,
        indexOfKey: (String) -> Int?,
        visibleKeys: Set<String>
    ) -> Bool {
        guard !key.isEmpty, !visibleKeys.isEmpty, !visibleKeys.contains(key) else { return false }
        guard let tIdx = indexOfKey(key) else { return false }
        var minVis: Int?
        for vis in visibleKeys {
            if let idx = indexOfKey(vis) {
                minVis = minVis.map { min($0, idx) } ?? idx
            }
        }
        guard let minVisibleIdx = minVis, tIdx < minVisibleIdx else { return false }
        if let existingIdx = entries.firstIndex(where: { $0.key == key }) {
            let nextKind: OffscreenPingKind = (entries[existingIdx].kind == .updated || kind == .updated) ? .updated : .finished
            let updated = OffscreenPing(key: key, kind: nextKind)
            if entries[existingIdx] == updated { return false }
            entries[existingIdx] = updated
            return true
        }
        entries.append(OffscreenPing(key: key, kind: kind))
        return true
    }

    /// Clears `key` when it enters the viewport, plus any queued row now below the visible range, in O(|entries| + |visibleKeys|).
    @discardableResult
    public mutating func markVisible(
        key: String,
        indexOfKey: (String) -> Int?,
        visibleKeys: Set<String>
    ) -> Bool {
        guard !entries.isEmpty else { return false }
        let before = entries
        var maxVis = indexOfKey(key)
        for vis in visibleKeys {
            if let idx = indexOfKey(vis) {
                maxVis = maxVis.map { max($0, idx) } ?? idx
            }
        }
        entries.removeAll { entry in
            if entry.key == key || visibleKeys.contains(entry.key) { return true }
            guard let idx = indexOfKey(entry.key) else { return true }
            if let maxVisibleIdx = maxVis, idx > maxVisibleIdx { return true }
            return false
        }
        return entries != before
    }

    /// Drops entries removed from the feed or no longer above the viewport, in O(|entries| + |visibleKeys|).
    @discardableResult
    public mutating func prune(indexOfKey: (String) -> Int?, visibleKeys: Set<String>) -> Bool {
        guard !entries.isEmpty else { return false }
        let before = entries
        var minVis: Int?
        for vis in visibleKeys {
            if let idx = indexOfKey(vis) {
                minVis = minVis.map { min($0, idx) } ?? idx
            }
        }
        entries.removeAll { entry in
            guard let idx = indexOfKey(entry.key) else { return true }
            if visibleKeys.contains(entry.key) { return true }
            if let minVisibleIdx = minVis, idx >= minVisibleIdx { return true }
            return false
        }
        return entries != before
    }

    /// Pops the queued entry closest above the viewport in O(|entries|).
    public mutating func popTarget(indexOfKey: (String) -> Int?) -> OffscreenPing? {
        guard !entries.isEmpty else { return nil }
        var bestPos = entries.count - 1
        var bestOrder = -1
        for (pos, entry) in entries.enumerated() {
            let ord = indexOfKey(entry.key) ?? -1
            if ord >= bestOrder {
                bestOrder = ord
                bestPos = pos
            }
        }
        return entries.remove(at: bestPos)
    }

    public mutating func clear() {
        entries.removeAll()
    }
}
