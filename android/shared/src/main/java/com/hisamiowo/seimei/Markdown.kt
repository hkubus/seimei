package com.hisamiowo.seimei

import androidx.compose.runtime.Immutable
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.LinkAnnotation
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextLinkStyles
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.text.withLink
import androidx.compose.ui.text.withStyle

/** The small Markdown dialect of seimei's replies, as the web page's md.js reads it. Text is never run as markup. */
@Immutable
sealed interface Block {
    /** A chart block that passed Chart.kt's checks. */
    @Immutable
    data class Chart(val chart: com.hisamiowo.seimei.Chart) : Block
    /** A chart block still streaming: an empty frame until it closes. */
    data object Pending : Block
    /** A line under a block, such as why a chart didn't draw. */
    @Immutable
    data class Note(val text: String) : Block
    /** Maths on lines of its own, as text. */
    @Immutable
    data class Maths(val text: AnnotatedString) : Block
    @Immutable
    data class Para(val text: AnnotatedString) : Block
    @Immutable
    data class Heading(val level: Int, val text: AnnotatedString) : Block
    @Immutable
    data class Code(val text: String) : Block
    @Immutable
    data class Math(val tex: String, val node: MathNode) : Block
    @Immutable
    data class LocalImage(val path: String, val alt: String) : Block
    @Immutable
    data class Quote(val blocks: List<Block>) : Block
    @Immutable
    data class Bullets(val ordered: Boolean, val start: Int, val items: List<List<Block>>) : Block
    data object Rule : Block
    @Immutable
    data class Table(val head: List<AnnotatedString>, val rows: List<List<AnnotatedString>>) : Block
}

@Immutable
data class MdColors(val link: Color, val codeBg: Color)

private data class MarkdownCacheKey(val src: String, val colors: MdColors)

private fun estimateBlockBytes(b: Block): Int = when (b) {
    is Block.Para -> b.text.length * 4 + b.text.spanStyles.size * 48 + 64
    is Block.Heading -> b.text.length * 4 + b.text.spanStyles.size * 48 + 64
    is Block.Code -> b.text.length * 2 + 64
    is Block.Note -> b.text.length * 2 + 48
    is Block.Maths -> b.text.length * 4 + 64
    is Block.Math -> b.tex.length * 4 + 256
    is Block.LocalImage -> (b.path.length + b.alt.length) * 2 + 64
    is Block.Quote -> 64 + b.blocks.sumOf(::estimateBlockBytes)
    is Block.Bullets -> 64 + b.items.sumOf { it.sumOf(::estimateBlockBytes) + 32 }
    is Block.Table -> 96 + b.head.sumOf { it.length * 4 + 32 } + b.rows.sumOf { r -> 32 + r.sumOf { it.length * 4 + 32 } }
    is Block.Chart -> 2048
    Block.Pending, Block.Rule -> 32
}

private object MarkdownCache {
    private const val MAX_BYTES = 4 * 1024 * 1024
    private const val MAX_ENTRY_BYTES = 512 * 1024

    private class Entry(val blocks: List<Block>, val bytes: Int)

    private val map = LinkedHashMap<MarkdownCacheKey, Entry>(32, 0.75f, true)
    private var totalBytes = 0

    @Synchronized
    fun get(key: MarkdownCacheKey): List<Block>? = map[key]?.blocks

    @Synchronized
    fun put(key: MarkdownCacheKey, blocks: List<Block>, bytes: Int) {
        if (bytes > MAX_ENTRY_BYTES) return
        map.put(key, Entry(blocks, bytes))?.let { totalBytes -= it.bytes }
        totalBytes += bytes
        trimLocked(MAX_BYTES)
    }

    @Synchronized
    fun trimToHalf() = trimLocked(MAX_BYTES / 2)

    @Synchronized
    fun clear() {
        map.clear()
        totalBytes = 0
    }

    private fun trimLocked(limit: Int) {
        val it = map.entries.iterator()
        while (totalBytes > limit && it.hasNext()) {
            totalBytes -= it.next().value.bytes
            it.remove()
        }
    }
}

/** Parses static Markdown through the shared byte-bounded LRU cache (4 MiB max). */
fun cachedMarkdownBlocks(src: String, colors: MdColors): List<Block> {
    val key = MarkdownCacheKey(src, colors)
    MarkdownCache.get(key)?.let { return it }
    val parsed = Markdown(colors).parse(src, live = false)
    val bytes = (src.length * 2 + 64 + parsed.sumOf(::estimateBlockBytes)).coerceAtLeast(1)
    MarkdownCache.put(key, parsed, bytes)
    return parsed
}

