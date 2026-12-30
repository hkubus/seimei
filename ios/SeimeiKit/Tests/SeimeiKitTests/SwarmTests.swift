import Foundation
import XCTest

@testable import SeimeiKit

final class SwarmTests: XCTestCase {
    func testSwarmInfoParsesRow() {
        let row: [String: Any] = [
            "id": "abc123", "title": "demo", "goal": "fix the bug", "cwd": "/tmp",
            "status": "running",
            "members": [
                ["worker_id": "w1", "name": "scout-1", "role": "build", "workspace": "worktree",
                 "branch": "swarm-x", "state": "running", "summary": "editing files"],
                ["worker_id": "w2", "name": "fixer", "role": "review", "workspace": "worktree",
                 "branch": "swarm-x", "state": "asking", "summary": ""],
            ],
            "board": [
                ["id": 1, "from": "scout-1", "text": "hello @coordinator", "mentions": ["coordinator"], "ts": 1_700_000_000.0],
            ],
            "hop_count": 3, "max_hops": 24, "timeout_mins": 30,
            "created_at": 1_700_000_000.0, "updated_at": 1_700_000_100.0,
            "cost_usd": 0.42, "tokens": 12345,
        ]
        let s = SwarmInfo(json: row)
        XCTAssertNotNil(s)
        XCTAssertEqual(s?.id, "abc123")
        XCTAssertEqual(s?.title, "demo")
        XCTAssertEqual(s?.status, "running")
        XCTAssertEqual(s?.members.count, 2)
        XCTAssertEqual(s?.members[0].name, "scout-1")
        XCTAssertEqual(s?.members[0].state, "running")
        XCTAssertEqual(s?.members[1].stateText, "asks")
        XCTAssertEqual(s?.board.count, 1)
        XCTAssertEqual(s?.board[0].from, "scout-1")
        XCTAssertEqual(s?.board[0].mentions, ["coordinator"])
        XCTAssertEqual(s?.hopCount, 3)
        XCTAssertEqual(s?.maxHops, 24)
        XCTAssertEqual(s?.timeoutMins, 30)
        XCTAssertEqual(s?.costUsd, 0.42)
        XCTAssertEqual(s?.tokens, 12345)
        XCTAssertEqual(s?.busyCount, 2)
        XCTAssertEqual(s?.hasAsking, true)
        XCTAssertEqual(s?.statusText, "Working")
    }

    func testSwarmInfoAbsentOptionals() {
        let row: [String: Any] = [
            "id": "x", "title": "t", "status": "done",
            "members": [], "board": [],
            "hop_count": 0, "max_hops": 24,
            "created_at": 0.0, "updated_at": 0.0,
        ]
        let s = SwarmInfo(json: row)
        XCTAssertNotNil(s)
        XCTAssertNil(s?.timeoutMins)
        XCTAssertNil(s?.settledAt)
        XCTAssertNil(s?.cappedAt)
        XCTAssertEqual(s?.costUsd, 0.0)
        XCTAssertEqual(s?.statusText, "Settled")
        XCTAssertEqual(s?.busyCount, 0)
        XCTAssertEqual(s?.isActive, false)

        let running = SwarmInfo(json: ["id": "r", "title": "run", "status": "running", "members": [], "board": []])
        XCTAssertEqual(running?.isActive, true)
        let paused = SwarmInfo(json: ["id": "p", "title": "pause", "status": "paused", "members": [], "board": []])
        XCTAssertEqual(paused?.isActive, true)
        let stopped = SwarmInfo(json: ["id": "st", "title": "stop", "status": "stopped", "members": [], "board": []])
        XCTAssertEqual(stopped?.isActive, false)
    }

    func testSwarmInfoRejectsMissingId() {
        XCTAssertNil(SwarmInfo(json: ["title": "no id"]))
        XCTAssertNil(SwarmInfo(json: ["id": ""]))
    }

    func testSwarmEventText() {
        XCTAssertEqual(swarmEventText(event: "created", from: ""), "started")
        XCTAssertEqual(swarmEventText(event: "post", from: "scout-1"), "scout-1 posted")
        XCTAssertEqual(swarmEventText(event: "post", from: ""), "new post")
        XCTAssertEqual(swarmEventText(event: "paused", from: ""), "paused")
        XCTAssertEqual(swarmEventText(event: "done", from: ""), "settled")
        XCTAssertEqual(swarmEventText(event: "closed", from: ""), "closed")
    }

    func testChatLogReducesSwarmEvent() {
        let log = ChatLog(lane: "c")
        log.add(["id": 1, "type": "swarm", "event": "created", "swarm": "abc", "title": "demo", "t": 1_700_000_000.0])
        log.add(["id": 2, "type": "swarm", "event": "post", "swarm": "abc", "title": "demo",
                 "from": "scout-1", "text": "hello", "hop": 1, "t": 1_700_000_001.0])
        // Day divider + created card + post card.
        XCTAssertEqual(log.items.count, 3)
        guard case .swarm(_, let event, let swarmId, let title, _, let from, let hop) = log.items[2] else {
            return XCTFail("Expected swarm card")
        }
        XCTAssertEqual(event, "post")
        XCTAssertEqual(swarmId, "abc")
        XCTAssertEqual(title, "demo")
        XCTAssertEqual(from, "scout-1")
        XCTAssertEqual(hop, 1)
    }

    func testWorkerEventCarriesSwarmFields() {
        let log = ChatLog(lane: "c")
        log.add(["id": 1, "type": "worker", "event": "asking", "name": "scout-1", "worker": "w1",
                 "text": "which file?", "swarm_id": "abc", "swarm_title": "demo", "t": 1_700_000_000.0])
        // Day divider + worker card.
        guard case .worker(_, _, _, _, _, _, _, _, _, let swarmId, let swarmTitle) = log.items.last else {
            return XCTFail("Expected worker card")
        }
        XCTAssertEqual(swarmId, "abc")
        XCTAssertEqual(swarmTitle, "demo")
    }

    func testWorkerInfoParsesSwarmFields() {
        let w = WorkerInfo(json: ["id": "w1", "name": "scout-1", "state": "running",
                                  "swarm_id": "abc", "swarm_title": "demo"])
        XCTAssertNotNil(w)
        XCTAssertEqual(w?.swarmId, "abc")
        XCTAssertEqual(w?.swarmTitle, "demo")
    }

    func testTaskItemParsesSwarmFields() {
        let task = TaskItem(json: ["id": "#1", "title": "fix bug", "state": "open",
                                   "swarm_id": "abc", "swarm_title": "demo"])
        XCTAssertNotNil(task)
        XCTAssertEqual(task?.swarmId, "abc")
        XCTAssertEqual(task?.swarmTitle, "demo")
    }
}
