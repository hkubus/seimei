import Foundation
import XCTest

@testable import SeimeiKit

final class LiveActivityTests: XCTestCase {
    private let baseNow = Date(timeIntervalSince1970: 1_700_000_500)

    private func makeWorker(
        id: String,
        name: String,
        state: String,
        doing: String = "",
        task: String = "",
        question: String = "",
        project: String = "",
        updated: Double = 100,
        archived: Bool = false
    ) -> WorkerInfo {
        WorkerInfo(json: [
            "id": id,
            "name": name,
            "state": state,
            "doing": doing,
            "task": task,
            "question": question,
            "project": project,
            "updated": updated,
            "archived": archived,
        ])!
    }

    private func makeSession(
        pid: Int64,
        name: String,
        status: String,
        project: String = "",
        via: String = "",
        kind: String = "",
        model: String = "",
        doing: Any? = nil,
        line: String = "",
        waitingFor: String = "",
        waitingText: String = "",
        ask: String = "",
        question: Bool = false,
        updated: Double = 100,
        archived: Bool = false
    ) -> SessionInfo {
        var json: [String: Any] = [
            "pid": pid,
            "name": name,
            "status": status,
            "project": project,
            "via": via,
            "kind": kind,
            "model": model,
            "line": line,
            "waiting_for": waitingFor,
            "waiting_text": waitingText,
            "ask": ask,
            "question": question,
            "updated": updated,
            "archived": archived,
        ]
        if let doing {
            json["doing"] = doing
        }
        return SessionInfo(json: json)!
    }

    private func makeThread(
        id: String,
        name: String,
        busy: Bool = true,
        doing: String = "",
        model: String = "",
        updated: Double = 100,
        archived: Bool = false
    ) -> ThreadInfo {
        ThreadInfo(json: [
            "id": id,
            "name": name,
            "state": busy ? "running" : "idle",
            "busy": busy,
            "doing": doing,
            "model": model,
            "updated": updated,
            "archived": archived,
        ])!
    }

    func testIdleReturnsNilWithoutPrevious() {
        let input = LiveActivityInput(brand: "meimei")
        XCTAssertNil(LiveActivitySnapshot.derive(from: input, previous: nil, now: baseNow))
    }

    func testSingleDispatcherTurnWithDoingAndStartTime() throws {
        let started: Double = 1_700_000_420
        let input = LiveActivityInput(
            brand: "meimei",
            dispatcherBusy: true,
            turnDoing: "Running cargo test\nsecond line ignored",
            turnStarted: started
        )
        let snap = try XCTUnwrap(LiveActivitySnapshot.derive(from: input, previous: nil, now: baseNow))
        XCTAssertEqual(snap.phase, .running)
        XCTAssertEqual(snap.title, "meimei")
        XCTAssertEqual(snap.detail, "Running cargo test")
        XCTAssertEqual(snap.runningCount, 1)
        XCTAssertFalse(snap.needsApproval)
        XCTAssertEqual(snap.approvalCount, 0)
        XCTAssertEqual(snap.startedAt, Date(timeIntervalSince1970: started))
        XCTAssertEqual(snap.route, .chat)
        XCTAssertEqual(snap.routeURL, "seimei://chat")
        XCTAssertEqual(snap.items, [
            LiveActivityTaskItem(id: "chat:main", name: "meimei", detail: "Running cargo test", phase: .running),
        ])
        XCTAssertEqual(snap.extraCount, 0)
    }

    func testSingleDispatcherTurnDefaultsDetailWhenEmpty() throws {
        let input = LiveActivityInput(brand: "meimei", dispatcherBusy: true)
        let snap = try XCTUnwrap(LiveActivitySnapshot.derive(from: input, previous: nil, now: baseNow))
        XCTAssertEqual(snap.phase, .running)
        XCTAssertEqual(snap.detail, "Working\u{2026}")
        XCTAssertEqual(snap.startedAt, baseNow)
        XCTAssertEqual(snap.route, .chat)
    }

