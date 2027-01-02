import Foundation
import XCTest

@testable import SeimeiKit

final class ChatLogPerformanceTests: XCTestCase {
    func testChatLogToolReplayUpdatesMatchingStepInPlace() {
        let log = ChatLog(lane: "c")
        for i in 0..<150 {
            log.add([
                "id": i + 2, "type": "tool", "tool_id": "tool\(i)",
                "name": "Bash", "summary": "step \(i)", "turn_id": 1,
                "t": Double(100 + i),
            ])
        }
        log.add([
            "id": 500, "type": "tool_result", "tool_id": "tool75",
            "text": "out 75", "error": false, "turn_id": 1, "t": 300.0,
        ])
        guard let activity = log.items.first(where: {
            if case .activity = $0 { return true }
            return false
        }), case .activity(_, let steps) = activity else {
            return XCTFail("Expected activity item")
        }
        XCTAssertEqual(steps.count, 150)
        guard case .tool(let hit) = steps[75] else {
            return XCTFail("Expected tool step 75")
        }
        XCTAssertEqual(hit.id, "tool75")
        XCTAssertFalse(hit.running)
        XCTAssertEqual(hit.out, "out 75")
        guard case .tool(let untouched) = steps[74] else {
            return XCTFail("Expected tool step 74")
        }
        XCTAssertTrue(untouched.running)
        XCTAssertEqual(untouched.out, "")
    }

    func testChatLogLinearReplayCompactsEveryTurnAndRevision() {
        let log = ChatLog(lane: "c", compactTurns: true)
        var rev = log.revision
        log.add(["id": 1, "type": "user", "text": "start", "t": 1.0])
        XCTAssertGreaterThan(log.revision, rev)

        rev = log.revision
        log.add(["id": 1, "type": "user", "text": "start", "t": 1.0])
        XCTAssertEqual(log.revision, rev, "Duplicate event id must not bump revision")

        var nextId: Int64 = 2
        for turn in 1...40 {
            let base = nextId
            let turnId = Int64(turn)
            log.add(["id": base, "type": "user", "text": "task \(turn)", "t": Double(base)])
            log.add([
                "id": base + 1, "type": "tool", "tool_id": "t\(turn)",
                "name": "Bash", "summary": "run \(turn)", "turn_id": turnId, "t": Double(base + 1),
            ])
            log.add([
                "id": base + 2, "type": "tool_result", "tool_id": "t\(turn)",
                "text": "ok", "error": false, "turn_id": turnId, "t": Double(base + 2),
            ])
            log.add([
                "id": base + 3, "type": "assistant", "text": "done \(turn)",
                "re": base, "turn_id": turnId, "t": Double(base + 3),
            ])
            log.add([
                "id": base + 4, "type": "turn_done", "turn_id": turnId,
                "final_id": base + 3, "steps": 1, "tools": 1, "duration": 3.0,
                "t": Double(base + 3),
            ])
            nextId = base + 5
        }

        let users = log.items.filter {
            if case .msg(_, "user", _, _, _, _, _, _, _, _, _, _, _, _, _) = $0 { return true }
            return false
        }
        XCTAssertEqual(users.count, 41)
        guard let last = log.items.last,
              case .msg(_, "assistant", let text, _, _, _, _, _, _, _, _, _, _, let trace, _) = last else {
            return XCTFail("Expected final assistant reply")
        }
        XCTAssertEqual(text, "done 40")
        XCTAssertEqual(trace?.steps, 1)
        XCTAssertEqual(trace?.items.count, 1)
        XCTAssertGreaterThan(log.revision, rev)
    }

    func testChatLogWaitingApprovalsIncremental() {
        let log = ChatLog(lane: "c")
        XCTAssertEqual(log.waitingApprovals, 0)
        log.add([
            "id": 1, "type": "approval", "aid": "a1", "who": "seimei",
            "action": "run", "target": "run", "detail": "ls", "t": 10.0,
        ])
        XCTAssertEqual(log.waitingApprovals, 1)
        log.add([
            "id": 2, "type": "approval", "aid": "a1", "who": "seimei",
            "action": "run", "target": "run", "detail": "ls", "t": 11.0,
        ])
        XCTAssertEqual(log.waitingApprovals, 1)
        log.add(["id": 3, "type": "approval_done", "aid": "a1", "outcome": "approved", "t": 12.0])
        XCTAssertEqual(log.waitingApprovals, 0)
        log.add(["id": 4, "type": "approval_done", "aid": "a1", "outcome": "approved", "t": 13.0])
        XCTAssertEqual(log.waitingApprovals, 0)
    }
}
