package com.hisamiowo.seimei

import org.json.JSONArray
import org.json.JSONException
import org.json.JSONObject
import org.json.JSONTokener
import java.math.BigDecimal
import java.math.MathContext
import java.math.RoundingMode
import java.time.DateTimeException
import java.time.LocalDate
import java.text.DecimalFormat
import java.text.DecimalFormatSymbols
import java.util.Locale
import kotlin.math.abs
import kotlin.math.floor
import kotlin.math.log10
import kotlin.math.pow

// ---------- charts in replies: a ```chart block holding JSON, checked by the rules of web/chart.js ----------

private val KINDS = listOf("line", "bar", "scatter", "range", "matrix", "timeline", "meter", "calendar", "treemap", "compare")
// Past three series the colors stop telling apart for color-blind readers.
private const val MAX_SERIES = 3
private const val MAX_POINTS = 500
// Horizontal bars, ranges, meters and the rest take a row each.
private const val MAX_ROWS = 40
private const val MAX_REFS = 3
// A matrix's columns share the width of a phone.
private const val MAX_COLUMNS = 8
private const val MAX_EVENTS = 60
// Timeline lanes are told apart by row, not color, and each needs rows of its own.
private const val MAX_LANES = 8
// A calendar's days: a year, with a week to spare at each end.
private const val MAX_DAYS = 371
private const val MAX_WEEKS = 54
private const val MAX_TILES = 60
// Side by side, as many as fit across a phone.
private const val MAX_COMPARED = 4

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

    /** A span from low to high a row, such as a price across shops, with a mark inside it where it has one. */
    data class Range(override val title: String?, val unit: String?, val markName: String, val rows: List<Row>) : Chart {
        data class Row(val label: String, val low: Double, val high: Double, val mark: Double?)
        val marked get() = rows.any { it.mark != null }
    }

    /** Options against criteria, a value in each cell (null where unknown), each column shaded from its worst to its best. */
    data class Matrix(override val title: String?, val rows: List<String>, val columns: List<Criterion>, val values: List<List<Double?>>) : Chart {
        data class Criterion(val name: String, val unit: String?, val lowIsBetter: Boolean)

        /** A cell's place from its column's worst (0) to its best (1); null where the column has nothing to tell apart. */
        fun rank(ri: Int, ci: Int): Double? {
            val v = values[ri][ci] ?: return null
            val vs = values.mapNotNull { it[ci] }
            val lo = vs.min()
            val hi = vs.max()
            if (hi <= lo) return null
            val t = (v - lo) / (hi - lo)
            return if (columns[ci].lowIsBetter) 1 - t else t
        }
    }

    /** Dated events, or spans with an end, in time order; [lanes] split them into rows, "" for none. */
    data class Timeline(override val title: String?, val events: List<Event>, val lanes: List<String>) : Chart {
        /** [first] and [last] are the days it covers, as epoch days. */
        data class Event(val label: String, val date: String, val end: String?, val lane: String, val first: Long, val last: Long) {
            val dates get() = if (end != null) "${dateText(date)} – ${dateText(end)}" else dateText(date)
        }
        val named get() = lanes.size > 1 || lanes[0].isNotEmpty()
    }

    /** A value a day as a grid of weeks, the days in order. */
    data class Calendar(override val title: String?, val unit: String?, val days: List<Day>) : Chart {
        /** [day] is the epoch day. */
        data class Day(val date: String, val day: Long, val value: Double)
    }

    /** Parts of a whole as boxes sized by value, largest first. */
    data class Treemap(override val title: String?, val unit: String?, val items: List<Item>) : Chart {
        data class Item(val label: String, val value: Double)
    }

    /** Two to four things side by side, a row per property, in words. */
    data class Compare(override val title: String?, val columns: List<String>, val rows: List<Row>) : Chart {
        /** [best] is the column that wins the row. */
        data class Row(val label: String, val values: List<String?>, val best: Int?) {
            /** The same for each: it says nothing about which to pick. */
            val same get() = values.filterNotNull().let { k -> k.size > 1 && k.all { it == k[0] } }
        }
    }
}

/** A chart block's chart, or the problem with it in words the agent can fix it from. */
class ChartParse(val chart: Chart?, val problem: String?)

private fun bad(problem: String) = ChartParse(null, problem)
private fun ok(c: Chart) = ChartParse(c, null)

