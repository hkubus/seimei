package com.hisamiowo.seimei

import android.app.Application
import android.content.Context
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateListOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.graphics.ImageBitmap
import androidx.lifecycle.AndroidViewModel
import androidx.lifecycle.viewModelScope
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.async
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.delay
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeoutOrNull
import org.json.JSONArray
import org.json.JSONException
import org.json.JSONObject
import java.io.File
import java.io.IOException
import java.util.UUID

const val DEFAULT_BRAND = "meimei"

fun normalizeBrand(raw: String?): String =
    (raw ?: "").filter { !it.isISOControl() }.trim().take(60).ifEmpty { DEFAULT_BRAND }

/** Shared preferences kept between launches; the login token is never stored. */
open class BasePrefs(ctx: Context, private val defaultServer: String) {
    protected val p = ctx.getSharedPreferences("seimei", Context.MODE_PRIVATE)
    protected open val allowMaterialYou: Boolean get() = true

    protected fun str(k: String): String? = p.getString(k, null)
    protected fun str(k: String, def: String): String = p.getString(k, null) ?: def
    protected fun put(k: String, v: String?) = p.edit().putString(k, v).apply()

    var brand: String
        get() = normalizeBrand(str("brand"))
        set(v) = put("brand", normalizeBrand(v))
    var server: String
        get() = str("server", defaultServer)
        set(v) = put("server", v)
    var device: String?
        get() = str("device")
        set(v) = put("device", v)
    /** Raw JSON of the server's `[theme]` config; null when the server sets no theme. */
    var serverThemeJson: String?
        get() = str("serverTheme")
        set(v) = put("serverTheme", v)
    val serverTheme: JSONObject? get() = parseServerTheme(serverThemeJson)
    val customTheme: JSONObject? get() = serverTheme?.optJSONObject("custom")
    /** The theme preset; falls back to the server's default preset before Catppuccin. */
    var theme: String
        get() {
            val preset = serverTheme?.optString("preset")?.takeIf { it.isNotEmpty() && (allowMaterialYou || it != "material-you") }
            val raw = str("theme") ?: preset ?: "catppuccin"
            return if (raw == CUSTOM_THEME && customTheme == null) "catppuccin" else raw
        }
        set(v) = put("theme", v)
    var draft: String
        get() = str("draft", "")
        set(v) = put("draft", v)
    fun draftFor(threadId: String?): String = if (threadId.isNullOrEmpty()) draft else str("draft_thread_$threadId", "")
    fun setDraftFor(threadId: String?, value: String) {
        if (threadId.isNullOrEmpty()) draft = value else put("draft_thread_$threadId", value)
    }
    var pushToken: String?
        get() = str("pushToken")
        set(v) = put("pushToken", v)
    /** How fast the voice partner talks (Voice.SPEEDS); null for the server's default. */
    var voiceSpeed: Double?
        get() = str("voiceSpeed")?.toDoubleOrNull()?.takeIf { it in Voice.SPEEDS }
        set(v) = put("voiceSpeed", v?.toString())
    /** The echo the last voice call learned on this device, in dB (Barge). */
    var voiceEcho: Double?
        get() = str("voiceEcho")?.toDoubleOrNull()
        set(v) = put("voiceEcho", v?.toString())
    /** session id -> the last activity time the user has looked at, for "new reply" marks. */
    var seen: String
        get() = str("seen", "{}")
        set(v) = put("seen", v)
}

fun JSONObject.merged(o: JSONObject): JSONObject = JSONObject(toString()).apply {
    o.keys().forEach { put(it, o.get(it)) }
}

fun errorOf(e: IOException): String = (e as? HttpError)?.let {
    try { JSONObject(it.body).str("error") } catch (_: JSONException) { "" }
}.orEmpty().ifEmpty { if (e is HttpError) "Request failed (HTTP ${e.code})." else "Can't reach server." }

sealed interface Attachment {
    class Photo(val data: String, val preview: ImageBitmap, val gif: Boolean = false) : Attachment

    /** Any other file: it goes up to the server as soon as it is picked, and the message names it by id. */
    class Doc(name: String, preview: ImageBitmap? = null, gif: Boolean = false) : Attachment {
        var name by mutableStateOf(name)
        var preview by mutableStateOf(preview)
        var gif by mutableStateOf(gif)
        var id by mutableStateOf<String?>(null)
        var uploading by mutableStateOf(true)
        var job: Job? = null
    }
}

/** A message shown before the server echoes it back; a failed one waits for a retry tap. */
class Pending(val cid: String, val text: String, val sending: List<Attachment> = emptyList(), val reply: ReplyTo? = null) {
    var failed by mutableStateOf(false)
}

/** Per-client transport, caching, and memory bounds (phone defaults). */
data class StreamPolicy(
    val deltaCoalesceMs: Long = 40L,
    val chatSaveDelayMs: Long = 1500L,
    val pageSaveDelayMs: Long = 1000L,
    val capsRefreshMs: Long = 10 * 60_000L,
    val maxBackoffMs: Long = 10_000L,
    val jitterBackoff: Boolean = false,
    val maxChatEvents: Int = Int.MAX_VALUE,
    val showPageBeforeFetch: Boolean = false,
)

private const val PAGE_DRAWN_MAX = Store.PAGE_KEEP * 3 / 2

/**
 * The page of one agent: a shikigami ("worker", by id), one of the user's sessions ("session", by pid), or a side thread ("thread", by id).
 * A draft thread has no id until its first message starts it.
 */
class Page(val kind: String, id: String) {
    var id by mutableStateOf(id)
    /** Set once: a draft that becomes a thread stays the same screen. */
    val key = "$kind:$id"
    var row by mutableStateOf(JSONObject())
    var items by mutableStateOf<List<Item>>(emptyList())
    /** The open question (an AskUserQuestion input, plus tool_id and answerable). */
    var ask by mutableStateOf<JSONObject?>(null)
    /** The call that runs now: tool_id, tool, what, since, and its last output lines. */
    var live by mutableStateOf<JSONObject?>(null)
    /** Live streamed assistant text for an active worker or side thread turn (`w_delta`). */
    var liveText by mutableStateOf("")
    /** Why the app cannot type into this session, or null. */
    var reach by mutableStateOf<String?>(null)
    /** How a message reaches it: typed into its terminal window, "job" (its background job's reply), "seimei" (relayed by the dispatcher), or null. */
    var via by mutableStateOf<String?>(null)
    var note by mutableStateOf<String?>(null)
    var draft by mutableStateOf("")
    var files by mutableStateOf<List<Attachment.Doc>>(emptyList())
    /** The hint's name for this chat (docs/asr.md): "w:<id>", "t:<id>" or "s:<pid>". */
    val chatKey get() = (when (kind) { "worker" -> "w:"; "thread" -> "t:"; else -> "s:" }) + id
    var details by mutableStateOf(false)
    var stopping by mutableStateOf(false)
    /** A shikigami's run so far (metrics.rs), fetched when its details open. */
    var metrics by mutableStateOf<JSONObject?>(null)
    /** Messages sent to an agent, shown dimmed until its log has them. */
    val sent = mutableStateListOf<Pending>()

    var chat = Chat()
        internal set
    private val rawBuf = ArrayDeque<JSONObject>()
    /** The events as they came (the last Store.PAGE_KEEP), for the copy kept on disk. */
    val raw: List<JSONObject> get() = rawBuf
    var last = 0L
        internal set
    internal val liveBuf = StringBuilder()
    internal var liveFlush: Job? = null
    internal var lastLiveFlush = 0L
    internal var next: Long? = null
    internal var gapAt = 0L
    internal var poll: Job? = null
    internal var save: Job? = null
    internal var dirty = false
    /** The stream says a session's transcript grew: its poll reads at once. */
    internal val poke = Channel<Unit>(Channel.CONFLATED)
    // Events drawn into chat since it was last drawn anew from raw.
    private var drawn = 0

    private fun redraw(list: List<JSONObject>) {
        rawBuf.clear()
        val keep = if (list.size > Store.PAGE_KEEP) list.subList(list.size - Store.PAGE_KEEP, list.size) else list
        rawBuf.addAll(keep)
        chat = Chat()
        rawBuf.forEach(chat::add)
        drawn = rawBuf.size
    }

