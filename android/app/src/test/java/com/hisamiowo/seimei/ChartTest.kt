package com.hisamiowo.seimei

import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.style.BaselineShift
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

// The same rules and numbers as web/chart.js, and the maths md.js hands to KaTeX, as text.
class ChartTest {
    private val md = Markdown(MdColors(Color.Magenta, Color.Gray))
    private val line = """{"type": "line", "title": "runs", "unit": "ms", "x": ["mon", "tue"], "series": [{"name": "runs", "data": [1, null]}]}"""

    private fun problem(src: String) = parseChart(src).problem

    @Test fun chartBlocks() {
        val b = md.parse("Hi\n```chart\n$line\n```")
        assertEquals(listOf("Para", "Chart"), b.map { it::class.simpleName })
        val c = (b[1] as Block.Chart).chart as Chart.Columns
        assertEquals("runs", c.title)
        assertEquals(listOf(1.0, null), c.series[0].data)
        assertEquals(listOf(listOf("", "runs"), listOf("mon", "1 ms"), listOf("tue", "")), c.table())
    }

    @Test fun aBrokenChartShowsItsSourceAndWhy() {
        val src = """{"type": "bar", "x": ["a", "b", "c"], "series": [{"name": "runs", "data": [1, 2]}]}"""
        val b = md.parse("```chart\n$src\n```")
        assertEquals(listOf("Code", "Note"), b.map { it::class.simpleName })
        assertEquals(src, (b[0] as Block.Code).text)
        assertEquals("This chart didn't draw: x has 3 values but series \"runs\" has 2 values.", (b[1] as Block.Note).text)
    }

    @Test fun aChartStillStreamingWaits() {
        assertEquals(listOf(Block.Pending), md.parse("```chart\n{\"type\": \"li", live = true))
        assertEquals(listOf("Code", "Note"), md.parse("```chart\n{\"type\": \"li").map { it::class.simpleName })
        assertEquals(listOf("Chart"), md.parse("```chart\n$line\n```", live = true).map { it::class.simpleName })
    }

    @Test fun chartRules() {
        assertEquals("type must be one of line, bar, scatter, range, matrix, timeline, meter, calendar, treemap, compare", problem("""{"type": "pie"}"""))
        assertEquals("it must be a JSON object", problem("[1]"))
        assertTrue(problem("""{"type": "line"} and more""")!!.startsWith("it isn't valid JSON"))
        val four = (1..4).joinToString(", ") { """{"data": [$it]}""" }
        assertEquals("at most 3 series", problem("""{"type": "bar", "x": ["a"], "series": [$four]}"""))
        assertEquals("no values", problem("""{"type": "line", "x": ["a"], "series": [{"data": [null]}]}"""))
        assertEquals(
            "each ref needs a number \"value\" and a \"label\" of at most 40 characters",
            problem("""{"type": "bar", "x": ["a"], "series": [{"data": [1]}], "refs": [{"value": 5}]}"""),
        )
        // A field set to null is left out; numbers as labels read as JavaScript writes them.
        val c = parseChart("""{"type": "line", "title": null, "unit": null, "x": [1, 2.5], "series": [{"name": null, "data": [1, 2]}], "refs": null}""").chart as Chart.Columns
        assertNull(c.title)
        assertEquals(listOf("1", "2.5"), c.x)
        assertEquals(listOf("Series 1"), c.names)
    }

    @Test fun meterRules() {
        val disk = { warn: Int -> """{"type": "meter", "unit": "GiB", "rows": [{"label": "/", "value": 412, "max": 476, "warn": $warn}]}""" }
        val m = parseChart(disk(428)).chart as Chart.Meter
        assertTrue(!m.rows[0].over)
        assertTrue((parseChart(disk(400)).chart as Chart.Meter).rows[0].over)
        assertEquals("row \"/\": warn must be a number above 0, at most max", problem(disk(500)))
        assertEquals(listOf(listOf("", "value", "max"), listOf("/", "412 GiB", "476 GiB")), m.table())
    }

