import Foundation
import XCTest

@testable import SeimeiKit

final class ChatTests: XCTestCase {
    func testChatLogReducesMessagesAndApprovals() {
        let log = ChatLog(lane: "c")
        log.add(["id": 1, "type": "user", "text": "hello", "t": 1_700_000_000.0])
        log.add(["id": 2, "type": "assistant", "text": "hi there", "re": 1, "t": 1_700_000_005.0])
        log.add([
            "id": 3, "type": "approval", "aid": "a1", "who": "seimei",
            "action": "run", "target": "run a command", "detail": "ls -la", "t": 1_700_000_010.0,
        ])
        XCTAssertEqual(log.waitingApprovals, 1)
        log.add(["id": 4, "type": "approval_done", "aid": "a1", "outcome": "approved", "t": 1_700_000_012.0])
        XCTAssertEqual(log.waitingApprovals, 0)
        // Day divider + user + assistant + approval card
        XCTAssertEqual(log.items.count, 4)
        if case .approval(_, let aid, _, _, _, _, _, let outcome, _, _, _, _, _, _, _, _) = log.items[3] {
            XCTAssertEqual(aid, "a1")
            XCTAssertEqual(outcome, "approved")
        } else {
            XCTFail("Expected settled approval card")
        }
    }

    func testSecretCardMetadata() {
        let log = ChatLog(lane: "c")
        log.add([
            "id": 10, "type": "approval", "aid": "s1", "who": "seimei",
            "action": "secret", "target": "ask you for a secret",
            "secret": ["name": "ha_token", "label": "Home Assistant token", "reason": "for the plugin", "multiline": false, "replaces": false],
        ])
        guard case .approval(_, _, _, _, _, _, _, _, _, _, _, _, let secret, _, _, _) = log.items.first else {
            return XCTFail("Expected secret card")
        }
        XCTAssertEqual(secret?.name, "ha_token")
        XCTAssertEqual(secret?.label, "Home Assistant token")
        XCTAssertEqual(secret?.multiline, false)
    }

    func testMarkdownParserBlocksAndCharts() {
        let md = """
        # Summary

        Here is a chart:

        ```chart
        {"type":"bar","title":"Builds","x":["Mon","Tue"],"series":[{"name":"Pass","data":[3,5]}]}
        ```

        $$\\alpha + \\beta = \\gamma$$
        """
        let blocks = MarkdownParser.parse(md)
        XCTAssertEqual(blocks.count, 4)
        XCTAssertEqual(blocks[0], .heading(level: 1, text: "Summary"))
        XCTAssertEqual(blocks[1], .paragraph(text: "Here is a chart:"))
        if case .chart(let spec) = blocks[2] {
            XCTAssertEqual(spec.kind, "bar")
            XCTAssertEqual(spec.title, "Builds")
            XCTAssertEqual(spec.x, ["Mon", "Tue"])
            XCTAssertEqual(spec.series.first?.values, [3, 5])
        } else {
            XCTFail("Expected parsed chart block")
        }
        XCTAssertEqual(blocks[3], .math(text: "\u{03B1} + \u{03B2} = \u{03B3}"))
    }

    func testThreadInfoParsesServerStateUnreadCountAndDoing() {
        let running = ThreadInfo(json: [
            "id": "th1",
            "name": "Debug build",
            "state": "running",
            "unread": 2,
            "model": "sonnet",
            "last": "Checking logs",
            "doing": ["name": "Read", "summary": "Reading Package.swift"],
            "archived": false,
        ])
        XCTAssertEqual(running?.id, "th1")
        XCTAssertEqual(running?.state, "running")
        XCTAssertEqual(running?.busy, true)
        XCTAssertEqual(running?.unreadCount, 2)
        XCTAssertEqual(running?.unread, true)
        XCTAssertEqual(running?.last, "Checking logs")
        XCTAssertEqual(running?.doing, "Reading Package.swift")

        let idle = ThreadInfo(json: [
            "id": "th2",
            "name": "Idle thread",
            "state": "idle",
            "unread": 0,
            "project": "seimei",
            "pinned": true,
            "pending_cards": 1,
            "worker_budget": 6,
            "spawned_by": "main",
            "goal": "Ship v2",
            "instructions": "Be concise",
        ])
        XCTAssertEqual(idle?.busy, false)
        XCTAssertEqual(idle?.unreadCount, 0)
        XCTAssertEqual(idle?.unread, false)
        XCTAssertEqual(idle?.project, "seimei")
        XCTAssertEqual(idle?.pinned, true)
        XCTAssertEqual(idle?.pendingCards, 1)
        XCTAssertEqual(idle?.workerBudget, 6)
        XCTAssertEqual(idle?.spawnedBy, "main")
        XCTAssertEqual(idle?.goal, "Ship v2")
        XCTAssertEqual(idle?.instructions, "Be concise")
    }

    func testTaskBoardFiltersByProjectCaseInsensitively() {
        let board = TaskBoard(json: [
            "projects": [["name": "Seimei", "paused": false], ["name": "Homelab", "paused": false]],
            "tasks": [
                ["id": "#1", "title": "Fix SSE", "project": "Seimei", "owner": "w1", "state": "running", "pos": 1],
                ["id": "#2", "title": "Update DNS", "project": "Homelab", "owner": "you", "state": "open", "pos": 1],
            ],
            "archived": 3,
        ])
        let filtered = board.filtered(project: "seimei")
        XCTAssertEqual(filtered.tasks.count, 1)
        XCTAssertEqual(filtered.tasks[0].id, "#1")
        XCTAssertEqual(filtered.projects.map(\.name), ["Seimei"])
        XCTAssertEqual(filtered.archived, 0)
    }

    func testSearchHitParsesServerPartsSchema() {
        let hit = SearchHit(json: [
            "in": "chat",
            "log": "",
            "name": "meimei",
            "id": 42,
            "t": 1_700_000_100.0,
            "type": "assistant",
            "lane": "c",
            "parts": ["p95 ", "latency", " peaked at 412 ms"],
            "who": "",
        ])
        XCTAssertEqual(hit?.place, "chat")
        XCTAssertEqual(hit?.eventId, 42)
        XCTAssertEqual(hit?.lane, "c")
        XCTAssertEqual(hit?.parts, ["p95 ", "latency", " peaked at 412 ms"])
        XCTAssertEqual(hit?.isUser, false)
        XCTAssertEqual(hit?.text, "p95 latency peaked at 412 ms")
    }

    func testWatchRuleParsesGroupsAndWebhook() {
        let hook = WatchRule(json: [
            "id": "w-hook",
            "group": "hook",
            "title": "CI deploy webhook",
            "sub": "GitHub Actions",
            "running": false,
            "hook": ["path": "/hooks/ci", "secret": "s3cr3t", "auth": "hmac"],
        ])
        XCTAssertEqual(hook?.id, "w-hook")
        XCTAssertEqual(hook?.group, "hook")
        XCTAssertEqual(hook?.title, "CI deploy webhook")
        XCTAssertEqual(hook?.hookPath, "/hooks/ci")
        XCTAssertEqual(hook?.hookSecret, "s3cr3t")
        XCTAssertEqual(hook?.hookAuth, "hmac")

        let timer = WatchRule(json: [
            "id": "w-time",
            "group": "time",
            "title": "Check bench",
            "sub": "Reminder",
            "at": 1_700_000_500.0,
            "every": "",
            "running": true,
        ])
        XCTAssertEqual(timer?.group, "time")
        XCTAssertEqual(timer?.running, true)
        XCTAssertEqual(timer?.at, 1_700_000_500.0)
    }

    func testSecretEntryAuditAndGalleryModels() {
        let secret = SecretEntry(json: [
            "name": "ha_token",
            "label": "Home Assistant",
            "by": "meimei",
            "t": 1_700_000_000.0,
        ])
        XCTAssertEqual(secret?.name, "ha_token")
        XCTAssertEqual(secret?.by, "meimei")
        XCTAssertEqual(secret?.when, 1_700_000_000.0)

        let audit = AuditEntry(json: [
            "t": 1_700_000_050.0,
            "who": "app-tester",
            "tool": "Bash",
            "input": "{\"command\":\"cargo test\"}",
            "failed": false,
        ], index: 0)
        XCTAssertEqual(audit?.who, "app-tester")
        XCTAssertEqual(audit?.tool, "Bash")
        XCTAssertEqual(audit?.what, "cargo test")
        XCTAssertEqual(audit?.failed, false)

        let img = GalleryItem(json: ["type": "image", "file": "photo.jpg", "t": 1_700_000_000.0])
        XCTAssertEqual(img?.isImage, true)
        let doc = GalleryItem(json: ["type": "file", "file": "r1", "name": "report.md", "bytes": 4100, "kind": "text", "from": "app-tester", "t": 1_700_000_010.0])
        XCTAssertEqual(doc?.isImage, false)
        XCTAssertEqual(doc?.bytes, 4100)
        XCTAssertEqual(doc?.from, "app-tester")
    }

    func testTaskBoardAndSessionParsing() {
        let board = TaskBoard(json: [
            "projects": [["name": "dev", "paused": false]],
            "tasks": [
                [
                    "id": "t1",
                    "project": "dev",
                    "title": "Ship parity",
                    "state": "running",
                    "pos": 1,
                    "steps": [
                        ["title": "Audit", "done": true],
                        ["title": "Verify", "done": false],
                    ],
                ],
                [
                    "id": "t2",
                    "project": "dev",
                    "title": "Answer wallpaper",
                    "state": "asks",
                    "pos": 0,
                    "worker": "w1",
                ],
            ],
            "archived": 2,
        ])
        let now = board.now()
        XCTAssertEqual(now.asks.count, 1)
        XCTAssertEqual(now.running.count, 1)
        XCTAssertEqual(board.projects.count, 1)
        XCTAssertEqual(board.projects[0].live.count, 2)
        XCTAssertEqual(board.archived, 2)

        let session = SessionInfo(json: [
            "pid": 42001,
            "name": "kv-gate",
            "status": "waiting",
            "project": "yah",
            "tokens": 150_000,
            "context_cap": "400k",
            "waitingFor": "AskUserQuestion",
            "question": true,
        ])
        XCTAssertEqual(session?.uiState, "ask")
        XCTAssertEqual(parseContextCap("400k"), 400_000)
        XCTAssertEqual(parseContextCap("1m"), 1_000_000)
    }

