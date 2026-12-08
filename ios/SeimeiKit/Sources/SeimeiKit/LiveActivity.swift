import Foundation

/// Lifecycle phase shown in the Dynamic Island and Lock Screen Live Activity.
public enum LiveActivityPhase: String, Codable, Equatable, Hashable, Sendable {
    case running
    case waiting
    case done
}

/// Deep-link target opened when the user taps the Live Activity.
public enum LiveActivityRoute: String, Codable, Equatable, Hashable, Sendable {
    case chat = "seimei://chat"
    case agents = "seimei://agents"

    public var url: URL {
        URL(string: rawValue)!
    }

    public static func parse(_ url: URL) -> LiveActivityRoute? {
        guard url.scheme?.lowercased() == "seimei" else { return nil }
        switch url.host?.lowercased() {
        case "chat":
            return .chat
        case "agents":
            return .agents
        default:
            return nil
        }
    }
}

/// Compact summary of one unsettled approval, question, or secret card.
public struct PendingApprovalInfo: Equatable, Hashable, Sendable {
    public let aid: String
    public let title: String
    public let detail: String

    public init(aid: String = "", title: String, detail: String = "") {
        self.aid = aid
        self.title = title
        self.detail = detail
    }

    /// Extracts unsettled approval, question, and secret cards from chat items in display order.
    public static func fromChatItems(_ items: [ChatItem], brand: String = Brand.defaultName) -> [PendingApprovalInfo] {
        let normalizedBrand = Brand.normalize(brand)
        var out: [PendingApprovalInfo] = []
        for item in items {
            guard case .approval(
                _, let aid, let who, let action, let target, let detail,
                _, let outcome, _, let sub, _, _, let secret
            ) = item, outcome == nil else {
                continue
            }
            let actor = (who.isEmpty || who == "seimei") ? normalizedBrand : who
            let title: String
            let line: String
            if let secret {
                let label = secret.label.isEmpty ? secret.name : secret.label
                title = "\(actor) asks for a secret"
                line = cleanLiveLine(!label.isEmpty ? label : secret.reason, limit: 80)
            } else if action == "question" {
                title = "\(actor) asks you"
                let body = !target.isEmpty ? target : (!detail.isEmpty ? detail : sub)
                line = cleanLiveLine(body, limit: 80)
            } else {
                let cleanTarget = cleanLiveLine(target, limit: 60)
                title = cleanTarget.isEmpty ? "\(actor) needs approval" : "\(actor) wants to \(cleanTarget)"
                let body = !detail.isEmpty ? detail : sub
                line = cleanLiveLine(body, limit: 80)
            }
            out.append(PendingApprovalInfo(aid: aid, title: title, detail: line))
        }
        return out
    }
}

/// Raw app state consumed to derive the current Live Activity snapshot.
public struct LiveActivityInput: Equatable, Sendable {
    public let brand: String
    public let dispatcherBusy: Bool
    public let quickBusy: Int
    public let turnDoing: String
    public let turnStarted: Double
    public let workers: [WorkerInfo]
    public let sessions: [SessionInfo]
    public let threads: [ThreadInfo]
    public let pendingApprovals: [PendingApprovalInfo]
    public let pendingApprovalCount: Int

    public init(
        brand: String = Brand.defaultName,
        dispatcherBusy: Bool = false,
        quickBusy: Int = 0,
        turnDoing: String = "",
        turnStarted: Double = 0,
        workers: [WorkerInfo] = [],
        sessions: [SessionInfo] = [],
        threads: [ThreadInfo] = [],
        pendingApprovals: [PendingApprovalInfo] = [],
        pendingApprovalCount: Int = 0
    ) {
        self.brand = Brand.normalize(brand)
        self.dispatcherBusy = dispatcherBusy
        self.quickBusy = max(0, quickBusy)
        self.turnDoing = turnDoing
        self.turnStarted = turnStarted
        self.workers = workers
        self.sessions = sessions
        self.threads = threads
        self.pendingApprovals = pendingApprovals
        self.pendingApprovalCount = max(0, pendingApprovalCount)
    }

