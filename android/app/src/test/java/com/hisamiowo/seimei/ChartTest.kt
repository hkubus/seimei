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
        assertEquals("type must be one of line, bar, scatter, meter", problem("""{"type": "pie"}"""))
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
