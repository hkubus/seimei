package com.hisamiowo.seimei

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.gestures.detectHorizontalDragGestures
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxScope
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.draw.drawWithContent
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.PathEffect
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.StrokeJoin
import androidx.compose.ui.graphics.drawscope.DrawScope
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextMeasurer
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.drawText
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.rememberTextMeasurer
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.Constraints
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlin.math.abs
import kotlin.math.ceil
import kotlin.math.floor
import kotlin.math.hypot
import kotlin.math.roundToInt
import kotlin.math.sign

// ---------- charts in replies: Chart.kt's charts drawn on a canvas, with web/chart.js's geometry (its px are dp here) ----------

private const val PLOT_H = 150f
private const val TOP = 8f
private const val AXIS_H = 22f
private const val HEIGHT = TOP + PLOT_H + AXIS_H
private const val ROW_GAP = 10f
private const val REF_H = 16f
private const val SCATTER_H = 190f
private const val NAME_H = 16f
private const val LABEL_MAX = 12
// How near a tap must be to a point to pick it.
private const val REACH = 24f
// The other marks while one is read out.
private const val DIM = 0.45f
// Narrower than this, a range's labels go over their spans.
private const val NARROW = 440f
private const val SPAN_H = 14f
private const val TRACK = 22f
private const val LANE_H = 20f
private const val EVENT_H = 8f
private const val CAL_TOP = 16f
private const val CAL_LEFT = 30f
private const val TREE_H = 240f
private const val TILE_PAD = 6f

private enum class TextAnchor { START, MIDDLE, END }

/** What every plot draws with: dp in px, the tick text and its average character width, and the theme's colors. */
private class Kit(
    val d: Float, val charW: Float, val measurer: TextMeasurer, val style: TextStyle, val series: List<Color>, val text: Color,
    val text2: Color, val text3: Color, val grid: Color, val outline: Color, val bg: Color, val tipBg: Color,
)

private class TipLine(val value: String, val name: String?, val color: Color?, val indent: Boolean = false)

private class Key(val name: String, val shape: String, val color: Color)