    @Test fun scatterPointsGoLeftToRight() {
        val s = parseChart("""{"type": "scatter", "series": [{"name": "a", "points": [{"x": 3, "y": 1}, {"x": 1, "y": 2, "label": "p"}]}, {"name": "b", "points": [{"x": 2, "y": 0}]}]}""").chart as Chart.Scatter
        assertEquals(listOf(1.0 to 0, 2.0 to 1, 3.0 to 0), s.points.map { it.first.x to it.second })
        assertEquals(listOf("p", "a", "1", "2"), s.table()[1])
    }

    @Test fun rangeRules() {
        val r = { row: String -> problem("""{"type": "range", "rows": [$row]}""") }
        assertNull(r("""{"label": "a", "low": 1, "high": 3, "mark": 2}"""))
        assertEquals("row \"a\": low is above high", r("""{"label": "a", "low": 3, "high": 1}"""))
        assertEquals("row \"a\": mark must be a number from low to high", r("""{"label": "a", "low": 1, "high": 3, "mark": 5}"""))
        assertEquals("row \"a\": low and high must be numbers", r("""{"label": "a", "low": 1}"""))
        assertEquals("rows must be a list of {\"label\", \"low\", \"high\"}", r(""))
        val c = parseChart("""{"type": "range", "unit": "ms", "rows": [{"label": "a", "low": 1, "high": 3, "mark": 2}, {"label": "b", "low": 2, "high": 2}]}""").chart as Chart.Range
        assertEquals(listOf(listOf("", "low", "high", "mark"), listOf("a", "1 ms", "3 ms", "2 ms"), listOf("b", "2 ms", "2 ms", "")), c.table())
    }

    @Test fun matrixRules() {
        val m = { columns: String, values: String -> problem("""{"type": "matrix", "rows": ["a", "b"], "columns": [$columns], "values": $values}""") }
        assertNull(m("""{"name": "price", "unit": "ms", "better": "low"}""", "[[1], [2]]"))
        assertEquals("values must be 2 lists, one per row", m("""{"name": "price"}""", "[[1]]"))
        assertEquals("row \"a\" has 1 value for 2 columns", m("""{"name": "price"}, {"name": "q"}""", "[[1], [2, 3]]"))
        assertEquals("column \"price\": better must be \"high\" or \"low\"", m("""{"name": "price", "better": "up"}""", "[[1], [2]]"))
        assertEquals("row \"a\": each value must be a number or null", m("""{"name": "p"}""", """[["1"], [2]]"""))
        assertEquals("no values", m("""{"name": "p"}""", "[[null], [null]]"))
        // Each column from its worst to its best: low is better for price.
        val c = parseChart("""{"type": "matrix", "rows": ["a", "b", "c"], "columns": [{"name": "price", "better": "low"}, {"name": "q"}], "values": [[1, 5], [3, 5], [2, null]]}""").chart as Chart.Matrix
        assertEquals(listOf(1.0, 0.0, 0.5), (0..2).map { c.rank(it, 0) })
        assertEquals(listOf(null, null, null), (0..2).map { c.rank(it, 1) })
        assertEquals(listOf("c", "2", ""), c.table()[3])
    }

    @Test fun timelineRules() {
        val t = { events: String -> problem("""{"type": "timeline", "events": [$events]}""") }
        assertEquals("event \"x\": date must be YYYY, YYYY-MM or YYYY-MM-DD", t("""{"date": "2024-02-30", "label": "x"}"""))
        assertEquals("event \"x\": date must be YYYY, YYYY-MM or YYYY-MM-DD", t("""{"date": "2024-13", "label": "x"}"""))
        assertEquals("event \"x\": end is before date", t("""{"date": "2024-03", "end": "2024-02", "label": "x"}"""))
        assertEquals("event \"x\": lane must be text, at most 40 characters", t("""{"date": "2024", "label": "x", "lane": 3}"""))
        assertEquals("at most 8 lanes", t(((1..8).map { "\"$it\"" } + "null").joinToString(", ") { """{"date": "2024", "label": "e", "lane": $it}""" }))
        // In time order; the lanes in the order they first come.
        val c = parseChart("""{"type": "timeline", "events": [{"date": "2024-03", "end": "2024-05-02", "label": "x", "lane": "a"}, {"date": "1066", "label": "y"}]}""").chart as Chart.Timeline
        assertEquals(listOf("y", "x"), c.events.map { it.label })
        assertEquals(listOf("a", ""), c.lanes)
        assertEquals(listOf(listOf("", "date", "lane"), listOf("y", "1066", "Other"), listOf("x", "Mar 2024 – May 2, 2024", "a")), c.table())
    }

