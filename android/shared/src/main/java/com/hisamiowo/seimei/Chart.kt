package com.hisamiowo.seimei

import org.json.JSONArray
import org.json.JSONException
import org.json.JSONObject
import org.json.JSONTokener
import java.math.BigDecimal
import java.math.MathContext
import java.math.RoundingMode
import java.text.DecimalFormat
import java.text.DecimalFormatSymbols
import java.util.Locale
import kotlin.math.abs
import kotlin.math.floor
import kotlin.math.log10
import kotlin.math.pow

// ---------- charts in replies: a ```chart block holding JSON, checked by the rules of web/chart.js ----------

private val KINDS = listOf("line", "bar", "scatter", "meter")
// Past three series the colors stop telling apart for color-blind readers.
private const val MAX_SERIES = 3
private const val MAX_POINTS = 500
// Horizontal bars and meters take a row each.
private const val MAX_ROWS = 40
private const val MAX_REFS = 3

data class Ref(val value: Double, val label: String)
data class Series(val name: String?, val data: List<Double?>)
data class Point(val x: Double, val y: Double, val label: String?)
data class DotSeries(val name: String?, val points: List<Point>)
data class MeterRow(val label: String, val value: Double, val max: Double, val warn: Double?) {
    val over get() = value > max || (warn != null && value >= warn)
}

/** A chart a reply holds, as web/chart.js draws it. */
sealed interface Chart {
    val title: String?

    /** A line, or bars: one value per x label in each series. */
    data class Columns(
        override val title: String?, val bar: Boolean, val unit: String?, val x: List<String>, val series: List<Series>,
        val stacked: Boolean, val horizontal: Boolean, val refs: List<Ref>,
    ) : Chart {
        val isStacked get() = bar && stacked && series.size > 1
        val names get() = series.mapIndexed { i, s -> s.name?.takeIf { it.isNotEmpty() } ?: "Series ${i + 1}" }
    }

    data class Scatter(
        override val title: String?, val xName: String?, val xUnit: String?, val yName: String?, val yUnit: String?, val series: List<DotSeries>,
    ) : Chart {
        val names get() = series.mapIndexed { i, s -> s.name?.takeIf { it.isNotEmpty() } ?: "Series ${i + 1}" }
        /** Every point with its series, left to right. */
        val points: List<Pair<Point, Int>> =
            series.flatMapIndexed { si, d -> d.points.map { it to si } }.sortedWith(compareBy({ it.first.x }, { it.first.y }))
    }

    data class Meter(override val title: String?, val unit: String?, val rows: List<MeterRow>) : Chart
}

/** A chart block's chart, or the problem with it in words the agent can fix it from. */
class ChartParse(val chart: Chart?, val problem: String?)

private fun bad(problem: String) = ChartParse(null, problem)
private fun ok(c: Chart) = ChartParse(c, null)

// A field left out or set to null is absent.
private fun absent(v: Any?) = v == null || v == JSONObject.NULL
private fun num(v: Any?): Double? = (v as? Number)?.toDouble()?.takeIf { it.isFinite() }
private fun isText(v: Any?, max: Int, min: Int = 0) = v is String && v.length in min..max
private fun values(n: Int) = "$n value${if (n == 1) "" else "s"}"
private fun named(what: String, o: Any?, i: Int): String {
    val n = (o as? JSONObject)?.opt("name")
    return "$what ${if (n is String && n.isNotEmpty()) "\"$n\"" else "${i + 1}"}"
}
private fun list(a: JSONArray) = List(a.length()) { a.opt(it) }
private fun str(v: Any?) = (v as? String)?.takeIf { it.isNotEmpty() }

// A label as JavaScript's String() writes it: 2, not 2.0.
private fun label(v: Any?): String {
    if (v is String) return v
    val d = (v as Number).toDouble()
    return if (d == floor(d) && abs(d) < 1e15) d.toLong().toString() else d.toString()
}

fun parseChart(src: String): ChartParse {
    val v = try {
        val t = JSONTokener(src)
        t.nextValue().also { if (t.nextClean().code != 0) throw JSONException("text after the JSON value") }
    } catch (e: JSONException) {
        return bad("it isn't valid JSON (${e.message})")
    }
    val s = v as? JSONObject ?: return bad("it must be a JSON object")
    val type = (s.opt("type") as? String)?.takeIf { it in KINDS } ?: return bad("type must be one of ${KINDS.joinToString(", ")}")
    if (!absent(s.opt("title")) && !isText(s.opt("title"), 120)) return bad("title must be text, at most 120 characters")
    for (k in listOf("unit", "xUnit", "yUnit")) if (!absent(s.opt(k)) && !isText(s.opt(k), 12)) return bad("$k must be text, at most 12 characters")
    return when (type) {
        "scatter" -> scatter(s)
        "meter" -> meter(s)
        else -> columns(s, type == "bar")
    }
}