    internal fun publishItems() {
        items = chat.items.toList()
    }

    private fun finish(added: List<JSONObject>, reset: Boolean = false, deferPublish: Boolean = false): Boolean {
        // Remove a pending bubble when a matching user echo arrives (by cid or exact non-peer text/files), including after a reset catch-up.
        val source = if (reset) rawBuf else added
        for (e in source) {
            if (e.str("type") == "user" && e.str("from_worker").isEmpty() && sent.isNotEmpty()) {
                val cid = e.str("cid")
                val txt = e.str("text")
                val hit = (if (cid.isNotEmpty()) sent.firstOrNull { it.cid == cid } else null)
                    ?: if (txt.isNotEmpty()) sent.firstOrNull { it.text == txt }
                    else if ((e.optJSONArray("files")?.length() ?: 0) > 0) sent.firstOrNull { it.sending.isNotEmpty() }
                    else null
                if (hit != null) sent.remove(hit)
            }
        }
        for (e in added) if (e.opt("id") is Number) last = maxOf(last, e.getLong("id"))
        if (!deferPublish) publishItems()
        return true
    }

    /** Adds what is new in [evs], updates streaming events with an existing id in place, or starts over on [reset]. */
    fun take(evs: List<JSONObject>, reset: Boolean): Boolean = take(evs, reset, deferPublish = false)

    internal fun take(evs: List<JSONObject>, reset: Boolean, deferPublish: Boolean): Boolean {
        if (reset) {
            last = 0L
            gapAt = 0L
            redraw(evs)
            return finish(evs, reset = true, deferPublish = deferPublish)
        }
        if (evs.isEmpty()) return false
        // O(1) append fast path for single monotonic live events while below the redraw cap.
        if (evs.size == 1 && drawn < PAGE_DRAWN_MAX) {
            val e = evs[0]
            val idObj = e.opt("id")
            if (idObj is Number && idObj.toLong() > last) {
                rawBuf.addLast(e)
                if (rawBuf.size > Store.PAGE_KEEP) rawBuf.removeFirst()
                chat.add(e)
                drawn++
                return finish(evs, reset = false, deferPublish = deferPublish)
            }
        }
        val byId = HashMap<String, Int>(rawBuf.size)
        rawBuf.forEachIndexed { i, e -> e.opt("id")?.toString()?.let { byId[it] = i } }
        val merged = ArrayList(rawBuf)
        val fresh = ArrayList<JSONObject>()
        var replaced = false
        for (e in evs) {
            val id = e.opt("id")?.toString()
            val pos = id?.let(byId::get)
            if (pos != null) {
                val prev = merged[pos]
                if (e.str("text") != prev.str("text") || e.str("summary") != prev.str("summary") || e.str("command") != prev.str("command")) {
                    merged[pos] = e
                    replaced = true
                }
            } else {
                if (id != null) byId[id] = merged.size
                merged.add(e)
                fresh.add(e)
            }
        }
        if (fresh.isEmpty() && !replaced) return false
        val outOfOrder = kind != "session" && fresh.any { it.opt("id") is Number && it.getLong("id") < last }
        if (outOfOrder) {
            redraw(merged.sortedBy { if (it.opt("id") is Number) it.getLong("id") else Long.MAX_VALUE })
        } else if (replaced || drawn + fresh.size > PAGE_DRAWN_MAX) {
            // Rows stay bounded on a long session: past the cap they are drawn anew from the events raw keeps.
            redraw(merged)
        } else {
            rawBuf.clear()
            val keep = if (merged.size > Store.PAGE_KEEP) merged.subList(merged.size - Store.PAGE_KEEP, merged.size) else merged
            rawBuf.addAll(keep)
            fresh.forEach(chat::add)
            drawn += fresh.size
        }
        return finish(fresh, reset = false, deferPublish = deferPublish)
    }
}

/** Shared state, SSE stream, disk cache, and agent page controller for the phone and watch apps. */
abstract class BaseSeimeiModel<P : BasePrefs>(app: Application, val prefs: P) : AndroidViewModel(app), Dictation.Host {
    protected val store = Store(app.noBackupFilesDir)
    private val storedChat = viewModelScope.async(Dispatchers.IO) { if (prefs.device != null) store.read(Store.CHAT) else null }

    override var api = Api(prefs.server, app.cacheDir); protected set
    override val scope get() = viewModelScope
    override val cacheDir: File get() = getApplication<Application>().cacheDir

    var theme by mutableStateOf(prefs.theme); protected set
    var customTheme by mutableStateOf(prefs.customTheme); protected set
    var brand by mutableStateOf(prefs.brand); protected set
    var online by mutableStateOf(false); protected set
    var connected by mutableStateOf(false); protected set
    var busy by mutableStateOf(false); protected set
    /** What the dispatcher runs on: the default harness, or "acp:<name>" for an ACP agent or Codex. */
    var harness by mutableStateOf(""); protected set
    var live by mutableStateOf(""); protected set
    var liveLane by mutableStateOf("c"); protected set
    var liveRe by mutableStateOf(0L); protected set
    var items by mutableStateOf<List<Item>>(emptyList()); protected set
    var trail by mutableStateOf<List<Item>>(emptyList()); protected set
    var waiting by mutableStateOf(0); protected set
    var workers by mutableStateOf<List<JSONObject>>(emptyList()); protected set
    protected var workersTotal = -1
    var sessions by mutableStateOf<List<JSONObject>>(emptyList()); protected set
    /** The first workers or sessions snapshot arrived: empty lists before it are still loading, not definitive. */
    var rosterLoaded by mutableStateOf(false); protected set
    /** Active project thread id inside the primary Chat shell, or null for Main. */
    var activeThreadId by mutableStateOf<String?>(null); protected set
    var threads by mutableStateOf<List<JSONObject>>(emptyList()); protected set
    var threadsArchived by mutableStateOf(0); protected set
    var allThreads by mutableStateOf<List<JSONObject>?>(null); protected set
    var threadsDefaults by mutableStateOf<JSONObject?>(null); protected set
    var recentCwds by mutableStateOf<List<String>>(emptyList()); protected set
    var projectSuggestions by mutableStateOf<List<JSONObject>>(emptyList()); protected set
    var lastCwd by mutableStateOf(""); protected set
    var usage by mutableStateOf<JSONObject?>(null); protected set
    var cost by mutableStateOf<JSONObject?>(null); protected set
    var costRefreshing by mutableStateOf(false); protected set
    var watches by mutableStateOf<List<JSONObject>>(emptyList()); protected set
    /** Watches fetched at least once, and the last fetch's failure: an empty list is only definitive after a load. */
    var watchesLoaded by mutableStateOf(false); protected set
    var watchesError by mutableStateOf<String?>(null); protected set
    /** The swarms, as the stream's "swarms" snapshot last sent them (swarm.rs snapshot()). */
    var swarms by mutableStateOf<List<JSONObject>>(emptyList()); protected set
    var gallery by mutableStateOf<List<JSONObject>?>(null); protected set
    var page by mutableStateOf<Page?>(null); protected set
    var seen by mutableStateOf(try { JSONObject(prefs.seen) } catch (_: JSONException) { JSONObject() }); protected set
    var draft by mutableStateOf(prefs.draft); protected set
    val pending = mutableStateListOf<Pending>()
    var sent by mutableStateOf(0); protected set
    var snack by mutableStateOf<String?>(null)
    val dictation = Dictation(this)
    var asrOn by mutableStateOf(false); protected set
    var asrMode by mutableStateOf("transcribe"); protected set
    override val voiceNoteMode get() = asrMode == "voice_note"
    var voiceOn by mutableStateOf(false); protected set
    var voiceSpeed by mutableStateOf(prefs.voiceSpeed); protected set

    protected class ConvCache {
        var events = ArrayList<JSONObject>()
        var chat = Chat()
        var trailChat = Chat(lane = "t")
        var items: List<Item> = emptyList()
        var trail: List<Item> = emptyList()
        var waiting = 0
        var lastId = 0L
        var connected = false
        var busy = false
        var harness = ""
        var live = ""
        val liveBuf = StringBuilder()
        var liveLane = "c"
        var liveRe = 0L
        val pending = ArrayList<Pending>()

