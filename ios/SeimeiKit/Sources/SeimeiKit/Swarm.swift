import Foundation

// Swarms: named groups of shikigami that share one goal and one message board (crates/core/src/swarm.rs).
// The wire rows come from `api/swarms`, the SSE `swarms` snapshot and the `swarm` events.

/// One shikigami in a swarm: its worker id and the name it answers to on the board.
public struct SwarmMember: Equatable, Hashable, Sendable {
    public let workerId: String
    public let name: String
    public let role: String
    public let workspace: String
    public let branch: String
    /// The member's live state, rolled up from its worker row; "gone" when the worker is no more.
    public let state: String
    public let summary: String

    public init?(json: [String: Any]) {
        let wid = jsonStr(json, "worker_id")
        guard !wid.isEmpty else { return nil }
        self.workerId = wid
        self.name = jsonStr(json, "name")
        self.role = jsonStr(json, "role")
        self.workspace = jsonStr(json, "workspace")
        self.branch = jsonStr(json, "branch")
        self.state = jsonStr(json, "state")
        self.summary = jsonStr(json, "summary")
    }

    /// The member's state as a short pill word.
    public var stateText: String {
        switch state {
        case "starting": return "starting"
        case "running": return "working"
        case "asking": return "asks"
        case "gone": return "gone"
        default: return state.isEmpty ? "idle" : state
        }
    }

    public var isBusy: Bool { activeWorkerStates.contains(state) }
}

/// One message on a swarm's board.
public struct SwarmPost: Equatable, Hashable, Sendable, Identifiable {
    public let id: Int64
    public let from: String
    public let text: String
    public let mentions: [String]
    public let ts: Double

    public init(json: [String: Any]) {
        self.id = jsonInt64(json, "id")
        self.from = jsonStr(json, "from")
        self.text = jsonStr(json, "text")
        self.mentions = (json["mentions"] as? [String]) ?? []
        self.ts = jsonDouble(json, "ts")
    }
}

/// A swarm as the server's row sees it: its state plus the live roll-up of its members.
public struct SwarmInfo: Identifiable, Equatable, Hashable, Sendable {
    public let id: String
    public let title: String
    public let goal: String
    public let cwd: String
    /// running | paused | done | stopped
    public let status: String
    public let members: [SwarmMember]
    public let board: [SwarmPost]
    public let hopCount: Int
    public let maxHops: Int
    public let timeoutMins: Int?
    public let createdAt: Double
    public let updatedAt: Double
    public let settledAt: Double?
    public let cappedAt: Double?
    public let costUsd: Double
    public let tokens: Int64
    public let ownerThread: String
    public let ownerThreadName: String

    public init?(json: [String: Any]) {
        let id = jsonStr(json, "id")
        guard !id.isEmpty else { return nil }
        self.id = id
        self.title = jsonStr(json, "title")
        self.goal = jsonStr(json, "goal")
        self.cwd = jsonStr(json, "cwd")
        self.status = jsonStr(json, "status")
        self.members = ((json["members"] as? [[String: Any]]) ?? []).compactMap(SwarmMember.init)
        self.board = ((json["board"] as? [[String: Any]]) ?? []).map(SwarmPost.init)
        self.hopCount = Int(jsonInt64(json, "hop_count"))
        self.maxHops = Int(jsonInt64(json, "max_hops"))
        let tm = jsonInt64(json, "timeout_mins")
        self.timeoutMins = tm > 0 ? Int(tm) : nil
        self.createdAt = jsonDouble(json, "created_at")
        self.updatedAt = jsonDouble(json, "updated_at")
        let settled = jsonDouble(json, "settled_at")
        self.settledAt = settled > 0 ? settled : nil
        let capped = jsonDouble(json, "capped_at")
        self.cappedAt = capped > 0 ? capped : nil
        self.costUsd = jsonDouble(json, "cost_usd")
        self.tokens = jsonInt64(json, "tokens")
        self.ownerThread = jsonStr(json, "owner_thread")
        self.ownerThreadName = jsonStr(json, "owner_thread_name")
    }

    /// Members still working: starting, running or asking.
    public var busyCount: Int { members.filter { $0.isBusy }.count }
    public var hasAsking: Bool { members.contains { $0.state == "asking" } }
    public var isActive: Bool {
        status == "running" || status == "paused" || hasAsking || busyCount > 0
    }

    /// The status as a short word for cards.
    public var statusText: String {
        switch status {
        case "running": return busyCount > 0 ? "Working" : "Running"
        case "paused": return "Paused"
        case "done": return "Settled"
        case "stopped": return "Stopped"
        default: return status.isEmpty ? "Unknown" : status.capitalized
        }
    }
}

/// What a swarm event says happened, as a short line (swarm.rs events.add).
public func swarmEventText(event: String, from: String) -> String {
    switch event {
    case "created": return "started"
    case "post": return from.isEmpty ? "new post" : "\(from) posted"
    case "paused": return "paused"
    case "stopped": return "stopped"
    case "done": return "settled"
    case "closed": return "closed"
    default: return event
    }
}