    @Test fun calendarRules() {
        val c = { days: String -> problem("""{"type": "calendar", "days": [$days]}""") }
        assertNull(c("""{"date": "2024-01-01", "value": 1}, {"date": "2024-12-31", "value": 2}"""))
        assertEquals("the days span more than a year", c("""{"date": "2024-01-01", "value": 1}, {"date": "2025-01-31", "value": 2}"""))
        assertEquals("day 2024-01-01 comes twice", c("""{"date": "2024-01-01", "value": 1}, {"date": "2024-01-01", "value": 2}"""))
        assertEquals("day 1: date must be YYYY-MM-DD", c("""{"date": "2024-1-1", "value": 1}"""))
        assertEquals("day 1: date must be YYYY-MM-DD", c("""{"date": "2024", "value": 1}"""))
        assertEquals("day 2024-01-01: value must be a number", c("""{"date": "2024-01-01", "value": "x"}"""))
    }

    @Test fun treemapAndCompareRules() {
        assertEquals("item \"a\": value must be a number above 0", problem("""{"type": "treemap", "items": [{"label": "a", "value": 0}]}"""))
        assertEquals("item 1 needs a \"label\" of at most 60 characters", problem("""{"type": "treemap", "items": [{"label": "", "value": 2}]}"""))
        val tm = parseChart("""{"type": "treemap", "items": [{"label": "a", "value": 1}, {"label": "b", "value": 4}]}""").chart as Chart.Treemap
        assertEquals(listOf("b", "a"), tm.items.map { it.label })

        val c = { rows: String, columns: String -> problem("""{"type": "compare", "columns": [$columns], "rows": [$rows]}""") }
        val ab = "\"a\", \"b\""
        assertNull(c("""{"label": "ram", "values": ["8 GB", null], "best": 0}""", ab))
        assertEquals("columns must be a list of 2 to 4 names", c("", "\"a\""))
        assertEquals("rows must be a list of {\"label\", \"values\"}", c("", ab))
        assertEquals("row \"ram\" needs \"values\", one per column", c("""{"label": "ram"}""", ab))
        assertEquals("row \"ram\" has 1 value for 2 columns", c("""{"label": "ram", "values": ["8 GB"]}""", ab))
        assertEquals("row \"ram\": each value must be text of at most 80 characters, or null", c("""{"label": "ram", "values": ["8 GB", 8]}""", ab))
        assertEquals("row \"ram\": best must be a column number from 0 to 1", c("""{"label": "ram", "values": ["8", "9"], "best": 2}""", ab))
        assertEquals("row \"ram\": best must be a column number from 0 to 1", c("""{"label": "ram", "values": ["8", "9"], "best": 0.5}""", ab))
        val cmp = parseChart("""{"type": "compare", "columns": [$ab], "rows": [{"label": "ram", "values": ["8 GB", "8 GB"]}, {"label": "disk", "values": ["1 TB", null], "best": 0}]}""").chart as Chart.Compare
        assertEquals(listOf(true, false), cmp.rows.map { it.same })
        assertEquals(listOf("disk", "1 TB", ""), cmp.table()[2])
    }