        fun liveIsEmpty() = live.isEmpty() && liveBuf.isEmpty()
        fun appendLive(text: String) { liveBuf.append(text) }
        fun flushLive() {
            if (liveBuf.isEmpty()) return
            live += liveBuf.toString()
            liveBuf.setLength(0)
        }
        fun clearLive() {
            liveBuf.setLength(0)
            if (live.isNotEmpty()) live = ""
            liveRe = 0L
        }

        var stalePublish = false

        fun rebuildCache() {
            val asks = Asks()
            chat = Chat(asks = asks)
            trailChat = Chat(lane = "t", asks = asks)
            events.forEach { ev ->
                if (ev.inTraj()) trailChat.add(ev) else chat.add(ev)
            }
            items = chat.items.toList()
            trail = trailChat.items.toList()
            waiting = chat.waiting
            stalePublish = false
        }

        fun routeOnly(ev: JSONObject) {
            if (ev.inTraj()) trailChat.add(ev) else chat.add(ev)
            stalePublish = true
        }

        fun ensurePublished() {
            if (!stalePublish) return
            items = chat.items.toList()
            trail = trailChat.items.toList()
            waiting = chat.waiting
            stalePublish = false
        }
    }

    protected var mainCache = ConvCache()
    protected val threadCaches = object : LinkedHashMap<String, ConvCache>(MAX_THREAD_CACHES + 1, 0.75f, true) {
        override fun removeEldestEntry(eldest: MutableMap.MutableEntry<String, ConvCache>?): Boolean =
            size > MAX_THREAD_CACHES
    }

    protected fun trimThreadCaches(keep: Int = 0) {
        if (keep <= 0) {
            threadCaches.clear()
            return
        }
        val it = threadCaches.entries.iterator()
        while (threadCaches.size > keep && it.hasNext()) {
            it.next()
            it.remove()
        }
    }

    protected fun clearMediaCache() {
        val target = api
        viewModelScope.launch(Dispatchers.IO + NonCancellable) { target.clearMediaCache() }
    }

    protected var events = ArrayList<JSONObject>()
    protected var chat = Chat()
    protected var trailChat = Chat(lane = "t")
    protected var lastId = 0L
    protected var stream: Job? = null
    /** On screen between onStart and onStop; the drawer badge reads it, so the getter stays public. */
    var foreground = false; protected set
    protected var restored = false
    protected var chatSave: Job? = null
    protected var chatDirty = false
    protected var draftSave: Job? = null
    protected var costFetched = 0L
    /** Counts page opens, so a slow answer for a page no longer wanted is dropped. */
    protected var opening = 0
    /** Live worker/thread events buffered while an uncached page fetch is in flight. */
    private var openingTargetId: String? = null
    private val openingBuffer = ArrayList<JSONObject>()

    private val deltaBuf = StringBuilder()
    private var deltaLane = "c"
    private var deltaRe = 0L
    private var deltaFlush: Job? = null
    private var lastDeltaFlush = 0L
    private var asrCheckedAt = 0L
    private var voiceCheckedAt = 0L

    // ---------- client policy hooks ----------

    protected abstract val isReady: Boolean
    protected abstract val clientName: String
    protected open val policy = StreamPolicy()
    protected open val allowChatTrim: Boolean get() = true
    protected open val activeTransport: Boolean get() = foreground
    protected open val hasNetwork: Boolean get() = true

    protected abstract fun currentView(): String
    protected open fun asrScreen(): String = if (page != null) "agents" else "chat"
    protected open fun onPresenceView(view: String) {}
    protected open fun onBrandChanged(brand: String) {}
    protected open fun onServerThemeChanged() {}
    protected open fun onSpeedChanged(speed: Double) {}
    protected open fun onConnectStart(scope: CoroutineScope, began: Long): Job? = null
    protected open suspend fun prepareStream(freshAuth: Boolean) {}
    /** Return false to stop the stream loop, true to force fresh auth on the next try, or null for normal backoff. */
    protected open fun onStreamError(e: Exception): Boolean? = null
    protected open fun onStreamDisconnected(wasOnline: Boolean, began: Long) {}
    protected open fun onStreamOpen() {}
    protected open suspend fun onBeforeRestore() {}
    protected open fun onHistoryMeta(r: JSONObject) {}
    protected open fun onHistoryLoaded() = rebuild()
    protected open fun onChatReset() {}
    protected open fun onChatEvent(ev: JSONObject) {}
    protected open fun onThreadChatEvent(tid: String, ev: JSONObject) {}
    protected open fun onActiveThreadReconnected() {}
    protected open fun onExtraStreamEvent(type: String, ev: JSONObject) {}
    protected open fun onWorkersTaken() {}
    protected open fun onSwarmsTaken() {}
    protected open fun onThreadsTaken(moved: Boolean) {}
    protected open fun onThreadViewed(pg: Page) {}
    protected open fun onPageClosed() {}
    protected open fun onChatTrimmed(firstId: Long) {}

    protected fun launchIo(block: suspend () -> Unit) {
        viewModelScope.launch {
            try { block() } catch (_: IOException) {}
        }
    }

    protected fun throttledCost(force: Boolean = false, block: suspend () -> Unit) {
        val now = System.currentTimeMillis()
        if (!force && now - costFetched < 15_000) return
        if (costRefreshing) return
        costFetched = now
        costRefreshing = true
        viewModelScope.launch {
            try { block() } catch (_: IOException) {} finally { costRefreshing = false }
        }
    }

    protected fun applyBrand(raw: String?) {
        val next = normalizeBrand(raw)
        if (next != brand) {
            brand = next
            prefs.brand = next
            onBrandChanged(next)
        }
    }

    protected fun setServerTheme(raw: JSONObject?) {
        val encoded = raw?.toString()
        if (encoded != prefs.serverThemeJson) {
            prefs.serverThemeJson = encoded
            customTheme = prefs.customTheme
            theme = prefs.theme
            onServerThemeChanged()
        }
    }

    // ---------- transport, stream and disk cache ----------

    protected fun wakePage() {
        val pg = page ?: return
        if (pg.kind == "session") {
            if (pg.poll?.isActive != true) pg.poll = viewModelScope.launch { pollSession(pg) }
            pg.poke.trySend(Unit)
        }
    }

    protected fun suspendTransport() {
        flushDraft()
        flushDelta()
        saveChat(now = true)
        page?.let {
            it.poll?.cancel()
            it.poll = null
            savePage(it, now = true)
        }
        stream?.cancel()
        stream = null
        api.closeStream()
        online = false
    }

    protected fun connect() {
        if (!activeTransport) return
        stream?.cancel()
        val began = System.currentTimeMillis()
        online = false
        stream = viewModelScope.launch {
            val grace = onConnectStart(this, began)
            var wait = 1000L
            var fresh = false
            while (isActive && activeTransport) {
                if (!hasNetwork) return@launch
                val ch = Channel<JSONObject>(Channel.UNLIMITED)
                val reader = launch {
                    for (first in ch) {
                        var dirty = handle(first, deferPublish = true)
                        while (true) {
                            val next = ch.tryReceive().getOrNull() ?: break
                            if (handle(next, deferPublish = true)) dirty = true
                        }
                        if (dirty) publish()
                        flushPendingPage()
                    }
                }
                var err: Exception? = null
                try {
                    prepareStream(fresh)
                    fresh = false
                    restore()
                    val mainEvs = if (activeThreadId == null) events else mainCache.events
                    if (mainEvs.isEmpty()) loadHistory() else catchUp()
                    val mainLast = if (activeThreadId == null) lastId else mainCache.lastId
                    api.stream(mainLast, onOpen = { ch.trySend(OPEN) }) { ch.trySend(it) }
                } catch (e: CancellationException) {
                    ch.close()
                    throw e
                } catch (e: Exception) {
                    err = e
                }
                ch.close()
                reader.join()
                if (err != null) {
                    when (onStreamError(err)) {
                        false -> return@launch
                        true -> fresh = true
                        null -> if (err !is IOException && err !is JSONException) throw err
                    }
                }
                if (!isActive || !activeTransport || !hasNetwork) break
                val wasOnline = online
                if (wasOnline) wait = 1000L
                online = false
                grace?.cancel()
                onStreamDisconnected(wasOnline, began)
                val pause = if (policy.jitterBackoff) (wait * (0.8 + Math.random() * 0.4)).toLong() else wait
                delay(pause)
                wait = (wait * 2).coerceAtMost(policy.maxBackoffMs)
            }
        }
    }