/** A chart block: title, legend for two or more series (or a range's mark), then the plot or the table; a tap or a drag reads a mark out. */
@OptIn(ExperimentalLayoutApi::class)
@Composable
fun ChartView(c: Chart, color: Color) {
    val t = LocalTokens.current
    val desc = remember(c) { describe(c) }
    Column(
        Modifier.widthIn(max = 560.dp).fillMaxWidth().clearAndSetSemantics { contentDescription = desc },
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        c.title?.let { Text(it, fontSize = 14.sp, fontWeight = FontWeight.SemiBold, color = color) }
        val keys = when (c) {
            is Chart.Columns -> c.names.mapIndexed { i, n -> Key(n, if (c.bar) "swatch" else "key", t.chart[i]) }.takeIf { it.size > 1 }
            is Chart.Scatter -> c.names.mapIndexed { i, n -> Key(n, "point", t.chart[i]) }.takeIf { it.size > 1 }
            // The mark is ink, apart from the span's color.
            is Chart.Range -> if (c.marked) listOf(Key(c.markName, "point", t.text)) else null
            else -> null
        }.orEmpty()
        if (keys.isNotEmpty()) FlowRow(horizontalArrangement = Arrangement.spacedBy(16.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
            for (key in keys) Row(verticalAlignment = Alignment.CenterVertically) {
                Box(legendMark(key.shape).background(key.color))
                Spacer(Modifier.width(6.dp))
                Text(key.name, fontSize = 12.sp, color = t.text2)
            }
        }
        when (c) {
            is Chart.Meter -> Meters(c, color)
            is Chart.Matrix -> MatrixTable(c)
            is Chart.Compare -> CompareTable(c)
            else -> Plot(c)
        }
    }
}

private fun legendMark(shape: String): Modifier = when (shape) {
    "key" -> Modifier.size(12.dp, 2.dp).clip(RoundedCornerShape(1.dp))
    "point" -> Modifier.size(8.dp).clip(CircleShape)
    else -> Modifier.size(8.dp).clip(RoundedCornerShape(2.dp))
}

/** The values as one sentence per row, for TalkBack. */
private fun describe(c: Chart): String {
    val t = c.table()
    val head = t.first()
    // A table's winning cells say so, as their tint does.
    fun best(ri: Int, ci: Int) = when (c) {
        is Chart.Matrix -> c.rank(ri, ci) == 1.0
        is Chart.Compare -> c.rows[ri].best == ci
        else -> false
    }
    val rows = t.drop(1).withIndex().joinToString(". ") { (ri, r) ->
        r.withIndex().filter { it.value.isNotEmpty() }.joinToString(", ") { (j, v) ->
            val s = if (j > 0 && best(ri, j - 1)) "$v (best)" else v
            if (head.getOrNull(j).isNullOrEmpty()) s else "${head[j]} $s"
        }
    }
    return "${c.title ?: "Chart"}. $rows"
}

@Composable
private fun Plot(c: Chart) {
    BoxWithConstraints(Modifier.fillMaxWidth()) {
        val density = LocalDensity.current
        val d = density.density
        val width = if (constraints.maxWidth == Constraints.Infinity) 360 * d else constraints.maxWidth.toFloat()
        val measurer = rememberTextMeasurer(cacheSize = 64)
        val style = remember { TextStyle(fontSize = 11.5.sp, fontFamily = Sans, fontFeatureSettings = "tnum") }
        val charW = remember(measurer, style) { measurer.measure("0123456789", style).size.width / 10f }
        val t = LocalTokens.current
        val k = remember(d, charW, measurer, style, t) {
            Kit(d, charW, measurer, style, t.chart, t.text, t.text2, t.text3, t.containerHigh, t.outline, t.surface, t.containerHighest)
        }
        when (c) {
            is Chart.Columns -> if (c.bar && c.horizontal) RowsPlot(c, width, k) else ColumnsPlot(c, width, k)
            is Chart.Scatter -> ScatterPlot(c, width, k)
            is Chart.Range -> RangePlot(c, width, k)
            is Chart.Timeline -> TimelinePlot(c, width, k)
            is Chart.Calendar -> CalendarPlot(c, width, k)
            is Chart.Treemap -> TreemapPlot(c, width, k)
            is Chart.Meter, is Chart.Matrix, is Chart.Compare -> {}
        }
    }
}

// ---------- drawing helpers ----------

private fun DrawScope.label(
    k: Kit, s: String, x: Float, y: Float, color: Color, anchor: TextAnchor = TextAnchor.START, middle: Boolean = true, alpha: Float = 1f,
    style: TextStyle = k.style,
) {
    val l = k.measurer.measure(s, style)
    val left = when (anchor) {
        TextAnchor.START -> x
        TextAnchor.MIDDLE -> x - l.size.width / 2f
        TextAnchor.END -> x - l.size.width
    }
    // Middle like SVG's dominant-baseline: middle; otherwise y is the baseline.
    drawText(l, color, Offset(left, if (middle) y - l.size.height / 2f else y - l.firstBaseline), alpha = alpha)
}

// A dot with a ring of the background, so overlapping dots stay apart.
private fun DrawScope.dot(k: Kit, at: Offset, r: Float, color: Color, alpha: Float = 1f) {
    drawCircle(k.bg, r + k.d, at, alpha = alpha)
    drawCircle(color, r - k.d, at, alpha = alpha)
}

private fun dash(d: Float) = PathEffect.dashPathEffect(floatArrayOf(4 * d, 3 * d), 0f)

private fun cutTo(l: String, cut: Int) = if (l.length > cut) l.take(maxOf(1, cut - 1)) + "…" else l

// A bar up (or down) from base to end, its data end rounded.
private fun barPath(path: Path, x: Float, w: Float, base: Float, end: Float, radius: Float): Path {
    path.rewind()
    val r = minOf(radius, w / 2, abs(base - end))
    val e = if (end < base) end + r else end - r
    path.moveTo(x, base)
    path.lineTo(x, e)
    path.quadraticTo(x, end, x + r, end)
    path.lineTo(x + w - r, end)
    path.quadraticTo(x + w, end, x + w, e)
    path.lineTo(x + w, base)
    path.close()
    return path
}

private fun hbarPath(path: Path, y: Float, h: Float, base: Float, end: Float, radius: Float): Path {
    path.rewind()
    val r = minOf(radius, h / 2, abs(base - end))
    val e = if (end > base) end - r else end + r
    path.moveTo(base, y)
    path.lineTo(e, y)
    path.quadraticTo(end, y, end, y + r)
    path.lineTo(end, y + h - r)
    path.quadraticTo(end, y + h, e, y + h)
    path.lineTo(base, y + h)
    path.close()
    return path
}

// A line through the values, lifting the pen over gaps.
private fun linePath(path: Path, data: List<Double?>, x: (Int) -> Float, y: (Double) -> Float): Path {
    path.rewind()
    var pen = false
    data.forEachIndexed { i, v ->
        if (v == null) {
            pen = false
        } else {
            if (pen) path.lineTo(x(i), y(v)) else path.moveTo(x(i), y(v))
            pen = true
        }
    }
    return path
}

// Each x's stack: (start, end) per series, positives up from 0 and negatives down.
private fun stackSpans(c: Chart.Columns): List<List<Pair<Double, Double>?>> = c.x.indices.map { i ->
    var up = 0.0
    var down = 0.0
    c.series.map { se ->
        val v = se.data[i]
        if (v == null || v == 0.0) null else {
            val from = if (v > 0) up else down
            if (v > 0) up += v else down += v
            from to from + v
        }
    }
}

private fun stackTotals(c: Chart.Columns): List<Double?> = c.x.indices.map { i -> c.series.mapNotNull { it.data[i] }.takeIf { it.isNotEmpty() }?.sum() }

// What the value axis must cover: the values and the reference lines. A stack of zeros has no spans: its bars are at 0.
private fun plotted(c: Chart.Columns, spans: List<List<Pair<Double, Double>?>>): List<Double> =
    ((if (c.isStacked) spans.flatten().filterNotNull().flatMap { listOf(it.first, it.second) } else c.series.flatMap { it.data.filterNotNull() }) +
        c.refs.map { it.value }).ifEmpty { listOf(0.0) }

private class Seg(val si: Int, val base: Float, val end: Float, val outer: Boolean)

// A stack's segments in px along [at]: a 2dp gap from the one below, and only the stack's outer ends rounded. One too thin to see is left out.
private fun segments(stack: List<Pair<Double, Double>?>, at: (Double) -> Float, d: Float): List<Seg> {
    val up = sign(at(1.0) - at(0.0))
    var lastPos = -1
    var lastNeg = -1
    for (i in stack.lastIndex downTo 0) {
        val sp = stack[i] ?: continue
        if (sp.second > 0 && lastPos == -1) lastPos = i
        if (sp.second <= 0 && lastNeg == -1) lastNeg = i
        if (lastPos != -1 && lastNeg != -1) break
    }
    val out = ArrayList<Seg>(stack.size)
    for (si in stack.indices) {
        val sp = stack[si] ?: continue
        val (from, to) = sp
        val base = if (from == 0.0) at(0.0) else at(from) + (if (to > 0) 2 else -2) * d * up
        val outer = si == (if (to > 0) lastPos else lastNeg)
        val end = at(to)
        if (abs(base - end) >= 1) out.add(Seg(si, base, end, outer))
    }
    return out
}

private fun seriesTip(c: Chart.Columns, i: Int, k: Kit, stackedTotal: Double?): List<TipLine> {
    val single = c.series.size == 1
    val lines = c.series.mapIndexed { si, se -> TipLine(se.data[i]?.let { chartNum(it, c.unit) } ?: "–", if (single) null else c.names[si], k.series[si]) }
    return if (stackedTotal != null) lines + TipLine(chartNum(stackedTotal, c.unit), "total", null, indent = true) else lines
}

/** The readout over the plot, [start] or [end] px in from a side and [top] or [bottom] px from an edge. */
@Composable
private fun BoxScope.Tip(k: Kit, head: String?, lines: List<TipLine>, start: Float? = null, end: Float? = null, top: Float? = null, bottom: Float? = null) {
    val align = when {
        top != null && start != null -> Alignment.TopStart
        top != null -> Alignment.TopEnd
        start != null -> Alignment.BottomStart
        else -> Alignment.BottomEnd
    }
    val dens = LocalDensity.current
    val pad = with(dens) {
        Modifier.padding(start = (start ?: 0f).toDp(), end = (end ?: 0f).toDp(), top = (top ?: 0f).toDp(), bottom = (bottom ?: 0f).toDp())
    }
    Column(
        Modifier.align(align).then(pad).clip(RoundedCornerShape(12.dp)).background(k.tipBg).padding(horizontal = 12.dp, vertical = 8.dp),
        verticalArrangement = Arrangement.spacedBy(2.dp),
    ) {
        head?.let { Text(it, fontSize = 12.sp, color = k.text3, maxLines = 1) }
        for (l in lines) Row(verticalAlignment = Alignment.CenterVertically) {
            if (l.color != null) Box(Modifier.size(12.dp, 2.dp).clip(RoundedCornerShape(1.dp)).background(l.color))
            if (l.color != null || l.indent) Spacer(Modifier.width(if (l.color != null) 6.dp else 18.dp))
            Text(l.value, fontSize = 12.sp, fontWeight = FontWeight.SemiBold, color = k.text, maxLines = 1)
            l.name?.let {
                Spacer(Modifier.width(6.dp))
                Text(it, fontSize = 12.sp, color = k.text3, maxLines = 1)
            }
        }
    }
}

// ---------- lines and upright bars ----------

private class Cols(val c: Chart.Columns, val width: Float, k: Kit) {
    val d = k.d
    val bar = Path()
    val line = Path()
    val lineStroke = Stroke(2 * d, cap = StrokeCap.Round, join = StrokeJoin.Round)
    val dashFx = dash(d)
    val n = c.x.size
    val spans = if (c.isStacked) stackSpans(c) else emptyList()
    val totals = if (c.isStacked) stackTotals(c) else emptyList()
    val ticks: List<Double>
    val tickText: List<String>
    val lo: Double
    val hi: Double
    val left: Float
    val end: Int
    val endLabel: String?
    val plotW: Float
    val band: Float
    val cut: Int
    val step: Int
    val segs: List<List<Seg>>

    init {
        val all = plotted(c, spans)
        var a = all.min()
        var b = all.max()
        if (c.bar) {
            a = minOf(0.0, a)
            b = maxOf(0.0, b)
        }
        ticks = niceTicks(a, b)
        lo = ticks.first()
        hi = ticks.last()
        tickText = ticks.map { chartNum(it, c.unit, true) }
        left = tickText.maxOf { it.length } * k.charW + 8 * d
        val first = c.series[0].data
        end = first.indexOfLast { it != null }
        endLabel = if (!c.bar && c.series.size == 1 && end >= 0) chartNum(first[end]!!, c.unit) else null
        val right = endLabel?.let { it.length * k.charW + 12 * d } ?: (6 * d)
        plotW = maxOf(40 * d, width - left - right)
        band = plotW / n
        // Bars label every category, cut to fit its band, while that leaves a word; otherwise every step-th x, as many as fit.
        val room = floor((band - 8 * d) / k.charW).toInt()
        val every = c.bar && room >= 4
        cut = if (every) minOf(12, room) else 12
        val labelW = minOf(c.x.maxOf { it.length }, cut) * k.charW + 10 * d
        step = if (every) 1 else maxOf(1, ceil(n / maxOf(1f, floor(plotW / labelW))).toInt())
        segs = if (c.isStacked) spans.map { segments(it, ::y, d) } else emptyList()
    }

    fun y(v: Double) = (TOP + PLOT_H) * d - ((v - lo) / (if (hi == lo) 1.0 else hi - lo)).toFloat() * PLOT_H * d
    fun x(i: Int) = if (c.bar) left + band * (i + 0.5f) else left + if (n == 1) plotW / 2 else i * plotW / (n - 1)
    fun pick(px: Float) = (if (c.bar) floor((px - left) / band).toInt() else ((px - left) / plotW * (n - 1)).roundToInt()).coerceIn(0, n - 1)
}

@Composable
private fun ColumnsPlot(c: Chart.Columns, width: Float, k: Kit) {
    val g = remember(c, width, k.charW) { Cols(c, width, k) }
    var at by remember(c) { mutableStateOf<Int?>(null) }
    val d = k.d
    Box(Modifier.fillMaxWidth().height(HEIGHT.dp)) {
        Canvas(
            Modifier.fillMaxWidth().height(HEIGHT.dp).ownSwipe { true }
                .pointerInput(g) { detectTapGestures { p -> g.pick(p.x).let { at = if (at == it) null else it } } }
                .pointerInput(g) { detectHorizontalDragGestures { change, _ -> change.consume(); at = g.pick(change.position.x) } },
        ) {
            g.ticks.forEachIndexed { i, tv ->
                val y = g.y(tv)
                drawLine(if (c.bar && tv == 0.0) k.outline else k.grid, Offset(g.left, y), Offset(g.left + g.plotW, y), d)
                label(k, g.tickText[i], g.left - 8 * d, y, k.text3, TextAnchor.END)
            }
            for (r in c.refs) {
                val y = g.y(r.value)
                drawLine(k.text3, Offset(g.left, y), Offset(g.left + g.plotW, y), d, pathEffect = g.dashFx)
                label(k, r.label, g.left + g.plotW, y - 7 * d, k.text2, TextAnchor.END, middle = false)
            }
            for (i in 0 until g.n step g.step) {
                val anchor = when {
                    c.bar || g.n == 1 -> TextAnchor.MIDDLE
                    i == 0 -> TextAnchor.START
                    i == g.n - 1 -> TextAnchor.END
                    else -> TextAnchor.MIDDLE
                }
                label(k, cutTo(c.x[i], g.cut), g.x(i), (HEIGHT - 6) * d, k.text3, anchor, middle = false)
            }
            val sel = at
            fun alphaOf(i: Int) = if (sel == null || sel == i) 1f else DIM
            val per = if (c.isStacked) 1 else c.series.size
            val groupW = minOf(g.band * 0.72f, (24f * per + 2f * (per - 1)) * d)
            val barW = maxOf(d, minOf(24 * d, (groupW - 2 * d * (per - 1)) / per))
            if (c.isStacked) {
                g.segs.forEachIndexed { i, segList ->
                    val alpha = alphaOf(i)
                    val bx = g.x(i) - barW / 2
                    for (sg in segList) {
                        drawPath(barPath(g.bar, bx, barW, sg.base, sg.end, if (sg.outer) 4 * d else 0f), k.series[sg.si], alpha = alpha)
                    }
                }
            } else if (c.bar) {
                c.series.forEachIndexed { si, se ->
                    se.data.forEachIndexed { i, v ->
                        if (v == null || v == 0.0) return@forEachIndexed
                        val bx = g.x(i) - groupW / 2 + si * (barW + 2 * d) + (groupW - per * barW - 2 * d * (per - 1)) / 2
                        drawPath(barPath(g.bar, bx, barW, g.y(0.0), g.y(v), 4 * d), k.series[si], alpha = alphaOf(i))
                    }
                }
            } else {
                c.series.forEachIndexed { si, se ->
                    drawPath(linePath(g.line, se.data, g::x, g::y), k.series[si], style = g.lineStroke)
                    // A point with gaps both sides has no line to show it.
                    se.data.forEachIndexed { i, v ->
                        if (v != null && se.data.getOrNull(i - 1) == null && se.data.getOrNull(i + 1) == null) drawCircle(k.series[si], 2.5f * d, Offset(g.x(i), g.y(v)))
                    }
                }
            }
            g.endLabel?.let { label(k, it, g.x(g.end) + 9 * d, g.y(c.series[0].data[g.end]!!), k.text2) }
            // The readout on a line: a crosshair and a dot per series (at each line's end while none is picked).
            if (!c.bar) {
                if (sel != null) drawLine(k.outline, Offset(g.x(sel), TOP * d), Offset(g.x(sel), (TOP + PLOT_H) * d), d)
                c.series.forEachIndexed { si, se ->
                    val i = sel ?: se.data.indexOfLast { it != null }
                    val v = se.data.getOrNull(i)
                    if (v != null) dot(k, Offset(g.x(i), g.y(v)), 4 * d, k.series[si])
                }
            }
        }
        at?.let { i ->
            val x = g.x(i)
            val tipLines = seriesTip(c, i, k, g.totals.getOrNull(i))
            if (x < width / 2) Tip(k, c.x[i], tipLines, start = x + 12 * d, top = 0f)
            else Tip(k, c.x[i], tipLines, end = width - x + 12 * d, top = 0f)
        }
    }
}

// ---------- horizontal bars: a row each, for rankings and long names ----------

private class HRows(val c: Chart.Columns, val width: Float, k: Kit) {
    val d = k.d
    val bar = Path()
    val dashFx = dash(d)
    val n = c.x.size
    val spans = if (c.isStacked) stackSpans(c) else emptyList()
    val totals = if (c.isStacked) stackTotals(c) else emptyList()
    val per = if (c.isStacked) 1 else c.series.size
    val thick = (if (per == 1) 14 else 10) * d
    val rowH = per * thick + 2 * d * (per - 1) + ROW_GAP * d
    // The reference lines' labels go above the rows.
    val refTop = if (c.refs.isNotEmpty()) REF_H * d else 0f
    val height = refTop + n * rowH
    val lo: Double
    val hi: Double
    val cut: Int
    val left: Float
    val negRoom: Float
    val plotW: Float
    val segs: List<List<Seg>>

    init {
        val all = plotted(c, spans)
        lo = minOf(0.0, all.min())
        hi = maxOf(0.0, all.max())
        val ends = if (c.isStacked) totals.filterNotNull() else c.series.flatMap { it.data.filterNotNull() }
        fun endW(neg: Boolean) = ends.filter { (it < 0) == neg }.maxOfOrNull { chartNum(it, c.unit).length * k.charW + 8 * d } ?: 0f
        cut = floor((width * 0.4f - 10 * d) / k.charW).toInt().coerceIn(4, 18)
        left = minOf(c.x.maxOf { it.length }, cut) * k.charW + 10 * d
        negRoom = if (lo < 0) endW(true) else 0f
        plotW = maxOf(40 * d, width - left - negRoom - endW(false))
        segs = if (c.isStacked) spans.map { segments(it, ::v, d) } else emptyList()
    }

    fun v(value: Double) = left + negRoom + ((value - lo) / (if (hi == lo) 1.0 else hi - lo)).toFloat() * plotW
    fun rowTop(i: Int) = refTop + i * rowH + ROW_GAP * d / 2
    fun pick(py: Float) = floor((py - refTop) / rowH).toInt().coerceIn(0, n - 1)
}

@Composable
private fun RowsPlot(c: Chart.Columns, width: Float, k: Kit) {
    val g = remember(c, width, k.charW) { HRows(c, width, k) }
    var at by remember(c) { mutableStateOf<Int?>(null) }
    val d = k.d
    val heightDp = with(LocalDensity.current) { g.height.toDp() }
    Box(Modifier.fillMaxWidth().height(heightDp)) {
        Canvas(Modifier.fillMaxWidth().height(heightDp).pointerInput(g) { detectTapGestures { p -> g.pick(p.y).let { at = if (at == it) null else it } } }) {
            c.x.forEachIndexed { i, l -> label(k, cutTo(l, g.cut), 0f, g.rowTop(i) + (g.rowH - ROW_GAP * d) / 2, k.text2) }
            drawLine(k.outline, Offset(g.v(0.0), g.refTop), Offset(g.v(0.0), g.height), d)
            for (r in c.refs) {
                drawLine(k.text3, Offset(g.v(r.value), g.refTop - 2 * d), Offset(g.v(r.value), g.height), d, pathEffect = g.dashFx)
                label(k, r.label, g.v(r.value), REF_H * d / 2 - 2 * d, k.text2, TextAnchor.MIDDLE, middle = false)
            }
            val sel = at
            fun endText(value: Double, cy: Float, x: Float, alpha: Float) =
                label(k, chartNum(value, c.unit), if (value < 0) x - 6 * d else x + 6 * d, cy, k.text2, if (value < 0) TextAnchor.END else TextAnchor.START, alpha = alpha)
            for (i in 0 until g.n) {
                val alpha = if (sel == null || sel == i) 1f else DIM
                if (c.isStacked) {
                    val stack = g.spans[i]
                    for (sg in g.segs[i]) {
                        drawPath(hbarPath(g.bar, g.rowTop(i), g.thick, sg.base, sg.end, if (sg.outer) 4 * d else 0f), k.series[sg.si], alpha = alpha)
                    }
                    val total = g.totals[i]
                    val tips = stack.filterNotNull().map { it.second }
                    if (total != null) endText(total, g.rowTop(i) + g.thick / 2, g.v((if (total < 0) tips.minOrNull() else tips.maxOrNull()) ?: 0.0), alpha)
                } else {
                    c.series.forEachIndexed { si, se ->
                        val value = se.data[i] ?: return@forEachIndexed
                        val top = g.rowTop(i) + si * (g.thick + 2 * d)
                        if (value != 0.0) drawPath(hbarPath(g.bar, top, g.thick, g.v(0.0), g.v(value), 4 * d), k.series[si], alpha = alpha)
                        endText(value, top + g.thick / 2, g.v(value), alpha)
                    }
                }
            }
        }
        at?.let { i ->
            val lines = seriesTip(c, i, k, g.totals.getOrNull(i))
            if (g.rowTop(i) + g.rowH < g.height / 2 || g.n < 4) Tip(k, c.x[i], lines, start = g.left, top = g.rowTop(i) + g.rowH)
            else Tip(k, c.x[i], lines, start = g.left, bottom = g.height - g.rowTop(i) + 4 * d)
        }
    }
}

// ---------- scatter: points on two measured axes, for trade-offs ----------

private class Placed(val text: String, val x: Float, val y: Float, val anchor: TextAnchor)

private class Sc(val c: Chart.Scatter, val width: Float, k: Kit) {
    val d = k.d
    val pts = c.points
    val n = pts.size
    val top = (if (c.yName != null) NAME_H + 6 else 8f) * d
    val height = top + (SCATTER_H + AXIS_H + (if (c.xName != null) NAME_H else 0f)) * d
    val yTicks = niceTicks(pts.minOf { it.first.y }, pts.maxOf { it.first.y })
    val yText = yTicks.map { chartNum(it, c.yUnit, true) }
    val left = yText.maxOf { it.length } * k.charW + 8 * d
    // Fewer x ticks on a phone; the last one's label is centered on the plot's right edge.
    val xTicks = niceTicks(pts.minOf { it.first.x }, pts.maxOf { it.first.x }, maxOf(2, floor((width - left) / (80 * d)).toInt()))
    val xText = xTicks.map { chartNum(it, c.xUnit, true) }
    val plotW = maxOf(40 * d, width - left - xText.last().length * k.charW / 2 - 2 * d)

    fun x(v: Double) = left + ((v - xTicks.first()) / (xTicks.last() - xTicks.first()).let { if (it == 0.0) 1.0 else it }).toFloat() * plotW
    fun y(v: Double) = top + SCATTER_H * d - ((v - yTicks.first()) / (yTicks.last() - yTicks.first()).let { if (it == 0.0) 1.0 else it }).toFloat() * SCATTER_H * d

    // Names beside their points, each on the first side where it hits nothing placed so far.
    val placed: List<Placed?> = run {
        val out = MutableList<Placed?>(n) { null }
        if (n <= LABEL_MAX) {
            val taken = pts.map { (p, _) -> Rect(x(p.x) - 5 * d, y(p.y) - 5 * d, x(p.x) + 5 * d, y(p.y) + 5 * d) }.toMutableList()
            pts.forEachIndexed { i, (p, _) ->
                val l = p.label ?: return@forEachIndexed
                val cx = x(p.x)
                val cy = y(p.y)
                val text = cutTo(l, 18)
                val w = text.length * k.charW
                val sides = listOf(
                    Placed(text, cx + 8 * d, cy, TextAnchor.START) to (cx + 7 * d to cx + 9 * d + w),
                    Placed(text, cx - 8 * d, cy, TextAnchor.END) to (cx - 9 * d - w to cx - 7 * d),
                    Placed(text, cx, cy - 12 * d, TextAnchor.MIDDLE) to (cx - w / 2 to cx + w / 2),
                    Placed(text, cx, cy + 12 * d, TextAnchor.MIDDLE) to (cx - w / 2 to cx + w / 2),
                )
                for ((side, span) in sides) {
                    val b = Rect(span.first, side.y - 7 * d, span.second, side.y + 7 * d)
                    val inside = b.left >= 0 && b.right <= width && b.top >= 0 && b.bottom <= top + (SCATTER_H + 4) * d
                    if (!inside || taken.any { it.overlaps(b) }) continue
                    taken.add(b)
                    out[i] = side
                    break
                }
            }
        }
        out
    }

    fun pick(px: Float, py: Float): Int? {
        var best: Int? = null
        var bestD = REACH * d
        pts.forEachIndexed { i, (p, _) ->
            val dist = hypot(x(p.x) - px, y(p.y) - py)
            if (dist < bestD) {
                best = i
                bestD = dist
            }
        }
        return best
    }
}

@Composable
private fun ScatterPlot(c: Chart.Scatter, width: Float, k: Kit) {
    val g = remember(c, width, k.charW) { Sc(c, width, k) }
    var at by remember(c) { mutableStateOf<Int?>(null) }
    val d = k.d
    val heightDp = with(LocalDensity.current) { g.height.toDp() }
    Box(Modifier.fillMaxWidth().height(heightDp)) {
        Canvas(Modifier.fillMaxWidth().height(heightDp).pointerInput(g) { detectTapGestures { p -> at = g.pick(p.x, p.y) } }) {
            c.yName?.let { label(k, it, 0f, NAME_H * d / 2, k.text2) }
            g.yTicks.forEachIndexed { i, tv ->
                drawLine(k.grid, Offset(g.left, g.y(tv)), Offset(g.left + g.plotW, g.y(tv)), d)
                label(k, g.yText[i], g.left - 8 * d, g.y(tv), k.text3, TextAnchor.END)
            }
            val ticksY = g.top + (SCATTER_H + 14) * d
            g.xTicks.forEachIndexed { i, tv ->
                drawLine(k.grid, Offset(g.x(tv), g.top), Offset(g.x(tv), g.top + SCATTER_H * d), d)
                label(k, g.xText[i], g.x(tv), ticksY, k.text3, TextAnchor.MIDDLE, middle = false)
            }
            c.xName?.let { label(k, it, g.left + g.plotW, ticksY + NAME_H * d, k.text2, TextAnchor.END) }
            val sel = at
            g.pts.forEachIndexed { i, (p, si) ->
                val alpha = if (sel == null || sel == i) 1f else DIM
                dot(k, Offset(g.x(p.x), g.y(p.y)), 4 * d, k.series[si], alpha)
                g.placed[i]?.let { label(k, it.text, it.x, it.y, k.text2, it.anchor, alpha = alpha) }
            }
            if (sel != null) g.pts[sel].let { (p, si) -> dot(k, Offset(g.x(p.x), g.y(p.y)), 5.5f * d, k.series[si]) }
        }
        at?.let { i ->
            val (p, si) = g.pts[i]
            val multi = c.series.size > 1
            val head = listOfNotNull(p.label, if (multi) c.names[si] else null).joinToString(" · ").ifEmpty { null }
            // The y row lines up under the x row, past its key.
            val lines = listOf(
                TipLine(chartNum(p.x, c.xUnit), c.xName ?: "x", if (multi) k.series[si] else null),
                TipLine(chartNum(p.y, c.yUnit), c.yName ?: "y", null, indent = multi),
            )
            val cx = g.x(p.x)
            val cy = g.y(p.y)
            val start = if (cx < width / 2) cx + 12 * d else null
            val end = if (cx < width / 2) null else width - cx + 12 * d
            if (cy < g.top + SCATTER_H * d / 2) Tip(k, head, lines, start, end, top = cy + 8 * d)
            else Tip(k, head, lines, start, end, bottom = g.height - cy + 8 * d)
        }
    }
}

// ---------- meters: how full things are, a bar per row in the error color from its warn value on ----------

@Composable
private fun Meters(c: Chart.Meter, color: Color) {
    val t = LocalTokens.current
    Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
        for (r in c.rows) Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
            Row {
                Text(r.label, Modifier.weight(1f), fontSize = 14.sp, color = color, maxLines = 1, overflow = TextOverflow.Ellipsis)
                Spacer(Modifier.width(12.dp))
                Text("${chartNum(r.value, c.unit)} / ${chartNum(r.max, c.unit)}", fontSize = 14.sp, color = t.text2,
                    style = TextStyle(fontFeatureSettings = "tnum"))
            }
            Box(Modifier.fillMaxWidth().height(8.dp).clip(RoundedCornerShape(4.dp)).background(t.containerHigh)) {
                Box(Modifier.fillMaxWidth((r.value / r.max).toFloat().coerceIn(0f, 1f)).fillMaxHeight().clip(RoundedCornerShape(4.dp))
                    .background(if (r.over) t.error else t.primary))
            }
        }
    }
}