    func testMirroredT3CodeTaskParsing() {
        let old = Date().timeIntervalSince1970 - 5 * 86400
        let board = TaskBoard(json: [
            "projects": [["name": "seimei", "paused": false]],
            "tasks": [
                [
                    "id": "t3:11223344",
                    "project": "seimei",
                    "title": "Sync active threads",
                    "owner": "t3code (model-a)",
                    "state": "paused",
                    "pos": 1,
                    "source": "t3code",
                    "branch": "feat/t3code-tasks-sync",
                    "session_pid": 17_179_869_200,
                    "since": old,
                    "updated": old,
                ],
                [
                    "id": "t3:55667788",
                    "project": "seimei",
                    "title": "Bare owner thread",
                    "owner": "t3code",
                    "state": "review",
                    "pos": 2,
                    "source": "t3code",
                ],
            ],
            "archived": 0,
        ])
        XCTAssertEqual(board.tasks.count, 2)
        let first = board.tasks[0]
        XCTAssertTrue(first.isT3Code)
        XCTAssertNil(first.worker)
        XCTAssertEqual(first.branch, "feat/t3code-tasks-sync")
        XCTAssertEqual(first.sessionPid, 17_179_869_200)
        XCTAssertEqual(first.displayOwner, "model-a")
        XCTAssertEqual(first.stale, 0)

        let second = board.tasks[1]
        XCTAssertTrue(second.isT3Code)
        XCTAssertEqual(second.displayOwner, "")
        XCTAssertNil(second.sessionPid)
        XCTAssertEqual(board.now().review.count, 1)
    }

