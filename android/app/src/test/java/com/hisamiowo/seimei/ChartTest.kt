package com.hisamiowo.seimei

import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.style.BaselineShift
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.json.JSONObject
import java.io.File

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
        // The same in the last item of a list, or in a quote.
        val inList = md.parse("- a\n- b\n  ```chart\n  {\"type\": \"li", live = true)
        assertEquals(listOf(Block.Pending), ((inList[0] as Block.Bullets).items[1]).drop(1))
        val inQuote = md.parse("> ```chart\n> {\"type\": \"li", live = true)
        assertEquals(listOf(Block.Pending), (inQuote[0] as Block.Quote).blocks)
    }

    @Test fun aStreamParsesChartsAndMathsAsAWholeParse() {
        // Every prefix of a streaming reply, then the finished one: a chart, display maths, and a chart in a list's last item.
        val doc = "Intro\n\n```chart\n$line\n```\n\ntext\n\$\$\na = b\n\$\$\n\nafter\n- x\n  ```chart\n  $line\n  ```\nend\n"
        for (text in listOf(doc, doc.replace("\$\$", "``"))) {
            val stream = MdStream(md)
            for (n in 0..text.length) assertEquals("prefix $n", md.parse(text.take(n), live = true), stream.parse(text.take(n), live = true))
            assertEquals(md.parse(text), stream.parse(text))
        }
    }

    // tests/cases/charts.json: the server's tests run the same file against web/chart.js and web/md.js.
    @Test fun sharedCases() {
        val cases = JSONObject(File("../../tests/cases/charts.json").readText())
        val fails = ArrayList<String>()
        fun check(what: String, want: Any?, got: Any?) {
            if (want != got) fails.add("$what\n  want $want\n  got  $got")
        }
        fun each(key: String, f: (JSONObject) -> Unit) = cases.getJSONArray(key).let { a -> (0 until a.length()).forEach { f(a.getJSONObject(it)) } }
        fun text(o: JSONObject, key: String) = if (o.isNull(key)) null else o.getString(key)
        each("charts") { c ->
            val want = text(c, "problem")
            val got = parseChart(c.getString("src")).problem
            // A JSON error goes on in the parser's own words.
            check("chart ${c.getString("src").take(100)}", want, if (want != null && want.endsWith("(") && got?.startsWith(want) == true) want else got)
        }
        each("numbers") { c -> check("number $c", c.getString("text"), chartNum(c.getDouble("value"), text(c, "unit"), c.getBoolean("compact"))) }
        each("labels") { c ->
            val chart = parseChart("""{"type": "line", "x": [${c.getString("x")}], "series": [{"data": [1]}]}""").chart as Chart.Columns
            check("label ${c.getString("x")}", c.getString("text"), chart.x[0])
        }
        each("ticks") { c ->
            val want = c.getJSONArray("ticks").let { a -> (0 until a.length()).map { a.getDouble(it) } }
            check("ticks $c", want, niceTicks(c.getDouble("lo"), c.getDouble("hi"), c.getInt("count")))
        }
        each("maths") { c ->
            val want = c.getJSONArray("maths").let { a -> (0 until a.length()).map { a.getString(it) } }
            val line = md.inline(c.getString("text"))
            check("maths ${c.getString("text")}", want, line.getStringAnnotations(TEX, 0, line.length).map { it.item })
        }
        assertTrue("charts.json: ${fails.size} failed\n${fails.joinToString("\n")}", fails.isEmpty())
    }

    @Test fun chartsHoldTheirValues() {
        // A field set to null is left out; numbers as labels read as JavaScript writes them.
        val c = parseChart("""{"type": "line", "title": null, "unit": null, "x": [1, 2.5], "series": [{"name": null, "data": [1, 2]}], "refs": null}""").chart as Chart.Columns
        assertNull(c.title)
        assertEquals(listOf("1", "2.5"), c.x)
        assertEquals(listOf("Series 1"), c.names)
        assertEquals(listOf("Series 1", "Series 2"), (parseChart("""{"type": "bar", "x": ["a"], "series": [{"data": [1]}, {"data": [2]}]}""").chart as Chart.Columns).names)
    }

    @Test fun meters() {
        val disk = { warn: Int -> """{"type": "meter", "unit": "GiB", "rows": [{"label": "/", "value": 412, "max": 476, "warn": $warn}]}""" }
        val m = parseChart(disk(428)).chart as Chart.Meter
        assertTrue(!m.rows[0].over)
        assertTrue((parseChart(disk(400)).chart as Chart.Meter).rows[0].over)
        assertEquals(listOf(listOf("", "value", "max"), listOf("/", "412 GiB", "476 GiB")), m.table())
    }

    @Test fun scatterPointsGoLeftToRight() {
        val s = parseChart("""{"type": "scatter", "series": [{"name": "a", "points": [{"x": 3, "y": 1}, {"x": 1, "y": 2, "label": "p"}]}, {"name": "b", "points": [{"x": 2, "y": 0}]}]}""").chart as Chart.Scatter
        assertEquals(listOf(1.0 to 0, 2.0 to 1, 3.0 to 0), s.points.map { it.first.x to it.second })
        assertEquals(listOf("p", "a", "1", "2"), s.table()[1])
    }

    @Test fun ranges() {
        val c = parseChart("""{"type": "range", "unit": "ms", "rows": [{"label": "a", "low": 1, "high": 3, "mark": 2}, {"label": "b", "low": 2, "high": 2}]}""").chart as Chart.Range
        assertEquals(listOf(listOf("", "low", "high", "mark"), listOf("a", "1 ms", "3 ms", "2 ms"), listOf("b", "2 ms", "2 ms", "")), c.table())
    }

    @Test fun matrices() {
        // Each column from its worst to its best: low is better for price.
        val c = parseChart("""{"type": "matrix", "rows": ["a", "b", "c"], "columns": [{"name": "price", "better": "low"}, {"name": "q"}], "values": [[1, 5], [3, 5], [2, null]]}""").chart as Chart.Matrix
        assertEquals(listOf(1.0, 0.0, 0.5), (0..2).map { c.rank(it, 0) })
        assertEquals(listOf(null, null, null), (0..2).map { c.rank(it, 1) })
        assertEquals(listOf("c", "2", ""), c.table()[3])
        // The widest column a chart takes still ranks each cell.
        val wide = parseChart("""{"type": "matrix", "rows": ["a", "b"], "columns": [{"name": "p"}], "values": [[-1e15], [1e15]]}""").chart as Chart.Matrix
        assertEquals(listOf(0.0, 1.0), (0..1).map { wide.rank(it, 0) })
    }

    @Test fun timelines() {
        // In time order; the lanes in the order they first come.
        val c = parseChart("""{"type": "timeline", "events": [{"date": "2024-03", "end": "2024-05-02", "label": "x", "lane": "a"}, {"date": "1066", "label": "y"}]}""").chart as Chart.Timeline
        assertEquals(listOf("y", "x"), c.events.map { it.label })
        assertEquals(listOf("a", ""), c.lanes)
        assertEquals(listOf(listOf("", "date", "lane"), listOf("y", "1066", "Other"), listOf("x", "Mar 2024 – May 2, 2024", "a")), c.table())
    }

    @Test fun treemapsAndComparisons() {
        val tm = parseChart("""{"type": "treemap", "items": [{"label": "a", "value": 1}, {"label": "b", "value": 4}]}""").chart as Chart.Treemap
        assertEquals(listOf("b", "a"), tm.items.map { it.label })
        val cmp = parseChart("""{"type": "compare", "columns": ["a", "b"], "rows": [{"label": "ram", "values": ["8 GB", "8 GB"]}, {"label": "disk", "values": ["1 TB", null], "best": 0}]}""").chart as Chart.Compare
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
        // Values too small to scale by w * h / total still share the box.
        assertEquals(listOf(300f, 300f), squarify(listOf(5e-324, 5e-324), 600f, 400f).map { it.w })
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
        assertEquals("(a + b)/2", renderInlineMath("\\frac{a+b}{2}").text)
        assertEquals("(1, 0; 0, 1)", renderInlineMath("\\begin{pmatrix} 1 & 0 \\\\ 0 & 1 \\end{pmatrix}").text)
        assertEquals("\u221ax \u00b7 sinx", renderInlineMath("\\sqrt{x} \\cdot \\sin x").text)
    }

    @Test fun mathsOnLinesOfItsOwn() {
        val b = md.parse("\$\$\n\\sum_{i=1}^n x_i \\le \\varepsilon\n\$\$\nafter")
        assertEquals(listOf("Math", "Para"), b.map { it::class.simpleName })
        assertEquals(listOf("Math"), md.parse("```math\nE = mc^2\n```").map { it::class.simpleName })
        assertEquals(listOf("Math"), md.parse("\\[a = b\\]").map { it::class.simpleName })
    }

    @Test fun anUnclosedDisplayIsMathsOnlyWhileItStreams() {
        assertEquals(listOf("Math"), md.parse("\$\$\n\\sum_i x_i", live = true).map { it::class.simpleName })
        assertEquals(listOf("Para"), md.parse("\$\$\n\\sum_i x_i").map { it::class.simpleName })
        // Not at the end, it is text even while the reply streams.
        assertEquals(listOf("Para", "Para"), md.parse("\$\$ a\n\nafter", live = true).map { it::class.simpleName })
    }

    @Test fun mathsIsMarkedSoItsTextClips() {
        val s = md.inline("so \$x^2\$ and \$y\$")
        assertEquals(listOf("x^2", "y"), s.getStringAnnotations(TEX, 0, s.length).map { it.item })
        assertTrue(md.inline("no maths").getStringAnnotations(TEX, 0, 8).isEmpty())
    }

    @Test fun deepFormulasStayText() {
        // Past the nesting the parser takes, the rest stays literal text with no stack overflow.
        val deep = "{".repeat(10_000) + "x" + "}".repeat(10_000)
        assertTrue(renderInlineMath(deep).text.contains("{"))
        assertTrue(renderInlineMath("\\frac".repeat(5_000) + "1").text.contains("\\frac"))
        assertEquals("x2", renderInlineMath("{{{x^2}}}").text)
    }
}