// ---------- ranges: a span from low to high a row, such as a price across shops, with a mark inside it ----------

private class Rng(val c: Chart.Range, val width: Float, k: Kit) {
    val d = k.d
    val n = c.rows.size
    // On a phone each label goes over its span; wider, to its left.
    val narrow = width < NARROW * d
    val rowH = (if (narrow) 40f else 24f) * d
    val cut = if (narrow) floor(width / k.charW).toInt() else floor((width * 0.35f - 10 * d) / k.charW).toInt().coerceIn(4, 18)
    val left = if (narrow) 0f else minOf(c.rows.maxOf { it.label.length }, cut) * k.charW + 10 * d
    val plotX = left + c.rows.maxOf { chartNum(it.low, c.unit).length } * k.charW + 8 * d
    val plotW = maxOf(40 * d, width - plotX - c.rows.maxOf { chartNum(it.high, c.unit).length } * k.charW - 8 * d)
    val lo = c.rows.minOf { it.low }
    val hi = c.rows.maxOf { it.high }
    // The axis spans the values, not zero: ranges float. Its ticks are the round values inside it.
    val ticks = niceTicks(lo, hi, maxOf(2, floor(plotW / (50 * d)).toInt())).filter { it in lo..hi }
    val plotH = n * rowH
    val height = plotH + AXIS_H * d