/** Clears cached Markdown blocks (call on memory pressure, lock, or logout). */
fun clearMarkdownCache() = MarkdownCache.clear()

/** Shrinks cached Markdown blocks to half budget under moderate memory pressure. */
fun trimMarkdownCache() = MarkdownCache.trimToHalf()

// A link destination keeps one level of balanced parens, as in "https://en.wikipedia.org/wiki/Foo_(bar)".
private const val URL_MD = "(?:[^\\s()]|\\([^\\s()]*\\))+"
// A bare url ends on a solid char, so its trailing punctuation stays text, and then takes balanced paren groups
// with any query string after them. An unmatched ")" never joins the url, so "(see https://x.org)" keeps its wrapper.
private const val URL_CORE = "[^\\s<>()]*[^\\s<>().,;:!?'\"]"
private const val URL_TAIL = "(?:\\([^\\s<>()]*\\)[^\\s<>().,;:!'\"()]*)*"
private val INLINE = Regex(
    "`([^`\\n]+)`" +
        "|!?\\[([^\\]\\n]*)\\]\\((file:///[^\\s)]+)\\)" +
        "|\\[([^\\]\\n]+)\\]\\((https?://" + URL_MD + ")\\)" +
        "|(https?://" + URL_CORE + URL_TAIL + ")" +
        "|\\*\\*([^*\\n]+)\\*\\*" +
        "|~~([^~\\n]+)~~" +
        "|(?<![\\w*])\\*([^*\\s](?:[^*\\n]*[^*\\s])?)\\*(?![\\w*])" +
        "|(?<!\\w)_([^_\\n]+)_(?!\\w)" +
        // Maths: \$ is a dollar; $$...$$, \(...\), and $...$ by Pandoc's rule, so "$5 and $10" and "$HOME/bin:$PATH" stay text.
        // None holds code or a link, as in md.js. \[ is maths only on lines of its own: in a line, "\[1\]" is an escaped bracket.
        """|\\\$""" +
        """|\$\$((?:(?!https?://)[^`])+?)\$\$""" +
        """|\\\(((?:(?!https?://)[^`])+?)\\\)""" +
        """|\$(?![\s$])((?:(?!https?://)(?:\\.|[^$\\`]))*?[^\s\\`$])\$(?![\p{L}\p{N}$])"""
)
private val LOCAL_IMG_LINE = Regex("^\\s*!\\[([^\\]\\n]*)\\]\\((file:///[^\\s)]+)\\)\\s*$")
private val LOCAL_IMG_EXT = Regex("\\.(png|jpe?g|webp|gif)$", RegexOption.IGNORE_CASE)
private val FILE_FRAG = Regex("^L(\\d+)(?:-L?(\\d+))?$", RegexOption.IGNORE_CASE)
private val HAS_LINE_REF = Regex("[:#]L?\\d")

data class FileTarget(val path: String, val start: Int = 0, val end: Int = 0)

fun parseFileUri(raw: String): FileTarget {
    val parts = raw.split('#', limit = 2)
    val body = parts[0].removePrefix("file://")
    val path = try { java.net.URLDecoder.decode(body, "UTF-8") } catch (_: Exception) { body }
    val frag = parts.getOrNull(1) ?: ""
    val m = FILE_FRAG.matchEntire(frag)
    val start = m?.groupValues?.get(1)?.toIntOrNull() ?: 0
    val end = m?.groupValues?.get(2)?.toIntOrNull()?.takeIf { it > 0 } ?: start
    return FileTarget(path, start, end)
}
private val FENCE = Regex("^\\s*(```|~~~)\\s*([\\w-]*)")
private val DISPLAY = Regex("""^\s*(\$\$|\\\[)(.*)$""")
private val ITEM = Regex("^(\\s*)([-*+]|\\d+[.)])\\s+(.*)$")
private val RULE = Regex("^\\s*([-*_])(\\s*\\1){2,}\\s*$")
private val TABLE_SEP = Regex("^\\s*\\|?\\s*:?-+:?\\s*(\\|\\s*:?-+:?\\s*)*\\|?\\s*$")
private val TABLE_SPLIT = Regex("(?<!\\\\)\\|")
private val QUOTE_PREFIX = Regex("^>\\s?")
private val HEADING = Regex("^(#{1,6})\\s+(.*)$")

/** The tag of the maths in a line of text: each holds its formula's source. */
const val TEX = "tex"

/** Maths drawn as text can reach past its line, with scripts on scripts: a Text that holds some clips to its own box. */
fun Modifier.clipMaths(t: AnnotatedString) = if (t.hasStringAnnotations(TEX, 0, t.length)) clipToBounds() else this

