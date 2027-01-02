import Foundation

/// Bounded cache for parsed Markdown blocks with incremental prefix reuse for live streams.
public final class MarkdownBlockStore: @unchecked Sendable {
    private final class Box: NSObject {
        let blocks: [MarkdownBlock]

        init(_ blocks: [MarkdownBlock]) {
            self.blocks = blocks
        }
    }

    private struct LiveState {
        var source: String
        var sourceUTF8Count: Int
        var frozenBlocks: [MarkdownBlock]
        var pending: String
        var scannedUTF8: Int
        var stableEnd: Int
        var fence: String?
        var mathClose: String?
        var blocks: [MarkdownBlock]
    }

    private static let maxCachedStaticUTF8 = 131_072

    private let lock = NSLock()
    private let staticCache = NSCache<NSString, Box>()
    private var liveStates: [String: LiveState] = [:]
    private var liveOrder: [String] = []
    private let liveLimit: Int
    private var parseCountStorage = 0

    public init(staticCountLimit: Int = 256, staticCostLimit: Int = 8 * 1024 * 1024, liveLimit: Int = 8) {
        staticCache.countLimit = staticCountLimit
        staticCache.totalCostLimit = staticCostLimit
        self.liveLimit = liveLimit
    }

    /// Purges all cached static and live parse state (for memory warnings, backgrounding, or logout).
    public func clear() {
        lock.lock()
        defer { lock.unlock() }
        staticCache.removeAllObjects()
        liveStates.removeAll()
        liveOrder.removeAll()
    }

    /// Drops cached incremental state for one finished live stream, or all live streams when `key` is nil.
    public func clearLive(key: String? = nil) {
        lock.lock()
        defer { lock.unlock() }
        if let key {
            liveStates.removeValue(forKey: key)
            liveOrder.removeAll { $0 == key }
        } else {
            liveStates.removeAll()
            liveOrder.removeAll()
        }
    }

    /// Number of parser calls made by this store, for cache behavior tests.
    public var parseCount: Int {
        lock.lock()
        defer { lock.unlock() }
        return parseCountStorage
    }

    /// Parses static messages from a bounded cache; live streams freeze completed blocks and reparse only the tail.
    public func blocks(for text: String, live: Bool = false, key: String = "live") -> [MarkdownBlock] {
        lock.lock()
        defer { lock.unlock() }
        if !live {
            let cacheKey = text as NSString
            if let hit = staticCache.object(forKey: cacheKey) {
                return hit.blocks
            }
            let parsed = parse(text, live: false)
            let utf8Bytes = text.utf8.count
            if utf8Bytes <= Self.maxCachedStaticUTF8 {
                let cost = max(1, utf8Bytes * 2 + parsed.count * 128)
                staticCache.setObject(Box(parsed), forKey: cacheKey, cost: cost)
            }
            return parsed
        }
        return liveBlocksLocked(for: text, key: key)
    }

    private func parse(_ text: String, live: Bool) -> [MarkdownBlock] {
        parseCountStorage += 1
        return MarkdownParser.parse(text, live: live)
    }

    private func liveBlocksLocked(for text: String, key: String) -> [MarkdownBlock] {
        var state: LiveState
        if let existing = liveStates[key] {
            if text == existing.source {
                return existing.blocks
            }
            let utf8 = text.utf8
            if existing.sourceUTF8Count <= utf8.count,
               utf8.starts(with: existing.source.utf8) {
                state = existing
                let start = utf8.index(utf8.startIndex, offsetBy: existing.sourceUTF8Count)
                state.source = text
                state.sourceUTF8Count = utf8.count
                state.pending += String(decoding: utf8[start...], as: UTF8.self)
            } else {
                state = freshState(for: text)
            }
        } else {
            state = freshState(for: text)
        }
        scan(&state)
        if state.stableEnd > 0 {
            let utf8 = state.pending.utf8
            let cut = utf8.index(utf8.startIndex, offsetBy: state.stableEnd)
            let stableText = String(decoding: utf8[..<cut], as: UTF8.self)
            state.frozenBlocks += parse(stableText, live: false)
            state.pending = String(decoding: utf8[cut...], as: UTF8.self)
            state.scannedUTF8 -= state.stableEnd
            state.stableEnd = 0
        }
        let tail = state.pending.isEmpty ? [] : parse(state.pending, live: true)
        state.blocks = state.frozenBlocks + tail
        liveStates[key] = state
        liveOrder.removeAll { $0 == key }
        liveOrder.append(key)
        while liveOrder.count > liveLimit {
            liveStates.removeValue(forKey: liveOrder.removeFirst())
        }
        return state.blocks
    }

    private func freshState(for text: String) -> LiveState {
        LiveState(
            source: text,
            sourceUTF8Count: text.utf8.count,
            frozenBlocks: [],
            pending: text,
            scannedUTF8: 0,
            stableEnd: 0,
            fence: nil,
            mathClose: nil,
            blocks: []
        )
    }

    private func scan(_ state: inout LiveState) {
        let fresh: [UInt8] = {
            let view = state.pending.utf8
            guard state.scannedUTF8 < view.count else { return [] }
            let start = view.index(view.startIndex, offsetBy: state.scannedUTF8)
            return Array(view[start...])
        }()
        guard !fresh.isEmpty else { return }
        let baseOffset = state.scannedUTF8
        var lineStart = 0
        var consumed = 0
        var i = 0
        while i < fresh.count {
            if fresh[i] == 0x0A {
                let line = String(decoding: fresh[lineStart..<i], as: UTF8.self)
                processLine(line, state: &state, lineEndOffset: baseOffset + i + 1)
                consumed = i + 1
                lineStart = i + 1
            }
            i += 1
        }
        state.scannedUTF8 += consumed
    }

    private func processLine(_ rawLine: String, state: inout LiveState, lineEndOffset: Int) {
        var line = rawLine
        if line.hasSuffix("\r") { line.removeLast() }
        let trimmed = line.trimmingCharacters(in: .whitespaces)
        if let fence = state.fence {
            if trimmed.hasPrefix(fence) { state.fence = nil }
            return
        }
        if let close = state.mathClose {
            if line.contains(close) { state.mathClose = nil }
            return
        }
        if trimmed.hasPrefix("```") || trimmed.hasPrefix("~~~") {
            state.fence = String(trimmed.prefix(3))
            return
        }
        if trimmed.hasPrefix("$$") || trimmed.hasPrefix("\\[") {
            let close = trimmed.hasPrefix("$$") ? "$$" : "\\]"
            let after = String(trimmed.dropFirst(2))
            if after.isEmpty || after.range(of: close) == nil {
                state.mathClose = close
            }
            return
        }
        if trimmed.isEmpty {
            state.stableEnd = lineEndOffset
        }
    }
}
