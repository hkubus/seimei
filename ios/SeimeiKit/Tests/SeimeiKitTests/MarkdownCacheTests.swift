import Foundation
import XCTest

@testable import SeimeiKit

final class MarkdownCacheTests: XCTestCase {
    func testMarkdownBlockStoreLivePrefixMatchesFullParse() {
        let store = MarkdownBlockStore()
        let pieces = [
            "# Title\n\n",
            "First paragraph with **bold** text.\n\n",
            "```swift\nlet a = 1\n\nlet b = 2\n```\n\n",
            "$$\\alpha +\n\n\\beta$$\n\n",
            "- one\n- two\n\n",
            "Tail paragraph that ",
            "grows over frames ",
            "until the end.",
        ]
        var text = ""
        for piece in pieces {
            text += piece
            let live = store.blocks(for: text, live: true, key: "stream-1")
            XCTAssertEqual(live, MarkdownParser.parse(text, live: true), "Mismatch at: \(text)")
        }
        // Re-sending the exact same live text is a cache hit.
        let before = store.parseCount
        XCTAssertEqual(store.blocks(for: text, live: true, key: "stream-1"), MarkdownParser.parse(text, live: true))
        XCTAssertEqual(store.parseCount, before)
    }

    func testMarkdownBlockStoreLiveDoesNotEvictStaticCache() {
        let store = MarkdownBlockStore()
        let staticText = "# Static\n\nCached paragraph."
        let before = store.parseCount
        let first = store.blocks(for: staticText, live: false)
        XCTAssertEqual(store.parseCount, before + 1)
        XCTAssertEqual(store.blocks(for: staticText, live: false), first)
        XCTAssertEqual(store.parseCount, before + 1)

        var streaming = ""
        for i in 0..<300 {
            streaming += "line \(i) with `code` and $\\alpha$\n\n"
            _ = store.blocks(for: streaming, live: true, key: "stream-2")
        }
        let afterLive = store.parseCount
        XCTAssertEqual(store.blocks(for: staticText, live: false), first)
        XCTAssertEqual(store.parseCount, afterLive, "Live streaming must not evict static cache entries")
    }

    func testInlineMathCacheAndUnmatchedBackticks() {
        let input = "Use `$HOME` and $\\alpha + \\beta$ and \\(\\pi\\) with ``$a + $b``."
        let expected = "Use `$HOME` and \u{03B1} + \u{03B2} and \u{03C0} with ``$a + $b``."
        MarkdownParser.inlineMathCache.resetCount()
        let first = MarkdownParser.replaceInlineMath(input)
        XCTAssertEqual(first, expected)
        XCTAssertEqual(MarkdownParser.inlineMathCache.computeCount, 1)
        let second = MarkdownParser.replaceInlineMath(input)
        XCTAssertEqual(second, expected)
        XCTAssertEqual(MarkdownParser.inlineMathCache.computeCount, 1, "Repeated inline math input should hit the cache")

        // Unmatched backticks stay literal and still allow math after them to render.
        let unmatched = "```unclosed $\\alpha$"
        XCTAssertEqual(MarkdownParser.replaceInlineMath(unmatched), "```unclosed \u{03B1}")
        XCTAssertEqual(MarkdownParser.prettifyTex("\\sum \\leq \\infty"), "\u{2211} \u{2264} \u{221E}")

        // Uncached mode skips inserting transient live tails while keeping static entries warm.
        MarkdownParser.inlineMathCache.resetCount()
        let transient = "Transient live tail $\\beta$"
        XCTAssertEqual(MarkdownParser.replaceInlineMath(transient, cache: false), "Transient live tail \u{03B2}")
        XCTAssertEqual(MarkdownParser.replaceInlineMath(transient, cache: false), "Transient live tail \u{03B2}")
        XCTAssertEqual(MarkdownParser.inlineMathCache.computeCount, 2)
        XCTAssertEqual(MarkdownParser.replaceInlineMath(input, cache: true), expected)
        XCTAssertEqual(MarkdownParser.inlineMathCache.computeCount, 2)

        MarkdownParser.clearInlineMathCache()
        XCTAssertEqual(MarkdownParser.replaceInlineMath(input, cache: true), expected)
        XCTAssertEqual(MarkdownParser.inlineMathCache.computeCount, 3)
    }

    func testMarkdownBlockStoreClearPurgesStaticAndLiveEntries() {
        let store = MarkdownBlockStore(staticCountLimit: 16, staticCostLimit: 4096)
        let text = "# Heading\n\nBody paragraph."
        _ = store.blocks(for: text, live: false)
        _ = store.blocks(for: "live stream\n\ntail", live: true, key: "s1")
        let beforeClear = store.parseCount
        _ = store.blocks(for: text, live: false)
        XCTAssertEqual(store.parseCount, beforeClear)

        store.clear()
        _ = store.blocks(for: text, live: false)
        XCTAssertEqual(store.parseCount, beforeClear + 1)
    }
}
