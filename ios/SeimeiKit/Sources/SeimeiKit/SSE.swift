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
    /// Buffers larger than this are released after a frame completes so one large snapshot does not pin peak memory.
    static let maxRetainedBufferCapacity = 65_536

    private var buffer: [UInt8] = []

    public init() {}

    var bufferCapacity: Int { buffer.capacity }

    private mutating func resetBuffer() {
        buffer.removeAll(keepingCapacity: buffer.capacity <= Self.maxRetainedBufferCapacity)
    }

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
                    resetBuffer()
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
                resetBuffer()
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
        resetBuffer()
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
    private let session: URLSession
    private var continuation: AsyncThrowingStream<Data, Error>.Continuation?
    private var responseWaiter: CheckedContinuation<HTTPURLResponse, Error>?
    private var response: HTTPURLResponse?
    private var failure: Error?
    private var task: URLSessionDataTask?
    private var ownedSession: URLSession?
    private var completed = false
    private var keepAlive: SSEChunkReader?

    init(session: URLSession) {
        self.session = session
        super.init()
    }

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
        #if canImport(FoundationNetworking)
        // FoundationNetworking ignores URLSessionTask.delegate, so wire the delegate to a
        // session that keeps the injected session's configuration and protocol classes.
        let transport = URLSession(configuration: session.configuration, delegate: self, delegateQueue: nil)
        let task = transport.dataTask(with: request)
        withLock {
            self.ownedSession = transport
            self.task = task
            self.keepAlive = self
        }
        #else
        let task = session.dataTask(with: request)
        task.delegate = self
        withLock {
            self.task = task
            self.keepAlive = self
        }
        #endif
        let http: HTTPURLResponse
        do {
            http = try await withTaskCancellationHandler {
                try await withCheckedThrowingContinuation { waiter in
                    lock.lock()
                    if Task.isCancelled {
                        let error = failure ?? CancellationError()
                        if failure == nil { failure = error }
                        completed = true
                        lock.unlock()
                        waiter.resume(throwing: error)
                        return
                    }
                    if let response {
                        lock.unlock()
                        waiter.resume(returning: response)
                        return
                    }
                    if let failure {
                        lock.unlock()
                        waiter.resume(throwing: failure)
                        return
                    }
                    if completed {
                        let error = failure ?? ApiError.network("No answer")
                        lock.unlock()
                        waiter.resume(throwing: error)
                        return
                    }
                    responseWaiter = waiter
                    task.resume()
                    lock.unlock()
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
        let owned = ownedSession
        self.task = nil
        self.ownedSession = nil
        let hasLiveWaiters = responseWaiter != nil || continuation != nil
        completed = true
        if failure == nil, hasLiveWaiters { failure = CancellationError() }
        let error = failure
        let waiter = responseWaiter
        let cont = continuation
        responseWaiter = nil
        continuation = nil
        keepAlive = nil
        lock.unlock()
        task?.cancel()
        owned?.invalidateAndCancel()
        waiter?.resume(throwing: error ?? CancellationError())
        cont?.finish(throwing: error)
    }

    func urlSession(
        _ session: URLSession,
        dataTask: URLSessionDataTask,
        didReceive response: URLResponse,
        completionHandler: @escaping (URLSession.ResponseDisposition) -> Void
    ) {
        guard let http = response as? HTTPURLResponse else {
            let error = ApiError.network("No answer")
            lock.lock()
            if failure == nil { failure = error }
            let resolved = failure ?? error
            let waiter = responseWaiter
            let cont = continuation
            let owned = ownedSession
            responseWaiter = nil
            continuation = nil
            ownedSession = nil
            completed = true
            keepAlive = nil
            self.task = nil
            lock.unlock()
            completionHandler(.cancel)
            owned?.invalidateAndCancel()
            waiter?.resume(throwing: resolved)
            cont?.finish(throwing: resolved)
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
        let cont = completed ? nil : continuation
        lock.unlock()
        cont?.yield(data)
    }

    func urlSession(_ session: URLSession, task: URLSessionTask, didCompleteWithError error: Error?) {
        lock.lock()
        completed = true
        let waiter = responseWaiter
        let cont = continuation
        let owned = ownedSession
        responseWaiter = nil
        continuation = nil
        ownedSession = nil
        self.task = nil
        keepAlive = nil
        let storedResponse = response
        var finalError = failure
        if let error, finalError == nil {
            if let urlError = error as? URLError, urlError.code == .cancelled {
                finalError = CancellationError()
            } else {
                finalError = error
            }
            failure = finalError
        }
        if finalError == nil, storedResponse == nil {
            finalError = ApiError.network("No answer")
            failure = finalError
        }
        lock.unlock()
        if let finalError {
            waiter?.resume(throwing: finalError)
            cont?.finish(throwing: finalError)
        } else if let storedResponse {
            waiter?.resume(returning: storedResponse)
            cont?.finish()
        }
        owned?.finishTasksAndInvalidate()
    }
}