    fun v(value: Double) = plotX + if (hi > lo) ((value - lo) / (hi - lo)).toFloat() * plotW else plotW / 2
    fun mid(i: Int) = i * rowH + if (narrow) 27 * d else rowH / 2
    fun pick(py: Float) = floor(py / rowH).toInt().coerceIn(0, n - 1)
}

@Composable
private fun RangePlot(c: Chart.Range, width: Float, k: Kit) {
    val g = remember(c, width, k.charW) { Rng(c, width, k) }
    var at by remember(c) { mutableStateOf<Int?>(null) }
    val d = k.d
    val heightDp = with(LocalDensity.current) { g.height.toDp() }
    Box(Modifier.fillMaxWidth().height(heightDp)) {
        Canvas(Modifier.fillMaxWidth().height(heightDp).pointerInput(g) { detectTapGestures { p -> g.pick(p.y).let { at = if (at == it) null else it } } }) {
            for (tv in g.ticks) {
                drawLine(k.grid, Offset(g.v(tv), 0f), Offset(g.v(tv), g.plotH), d)
                label(k, chartNum(tv, c.unit, true), g.v(tv), g.height - 6 * d, k.text3, TextAnchor.MIDDLE, middle = false)
            }
            val sel = at
            c.rows.forEachIndexed { i, r ->
                val alpha = if (sel == null || sel == i) 1f else DIM
                val cy = g.mid(i)
                // A span with no width still shows, as a short pill.
                val (x0, x1) = if (g.v(r.high) - g.v(r.low) < 4 * d) g.v(r.low) - 2 * d to g.v(r.low) + 2 * d else g.v(r.low) to g.v(r.high)
                label(k, cutTo(r.label, g.cut), 0f, if (g.narrow) cy - 18 * d else cy, k.text2, alpha = alpha)
                drawRoundRect(k.series[0], Offset(x0, cy - SPAN_H * d / 2), Size(x1 - x0, SPAN_H * d), CornerRadius(minOf(4 * d, (x1 - x0) / 2)), alpha = alpha)
                label(k, chartNum(r.low, c.unit), x0 - 6 * d, cy, k.text2, TextAnchor.END, alpha = alpha)
                if (r.high != r.low) label(k, chartNum(r.high, c.unit), x1 + 6 * d, cy, k.text2, alpha = alpha)
                r.mark?.let { dot(k, Offset(g.v(it), cy), 4 * d, k.text, alpha) }
            }
        }
        at?.let { i ->
            val r = c.rows[i]
            val lines = listOf(TipLine("${chartNum(r.low, c.unit)} – ${chartNum(r.high, c.unit)}", null, null)) +
                listOfNotNull(r.mark?.let { TipLine(chartNum(it, c.unit), c.markName, null) })
            if (g.mid(i) < g.plotH / 2 || g.n < 4) Tip(k, r.label, lines, start = g.left, top = (i + 1) * g.rowH)
            else Tip(k, r.label, lines, start = g.left, bottom = g.height - i * g.rowH + 4 * d)
        }
    }
}