private fun columns(s: JSONObject, bar: Boolean): ChartParse {
    for (k in listOf("stacked", "horizontal")) if (!absent(s.opt(k)) && s.opt(k) !is Boolean) return bad("$k must be true or false")
    val xa = s.opt("x") as? JSONArray
    if (xa == null || xa.length() == 0) return bad("x must be a list of at least one label")
    if (xa.length() > MAX_POINTS) return bad("x has ${xa.length()} values, at most $MAX_POINTS")
    val x = list(xa)
    if (!x.all { num(it) != null || isText(it, 60) }) return bad("each x must be a number or text of at most 60 characters")
    val horizontal = s.opt("horizontal") == true
    if (bar && horizontal && x.size > MAX_ROWS) return bad("at most $MAX_ROWS horizontal bars")
    val sa = s.opt("series") as? JSONArray
    if (sa == null || sa.length() == 0) return bad("series must be a list of {\"name\", \"data\"}")
    if (sa.length() > MAX_SERIES) return bad("at most $MAX_SERIES series")
    val off = ArrayList<String>()
    val series = ArrayList<Series>()
    for ((i, se) in list(sa).withIndex()) {
        val which = named("series", se, i)
        val o = se as? JSONObject
        val data = o?.opt("data") as? JSONArray
        if (o == null || data == null) return bad("$which needs \"data\", a list of values")
        val name = o.opt("name")
        if (!absent(name) && !isText(name, 60)) return bad("$which: name must be text, at most 60 characters")
        val vs = list(data)
        if (!vs.all { absent(it) || num(it) != null }) return bad("$which: each value must be a number or null")
        if (vs.size != x.size) off.add("$which has ${values(vs.size)}")
        series.add(Series(name as? String, vs.map { num(it) }))
    }
    if (off.isNotEmpty()) return bad("x has ${values(x.size)} but ${off.joinToString(" and ")}")
    if (series.none { se -> se.data.any { it != null } }) return bad("no values")
    val refs = ArrayList<Ref>()
    val r = s.opt("refs")
    if (!absent(r)) {
        val ra = r as? JSONArray
        if (ra == null || ra.length() > MAX_REFS) return bad("refs must be a list of at most $MAX_REFS {\"value\", \"label\"}")
        for (o in list(ra)) {
            val value = num((o as? JSONObject)?.opt("value"))
            val l = (o as? JSONObject)?.opt("label")
            if (value == null || !isText(l, 40, 1)) return bad("each ref needs a number \"value\" and a \"label\" of at most 40 characters")
            refs.add(Ref(value, l as String))
        }
    }
    return ok(Chart.Columns(str(s.opt("title")), bar, str(s.opt("unit")), x.map(::label), series, s.opt("stacked") == true, horizontal, refs))
}

private fun scatter(s: JSONObject): ChartParse {
    for (k in listOf("xName", "yName")) if (!absent(s.opt(k)) && !isText(s.opt(k), 60)) return bad("$k must be text, at most 60 characters")
    val sa = s.opt("series") as? JSONArray
    if (sa == null || sa.length() == 0) return bad("series must be a list of {\"name\", \"points\"}")
    if (sa.length() > MAX_SERIES) return bad("at most $MAX_SERIES series")
    var n = 0
    val series = ArrayList<DotSeries>()
    for ((i, se) in list(sa).withIndex()) {
        val which = named("series", se, i)
        val o = se as? JSONObject
        val pa = o?.opt("points") as? JSONArray
        if (o == null || pa == null || pa.length() == 0) return bad("$which needs \"points\", a list of {\"x\", \"y\"}")
        val name = o.opt("name")
        if (!absent(name) && !isText(name, 60)) return bad("$which: name must be text, at most 60 characters")
        val points = ArrayList<Point>()
        for (p in list(pa)) {
            val po = p as? JSONObject
            val px = num(po?.opt("x"))
            val py = num(po?.opt("y"))
            val l = po?.opt("label")
            if (px == null || py == null || !(absent(l) || isText(l, 60, 1))) {
                return bad("$which: each point needs a number x and y, and a label of at most 60 characters if any")
            }
            points.add(Point(px, py, l as? String))
        }
        n += points.size
        series.add(DotSeries(name as? String, points))
    }
    if (n > MAX_POINTS) return bad("$n points, at most $MAX_POINTS in all")
    return ok(Chart.Scatter(str(s.opt("title")), str(s.opt("xName")), str(s.opt("xUnit")), str(s.opt("yName")), str(s.opt("yUnit")), series))
}

