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

/// One step inside an activity group: a tool call or a thinking/update note.
public enum ActivityStep: Equatable, Sendable {
    case tool(ToolCall)
    case thought(String)
}

/// What the next message answers: an event id, its preview text, and its lane.
public struct ReplyTo: Equatable, Sendable {
    public let id: Int64
    public let text: String
    public let lane: String
}

/// One row of the chat or trajectory, built from logged events.
public enum ChatItem: Identifiable, Equatable, Sendable {
    case day(key: String, t: Double)
    case msg(
        key: String, role: String, text: String, images: [String], t: Double,
        files: [FileRef], anchor: Anchor?, reply: Int64,
        thread: String, threadName: String, sender: String, offer: Bool, voiced: Bool
    )
    case fold(key: String, text: String, goto: String)
    case trig(key: String, text: String)
    case note(key: String, text: String, level: String, count: Int, t: Double)
    case activity(key: String, steps: [ActivityStep])
    case worker(
        key: String, event: String, name: String, worker: String,
        text: String, model: String, cwd: String, effort: String, settled: String?
    )
    case approval(
        key: String, aid: String, who: String, action: String, target: String,
        detail: String, expires: Double, outcome: String?,
        options: [ApprovalOption], sub: String, subagent: Bool,
        done: ApprovalDone?, secret: SecretRequest?
    )
    case shown(key: String, file: String, caption: String, w: Int, h: Int, from: String, worker: String)
    case sent(key: String, file: FileRef, caption: String, t: Double, from: String, worker: String)

    public var id: String {
        switch self {
        case .day(let k, _),
             .msg(let k, _, _, _, _, _, _, _, _, _, _, _, _),
             .fold(let k, _, _),
             .trig(let k, _),
             .note(let k, _, _, _, _),
             .activity(let k, _),
             .worker(let k, _, _, _, _, _, _, _, _),
             .approval(let k, _, _, _, _, _, _, _, _, _, _, _, _),
             .shown(let k, _, _, _, _, _, _),
             .sent(let k, _, _, _, _, _):
            return k
        }
    }

    public func quote(lane: String) -> ReplyTo? {
        guard id.hasPrefix("e"), let eventId = Int64(id.dropFirst()) else { return nil }
        switch self {
        case .msg(_, let role, let text, _, _, _, _, _, _, _, _, _, _) where role == "assistant":
            return ReplyTo(id: eventId, text: text, lane: lane)
        case .worker(_, let event, let name, _, let text, _, _, _, _):
            let verbs = ["done": "finished", "failed": "failed", "asking": "asks"]
            guard let verb = verbs[event] else { return nil }
            let first = text.split(separator: "\n", omittingEmptySubsequences: true).first.map(String.init) ?? ""
            let clean = first.trimmingCharacters(in: CharacterSet(charactersIn: "#>*- \t"))
            return ReplyTo(id: eventId, text: "\(name) \(verb): \(clean)", lane: lane)
        case .approval(_, _, let who, _, let target, _, _, _, _, _, _, _, _):
            return ReplyTo(id: eventId, text: "\(who) wants to \(target)", lane: lane)
        default:
            return nil
        }
    }
}

/// Summary of a shikigami worker from `api/workers` or SSE `workers`.
public struct WorkerInfo: Identifiable, Equatable, Hashable, Sendable {
    public let id: String
    public let name: String
    public let state: String
    public let model: String
    public let harness: String
    public let cwd: String
    public let summary: String
    public let doing: String
    public let archived: Bool

    public init?(json: [String: Any]) {
        guard let id = json["id"] as? String ?? json["worker"] as? String, !id.isEmpty else { return nil }
        self.id = id
        self.name = jsonStr(json, "name").isEmpty ? id : jsonStr(json, "name")
        self.state = jsonStr(json, "state")
        self.model = jsonStr(json, "model")
        self.harness = jsonStr(json, "harness")
        self.cwd = jsonStr(json, "cwd")
        self.summary = jsonStr(json, "summary")
        self.doing = doingText(json["doing"])
        self.archived = (json["archived"] as? Bool) ?? false
    }
}