    private fun applyHistoryMeta(r: JSONObject) {
        if (r.has("name")) applyBrand(r.optString("name"))
        setServerTheme(r.optJSONObject("theme"))
        onHistoryMeta(r)
    }

    private fun applyHistoryState(r: JSONObject) {
        r.optJSONObject("state")?.let { st ->
            if (activeThreadId == null) setState(st) else applyStateToCache(st, mainCache)
        }
        takeWorkers(r.optJSONArray("workers").objects(), r.optInt("workers_total", -1))
        r.optJSONObject("threads")?.let(::takeThreads)
        // The history bootstrap carries the swarms too, so a restart shows them before any mutation.
        r.optJSONArray("swarms")?.let { takeSwarms(it.objects()) }
    }

    private suspend fun loadHistory() {
        val r = api.get("api/history?limit=200")
        applyHistoryMeta(r)
        val evs = r.getJSONArray("events")
        val list = ArrayList(List(evs.length()) { evs.getJSONObject(it) })
        val last = r.getLong("last")
        val echoed = list.map { it.str("cid") }.toSet()
        if (activeThreadId == null) {
            events = list
            lastId = last
            applyHistoryState(r)
            pending.removeAll { it.cid in echoed }
            onHistoryLoaded()
        } else {
            mainCache.events = list
            mainCache.lastId = last
            mainCache.pending.removeAll { it.cid in echoed }
            mainCache.rebuildCache()
            applyHistoryState(r)
        }
        chatDirty = true
        saveChat()
    }

    private suspend fun restore() {
        if (restored) return
        restored = true
        onBeforeRestore()
        val c = storedChat.await() ?: return
        val mainEvs = if (activeThreadId == null) events else mainCache.events
        if (mainEvs.isNotEmpty()) return
        val evs = c.optJSONArray("events").objects()
        if (evs.isEmpty()) return
        if (activeThreadId == null) {
            events = ArrayList(evs)
            lastId = events.last().optLong("id")
            onHistoryLoaded()
        } else {
            mainCache.events = ArrayList(evs)
            mainCache.lastId = mainCache.events.last().optLong("id")
            mainCache.rebuildCache()
        }
    }

    private suspend fun catchUp() {
        val r = api.get("api/history?limit=0")
        applyHistoryMeta(r)
        val last = r.getLong("last")
        val curMainLast = if (activeThreadId == null) lastId else mainCache.lastId
        if (last < curMainLast || last - curMainLast > Store.CHAT_KEEP) return loadHistory()
        applyHistoryState(r)
    }

    private fun scheduleWrite(delayMs: Long, now: Boolean, snapshot: () -> (() -> Unit)?): Job? = if (now) {
        snapshot()?.let { write -> viewModelScope.launch(Dispatchers.IO + NonCancellable) { write() } }
    } else viewModelScope.launch {
        delay(delayMs)
        val write = snapshot() ?: return@launch
        withContext(Dispatchers.IO + NonCancellable) { write() }
    }

    protected fun saveChat(now: Boolean = false) {
        val mainEvs = if (activeThreadId == null) events else mainCache.events
        if (!chatDirty || mainEvs.isEmpty() || prefs.device == null) return
        chatSave?.cancel()
        chatSave = scheduleWrite(policy.chatSaveDelayMs, now) {
            val cur = if (activeThreadId == null) events else mainCache.events
            if (!chatDirty || cur.isEmpty() || prefs.device == null) return@scheduleWrite null
            chatDirty = false
            val snap = cur.takeLast(Store.CHAT_KEEP)
            return@scheduleWrite { store.write(Store.CHAT, JSONObject().put("events", Store.tail(snap, Store.CHAT_KEEP)).toString()) }
        }
    }

    protected fun savePage(pg: Page, now: Boolean = false) {
        if (!pg.dirty || pg.id.isEmpty()) return
        pg.save?.cancel()
        pg.save = scheduleWrite(policy.pageSaveDelayMs, now) {
            if (!pg.dirty || pg.id.isEmpty()) return@scheduleWrite null
            pg.dirty = false
            val raw = ArrayList(pg.raw)
            val last = pg.last
            val row = pg.row
            val next = pg.next
            val key = Store.pageKey(pg.kind, pg.id)
            return@scheduleWrite {
                val data = JSONObject().put("events", JSONArray(raw)).put("last", last).put("row", row)
                    .put("shape", Store.SESSION_SHAPE).apply { next?.let { put("next", it) } }.toString()
                store.write(key, data)
            }
        }
    }

    protected fun resetChatState() {
        restored = true
        chatSave?.cancel()
        chatDirty = false
        clearLive()
        page?.let { clearPageLive(it); it.poll?.cancel(); it.save?.cancel() }
        page = null
        opening++
        activeThreadId = null
        mainCache = ConvCache()
        threadCaches.clear()
        events = ArrayList()
        pending.clear()
        lastId = 0
        workersTotal = -1
        onChatReset()
        rebuild()
    }

    /** Swaps the active Chat/Trajectory conversation between Main (`null`) and a project thread. */
    protected fun swapActiveThread(target: String?) {
        if (activeThreadId == target) return
        flushDraft()
        flushDelta()
        val snap = ConvCache().also {
            it.events = events
            it.chat = chat
            it.trailChat = trailChat
            it.items = items
            it.trail = trail
            it.waiting = waiting
            it.lastId = lastId
            it.connected = connected
            it.busy = busy
            it.harness = harness
            it.live = live
            it.liveLane = liveLane
            it.liveRe = liveRe
            it.pending.addAll(pending)
        }
        val prev = activeThreadId
        if (prev == null) mainCache = snap else threadCaches[prev] = snap

        val next = if (target == null) mainCache else threadCaches.remove(target) ?: ConvCache().also { c ->
            val row = threads.firstOrNull { it.str("id") == target } ?: allThreads?.firstOrNull { it.str("id") == target }
            if (row != null) {
                c.connected = row.optBoolean("connected")
                c.busy = row.optBoolean("busy") || row.str("state") in setOf("running", "starting")
                c.harness = row.str("harness")
            }
        }
        next.flushLive()
        next.ensurePublished()
        events = next.events
        chat = next.chat
        trailChat = next.trailChat
        items = next.items
        trail = next.trail
        waiting = next.waiting
        lastId = next.lastId
        connected = next.connected
        busy = next.busy
        harness = next.harness
        live = next.live
        liveLane = next.liveLane
        liveRe = next.liveRe
        deltaRe = 0L
        pending.clear()
        pending.addAll(next.pending)
        activeThreadId = target
        draft = prefs.draftFor(target)
    }

    protected fun applyStateToCache(ev: JSONObject, cache: ConvCache) {
        cache.connected = ev.optBoolean("connected")
        cache.busy = ev.optBoolean("busy")
        cache.harness = ev.optString("harness")
        if (!cache.busy) {
            cache.clearLive()
        }
    }

    private fun applyStoredToCache(ev: JSONObject, cache: ConvCache): Boolean {
        val id = ev.optLong("id")
        if (id > 0 && id <= cache.lastId) return false
        if (id > 0) cache.lastId = id
        val type = ev.str("type")
        if (type == "assistant") {
            cache.clearLive()
        }
        if (type == "user" && ev.str("cid").isNotEmpty()) cache.pending.removeAll { it.cid == ev.str("cid") }
        cache.events.add(ev)
        if (cache.events.size > policy.maxChatEvents) {
            cache.events = ArrayList(cache.events.takeLast(Store.CHAT_KEEP))
            cache.rebuildCache()
        } else {
            cache.routeOnly(ev)
        }
        return true
    }

    protected fun trimActiveChatIfNeeded() {
        if (allowChatTrim && events.size > policy.maxChatEvents) {
            events = ArrayList(events.takeLast(Store.CHAT_KEEP))
            rebuild()
            onChatTrimmed(events.firstOrNull()?.optLong("id") ?: 0L)
        }
    }

    // ---------- chat rendering and streaming ----------

    protected fun rebuild() {
        val asks = Asks()
        chat = Chat(asks = asks)
        trailChat = Chat(lane = "t", asks = asks)
        events.forEach(::route)
        publish()
    }