    func testActivitySummaryAndAllChartSpecs() {
        let log = ChatLog(lane: "c")
        log.add(["id": 1, "type": "tool", "tool_id": "t1", "name": "Read", "summary": "a.swift"])
        log.add(["id": 2, "type": "tool_result", "tool_id": "t1", "error": false, "text": "ok"])
        log.add(["id": 3, "type": "tool", "tool_id": "t2", "name": "Bash", "summary": "swift test"])
        log.add(["id": 4, "type": "tool_result", "tool_id": "t2", "error": false, "text": "ok"])
        if case .activity(_, let steps) = log.items.first {
            XCTAssertEqual(activitySummary(steps: steps), "Read a file, ran a command")
        } else {
            XCTFail("Expected activity item")
        }

        let meter = ChartSpec.parse(#"{"type":"meter","unit":"GiB","rows":[{"label":"/","value":431,"max":476,"warn":420}]}"#)
        XCTAssertEqual(meter?.kind, "meter")
        XCTAssertEqual(meter?.meters.first?.over, true)

        let scatter = ChartSpec.parse(#"{"type":"scatter","series":[{"name":"Runs","points":[{"x":1,"y":2,"label":"a"}]}]}"#)
        XCTAssertEqual(scatter?.scatter.first?.points.count, 1)

        let range = ChartSpec.parse(#"{"type":"range","rows":[{"label":"p50","low":10,"high":30,"mark":18}]}"#)
        XCTAssertEqual(range?.ranges.first?.mark, 18)

        let matrix = ChartSpec.parse(#"{"type":"matrix","rows":["m1"],"columns":[{"name":"ms","better":"low"}],"values":[[12.5]]}"#)
        XCTAssertEqual(matrix?.matrix?.columns.first?.lowerIsBetter, true)

        let compare = ChartSpec.parse(#"{"type":"compare","columns":["A","B"],"rows":[{"label":"Noise","values":["-110dB","-115dB"],"best":1}]}"#)
        XCTAssertEqual(compare?.compare?.rows.first?.best, 1)

        let cal = ChartSpec.parse(#"{"type":"calendar","days":[{"date":"2026-12-01","value":4}]}"#)
        XCTAssertEqual(cal?.calendar.count, 1)

        let tl = ChartSpec.parse(#"{"type":"timeline","events":[{"date":"10:00","label":"Deploy","lane":"prod"}]}"#)
        XCTAssertEqual(tl?.timeline.first?.lane, "prod")

        let tree = ChartSpec.parse(#"{"type":"treemap","items":[{"label":"models","value":40},{"label":"logs","value":10}]}"#)
        XCTAssertEqual(tree?.treemap.count, 2)

        let badBar = ChartSpec.parse(#"{"type":"bar","x":["Mon","Tue"],"series":[{"name":"Runs","data":[1]}]}"#)
        XCTAssertNotNil(badBar?.error)

        let mathBlocks = MarkdownParser.parse("```math\n\\sum x_i \\leq \\infty\n```")
        XCTAssertEqual(mathBlocks, [.math(text: "\u{2211} x_i \u{2264} \u{221E}")])
    }

    func testChatLogOfferAndTrajectoryFoldIsolation() {
        let asks = AsksTracker()
        let chat = ChatLog(lane: "c", asks: asks)
        let traj = ChatLog(lane: "t", asks: asks)

        let asking: [String: Any] = ["id": 1, "type": "worker", "worker": "w1", "name": "grade", "event": "asking", "text": "q1 or q2?"]
        chat.add(asking)
        XCTAssertEqual(chat.items.count, 1)

        let done: [String: Any] = ["id": 2, "type": "worker", "worker": "w1", "name": "grade", "event": "done", "text": "picked q2", "lane": "t"]
        traj.add(done)
        chat.fold(done)
        // Trajectory holds the done card; chat settles the asking card and adds a compact fold link.
        XCTAssertEqual(traj.items.count, 1)
        XCTAssertEqual(chat.items.count, 2)
        if case .fold(_, let foldText, _) = chat.items[1] {
            XCTAssertTrue(foldText.contains("grade"))
        } else {
            XCTFail("Expected fold pill in chat for trajectory done event")
        }

        chat.add(["id": 3, "type": "assistant", "text": "Try the dawn pro."])
        chat.add(["id": 4, "type": "offer", "re": 3])
        if let last = chat.items.last,
           case .msg(_, _, _, _, _, _, _, _, _, _, _, let offer, _, _, _) = last {
            XCTAssertTrue(offer)
        } else {
            XCTFail("Expected offer flag attached to assistant reply")
        }
    }

    func testTurnDoneCompactsMultiStepTurnAndPreservesInterleavedQuickAnswer() {
        let log = ChatLog(lane: "c", compactTurns: true)
        log.add(["id": 10, "type": "user", "text": "check 3 sites", "t": 100.0])
        log.add(["id": 11, "type": "update", "text": "Checking site 1", "turn_id": 10, "t": 101.0])
        log.add(["id": 12, "type": "tool", "tool_id": "t1", "name": "Bash", "summary": "curl site1", "turn_id": 10, "t": 102.0])
        log.add(["id": 13, "type": "tool_result", "tool_id": "t1", "text": "ok 1", "error": false, "turn_id": 10, "t": 103.0])
        log.add(["id": 14, "type": "assistant", "text": "Site 1 done, checking site 2...", "re": 10, "turn_id": 10, "t": 104.0])

        // Interleaved concurrent quick Q&A while turn 10 is still running.
        log.add(["id": 15, "type": "user", "text": "what time is my flight?", "parallel": true, "t": 105.0])
        log.add(["id": 16, "type": "tool", "tool_id": "q1", "name": "Read", "summary": "notes.md", "turn_id": 15, "quick": true, "t": 106.0])
        log.add(["id": 17, "type": "tool_result", "tool_id": "q1", "text": "18:30", "error": false, "turn_id": 15, "quick": true, "t": 106.5])
        log.add(["id": 18, "type": "assistant", "text": "Your flight is at 18:30.", "re": 15, "re_pin": true, "turn_id": 15, "quick": true, "t": 107.0])
        log.add(["id": 19, "type": "turn_done", "turn_id": 15, "final_id": 18, "steps": 1, "tools": 1, "interim": 0, "thoughts": 0, "duration": 2.0, "t": 107.0])

        // Main turn 10 shows an image (must stay visible) and finishes.
        log.add(["id": 20, "type": "image", "file": "shot.png", "caption": "result", "turn_id": 10, "t": 108.0])
        log.add(["id": 21, "type": "tool", "tool_id": "t2", "name": "Bash", "summary": "curl site2", "turn_id": 10, "t": 109.0])
        log.add(["id": 22, "type": "tool_result", "tool_id": "t2", "text": "timeout", "error": true, "turn_id": 10, "t": 110.0])
        log.add(["id": 23, "type": "assistant", "text": "All sites summarized.", "re": 10, "turn_id": 10, "t": 112.0])
        log.add(["id": 24, "type": "turn_done", "turn_id": 10, "final_id": 23, "steps": 3, "tools": 2, "interim": 1, "thoughts": 1, "duration": 102.0, "t": 112.0])

        // Visible rows: day, user 10, user 15, assistant 18 (with trace), image 20, assistant 23 (with trace).
        let nonDay = log.items.filter { if case .day = $0 { return false }; return true }
        XCTAssertEqual(nonDay.map(\.id), ["e10", "e15", "e18", "e20", "e23"])

        if case .msg(_, "user", _, _, _, _, _, _, _, _, _, _, _, _, let qUserTag) = nonDay[1] {
            XCTAssertEqual(qUserTag, .alongside)
        } else {
            XCTFail("Expected alongside tag on parallel user message")
        }

        // Quick reply adjacent to its Alongside question drops the redundant quote anchor while keeping the Alongside tag.
        if case .msg(_, "assistant", let qText, _, _, _, let qAnc, _, _, _, _, _, _, let qTrace, let qTag) = nonDay[2] {
            XCTAssertEqual(qText, "Your flight is at 18:30.")
            XCTAssertEqual(qTag, .alongside)
            XCTAssertNil(qAnc)
            XCTAssertEqual(qTrace?.steps, 1)
            XCTAssertEqual(qTrace?.items.count, 1)
        } else {
            XCTFail("Expected compacted quick reply at index 2")
        }

        if case .msg(_, "assistant", let finalText, _, _, _, let finalAnc, _, _, _, _, _, _, let trace, let finalTag) = nonDay[4] {
            XCTAssertEqual(finalText, "All sites summarized.")
            XCTAssertNotNil(finalAnc)
            XCTAssertNil(finalTag)
            XCTAssertEqual(trace?.steps, 3)
            XCTAssertEqual(trace?.thoughts, 1)
            XCTAssertEqual(trace?.failed, 1)
            XCTAssertEqual(trace?.duration, 102.0)
            XCTAssertEqual(trace?.items.count, 4) // thought, tool 1, interim 14, tool 2
            XCTAssertEqual(turnTraceSummary(trace!), "3 steps \u{00B7} 1m 42s \u{00B7} 1 failed")
        } else {
            XCTFail("Expected compacted final reply at index 4")
        }
    }

    func testHandoffUpgradesUserTagMergesPreSteerAndKeepsWatchTriggersClean() {
        let log = ChatLog(lane: "c", compactTurns: true)

        // 1. Mid-turn steer with merged_turn_ids collapses pre-steer tool chips cleanly.
        log.add(["id": 1, "type": "user", "text": "big task", "t": 100.0])
        log.add(["id": 2, "type": "tool", "tool_id": "a1", "name": "Bash", "summary": "step 1", "turn_id": 1, "t": 101.0])
        log.add(["id": 3, "type": "tool_result", "tool_id": "a1", "text": "ok", "error": false, "turn_id": 1, "t": 102.0])
        log.add(["id": 4, "type": "user", "text": "actually do B", "t": 103.0])
        log.add(["id": 5, "type": "assistant", "text": "Done B.", "re": 4, "turn_id": 4, "t": 105.0])
        log.add(["id": 6, "type": "turn_done", "turn_id": 4, "merged_turn_ids": [1], "final_id": 5, "steps": 1, "tools": 1, "duration": 5.0, "t": 105.0])

        // 2. Quick handoff upgrades Alongside user bubble to Queued, shows handoff note, and clears it once answered.
        log.add(["id": 10, "type": "user", "text": "start a thread", "parallel": true, "t": 110.0])
        log.add(["id": 11, "type": "system", "level": "handoff", "handoff": true, "re": 10, "turn_id": 10, "text": "Queued for after current task: start a thread", "t": 111.0])
        let whileQueued = log.items.filter { if case .day = $0 { return false }; return true }
        XCTAssertTrue(whileQueued.contains { $0.id == "e11" })
        if let u10 = whileQueued.first(where: { $0.id == "e10" }),
           case .msg(_, "user", _, _, _, _, _, _, _, _, _, _, _, _, let tag) = u10 {
            XCTAssertEqual(tag, .queued)
        } else {
            XCTFail("Expected user 10 upgraded to .queued")
        }
        log.add(["id": 12, "type": "assistant", "text": "Thread started.", "re": 10, "turn_id": 10, "t": 115.0])
        XCTAssertFalse(log.items.contains { $0.id == "e11" }, "Handoff waiting note should clear once answered")

        // 3. Promoted watch turn interleaved with Alongside Q&A emits trigger once and relocates it above final reply.
        log.add(["id": 20, "type": "tool", "tool_id": "w1", "name": "Bash", "summary": "check ci", "from": 20, "why": "watch w1 fired", "turn_id": 20, "t": 120.0])
        log.add(["id": 21, "type": "tool_result", "tool_id": "w1", "text": "ok", "error": false, "from": 20, "turn_id": 20, "t": 121.0])
        log.add(["id": 22, "type": "user", "text": "quick q", "parallel": true, "t": 122.0])
        log.add(["id": 23, "type": "assistant", "text": "quick a", "re": 22, "re_pin": true, "quick": true, "turn_id": 22, "t": 123.0])
        log.add(["id": 24, "type": "assistant", "text": "CI green.", "from": 20, "why": "watch w1 fired", "turn_id": 20, "t": 124.0])
        log.add(["id": 25, "type": "turn_done", "turn_id": 20, "final_id": 24, "steps": 1, "tools": 1, "duration": 4.0, "t": 124.0])

        let nonDay = log.items.filter { if case .day = $0 { return false }; return true }
        let ids = nonDay.map(\.id)
        XCTAssertEqual(ids, ["e1", "e4", "e5", "e10", "e12", "e22", "e23", "frome20", "e24"])
    }

    func testAutoSteerUpgradesAlongsideBubbleAndRecurringWatchEditsInPlace() {
        let log = ChatLog(lane: "c", compactTurns: true)

        // 1. Auto-steer handoff upgrades Alongside user bubble to .steered and clears transient note on main reply.
        log.add(["id": 1, "type": "user", "text": "deploy server", "t": 1_700_000_000.0])
        log.add(["id": 2, "type": "tool", "tool_id": "t1", "name": "Bash", "summary": "deploy.sh", "turn_id": 1, "t": 1_700_000_002.0])
        log.add(["id": 3, "type": "tool_result", "tool_id": "t1", "text": "ok", "error": false, "turn_id": 1, "t": 1_700_000_003.0])
        log.add(["id": 4, "type": "user", "text": "also reset stuck rows", "parallel": true, "t": 1_700_000_004.0])
        log.add([
            "id": 5, "type": "system", "level": "handoff", "handoff": true, "handoff_action": "steer",
            "re": 4, "turn_id": 4, "text": "Steered running task: reset stuck rows", "t": 1_700_000_005.0,
        ])
        if let u4 = log.items.first(where: { $0.id == "e4" }),
           case .msg(_, "user", _, _, _, _, _, _, _, _, _, _, _, _, let tag) = u4 {
            XCTAssertEqual(tag, .steered)
        } else {
            XCTFail("Expected user 4 upgraded to .steered")
        }
        XCTAssertTrue(log.items.contains { $0.id == "e5" })
        log.add(["id": 6, "type": "assistant", "text": "Deployed and reset stuck rows.", "re": 4, "turn_id": 4, "t": 1_700_000_010.0])
        log.add(["id": 7, "type": "turn_done", "turn_id": 4, "merged_turn_ids": [1], "final_id": 6, "steps": 1, "tools": 1, "duration": 10.0, "t": 1_700_000_010.0])
        XCTAssertFalse(log.items.contains { $0.id == "e5" }, "Steer handoff note should clear when main replies")

        // 2. Recurring watch w1f3a0 firing #1: creates one trigger + assistant bubble with trace.
        log.add(["id": 20, "type": "tool", "tool_id": "wt1", "name": "Bash", "summary": "check ipa #1", "from": 20, "why": "watch w1f3a0 fired", "turn_id": 20, "watch_id": "w1f3a0", "t": 1_700_000_100.0])
        log.add(["id": 21, "type": "tool_result", "tool_id": "wt1", "text": "running", "error": false, "from": 20, "turn_id": 20, "watch_id": "w1f3a0", "t": 1_700_000_101.0])
        log.add(["id": 22, "type": "assistant", "text": "ios-ipa build still running (step 2/6).", "from": 20, "why": "watch w1f3a0 fired", "turn_id": 20, "watch_id": "w1f3a0", "t": 1_700_000_102.0])
        log.add(["id": 23, "type": "turn_done", "turn_id": 20, "final_id": 22, "watch_id": "w1f3a0", "steps": 1, "tools": 1, "duration": 2.0, "t": 1_700_000_102.0])

        // Interleaved user chat between firings stays in place.
        log.add(["id": 24, "type": "user", "text": "thanks", "t": 1_700_000_200.0])
        log.add(["id": 25, "type": "assistant", "text": "Anytime.", "re": 24, "t": 1_700_000_202.0])

        // Recurring watch w1f3a0 firing #2: edits e22 in place, updates trace and header, removes duplicates.
        log.add(["id": 30, "type": "tool", "tool_id": "wt2", "name": "Bash", "summary": "check ipa #2", "from": 30, "why": "watch w1f3a0 fired", "turn_id": 30, "watch_id": "w1f3a0", "t": 1_700_000_460.0])
        log.add(["id": 31, "type": "tool_result", "tool_id": "wt2", "text": "ok", "error": false, "from": 30, "turn_id": 30, "watch_id": "w1f3a0", "t": 1_700_000_461.0])
        log.add(["id": 32, "type": "tool", "tool_id": "wt3", "name": "Bash", "summary": "verify ipa", "from": 30, "turn_id": 30, "watch_id": "w1f3a0", "t": 1_700_000_462.0])
        log.add(["id": 33, "type": "tool_result", "tool_id": "wt3", "text": "ok", "error": false, "from": 30, "turn_id": 30, "watch_id": "w1f3a0", "t": 1_700_000_463.0])
        log.add(["id": 34, "type": "assistant", "text": "ios-ipa build succeeded!", "from": 30, "why": "watch w1f3a0 fired", "turn_id": 30, "watch_id": "w1f3a0", "t": 1_700_000_465.0])
        log.add(["id": 35, "type": "turn_done", "turn_id": 30, "final_id": 34, "watch_id": "w1f3a0", "replaces": 22, "steps": 2, "tools": 2, "duration": 5.0, "t": 1_700_000_465.0])

        // Non-recurring watch w99999 firing once renders cleanly without update suffix.
        log.add(["id": 40, "type": "assistant", "text": "One-shot alert.", "from": 40, "why": "watch w99999 fired", "turn_id": 40, "watch_id": "w99999", "t": 1_700_000_500.0])
        log.add(["id": 41, "type": "turn_done", "turn_id": 40, "final_id": 40, "watch_id": "w99999", "steps": 0, "tools": 0, "duration": 0.5, "t": 1_700_000_500.0])

        let nonDay = log.items.filter { if case .day = $0 { return false }; return true }
        XCTAssertEqual(nonDay.map(\.id), ["e1", "e4", "e6", "frome20", "e22", "e24", "e25", "frome40", "e40"])

        if case .trig(_, let hdr) = nonDay[3] {
            XCTAssertTrue(hdr.hasPrefix("after watch w1f3a0 fired"), hdr)
            XCTAssertTrue(hdr.contains("updated "), hdr)
            XCTAssertTrue(hdr.contains("\u{00D7}2"), hdr)
        } else {
            XCTFail("Expected updated watch trigger header at index 3")
        }
        if case .msg(_, "assistant", let text, _, _, _, _, _, _, _, _, _, _, let trace, _) = nonDay[4] {
            XCTAssertEqual(text, "ios-ipa build succeeded!")
            XCTAssertEqual(trace?.steps, 2)
            XCTAssertEqual(trace?.duration, 5.0)
        } else {
            XCTFail("Expected in-place edited watch assistant message at index 4")
        }
        if case .trig(_, let onceHdr) = nonDay[7] {
            XCTAssertEqual(onceHdr, "after watch w99999 fired")
        } else {
            XCTFail("Expected clean single-fire watch header at index 7")
        }
        if case .msg(_, "assistant", let onceText, _, _, _, _, _, _, _, _, _, _, let onceTrace, _) = nonDay[8] {
            XCTAssertEqual(onceText, "One-shot alert.")
            XCTAssertNil(onceTrace)
        } else {
            XCTFail("Expected single-fire watch message at index 8")
        }

        // Firing #3 via immediate `replaces` on single-reply assistant + 0-step turn_done updates to x3 and clears old trace.
        log.add(["id": 50, "type": "assistant", "text": "ios-ipa uploaded.", "from": 50, "why": "watch w1f3a0 fired", "turn_id": 50, "watch_id": "w1f3a0", "replaces": 34, "t": 1_700_000_825.0])
        log.add(["id": 51, "type": "turn_done", "turn_id": 50, "final_id": 50, "watch_id": "w1f3a0", "replaces": 34, "steps": 0, "tools": 0, "duration": 0.4, "t": 1_700_000_825.0])
        let afterThird = log.items.filter { if case .day = $0 { return false }; return true }
        XCTAssertEqual(afterThird.map(\.id), ["e1", "e4", "e6", "frome20", "e22", "e24", "e25", "frome40", "e40"])
        if case .trig(_, let hdr3) = afterThird[3] {
            XCTAssertTrue(hdr3.contains("\u{00D7}3"), hdr3)
        } else {
            XCTFail("Expected x3 watch header after 3rd firing")
        }
        if case .msg(_, "assistant", let text3, _, _, _, _, _, _, _, _, _, _, let trace3, _) = afterThird[4] {
            XCTAssertEqual(text3, "ios-ipa uploaded.")
            XCTAssertNil(trace3)
        } else {
            XCTFail("Expected updated watch message after 3rd firing")
        }
    }

    func testCompactLegacyFoldsOldTurnsAndSkipsErrors() {
        let log = ChatLog(lane: "c", compactTurns: true)
        // Old completed turn without turn_id / turn_done.
        log.add(["id": 1, "type": "user", "text": "run checks", "t": 1000.0])
        log.add(["id": 2, "type": "tool", "tool_id": "a", "name": "Bash", "summary": "cargo test", "t": 1001.0])
        log.add(["id": 3, "type": "tool_result", "tool_id": "a", "text": "ok", "error": false, "t": 1005.0])
        log.add(["id": 4, "type": "assistant", "text": "Still checking...", "t": 1006.0])
        log.add(["id": 5, "type": "tool", "tool_id": "b", "name": "Read", "summary": "lib.rs", "t": 1007.0])
        log.add(["id": 6, "type": "tool_result", "tool_id": "b", "text": "code", "error": false, "t": 1008.0])
        log.add(["id": 7, "type": "assistant", "text": "All green.", "t": 1012.0])

        // Old broken turn with an error note: must remain expanded.
        log.add(["id": 8, "type": "user", "text": "broken", "t": 1020.0])
        log.add(["id": 9, "type": "tool", "tool_id": "c", "name": "Bash", "summary": "fail", "t": 1021.0])
        log.add(["id": 10, "type": "system", "level": "error", "text": "Stopped", "t": 1022.0])
        log.add(["id": 11, "type": "assistant", "text": "Partial.", "t": 1023.0])

        log.compactLegacy(includeLast: true)
        let nonDay = log.items.filter { if case .day = $0 { return false }; return true }
        XCTAssertEqual(nonDay.map(\.id), ["e1", "e7", "e8", "e9", "e10", "e11"])
        if case .msg(_, "assistant", "All green.", _, _, _, _, _, _, _, _, _, _, let trace, _) = nonDay[1] {
            XCTAssertEqual(trace?.steps, 3)
            XCTAssertEqual(trace?.duration, 12.0)
            XCTAssertEqual(turnTraceSummary(trace!), "3 steps \u{00B7} 12s")
        } else {
            XCTFail("Expected legacy turn compacted onto e7")
        }

        XCTAssertEqual(formatTraceDuration(0.3), "")
        XCTAssertEqual(formatTraceDuration(4.0), "4s")
        XCTAssertEqual(formatTraceDuration(102.0), "1m 42s")
        XCTAssertEqual(formatTraceDuration(3900.0), "1h 5m")
    }

    func testBottomPinStateHydrationDynamicLayoutCompactionAndUserScroll() {
        var pin = BottomPinState(pinned: true)
        XCTAssertTrue(pin.pinned)
        pin.beginPin(now: 100.0, settleFor: 0.9)

        // Initial hydration: empty list grows to 15000pt and pushes bottom offscreen -> stays pinned and repins.
        XCTAssertTrue(
            pin.updateGeometry(
                oldContentHeight: 180, newContentHeight: 15000,
                oldViewportHeight: 620, newViewportHeight: 620,
                distanceFromBottom: 6000, loadingOlder: false, now: 100.1
            )
        )
        XCTAssertTrue(pin.pinned)

        // LazyVStack realizes taller markdown/image rows after first scrollTo -> still repins.
        XCTAssertTrue(
            pin.updateGeometry(
                oldContentHeight: 15000, newContentHeight: 17400,
                oldViewportHeight: 620, newViewportHeight: 620,
                distanceFromBottom: 2400, loadingOlder: false, now: 100.2
            )
        )
        XCTAssertTrue(pin.pinned)

        // Settled at exact bottom -> no further repin.
        XCTAssertFalse(
            pin.updateGeometry(
                oldContentHeight: 17400, newContentHeight: 17400,
                oldViewportHeight: 620, newViewportHeight: 620,
                distanceFromBottom: 0, loadingOlder: false, now: 100.3
            )
        )

        // Late image load or turn_done compaction changes contentHeight after settle window -> repins while pinned.
        XCTAssertTrue(
            pin.updateGeometry(
                oldContentHeight: 17400, newContentHeight: 11200,
                oldViewportHeight: 620, newViewportHeight: 620,
                distanceFromBottom: 320, loadingOlder: false, now: 105.0
            )
        )
        XCTAssertTrue(pin.pinned)

        // User drags up away from bottom -> unpins immediately and never fights the user.
        pin.setUserInteracting(true)
        XCTAssertFalse(
            pin.updateGeometry(
                oldContentHeight: 11200, newContentHeight: 11200,
                oldViewportHeight: 620, newViewportHeight: 620,
                distanceFromBottom: 220, loadingOlder: false, now: 106.0
            )
        )
        XCTAssertFalse(pin.pinned)
        pin.setUserInteracting(false)
        XCTAssertFalse(pin.pinned)

        // New message arrives while user is scrolled up -> does not repin or yank viewport.
        XCTAssertFalse(
            pin.updateGeometry(
                oldContentHeight: 11200, newContentHeight: 11600,
                oldViewportHeight: 620, newViewportHeight: 620,
                distanceFromBottom: 620, loadingOlder: false, now: 107.0
            )
        )
        XCTAssertFalse(pin.pinned)

        // User scrolls back down near the bottom -> re-pins cleanly.
        pin.setUserInteracting(true)
        XCTAssertFalse(
            pin.updateGeometry(
                oldContentHeight: 11600, newContentHeight: 11600,
                oldViewportHeight: 620, newViewportHeight: 620,
                distanceFromBottom: 12, loadingOlder: false, now: 108.0
            )
        )
        pin.setUserInteracting(false)
        XCTAssertTrue(pin.pinned)

        // Status-bar tap jumps away from bottom with no size change outside settle window -> unpins.
        XCTAssertFalse(
            pin.updateGeometry(
                oldContentHeight: 11600, newContentHeight: 11600,
                oldViewportHeight: 620, newViewportHeight: 620,
                distanceFromBottom: 8000, loadingOlder: false, now: 112.0
            )
        )
        XCTAssertFalse(pin.pinned)

        // Loading earlier never repins even if pinned were true.
        pin.beginPin(now: 120.0)
        XCTAssertFalse(
            pin.updateGeometry(
                oldContentHeight: 11600, newContentHeight: 19000,
                oldViewportHeight: 620, newViewportHeight: 620,
                distanceFromBottom: 7400, loadingOlder: true, now: 120.1
            )
        )

        // iOS 17 fallback (hasGeometry == false): unpin stays unpinned after finger lifts.
        var ios17 = BottomPinState(pinned: true)
        ios17.setUserInteracting(true)
        ios17.unpin()
        ios17.setUserInteracting(false)
        XCTAssertFalse(ios17.pinned)

        // Small upward scroll past reattachThreshold unpins on release so layout updates do not yank back.
        var gentle = BottomPinState(pinned: true)
        gentle.setUserInteracting(true)
        XCTAssertFalse(
            gentle.updateGeometry(
                oldContentHeight: 3000, newContentHeight: 3000,
                oldViewportHeight: 620, newViewportHeight: 620,
                distanceFromBottom: 32, loadingOlder: false, now: 200.0
            )
        )
        gentle.setUserInteracting(false)
        XCTAssertFalse(gentle.pinned)
        XCTAssertFalse(
            gentle.updateGeometry(
                oldContentHeight: 3000, newContentHeight: 3080,
                oldViewportHeight: 620, newViewportHeight: 620,
                distanceFromBottom: 112, loadingOlder: false, now: 200.5
            )
        )
    }

    func testBottomPinStateLatestJumpWhileDeceleratingAndAnimatedProgress() {
        var pin = BottomPinState(pinned: true)
        // User flicks upward and ScrollView is still decelerating (userInteracting == true).
        pin.setUserInteracting(true, now: 300.0)
        XCTAssertFalse(
            pin.updateGeometry(
                oldContentHeight: 5000, newContentHeight: 5000,
                oldViewportHeight: 620, newViewportHeight: 620,
                distanceFromBottom: 2400, loadingOlder: false, now: 300.1
            )
        )
        XCTAssertFalse(pin.pinned)
        XCTAssertTrue(pin.userInteracting)

        // User taps Latest while deceleration is still active -> clears userInteracting and starts settle window.
        pin.beginPin(now: 300.2, settleFor: 1.0)
        XCTAssertTrue(pin.pinned)
        XCTAssertFalse(pin.userInteracting)
        XCTAssertTrue(pin.isSettling(at: 300.25))

        // Trailing .decelerating -> .idle callback right after tap must not unpin during the settle window.
        pin.setUserInteracting(false, now: 300.25)
        XCTAssertTrue(pin.pinned)

        // Smooth animation frames reducing distanceFromBottom do not trigger fighting repins.
        XCTAssertFalse(
            pin.updateGeometry(
                oldContentHeight: 5000, newContentHeight: 5000,
                oldViewportHeight: 620, newViewportHeight: 620,
                distanceFromBottom: 1600, loadingOlder: false, now: 300.3
            )
        )
        XCTAssertTrue(pin.pinned)

        // Stalled frame (no downward progress) during settle triggers repin recovery.
        XCTAssertTrue(
            pin.updateGeometry(
                oldContentHeight: 5000, newContentHeight: 5000,
                oldViewportHeight: 620, newViewportHeight: 620,
                distanceFromBottom: 1600, loadingOlder: false, now: 300.35
            )
        )

        // New user touch mid-jump cancels settling immediately and hands control back.
        pin.setUserInteracting(true, now: 300.4)
        XCTAssertFalse(pin.isSettling(at: 300.4))
        XCTAssertFalse(
            pin.updateGeometry(
                oldContentHeight: 5000, newContentHeight: 5000,
                oldViewportHeight: 620, newViewportHeight: 620,
                distanceFromBottom: 1200, loadingOlder: false, now: 300.45
            )
        )
        XCTAssertFalse(pin.pinned)
        pin.setUserInteracting(false, now: 300.5)
        XCTAssertFalse(pin.pinned)
    }

    func testBottomPinStateDistanceAccountsForContentInsets() {
        // Overflowing scroll view with top header (113pt) and bottom composer + safe area (95pt).
        let atBottom = BottomPinState.distanceFromBottom(
            contentHeight: 3000, contentInsetTop: 113, contentInsetBottom: 95,
            containerHeight: 852, contentOffsetY: 2243
        )
        XCTAssertEqual(atBottom, 0)

        // Scrolling up 70pt reports the exact 70pt offset instead of being hidden by contentInsetBottom.
        let scrolledUp = BottomPinState.distanceFromBottom(
            contentHeight: 3000, contentInsetTop: 113, contentInsetBottom: 95,
            containerHeight: 852, contentOffsetY: 2173
        )
        XCTAssertEqual(scrolledUp, 70)

        // Keyboard open (390pt bottom inset): scrolling up 50pt still reports 50pt.
        let keyboardUp = BottomPinState.distanceFromBottom(
            contentHeight: 3000, contentInsetTop: 113, contentInsetBottom: 390,
            containerHeight: 852, contentOffsetY: 2488
        )
        XCTAssertEqual(keyboardUp, 50)

        // Short content resting at -contentInsetTop has zero distance from bottom.
        let shortList = BottomPinState.distanceFromBottom(
            contentHeight: 200, contentInsetTop: 113, contentInsetBottom: 95,
            containerHeight: 852, contentOffsetY: -113
        )
        XCTAssertEqual(shortList, 0)

        // Visible viewport height excludes top and bottom insets.
        XCTAssertEqual(
            BottomPinState.visibleViewportHeight(containerHeight: 852, contentInsetTop: 113, contentInsetBottom: 95),
            644
        )
    }

    func testOffscreenPingStateTracksAboveViewportEditsFinishesAndClears() {
        var state = OffscreenPingState()
        let ids = ["e1", "e2", "e3", "e4", "e5", "e6", "e7", "e8"]
        let bottomVisible: Set<String> = ["e6", "e7", "e8"]

        // Empty visibleKeys or visible/below rows never trigger.
        XCTAssertFalse(state.record(key: "e2", kind: .updated, orderedIds: ids, visibleKeys: []))
        XCTAssertFalse(state.record(key: "e6", kind: .finished, orderedIds: ids, visibleKeys: bottomVisible))
        XCTAssertFalse(state.record(key: "e8", kind: .finished, orderedIds: ids, visibleKeys: bottomVisible))
        XCTAssertFalse(state.record(key: "e7", kind: .finished, orderedIds: ids, visibleKeys: ["e4", "e5"]))
        XCTAssertTrue(state.isEmpty)

        // Watch edit strictly above viewport triggers and deduplicates follow-up updates.
        XCTAssertTrue(state.record(key: "e2", kind: .updated, orderedIds: ids, visibleKeys: bottomVisible))
        XCTAssertEqual(state.count, 1)
        XCTAssertEqual(state.label, "updated above")
        XCTAssertFalse(state.record(key: "e2", kind: .finished, orderedIds: ids, visibleKeys: bottomVisible))
        XCTAssertEqual(state.count, 1)
        XCTAssertEqual(state.label, "updated above")

        // Earlier task finishing above viewport joins queue with plural label.
        XCTAssertTrue(state.record(key: "e4", kind: .finished, orderedIds: ids, visibleKeys: bottomVisible))
        XCTAssertEqual(state.count, 2)
        XCTAssertEqual(state.label, "2 updated above")

        // Tapping jumps closest-above first (e4 before e2), leaving e2 above.
        XCTAssertEqual(state.popTarget(orderedIds: ids), OffscreenPing(key: "e4", kind: .finished))
        XCTAssertEqual(state.count, 1)
        XCTAssertEqual(state.label, "updated above")

        // Scrolling up until e2 enters viewport clears it automatically.
        XCTAssertTrue(state.markVisible(key: "e2", orderedIds: ids, visibleKeys: ["e2", "e3", "e4"]))
        XCTAssertTrue(state.isEmpty)

        // Two finished tasks show plural finished label and fast scroll past them clears both.
        XCTAssertTrue(state.record(key: "e3", kind: .finished, orderedIds: ids, visibleKeys: bottomVisible))
        XCTAssertEqual(state.label, "task finished")
        XCTAssertTrue(state.record(key: "e5", kind: .finished, orderedIds: ids, visibleKeys: bottomVisible))
        XCTAssertEqual(state.label, "2 tasks finished")
        XCTAssertTrue(state.markVisible(key: "e1", orderedIds: ids, visibleKeys: ["e1", "e2"]))
        XCTAssertTrue(state.isEmpty)

        // Pruning drops rows removed by compaction.
        XCTAssertTrue(state.record(key: "e3", kind: .finished, orderedIds: ids, visibleKeys: bottomVisible))
        let compactedIds = ["e1", "e2", "e4", "e5", "e6", "e7", "e8"]
        XCTAssertTrue(state.prune(orderedIds: compactedIds, visibleKeys: bottomVisible))
        XCTAssertTrue(state.isEmpty)
    }

    func testChatLogDrainUpdatesReportsWatchEditsAndTurnDoneOnlyWhenDrainedLive() {
        let log = ChatLog(lane: "c", compactTurns: true)

        // Initial history replay: discard drained updates so replay never pings.
        log.add(["id": 1, "type": "assistant", "lane": "c", "from": 100, "why": "check disk", "watch_id": "w1", "turn_id": 100, "text": "90% free", "t": 1000.0])
        log.add(["id": 2, "type": "turn_done", "lane": "c", "turn_id": 100, "final_id": 1, "watch_id": "w1", "steps": 1, "duration": 2.0, "t": 1002.0])
        _ = log.drainUpdates()

        // Live recurring watch reply edits e1 in place -> .updated on e1.
        log.add(["id": 3, "type": "assistant", "lane": "c", "from": 200, "why": "check disk", "watch_id": "w1", "turn_id": 200, "replaces": 1, "text": "88% free", "t": 2000.0])
        XCTAssertEqual(log.drainUpdates(), [ChatRowUpdate(key: "e1", kind: .updated)])

        // Live turn_done for the watch updates e1 trace in place -> .updated on e1.
        log.add(["id": 4, "type": "turn_done", "lane": "c", "turn_id": 200, "final_id": 3, "watch_id": "w1", "replaces": 1, "steps": 1, "duration": 1.5, "t": 2001.5])
        XCTAssertEqual(log.drainUpdates(), [ChatRowUpdate(key: "e1", kind: .updated)])

        // Live multi-step task finishes via turn_done -> .finished on final message.
        log.add(["id": 10, "type": "user", "lane": "c", "text": "build it", "t": 3000.0])
        log.add(["id": 11, "type": "tool", "lane": "c", "turn_id": 10, "tool_id": "t1", "name": "Bash", "summary": "cargo test", "t": 3001.0])
        log.add(["id": 12, "type": "tool_result", "lane": "c", "turn_id": 10, "tool_id": "t1", "text": "ok", "t": 3005.0])
        log.add(["id": 13, "type": "assistant", "lane": "c", "turn_id": 10, "re": 10, "text": "Build passed.", "t": 3006.0])
        _ = log.drainUpdates()
        log.add(["id": 14, "type": "turn_done", "lane": "c", "turn_id": 10, "final_id": 13, "steps": 1, "duration": 6.0, "t": 3006.5])
        XCTAssertEqual(log.drainUpdates(), [ChatRowUpdate(key: "e13", kind: .finished)])
    }

    func testNonWatchReplacesChainedEditsIntraTurnAndReloadParity() {
        let events: [[String: Any]] = [
            // User request -> multi-step initial turn with live intra-turn replacement (e11 -> e14).
            ["id": 10, "type": "user", "lane": "c", "text": "do x", "t": 1_700_000_000.0],
            ["id": 11, "type": "assistant", "lane": "c", "re": 10, "turn_id": 10, "text": "Checking setup...", "t": 1_700_000_001.0],
            ["id": 12, "type": "tool", "lane": "c", "turn_id": 10, "tool_id": "c1", "name": "Bash", "summary": "start thread", "t": 1_700_000_002.0],
            ["id": 13, "type": "tool_result", "lane": "c", "turn_id": 10, "tool_id": "c1", "text": "started", "error": false, "t": 1_700_000_003.0],
            ["id": 14, "type": "assistant", "lane": "c", "re": 10, "turn_id": 10, "replaces": 11, "text": "Started T3 thread.", "t": 1_700_000_004.0],
            ["id": 15, "type": "turn_done", "lane": "c", "turn_id": 10, "final_id": 14, "steps": 2, "tools": 1, "interim": 1, "duration": 4.0, "t": 1_700_000_004.0],

            // Autonomous continuation #1 (R2 replaces R1=e14) with a tool call, no watch_id.
            ["id": 20, "type": "tool", "lane": "c", "from": 20, "why": "a notice from the agent", "turn_id": 20, "tool_id": "c2", "name": "Bash", "summary": "check status", "t": 1_700_000_030.0],
            ["id": 21, "type": "tool_result", "lane": "c", "from": 20, "turn_id": 20, "tool_id": "c2", "text": "50%", "error": false, "t": 1_700_000_032.0],
            ["id": 22, "type": "assistant", "lane": "c", "from": 20, "why": "a notice from the agent", "turn_id": 20, "replaces": 14, "text": "Halfway done.", "t": 1_700_000_033.0],
            ["id": 23, "type": "turn_done", "lane": "c", "turn_id": 20, "final_id": 22, "replaces": 14, "steps": 1, "tools": 1, "duration": 3.0, "t": 1_700_000_033.0],

            // Autonomous continuation #2 (R3 replaces R2=e22) with 0 chat-lane steps preserves merged trace and adds no trigger.
            ["id": 30, "type": "assistant", "lane": "c", "from": 30, "why": "a notice from the agent", "turn_id": 30, "replaces": 22, "text": "All done!", "t": 1_700_000_060.0],
            ["id": 31, "type": "turn_done", "lane": "c", "turn_id": 30, "final_id": 30, "replaces": 22, "steps": 0, "tools": 0, "duration": 0.5, "t": 1_700_000_060.0],

            // New user message starts a brand-new bubble.
            ["id": 40, "type": "user", "lane": "c", "text": "do y", "t": 1_700_000_100.0],
            ["id": 41, "type": "assistant", "lane": "c", "re": 40, "turn_id": 40, "text": "Starting y.", "t": 1_700_000_101.0],
        ]

        // Live streaming delivery: verify single-bubble invariant mid-turn and update pings.
        let live = ChatLog(lane: "c", compactTurns: true)
        for ev in events[0...4] { live.add(ev) }
        let midNonDay = live.items.filter { if case .day = $0 { return false }; return true }
        let midAssistants = midNonDay.filter {
            if case .msg(_, "assistant", _, _, _, _, _, _, _, _, _, _, _, _, _) = $0 { return true }
            return false
        }
        XCTAssertEqual(midAssistants.count, 1, "intra-turn edit must not stack visible assistant bubbles before turn_done")
        _ = live.drainUpdates()

        live.add(events[5]) // turn_done for turn 10
        XCTAssertEqual(live.drainUpdates(), [ChatRowUpdate(key: "e11", kind: .finished)])

        for ev in events[6...8] { live.add(ev) } // tool + R2
        XCTAssertEqual(live.drainUpdates(), [ChatRowUpdate(key: "e11", kind: .updated)])

        live.add(events[9]) // turn_done for turn 20
        XCTAssertEqual(live.drainUpdates(), [ChatRowUpdate(key: "e11", kind: .updated)])

        live.add(events[10]) // R3
        XCTAssertEqual(live.drainUpdates(), [ChatRowUpdate(key: "e11", kind: .updated)])

        live.add(events[11]) // turn_done for turn 30
        XCTAssertEqual(live.drainUpdates(), [ChatRowUpdate(key: "e11", kind: .updated)])

        live.add(events[12])
        live.add(events[13])

        // Full history reload produces the exact same items as live delivery.
        let replayed = ChatLog(lane: "c", compactTurns: true)
        for ev in events { replayed.add(ev) }
        XCTAssertEqual(live.items, replayed.items)

        let nonDay = replayed.items.filter { if case .day = $0 { return false }; return true }
        XCTAssertEqual(nonDay.map(\.id), ["e10", "e11", "e40", "e41"])

        if case .msg(_, "assistant", let text, _, _, _, _, _, _, _, _, _, _, let trace, _) = nonDay[1] {
            XCTAssertEqual(text, "All done!")
            XCTAssertEqual(trace?.steps, 3)
            XCTAssertEqual(trace?.duration, 7.0)
            XCTAssertEqual(trace?.items.count, 3) // interim e11, tool c1, tool c2
        } else {
            XCTFail("Expected single merged assistant bubble at index 1")
        }
        XCTAssertEqual(replayed.said[11], "All done!")
    }

    func testSessionDiffSummaryDecodesStatsUIFilesAndTruncation() {
        XCTAssertNil(SessionDiffSummary(json: [:]))
        let payload: [String: Any] = [
            "branch": "feat/review-summary",
            "source": "checkpoint",
            "total_files": 4,
            "total_additions": 92,
            "total_deletions": 11,
            "truncated_files": 2,
            "ui_files_changed": ["web/agents.js", "ios/Seimei/AgentsView.swift"],
            "ui_files_truncated": 1,
            "files": [
                ["path": "web/agents.js", "kind": "modified", "additions": 30, "deletions": 5, "binary": false],
                ["path": "web/icon.png", "kind": "added", "additions": 0, "deletions": 0, "binary": true],
            ],
        ]
        let diff = SessionDiffSummary(json: payload)
        XCTAssertNotNil(diff)
        XCTAssertEqual(diff?.branch, "feat/review-summary")
        XCTAssertEqual(diff?.totalFiles, 4)
        XCTAssertEqual(diff?.totalAdditions, 92)
        XCTAssertEqual(diff?.totalDeletions, 11)
        XCTAssertEqual(diff?.truncatedFiles, 2)
        XCTAssertEqual(diff?.totalUIFiles, 3)
        XCTAssertEqual(diff?.files.count, 2)
        XCTAssertEqual(diff?.files.first?.additions, 30)
        XCTAssertEqual(diff?.files.last?.binary, true)
    }

    func testTrajectoryRepliesSuppressedWhenUserTurnHasChatReplyAndDedupedWhenTrajectoryOnly() {
        func route(_ ev: [String: Any], chat: ChatLog, traj: ChatLog) {
            if jsonStr(ev, "lane") == "t" {
                traj.add(ev)
                chat.fold(ev)
            } else {
                chat.add(ev)
            }
        }
        func folds(in log: ChatLog) -> [(text: String, goto: String)] {
            log.items.compactMap { item in
                if case .fold(_, let text, let goto) = item { return (text, goto) }
                return nil
            }
        }

        // 1. Production scenario: in-place replaced lane:"c" bubble + 5 interleaved lane:"t" re:<user_id> replies -> zero fold pills.
        let prodEvents: [[String: Any]] = [
            ["id": 4570, "type": "user", "text": "check deploys", "lane": "c", "t": 1_700_000_000.0],
            ["id": 4571, "type": "assistant", "text": "Checking...", "lane": "c", "re": 4570, "turn_id": 4570, "t": 1_700_000_001.0],
            ["id": 4580, "type": "tool", "tool_id": "t1", "name": "Bash", "summary": "status 1", "lane": "c", "turn_id": 4570, "t": 1_700_000_002.0],
            ["id": 4581, "type": "tool_result", "tool_id": "t1", "text": "ok", "error": false, "lane": "c", "turn_id": 4570, "t": 1_700_000_003.0],
            ["id": 4591, "type": "assistant", "text": "Step 2...", "lane": "c", "re": 4570, "turn_id": 4570, "replaces": 4571, "t": 1_700_000_004.0],
            ["id": 4602, "type": "assistant", "text": "traj status 1", "lane": "t", "re": 4570, "why": "your message", "turn": 4602, "t": 1_700_000_005.0],
            ["id": 4610, "type": "update", "text": "reviewing logs", "lane": "c", "turn_id": 4570, "t": 1_700_000_006.0],
            ["id": 4612, "type": "assistant", "text": "Step 3...", "lane": "c", "re": 4570, "turn_id": 4570, "replaces": 4591, "t": 1_700_000_007.0],
            ["id": 4618, "type": "assistant", "text": "traj status 2", "lane": "t", "re": 4570, "why": "your message", "turn": 4618, "t": 1_700_000_008.0],
            ["id": 4620, "type": "tool", "tool_id": "t2", "name": "Read", "summary": "deploy.log", "lane": "c", "turn_id": 4570, "t": 1_700_000_009.0],
            ["id": 4621, "type": "tool_result", "tool_id": "t2", "text": "ok", "error": false, "lane": "c", "turn_id": 4570, "t": 1_700_000_010.0],
            ["id": 4623, "type": "assistant", "text": "traj status 3", "lane": "t", "re": 4570, "why": "your message", "turn": 4623, "t": 1_700_000_011.0],
            ["id": 4629, "type": "assistant", "text": "traj status 4", "lane": "t", "re": 4570, "why": "your message", "turn": 4629, "t": 1_700_000_012.0],
            ["id": 4635, "type": "assistant", "text": "traj status 5", "lane": "t", "re": 4570, "why": "your message", "turn": 4635, "t": 1_700_000_013.0],
            ["id": 4638, "type": "assistant", "text": "All deploys healthy.", "lane": "c", "re": 4570, "turn_id": 4570, "replaces": 4612, "t": 1_700_000_014.0],
            ["id": 4639, "type": "turn_done", "lane": "c", "turn_id": 4570, "final_id": 4638, "re": 4570, "steps": 5, "tools": 2, "interim": 3, "thoughts": 1, "duration": 14.0, "t": 1_700_000_014.0],
        ]
        let prodChat = ChatLog(lane: "c", compactTurns: true)
        let prodTraj = ChatLog(lane: "t")
        for ev in prodEvents { route(ev, chat: prodChat, traj: prodTraj) }
        XCTAssertTrue(folds(in: prodChat).isEmpty)
        let prodNonDay = prodChat.items.filter { if case .day = $0 { return false }; return true }
        XCTAssertEqual(prodNonDay.map(\.id), ["e4570", "e4571"])
        let trajAssistantCount = prodTraj.items.filter { if case .msg(_, "assistant", _, _, _, _, _, _, _, _, _, _, _, _, _) = $0 { return true }; return false }.count
        XCTAssertEqual(trajAssistantCount, 5)

        // 2. Live order where trajectory: replies arrive BEFORE the first lane:"c" reply for ev.re.
        let earlyChat = ChatLog(lane: "c", compactTurns: true)
        let earlyTraj = ChatLog(lane: "t")
        route(["id": 100, "type": "user", "text": "start build", "lane": "c", "t": 1_700_000_100.0], chat: earlyChat, traj: earlyTraj)
        route(["id": 101, "type": "assistant", "text": "traj 1", "lane": "t", "re": 100, "why": "your message", "turn": 101, "t": 1_700_000_101.0], chat: earlyChat, traj: earlyTraj)
        XCTAssertEqual(folds(in: earlyChat).count, 1)
        XCTAssertEqual(folds(in: earlyChat).first?.text, "a reply to you")
        route(["id": 102, "type": "tool", "tool_id": "b1", "name": "Bash", "summary": "build", "lane": "c", "turn_id": 100, "t": 1_700_000_102.0], chat: earlyChat, traj: earlyTraj)
        route(["id": 103, "type": "tool_result", "tool_id": "b1", "text": "ok", "error": false, "lane": "c", "turn_id": 100, "t": 1_700_000_103.0], chat: earlyChat, traj: earlyTraj)
        route(["id": 104, "type": "assistant", "text": "traj 2", "lane": "t", "re": 100, "why": "your message", "turn": 104, "t": 1_700_000_104.0], chat: earlyChat, traj: earlyTraj)
        XCTAssertEqual(folds(in: earlyChat).count, 1)
        route(["id": 105, "type": "assistant", "text": "Build green.", "lane": "c", "re": 100, "turn_id": 100, "t": 1_700_000_105.0], chat: earlyChat, traj: earlyTraj)
        route(["id": 106, "type": "turn_done", "lane": "c", "turn_id": 100, "final_id": 105, "re": 100, "steps": 1, "tools": 1, "duration": 5.0, "t": 1_700_000_105.0], chat: earlyChat, traj: earlyTraj)
        XCTAssertTrue(folds(in: earlyChat).isEmpty)
        let earlyNonDay = earlyChat.items.filter { if case .day = $0 { return false }; return true }
        XCTAssertEqual(earlyNonDay.map(\.id), ["e100", "e105"])
        if case .msg(_, "assistant", _, _, _, _, let anc, _, _, _, _, _, _, _, _) = earlyNonDay[1] {
            XCTAssertNil(anc)
        } else {
            XCTFail("Expected assistant message at index 1")
        }

        // 3. Mixed fold pill keeps non-reply labels and updates goto when the chat reply arrives.
        let mixedChat = ChatLog(lane: "c", compactTurns: true)
        let mixedTraj = ChatLog(lane: "t")
        route(["id": 200, "type": "user", "text": "deploy", "lane": "c", "t": 1_700_000_200.0], chat: mixedChat, traj: mixedTraj)
        route(["id": 201, "type": "assistant", "text": "working", "lane": "t", "re": 200, "why": "your message", "turn": 201, "t": 1_700_000_201.0], chat: mixedChat, traj: mixedTraj)
        route(["id": 202, "type": "worker", "event": "done", "name": "dev", "worker": "w1", "text": "ok", "lane": "t", "t": 1_700_000_202.0], chat: mixedChat, traj: mixedTraj)
        XCTAssertEqual(folds(in: mixedChat).first?.text, "dev finished and 1 more")
        route(["id": 203, "type": "assistant", "text": "Deployed.", "lane": "c", "re": 200, "turn_id": 200, "t": 1_700_000_203.0], chat: mixedChat, traj: mixedTraj)
        XCTAssertEqual(folds(in: mixedChat).count, 1)
        XCTAssertEqual(folds(in: mixedChat).first?.text, "dev finished")
        XCTAssertEqual(folds(in: mixedChat).first?.goto, "e202")

        // 4. Trajectory-only user turn (zero lane:"c" replies, multiple interleaved trajectory: replies) -> at most one pill.
        let trajOnlyChat = ChatLog(lane: "c", compactTurns: true)
        let trajOnlyTraj = ChatLog(lane: "t")
        route(["id": 300, "type": "user", "text": "quiet check", "lane": "c", "t": 1_700_000_300.0], chat: trajOnlyChat, traj: trajOnlyTraj)
        route(["id": 301, "type": "assistant", "text": "traj A", "lane": "t", "re": 300, "why": "your message", "turn": 301, "t": 1_700_000_301.0], chat: trajOnlyChat, traj: trajOnlyTraj)
        route(["id": 302, "type": "tool", "tool_id": "q1", "name": "Read", "summary": "a.txt", "lane": "c", "turn_id": 300, "t": 1_700_000_302.0], chat: trajOnlyChat, traj: trajOnlyTraj)
        route(["id": 303, "type": "tool_result", "tool_id": "q1", "text": "ok", "error": false, "lane": "c", "turn_id": 300, "t": 1_700_000_303.0], chat: trajOnlyChat, traj: trajOnlyTraj)
        route(["id": 304, "type": "assistant", "text": "traj B", "lane": "t", "re": 300, "why": "your message", "turn": 304, "t": 1_700_000_304.0], chat: trajOnlyChat, traj: trajOnlyTraj)
        route(["id": 305, "type": "update", "text": "still checking", "lane": "c", "turn_id": 300, "t": 1_700_000_305.0], chat: trajOnlyChat, traj: trajOnlyTraj)
        route(["id": 306, "type": "assistant", "text": "traj C", "lane": "t", "re": 300, "why": "your message", "turn": 306, "t": 1_700_000_306.0], chat: trajOnlyChat, traj: trajOnlyTraj)
        XCTAssertEqual(folds(in: trajOnlyChat).count, 1)
        XCTAssertEqual(folds(in: trajOnlyChat).first?.text, "a reply to you")
        XCTAssertEqual(folds(in: trajOnlyChat).first?.goto, "e301")

        // 5. In-place replaces edits and hidden/trace-only events do not split an open fold pill.
        let contChat = ChatLog(lane: "c", compactTurns: true)
        let contTraj = ChatLog(lane: "t")
        route(["id": 400, "type": "user", "text": "run task", "lane": "c", "t": 1_700_000_400.0], chat: contChat, traj: contTraj)
        route(["id": 401, "type": "assistant", "text": "Working...", "lane": "c", "re": 400, "turn_id": 400, "t": 1_700_000_401.0], chat: contChat, traj: contTraj)
        route(["id": 402, "type": "worker", "event": "done", "name": "alpha", "worker": "wa", "text": "ok", "lane": "t", "t": 1_700_000_402.0], chat: contChat, traj: contTraj)
        route(["id": 403, "type": "assistant", "text": "Progress...", "lane": "c", "re": 400, "turn_id": 400, "replaces": 401, "t": 1_700_000_403.0], chat: contChat, traj: contTraj)
        route(["id": 404, "type": "tool", "tool_id": "ts", "name": "mcp__seimei__summon", "summary": "x", "lane": "c", "turn_id": 400, "t": 1_700_000_404.0], chat: contChat, traj: contTraj)
        route(["id": 405, "type": "tool", "tool_id": "tb", "name": "Bash", "summary": "check", "lane": "c", "turn_id": 400, "t": 1_700_000_405.0], chat: contChat, traj: contTraj)
        route(["id": 406, "type": "tool_result", "tool_id": "tb", "text": "ok", "error": false, "lane": "c", "turn_id": 400, "t": 1_700_000_406.0], chat: contChat, traj: contTraj)
        route(["id": 407, "type": "voice_end", "lane": "c", "t": 1_700_000_407.0], chat: contChat, traj: contTraj)
        route(["id": 408, "type": "worker", "event": "replied", "name": "alpha", "worker": "wa", "lane": "c", "t": 1_700_000_408.0], chat: contChat, traj: contTraj)
        route(["id": 409, "type": "worker", "event": "done", "name": "beta", "worker": "wb", "text": "ok", "lane": "t", "t": 1_700_000_409.0], chat: contChat, traj: contTraj)
        route(["id": 410, "type": "assistant", "text": "Done.", "lane": "c", "re": 400, "turn_id": 400, "replaces": 403, "t": 1_700_000_410.0], chat: contChat, traj: contTraj)
        route(["id": 411, "type": "turn_done", "lane": "c", "turn_id": 400, "final_id": 410, "re": 400, "steps": 3, "tools": 1, "interim": 2, "duration": 10.0, "t": 1_700_000_410.0], chat: contChat, traj: contTraj)
        XCTAssertEqual(folds(in: contChat).count, 1)
        XCTAssertEqual(folds(in: contChat).first?.text, "alpha finished, beta finished")

        // 6. Trajectory reply before an interleaved Alongside Q&A still clears on the main reply while keeping its quote anchor.
        let parChat = ChatLog(lane: "c", compactTurns: true)
        let parTraj = ChatLog(lane: "t")
        route(["id": 700, "type": "user", "text": "main task", "lane": "c", "t": 1_700_000_700.0], chat: parChat, traj: parTraj)
        route(["id": 701, "type": "assistant", "text": "working", "lane": "t", "re": 700, "why": "your message", "turn": 701, "t": 1_700_000_701.0], chat: parChat, traj: parTraj)
        route(["id": 702, "type": "user", "text": "quick q", "lane": "c", "parallel": true, "t": 1_700_000_702.0], chat: parChat, traj: parTraj)
        route(["id": 703, "type": "assistant", "text": "quick a", "lane": "c", "re": 702, "quick": true, "turn_id": 702, "t": 1_700_000_703.0], chat: parChat, traj: parTraj)
        route(["id": 704, "type": "assistant", "text": "Main done.", "lane": "c", "re": 700, "turn_id": 700, "t": 1_700_000_704.0], chat: parChat, traj: parTraj)
        XCTAssertTrue(folds(in: parChat).isEmpty)
        if let last = parChat.items.last,
           case .msg(_, "assistant", "Main done.", _, _, _, let anc, _, _, _, _, _, _, _, _) = last {
            XCTAssertNotNil(anc)
        } else {
            XCTFail("Expected main assistant reply with quote anchor")
        }
    }

    func testServerContextIntegerParsingAndPreservation() {
        let w = WorkerInfo(json: ["id": "w1", "name": "alpha", "state": "running", "context": 67])
        XCTAssertEqual(w?.contextPercent, 67)

        let wZero = WorkerInfo(json: ["id": "w2", "name": "beta", "state": "running", "context": 0])
        XCTAssertEqual(wZero?.contextPercent, 0)

        let wBool = WorkerInfo(json: ["id": "w3", "name": "gamma", "state": "running", "context": true])
        XCTAssertNil(wBool?.contextPercent)

        let wWithoutContext = WorkerInfo(json: ["id": "w1", "name": "alpha", "state": "done"])
        XCTAssertNil(wWithoutContext?.contextPercent)
        XCTAssertEqual(wWithoutContext?.preservingContext(from: w).contextPercent, 67)

        let s = SessionInfo(json: ["pid": 42, "name": "dev", "status": "busy", "context": 84.4, "waiting_for": "permission"])
        XCTAssertEqual(s?.contextPercent, 84)
        XCTAssertEqual(s?.uiState, "ask")

        let th = ThreadInfo(json: ["id": "t1", "name": "side", "state": "idle", "context": 23])
        XCTAssertEqual(th?.contextPercent, 23)
    }

    func testInlineMathProtectsBacktickCodeSpans() {
        XCTAssertEqual(
            MarkdownParser.replaceInlineMath(#"Use `$HOME` and `$PATH`, where $\alpha + \beta$."#),
            "Use `$HOME` and `$PATH`, where \u{03B1} + \u{03B2}."
        )
        XCTAssertEqual(
            MarkdownParser.replaceInlineMath(#"Double ``$a + $b`` stays literal while \(\pi \times 2\) formats."#),
            "Double ``$a + $b`` stays literal while \u{03C0} \u{00D7} 2 formats."
        )
        XCTAssertEqual(
            MarkdownParser.replaceInlineMath(#"Costs $5 and $10 with `echo $USER`"#),
            #"Costs $5 and $10 with `echo $USER`"#
        )
    }

    func testDeduplicatesRepeatedEventIdWithoutDroppingLowerId() {
        let log = ChatLog(lane: "c", compactTurns: true)
        let userEv: [String: Any] = ["id": 102, "type": "user", "text": "hello instant", "cid": "c1", "t": 1_700_000_102.0]
        log.add(userEv)
        log.add(["id": 101, "type": "assistant", "text": "earlier reply", "t": 1_700_000_101.0])
        log.add(userEv)

        let msgs = log.items.filter { if case .msg = $0 { return true }; return false }
        XCTAssertEqual(msgs.map(\.id), ["e102", "e101"])
    }

    func testQuietCacheAndCompactionNoticesStayOutOfChatButInTrajectory() {
        let chat = ChatLog(lane: "c", compactTurns: true)
        let traj = ChatLog(lane: "t")
        let route: ([String: Any]) -> Void = { ev in
            if (ev["lane"] as? String) == "t" {
                traj.add(ev)
                chat.fold(ev)
            } else {
                chat.add(ev)
            }
        }

        route(["id": 1, "type": "user", "text": "check status", "lane": "c", "t": 1_700_000_001.0])
        route(["id": 2, "type": "system", "level": "warn", "lane": "t", "quiet": true,
               "text": "cache invalidated: 110k -> 0 cached (110k uncached, 7 min gap)", "t": 1_700_000_002.0])
        route(["id": 3, "type": "system", "level": "warn", "lane": "t",
               "text": "cache invalidated: 88k -> 0 cached (90k uncached, 10 s gap) (transient upstream miss, cache intact)", "t": 1_700_000_003.0])
        route(["id": 4, "type": "system", "lane": "t", "quiet": true,
               "text": "Compacting older context (210k tokens).", "t": 1_700_000_004.0])
        route(["id": 5, "type": "system", "lane": "t",
               "text": "Older context was compacted", "t": 1_700_000_005.0])
        route(["id": 6, "type": "assistant", "text": "All green.", "lane": "c", "re": 1, "turn_id": 1, "t": 1_700_000_006.0])

        let chatFolds = chat.items.filter { if case .fold = $0 { return true }; return false }
        XCTAssertTrue(chatFolds.isEmpty)
        if let last = chat.items.last, case .msg(_, "assistant", "All green.", _, _, _, let anc, _, _, _, _, _, _, _, _) = last {
            XCTAssertNil(anc)
        } else {
            XCTFail("Expected assistant reply without spurious anchor")
        }
        let trajNotes = traj.items.filter { if case .note = $0 { return true }; return false }
        XCTAssertEqual(trajNotes.count, 4)

        // Actionable warnings and errors remain visible in chat.
        route(["id": 7, "type": "system", "level": "warn", "lane": "t",
               "text": "5-hour 80.00% used, resets 14:00", "t": 1_700_000_007.0])
        route(["id": 8, "type": "system", "level": "error", "lane": "c",
               "text": "Turn failed: timeout", "t": 1_700_000_008.0])
        let warnFolds = chat.items.compactMap { item -> String? in
            if case .fold(_, let text, _) = item { return text }
            return nil
        }
        XCTAssertEqual(warnFolds, ["5-hour 80.00% used, resets 14:00"])
        let chatErrorNotes = chat.items.compactMap { item -> String? in
            if case .note(_, let text, "error", _, _) = item { return text }
            return nil
        }
        XCTAssertEqual(chatErrorNotes, ["Turn failed: timeout"])

        // Single-lane worker/side-thread log hides legacy or quiet cache notices while keeping real errors.
        let detail = ChatLog(lane: "c")
        detail.add(["id": 10, "type": "system", "level": "warn",
                    "text": "cache invalidated: 40k -> 0 cached (41k uncached, 30 s gap)", "t": 1_700_000_010.0])
        detail.add(["id": 11, "type": "system", "level": "warn", "quiet": true,
                    "text": "quiet diagnostic", "t": 1_700_000_011.0])
        detail.add(["id": 12, "type": "system", "level": "error",
                    "text": "Turn failed: boom", "t": 1_700_000_012.0])
        let detailNotes = detail.items.compactMap { item -> String? in
            if case .note(_, let text, _, _, _) = item { return text }
            return nil
        }
        XCTAssertEqual(detailNotes, ["Turn failed: boom"])
    }

    func testFileRefAudioHelpers() {
        for (name, ext) in [
            ("render.flac", "flac"), ("mix.MP3", "mp3"), ("voice.wav", "wav"),
            ("clip.m4a", "m4a"), ("stream.aac", "aac"), ("song.ogg", "ogg"),
            ("track.opus", "opus"), ("note.weba", "weba"),
        ] {
            let f = FileRef(id: "abc", name: name, size: 1234, kind: "audio")
            XCTAssertTrue(f.isPlayableAudio, "expected playable audio for \(name)")
            XCTAssertEqual(f.audioExtension, ext)
        }
        for name in ["song.mid", "notes.txt", "archive.zip", ".flac", "noext"] {
            let f = FileRef(id: "abc", name: name, size: 1234, kind: "file")
            XCTAssertFalse(f.isPlayableAudio, "expected non-audio for \(name)")
            XCTAssertNil(f.audioExtension)
        }
        XCTAssertEqual(FileRef.formatAudioTime(0), "0:00")
        XCTAssertEqual(FileRef.formatAudioTime(65.9), "1:05")
        XCTAssertEqual(FileRef.formatAudioTime(3661), "1:01:01")
        XCTAssertEqual(FileRef.formatAudioTime(-5), "0:00")
        XCTAssertEqual(FileRef.formatAudioTime(.nan), "0:00")
    }
}
