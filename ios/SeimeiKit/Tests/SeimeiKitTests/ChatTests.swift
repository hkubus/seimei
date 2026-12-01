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
        if case .approval(_, let aid, _, _, _, _, _, let outcome, _, _, _, _, _) = log.items[3] {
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
        guard case .approval(_, _, _, _, _, _, _, _, _, _, _, _, let secret) = log.items.first else {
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
        ])
        XCTAssertEqual(idle?.busy, false)
        XCTAssertEqual(idle?.unreadCount, 0)
        XCTAssertEqual(idle?.unread, false)
    }
}