    /** One event, drawn where it belongs: trajectory events stay in the trajectory, chat events in the chat. */
    protected fun route(ev: JSONObject) {
        if (ev.inTraj()) trailChat.add(ev) else chat.add(ev)
    }

    protected fun publish() {
        items = chat.items.toList()
        trail = trailChat.items.toList()
        waiting = chat.waiting
    }

    protected fun clearLive() {
        deltaFlush?.cancel()
        deltaFlush = null
        deltaBuf.setLength(0)
        deltaRe = 0L
        liveRe = 0L
        if (live.isNotEmpty()) live = ""
    }

    private fun clearPageLive(pg: Page) {
        pg.liveFlush?.cancel()
        pg.liveFlush = null
        pg.liveBuf.setLength(0)
        pg.lastLiveFlush = 0L
        if (pg.liveText.isNotEmpty()) pg.liveText = ""
    }

    private fun flushPageLive(pg: Page) {
        pg.liveFlush?.cancel()
        pg.liveFlush = null
        if (pg.liveBuf.isEmpty()) return
        pg.liveText += pg.liveBuf.toString()
        pg.liveBuf.setLength(0)
        pg.lastLiveFlush = System.currentTimeMillis()
    }

    private fun appendPageLive(pg: Page, delta: String) {
        if (delta.isEmpty()) return
        pg.liveBuf.append(delta)
        val elapsed = System.currentTimeMillis() - pg.lastLiveFlush
        if (elapsed >= policy.deltaCoalesceMs) {
            flushPageLive(pg)
        } else if (pg.liveFlush?.isActive != true) {
            pg.liveFlush = viewModelScope.launch {
                delay(policy.deltaCoalesceMs - elapsed)
                flushPageLive(pg)
            }
        }
    }

    /** Placement of the streaming live bubble in a reversed list (`items.asReversed()`). */
    fun liveInsertIndex(lane: String): Int =
        if (lane == "c") chat.liveInsertIndex(liveRe, pending.isNotEmpty()) else -1

    protected fun flushDelta() {
        deltaFlush?.cancel()
        deltaFlush = null
        if (deltaBuf.isEmpty()) return
        if (live.isEmpty()) {
            liveLane = deltaLane
            liveRe = deltaRe
        }
        live += deltaBuf.toString()
        deltaBuf.setLength(0)
        lastDeltaFlush = System.currentTimeMillis()
    }

    // Batch streaming text deltas so fast token bursts do not re-parse Markdown on every chunk.
    private fun pushDelta(ev: JSONObject) {
        val text = ev.str("text")
        if (text.isEmpty()) return
        if (live.isEmpty() && deltaBuf.isEmpty()) {
            deltaLane = if (ev.str("lane") == "t") "t" else "c"
            deltaRe = ev.optLong("re")
        }
        deltaBuf.append(text)
        val elapsed = System.currentTimeMillis() - lastDeltaFlush
        if (elapsed >= policy.deltaCoalesceMs) {
            flushDelta()
        } else if (deltaFlush?.isActive != true) {
            deltaFlush = viewModelScope.launch {
                delay(policy.deltaCoalesceMs - elapsed)
                flushDelta()
            }
        }
    }

    protected fun setState(ev: JSONObject) {
        connected = ev.optBoolean("connected")
        busy = ev.optBoolean("busy")
        harness = ev.optString("harness")
        if (!busy) clearLive()
    }

    private fun applyActiveEvent(ev: JSONObject, deferPublish: Boolean, isMain: Boolean): Boolean {
        val type = ev.str("type")
        val id = ev.optLong("id")
        if (id > 0 && id <= lastId) return false
        if (id > 0) lastId = id
        if (type == "assistant") clearLive()
        if (type == "user" && ev.str("cid").isNotEmpty()) pending.removeAll { it.cid == ev.str("cid") }
        events.add(ev)
        if (isMain) chatDirty = true
        // Pause routine trimming while the user is scrolled up (e.g. viewing a search hit); keep a hard ceiling.
        val cap = if (allowChatTrim) policy.maxChatEvents
            else if (policy.maxChatEvents > Int.MAX_VALUE / 4) Int.MAX_VALUE else policy.maxChatEvents * 4
        val trimmed = events.size > cap
        if (trimmed) {
            events = ArrayList(events.takeLast(Store.CHAT_KEEP))
            rebuild()
            onChatTrimmed(events.firstOrNull()?.optLong("id") ?: 0L)
        } else {
            route(ev)
            if (!deferPublish) publish()
        }
        if (isMain) {
            onChatEvent(ev)
            saveChat()
        }
        return !trimmed
    }

    private fun handle(ev: JSONObject, deferPublish: Boolean = false): Boolean {
        if (ev === OPEN) {
            online = true
            presence()
            refreshPage()
            if (activeThreadId != null) onActiveThreadReconnected()
            val now = System.currentTimeMillis()
            if (now - asrCheckedAt > policy.capsRefreshMs) checkAsr()
            if (now - voiceCheckedAt > policy.capsRefreshMs) checkFlag("api/voice", { voiceOn = it }, { voiceCheckedAt = it })
            onStreamOpen()
            return false
        }
        val type = ev.str("type")
        if (ev.has("id")) {
            return if (activeThreadId == null) {
                applyActiveEvent(ev, deferPublish, isMain = true)
            } else {
                if (applyStoredToCache(ev, mainCache)) {
                    chatDirty = true
                    onChatEvent(ev)
                    saveChat()
                }
                false
            }
        }
        when (type) {
            "reset" -> {
                if (activeThreadId == null) {
                    events = ArrayList()
                    lastId = 0L
                    clearLive()
                    chatSave?.cancel()
                    chatDirty = false
                    viewModelScope.launch(Dispatchers.IO + NonCancellable) { store.drop(Store.CHAT) }
                    onChatReset()
                    rebuild()
                } else {
                    val keptPending = ArrayList(mainCache.pending)
                    mainCache = ConvCache().also { it.pending.addAll(keptPending) }
                    chatSave?.cancel()
                    chatDirty = false
                    viewModelScope.launch(Dispatchers.IO + NonCancellable) { store.drop(Store.CHAT) }
                }
            }
            "state" -> if (activeThreadId == null) setState(ev) else applyStateToCache(ev, mainCache)
            "t_state" -> {
                val tid = ev.str("thread")
                val st = ev.optJSONObject("state") ?: ev
                if (tid.isNotEmpty()) {
                    if (activeThreadId == tid) setState(st)
                    else threadCaches[tid]?.let { applyStateToCache(st, it) }
                }
            }
            "delta" -> {
                if (activeThreadId == null) pushDelta(ev)
                else {
                    val text = ev.str("text")
                    if (text.isNotEmpty()) {
                        if (mainCache.liveIsEmpty()) {
                            mainCache.liveLane = if (ev.str("lane") == "t") "t" else "c"
                            mainCache.liveRe = ev.optLong("re")
                        }
                        mainCache.appendLive(text)
                    }
                }
            }
            "workers" -> takeWorkers(ev.optJSONArray("list").objects(), ev.optInt("total", -1))
            "sessions" -> takeSessions(ev.optJSONArray("list").objects())
            "w" -> {
                val wid = ev.str("worker")
                val inner = ev.optJSONObject("ev")
                if (wid.isNotEmpty() && inner != null && activeThreadId == wid) {
                    val dirty = applyActiveEvent(inner, deferPublish, isMain = false)
                    onThreadChatEvent(wid, inner)
                    return dirty
                }
                workerEvent(ev, deferPublish)
            }
            "w_delta" -> {
                val wid = ev.str("worker")
                if (wid.isNotEmpty() && activeThreadId == wid) {
                    pushDelta(ev)
                } else {
                    workerDelta(ev)
                }
            }
            "threads" -> takeThreads(ev)
            "s" -> pokeSession(ev.optLong("pid").toString())
            "usage" -> usage = ev
            "swarms" -> takeSwarms(ev.optJSONArray("list").objects())
            else -> onExtraStreamEvent(type, ev)
        }
        return false
    }

    // ---------- workers, sessions, threads and agent pages ----------