/// Summary of a side thread from `api/threads` or SSE `threads`.
public struct ThreadInfo: Identifiable, Equatable, Hashable, Sendable {
    public let id: String
    public let name: String
    public let state: String
    public let busy: Bool
    public let unreadCount: Int
    public let unread: Bool
    public let archived: Bool
    public let model: String
    public let updated: Double
    public let last: String
    public let doing: String

    public init?(json: [String: Any]) {
        guard let id = json["id"] as? String, !id.isEmpty else { return nil }
        self.id = id
        self.name = jsonStr(json, "name").isEmpty ? id : jsonStr(json, "name")
        let st = jsonStr(json, "state")
        self.state = st
        if let b = json["busy"] as? Bool {
            self.busy = b
        } else {
            self.busy = st == "running" || st == "starting"
        }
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
        self.updated = jsonDouble(json, "updated")
        self.last = jsonStr(json, "last")
        self.doing = doingText(json["doing"])
    }
}

/// One task on the task board (`api/tasks`).
public struct TaskItem: Identifiable, Equatable, Sendable {
    public let id: String
    public let title: String
    public let note: String
    public let state: String
    public let owner: String
    public let doneAt: Double

    public var isDone: Bool { state == "done" }

    public init?(json: [String: Any]) {
        guard let id = json["id"] as? String, !id.isEmpty else { return nil }
        self.id = id
        self.title = jsonStr(json, "title")
        self.note = jsonStr(json, "note")
        self.state = jsonStr(json, "state")
        self.owner = jsonStr(json, "owner")
        self.doneAt = jsonDouble(json, "done_at")
    }
}

/// One search match from `api/search`.
public struct SearchHit: Identifiable, Equatable, Sendable {
    public let id: String
    public let whereLabel: String
    public let kind: String
    public let refId: String
    public let eventId: Int64
    public let text: String
    public let t: Double

    public init?(json: [String: Any]) {
        let text = jsonStr(json, "text")
        if text.isEmpty { return nil }
        let kind = jsonStr(json, "kind")
        let refId = jsonStr(json, "ref")
        let eventId = jsonInt64(json, "id")
        let t = jsonDouble(json, "t")
        self.id = "\(kind):\(refId):\(eventId):\(t)"
        self.whereLabel = jsonStr(json, "where").isEmpty ? "Chat" : jsonStr(json, "where")
        self.kind = kind
        self.refId = refId
        self.eventId = eventId
        self.text = text
        self.t = t
    }
}

/// One watch rule from `api/watches`.
public struct WatchRule: Identifiable, Equatable, Sendable {
    public let id: String
    public let trigger: String
    public let target: String
    public let title: String
    public let url: String
    public let repeatRule: Bool

    public init?(json: [String: Any]) {
        guard let id = json["id"] as? String, !id.isEmpty else { return nil }
        self.id = id
        self.trigger = jsonStr(json, "trigger")
        self.target = jsonStr(json, "target")
        self.title = jsonStr(json, "title")
        self.url = jsonStr(json, "url")
        self.repeatRule = (json["repeat"] as? Bool) ?? false
    }
}

/// One stored secret's metadata from `api/secrets` (never its value).
public struct SecretEntry: Identifiable, Equatable, Sendable {
    public let name: String
    public let label: String
    public let when: Double
    public let from: String

    public var id: String { name }

    public init?(json: [String: Any]) {
        guard let name = json["name"] as? String, !name.isEmpty else { return nil }
        self.name = name
        self.label = jsonStr(json, "label").isEmpty ? name : jsonStr(json, "label")
        self.when = jsonDouble(json, "t")
        self.from = jsonStr(json, "from")
    }
}

/// Tracks open "asks" cards across chat and trajectory lanes.
public final class AsksTracker {
    var open: [String: (ChatLog, Int)] = [:]
    public init() {}
}

/// Pure event-log reducer for one lane (chat `"c"` or trajectory `"t"`), matching `Chat.kt`.
public final class ChatLog {
    public private(set) var items: [ChatItem] = []
    public private(set) var said: [Int64: String] = [:]

    private let lane: String
    private let asks: AsksTracker
    private let calendar: Calendar

