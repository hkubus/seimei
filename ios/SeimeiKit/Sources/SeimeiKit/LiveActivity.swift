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

/// Compact per-task row shown in the expanded Dynamic Island and Lock Screen banner.
public struct LiveActivityTaskItem: Identifiable, Equatable, Hashable, Codable, Sendable {
    public let id: String
    public let name: String
    public let detail: String
    public let phase: LiveActivityPhase

    public init(id: String, name: String, detail: String = "", phase: LiveActivityPhase) {
        self.id = id
        self.name = name
        self.detail = detail
        self.phase = phase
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
    public let chatToolDetail: String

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
        pendingApprovalCount: Int = 0,
        chatToolDetail: String = ""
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
        self.chatToolDetail = chatToolDetail
    }

    /// Extracts the most specific live action from the active chat turn's activity steps.
    public static func extractChatDetail(from items: [ChatItem]) -> String {
        outer: for item in items.reversed() {
            switch item {
            case .activity(_, let steps):
                for step in steps.reversed() {
                    if case .tool(let call) = step, call.running {
                        let formatted = liveToolDetail(name: call.name, summary: call.summary, command: call.command)
                        if !formatted.isEmpty { return formatted }
                    }
                }
            case .msg:
                break outer
            default:
                continue
            }
        }

        if let last = items.last, case .activity(_, let steps) = last {
            if let lastStep = steps.last, case .thought = lastStep {
                return "Thinking"
            }
        }
        return ""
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
        let chatToolDetail = extractChatDetail(from: log.items)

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
            pendingApprovalCount: log.waitingApprovals,
            chatToolDetail: chatToolDetail
        )
    }
}

/// Pure, Codable state rendered by the Dynamic Island and Lock Screen Live Activity.
public struct LiveActivitySnapshot: Equatable, Hashable, Codable, Sendable {
    public static let maxItems = 3

    public let title: String
    public let detail: String
    public let runningCount: Int
    public let needsApproval: Bool
    public let approvalCount: Int
    public let startedAt: Date
    public let phase: LiveActivityPhase
    public let route: LiveActivityRoute
    public let items: [LiveActivityTaskItem]
    public let extraCount: Int

    public var routeURL: String { route.rawValue }
    public var isActive: Bool { phase != .done }
    public var totalItemCount: Int { items.count + extraCount }

    public init(
        title: String,
        detail: String,
        runningCount: Int,
        needsApproval: Bool,
        approvalCount: Int = 0,
        startedAt: Date,
        phase: LiveActivityPhase,
        route: LiveActivityRoute,
        items: [LiveActivityTaskItem] = [],
        extraCount: Int = 0
    ) {
        self.title = title
        self.detail = detail
        self.runningCount = runningCount
        self.needsApproval = needsApproval
        self.approvalCount = approvalCount
        self.startedAt = startedAt
        self.phase = phase
        self.route = route
        self.items = items
        self.extraCount = max(0, extraCount)
    }

    private enum CodingKeys: String, CodingKey {
        case title, detail, runningCount, needsApproval, approvalCount
        case startedAt, phase, route, items, extraCount
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        self.title = try c.decode(String.self, forKey: .title)
        self.detail = try c.decode(String.self, forKey: .detail)
        self.runningCount = try c.decode(Int.self, forKey: .runningCount)
        self.needsApproval = try c.decode(Bool.self, forKey: .needsApproval)
        self.approvalCount = try c.decodeIfPresent(Int.self, forKey: .approvalCount) ?? 0
        self.startedAt = try c.decode(Date.self, forKey: .startedAt)
        self.phase = try c.decode(LiveActivityPhase.self, forKey: .phase)
        self.route = try c.decode(LiveActivityRoute.self, forKey: .route)
        self.items = try c.decodeIfPresent([LiveActivityTaskItem].self, forKey: .items) ?? []
        self.extraCount = max(0, try c.decodeIfPresent(Int.self, forKey: .extraCount) ?? 0)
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