    private fun takeWorkers(list: List<JSONObject>, total: Int = -1) {
        workers = list
        if (total >= 0) workersTotal = total
        rosterLoaded = true
        page?.takeIf { it.kind == "worker" }?.let { pg ->
            list.firstOrNull { it.str("id") == pg.id }?.let {
                pg.row = pg.row.merged(it)
                if (pg.row.str("state") !in setOf("starting", "running", "asking")) clearPageLive(pg)
            }
        }
        onWorkersTaken()
    }

    private fun takeSwarms(list: List<JSONObject>) {
        swarms = list
        rosterLoaded = true
        onSwarmsTaken()
    }

    private fun takeThreads(l: JSONObject) {
        threads = l.optJSONArray("list").objects()
        val moved = l.optInt("archived") != threadsArchived
        threadsArchived = l.optInt("archived")
        l.optJSONObject("defaults")?.let { threadsDefaults = it }
        l.optJSONArray("recent_cwds")?.let { a ->
            recentCwds = List(a.length()) { a.optString(it) }.filter { it.isNotEmpty() }
        }
        l.optJSONArray("projects")?.let { a ->
            projectSuggestions = a.objects()
        }
        page?.takeIf { it.kind == "thread" && it.id.isNotEmpty() }?.let { pg ->
            threads.firstOrNull { it.str("id") == pg.id }?.let {
                pg.row = pg.row.merged(it)
                if (pg.row.str("state") !in setOf("starting", "running", "asking")) clearPageLive(pg)
            }
        }
        onThreadsTaken(moved)
    }

    private fun takeSessions(list: List<JSONObject>) {
        // A session seen for the first time starts read; only clone seen when a new id appears or pruning is needed.
        var fresh = false
        for (x in list) {
            val id = x.str("session_id")
            if (id.isNotEmpty() && !seen.has(id)) {
                fresh = true
                break
            }
        }
        val prune = seen.length() > MAX_SEEN_KEYS
        if (fresh || prune) {
            val s = JSONObject(seen.toString())
            if (prune) {
                val liveIds = HashSet<String>(list.size)
                for (x in list) x.str("session_id").takeIf { it.isNotEmpty() }?.let(liveIds::add)
                val stale = ArrayList<String>()
                s.keys().forEach { k -> if (k !in liveIds) stale.add(k) }
                val drop = (s.length() - MAX_SEEN_KEYS).coerceAtMost(stale.size)
                for (i in 0 until drop) s.remove(stale[i])
            }
            for (x in list) {
                val id = x.str("session_id")
                if (id.isNotEmpty() && !s.has(id)) {
                    s.put(id, if (x.str("status") == "busy") 0.0 else x.optDouble("active", 0.0))
                }
            }
            saveSeen(s)
        }
        sessions = list
        rosterLoaded = true
        page?.takeIf { it.kind == "session" }?.let { pg ->
            list.firstOrNull { it.optLong("pid").toString() == pg.id }?.let { pg.row = pg.row.merged(it) }
        }
    }

    private fun saveSeen(s: JSONObject) {
        seen = s
        prefs.seen = s.toString()
    }

    protected fun markPageDirty(pg: Page) { pg.dirty = true }
    protected fun stopPagePoll() { page?.let { it.poll?.cancel(); it.poll = null } }
    protected fun pokeSession(id: String) { page?.takeIf { it.kind == "session" && it.id == id }?.poke?.trySend(Unit) }

    private suspend fun fetchSession(id: String, from: Long?, prevSid: String, dropOnReset: Boolean): JSONObject {
        var r = api.get(if (from != null) "api/sessions/$id?from=$from" else "api/sessions/$id")
        // A pid reused by another session, or a transcript that shrank: load it fresh.
        val nextSid = r.getJSONObject("session").str("session_id")
        val sidChanged = from != null && prevSid.isNotEmpty() && nextSid.isNotEmpty() && nextSid != prevSid
        val shrunk = from != null && r.opt("next") is Number && r.getLong("next") < from
        if ((sidChanged || shrunk) && !r.optBoolean("reset")) {
            if (dropOnReset) withContext(Dispatchers.IO) { store.drop(Store.pageKey("session", id)) }
            r = api.get("api/sessions/$id").put("reset", true)
        }
        return r
    }

    protected fun openPage(kind: String, id: String) {
        val token = ++opening
        openingTargetId = null
        openingBuffer.clear()
        page?.poll?.cancel()
        fun listedNow() = when (kind) {
            "worker" -> workers.firstOrNull { it.str("id") == id }
            "thread" -> threads.firstOrNull { it.str("id") == id } ?: allThreads?.firstOrNull { it.str("id") == id }
            else -> sessions.firstOrNull { it.optLong("pid").toString() == id }
        } ?: JSONObject()
        val prevList = when (kind) { "worker" -> workers; "thread" -> threads; else -> null }
        val immediate = if (policy.showPageBeforeFetch) Page(kind, id).also { it.row = listedNow(); page = it } else null
        // Buffer live worker/thread flashes before the async disk read starts so nothing emitted during store.read is dropped.
        if (immediate == null && (kind == "worker" || kind == "thread")) {
            openingTargetId = id
        }
        viewModelScope.launch {
            val kept = withContext(Dispatchers.IO) { store.read(Store.pageKey(kind, id)) }
                ?.takeIf { kind != "session" || it.optInt("shape") == Store.SESSION_SHAPE }
            if (token != opening) return@launch
            var cached: Page? = null
            if (kept != null) {
                val pg = immediate ?: Page(kind, id)
                if (pg.raw.isEmpty()) {
                    pg.take(kept.optJSONArray("events").objects(), reset = true)
                    pg.last = kept.optLong("last")
                    if (kept.has("next") && !kept.isNull("next")) pg.next = kept.getLong("next")
                    pg.row = (kept.optJSONObject("row") ?: JSONObject()).merged(listedNow())
                    cached = pg
                }
                if (immediate == null) {
                    val early = if (openingTargetId == id) ArrayList(openingBuffer) else emptyList()
                    openingTargetId = null
                    openingBuffer.clear()
                    if (early.isNotEmpty()) pg.take(early, reset = false)
                    page = pg
                    presence()
                }
            }
            var activePg = cached ?: immediate
            try {
                val r = if (kind == "session") fetchSession(id, cached?.next, cached?.row?.str("session_id").orEmpty(), dropOnReset = false)
                else api.get("api/${kind}s/$id" + if (cached != null && cached.last > 0) "?after=${cached.last}" else "")
                if (token != opening) return@launch
                val buffered = if (openingTargetId == id) ArrayList(openingBuffer) else emptyList()
                openingTargetId = null
                openingBuffer.clear()
                val pg = activePg ?: Page(kind, id)
                activePg = pg
                val curList = when (kind) { "worker" -> workers; "thread" -> threads; else -> null }
                val freshListed = listedNow()
                val prevNext = pg.next
                val prevRow = pg.row.toString()
                // On Wear (showPageBeforeFetch), preserve live flashes newer than the initial HTTP snapshot instead of wiping them on reset.
                val liveBeforeFetch = if (immediate != null && cached == null && !r.optBoolean("reset") && (kind == "worker" || kind == "thread")) pg.raw else emptyList()
                var changed = pg.take(r.getJSONArray("events").objects(), reset = cached == null || r.optBoolean("reset"))
                if (liveBeforeFetch.isNotEmpty()) {
                    val newer = liveBeforeFetch.filter { it.opt("id") is Number && it.getLong("id") > pg.last }
                    if (newer.isNotEmpty() && pg.take(newer, reset = false)) changed = true
                }
                if (buffered.isNotEmpty() && pg.take(buffered, reset = false)) changed = true
                when (kind) {
                    "worker", "thread" -> {
                        val fetched = r.getJSONObject(kind)
                        pg.row = if (prevList != null && curList !== prevList && freshListed.length() > 0) {
                            pg.row.merged(fetched).merged(freshListed)
                        } else {
                            pg.row.merged(freshListed).merged(fetched)
                        }
                    }
                    else -> { pg.row = pg.row.merged(freshListed); takeSession(pg, r) }
                }
                if (page !== pg) { page = pg; presence() }
                if (cached == null || changed || pg.next != prevNext || pg.row.toString() != prevRow) {
                    pg.dirty = true
                    savePage(pg)
                }
                if (kind == "thread") onThreadViewed(pg)
            } catch (e: HttpError) {
                if (immediate != null) immediate.note = if (e.code == 404) "Removed from server." else "Request failed (HTTP ${e.code})."
                else if (cached == null) snack = "Can't reach server."
                else if (e.code == 404) cached.note = "Removed from server. Showing cached copy."
            } catch (_: IOException) {
                if (immediate != null) immediate.note = "Can't reach server."
                else snack = if (cached == null) "Can't reach server." else "Offline. Showing cached copy."
            } finally {
                if (token == opening && openingTargetId == id) {
                    openingTargetId = null
                    openingBuffer.clear()
                }
                // Start session polling only after the initial fetch settles, so the two cannot race.
                if (activeTransport && kind == "session" && token == opening && activePg != null && page === activePg && activePg.poll?.isActive != true) {
                    activePg.poll = viewModelScope.launch { pollSession(activePg) }
                }
            }
        }
    }