// ---------- timeline: dated events, or spans with an end, along one axis; lanes split them into rows ----------

private enum class Side { RIGHT, LEFT, UNDER }

/** An event where it's drawn: its mark from [x0] to [x1], its label at [lx] on [side], and [room0] to [room1] the room both take. */
private class Ev(
    val e: Chart.Timeline.Event, val span: Boolean, val x0: Float, val x1: Float, val text: String, val side: Side, val lx: Float, val room0: Float, val room1: Float,
) {
    var track = 0
}

private class Tl(val c: Chart.Timeline, val width: Float, k: Kit) {
    val d = k.d
    val pad = 5 * d
    val plotW = maxOf(40 * d, width - 2 * pad)
    // From the first day to the end of the last.
    val lo = c.events.minOf { it.first }
    val hi = c.events.maxOf { it.last + 1 }
    val ticks = timeTicks(lo, hi, plotW, 64 * d)
    val laneH = if (c.named) LANE_H * d else 0f
    val placed: List<Ev>
    val laneTop: List<Float>
    val plotH: Float
    val height: Float

    fun x(t: Double) = pad + ((t - lo) / (hi - lo)).toFloat() * plotW

    init {
        placed = c.events.map { e ->
            val span = e.end != null
            val mid = x((e.first + e.last + 1) / 2.0)
            val x0 = if (span) x(e.first.toDouble()) else mid - 4 * d
            val x1 = if (span) maxOf(x(e.last + 1.0), x0 + EVENT_H * d) else mid + 4 * d
            val full = e.label.length * k.charW
            // Beside the mark, right first; where neither side has room, on the track below it.
            val side = if (width - x1 - 6 * d >= full) Side.RIGHT else if (x0 - 6 * d >= full) Side.LEFT else Side.UNDER
            val text = cutTo(e.label, floor(width / k.charW).toInt())
            val w = text.length * k.charW
            val lx = when (side) {
                Side.RIGHT -> x1 + 6 * d
                Side.LEFT -> x0 - 6 * d
                Side.UNDER -> minOf(width - w, maxOf(0f, x0))
            }
            val (r0, r1) = when (side) {
                Side.RIGHT -> x0 to lx + w
                Side.LEFT -> lx - w to x1
                Side.UNDER -> minOf(x0, lx) to maxOf(x1, lx + w)
            }
            Ev(e, span, x0, x1, text, side, lx, r0, r1)
        }
        // Each lane's events on the first track where they hit nothing; a label under its mark takes the track below too.
        var y = 4 * d
        laneTop = c.lanes.map { name ->
            val ends = ArrayList<Float>()
            fun free(t: Int, from: Float) = (ends.getOrNull(t) ?: Float.NEGATIVE_INFINITY) + 8 * d <= from
            fun take(t: Int, to: Float) {
                while (ends.size <= t) ends.add(Float.NEGATIVE_INFINITY)
                ends[t] = to
            }
            for (e in placed) {
                if (e.e.lane != name) continue
                val under = e.side == Side.UNDER
                var t = 0
                while (!free(t, e.room0) || (under && !free(t + 1, e.room0))) t++
                take(t, e.room1)
                if (under) take(t + 1, e.room1)
                e.track = t
            }
            val top = y
            y += laneH + ends.size * TRACK * d
            top
        }
        plotH = y + 4 * d
        height = plotH + AXIS_H * d
    }

