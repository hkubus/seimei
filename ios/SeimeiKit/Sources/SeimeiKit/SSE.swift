import Foundation

#if canImport(FoundationNetworking)
import FoundationNetworking
#endif

/// One framed line from the server's event stream.
public enum SSEFrame: Equatable, Sendable {
    /// A `data:` payload ready for JSON decoding.
    case data(Data)
    /// A keepalive ping, matched on the raw bytes before JSON decoding.
    case ping
}

/// Incremental byte-level framer for the server's `data:` SSE lines.
public struct SSEFramer: Sendable {
    private static let dataPrefix: [UInt8] = Array("data:".utf8)
    private static let pingPayload: [UInt8] = Array(#"{"type":"ping"}"#.utf8)

    private var buffer: [UInt8] = []

    public init() {}

    /// Appends raw bytes and returns every completed line's frame in order.
    public mutating func append(_ chunk: Data) -> [SSEFrame] {
        chunk.withUnsafeBytes { raw in
            let bytes = raw.bindMemory(to: UInt8.self)
            var frames: [SSEFrame] = []
            var lineStart = 0
            for i in 0..<bytes.count {
                if bytes[i] == 0x0A {
                    let end = buffer.count + (i - lineStart)
                    buffer.append(contentsOf: bytes[lineStart..<i])
                    if let frame = Self.frame(from: buffer, end: end) {
                        frames.append(frame)
                    }
                    buffer.removeAll(keepingCapacity: true)
                    lineStart = i + 1
                }
            }
            if lineStart < bytes.count {
                buffer.append(contentsOf: bytes[lineStart..<bytes.count])
            }
            return frames
        }
    }

    /// Appends raw bytes and returns every completed line's frame in order.
    public mutating func append(_ chunk: [UInt8]) -> [SSEFrame] {
        var frames: [SSEFrame] = []
        for byte in chunk {
            if byte == 0x0A {
                if let frame = Self.frame(from: buffer, end: buffer.count) {
                    frames.append(frame)
                }
                buffer.removeAll(keepingCapacity: true)
            } else {
                buffer.append(byte)
            }
        }
        return frames
    }

    /// Flushes a final unterminated line at end of stream.
    public mutating func finish() -> [SSEFrame] {
        guard !buffer.isEmpty else { return [] }
        let end = buffer.count
        let frame = Self.frame(from: buffer, end: end)
        buffer.removeAll(keepingCapacity: true)
        return frame.map { [$0] } ?? []
    }

    /// Frames one line ending at `end` (exclusive), ignoring the trailing `\n` and `\r`.
    private static func frame(from line: [UInt8], end: Int) -> SSEFrame? {
        guard end >= dataPrefix.count else { return nil }
        for i in 0..<dataPrefix.count where line[i] != dataPrefix[i] {
            return nil
        }
        var start = dataPrefix.count
        var stop = end
        while start < stop && isTrimmedSpace(line[start]) { start += 1 }
        while stop > start && (line[stop - 1] == 0x0D || isTrimmedSpace(line[stop - 1])) { stop -= 1 }
        guard start < stop else { return nil }
        if stop - start == pingPayload.count && zip(line[start..<stop], pingPayload).allSatisfy({ $0 == $1 }) {
            return .ping
        }
        return .data(Data(line[start..<stop]))
    }

    private static func isTrimmedSpace(_ byte: UInt8) -> Bool {
        byte == 0x20 || byte == 0x09
    }
}

/// Bridges `URLSession` data callbacks into an async stream of byte chunks.
final class SSEChunkReader: NSObject, URLSessionDataDelegate, @unchecked Sendable {
    private let lock = NSLock()
    private var continuation: AsyncThrowingStream<Data, Error>.Continuation?
    private var responseWaiter: CheckedContinuation<HTTPURLResponse, Error>?
    private var response: HTTPURLResponse?
    private var session: URLSession?
    private var task: URLSessionDataTask?
    private var finished = false

    private func withLock<T>(_ body: () -> T) -> T {
        lock.lock()
        defer { lock.unlock() }
        return body()
    }

    func open(_ request: URLRequest) async throws -> AsyncThrowingStream<Data, Error> {
        let stream = AsyncThrowingStream<Data, Error> { continuation in
            lock.lock()
            self.continuation = continuation
            lock.unlock()
            continuation.onTermination = { [weak self] _ in self?.cancel() }
        }
        let config = URLSessionConfiguration.ephemeral
        config.urlCache = nil
        config.requestCachePolicy = .reloadIgnoringLocalCacheData
        config.timeoutIntervalForRequest = request.timeoutInterval > 0 ? request.timeoutInterval : 45
        let session = URLSession(configuration: config, delegate: self, delegateQueue: nil)
        let task = session.dataTask(with: request)
        withLock {
            self.session = session
            self.task = task
        }
        task.resume()
        let http: HTTPURLResponse
        do {
            http = try await withTaskCancellationHandler {
                try await withCheckedThrowingContinuation { waiter in
                    lock.lock()
                    if let response {
                        lock.unlock()
                        waiter.resume(returning: response)
                    } else if finished {
                        lock.unlock()
                        waiter.resume(throwing: ApiError.network("No answer"))
                    } else {
                        responseWaiter = waiter
                        lock.unlock()
                    }
                }
            } onCancel: {
                self.cancel()
            }
        } catch {
            cancel()
            throw error
        }
        guard (200..<300).contains(http.statusCode) else {
            cancel()
            throw ApiError.of(status: http.statusCode, body: Data())
        }
        return stream
    }

    private func cancel() {
        lock.lock()
        let task = self.task
        let session = self.session
        let waiter = responseWaiter
        let cont = continuation
        responseWaiter = nil
        continuation = nil
        finished = true
        self.task = nil
        self.session = nil
        lock.unlock()
        task?.cancel()
        waiter?.resume(throwing: CancellationError())
        cont?.finish()
        session?.invalidateAndCancel()
    }

    func urlSession(
        _ session: URLSession,
        dataTask: URLSessionDataTask,
        didReceive response: URLResponse,
        completionHandler: @escaping (URLSession.ResponseDisposition) -> Void
    ) {
        guard let http = response as? HTTPURLResponse else {
            completionHandler(.cancel)
            return
        }
        lock.lock()
        self.response = http
        let waiter = responseWaiter
        responseWaiter = nil
        lock.unlock()
        completionHandler(.allow)
        waiter?.resume(returning: http)
    }

    func urlSession(_ session: URLSession, dataTask: URLSessionDataTask, didReceive data: Data) {
        lock.lock()
        let cont = finished ? nil : continuation
        lock.unlock()
        cont?.yield(data)
    }

    func urlSession(_ session: URLSession, task: URLSessionTask, didCompleteWithError error: Error?) {
        lock.lock()
        finished = true
        let waiter = responseWaiter
        let cont = continuation
        let storedResponse = response
        let storedSession = self.session
        responseWaiter = nil
        continuation = nil
        self.session = nil
        self.task = nil
        lock.unlock()
        if let error {
            let mapped: Error
            if let urlError = error as? URLError, urlError.code == .cancelled {
                mapped = CancellationError()
            } else {
                mapped = ApiError.network(error.localizedDescription)
            }
            waiter?.resume(throwing: mapped)
            cont?.finish(throwing: mapped)
        } else if let storedResponse {
            waiter?.resume(returning: storedResponse)
            cont?.finish()
        } else {
            let failure = ApiError.network("No answer")
            waiter?.resume(throwing: failure)
            cont?.finish(throwing: failure)
        }
        storedSession?.finishTasksAndInvalidate()
    }
}