    private fun takeSession(pg: Page, r: JSONObject) {
        if (r.opt("next") is Number) pg.next = r.getLong("next")
        val mergedRow = pg.row.merged(r.getJSONObject("session"))
        if (mergedRow.toString() != pg.row.toString()) pg.row = mergedRow
        pg.reach = r.str("reach").ifEmpty { null }
        pg.via = r.str("via").ifEmpty { null }
        val ask = r.optJSONObject("ask")
        if (ask?.toString() != pg.ask?.toString()) pg.ask = ask
        val liveObj = r.optJSONObject("doing")?.let { d -> JSONObject(d.toString()).put("output", r.optJSONObject("live")?.optJSONArray("output") ?: JSONArray()) }
        if (liveObj?.toString() != pg.live?.toString()) pg.live = liveObj
        val id = pg.row.str("session_id")
        val active = pg.row.optDouble("active", 0.0)
        if (id.isNotEmpty() && seen.optDouble(id, -1.0) != active) saveSeen(JSONObject(seen.toString()).put(id, active))
    }

    private suspend fun pollSession(pg: Page) {
        while (activeTransport) {
            // SSE "s" pokes pg.poke immediately on growth; this timer is only a low-frequency fallback.
            withTimeoutOrNull(if (online) 15_000L else 4_000L) { pg.poke.receive() }
            if (!activeTransport || !isReady) break
            try {
                val r = fetchSession(pg.id, pg.next, pg.row.str("session_id"), dropOnReset = true)
                if (page !== pg) return
                val prevNext = pg.next
                val prevRow = pg.row.toString()
                val changed = pg.take(r.getJSONArray("events").objects(), r.optBoolean("reset"))
                takeSession(pg, r)
                if (changed || pg.next != prevNext || pg.row.toString() != prevRow) {
                    pg.dirty = true
                    savePage(pg)
                }
            } catch (e: HttpError) {
                if (e.code == 404) { pg.reach = "The session has ended"; return }
            } catch (_: IOException) {
            }
        }
    }

    /** Back online: the open page fetches what came while the stream was down. */
    protected fun refreshPage(after: Long? = null) {
        if (page?.kind == "session") return wakePage()
        val pg = page?.takeIf { (it.kind == "worker" || it.kind == "thread") && it.id.isNotEmpty() } ?: return
        val prevList = if (pg.kind == "worker") workers else threads
        launchIo {
            val r = api.get("api/${pg.kind}s/${pg.id}?after=${after ?: pg.last}")
            if (page !== pg) return@launchIo
            val prevRow = pg.row.toString()
            val changed = pg.take(r.getJSONArray("events").objects(), reset = r.optBoolean("reset"))
            val curList = if (pg.kind == "worker") workers else threads
            val liveRow = curList.firstOrNull { it.str("id") == pg.id }
            val fetched = r.getJSONObject(pg.kind)
            pg.row = if (curList !== prevList && liveRow != null) {
                pg.row.merged(fetched).merged(liveRow)
            } else {
                val base = liveRow?.let { pg.row.merged(it) } ?: pg.row
                base.merged(fetched)
            }
            if (changed || pg.row.toString() != prevRow) { pg.dirty = true; savePage(pg) }
            if (pg.kind == "thread") onThreadViewed(pg)
        }
    }

    private fun workerDelta(ev: JSONObject) {
        val pg = page?.takeIf { (it.kind == "worker" || it.kind == "thread") && it.id == ev.str("worker") } ?: return
        val delta = ev.str("text")
        appendPageLive(pg, delta)
    }

    private var pendingPagePublish: Page? = null

    private fun flushPendingPage() {
        val pg = pendingPagePublish ?: return
        pendingPagePublish = null
        if (page === pg) pg.publishItems()
    }

    private fun workerEvent(ev: JSONObject, deferPublish: Boolean = false) {
        val wid = ev.str("worker")
        val e = ev.optJSONObject("ev") ?: return
        if (openingTargetId == wid) {
            openingBuffer.add(e)
            return
        }
        val pg = page?.takeIf { (it.kind == "worker" || it.kind == "thread") && it.id == wid } ?: return
        val prev = pg.last
        val id = if (e.opt("id") is Number) e.getLong("id") else null
        if (e.str("type") in setOf("assistant", "tool", "update", "system", "approval")) clearPageLive(pg)
        val gapped = id != null && prev > 0 && id > prev + 1 && pg.gapAt != id
        if (pg.take(listOf(e), reset = false, deferPublish = deferPublish)) {
            if (deferPublish) pendingPagePublish = pg
            pg.dirty = true
            savePage(pg)
        }
        if (pg.kind == "thread") onThreadViewed(pg)
        if (gapped) { pg.gapAt = id; refreshPage(prev) }
    }

    fun closePage() {
        opening++
        openingTargetId = null
        openingBuffer.clear()
        page?.let { clearPageLive(it); it.poll?.cancel() }
        page = null
        onPageClosed()
    }

    /** Sends the page's draft and files: to a shikigami, a side thread, as the answer to an open question, or typed into a session. */
    fun pageSend() {
        val pg = page ?: return
        val text = pg.draft.trim()
        val files = pg.files
        if (text.isEmpty() && files.isEmpty()) return
        dictation.sent(pg.chatKey, text)
        pg.draft = ""
        pg.files = emptyList()
        val ask = pg.ask
        val shown = if (pg.kind != "session" || ask?.optBoolean("answerable") != true)
            Pending(UUID.randomUUID().toString().take(12), text.ifEmpty { files.joinToString(", ") { it.name } }, if (text.isEmpty()) files else emptyList()).also { pg.sent.add(it) }
        else null
        viewModelScope.launch {
            try {
                files.forEach { it.job?.join() }
                val ready = files.mapNotNull { it.id }
                if (files.any { it.id == null } || (text.isEmpty() && ready.isEmpty())) {
                    shown?.let { pg.sent.remove(it) }
                    if (pg.draft.isEmpty() && text.isNotEmpty()) pg.draft = text
                    pg.files = files.filter { it.id != null } + pg.files
                    pg.note = "Couldn't upload the attachment"
                    return@launch
                }
                val body = JSONObject().put("text", text).put("files", JSONArray(ready))
                if (shown != null && (pg.kind == "worker" || pg.kind == "thread")) body.put("cid", shown.cid)
                when {
                    pg.kind == "worker" -> {
                        api.post("api/workers/${pg.id}/send", body)
                        if (!online) refreshPage()
                    }
                    pg.kind == "thread" && pg.id.isEmpty() -> {
                        pg.row.optJSONObject("quote")?.let { body.put("quote", it.optLong("id")) }
                        val row = api.post("api/threads", body).getJSONObject("thread")
                        pg.id = row.str("id")
                        pg.row = pg.row.merged(row)
                        refreshPage()
                    }
                    pg.kind == "thread" -> {
                        api.post("api/threads/${pg.id}/send", body)
                        if (!online) refreshPage()
                    }
                    ask != null && ask.optBoolean("answerable") -> {
                        api.post("api/sessions/${pg.id}/answer", body.put("tool_id", ask.str("tool_id")))
                        viewModelScope.launch { delay(500); if (page === pg) pg.poke.trySend(Unit) }
                    }
                    else -> {
                        val r = api.post("api/sessions/${pg.id}/send", body)
                        if (r.optBoolean("held")) snack = r.str("note").ifEmpty { "Waiting for confirmation in session." }
                        else if (r.str("via") == "seimei") snack = "Relayed via $brand."
                        viewModelScope.launch { delay(500); if (page === pg) pg.poke.trySend(Unit) }
                    }
                }
                pg.note = null
                // If the stream missed the echo for a worker or thread send, pull its log.
                if (shown != null && pg.kind != "session") {
                    viewModelScope.launch { delay(800); if (page === pg && shown in pg.sent) refreshPage() }
                }
            } catch (e: IOException) {
                shown?.let { pg.sent.remove(it) }
                if (pg.draft.isEmpty()) pg.draft = text
                pg.files = files.filter { it.id != null } + pg.files
                pg.note = errorOf(e)
            }
        }
    }