        let dispatcherDetail = resolveDispatcherDetail(input)
        let allItems = buildTaskItems(
            input: input,
            dispatcherDetail: dispatcherDetail,
            chatApprovalCount: chatApprovalCount,
            askingWorkers: askingWorkers,
            askingSessions: askingSessions,
            runningWorkers: runningWorkers,
            runningSessions: runningSessions,
            runningThreads: runningThreads
        )
        let visibleItems = Array(allItems.prefix(maxItems))
        let extraCount = max(0, allItems.count - visibleItems.count)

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
                    route: .chat,
                    items: visibleItems,
                    extraCount: extraCount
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
                let body = askingSessionDetail(session, fallback: "Tap to respond")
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
                route: .agents,
                items: visibleItems,
                extraCount: extraCount
            )
        }

        // Priority 2: active main turn, workers, sessions, or side threads.
        if runningCount > 0 {
            if dispatcherActive {
                if agentRunningCount == 0 && runningThreads.isEmpty {
                    return LiveActivitySnapshot(
                        title: input.brand,
                        detail: dispatcherDetail,
                        runningCount: runningCount,
                        needsApproval: false,
                        approvalCount: 0,
                        startedAt: startedAt,
                        phase: .running,
                        route: .chat,
                        items: visibleItems,
                        extraCount: extraCount
                    )
                }
                let title = "\(runningCount) tasks running"
                let detail: String
                if !cleanLiveLine(input.chatToolDetail, limit: 80).isEmpty {
                    detail = cleanLiveLine(input.chatToolDetail, limit: 80)
                } else if !cleanLiveLine(input.turnDoing, limit: 80).isEmpty {
                    detail = cleanLiveLine(input.turnDoing, limit: 80)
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
                    route: .chat,
                    items: visibleItems,
                    extraCount: extraCount
                )
            }

            if agentRunningCount == 1 && runningThreads.isEmpty {
                if let worker = runningWorkers.first {
                    return LiveActivitySnapshot(
                        title: cleanLiveLine(worker.name, limit: 64),
                        detail: cleanLiveLine(runningWorkerDetail(worker), limit: 80),
                        runningCount: 1,
                        needsApproval: false,
                        approvalCount: 0,
                        startedAt: startedAt,
                        phase: .running,
                        route: .agents,
                        items: visibleItems,
                        extraCount: extraCount
                    )
                }
                if let session = runningSessions.first {
                    return LiveActivitySnapshot(
                        title: cleanLiveLine(session.name, limit: 64),
                        detail: cleanLiveLine(runningSessionDetail(session), limit: 80),
                        runningCount: 1,
                        needsApproval: false,
                        approvalCount: 0,
                        startedAt: startedAt,
                        phase: .running,
                        route: .agents,
                        items: visibleItems,
                        extraCount: extraCount
                    )
                }
            }

            if agentRunningCount == 0 && runningThreads.count == 1, let thread = runningThreads.first {
                return LiveActivitySnapshot(
                    title: cleanLiveLine(thread.name, limit: 64),
                    detail: cleanLiveLine(runningThreadDetail(thread), limit: 80),
                    runningCount: 1,
                    needsApproval: false,
                    approvalCount: 0,
                    startedAt: startedAt,
                    phase: .running,
                    route: .chat,
                    items: visibleItems,
                    extraCount: extraCount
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
                route: route,
                items: visibleItems,
                extraCount: extraCount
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
            route: activePrevious.route,
            items: [],
            extraCount: 0
        )
    }

    private static func resolveDispatcherDetail(_ input: LiveActivityInput) -> String {
        let specific = cleanLiveLine(input.chatToolDetail, limit: 80)
        if !specific.isEmpty { return specific }
        let doing = cleanLiveLine(input.turnDoing, limit: 80)
        if !doing.isEmpty { return doing }
        if input.quickBusy > 0 && !input.dispatcherBusy {
            return input.quickBusy > 1 ? "\(input.quickBusy) quick replies" : "Quick reply\u{2026}"
        }
        return "Working\u{2026}"
    }

    private static func buildTaskItems(
        input: LiveActivityInput,
        dispatcherDetail: String,
        chatApprovalCount: Int,
        askingWorkers: [WorkerInfo],
        askingSessions: [SessionInfo],
        runningWorkers: [WorkerInfo],
        runningSessions: [SessionInfo],
        runningThreads: [ThreadInfo]
    ) -> [LiveActivityTaskItem] {
        var out: [LiveActivityTaskItem] = []

        for (idx, card) in input.pendingApprovals.enumerated() {
            let itemId = card.aid.isEmpty ? "approval:\(idx)" : "approval:\(cleanLiveLine(card.aid, limit: 16))"
            let name = cleanLiveLine(card.title.isEmpty ? "Approval needed" : card.title, limit: 36)
            let detail = cleanLiveLine(card.detail.isEmpty ? "Waiting for OK" : card.detail, limit: 48)
            out.append(LiveActivityTaskItem(id: itemId, name: name, detail: detail, phase: .waiting))
        }
        if chatApprovalCount > input.pendingApprovals.count {
            let missing = chatApprovalCount - input.pendingApprovals.count
            for idx in 0..<missing {
                out.append(LiveActivityTaskItem(
                    id: "approval:extra:\(idx)",
                    name: "Approval needed",
                    detail: "Waiting for OK",
                    phase: .waiting
                ))
            }
        }

        for worker in askingWorkers {
            let detail = firstNonEmpty([worker.question, worker.doing, "Waiting for reply"])
            out.append(LiveActivityTaskItem(
                id: "worker:\(cleanLiveLine(worker.id, limit: 16))",
                name: cleanLiveLine(worker.name, limit: 36),
                detail: cleanLiveLine(detail, limit: 48),
                phase: .waiting
            ))
        }

        for session in askingSessions {
            let detail = askingSessionDetail(session, fallback: "Waiting for OK")
            out.append(LiveActivityTaskItem(
                id: "session:\(session.pid)",
                name: cleanLiveLine(session.name, limit: 36),
                detail: cleanLiveLine(detail, limit: 48),
                phase: .waiting
            ))
        }

        if input.dispatcherBusy {
            out.append(LiveActivityTaskItem(
                id: "chat:main",
                name: cleanLiveLine(input.brand, limit: 36),
                detail: cleanLiveLine(dispatcherDetail, limit: 48),
                phase: .running
            ))
        }

        if input.quickBusy > 0 {
            let quickName = input.dispatcherBusy ? "Quick reply" : cleanLiveLine(input.brand, limit: 36)
            let quickDetail = input.quickBusy > 1 ? "\(input.quickBusy) quick replies" : "Quick reply\u{2026}"
            out.append(LiveActivityTaskItem(
                id: "chat:quick",
                name: quickName,
                detail: quickDetail,
                phase: .running
            ))
        }

        for worker in runningWorkers {
            out.append(LiveActivityTaskItem(
                id: "worker:\(cleanLiveLine(worker.id, limit: 16))",
                name: cleanLiveLine(worker.name, limit: 36),
                detail: cleanLiveLine(runningWorkerDetail(worker), limit: 48),
                phase: .running
            ))
        }

        for session in runningSessions {
            out.append(LiveActivityTaskItem(
                id: "session:\(session.pid)",
                name: cleanLiveLine(session.name, limit: 36),
                detail: cleanLiveLine(runningSessionDetail(session), limit: 48),
                phase: .running
            ))
        }

        for thread in runningThreads {
            out.append(LiveActivityTaskItem(
                id: "thread:\(cleanLiveLine(thread.id, limit: 16))",
                name: cleanLiveLine(thread.name, limit: 36),
                detail: cleanLiveLine(runningThreadDetail(thread), limit: 48),
                phase: .running
            ))
        }

        return out
    }

    private static func askingSessionDetail(_ session: SessionInfo, fallback: String) -> String {
        if !session.ask.isEmpty { return session.ask }
        if !session.waitingFor.isEmpty { return "Waiting for \(session.waitingFor)" }
        if !session.waitingText.isEmpty { return session.waitingText }
        return fallback
    }

    private static func runningWorkerDetail(_ worker: WorkerInfo) -> String {
        firstNonEmpty([worker.doing, worker.task, worker.project, shortModelName(worker.model), "Running\u{2026}"])
    }

    private static func runningSessionDetail(_ session: SessionInfo) -> String {
        if !session.doing.isEmpty { return session.doing }
        let project = (!session.project.isEmpty && session.project != session.name) ? session.project : ""
        let model = shortModelName(session.model)
        if !project.isEmpty && !model.isEmpty {
            return "\(project) \u{00B7} \(model)"
        }
        if !project.isEmpty { return project }
        if !model.isEmpty { return model }
        if !session.line.isEmpty { return session.line }
        if session.via == "t3code" || session.kind == "t3code" { return "T3 Code" }
        return "Running\u{2026}"
    }

    private static func runningThreadDetail(_ thread: ThreadInfo) -> String {
        firstNonEmpty([thread.doing, shortModelName(thread.model), "Working\u{2026}"])
    }

    private static func shortModelName(_ raw: String) -> String {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        if trimmed.hasPrefix("claude-") {
            return String(trimmed.dropFirst("claude-".count))
        }
        return trimmed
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

/// Formats a live tool call into a specific, compact action string for the Live Activity.
public func liveToolDetail(name: String, summary: String = "", command: String = "") -> String {
    let trimmedName = name.trimmingCharacters(in: .whitespacesAndNewlines)
    guard !trimmedName.isEmpty else { return "" }

    let rawArg = !summary.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ? summary : command
    let cleanArg = cleanLiveLine(rawArg, limit: 56)
    let arg = (cleanArg.hasPrefix("{") || cleanArg.hasPrefix("[")) ? "" : cleanArg

    switch trimmedName {
    case "Bash", "run_command":
        return arg.isEmpty ? "Running a command" : "Running: \(arg)"
    case "Read", "read_file", "view_file":
        let file = shortPathLabel(arg)
        return file.isEmpty ? "Reading a file" : "Reading \(file)"
    case "Edit", "Write", "MultiEdit", "NotebookEdit", "edit_file", "write_file":
        let file = shortPathLabel(arg)
        return file.isEmpty ? "Editing a file" : "Editing \(file)"
    case "Grep", "Glob", "grep_search", "find_by_name":
        return arg.isEmpty ? "Searching files" : "Searching \(arg)"
    case "WebSearch", "search_web":
        return arg.isEmpty ? "Searching the web" : "Searching \(arg)"
    case "WebFetch":
        let target = shortURLLabel(arg)
        return target.isEmpty ? "Opening a page" : "Opening \(target)"
    case "Agent", "Task":
        return arg.isEmpty ? "Running a subagent" : "Subagent: \(arg)"
    case "TodoWrite", "TaskCreate", "TaskUpdate", "TaskList", "TaskGet":
        return "Updating steps"
    default:
        let base = doingPhrase(trimmedName)
        return arg.isEmpty ? base : "\(base): \(arg)"
    }
}

private func shortPathLabel(_ raw: String) -> String {
    guard !raw.isEmpty else { return "" }
    if raw.contains("/") {
        let base = URL(fileURLWithPath: raw).lastPathComponent
        if !base.isEmpty && base != "/" {
            return cleanLiveLine(base, limit: 40)
        }
    }
    return cleanLiveLine(raw, limit: 40)
}

private func shortURLLabel(_ raw: String) -> String {
    guard !raw.isEmpty else { return "" }
    var s = raw
    if s.hasPrefix("https://") {
        s = String(s.dropFirst("https://".count))
    } else if s.hasPrefix("http://") {
        s = String(s.dropFirst("http://".count))
    }
    if s.hasPrefix("www.") {
        s = String(s.dropFirst("www.".count))
    }
    return cleanLiveLine(s, limit: 44)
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