    /// Parses an `api/history` response so background refresh and live SSE share one reducer.
    public static func fromHistoryJSON(
        _ json: [String: Any],
        fallbackBrand: String = Brand.defaultName
    ) -> LiveActivityInput {
        let brand = Brand.normalize((json["name"] as? String) ?? fallbackBrand)
        let st = (json["state"] as? [String: Any]) ?? [:]
        let dispatcherBusy = (st["busy"] as? Bool) ?? false
        let quickBusy = max(0, Int(jsonInt64(st, "quick_busy")))
        let turnDoing = jsonStr(st, "turn_doing")
        let turnStarted = jsonDouble(st, "turn_started")

        let rawWorkers = (json["workers"] as? [[String: Any]]) ?? []
        let workers = rawWorkers.compactMap(WorkerInfo.init)

        let rawSessions = (json["sessions"] as? [[String: Any]]) ?? []
        let sessions = rawSessions.compactMap(SessionInfo.init)

        let rawThreadsObj = (json["threads"] as? [String: Any]) ?? [:]
        let rawThreads = (rawThreadsObj["list"] as? [[String: Any]])
            ?? (rawThreadsObj["threads"] as? [[String: Any]])
            ?? []
        let threads = rawThreads.compactMap(ThreadInfo.init)

        let rawEvents = (json["events"] as? [[String: Any]]) ?? []
        let log = ChatLog(lane: "c")
        for ev in rawEvents {
            if jsonStr(ev, "lane") != "t" {
                log.add(ev)
            }
        }
        let approvals = PendingApprovalInfo.fromChatItems(log.items, brand: brand)

        return LiveActivityInput(
            brand: brand,
            dispatcherBusy: dispatcherBusy,
            quickBusy: quickBusy,
            turnDoing: turnDoing,
            turnStarted: turnStarted,
            workers: workers,
            sessions: sessions,
            threads: threads,
            pendingApprovals: approvals,
            pendingApprovalCount: log.waitingApprovals
        )
    }
}

/// Pure, Codable state rendered by the Dynamic Island and Lock Screen Live Activity.
public struct LiveActivitySnapshot: Equatable, Hashable, Codable, Sendable {
    public let title: String
    public let detail: String
    public let runningCount: Int
    public let needsApproval: Bool
    public let approvalCount: Int
    public let startedAt: Date
    public let phase: LiveActivityPhase
    public let route: LiveActivityRoute

    public var routeURL: String { route.rawValue }
    public var isActive: Bool { phase != .done }

    public init(
        title: String,
        detail: String,
        runningCount: Int,
        needsApproval: Bool,
        approvalCount: Int = 0,
        startedAt: Date,
        phase: LiveActivityPhase,
        route: LiveActivityRoute
    ) {
        self.title = title
        self.detail = detail
        self.runningCount = runningCount
        self.needsApproval = needsApproval
        self.approvalCount = approvalCount
        self.startedAt = startedAt
        self.phase = phase
        self.route = route
    }