    func testQuickReplyCountsAsActiveChatTurn() throws {
        let input = LiveActivityInput(brand: "meimei", dispatcherBusy: false, quickBusy: 1)
        let snap = try XCTUnwrap(LiveActivitySnapshot.derive(from: input, previous: nil, now: baseNow))
        XCTAssertEqual(snap.phase, .running)
        XCTAssertEqual(snap.runningCount, 1)
        XCTAssertEqual(snap.detail, "Quick reply\u{2026}")
        XCTAssertEqual(snap.route, .chat)
    }

    func testSingleRunningWorkerRoutesToAgents() throws {
        let worker = makeWorker(id: "w1", name: "builder", state: "running", doing: "Compiling workspace")
        let input = LiveActivityInput(workers: [worker])
        let snap = try XCTUnwrap(LiveActivitySnapshot.derive(from: input, previous: nil, now: baseNow))
        XCTAssertEqual(snap.phase, .running)
        XCTAssertEqual(snap.title, "builder")
        XCTAssertEqual(snap.detail, "Compiling workspace")
        XCTAssertEqual(snap.runningCount, 1)
        XCTAssertFalse(snap.needsApproval)
        XCTAssertEqual(snap.route, .agents)
        XCTAssertEqual(snap.routeURL, "seimei://agents")
    }

    func testSingleRunningT3CodeSessionRoutesToAgents() throws {
        let session = makeSession(pid: 9001, name: "Fix auth race", status: "busy", project: "seimei", via: "t3code")
        let input = LiveActivityInput(sessions: [session])
        let snap = try XCTUnwrap(LiveActivitySnapshot.derive(from: input, previous: nil, now: baseNow))
        XCTAssertEqual(snap.phase, .running)
        XCTAssertEqual(snap.title, "Fix auth race")
        XCTAssertEqual(snap.detail, "seimei")
        XCTAssertEqual(snap.runningCount, 1)
        XCTAssertEqual(snap.route, .agents)
    }

    func testMultipleRunningAgentsAndT3Threads() throws {
        let w1 = makeWorker(id: "w1", name: "alpha", state: "running", doing: "Testing", updated: 200)
        let w2 = makeWorker(id: "w2", name: "beta", state: "starting", updated: 150)
        let s1 = makeSession(pid: 101, name: "ios-island", status: "busy", via: "t3code", updated: 300)
        let archived = makeWorker(id: "w3", name: "old", state: "running", archived: true)
        let idle = makeSession(pid: 102, name: "idle-shell", status: "idle")

        let input = LiveActivityInput(workers: [w1, w2, archived], sessions: [s1, idle])
        let snap = try XCTUnwrap(LiveActivitySnapshot.derive(from: input, previous: nil, now: baseNow))
        XCTAssertEqual(snap.phase, .running)
        XCTAssertEqual(snap.runningCount, 3)
        XCTAssertEqual(snap.title, "3 agents running")
        XCTAssertEqual(snap.detail, "alpha, beta +1")
        XCTAssertEqual(snap.route, .agents)
        XCTAssertEqual(snap.items.map(\.name), ["alpha", "beta", "ios-island"])
        XCTAssertEqual(snap.extraCount, 0)
    }

    func testDispatcherPlusRunningAgentsCombinesCountsAndRoutesToChat() throws {
        let w1 = makeWorker(id: "w1", name: "alpha", state: "running")
        let s1 = makeSession(pid: 202, name: "t3-thread", status: "running", via: "t3code")
        let input = LiveActivityInput(
            brand: "meimei",
            dispatcherBusy: true,
            turnDoing: "Checking CI status",
            workers: [w1],
            sessions: [s1]
        )
        let snap = try XCTUnwrap(LiveActivitySnapshot.derive(from: input, previous: nil, now: baseNow))
        XCTAssertEqual(snap.phase, .running)
        XCTAssertEqual(snap.runningCount, 3)
        XCTAssertEqual(snap.title, "3 tasks running")
        XCTAssertEqual(snap.detail, "Checking CI status")
        XCTAssertEqual(snap.route, .chat)
    }