    private var foldIndex: Int?
    private var reports: [String] = []
    private var notesSeen: [String] = []
    private var lastUser: Int64 = 0
    private var between = false
    private var turn: Int64 = 0
    private var fromId: Int64 = 0
    private var dayKey: String?
    private var activityIndex: Int?
    private var tools: [String: Int] = [:]
    private var notes: [String: Int] = [:]
    private var approvals: [String: Int] = [:]
    private var outcomes: [String: ApprovalDone] = [:]
    private var doneAt: [String: Double] = [:]
    private var card: (String, Double)?
    private var msgAt: [Int64: Int] = [:]
    private var spoken: Set<Int64> = []
    private var seq = 0
    private var lastSaid: String?

    public static let repeatSeconds: Double = 900.0
    public static let afterCardSeconds: Double = 300.0
    private static let endedVerbs = [
        "done": "finished", "failed": "failed", "stopped": "was stopped", "interrupted": "was interrupted",
    ]
    private static let workerCards: Set<String> = ["summoned", "done", "failed", "asking"]

    public init(lane: String = "c", asks: AsksTracker = AsksTracker(), calendar: Calendar = .current) {
        self.lane = lane
        self.asks = asks
        self.calendar = calendar
    }

    public var waitingApprovals: Int {
        approvals.keys.filter { outcomes[$0] == nil }.count
    }

    @discardableResult
    private func put(_ item: ChatItem) -> Int {
        items.append(item)
        lastSaid = nil
        card = nil
        return items.count - 1
    }

    private func addTrig(key: String, why: String) {
        if !why.isEmpty && why == lastSaid { return }
        put(.trig(key: key, text: why.isEmpty ? "on its own" : "after \(why)"))
    }

    private func addNote(text: String, level: String, t: Double, key: String) {
        if let idx = notes[text], case .note(let k, let txt, let lvl, let n, let prevT) = items[idx],
           t - prevT < ChatLog.repeatSeconds {
            items[idx] = .note(key: k, text: txt, level: lvl, count: n + 1, t: t > 0 ? t : prevT)
            return
        }
        notes[text] = put(.note(key: key, text: text, level: level, count: 1, t: t))
    }