    fun rowY(e: Ev) = laneTop[c.lanes.indexOf(e.e.lane)] + laneH + (e.track + 0.5f) * TRACK * d

    fun pick(px: Float, py: Float): Int? {
        var best: Int? = null
        var bestD = REACH * d
        placed.forEachIndexed { i, e ->
            val dy = py - rowY(e)
            if (dy < -TRACK * d / 2 || dy > (if (e.side == Side.UNDER) 1.5f else 0.5f) * TRACK * d) return@forEachIndexed
            val dist = if (px < e.room0) e.room0 - px else if (px > e.room1) px - e.room1 else 0f
            if (dist < bestD) {
                best = i
                bestD = dist
            }
        }
        return best
    }
}

@Composable
private fun TimelinePlot(c: Chart.Timeline, width: Float, k: Kit) {
    val g = remember(c, width, k.charW) { Tl(c, width, k) }
    var at by remember(c) { mutableStateOf<Int?>(null) }
    val d = k.d
    val heightDp = with(LocalDensity.current) { g.height.toDp() }
    val bold = remember(k.style) { k.style.copy(fontWeight = FontWeight.SemiBold) }
    Box(Modifier.fillMaxWidth().height(heightDp)) {
        Canvas(Modifier.fillMaxWidth().height(heightDp).pointerInput(g) { detectTapGestures { p -> g.pick(p.x, p.y).let { at = if (at == it) null else it } } }) {
            for (tk in g.ticks) {
                val tx = g.x(tk.day.toDouble())
                val w = tk.text.length * k.charW
                val anchor = if (tx - w / 2 < 0) TextAnchor.START else if (tx + w / 2 > width) TextAnchor.END else TextAnchor.MIDDLE
                drawLine(k.grid, Offset(tx, 0f), Offset(tx, g.plotH), d)
                label(k, tk.text, tx, g.height - 6 * d, k.text3, anchor, middle = false)
            }
            if (c.named) c.lanes.forEachIndexed { li, name ->
                if (li > 0) drawLine(k.outline, Offset(0f, g.laneTop[li] - 2 * d), Offset(width, g.laneTop[li] - 2 * d), d)
                label(k, name.ifEmpty { "Other" }, 0f, g.laneTop[li] + LANE_H * d / 2, k.text2, style = bold)
            }
            val sel = at
            g.placed.forEachIndexed { i, e ->
                val alpha = if (sel == null || sel == i) 1f else DIM
                val cy = g.rowY(e)
                if (e.span) drawRoundRect(k.series[0], Offset(e.x0, cy - EVENT_H * d / 2), Size(e.x1 - e.x0, EVENT_H * d), CornerRadius(EVENT_H * d / 2), alpha = alpha)
                else dot(k, Offset((e.x0 + e.x1) / 2, cy), 4 * d, k.series[0], alpha)
                label(k, e.text, e.lx, if (e.side == Side.UNDER) cy + TRACK * d else cy, k.text2, if (e.side == Side.LEFT) TextAnchor.END else TextAnchor.START, alpha = alpha)
            }
        }
        at?.let { i ->
            val e = g.placed[i]
            val cy = g.rowY(e)
            val x = if (e.span) e.x0 else (e.x0 + e.x1) / 2
            val lines = listOf(TipLine(e.e.label, if (c.named && e.e.lane.isNotEmpty()) e.e.lane else null, null))
            val start = if (x < width / 2) x + 12 * d else null
            val end = if (x < width / 2) null else width - x + 12 * d
            if (cy < g.plotH / 2) Tip(k, e.e.dates, lines, start, end, top = cy + TRACK * d / 2)
            else Tip(k, e.e.dates, lines, start, end, bottom = g.height - cy + TRACK * d / 2)
        }
    }
}