    func testPendingApprovalTakesPriorityOverRunningWork() throws {
        let w1 = makeWorker(id: "w1", name: "alpha", state: "running", doing: "Building")
        let card = PendingApprovalInfo(aid: "a1", title: "meimei wants to run git push", detail: "git push origin main")
        let input = LiveActivityInput(
            brand: "meimei",
            dispatcherBusy: true,
            turnDoing: "Waiting on approval",
            workers: [w1],
            pendingApprovals: [card],
            pendingApprovalCount: 1
        )
        let snap = try XCTUnwrap(LiveActivitySnapshot.derive(from: input, previous: nil, now: baseNow))
        XCTAssertEqual(snap.phase, .waiting)
        XCTAssertTrue(snap.needsApproval)
        XCTAssertEqual(snap.approvalCount, 1)
        XCTAssertEqual(snap.runningCount, 2)
        XCTAssertEqual(snap.title, "meimei wants to run git push")
        XCTAssertEqual(snap.detail, "git push origin main")
        XCTAssertEqual(snap.route, .chat)
    }

    func testMultiplePendingApprovalsSummarizeCount() throws {
        let c1 = PendingApprovalInfo(aid: "a1", title: "meimei asks for a secret", detail: "API token")
        let c2 = PendingApprovalInfo(aid: "a2", title: "meimei asks you", detail: "Ship now?")
        let input = LiveActivityInput(pendingApprovals: [c1, c2], pendingApprovalCount: 2)
        let snap = try XCTUnwrap(LiveActivitySnapshot.derive(from: input, previous: nil, now: baseNow))
        XCTAssertEqual(snap.phase, .waiting)
        XCTAssertTrue(snap.needsApproval)
        XCTAssertEqual(snap.approvalCount, 2)
        XCTAssertEqual(snap.title, "2 items need attention")
        XCTAssertEqual(snap.detail, "meimei asks for a secret")
        XCTAssertEqual(snap.route, .chat)
    }

    func testAskingAgentTakesPriorityOverRunningAgentsAndRoutesToAgents() throws {
        let running = makeWorker(id: "w1", name: "builder", state: "running", doing: "Compiling")
        let asking = makeWorker(id: "w2", name: "reviewer", state: "asking", question: "Merge to main?")
        let input = LiveActivityInput(workers: [running, asking])
        let snap = try XCTUnwrap(LiveActivitySnapshot.derive(from: input, previous: nil, now: baseNow))
        XCTAssertEqual(snap.phase, .waiting)
        XCTAssertTrue(snap.needsApproval)
        XCTAssertEqual(snap.approvalCount, 1)
        XCTAssertEqual(snap.runningCount, 1)
        XCTAssertEqual(snap.title, "reviewer asks you")
        XCTAssertEqual(snap.detail, "Merge to main?")
        XCTAssertEqual(snap.route, .agents)
    }

    func testAskingT3SessionSetsWaitingPhase() throws {
        let asking = makeSession(pid: 55, name: "Deploy thread", status: "waiting", via: "t3code", waitingFor: "approval")
        let input = LiveActivityInput(sessions: [asking])
        let snap = try XCTUnwrap(LiveActivitySnapshot.derive(from: input, previous: nil, now: baseNow))
        XCTAssertEqual(snap.phase, .waiting)
        XCTAssertTrue(snap.needsApproval)
        XCTAssertEqual(snap.title, "Deploy thread needs input")
        XCTAssertEqual(snap.detail, "Waiting for approval")
        XCTAssertEqual(snap.route, .agents)
    }

    func testTransitionToIdleEmitsDoneOnceThenNil() throws {
        let startedAt = Date(timeIntervalSince1970: 1_700_000_100)
        let running = try XCTUnwrap(LiveActivitySnapshot.derive(
            from: LiveActivityInput(brand: "meimei", dispatcherBusy: true, turnDoing: "Editing", turnStarted: startedAt.timeIntervalSince1970),
            previous: nil,
            now: baseNow
        ))
        XCTAssertEqual(running.phase, .running)

        // Preserves startedAt across active updates.
        let later = baseNow.addingTimeInterval(30)
        let updated = try XCTUnwrap(LiveActivitySnapshot.derive(
            from: LiveActivityInput(brand: "meimei", dispatcherBusy: true, turnDoing: "Testing", turnStarted: later.timeIntervalSince1970),
            previous: running,
            now: later
        ))
        XCTAssertEqual(updated.startedAt, startedAt)

        // Transition to idle emits .done preserving startedAt and route.
        let done = try XCTUnwrap(LiveActivitySnapshot.derive(
            from: LiveActivityInput(brand: "meimei"),
            previous: updated,
            now: later.addingTimeInterval(10)
        ))
        XCTAssertEqual(done.phase, .done)
        XCTAssertEqual(done.title, "meimei")
        XCTAssertEqual(done.detail, "Done")
        XCTAssertEqual(done.runningCount, 0)
        XCTAssertFalse(done.needsApproval)
        XCTAssertEqual(done.startedAt, startedAt)
        XCTAssertEqual(done.route, .chat)

        // Subsequent idle after .done returns nil.
        XCTAssertNil(LiveActivitySnapshot.derive(
            from: LiveActivityInput(brand: "meimei"),
            previous: done,
            now: later.addingTimeInterval(15)
        ))

        // New work after .done starts fresh with a new startedAt.
        let freshNow = later.addingTimeInterval(60)
        let fresh = try XCTUnwrap(LiveActivitySnapshot.derive(
            from: LiveActivityInput(workers: [makeWorker(id: "w9", name: "runner", state: "running")]),
            previous: done,
            now: freshNow
        ))
        XCTAssertEqual(fresh.phase, .running)
        XCTAssertEqual(fresh.startedAt, freshNow)
        XCTAssertEqual(fresh.route, .agents)
    }