    /** Presses option n (from 1) of the session's open question. */
    fun pageAnswer(n: Int, onDone: (Boolean) -> Unit) {
        val pg = page ?: return
        val ask = pg.ask ?: return
        viewModelScope.launch {
            try {
                api.post("api/sessions/${pg.id}/answer", JSONObject().put("tool_id", ask.str("tool_id")).put("option", n))
                pg.note = null
                viewModelScope.launch { delay(500); if (page === pg) pg.poke.trySend(Unit) }
                onDone(true)
            } catch (e: IOException) {
                pg.note = errorOf(e)
                onDone(false)
            }
        }
    }

    fun workerStop(id: String, kind: String = "worker", onFail: () -> Unit = {}) {
        viewModelScope.launch {
            try {
                api.post("api/${kind}s/$id/stop")
                if (kind == "session") pokeSession(id)
            } catch (e: IOException) {
                snack = errorOf(e)
                onFail()
            }
        }
    }

    fun workerStop(pg: Page) = workerStop(pg.id, pg.kind)

    // ---------- lists and shared actions ----------

    fun loadThreads() = launchIo {
        val r = api.get("api/threads")
        allThreads = r.optJSONArray("threads").objects()
        lastCwd = r.str("cwd").ifEmpty { lastCwd }
        r.optJSONObject("defaults")?.let { threadsDefaults = it }
        r.optJSONArray("recent_cwds")?.let { a ->
            recentCwds = List(a.length()) { a.optString(it) }.filter { it.isNotEmpty() }
        }
        r.optJSONArray("projects")?.let { a ->
            projectSuggestions = a.objects()
        }
    }

    fun loadWatches() {
        watchesError = null
        launchIo {
            try {
                watches = api.get("api/watches").optJSONArray("watches").objects()
                watchesLoaded = true
            } catch (e: IOException) {
                watchesError = errorOf(e)
            }
        }
    }

    fun loadGallery() = launchIo { gallery = api.get("api/gallery").optJSONArray("items").objects() }

    /** Tells the server which view is on screen: a finished turn notifies everywhere but on the chat. */
    protected fun presence() {
        val view = currentView()
        onPresenceView(view)
        if (!foreground || !online) return
        viewModelScope.launch {
            try { api.post("api/presence", JSONObject().put("view", view)) } catch (_: IOException) {} catch (_: JSONException) {}
        }
    }

    fun edit(text: String) {
        draft = text
        val tid = activeThreadId
        draftSave?.cancel()
        if (text.isEmpty()) { draftSave = null; prefs.setDraftFor(tid, ""); return }
        draftSave = viewModelScope.launch { delay(500); prefs.setDraftFor(tid, draft) }
    }

    protected fun flushDraft() {
        draftSave?.cancel()
        draftSave = null
        prefs.setDraftFor(activeThreadId, draft)
    }

    private fun checkAsr() {
        viewModelScope.launch {
            try {
                val r = api.get("api/asr")
                asrOn = r.optBoolean("enabled")
                asrMode = r.optString("mode", "transcribe")
                asrCheckedAt = System.currentTimeMillis()
            } catch (_: IOException) {
            } catch (_: JSONException) {
                asrOn = false
            }
        }
    }

    private fun checkFlag(path: String, set: (Boolean) -> Unit, stamp: (Long) -> Unit) {
        viewModelScope.launch {
            try {
                set(api.get(path).optBoolean("enabled"))
                stamp(System.currentTimeMillis())
            } catch (_: IOException) {
            } catch (_: JSONException) {
                set(false)
            }
        }
    }

    /** The call bar's speed button: the next speed, for the partner's next words and the calls after. */
    fun nextSpeed() {
        val v = Voice.nextSpeed(voiceSpeed)
        prefs.voiceSpeed = v
        voiceSpeed = v
        onSpeedChanged(v)
    }

    /** What the server needs besides the audio (docs/asr.md). */
    fun asrHint(chat: String, text: String): JSONObject =
        JSONObject().put("client", clientName).put("chat", chat).put("screen", asrScreen()).put("draft", text.takeLast(2000))

    protected fun sendChat(sending: List<Attachment> = emptyList(), reply: ReplyTo? = null, beforeSend: () -> Unit = {}) {
        val text = draft.trim()
        if (text.isEmpty() && sending.isEmpty()) return
        if (!online) { snack = "You're offline. Draft saved."; return }
        dictation.sent("chat", text)
        edit("")
        beforeSend()
        deliver(Pending(UUID.randomUUID().toString().take(12), text, sending, reply))
    }

    fun dropPending(p: Pending) {
        pending.remove(p)
    }

    fun retry(p: Pending) {
        pending.remove(p)
        // Reuse the original cid so server-side idempotency prevents double-posting after a lost response.
        deliver(Pending(p.cid, p.text, p.sending.filter { it !is Attachment.Doc || it.id != null }, p.reply))
    }

    protected fun deliver(p: Pending) {
        val targetThread = activeThreadId
        pending.add(p)
        sent++
        viewModelScope.launch {
            val docs = p.sending.filterIsInstance<Attachment.Doc>()
            try {
                docs.forEach { it.job?.join() }
                if (docs.any { it.id == null }) throw IOException("upload failed")
                val imgs = JSONArray()
                p.sending.filterIsInstance<Attachment.Photo>().forEach { imgs.put(JSONObject().put("data", it.data)) }
                val path = if (targetThread != null) "api/threads/$targetThread/send" else "api/send"
                val body = JSONObject().put("text", p.text).put("cid", p.cid).put("images", imgs)
                    .put("files", JSONArray(docs.map { it.id })).apply { p.reply?.let { put("reply", it.id) } }
                api.post(path, body)
            } catch (_: IOException) {
                if (activeThreadId == targetThread) {
                    if (p in pending) p.failed = true
                } else {
                    val cache = if (targetThread == null) mainCache else threadCaches[targetThread]
                    if (cache != null && p in cache.pending) p.failed = true
                }
            }
        }
    }

    /** Answers a card; a permission card also names its option, and a deny can carry a note for the agent. */
    fun decide(
        aid: String, approve: Boolean, option: String? = null, note: String? = null,
        landed: (Boolean) -> Unit = {}, retryOnFail: Boolean = true, onFail: () -> Unit,
    ) {
        viewModelScope.launch {
            try {
                api.post("api/approvals/$aid", JSONObject().put("decision", if (approve) "approve" else "deny")
                    .apply { option?.let { put("option", it) }; if (!note.isNullOrEmpty()) put("note", note) })
                landed(true)
            } catch (e: IOException) {
                // 409: answered elsewhere or expired; say so and free the card's controls, the event stream settles it.
                if (e is HttpError && e.code == 409) {
                    snack = "Already answered or expired"
                    landed(false)
                    onFail()
                    return@launch
                }
                landed(false)
                onFail()
                if (retryOnFail) tell("Couldn't send your answer") { decide(aid, approve, option, note, landed, true, onFail) }
                else snack = "Couldn't send your answer"
            }
        }
    }

    /** Answers a card with a simple approve/deny choice; a permission card names "once" or "deny". */
    fun decide(a: Item.Approval, approve: Boolean, onFail: () -> Unit) =
        decide(a.aid, approve, if (a.options.isEmpty()) null else if (approve) "once" else "deny", retryOnFail = false, onFail = onFail)

    companion object {
        const val MAX_THREAD_CACHES = 3
        private const val MAX_SEEN_KEYS = 200
        val OPEN = JSONObject()
    }
}