// ---------- calendar: a value a day as a grid of weeks, Monday first ----------

private val WEEKDAYS = listOf("Mon", "", "Wed", "", "Fri", "", "")

private class Cal(val c: Chart.Calendar, width: Float, k: Kit) {
    val d = k.d
    private val span = weeksOf(c.days.map { it.day })
    val start = span.first
    val weeks = span.second
    // In dp, as chart.js has them in px: cells as big as the width allows, 14 at the most.
    private val fit = floor((width / d - CAL_LEFT) / weeks)
    private val gap = if (fit >= 10) 2f else 1f
    val cell = (fit - gap).coerceIn(3f, 14f) * d
    val pitch = cell + gap * d
    val height = CAL_TOP * d + 7 * pitch
    // From zero, so a day with nothing (no failed backups) reads as empty.
    private val lo = minOf(0.0, c.days.minOf { it.value })
    private val hi = c.days.maxOf { it.value }
    val index = c.days.withIndex().associate { (i, day) -> day.day to i }
    // Precompute month header positions once so redraws avoid 378x LocalDate.ofEpochDay allocations.
    val monthLabels: List<Pair<Float, String>> = run {
        val out = ArrayList<Pair<Float, String>>(14)
        var named = Float.NEGATIVE_INFINITY
        for (w in 0 until weeks) {
            val base = start + w * 7
            var first: Long? = null
            for (wd in 0..6) {
                val day = base + wd
                if (monthDay(day).second == 1) { first = day; break }
            }
            val namedDay = first ?: if (w == 0) base + 6 else null
            val lx = CAL_LEFT * d + w * pitch
            if (namedDay != null && lx - named >= 3 * k.charW + 6 * d) {
                out.add(lx to monthName(monthDay(namedDay).first))
                named = lx
            }
        }
        out
    }

    fun strength(v: Double) = if (hi > lo) ((v - lo) / (hi - lo)).toFloat() else 1f
    fun spot(day: Long): Offset {
        val n = (day - start).toInt()
        return Offset(CAL_LEFT * d + n / 7 * pitch, CAL_TOP * d + n % 7 * pitch)
    }
    fun pick(px: Float, py: Float): Int? {
        val w = floor((px - CAL_LEFT * d) / pitch).toInt()
        val wd = floor((py - CAL_TOP * d) / pitch).toInt()
        if (w < 0 || w >= weeks || wd < 0 || wd > 6) return null
        return index[start + w * 7 + wd]
    }
}

@Composable
private fun CalendarPlot(c: Chart.Calendar, width: Float, k: Kit) {
    val g = remember(c, width, k.charW) { Cal(c, width, k) }
    var at by remember(c) { mutableStateOf<Int?>(null) }
    val d = k.d
    val heightDp = with(LocalDensity.current) { g.height.toDp() }
    Box(Modifier.fillMaxWidth().height(heightDp)) {
        Canvas(Modifier.fillMaxWidth().height(heightDp).pointerInput(g) { detectTapGestures { p -> g.pick(p.x, p.y).let { at = if (at == it) null else it } } }) {
            WEEKDAYS.forEachIndexed { wd, name -> if (name.isNotEmpty()) label(k, name, 0f, CAL_TOP * d + wd * g.pitch + g.cell / 2, k.text2) }
            for ((lx, mName) in g.monthLabels) {
                label(k, mName, lx, (CAL_TOP - 6) * d, k.text3, middle = false)
            }
            val sel = at
            val corner = CornerRadius(minOf(2 * d, g.cell / 3))
            val box = Size(g.cell, g.cell)
            for (w in 0 until g.weeks) {
                val base = g.start + w * 7
                val lx = CAL_LEFT * d + w * g.pitch
                for (wd in 0..6) {
                    val day = base + wd
                    val i = g.index[day]
                    val s = i?.let { g.strength(c.days[it].value) } ?: 0f
                    val at0 = Offset(lx, CAL_TOP * d + wd * g.pitch)
                    if (s == 0f) drawRoundRect(k.grid, at0, box, corner) else drawRoundRect(k.series[0], at0, box, corner, alpha = 0.2f + 0.8f * s)
                    if (i != null && i == sel) drawRoundRect(k.text, at0, box, corner, style = Stroke(1.5f * d))
                }
            }
        }
        at?.let { i ->
            val day = c.days[i]
            val p = g.spot(day.day)
            val start = if (p.x < width / 2) p.x + g.cell + 8 * d else null
            val end = if (p.x < width / 2) null else width - p.x + 8 * d
            val lines = listOf(TipLine(chartNum(day.value, c.unit), null, null))
            if (p.y < g.height / 2) Tip(k, dateText(day.date), lines, start, end, top = p.y)
            else Tip(k, dateText(day.date), lines, start, end, bottom = g.height - p.y - g.cell)
        }
    }
}

// ---------- treemap: parts of a whole as boxes sized by value, largest first ----------