    func testMultiTaskTransitionToIdleUsesAllDoneTitle() throws {
        let w1 = makeWorker(id: "w1", name: "a", state: "running")
        let w2 = makeWorker(id: "w2", name: "b", state: "running")
        let running = try XCTUnwrap(LiveActivitySnapshot.derive(
            from: LiveActivityInput(workers: [w1, w2]),
            previous: nil,
            now: baseNow
        ))
        let done = try XCTUnwrap(LiveActivitySnapshot.derive(
            from: LiveActivityInput(),
            previous: running,
            now: baseNow.addingTimeInterval(20)
        ))
        XCTAssertEqual(done.phase, .done)
        XCTAssertEqual(done.title, "All done")
        XCTAssertEqual(done.route, .agents)
    }

    func testPendingApprovalExtractionFromChatLog() {
        let log = ChatLog(lane: "c")
        log.add([
            "id": 1, "type": "approval", "aid": "a1", "who": "seimei",
            "action": "bash", "target": "run tests", "detail": "cargo test",
        ])
        log.add([
            "id": 2, "type": "approval_done", "aid": "a1", "outcome": "approved",
        ])
        log.add([
            "id": 3, "type": "approval", "aid": "a2", "who": "builder",
            "action": "question", "target": "Use release build?", "detail": "",
        ])
        log.add([
            "id": 4, "type": "approval", "aid": "a3", "who": "seimei",
            "action": "secret", "target": "", "detail": "",
            "secret": ["name": "GH_TOKEN", "label": "GitHub token", "reason": "Push branch"],
        ])

        let pending = PendingApprovalInfo.fromChatItems(log.items, brand: "meimei")
        XCTAssertEqual(pending.count, 2)
        XCTAssertEqual(pending[0].aid, "a2")
        XCTAssertEqual(pending[0].title, "builder asks you")
        XCTAssertEqual(pending[0].detail, "Use release build?")
        XCTAssertEqual(pending[1].aid, "a3")
        XCTAssertEqual(pending[1].title, "meimei asks for a secret")
        XCTAssertEqual(pending[1].detail, "GitHub token")
    }

    func testFromHistoryJSONParsesLiveStateAndApprovals() throws {
        let json: [String: Any] = [
            "name": "meimei",
            "state": [
                "busy": true,
                "quick_busy": 0,
                "turn_doing": "Checking status",
                "turn_started": 1_700_000_400.0,
            ],
            "workers": [
                ["id": "w1", "name": "worker-1", "state": "running", "doing": "Linting"],
            ],
            "sessions": [
                ["pid": 42, "name": "T3 feature", "status": "busy", "via": "t3code"],
            ],
            "events": [
                [
                    "id": 10, "type": "approval", "aid": "a10", "who": "seimei",
                    "action": "edit", "target": "edit Info.plist", "detail": "Add live activities",
                ],
            ],
        ]
        let input = LiveActivityInput.fromHistoryJSON(json)
        let snap = try XCTUnwrap(LiveActivitySnapshot.derive(from: input, previous: nil, now: baseNow))
        XCTAssertEqual(snap.phase, .waiting)
        XCTAssertTrue(snap.needsApproval)
        XCTAssertEqual(snap.runningCount, 3)
        XCTAssertEqual(snap.title, "meimei wants to edit Info.plist")
        XCTAssertEqual(snap.detail, "Add live activities")
        XCTAssertEqual(snap.route, .chat)
    }