// A field left out or set to null is absent.
private fun absent(v: Any?) = v == null || v == JSONObject.NULL
private fun num(v: Any?): Double? = (v as? Number)?.toDouble()?.takeIf { it.isFinite() }
private fun isText(v: Any?, max: Int, min: Int = 0) = v is String && v.length in min..max
private fun count(n: Int, what: String) = "$n $what${if (n == 1) "" else "s"}"
private fun values(n: Int) = count(n, "value")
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
        "range" -> range(s)
        "matrix" -> matrix(s)
        "timeline" -> timeline(s)
        "meter" -> meter(s)
        "calendar" -> calendar(s)
        "treemap" -> treemap(s)
        "compare" -> compare(s)
        else -> columns(s, type == "bar")
    }
}

// A list of 1 to [max] things, or the problem with it.
private fun listProblem(v: Any?, name: String, what: String, max: Int): String? = when {
    v !is JSONArray || v.length() == 0 -> "$name must be a list of $what"
    v.length() > max -> "at most $max $name"
    else -> null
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

private fun range(s: JSONObject): ChartParse {
    val markName = s.opt("markName")
    if (!absent(markName) && !isText(markName, 60)) return bad("markName must be text, at most 60 characters")
    listProblem(s.opt("rows"), "rows", "{\"label\", \"low\", \"high\"}", MAX_ROWS)?.let { return bad(it) }
    val rows = ArrayList<Chart.Range.Row>()
    for ((i, r) in list(s.getJSONArray("rows")).withIndex()) {
        val o = r as? JSONObject
        val l = o?.opt("label")
        if (o == null || !isText(l, 60, 1)) return bad("row ${i + 1} needs a \"label\" of at most 60 characters")
        val which = "row \"$l\""
        val low = num(o.opt("low"))
        val high = num(o.opt("high"))
        if (low == null || high == null) return bad("$which: low and high must be numbers")
        if (low > high) return bad("$which: low is above high")
        val mark = num(o.opt("mark"))
        if (!absent(o.opt("mark")) && (mark == null || mark < low || mark > high)) return bad("$which: mark must be a number from low to high")
        rows.add(Chart.Range.Row(l as String, low, high, mark))
    }
    return ok(Chart.Range(str(s.opt("title")), str(s.opt("unit")), str(markName) ?: "mark", rows))
}

private fun matrix(s: JSONObject): ChartParse {
    (listProblem(s.opt("rows"), "rows", "names", MAX_ROWS) ?: listProblem(s.opt("columns"), "columns", "{\"name\", \"unit\", \"better\"}", MAX_COLUMNS))
        ?.let { return bad(it) }
    val rows = list(s.getJSONArray("rows"))
    if (!rows.all { isText(it, 60, 1) }) return bad("each row must be a name of at most 60 characters")
    val columns = ArrayList<Chart.Matrix.Criterion>()
    for ((i, c) in list(s.getJSONArray("columns")).withIndex()) {
        val o = c as? JSONObject
        val name = o?.opt("name")
        if (o == null || !isText(name, 60, 1)) return bad("column ${i + 1} needs a \"name\" of at most 60 characters")
        val which = "column \"$name\""
        val unit = o.opt("unit")
        if (!absent(unit) && !isText(unit, 12)) return bad("$which: unit must be text, at most 12 characters")
        val better = o.opt("better")
        if (!absent(better) && better != "high" && better != "low") return bad("$which: better must be \"high\" or \"low\"")
        columns.add(Chart.Matrix.Criterion(name as String, str(unit), better == "low"))
    }
    val n = columns.size
    val va = s.opt("values") as? JSONArray
    if (va == null || va.length() != rows.size || !list(va).all { it is JSONArray }) return bad("values must be ${count(rows.size, "list")}, one per row")
    val cells = ArrayList<List<Double?>>()
    for ((i, r) in list(va).withIndex()) {
        val vs = list(r as JSONArray)
        val which = "row \"${rows[i]}\""
        if (vs.size != n) return bad("$which has ${values(vs.size)} for ${count(n, "column")}")
        if (!vs.all { absent(it) || num(it) != null }) return bad("$which: each value must be a number or null")
        cells.add(vs.map { num(it) })
    }
    if (cells.none { r -> r.any { it != null } }) return bad("no values")
    return ok(Chart.Matrix(str(s.opt("title")), rows.map { it as String }, columns, cells))
}

private fun timeline(s: JSONObject): ChartParse {
    listProblem(s.opt("events"), "events", "{\"date\", \"label\"}", MAX_EVENTS)?.let { return bad(it) }
    val events = ArrayList<Chart.Timeline.Event>()
    for ((i, e) in list(s.getJSONArray("events")).withIndex()) {
        val o = e as? JSONObject
        val l = o?.opt("label")
        if (o == null || !isText(l, 60, 1)) return bad("event ${i + 1} needs a \"label\" of at most 60 characters")
        val which = "event \"$l\""
        val from = dateSpan(o.opt("date")) ?: return bad("$which: date must be YYYY, YYYY-MM or YYYY-MM-DD")
        val end = o.opt("end")
        var last = from.second
        if (!absent(end)) {
            val to = dateSpan(end) ?: return bad("$which: end must be YYYY, YYYY-MM or YYYY-MM-DD")
            if (to.second < from.first) return bad("$which: end is before date")
            last = to.second
        }
        val lane = o.opt("lane")
        if (!absent(lane) && !isText(lane, 40)) return bad("$which: lane must be text, at most 40 characters")
        events.add(Chart.Timeline.Event(l as String, o.getString("date"), end as? String, lane as? String ?: "", from.first, last))
    }
    val lanes = events.map { it.lane }.distinct()
    if (lanes.size > MAX_LANES) return bad("at most $MAX_LANES lanes")
    return ok(Chart.Timeline(str(s.opt("title")), events.sortedWith(compareBy({ it.first }, { it.last })), lanes))
}

private fun calendar(s: JSONObject): ChartParse {
    listProblem(s.opt("days"), "days", "{\"date\", \"value\"}", MAX_DAYS)?.let { return bad(it) }
    val days = ArrayList<Chart.Calendar.Day>()
    val seen = HashSet<String>()
    for ((i, d) in list(s.getJSONArray("days")).withIndex()) {
        val o = d as? JSONObject
        val date = o?.opt("date")
        val at = if (isText(date, 10, 10)) dateSpan(date) else null
        if (o == null || at == null) return bad("day ${i + 1}: date must be YYYY-MM-DD")
        val value = num(o.opt("value")) ?: return bad("day $date: value must be a number")
        if (!seen.add(date as String)) return bad("day $date comes twice")
        days.add(Chart.Calendar.Day(date, at.first, value))
    }
    if (weeksOf(days.map { it.day }).second > MAX_WEEKS) return bad("the days span more than a year")
    return ok(Chart.Calendar(str(s.opt("title")), str(s.opt("unit")), days.sortedBy { it.day }))
}

private fun treemap(s: JSONObject): ChartParse {
    listProblem(s.opt("items"), "items", "{\"label\", \"value\"}", MAX_TILES)?.let { return bad(it) }
    val items = ArrayList<Chart.Treemap.Item>()
    for ((i, it) in list(s.getJSONArray("items")).withIndex()) {
        val o = it as? JSONObject
        val l = o?.opt("label")
        if (o == null || !isText(l, 60, 1)) return bad("item ${i + 1} needs a \"label\" of at most 60 characters")
        val value = num(o.opt("value"))
        if (value == null || value <= 0) return bad("item \"$l\": value must be a number above 0")
        items.add(Chart.Treemap.Item(l as String, value))
    }
    return ok(Chart.Treemap(str(s.opt("title")), str(s.opt("unit")), items.sortedByDescending { it.value }))
}

private fun compare(s: JSONObject): ChartParse {
    val ca = s.opt("columns") as? JSONArray
    if (ca == null || ca.length() < 2 || ca.length() > MAX_COMPARED) return bad("columns must be a list of 2 to $MAX_COMPARED names")
    val columns = list(ca)
    if (!columns.all { isText(it, 60, 1) }) return bad("each column must be a name of at most 60 characters")
    listProblem(s.opt("rows"), "rows", "{\"label\", \"values\"}", MAX_ROWS)?.let { return bad(it) }
    val n = columns.size
    val rows = ArrayList<Chart.Compare.Row>()
    for ((i, r) in list(s.getJSONArray("rows")).withIndex()) {
        val o = r as? JSONObject
        val l = o?.opt("label")
        if (o == null || !isText(l, 60, 1)) return bad("row ${i + 1} needs a \"label\" of at most 60 characters")
        val which = "row \"$l\""
        val vs = (o.opt("values") as? JSONArray)?.let(::list) ?: return bad("$which needs \"values\", one per column")
        if (vs.size != n) return bad("$which has ${values(vs.size)} for ${count(n, "column")}")
        if (!vs.all { absent(it) || isText(it, 80) }) return bad("$which: each value must be text of at most 80 characters, or null")
        val best = o.opt("best")
        val b = num(best)
        if (!absent(best) && (b == null || b != floor(b) || b < 0 || b >= n)) return bad("$which: best must be a column number from 0 to ${n - 1}")
        rows.add(Chart.Compare.Row(l as String, vs.map { it as? String }, b?.toInt()))
    }
    return ok(Chart.Compare(str(s.opt("title")), columns.map { it as String }, rows))
}

// ---------- dates ----------

private val DATE = Regex("^(\\d{4})(?:-(\\d{2})(?:-(\\d{2}))?)?$")
private val MONTHS = listOf("Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec")

/** The first and last day a date covers, as epoch days: 2024-03 is all of March. Null for one that isn't YYYY, YYYY-MM or a day that exists. */
fun dateSpan(d: Any?): Pair<Long, Long>? {
    val m = (d as? String)?.let { DATE.matchEntire(it) } ?: return null
    val y = m.groupValues[1].toInt()
    val month = m.groups[2]?.value?.toInt()
    val day = m.groups[3]?.value?.toInt()
    return try {
        when {
            month == null -> LocalDate.of(y, 1, 1).toEpochDay() to LocalDate.of(y, 12, 31).toEpochDay()
            day == null -> LocalDate.of(y, month, 1).let { it.toEpochDay() to it.plusMonths(1).toEpochDay() - 1 }
            else -> LocalDate.of(y, month, day).toEpochDay().let { it to it }
        }
    } catch (e: DateTimeException) {
        null
    }
}

/** The Monday on or before the first of [days] (epoch days), and how many weeks reach the last. */
fun weeksOf(days: List<Long>): Pair<Long, Int> {
    val lo = days.min()
    val start = lo - (LocalDate.ofEpochDay(lo).dayOfWeek.value - 1)
    return start to ((days.max() - start) / 7 + 1).toInt()
}

/** 2024, Mar 2024, Mar 15, 2024. */
fun dateText(d: String): String {
    val p = d.split('-')
    return when (p.size) {
        1 -> p[0]
        2 -> "${MONTHS[p[1].toInt() - 1]} ${p[0]}"
        else -> "${MONTHS[p[1].toInt() - 1]} ${p[2].toInt()}, ${p[0]}"
    }
}

/** An epoch day's month, from 0, and day of the month. */
fun monthDay(day: Long): Pair<Int, Int> = LocalDate.ofEpochDay(day).let { it.monthValue - 1 to it.dayOfMonth }

fun monthName(m: Int) = MONTHS[m]

/** A tick on a time axis: its epoch day and text. */
data class TimeTick(val day: Long, val text: String)

/** Ticks inside [lo, hi] (epoch days), no closer than [gap] on a [w] wide axis: years, months or days, whichever the span needs. */
fun timeTicks(lo: Long, hi: Long, w: Float, gap: Float): List<TimeTick> {
    val fit = maxOf(2, floor(w / gap).toInt())
    val days = (hi - lo).toDouble()
    val d0 = LocalDate.ofEpochDay(lo)
    val ticks = ArrayList<TimeTick>()
    if (days > 3 * 366) {
        val years = days / 365.25
        val step = listOf(1, 2, 5, 10, 20, 50, 100, 200, 500).firstOrNull { years / it <= fit } ?: 1000
        var y = Math.floorDiv(d0.year, step) * step
        while (true) {
            val t = LocalDate.of(y, 1, 1).toEpochDay()
            ticks.add(TimeTick(t, y.toString()))
            if (t >= hi) break
            y += step
        }
    } else if (days > 62) {
        val step = listOf(1, 2, 3, 6, 12).firstOrNull { days / 30.4 / it <= fit } ?: 12
        var k = Math.floorDiv(d0.year * 12 + d0.monthValue - 1, step) * step
        while (true) {
            val t = LocalDate.of(k / 12, k % 12 + 1, 1).toEpochDay()
            ticks.add(TimeTick(t, if (k % 12 == 0) (k / 12).toString() else MONTHS[k % 12]))
            if (t >= hi) break
            k += step
        }
    } else {
        val step = listOf(1, 2, 7, 14).firstOrNull { days / it <= fit } ?: 28
        var t = lo
        while (true) {
            val d = LocalDate.ofEpochDay(t)
            ticks.add(TimeTick(t, "${MONTHS[d.monthValue - 1]} ${d.dayOfMonth}"))
            if (t >= hi) break
            t += step
        }
    }
    val inside = ticks.filter { it.day in lo..hi }
    // A month axis without a January says the year at its first tick.
    if (inside.isEmpty() || days <= 62 || inside.any { it.text[0].isDigit() }) return inside
    return listOf(inside[0].copy(text = "${inside[0].text} ${LocalDate.ofEpochDay(inside[0].day).year}")) + inside.drop(1)
}

// ---------- treemap layout ----------

/** Box [i] of a treemap, at [x], [y], [w] by [h]. */
data class Tile(val i: Int, val x: Float, val y: Float, val w: Float, val h: Float)

/** Squarified treemap (Bruls, Huizing and van Wijk): boxes for [vs], largest first, in a [w] by [h] rectangle, as near square as they get. */
fun squarify(vs: List<Double>, w: Float, h: Float): List<Tile> {
    val scale = w.toDouble() * h / vs.sum()
    val out = ArrayList<Tile>()
    var x = 0.0
    var y = 0.0
    var rw = w.toDouble()
    var rh = h.toDouble()
    // How far the row's worst box is from square, laid along [side].
    fun worst(areas: List<Double>, side: Double): Double {
        val sum = areas.sum()
        return maxOf(side * side * areas.max() / (sum * sum), sum * sum / (side * side * areas.min()))
    }
    val row = ArrayList<Pair<Int, Double>>()
    fun lay() {
        val sum = row.sumOf { it.second }
        if (rw >= rh) {
            // A column down the left of what's left.
            val cw = sum / rh
            var cy = y
            for ((i, area) in row) {
                out.add(Tile(i, x.toFloat(), cy.toFloat(), cw.toFloat(), (area / cw).toFloat()))
                cy += area / cw
            }
            x += cw
            rw -= cw
        } else {
            val ch = sum / rw
            var cx = x
            for ((i, area) in row) {
                out.add(Tile(i, cx.toFloat(), y.toFloat(), (area / ch).toFloat(), ch.toFloat()))
                cx += area / ch
            }
            y += ch
            rh -= ch
        }
        row.clear()
    }
    vs.forEachIndexed { i, v ->
        val area = v * scale
        val side = minOf(rw, rh)
        val areas = row.map { it.second }
        if (row.isNotEmpty() && worst(areas + area, side) > worst(areas, side)) lay()
        row.add(i to area)
    }
    if (row.isNotEmpty()) lay()
    return out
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
    is Chart.Range -> {
        val mark = if (marked) listOf(markName) else emptyList()
        listOf(listOf("", "low", "high") + mark) + rows.map { r ->
            listOf(r.label, chartNum(r.low, unit), chartNum(r.high, unit)) + if (marked) listOf(r.mark?.let { chartNum(it, unit) } ?: "") else emptyList()
        }
    }
    is Chart.Matrix -> listOf(listOf("") + columns.map { it.name }) +
        rows.mapIndexed { ri, r -> listOf(r) + columns.mapIndexed { ci, c -> values[ri][ci]?.let { chartNum(it, c.unit) } ?: "" } }
    is Chart.Timeline -> listOf(listOf("", "date") + (if (named) listOf("lane") else emptyList())) +
        events.map { e -> listOf(e.label, e.dates) + if (named) listOf(e.lane.ifEmpty { "Other" }) else emptyList() }
    is Chart.Calendar -> listOf(listOf("", "value")) + days.map { listOf(dateText(it.date), chartNum(it.value, unit)) }
    is Chart.Treemap -> listOf(listOf("", "value")) + items.map { listOf(it.label, chartNum(it.value, unit)) }
    is Chart.Compare -> listOf(listOf("") + columns) + rows.map { r -> listOf(r.label) + r.values.map { it ?: "" } }
}