@Composable
private fun TreemapPlot(c: Chart.Treemap, width: Float, k: Kit) {
    val d = k.d
    val h = TREE_H * d
    val tiles = remember(c, width) { squarify(c.items.map { it.value }, width, h) }
    var at by remember(c) { mutableStateOf<Int?>(null) }
    val max = c.items[0].value
    val total = remember(c) { c.items.sumOf { it.value } }
    val bold = remember(k.style) { k.style.copy(fontWeight = FontWeight.SemiBold) }
    fun pick(p: Offset) = tiles.firstOrNull { p.x >= it.x && p.x < it.x + it.w && p.y >= it.y && p.y < it.y + it.h }?.i
    Box(Modifier.fillMaxWidth().height(TREE_H.dp)) {
        Canvas(Modifier.fillMaxWidth().height(TREE_H.dp).pointerInput(tiles) { detectTapGestures { p -> pick(p).let { at = if (at == it) null else it } } }) {
            val sel = at
            for (t in tiles) {
                val item = c.items[t.i]
                // A 2dp gap between boxes.
                val at0 = Offset(t.x + d, t.y + d)
                val box = Size(maxOf(0f, t.w - 2 * d), maxOf(0f, t.h - 2 * d))
                val corner = CornerRadius(minOf(4 * d, t.w / 4, t.h / 4))
                drawRoundRect(k.series[0], at0, box, corner, alpha = 0.15f + 0.45f * (item.value / max).toFloat())
                if (t.i == sel) drawRoundRect(k.text, at0, box, corner, style = Stroke(1.5f * d))
                if (t.w < 56 * d || t.h < 30 * d) continue
                val cut = floor((t.w - 2 * TILE_PAD * d) / k.charW).toInt()
                label(k, cutTo(item.label, cut), t.x + TILE_PAD * d, t.y + (TILE_PAD + 9) * d, k.text, middle = false, style = bold)
                if (t.h >= 44 * d) label(k, cutTo(chartNum(item.value, c.unit), cut), t.x + TILE_PAD * d, t.y + (TILE_PAD + 24) * d, k.text2, middle = false)
            }
        }
        at?.let { i ->
            val item = c.items[i]
            val t = tiles.first { it.i == i }
            val lines = listOf(TipLine(chartNum(item.value, c.unit), chartNum(100 * item.value / total, "%"), null))
            val start = maxOf(0f, minOf(t.x, width - 160 * d))
            if (t.y + t.h + 4 * d < h - 40 * d) Tip(k, item.label, lines, start = start, top = t.y + t.h + 4 * d)
            else Tip(k, item.label, lines, start = start, bottom = h - t.y + 4 * d)
        }
    }
}

// ---------- matrix and compare: tables in the reply's style, the cells that win tinted ----------

private class Cell(val text: String, val tint: Color? = null, val best: Boolean = false, val none: Boolean = false)

/** A row: its name, then its cells; [same] when it's the same for each, so it says nothing about which to pick. */
private class TRow(val name: String, val cells: List<Cell>, val same: Boolean = false)

@Composable
private fun ChartTable(head: List<AnnotatedString>, rows: List<TRow>) {
    val t = LocalTokens.current
    val shade = remember { Color.Black.copy(alpha = .45f) }
    val tnum = remember { TextStyle(fontFeatureSettings = "tnum") }
    BoxWithConstraints(Modifier.fillMaxWidth()) {
        val scroll = rememberScrollState()
        // The columns share the width: the names 112dp at the least, the values 88dp.
        val even = maxWidth / (head.size + 1)
        val name = maxOf(112.dp, even)
        val cell = if (even >= 112.dp) even else maxOf(88.dp, (maxWidth - name) / head.size)
        val totalW = name + cell * head.size
        Box(
            Modifier
                .clip(RoundedCornerShape(16.dp))
                .background(MaterialTheme.colorScheme.surfaceContainer)
                .drawWithContent {
                    drawContent()
                    // Draw edge fades in the draw phase so scrolling never triggers IntrinsicSize or recomposition.
                    val fw = 16.dp.toPx()
                    if (scroll.canScrollForward) {
                        drawRect(
                            Brush.horizontalGradient(listOf(Color.Transparent, shade), startX = size.width - fw, endX = size.width),
                            topLeft = Offset(size.width - fw, 0f),
                            size = Size(fw, size.height),
                        )
                    }
                    if (scroll.canScrollBackward) {
                        drawRect(
                            Brush.horizontalGradient(listOf(shade, Color.Transparent), startX = 0f, endX = fw),
                            topLeft = Offset.Zero,
                            size = Size(fw, size.height),
                        )
                    }
                },
        ) {
            Box(Modifier.sideScroll(scroll)) {
                Column(Modifier.width(totalW)) {
                    Row(Modifier.width(totalW)) {
                        Spacer(Modifier.width(name))
                        for (h in head) Text(
                            h, Modifier.width(cell).padding(horizontal = 12.dp, vertical = 10.dp),
                            fontSize = 13.sp, lineHeight = 18.sp, fontWeight = FontWeight.SemiBold, color = t.text2,
                        )
                    }
                    for (r in rows) {
                        Box(Modifier.width(totalW).height(1.dp).background(MaterialTheme.colorScheme.surfaceContainerHighest))
                        Row(
                            Modifier
                                .width(totalW)
                                .drawBehind {
                                    // Draw cell tints across full row height without IntrinsicSize.Min.
                                    val namePx = name.toPx()
                                    val cellPx = cell.toPx()
                                    r.cells.forEachIndexed { ci, c ->
                                        c.tint?.let { tint ->
                                            drawRect(tint, topLeft = Offset(namePx + ci * cellPx, 0f), size = Size(cellPx, size.height))
                                        }
                                    }
                                },
                        ) {
                            Text(
                                r.name, Modifier.width(name).padding(horizontal = 12.dp, vertical = 10.dp),
                                fontSize = 13.sp, lineHeight = 18.sp, fontWeight = FontWeight.SemiBold, color = if (r.same) t.text3 else t.text,
                            )
                            for (c in r.cells) Text(
                                c.text, Modifier.width(cell).padding(horizontal = 12.dp, vertical = 10.dp),
                                fontSize = 13.sp, lineHeight = 18.sp, fontWeight = if (c.best) FontWeight.SemiBold else null,
                                color = if (c.none || r.same) t.text3 else t.text, style = tnum,
                            )
                        }
                    }
                }
            }
        }
    }
}

// A value without its unit, which its column's head carries: 1,200 under "price $".
private fun bare(v: Double, unit: String?): String {
    val t = chartNum(v, unit)
    if (unit == null) return t
    return if (t.endsWith(" $unit")) t.dropLast(unit.length + 1) else t.replaceFirst(unit, "")
}

@Composable
private fun MatrixTable(c: Chart.Matrix) {
    val t = LocalTokens.current
    val head = remember(c, t.text3) {
        c.columns.map { col ->
            buildAnnotatedString {
                append(col.name)
                col.unit?.let { withStyle(SpanStyle(fontWeight = FontWeight.Normal, color = t.text3)) { append(" $it") } }
            }
        }
    }
    val rows = remember(c, t.chart) {
        c.rows.mapIndexed { ri, name ->
            TRow(name, c.columns.mapIndexed { ci, col ->
                val v = c.values[ri][ci]
                val rank = c.rank(ri, ci)
                // 8% of the chart color at the worst to 50% at the best; the text stays readable on both.
                Cell(v?.let { bare(it, col.unit) } ?: "–", rank?.let { t.chart[0].copy(alpha = (0.08 + 0.42 * it).toFloat()) }, best = rank == 1.0, none = v == null)
            })
        }
    }
    Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
        ChartTable(head, rows)
        Text("A stronger shade is better in each column.", fontSize = 12.sp, color = t.text3)
    }
}

@Composable
private fun CompareTable(c: Chart.Compare) {
    val t = LocalTokens.current
    val head = remember(c) { c.columns.map { AnnotatedString(it) } }
    val rows = remember(c, t.chart) {
        c.rows.map { r ->
            TRow(r.label, r.values.mapIndexed { ci, v ->
                val best = v != null && r.best == ci
                Cell(v ?: "–", if (best) t.chart[0].copy(alpha = 0.22f) else null, best = best, none = v == null)
            }, same = r.same)
        }
    }
    ChartTable(head, rows)
}