    func testDeepLinkRouteParsingAndCodableRoundTrip() throws {
        XCTAssertEqual(LiveActivityRoute.parse(URL(string: "seimei://chat")!), .chat)
        XCTAssertEqual(LiveActivityRoute.parse(URL(string: "SEIMEI://AGENTS")!), .agents)
        XCTAssertNil(LiveActivityRoute.parse(URL(string: "https://example.com/chat")!))
        XCTAssertNil(LiveActivityRoute.parse(URL(string: "seimei://unknown")!))

        let snap = LiveActivitySnapshot(
            title: "meimei",
            detail: "Running tests",
            runningCount: 2,
            needsApproval: false,
            approvalCount: 0,
            startedAt: baseNow,
            phase: .running,
            route: .chat,
            items: [
                LiveActivityTaskItem(id: "chat:main", name: "meimei", detail: "Running: swift test", phase: .running),
                LiveActivityTaskItem(id: "worker:w1", name: "builder", detail: "Compiling", phase: .running),
            ],
            extraCount: 1
        )
        let encoded = try JSONEncoder().encode(snap)
        let decoded = try JSONDecoder().decode(LiveActivitySnapshot.self, from: encoded)
        XCTAssertEqual(decoded, snap)
    }

    func testBackwardsCompatibleDecodingDefaultsItemsAndExtraCount() throws {
        let legacyJSON = """
        {
            "title": "meimei",
            "detail": "Working",
            "runningCount": 1,
            "needsApproval": false,
            "startedAt": 1700000500,
            "phase": "running",
            "route": "seimei://chat"
        }
        """.data(using: .utf8)!
        let decoded = try JSONDecoder().decode(LiveActivitySnapshot.self, from: legacyJSON)
        XCTAssertEqual(decoded.title, "meimei")
        XCTAssertEqual(decoded.approvalCount, 0)
        XCTAssertTrue(decoded.items.isEmpty)
        XCTAssertEqual(decoded.extraCount, 0)
    }

    func testTwoTasksProduceTwoStructuredItemsWithZeroExtraCount() throws {
        let worker = makeWorker(id: "w1", name: "builder", state: "running", doing: "Running swift test", updated: 200)
        let input = LiveActivityInput(
            brand: "meimei",
            dispatcherBusy: true,
            turnDoing: "Running a command",
            workers: [worker],
            chatToolDetail: "Reading LiveActivity.swift"
        )
        let snap = try XCTUnwrap(LiveActivitySnapshot.derive(from: input, previous: nil, now: baseNow))
        XCTAssertEqual(snap.phase, .running)
        XCTAssertEqual(snap.runningCount, 2)
        XCTAssertEqual(snap.extraCount, 0)
        XCTAssertEqual(snap.items, [
            LiveActivityTaskItem(id: "chat:main", name: "meimei", detail: "Reading LiveActivity.swift", phase: .running),
            LiveActivityTaskItem(id: "worker:w1", name: "builder", detail: "Running swift test", phase: .running),
        ])
    }

    func testFiveActiveTasksCapItemsAtThreeAndReportExtraCount() throws {
        let w1 = makeWorker(id: "w1", name: "alpha", state: "running", doing: "Building", updated: 400)
        let w2 = makeWorker(id: "w2", name: "beta", state: "running", doing: "Testing", updated: 300)
        let s1 = makeSession(pid: 101, name: "Fix island", status: "busy", project: "seimei", kind: "t3code", model: "claude-sonnet-4", updated: 250)
        let t1 = makeThread(id: "t1", name: "Docs cleanup", doing: "Editing README.md", updated: 200)
        let input = LiveActivityInput(
            brand: "meimei",
            dispatcherBusy: true,
            turnDoing: "Planning",
            workers: [w1, w2],
            sessions: [s1],
            threads: [t1]
        )
        let snap = try XCTUnwrap(LiveActivitySnapshot.derive(from: input, previous: nil, now: baseNow))
        XCTAssertEqual(snap.runningCount, 5)
        XCTAssertEqual(snap.items.count, LiveActivitySnapshot.maxItems)
        XCTAssertEqual(snap.extraCount, 2)
        XCTAssertEqual(snap.totalItemCount, 5)
        XCTAssertEqual(snap.items.map(\.name), ["meimei", "alpha", "beta"])
    }