    /// Derives the next Live Activity snapshot, returning `nil` when already idle and `.done` on idle transition.
    public static func derive(
        from input: LiveActivityInput,
        previous: LiveActivitySnapshot? = nil,
        now: Date = Date()
    ) -> LiveActivitySnapshot? {
        let activePrevious: LiveActivitySnapshot? = (previous?.phase == .done) ? nil : previous

        let askingWorkers = input.workers
            .filter { !$0.archived && $0.state == "asking" }
            .sorted { $0.updated > $1.updated }
        let askingSessions = input.sessions
            .filter { !$0.archived && $0.uiState == "ask" }
            .sorted { $0.updated > $1.updated }

        let runningWorkers = input.workers
            .filter { !$0.archived && ($0.state == "running" || $0.state == "starting") }
            .sorted { $0.updated > $1.updated }
        let runningSessions = input.sessions
            .filter { !$0.archived && $0.uiState == "work" }
            .sorted { $0.updated > $1.updated }
        let runningThreads = input.threads
            .filter { !$0.archived && $0.busy }
            .sorted { $0.updated > $1.updated }

        let dispatcherActive = input.dispatcherBusy || input.quickBusy > 0
        let dispatcherCount = (input.dispatcherBusy ? 1 : 0) + input.quickBusy
        let agentRunningCount = runningWorkers.count + runningSessions.count
        let runningCount = dispatcherCount + agentRunningCount + runningThreads.count

        let chatApprovalCount = max(input.pendingApprovals.count, input.pendingApprovalCount)
        let agentAskingCount = askingWorkers.count + askingSessions.count
        let totalApprovals = chatApprovalCount + agentAskingCount
        let needsApproval = totalApprovals > 0

        let startedAt = resolveStartedAt(
            turnStarted: input.turnStarted,
            previous: activePrevious,
            now: now
        )

        // Priority 1: waiting approvals, questions, secrets, or asking agents.
        if needsApproval {
            if chatApprovalCount > 0 {
                let firstCard = input.pendingApprovals.first
                let title: String
                let detail: String
                if totalApprovals > 1 {
                    title = "\(totalApprovals) items need attention"
                    if let first = firstCard, !first.title.isEmpty {
                        detail = cleanLiveLine(first.title, limit: 80)
                    } else if runningCount > 0 {
                        detail = "\(runningCount) running"
                    } else {
                        detail = "Tap to respond"
                    }
                } else {
                    let cardTitle = cleanLiveLine(firstCard?.title ?? "", limit: 64)
                    title = cardTitle.isEmpty ? "Approval needed" : cardTitle
                    let cardDetail = cleanLiveLine(firstCard?.detail ?? "", limit: 80)
                    if !cardDetail.isEmpty {
                        detail = cardDetail
                    } else if runningCount > 0 {
                        detail = runningCount == 1 ? "1 task running" : "\(runningCount) tasks running"
                    } else {
                        detail = "Tap to respond"
                    }
                }
                return LiveActivitySnapshot(
                    title: title,
                    detail: detail,
                    runningCount: runningCount,
                    needsApproval: true,
                    approvalCount: totalApprovals,
                    startedAt: startedAt,
                    phase: .waiting,
                    route: .chat
                )
            }

            // Asking worker(s) or session(s) on the Agents screen.
            let title: String
            let detail: String
            if agentAskingCount > 1 {
                title = "\(agentAskingCount) agents need input"
                let names = askingWorkers.map(\.name) + askingSessions.map(\.name)
                detail = summarizeNames(names)
            } else if let worker = askingWorkers.first {
                title = cleanLiveLine("\(worker.name) asks you", limit: 64)
                let body = !worker.question.isEmpty ? worker.question : (!worker.doing.isEmpty ? worker.doing : "Waiting for reply")
                detail = cleanLiveLine(body, limit: 80)
            } else if let session = askingSessions.first {
                title = cleanLiveLine("\(session.name) needs input", limit: 64)
                let body = !session.waitingFor.isEmpty ? "Waiting for \(session.waitingFor)" : "Tap to respond"
                detail = cleanLiveLine(body, limit: 80)
            } else {
                title = "Input needed"
                detail = "Tap to respond"
            }
            return LiveActivitySnapshot(
                title: title,
                detail: detail,
                runningCount: runningCount,
                needsApproval: true,
                approvalCount: totalApprovals,
                startedAt: startedAt,
                phase: .waiting,
                route: .agents
            )
        }

        // Priority 2: active main turn, workers, sessions, or side threads.
        if runningCount > 0 {
            let cleanDoing = cleanLiveLine(input.turnDoing, limit: 80)
            if dispatcherActive {
                if agentRunningCount == 0 && runningThreads.isEmpty {
                    let title = input.brand
                    let detail = !cleanDoing.isEmpty ? cleanDoing : (input.quickBusy > 0 && !input.dispatcherBusy ? "Quick reply\u{2026}" : "Working\u{2026}")
                    return LiveActivitySnapshot(
                        title: title,
                        detail: detail,
                        runningCount: runningCount,
                        needsApproval: false,
                        approvalCount: 0,
                        startedAt: startedAt,
                        phase: .running,
                        route: .chat
                    )
                }
                let title = "\(runningCount) tasks running"
                let detail: String
                if !cleanDoing.isEmpty {
                    detail = cleanDoing
                } else {
                    let names = runningWorkers.map(\.name) + runningSessions.map(\.name) + runningThreads.map(\.name)
                    detail = summarizeNames(names)
                }
                return LiveActivitySnapshot(
                    title: title,
                    detail: detail,
                    runningCount: runningCount,
                    needsApproval: false,
                    approvalCount: 0,
                    startedAt: startedAt,
                    phase: .running,
                    route: .chat
                )
            }

            if agentRunningCount == 1 && runningThreads.isEmpty {
                if let worker = runningWorkers.first {
                    let body = firstNonEmpty([worker.doing, worker.task, worker.project, "Running\u{2026}"])
                    return LiveActivitySnapshot(
                        title: cleanLiveLine(worker.name, limit: 64),
                        detail: cleanLiveLine(body, limit: 80),
                        runningCount: 1,
                        needsApproval: false,
                        approvalCount: 0,
                        startedAt: startedAt,
                        phase: .running,
                        route: .agents
                    )
                }
                if let session = runningSessions.first {
                    let sub: String
                    if !session.project.isEmpty && session.project != session.name {
                        sub = session.project
                    } else if session.via == "t3code" {
                        sub = "T3 Code"
                    } else {
                        sub = "Running\u{2026}"
                    }
                    return LiveActivitySnapshot(
                        title: cleanLiveLine(session.name, limit: 64),
                        detail: cleanLiveLine(sub, limit: 80),
                        runningCount: 1,
                        needsApproval: false,
                        approvalCount: 0,
                        startedAt: startedAt,
                        phase: .running,
                        route: .agents
                    )
                }
            }

            if agentRunningCount == 0 && runningThreads.count == 1, let thread = runningThreads.first {
                let body = !thread.doing.isEmpty ? thread.doing : "Working\u{2026}"
                return LiveActivitySnapshot(
                    title: cleanLiveLine(thread.name, limit: 64),
                    detail: cleanLiveLine(body, limit: 80),
                    runningCount: 1,
                    needsApproval: false,
                    approvalCount: 0,
                    startedAt: startedAt,
                    phase: .running,
                    route: .chat
                )
            }

            let allNames = runningWorkers.map(\.name) + runningSessions.map(\.name) + runningThreads.map(\.name)
            let route: LiveActivityRoute = agentRunningCount > 0 ? .agents : .chat
            let title = agentRunningCount > 0 ? "\(runningCount) agents running" : "\(runningCount) threads running"
            return LiveActivitySnapshot(
                title: title,
                detail: summarizeNames(allNames),
                runningCount: runningCount,
                needsApproval: false,
                approvalCount: 0,
                startedAt: startedAt,
                phase: .running,
                route: route
            )
        }

        // Priority 3: idle transition emits one `.done` snapshot; already idle returns nil.
        guard let activePrevious else { return nil }
        let doneTitle = activePrevious.runningCount > 1 ? "All done" : activePrevious.title
        return LiveActivitySnapshot(
            title: doneTitle,
            detail: "Done",
            runningCount: 0,
            needsApproval: false,
            approvalCount: 0,
            startedAt: activePrevious.startedAt,
            phase: .done,
            route: activePrevious.route
        )
    }

