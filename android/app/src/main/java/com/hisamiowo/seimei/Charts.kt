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
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Rect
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
import androidx.compose.ui.text.TextMeasurer
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.drawText
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.rememberTextMeasurer
import androidx.compose.ui.text.style.TextOverflow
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

private enum class TextAnchor { START, MIDDLE, END }

/** What every plot draws with: dp in px, the tick text and its average character width, and the theme's colors. */
private class Kit(
    val d: Float, val charW: Float, val measurer: TextMeasurer, val style: TextStyle, val series: List<Color>, val text: Color,
    val text2: Color, val text3: Color, val grid: Color, val outline: Color, val bg: Color, val tipBg: Color,
)

private class TipLine(val value: String, val name: String?, val color: Color?, val indent: Boolean = false)

/** A chart block: title, legend for two or more series, then the plot; a tap or a drag reads a mark out. */
@OptIn(ExperimentalLayoutApi::class)
@Composable
fun ChartView(c: Chart, color: Color) {
    val t = LocalTokens.current
    Column(
        Modifier.widthIn(max = 560.dp).fillMaxWidth().clearAndSetSemantics { contentDescription = describe(c) },
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        c.title?.let { Text(it, fontSize = 14.sp, fontWeight = FontWeight.SemiBold, color = color) }
        val (names, shape) = when (c) {
            is Chart.Columns -> c.names to if (c.bar) "swatch" else "key"
            is Chart.Scatter -> c.names to "point"
            is Chart.Meter -> emptyList<String>() to ""
        }
        if (names.size > 1) FlowRow(horizontalArrangement = Arrangement.spacedBy(16.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
            names.forEachIndexed { i, name ->
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Box(legendMark(shape).background(t.chart[i]))
                    Spacer(Modifier.width(6.dp))
                    Text(name, fontSize = 12.sp, color = t.text2)
                }
            }
        }
        if (c is Chart.Meter) Meters(c, color) else Plot(c)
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
    val rows = t.drop(1).joinToString(". ") { r ->
        r.withIndex().filter { it.value.isNotEmpty() }.joinToString(", ") { (j, v) -> if (head.getOrNull(j).isNullOrEmpty()) v else "${head[j]} $v" }
    }
    return "${c.title ?: "Chart"}. $rows"
}

@Composable
private fun Plot(c: Chart) {
    BoxWithConstraints(Modifier.fillMaxWidth()) {
        val density = LocalDensity.current
        val d = density.density
        val width = if (constraints.maxWidth == Constraints.Infinity) 360 * d else constraints.maxWidth.toFloat()
        val measurer = rememberTextMeasurer()
        val style = TextStyle(fontSize = 11.5.sp, fontFamily = Sans, fontFeatureSettings = "tnum")
        val charW = remember(measurer, style) { measurer.measure("0123456789", style).size.width / 10f }
        val t = LocalTokens.current
        val k = Kit(d, charW, measurer, style, t.chart, t.text, t.text2, t.text3, t.containerHigh, t.outline, t.surface, t.containerHighest)
        when (c) {
            is Chart.Columns -> if (c.bar && c.horizontal) RowsPlot(c, width, k) else ColumnsPlot(c, width, k)
            is Chart.Scatter -> ScatterPlot(c, width, k)
            is Chart.Meter -> {}
        }
    }
}

// ---------- drawing helpers ----------

private fun DrawScope.label(
    k: Kit, s: String, x: Float, y: Float, color: Color, anchor: TextAnchor = TextAnchor.START, middle: Boolean = true, alpha: Float = 1f,
) {
    val l = k.measurer.measure(s, k.style)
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
private fun barPath(x: Float, w: Float, base: Float, end: Float, radius: Float) = Path().apply {
    val r = minOf(radius, w / 2, abs(base - end))
    val e = if (end < base) end + r else end - r
    moveTo(x, base)
    lineTo(x, e)
    quadraticTo(x, end, x + r, end)
    lineTo(x + w - r, end)
    quadraticTo(x + w, end, x + w, e)
    lineTo(x + w, base)
    close()
}

private fun hbarPath(y: Float, h: Float, base: Float, end: Float, radius: Float) = Path().apply {
    val r = minOf(radius, h / 2, abs(base - end))
    val e = if (end > base) end - r else end + r
    moveTo(base, y)
    lineTo(e, y)
    quadraticTo(end, y, end, y + r)
    lineTo(end, y + h - r)
    quadraticTo(end, y + h, e, y + h)
    lineTo(base, y + h)
    close()
}

// A line through the values, lifting the pen over gaps.
private fun linePath(data: List<Double?>, x: (Int) -> Float, y: (Double) -> Float) = Path().apply {
    var pen = false
    data.forEachIndexed { i, v ->
        if (v == null) {
            pen = false
        } else {
            if (pen) lineTo(x(i), y(v)) else moveTo(x(i), y(v))
            pen = true
        }
    }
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
    val out = ArrayList<Seg>()
    stack.forEachIndexed { si, sp ->
        if (sp == null) return@forEachIndexed
        val (from, to) = sp
        val base = if (from == 0.0) at(0.0) else at(from) + (if (to > 0) 2 else -2) * d * up
        val outer = stack.drop(si + 1).none { o -> o != null && (o.second > 0) == (to > 0) }
        if (abs(base - at(to)) >= 1) out.add(Seg(si, base, at(to), outer))
    }
    return out
}

private fun seriesTip(c: Chart.Columns, i: Int, k: Kit): List<TipLine> {
    val single = c.series.size == 1
    val lines = c.series.mapIndexed { si, se -> TipLine(se.data[i]?.let { chartNum(it, c.unit) } ?: "–", if (single) null else c.names[si], k.series[si]) }
    val total = if (c.isStacked) stackTotals(c)[i] else null
    return if (total != null) lines + TipLine(chartNum(total, c.unit), "total", null, indent = true) else lines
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
    val n = c.x.size
    val spans = if (c.isStacked) stackSpans(c) else emptyList()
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
        step = if (every) 1 else ceil(n / maxOf(1f, floor(plotW / labelW))).toInt()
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
                drawLine(k.text3, Offset(g.left, y), Offset(g.left + g.plotW, y), d, pathEffect = dash(d))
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
                g.spans.forEachIndexed { i, stack ->
                    for (sg in segments(stack, g::y, d)) {
                        drawPath(barPath(g.x(i) - barW / 2, barW, sg.base, sg.end, if (sg.outer) 4 * d else 0f), k.series[sg.si], alpha = alphaOf(i))
                    }
                }
            } else if (c.bar) {
                c.series.forEachIndexed { si, se ->
                    se.data.forEachIndexed { i, v ->
                        if (v == null || v == 0.0) return@forEachIndexed
                        val bx = g.x(i) - groupW / 2 + si * (barW + 2 * d) + (groupW - per * barW - 2 * d * (per - 1)) / 2
                        drawPath(barPath(bx, barW, g.y(0.0), g.y(v), 4 * d), k.series[si], alpha = alphaOf(i))
                    }
                }
            } else {
                c.series.forEachIndexed { si, se ->
                    drawPath(linePath(se.data, g::x, g::y), k.series[si], style = Stroke(2 * d, cap = StrokeCap.Round, join = StrokeJoin.Round))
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
            if (x < width / 2) Tip(k, c.x[i], seriesTip(c, i, k), start = x + 12 * d, top = 0f)
            else Tip(k, c.x[i], seriesTip(c, i, k), end = width - x + 12 * d, top = 0f)
        }
    }
}

// ---------- horizontal bars: a row each, for rankings and long names ----------

private class HRows(val c: Chart.Columns, val width: Float, k: Kit) {
    val d = k.d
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
                drawLine(k.text3, Offset(g.v(r.value), g.refTop - 2 * d), Offset(g.v(r.value), g.height), d, pathEffect = dash(d))
                label(k, r.label, g.v(r.value), REF_H * d / 2 - 2 * d, k.text2, TextAnchor.MIDDLE, middle = false)
            }
            val sel = at
            fun endText(value: Double, cy: Float, x: Float, alpha: Float) =
                label(k, chartNum(value, c.unit), if (value < 0) x - 6 * d else x + 6 * d, cy, k.text2, if (value < 0) TextAnchor.END else TextAnchor.START, alpha = alpha)
            for (i in 0 until g.n) {
                val alpha = if (sel == null || sel == i) 1f else DIM
                if (c.isStacked) {
                    val stack = g.spans[i]
                    for (sg in segments(stack, g::v, d)) {
                        drawPath(hbarPath(g.rowTop(i), g.thick, sg.base, sg.end, if (sg.outer) 4 * d else 0f), k.series[sg.si], alpha = alpha)
                    }
                    val total = g.totals[i]
                    val tips = stack.filterNotNull().map { it.second }
                    if (total != null) endText(total, g.rowTop(i) + g.thick / 2, g.v((if (total < 0) tips.minOrNull() else tips.maxOrNull()) ?: 0.0), alpha)
                } else {
                    c.series.forEachIndexed { si, se ->
                        val value = se.data[i] ?: return@forEachIndexed
                        val top = g.rowTop(i) + si * (g.thick + 2 * d)
                        if (value != 0.0) drawPath(hbarPath(top, g.thick, g.v(0.0), g.v(value), 4 * d), k.series[si], alpha = alpha)
                        endText(value, top + g.thick / 2, g.v(value), alpha)
                    }
                }
            }
        }
        at?.let { i ->
            val lines = seriesTip(c, i, k)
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
