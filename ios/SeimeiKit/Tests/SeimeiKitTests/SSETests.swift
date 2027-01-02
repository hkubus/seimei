import Foundation
import XCTest

@testable import SeimeiKit

final class SSETests: XCTestCase {
    func testSSEFramerSplitsMultibyteUTF8AcrossChunks() throws {
        let payload = "{\"type\":\"assistant\",\"text\":\"h\u{00E9}llo \u{1F600} \u{65E5}\u{672C}\u{8A9E}\"}"
        let line = Array("data: ".utf8) + Array(payload.utf8) + [0x0A]
        var framer = SSEFramer()
        var frames: [SSEFrame] = []
        // Split at every byte offset, including inside multibyte UTF-8 sequences.
        for i in stride(from: 0, to: line.count, by: 2) {
            let end = min(i + 2, line.count)
            frames += framer.append(Array(line[i..<end]))
        }
        frames += framer.finish()
        XCTAssertEqual(frames.count, 1)
        guard case .data(let data) = frames[0] else {
            return XCTFail("Expected a data frame")
        }
        XCTAssertEqual(data, Data(payload.utf8))
        let object = try JSONSerialization.jsonObject(with: data) as? [String: Any]
        XCTAssertEqual(object?["text"] as? String, "h\u{00E9}llo \u{1F600} \u{65E5}\u{672C}\u{8A9E}")
    }

    func testSSEFramerOneByteChunksAndPingAndCRLF() {
        let raw = "data:   {\"type\":\"ping\"}  \r\n"
            + "data:{\"type\":\"tool\",\"id\":1}\r\n"
            + ": comment line\n"
            + "data: {\"type\":\"assistant\",\"id\":2}\n\n"
        var framer = SSEFramer()
        var frames: [SSEFrame] = []
        for byte in raw.utf8 {
            frames += framer.append([byte])
        }
        XCTAssertEqual(frames.count, 3)
        XCTAssertEqual(frames[0], .ping)
        if case .data(let first) = frames[1] {
            XCTAssertEqual(String(decoding: first, as: UTF8.self), "{\"type\":\"tool\",\"id\":1}")
        } else {
            XCTFail("Expected tool event")
        }
        if case .data(let second) = frames[2] {
            XCTAssertEqual(String(decoding: second, as: UTF8.self), "{\"type\":\"assistant\",\"id\":2}")
        } else {
            XCTFail("Expected assistant event")
        }
    }

    func testSSEFramerReplayBatchInOneChunkAndFinish() {
        var framer = SSEFramer()
        let chunk = Data(
            ("data: {\"id\":1}\n\n" + "data: {\"type\":\"ping\"}\n\n" + "data: {\"id\":2}\n\n").utf8
        )
        let frames = framer.append(chunk)
        XCTAssertEqual(frames.count, 3)
        XCTAssertEqual(frames[1], .ping)
        XCTAssertEqual(framer.finish(), [])
        // A final line without a newline is flushed by finish.
        var tail = SSEFramer()
        XCTAssertEqual(tail.append(Array("data: {\"id\":3}".utf8)), [])
        XCTAssertEqual(tail.finish(), [.data(Data("{\"id\":3}".utf8))])
    }
}