class Markdown(private val c: MdColors) {
    private fun AnnotatedString.Builder.inline(src: String) {
        var at = 0
        for (m in INLINE.findAll(src)) {
            append(src.substring(at, m.range.first))
            at = m.range.last + 1
            val g = m.groupValues
            when {
                g[1].isNotEmpty() -> withStyle(SpanStyle(fontFamily = FontFamily.Monospace, background = c.codeBg, fontSize = CODE_EM)) { append(g[1]) }
                g[3].isNotEmpty() -> fileLink(g[2], g[3])
                g[4].isNotEmpty() -> link(g[5]) { inline(g[4]) }
                g[6].isNotEmpty() -> link(g[6]) { append(g[6]) }
                g[7].isNotEmpty() -> withStyle(SpanStyle(fontWeight = FontWeight.SemiBold)) { inline(g[7]) }
                g[8].isNotEmpty() -> withStyle(SpanStyle(textDecoration = TextDecoration.LineThrough)) { inline(g[8]) }
                g[9].isNotEmpty() -> withStyle(SpanStyle(fontStyle = FontStyle.Italic)) { inline(g[9]) }
                g[10].isNotEmpty() -> withStyle(SpanStyle(fontStyle = FontStyle.Italic)) { inline(g[10]) }
                m.value == "\\$" -> append('$')
                else -> g.subList(11, 14).firstOrNull { it.isNotEmpty() }.let {
                    if (it.isNullOrBlank()) append(m.value) else {
                        pushStringAnnotation(TEX, it)
                        appendMath(parseMath(it, display = false))
                        pop()
                    }
                }
            }
        }
        append(src.substring(at))
    }

    private fun AnnotatedString.Builder.fileLink(label: String, uri: String) {
        val t = parseFileUri(uri)
        val base = label.ifBlank { t.path.substringAfterLast('/').ifEmpty { "file" } }
        val shown = if (t.start > 0 && !HAS_LINE_REF.containsMatchIn(base)) {
            if (t.end > t.start) "$base:${t.start}-${t.end}" else "$base:${t.start}"
        } else base
        val style = TextLinkStyles(SpanStyle(color = c.link, fontFamily = FontFamily.Monospace, background = c.codeBg, fontSize = CODE_EM))
        withLink(LinkAnnotation.Url(uri, style)) { append(shown) }
    }

    private fun AnnotatedString.Builder.link(url: String, body: AnnotatedString.Builder.() -> Unit) {
        val style = TextLinkStyles(SpanStyle(color = c.link, textDecoration = TextDecoration.Underline))
        withLink(LinkAnnotation.Url(url, style)) { body() }
    }

    fun inline(src: String): AnnotatedString = buildAnnotatedString { inline(src) }

    private fun lines(lines: List<String>, joined: String = "\n"): AnnotatedString = buildAnnotatedString {
        lines.forEachIndexed { i, l ->
            if (i > 0) append(joined)
            inline(l)
        }
    }

    private fun localImageLine(line: String): Block.LocalImage? {
        val m = LOCAL_IMG_LINE.matchEntire(line) ?: return null
        val t = parseFileUri(m.groupValues[2])
        if (!LOCAL_IMG_EXT.containsMatchIn(t.path)) return null
        return Block.LocalImage(t.path, m.groupValues[1])
    }

    private fun indent(l: String) = l.length - l.trimStart().length
    private fun isTable(ls: List<String>, i: Int) = '|' in ls[i] && i + 1 < ls.size && TABLE_SEP.matches(ls[i + 1])
    private fun startsBlock(ls: List<String>, i: Int, live: Boolean) = FENCE.containsMatchIn(ls[i]) ||
        localImageLine(ls[i]) != null || HEADING.matches(ls[i]) ||
        ls[i].startsWith(">") || ITEM.matches(ls[i]) || RULE.matches(ls[i]) || isTable(ls, i) || display(ls, i, live) != null
    // Only blank lines from i on: a block that reaches here is still streaming in a [live] reply.
    private fun atEnd(ls: List<String>, i: Int) = ls.subList(minOf(i, ls.size), ls.size).all { it.isBlank() }