    // The same days and boxes as chart.js's dateSpan, timeTicks and squarify.
    @Test fun datesAndBoxes() {
        val day = { s: String -> dateSpan(s)!!.first }
        assertEquals(day("2024-03-01") to day("2024-03-31"), dateSpan("2024-03"))
        assertEquals(day("2024-01-01") to day("2024-12-31"), dateSpan("2024"))
        assertNull(dateSpan("2023-02-29"))
        assertEquals(day("2024-03-04") to 4, weeksOf(listOf(day("2024-03-06"), day("2024-03-31"))))
        val ticks = { a: String, b: String, w: Float -> timeTicks(day(a), day(b), w, 64f).map { "${it.day}:${it.text}" } }
        assertEquals(listOf("19783:Mar 2024", "19814:Apr", "19844:May", "19875:Jun"), ticks("2024-03-01", "2024-06-01", 300f))
        assertEquals(listOf("7305:1990", "10957:2000", "14610:2010", "18262:2020"), ticks("1990-01-01", "2024-01-01", 300f))
        assertEquals(listOf("19786:Mar 4", "19793:Mar 11", "19800:Mar 18", "19807:Mar 25"), ticks("2024-03-04", "2024-03-30", 300f))
        assertEquals(listOf("19723:2024", "19905:Jul", "20089:2025"), ticks("2023-11-01", "2025-02-01", 200f))
        val boxes = squarify(listOf(6.0, 6.0, 4.0, 3.0, 2.0, 2.0, 1.0), 600f, 400f).map { t -> listOf(t.i.toFloat(), t.x, t.y, t.w, t.h).map { Math.round(it * 100) / 100f } }
        assertEquals(
            listOf(
                listOf(0f, 0f, 0f, 300f, 200f), listOf(1f, 0f, 200f, 300f, 200f), listOf(2f, 300f, 0f, 171.43f, 233.33f), listOf(3f, 471.43f, 0f, 128.57f, 233.33f),
                listOf(4f, 300f, 233.33f, 120f, 166.67f), listOf(5f, 420f, 233.33f, 120f, 166.67f), listOf(6f, 540f, 233.33f, 60f, 166.67f),
            ),
            boxes,
        )
    }

    @Test fun chartNumbers() {
        assertEquals("$1,235", chartNum(1234.5, "$"))
        assertEquals("$0.80", chartNum(0.8, "$"))
        assertEquals("-\u20ac3", chartNum(-3.0, "\u20ac"))
        assertEquals("0.13%", chartNum(0.125, "%"))
        assertEquals("1,210 GiB", chartNum(1210.0, "GiB"))
        assertEquals("1.5M ms", chartNum(1.5e6, "ms", compact = true))
        assertEquals("1M", chartNum(999_960.0, null, compact = true))
        assertEquals(listOf(0.0, 200.0, 400.0, 600.0), niceTicks(0.0, 412.0))
        assertEquals(listOf(6.2, 6.4, 6.6, 6.8, 7.0), niceTicks(6.2, 6.9))
    }

    @Test fun pricesStayText() {
        assertEquals("costs \$5 and \$10", md.inline("costs \$5 and \$10").text)
        assertEquals("a \$5 b", md.inline("a \\\$5 b").text)
        assertEquals("costs \$3, see \$HOME", md.inline("costs \$3, see `\$HOME`").text)
    }

    @Test fun mathsInALine() {
        val s = md.inline("so \$x^2\$ and \\(a\\)")
        assertEquals("so x2 and a", s.text)
        assertTrue(s.spanStyles.any { it.item.baselineShift == BaselineShift.Superscript })
        assertEquals("(a + b)/2", tex("\\frac{a+b}{2}").text)
        assertEquals("(1 0; 0 1)", tex("\\begin{pmatrix} 1 & 0 \\\\ 0 & 1 \\end{pmatrix}").text)
        assertEquals("\u221ax \u00b7 sin\u2009x", tex("\\sqrt{x} \\cdot \\sin x").text)
    }

    @Test fun mathsOnLinesOfItsOwn() {
        val b = md.parse("\$\$\n\\sum_{i=1}^n x_i \\le \\varepsilon\n\$\$\nafter")
        assertEquals(listOf("Maths", "Para"), b.map { it::class.simpleName })
        assertEquals("\u2211i=1nxi \u2264 \u03b5", (b[0] as Block.Maths).text.text)
        assertEquals(listOf("Maths"), md.parse("```math\nE = mc^2\n```").map { it::class.simpleName })
        assertEquals(listOf("Maths"), md.parse("\\[a = b\\]").map { it::class.simpleName })
    }
}