    func testApprovalWaitingItemsSortAheadOfRunningTasks() throws {
        let runningWorker = makeWorker(id: "w1", name: "builder", state: "running", doing: "Compiling", updated: 500)
        let askingWorker = makeWorker(id: "w2", name: "reviewer", state: "asking", question: "Approve PR?", updated: 400)
        let askingSession = makeSession(pid: 88, name: "Deploy thread", status: "waiting", ask: "Run migration?", updated: 300)
        let card = PendingApprovalInfo(aid: "a1", title: "meimei wants to push", detail: "git push")
        let input = LiveActivityInput(
            brand: "meimei",
            dispatcherBusy: true,
            turnDoing: "Waiting",
            workers: [runningWorker, askingWorker],
            sessions: [askingSession],
            pendingApprovals: [card],
            pendingApprovalCount: 1
        )
        let snap = try XCTUnwrap(LiveActivitySnapshot.derive(from: input, previous: nil, now: baseNow))
        XCTAssertEqual(snap.phase, .waiting)
        XCTAssertTrue(snap.needsApproval)
        XCTAssertEqual(snap.approvalCount, 3)
        XCTAssertEqual(snap.items.count, 3)
        XCTAssertEqual(snap.extraCount, 2)
        XCTAssertEqual(snap.items[0].phase, .waiting)
        XCTAssertEqual(snap.items[0].name, "meimei wants to push")
        XCTAssertEqual(snap.items[1].phase, .waiting)
        XCTAssertEqual(snap.items[1].name, "reviewer")
        XCTAssertEqual(snap.items[1].detail, "Approve PR?")
        XCTAssertEqual(snap.items[2].phase, .waiting)
        XCTAssertEqual(snap.items[2].name, "Deploy thread")
        XCTAssertEqual(snap.items[2].detail, "Run migration?")
    }

    func testSpecificToolDetailExtractionOverridesGenericTurnDoing() throws {
        let log = ChatLog(lane: "c")
        log.add(["id": 1, "type": "user", "text": "Fix the island"])
        log.add([
            "id": 2, "type": "tool", "tool_id": "t1", "name": "Read",
            "summary": "/repo/ios/SeimeiKit/Sources/SeimeiKit/LiveActivity.swift",
        ])
        log.add(["id": 3, "type": "tool_result", "tool_id": "t1", "text": "ok"])
        log.add([
            "id": 4, "type": "tool", "tool_id": "t2", "name": "Bash",
            "summary": "swift test --package-path ios/SeimeiKit",
        ])

        let extracted = LiveActivityInput.extractChatDetail(from: log.items)
        XCTAssertEqual(extracted, "Running: swift test --package-path ios/SeimeiKit")

        let input = LiveActivityInput(
            brand: "meimei",
            dispatcherBusy: true,
            turnDoing: "Running a command",
            chatToolDetail: extracted
        )
        let snap = try XCTUnwrap(LiveActivitySnapshot.derive(from: input, previous: nil, now: baseNow))
        XCTAssertEqual(snap.title, "meimei")
        XCTAssertEqual(snap.detail, "Running: swift test --package-path ios/SeimeiKit")
        XCTAssertEqual(snap.items.first?.detail, "Running: swift test --package-path ios/SeimeiKit")
    }

    func testToolDetailFormattingHandlesFilesSearchWebAndIgnoresRawJSON() {
        XCTAssertEqual(
            liveToolDetail(name: "Read", summary: "/opt/work/ios/SeimeiWidgets/SeimeiLiveActivity.swift"),
            "Reading SeimeiLiveActivity.swift"
        )
        XCTAssertEqual(
            liveToolDetail(name: "Edit", summary: "/opt/work/ios/Seimei/Model.swift"),
            "Editing Model.swift"
        )
        XCTAssertEqual(
            liveToolDetail(name: "Grep", summary: "ExpandedTrailingView"),
            "Searching ExpandedTrailingView"
        )
        XCTAssertEqual(
            liveToolDetail(name: "WebFetch", summary: "https://www.apple.com/ios"),
            "Opening apple.com/ios"
        )
        XCTAssertEqual(
            liveToolDetail(name: "Bash", summary: "{\"raw\":true}"),
            "Running a command"
        )
        XCTAssertEqual(
            liveToolDetail(name: "Bash", summary: "", command: "git status"),
            "Running: git status"
        )
    }