    // Display maths from line i: $$ or \[ starting the line and its closing ending it, there or on a later line with no blank one
    // between; the maths and its last line. Unclosed at the end, it is maths still streaming in a [live] reply, and text in a finished one.
    private fun display(ls: List<String>, i: Int, live: Boolean): Pair<String, Int>? {
        val m = DISPLAY.find(ls[i]) ?: return null
        val close = if (m.groupValues[1] == "\$\$") "\$\$" else "\\]"
        val body = ArrayList<String>()
        for (j in i until ls.size) {
            val text = (if (j == i) m.groupValues[2] else ls[j]).trimEnd()
            if (j > i && text.isBlank()) return null
            val at = text.indexOf(close)
            if (at == -1) {
                if (text.isNotBlank()) body.add(text.trim())
                continue
            }
            // A closing before the line's end is maths in the line: "$$a$$ and $$b$$".
            if (at != text.length - close.length) return null
            text.substring(0, at).trim().let { if (it.isNotEmpty()) body.add(it) }
            return if (body.isEmpty()) null else body.joinToString("\n") to j
        }
        return if (!live || body.isEmpty()) null else body.joinToString("\n") to ls.size - 1
    }

    // A chart block, or its source and why it didn't draw; [open] is a block still streaming.
    private fun chart(src: String, open: Boolean): List<Block> {
        if (open) return listOf(Block.Pending)
        val c = parseChart(src)
        return if (c.chart != null) listOf(Block.Chart(c.chart)) else listOf(Block.Code(src), Block.Note("This chart didn't draw: ${c.problem}."))
    }

    // An escaped pipe stays in its cell: the split skips it, then the backslash comes off.
    private fun cells(row: String) =
        row.trim().removePrefix("|").removeSuffix("|").split(TABLE_SPLIT).map { inline(it.trim().replace("\\|", "|")) }

    private fun list(ls: List<String>, start: Int, live: Boolean): Pair<Block, Int> {
        var i = start
        val base = indent(ls[i])
        fun ordered(l: String) = l.trimStart().firstOrNull()?.isDigit() == true
        val isOrdered = ordered(ls[i])
        fun same(l: String) = ITEM.matches(l) && indent(l) == base && ordered(l) == isOrdered
        val items = ArrayList<MutableList<String>>()
        while (i < ls.size) {
            val l = ls[i]
            val m = ITEM.find(l)
            if (m != null && m.groupValues[1].length == base) {
                if (!same(l)) break
                items.add(mutableListOf(m.groupValues[3]))
            } else if (l.isBlank()) {
                val next = ls.getOrNull(i + 1)
                if (next == null || !(indent(next) > base || same(next))) break
            } else if (indent(l) > base && items.isNotEmpty()) {
                var drop = 0
                val limit = minOf(l.length, base + 4)
                while (drop < limit && l[drop].isWhitespace()) drop++
                items.last().add(l.substring(drop))
            } else break
            i++
        }
        val first = ITEM.find(ls[start])!!.groupValues[2].takeWhile { it.isDigit() }.toIntOrNull() ?: 1
        // Only the last item can still be streaming.
        val open = live && atEnd(ls, i)
        val blocks = items.mapIndexed { k, item ->
            val rest = item.drop(1)
            listOf<Block>(Block.Para(inline(item[0]))) + if (rest.isEmpty()) emptyList() else parse(rest.joinToString("\n"), open && k == items.size - 1)
        }
        return Block.Bullets(isOrdered, first, blocks) to i
    }

    /** [live] is a reply still streaming. */
    fun parse(src: String, live: Boolean = false): List<Block> = blocks(norm(src).split('\n'), null, live)

    /** The blocks of [ls]; [starts] gets the line each block starts on. */
    internal fun blocks(ls: List<String>, starts: MutableList<Int>?, live: Boolean): List<Block> {
        val out = ArrayList<Block>()
        var i = 0
        while (i < ls.size) {
            val line = ls[i]
            if (line.isBlank()) {
                i++
                continue
            }
            starts?.add(i)
            val fence = FENCE.find(line)
            val img = localImageLine(line)
            val heading = HEADING.matchEntire(line)
            val maths = if (fence == null) display(ls, i, live) else null
            when {
                fence != null -> {
                    val mark = fence.groupValues[1]
                    val body = ArrayList<String>()
                    i++
                    while (i < ls.size && !ls[i].trim().startsWith(mark)) body.add(ls[i++])
                    val open = live && i >= ls.size
                    i++
                    val text = body.joinToString("\n")
                    val lang = fence.groupValues[2]
                    when {
                        lang == "chart" -> out.addAll(chart(text, open))
                        lang == "math" && text.isNotBlank() -> out.add(Block.Math(text, parseMath(text, display = true)))
                        else -> out.add(Block.Code(text))
                    }
                }
                maths != null -> {
                    out.add(Block.Math(maths.first, parseMath(maths.first, display = true)))
                    i = maths.second + 1
                }
                img != null -> {
                    out.add(img)
                    i++
                }
                heading != null -> {
                    out.add(Block.Heading(heading.groupValues[1].length, inline(heading.groupValues[2])))
                    i++
                }
                RULE.matches(line) -> {
                    out.add(Block.Rule)
                    i++
                }
                line.startsWith(">") -> {
                    val body = ArrayList<String>()
                    while (i < ls.size && ls[i].startsWith(">")) body.add(ls[i++].replace(QUOTE_PREFIX, ""))
                    out.add(Block.Quote(parse(body.joinToString("\n"), live && atEnd(ls, i))))
                }
                isTable(ls, i) -> {
                    val head = cells(ls[i])
                    val rows = ArrayList<List<AnnotatedString>>()
                    i += 2
                    while (i < ls.size && '|' in ls[i] && ls[i].isNotBlank()) rows.add(cells(ls[i++]))
                    out.add(Block.Table(head, rows))
                }
                ITEM.matches(line) -> {
                    val (b, next) = list(ls, i, live)
                    out.add(b)
                    i = next
                }
                else -> {
                    val para = arrayListOf(line)
                    i++
                    while (i < ls.size && ls[i].isNotBlank() && !startsBlock(ls, i, live)) para.add(ls[i++])
                    out.add(Block.Para(lines(para)))
                }
            }
        }
        return out
    }

