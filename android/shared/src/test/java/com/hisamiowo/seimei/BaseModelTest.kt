package com.hisamiowo.seimei

import androidx.compose.ui.graphics.Color
import org.json.JSONObject
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.IOException

class BaseModelTest {
    private fun ev(id: Long, text: String = "m$id") =
        JSONObject().put("type", "assistant").put("text", text).put("t", 1_800_000_000.0).put("id", id)

    @Test fun normalizeBrandStripsControlsAndFallsBack() {
        assertEquals(DEFAULT_BRAND, normalizeBrand(null))
        assertEquals(DEFAULT_BRAND, normalizeBrand("   \n\t  "))
        assertEquals("agent", normalizeBrand("  a\u0007gent\n "))
        assertEquals("a".repeat(60), normalizeBrand("a".repeat(80)))
    }

    @Test fun mergedOverridesKeysWithoutMutatingOriginal() {
        val a = JSONObject().put("id", "w1").put("state", "running").put("name", "alpha")
        val b = JSONObject().put("state", "done").put("summary", "ok")
        val m = a.merged(b)
        assertEquals("running", a.getString("state"))
        assertEquals("w1", m.getString("id"))
        assertEquals("done", m.getString("state"))
        assertEquals("alpha", m.getString("name"))
        assertEquals("ok", m.getString("summary"))
    }

    @Test fun errorOfExtractsServerMessageOrFallsBack() {
        assertEquals("bad token", errorOf(HttpError(401, """{"error":"bad token"}""")))
        assertEquals("Request failed (HTTP 502).", errorOf(HttpError(502, "gateway")))
        assertEquals("Can't reach server.", errorOf(IOException("timeout")))
    }

    @Test fun pageRepairsOutOfOrderWorkerEvents() {
        val pg = Page("worker", "w1")
        assertTrue(pg.take(listOf(ev(1), ev(3)), reset = true))
        assertEquals(3L, pg.last)
        assertTrue(pg.take(listOf(ev(2)), reset = false))
        assertEquals(listOf(1L, 2L, 3L), pg.raw.map { it.getLong("id") })
        assertEquals(listOf("e1", "e2", "e3"), pg.items.filterIsInstance<Item.Msg>().map { it.key })
        assertFalse(pg.take(listOf(ev(2)), reset = false))
    }

    @Test fun pageReconcilesSentBubblesOnResetByCidAndText() {
        val pg = Page("worker", "w1")
        pg.sent.add(Pending("cid-1", "hi"))
        pg.sent.add(Pending("cid-2", "plain"))
        val u1 = JSONObject().put("type", "user").put("text", "hi").put("cid", "cid-1").put("t", 1_800_000_000.0).put("id", 10L)
        val u2 = JSONObject().put("type", "user").put("text", "plain").put("t", 1_800_000_001.0).put("id", 11L)
        assertTrue(pg.take(listOf(u1, u2), reset = true))
        assertTrue(pg.sent.isEmpty())
    }

    @Test fun sessionShapeMatchesWeb() {
        assertEquals(5, Store.SESSION_SHAPE)
    }

    @Test fun pageFastPathBoundsRawAndRedrawsAtCap() {
        val pg = Page("worker", "w2")
        for (id in 1L..700L) {
            assertTrue(pg.take(listOf(ev(id)), reset = false))
        }
        assertEquals(Store.PAGE_KEEP, pg.raw.size)
        assertEquals(700L, pg.last)
        assertEquals(301L, pg.raw.first().getLong("id"))
        assertEquals(700L, pg.raw.last().getLong("id"))
        assertEquals("e700", pg.items.filterIsInstance<Item.Msg>().last().key)
    }

    @Test fun dictationWavHeaderMatchesFullWav() {
        val pcm = byteArrayOf(1, 2, 3, 4, 5, 6, 7, 8)
        val full = Dictation.wav(pcm)
        val hdr = Dictation.wavHeader(pcm.size)
        assertEquals(44, hdr.size)
        assertArrayEquals(hdr, full.copyOfRange(0, 44))
    }

    @Test fun mdStreamIncrementalNormMatchesFullParseAcrossSplitCrLf() {
        val colors = MdColors(Color(0xFF112233), Color(0xFF445566))
        val md = Markdown(colors)
        val stream = MdStream(md)
        val chunks = listOf("First para\r", "\n\r\nSecond ", "para\r\n\r\n- item 1\r", "\n- item 2")
        val acc = StringBuilder()
        for (ch in chunks) {
            acc.append(ch)
            assertEquals(md.parse(acc.toString(), live = true), stream.parse(acc.toString(), live = true))
        }
        assertEquals(md.parse(acc.toString(), live = false), stream.parse(acc.toString(), live = false))
    }

    @Test fun markdownCacheStoresAndClears() {
        val colors = MdColors(Color(0xFF112233), Color(0xFF445566))
        clearMarkdownCache()
        val first = cachedMarkdownBlocks("Hello **world**", colors)
        val second = cachedMarkdownBlocks("Hello **world**", colors)
        assertSame(first, second)
        clearMarkdownCache()
        val after = cachedMarkdownBlocks("Hello **world**", colors)
        assertEquals(first, after)
    }

    @Test fun matrixRankUsesPrecomputedColumnBounds() {
        val m = Chart.Matrix(
            title = "Score",
            rows = listOf("A", "B", "C"),
            columns = listOf(
                Chart.Matrix.Criterion("speed", "ms", lowIsBetter = true),
                Chart.Matrix.Criterion("quality", null, lowIsBetter = false),
                Chart.Matrix.Criterion("flat", null, lowIsBetter = false),
            ),
            values = listOf(
                listOf(10.0, 5.0, 3.0),
                listOf(20.0, null, 3.0),
                listOf(30.0, 15.0, 3.0),
            ),
        )
        assertEquals(1.0, m.rank(0, 0)!!, 1e-9)
        assertEquals(0.5, m.rank(1, 0)!!, 1e-9)
        assertEquals(0.0, m.rank(2, 0)!!, 1e-9)
        assertEquals(0.0, m.rank(0, 1)!!, 1e-9)
        assertNull(m.rank(1, 1))
        assertEquals(1.0, m.rank(2, 1)!!, 1e-9)
        assertNull(m.rank(0, 2))
    }
}