    private static func resolveStartedAt(
        turnStarted: Double,
        previous: LiveActivitySnapshot?,
        now: Date
    ) -> Date {
        if let previous {
            return previous.startedAt
        }
        if turnStarted > 0 {
            let candidate = Date(timeIntervalSince1970: turnStarted)
            return candidate <= now ? candidate : now
        }
        return now
    }

    private static func firstNonEmpty(_ candidates: [String]) -> String {
        for c in candidates {
            let trimmed = c.trimmingCharacters(in: .whitespacesAndNewlines)
            if !trimmed.isEmpty { return trimmed }
        }
        return ""
    }

    private static func summarizeNames(_ names: [String]) -> String {
        let cleaned = names.map { cleanLiveLine($0, limit: 28) }.filter { !$0.isEmpty }
        guard !cleaned.isEmpty else { return "Working\u{2026}" }
        if cleaned.count <= 2 {
            return cleaned.joined(separator: ", ")
        }
        let head = cleaned.prefix(2).joined(separator: ", ")
        return "\(head) +\(cleaned.count - 2)"
    }
}

/// Collapses whitespace to one trimmed line and caps length to keep ActivityKit payloads small.
private func cleanLiveLine(_ raw: String, limit: Int) -> String {
    let lines = raw.components(separatedBy: .newlines)
    var first = ""
    for line in lines {
        let trimmed = line.trimmingCharacters(in: .whitespacesAndNewlines)
        if !trimmed.isEmpty {
            first = trimmed
            break
        }
    }
    if first.isEmpty { return "" }
    let collapsed = first.split(whereSeparator: { $0.isWhitespace }).joined(separator: " ")
    if collapsed.count <= limit {
        return collapsed
    }
    let idx = collapsed.index(collapsed.startIndex, offsetBy: max(1, limit - 1))
    return String(collapsed[..<idx]).trimmingCharacters(in: .whitespaces) + "\u{2026}"
}