    companion object {
        val CODE_EM = androidx.compose.ui.unit.TextUnit(0.9f, androidx.compose.ui.unit.TextUnitType.Em)

        internal fun norm(src: String): String =
            if ('\r' !in src) src else src.replace("\r\n", "\n").replace('\r', '\n')
    }
}

/**
 * Parses a text that grows at its end, like a reply as it streams in, with the same result as [Markdown.parse].
 * Each call normalizes only the newly appended tail and reparses only from the first block that the new text can still change.
 */
class MdStream(private val md: Markdown) {
    private var src = ""
    private val normBuf = StringBuilder()
    private var blocks = emptyList<Block>()
    // The char offset of each block's first line, and of the second-to-last newline, in the normalized text.
    private var starts = IntArray(0)
    private var firm = -1

    private var live = false

    private fun appendNormalized(tail: String, prevEndedWithCr: Boolean) {
        var i = if (prevEndedWithCr && tail.startsWith('\n')) 1 else 0
        val n = tail.length
        while (i < n) {
            val ch = tail[i]
            if (ch == '\r') {
                normBuf.append('\n')
                if (i + 1 < n && tail[i + 1] == '\n') i++
            } else {
                normBuf.append(ch)
            }
            i++
        }
    }

    /** [live] is a reply still streaming. */
    fun parse(src: String, live: Boolean = false): List<Block> {
        // Where a block ends depends on its own lines and at most the first two lines of the next block.
        // So the blocks before a block are final once that block's first two lines are complete: it starts at or before firm.
        // Display maths breaks that: whether a $$ or \[ line starts a block hangs on a closing any number of lines on,
        // and on [live]. So a text that holds one, or a [live] that changed, is parsed whole.
        var keep = 0
        val isAppend = live == this.live && src.length >= this.src.length && src.startsWith(this.src)
        if (isAppend) {
            if (src.length > this.src.length) {
                val tail = src.substring(this.src.length)
                val prevCr = this.src.isNotEmpty() && this.src[this.src.length - 1] == '\r'
                if ('\r' !in tail && !prevCr) normBuf.append(tail) else appendNormalized(tail, prevCr)
            }
            while (keep + 1 < starts.size && starts[keep + 1] <= firm) keep++
            // Display maths spanning blocks in the mutable tail still requires reparsing from the start.
            val checkFrom = if (keep > 0) starts[keep] else 0
            if (normBuf.indexOf("\$\$", checkFrom) >= 0 || normBuf.indexOf("\\[", checkFrom) >= 0) keep = 0
        } else {
            normBuf.setLength(0)
            if ('\r' !in src) normBuf.append(src) else appendNormalized(src, prevEndedWithCr = false)
        }
        val from = if (keep > 0) starts[keep] else 0
        val ls = normBuf.substring(from).split('\n')
        val at = ArrayList<Int>()
        val tail = md.blocks(ls, at, live)
        val offs = IntArray(ls.size)
        var o = from
        for (k in ls.indices) {
            offs[k] = o
            o += ls[k].length + 1
        }
        val old = starts
        starts = IntArray(keep + at.size) { if (it < keep) old[it] else offs[at[it - keep]] }
        blocks = blocks.subList(0, keep) + tail
        val last = normBuf.lastIndexOf("\n")
        firm = if (last > 0) normBuf.lastIndexOf("\n", last - 1) else -1
        this.src = src
        this.live = live
        return blocks
    }
}