    func testExtractChatDetailIgnoresPreviousTurnAndDetectsThinking() {
        let finishedLog = ChatLog(lane: "c")
        finishedLog.add(["id": 1, "type": "tool", "tool_id": "t1", "name": "Read", "summary": "/a/Old.swift"])
        finishedLog.add(["id": 2, "type": "assistant", "text": "Done"])
        XCTAssertEqual(LiveActivityInput.extractChatDetail(from: finishedLog.items), "")

        let thinkingLog = ChatLog(lane: "c")
        thinkingLog.add(["id": 1, "type": "user", "text": "Plan it"])
        thinkingLog.add(["id": 2, "type": "reasoning", "text": "Checking layout constraints"])
        XCTAssertEqual(LiveActivityInput.extractChatDetail(from: thinkingLog.items), "Thinking")
    }

    func testSessionDetailUsesLiveDoingAndProjectWithModel() throws {
        let withDoing = makeSession(
            pid: 501,
            name: "Refactor",
            status: "busy",
            project: "seimei",
            doing: ["tool": "Bash", "what": "cargo test"]
        )
        let snap1 = try XCTUnwrap(LiveActivitySnapshot.derive(
            from: LiveActivityInput(sessions: [withDoing]),
            previous: nil,
            now: baseNow
        ))
        XCTAssertEqual(snap1.detail, "Running: cargo test")
        XCTAssertEqual(snap1.items.first?.detail, "Running: cargo test")

        let withModel = makeSession(
            pid: 502,
            name: "Fix island",
            status: "busy",
            project: "seimei",
            kind: "t3code",
            model: "claude-sonnet-4-6"
        )
        let snap2 = try XCTUnwrap(LiveActivitySnapshot.derive(
            from: LiveActivityInput(sessions: [withModel]),
            previous: nil,
            now: baseNow
        ))
        XCTAssertEqual(snap2.detail, "seimei \u{00B7} sonnet-4-6")
    }

    func testFromHistoryJSONExtractsActiveChatToolDetail() throws {
        let json: [String: Any] = [
            "name": "meimei",
            "state": [
                "busy": true,
                "turn_doing": "Reading a file",
                "turn_started": 1_700_000_450.0,
            ],
            "events": [
                ["id": 1, "type": "user", "text": "Check LiveActivity"],
                ["id": 2, "type": "tool", "tool_id": "t1", "name": "Read", "summary": "/repo/ios/LiveActivity.swift"],
            ],
        ]
        let input = LiveActivityInput.fromHistoryJSON(json)
        let snap = try XCTUnwrap(LiveActivitySnapshot.derive(from: input, previous: nil, now: baseNow))
        XCTAssertEqual(snap.detail, "Reading LiveActivity.swift")
        XCTAssertEqual(snap.items.first?.detail, "Reading LiveActivity.swift")
    }

    func testEncodedPayloadStaysWellUnderActivityKit4KBLimit() throws {
        let longText = String(repeating: "very-long-description-", count: 20)
        let workers = (1...6).map { i in
            makeWorker(id: "worker-long-id-\(i)-\(longText)", name: "worker-\(i)-\(longText)", state: "running", doing: longText, updated: Double(i))
        }
        let input = LiveActivityInput(
            brand: "meimei",
            dispatcherBusy: true,
            turnDoing: longText,
            workers: workers,
            chatToolDetail: longText
        )
        let snap = try XCTUnwrap(LiveActivitySnapshot.derive(from: input, previous: nil, now: baseNow))
        let data = try JSONEncoder().encode(snap)
        XCTAssertEqual(snap.items.count, LiveActivitySnapshot.maxItems)
        XCTAssertEqual(snap.extraCount, 4)
        XCTAssertLessThan(data.count, 2048)
    }
}