private fun meter(s: JSONObject): ChartParse {
    val ra = s.opt("rows") as? JSONArray
    if (ra == null || ra.length() == 0) return bad("rows must be a list of {\"label\", \"value\", \"max\"}")
    if (ra.length() > MAX_ROWS) return bad("at most $MAX_ROWS rows")
    val rows = ArrayList<MeterRow>()
    for ((i, r) in list(ra).withIndex()) {
        val o = r as? JSONObject
        val l = o?.opt("label")
        if (o == null || !isText(l, 60, 1)) return bad("row ${i + 1} needs a \"label\" of at most 60 characters")
        val which = "row \"$l\""
        val value = num(o.opt("value"))
        if (value == null || value < 0) return bad("$which: value must be a number, 0 or more")
        val max = num(o.opt("max"))
        if (max == null || max <= 0) return bad("$which: max must be a number above 0")
        val warn = num(o.opt("warn"))
        if (!absent(o.opt("warn")) && (warn == null || warn <= 0 || warn > max)) return bad("$which: warn must be a number above 0, at most max")
        rows.add(MeterRow(l as String, value, max, warn))
    }
    return ok(Chart.Meter(str(s.opt("title")), str(s.opt("unit")), rows))
}

// ---------- numbers ----------

// $ and the euro, pound, yen, ruble and rupee signs go in front.
private val CURRENCY = setOf("$", "\u20ac", "\u00a3", "\u00a5", "\u20bd", "\u20b9")
private val COMPACT = listOf(1e12 to "T", 1e9 to "B", 1e6 to "M", 1e3 to "K")

/** 1,284, 12.9K, 0.42, $4.2M, 87%, 3.1 GiB: chart.js's fmt. Compact from 1,000 up when [compact], as on an axis. */
fun chartNum(v: Double, unit: String?, compact: Boolean = false): String {
    val a = abs(v)
    val money = unit != null && unit in CURRENCY
    val n = if (compact && a >= 1000) compactNum(v) else {
        val f = DecimalFormat("#,##0", DecimalFormatSymbols(Locale.US))
        f.roundingMode = RoundingMode.HALF_UP
        // Money under 100 keeps its cents ($0.80), except on axis ticks.
        f.maximumFractionDigits = if (money && !compact && a < 100) 2 else if (a >= 100) 0 else if (a >= 10) 1 else 2
        f.minimumFractionDigits = if (money && !compact && a < 100 && v % 1 != 0.0) 2 else 0
        f.format(v)
    }
    if (unit.isNullOrEmpty()) return n
    if (money) return if (v < 0) "-$unit${n.drop(1)}" else "$unit$n"
    return if (unit == "%") "$n%" else "$n $unit"
}

private fun compactNum(v: Double): String {
    val a = abs(v)
    var i = COMPACT.indexOfFirst { a >= it.first }
    var r = BigDecimal(a / COMPACT[i].first).setScale(1, RoundingMode.HALF_UP)
    // 999,960 rounds to 1000K: that is 1M.
    if (r >= BigDecimal(1000) && i > 0) r = BigDecimal(a / COMPACT[--i].first).setScale(1, RoundingMode.HALF_UP)
    return (if (v < 0) "-" else "") + r.stripTrailingZeros().toPlainString() + COMPACT[i].second
}

/** Round tick values covering [lo0, hi0], about [count] of them. */
fun niceTicks(lo0: Double, hi0: Double, count: Int = 4): List<Double> {
    var lo = lo0
    var hi = hi0
    if (lo == hi) {
        val pad = (abs(lo) / 10).takeIf { it != 0.0 } ?: 1.0
        lo -= pad
        hi += pad
    }
    val raw = (hi - lo) / count
    val mag = 10.0.pow(floor(log10(raw)))
    val step = (listOf(1.0, 2.0, 2.5, 5.0, 10.0).firstOrNull { it * mag >= raw } ?: 10.0) * mag
    val out = ArrayList<Double>()
    var t = floor(lo / step) * step
    while (t < hi + step * 0.999 && out.size <= 20) {
        // Float steps drift (0.30000000000000004): round to the step's precision.
        out.add(BigDecimal(t).round(MathContext(12)).toDouble())
        t += step
    }
    return out
}

/** The chart's values as rows of text, a header row first: for screen readers and the watch. */
fun Chart.table(): List<List<String>> = when (this) {
    is Chart.Columns -> listOf(listOf("") + names) +
        x.mapIndexed { i, l -> listOf(l) + series.map { se -> se.data[i]?.let { chartNum(it, unit) } ?: "" } }
    is Chart.Scatter -> {
        val multi = series.size > 1
        listOf(listOf("") + (if (multi) listOf("") else emptyList()) + listOf(xName ?: "x", yName ?: "y")) + points.map { (p, si) ->
            listOf(p.label ?: "") + (if (multi) listOf(names[si]) else emptyList()) + listOf(chartNum(p.x, xUnit), chartNum(p.y, yUnit))
        }
    }
    is Chart.Meter -> listOf(listOf("", "value", "max")) + rows.map { listOf(it.label, chartNum(it.value, unit), chartNum(it.max, unit)) }
}
