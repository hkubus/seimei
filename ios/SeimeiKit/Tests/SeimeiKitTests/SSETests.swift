import Foundation
import XCTest

#if canImport(FoundationNetworking)
import FoundationNetworking
#endif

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

    func testSSEFramerFramesResetEventWithIdZero() throws {
        var framer = SSEFramer()
        let raw = "id: 0\ndata: {\"type\":\"reset\"}\n\nid: 1\ndata: {\"id\":1,\"type\":\"user\",\"text\":\"hi\"}\n\n"
        let frames = framer.append(Data(raw.utf8)) + framer.finish()
        XCTAssertEqual(frames.count, 2)
        guard case .data(let resetData) = frames[0] else {
            return XCTFail("Expected reset data frame")
        }
        let resetObj = try JSONSerialization.jsonObject(with: resetData) as? [String: Any]
        XCTAssertEqual(resetObj?["type"] as? String, "reset")
        guard case .data(let evData) = frames[1] else {
            return XCTFail("Expected event data frame")
        }
        let evObj = try JSONSerialization.jsonObject(with: evData) as? [String: Any]
        XCTAssertEqual((evObj?["id"] as? NSNumber)?.int64Value, 1)
    }

    func testSSEFramerShrinksOvergrownBufferAfterLargeFrame() {
        var framer = SSEFramer()
        let hugeText = String(repeating: "a", count: 120_000)
        let hugeLine = Data("data: {\"type\":\"assistant\",\"text\":\"\(hugeText)\"}\n".utf8)
        let frames = framer.append(hugeLine)
        XCTAssertEqual(frames.count, 1)
        XCTAssertLessThanOrEqual(framer.bufferCapacity, SSEFramer.maxRetainedBufferCapacity)

        // Normal lines below the cap still retain capacity across frames.
        let smallLine = Data("data: {\"type\":\"assistant\",\"text\":\"ok\"}\n".utf8)
        _ = framer.append(smallLine)
        XCTAssertGreaterThan(framer.bufferCapacity, 0)
        XCTAssertLessThanOrEqual(framer.bufferCapacity, SSEFramer.maxRetainedBufferCapacity)
    }

    // MARK: - SSEChunkReader

    private func makeMockSession() -> URLSession {
        let config = URLSessionConfiguration.ephemeral
        config.protocolClasses = [MockURLProtocol.self]
        return URLSession(configuration: config)
    }

    private func streamRequest(_ path: String = "stream") -> URLRequest {
        var request = URLRequest(url: URL(string: "https://example.invalid/\(path)")!)
        request.timeoutInterval = 5
        return request
    }

    func testSSEChunkReaderStreamsThroughInjectedSession() async throws {
        MockURLProtocol.setHandler { proto in
            let response = HTTPURLResponse(
                url: proto.request.url!, statusCode: 200, httpVersion: "HTTP/1.1",
                headerFields: ["Content-Type": "text/event-stream"]
            )!
            proto.client?.urlProtocol(proto, didReceive: response, cacheStoragePolicy: .notAllowed)
            proto.client?.urlProtocol(proto, didLoad: Data("data: {\"id\":1}\n\n".utf8))
            proto.client?.urlProtocol(proto, didLoad: Data("data: {\"id\":2}\n\n".utf8))
            proto.client?.urlProtocolDidFinishLoading(proto)
        }
        let reader = SSEChunkReader(session: makeMockSession())
        let chunks = try await reader.open(streamRequest())
        var received = Data()
        for try await chunk in chunks {
            received.append(chunk)
        }
        XCTAssertEqual(
            String(decoding: received, as: UTF8.self),
            "data: {\"id\":1}\n\ndata: {\"id\":2}\n\n"
        )
    }

    func testSSEChunkReaderFastFailSurfacesURLError() async {
        MockURLProtocol.setHandler { proto in
            proto.client?.urlProtocol(proto, didFailWithError: URLError(.cannotConnectToHost))
        }
        let reader = SSEChunkReader(session: makeMockSession())
        do {
            _ = try await reader.open(streamRequest("fast-fail"))
            XCTFail("Expected open to throw")
        } catch let error as URLError {
            XCTAssertEqual(error.code, .cannotConnectToHost)
        } catch {
            XCTFail("Expected URLError, got \(error)")
        }
    }

    func testSSEChunkReaderEarlyCancellationThrowsCancellationError() async {
        MockURLProtocol.setHandler { _ in
            // Never respond: open stays suspended until cancellation.
        }
        let reader = SSEChunkReader(session: makeMockSession())
        let immediateReq = streamRequest("immediate-cancel")
        let immediate = Task {
            try await reader.open(immediateReq)
        }
        immediate.cancel()
        do {
            _ = try await immediate.value
            XCTFail("Expected immediate cancellation to throw")
        } catch is CancellationError {
            // Expected.
        } catch {
            XCTFail("Expected CancellationError, got \(error)")
        }

        let waitingReq = streamRequest("waiting-cancel")
        let waiting = Task {
            try await reader.open(waitingReq)
        }
        try? await Task.sleep(nanoseconds: 50_000_000)
        waiting.cancel()
        do {
            _ = try await waiting.value
            XCTFail("Expected waiting cancellation to throw")
        } catch is CancellationError {
            // Expected.
        } catch {
            XCTFail("Expected CancellationError, got \(error)")
        }
    }

    func testSSEChunkReaderNonHTTPResponseFailsWithNoAnswer() async {
        MockURLProtocol.setHandler { proto in
            let response = URLResponse(
                url: proto.request.url!, mimeType: nil, expectedContentLength: 0, textEncodingName: nil
            )
            proto.client?.urlProtocol(proto, didReceive: response, cacheStoragePolicy: .notAllowed)
            proto.client?.urlProtocolDidFinishLoading(proto)
        }
        let reader = SSEChunkReader(session: makeMockSession())
        do {
            _ = try await reader.open(streamRequest("non-http"))
            XCTFail("Expected open to throw")
        } catch let error as ApiError {
            XCTAssertEqual(error, ApiError.network("No answer"))
        } catch {
            XCTFail("Expected ApiError.network, got \(error)")
        }
    }
}

private final class MockURLProtocol: URLProtocol {
    private static let lock = NSLock()
    private nonisolated(unsafe) static var handler: (@Sendable (URLProtocol) -> Void)?

    static func setHandler(_ handler: @escaping @Sendable (URLProtocol) -> Void) {
        lock.lock()
        self.handler = handler
        lock.unlock()
    }

    private static func currentHandler() -> (@Sendable (URLProtocol) -> Void)? {
        lock.lock()
        defer { lock.unlock() }
        return handler
    }

    override class func canInit(with request: URLRequest) -> Bool { true }
    override class func canonicalRequest(for request: URLRequest) -> URLRequest { request }

    override func startLoading() {
        Self.currentHandler()?(self)
    }

    override func stopLoading() {}
}