    public func local(_ text: String, level: String = "error") {
        activityIndex = nil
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

    func settleAsk(at index: Int, word: String) {
        guard index < items.count,
              case .worker(let k, let ev, let name, let w, let txt, let m, let cwd, let eff, _) = items[index] else {
            return
        }
        items[index] = .worker(key: k, event: ev, name: name, worker: w, text: txt, model: m, cwd: cwd, effort: eff, settled: word)
    }

    /// Trajectory events folded into a single summary line in the chat lane.
    public func fold(_ ev: [String: Any]) {
        let type = jsonStr(ev, "type")
        if type == "tool_result" || type == "approval_done" { return }
        if let (_, done) = card, done > 0, jsonDouble(ev, "t") - done <= ChatLog.afterCardSeconds { return }
        let label: String
        switch type {
        case "worker":
            let evName = jsonStr(ev, "event")
            label = "\(jsonStr(ev, "name")) \(ChatLog.endedVerbs[evName] ?? evName)"
        case "system":
            let txt = noteText(ev)
            label = txt.hasSuffix(".") ? String(txt.dropLast()) : txt
        case "rate_limit":
            label = limitText(ev)
        case "assistant":
            label = jsonInt64(ev, "re") > 0 ? "a reply to you" : ""
        default:
            label = ""
        }
        if label.isEmpty && foldIndex == nil { return }
        daily(jsonDouble(ev, "t"))
        let key = keyOf(ev)
        if foldIndex == nil {
            reports.removeAll()
            notesSeen.removeAll()
            foldIndex = put(.fold(key: "f\(key)", text: "", goto: key))
            activityIndex = nil
            between = true
        }
        if !label.isEmpty {
            if type == "worker" {
                if !reports.contains(label) { reports.append(label) }
            } else {
                if !notesSeen.contains(label) { notesSeen.append(label) }
            }
        }
        let all = reports + notesSeen
        let shown = Array(all.prefix(max(1, min(3, reports.count))))
        let rest = all.count - shown.count
        let suffix = rest > 0 ? "\(shown.count > 1 ? "," : "") and \(rest) more" : ""
        if let idx = foldIndex, case .fold(let k, _, let goto) = items[idx] {
            items[idx] = .fold(key: k, text: shown.joined(separator: ", ") + suffix, goto: goto)
        }
    }

    public func add(_ ev: [String: Any]) {
        let type = jsonStr(ev, "type")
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
            outcomes[aid] = done
            let at = t > 0 ? t : Date().timeIntervalSince1970
            doneAt[aid] = at
            if card?.0 == aid { card = (aid, at) }
            if let idx = approvals[aid],
               case .approval(let k, let a, let who, let act, let tgt, let det, let exp, _, let opts, let sub, let suba, _, let sec) = items[idx] {
                items[idx] = .approval(
                    key: k, aid: a, who: who, action: act, target: tgt, detail: det, expires: exp,
                    outcome: done.outcome, options: opts, sub: sub, subagent: suba, done: done, secret: sec
                )
            }
            return
        }

        if type == "offer" {
            let re = jsonInt64(ev, "re")
            if let idx = msgAt[re],
               case .msg(let k, let role, let txt, let imgs, let mt, let files, let anc, let rep, let th, let tn, let snd, _, let v) = items[idx] {
                items[idx] = .msg(
                    key: k, role: role, text: txt, images: imgs, t: mt, files: files, anchor: anc,
                    reply: rep, thread: th, threadName: tn, sender: snd, offer: true, voiced: v
                )
            }
            return
        }

        if type != "tool_result" { foldIndex = nil }
        daily(t)

        let turnId = jsonInt64(ev, "turn")
        if lane == "t" && turnId > 0 && turnId != turn && type != "tool_result" {
            turn = turnId
            activityIndex = nil
            addTrig(key: "g\(key)", why: jsonStr(ev, "why"))
        } else if lane == "t" && turnId == 0 {
            turn = 0
        }

        let fId = jsonInt64(ev, "from")
        if lane == "c" && fId > 0 && fId != fromId && type != "tool_result" {
            fromId = fId
            activityIndex = nil
            addTrig(key: "from\(key)", why: jsonStr(ev, "why"))
        } else if lane == "c" && fId == 0 {
            fromId = 0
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
            if let idx = activityIndex, case .activity(let k, let steps) = items[idx] {
                items[idx] = .activity(key: k, steps: steps + [step])
            } else {
                activityIndex = put(.activity(key: key, steps: [step]))
            }
            if let idx = activityIndex { tools[call.id] = idx }
            return
        }

        if type == "tool_result" {
            let tid = jsonStr(ev, "tool_id")
            guard let idx = tools[tid], case .activity(let k, let steps) = items[idx] else { return }
            let isErr = (ev["error"] as? Bool) ?? false
            let outText = jsonStr(ev, "text")
            let updated = steps.map { step -> ActivityStep in
                guard case .tool(var c) = step, c.id == tid, c.running else { return step }
                c.running = false
                c.error = isErr
                c.out = (!outText.isEmpty || !c.command.isEmpty) ? outText : "No output"
                return .tool(c)
            }
            items[idx] = .activity(key: k, steps: updated)
            return
        }

        if type == "update" || type == "reasoning" {
            let text = jsonStr(ev, "text").trimmingCharacters(in: .whitespacesAndNewlines)
            if text.isEmpty { return }
            let step = ActivityStep.thought(text)
            if let idx = activityIndex, case .activity(let k, let steps) = items[idx] {
                items[idx] = .activity(key: k, steps: steps + [step])
            } else {
                activityIndex = put(.activity(key: key, steps: [step]))
            }
            return
        }

        activityIndex = nil
        let id = jsonInt64(ev, "id")
        if type == "voice_end" || type == "voice_summary" { return }
        if type == "voice" {
            var copy = ev
            copy["type"] = jsonStr(ev, "who") == "user" ? "user" : "assistant"
            copy["voice"] = true
            add(copy)
            return
        }

        if type == "user" || type == "assistant" {
            let text = jsonStr(ev, "text")
            if id > 0 { said[id] = text }
            let re = jsonInt64(ev, "re")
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
            let at = put(.msg(
                key: key, role: type, text: text, images: images, t: t, files: files,
                anchor: anchor, reply: (lane == "t" && type == "assistant") ? id : 0,
                thread: jsonStr(ev, "thread"), threadName: jsonStr(ev, "thread_name"),
                sender: sender, offer: false, voiced: voiced
            ))
            if id > 0 { msgAt[id] = at }
            return
        }

        if jsonStr(ev, "lane") != "c" { between = true }

        switch type {
        case "system":
            addNote(text: noteText(ev), level: jsonStr(ev, "level"), t: t, key: key)
        case "worker":
            let event = jsonStr(ev, "event")
            let wid = jsonStr(ev, "worker")
            if event != "summoned", let (owner, idx) = asks.open.removeValue(forKey: wid) {
                let word: String
                if event == "settled" && jsonStr(ev, "by") == "user" {
                    word = "Done"
                } else if event == "replied" || event == "done" || event == "settled" {
                    word = "Answered"
                } else {
                    word = "Closed"
                }
                owner.settleAsk(at: idx, word: word)
            }
            if event == "replied" || event == "settled" {
                break
            } else if ChatLog.workerCards.contains(event) {
                if event == "asking" { asks.open[wid] = (self, items.count) }
                put(.worker(
                    key: key, event: event, name: jsonStr(ev, "name"), worker: wid,
                    text: jsonStr(ev, "text"), model: jsonStr(ev, "model"),
                    cwd: jsonStr(ev, "cwd"), effort: jsonStr(ev, "effort"), settled: nil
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
            approvals[aid] = put(.approval(
                key: key, aid: aid, who: jsonStr(ev, "who"), action: jsonStr(ev, "action"),
                target: jsonStr(ev, "target"), detail: jsonStr(ev, "detail"),
                expires: jsonDouble(ev, "expires"), outcome: done?.outcome,
                options: opts, sub: jsonStr(ev, "sub"), subagent: (ev["subagent"] as? Bool) ?? false,
                done: done, secret: sec
            ))
            card = (aid, doneAt[aid] ?? 0.0)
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

/// Readable activity text from a worker or side thread's `doing` payload.
public func doingText(_ value: Any?) -> String {
    if let s = value as? String {
        return s
    }
    if let obj = value as? [String: Any] {
        let summary = jsonStr(obj, "summary")
        if !summary.isEmpty { return summary }
        let text = jsonStr(obj, "text")
        if !text.isEmpty { return text }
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
    let tail = (resets > 0 && status != "allowed") ? ", resets \(shortClock(resets))" : ""
    return "\(name) \(what)\(tail)"
}

public func shortClock(_ t: Double) -> String {
    let f = DateFormatter()
    f.timeStyle = .short
    f.dateStyle = .none
    return f.string(from: Date(timeIntervalSince1970: t)).replacingOccurrences(of: "\u{202F}", with: " ")
}

public func dayLabel(_ t: Double) -> String {
    let d = Date(timeIntervalSince1970: t)
    if Calendar.current.isDateInToday(d) { return "Today" }
    if Calendar.current.isDateInYesterday(d) { return "Yesterday" }
    let f = DateFormatter()
    f.dateStyle = .medium
    f.timeStyle = .none
    return f.string(from: d)
}

/// Human-readable summary of a group of tool calls ("ran 3 commands", "read a file").
public func toolPhrase(_ tool: String, count n: Int) -> String {
    let plural = { (one: String, many: String) in n == 1 ? one : "\(n) \(many)" }
    let normalized: String
    if let range = tool.range(of: #"^mcp__(desktop|browser|computer|music|queue)__"#, options: .regularExpression) {
        normalized = "mcp__seimei__" + tool[range.upperBound...]
    } else {
        normalized = tool
    }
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
    default:
        let short = normalized.hasPrefix("mcp__")
            ? (normalized.components(separatedBy: "__").last ?? normalized).replacingOccurrences(of: "_", with: " ")
            : normalized
        return n == 1 ? "used \(short)" : "used \(short) \(n) times"
    }
}
