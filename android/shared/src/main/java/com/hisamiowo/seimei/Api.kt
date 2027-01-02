package com.hisamiowo.seimei

import android.net.NetworkCapabilities
import java.io.File
import java.io.IOException
import java.io.InputStream
import java.io.OutputStream
import java.net.URLEncoder
import java.util.concurrent.TimeUnit
import kotlin.coroutines.resume
import kotlin.coroutines.resumeWithException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.suspendCancellableCoroutine
import kotlinx.coroutines.withContext
import okhttp3.Cache
import okhttp3.MediaType.Companion.toMediaType
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.RequestBody
import okhttp3.RequestBody.Companion.toRequestBody
import okio.BufferedSink
import okio.buffer
import okio.sink
import okio.source
import org.json.JSONArray
import org.json.JSONObject

/** The transports a network runs on, for logs and stats, like "bluetooth" for a watch through its phone's proxy or "wifi". */
fun transport(c: NetworkCapabilities?): String {
    if (c == null) return "none"
    val names = listOf(NetworkCapabilities.TRANSPORT_BLUETOOTH to "bluetooth", NetworkCapabilities.TRANSPORT_WIFI to "wifi",
        NetworkCapabilities.TRANSPORT_CELLULAR to "cellular", NetworkCapabilities.TRANSPORT_ETHERNET to "ethernet", NetworkCapabilities.TRANSPORT_VPN to "vpn")
    return names.filter { c.hasTransport(it.first) }.joinToString("+") { it.second }.ifEmpty { "other" }
}

class HttpError(val code: Int, val body: String) : IOException("HTTP $code: ${body.take(200)}")

/** The server's HTTP API. After login every call carries the bearer token. */
class Api(server: String, mediaCacheDir: File? = null) {
    val base = server.trimEnd('/') + "/"

    @Volatile
    var token: String? = null

    /** The password sign-in's browser session (name=value), held until the phone is paired.
     * When the lock screen's Log in opened it, it is held until the app locks again. */
    @Volatile
    private var cookie: String? = null

    // The server pings the stream every 15 s, so 40 s of silence means the link is dead.
    // API and SSE stay uncached; immutable /api/files/* shares the pool with a dedicated disk cache.
    private val client = OkHttpClient.Builder()
        .connectTimeout(10, TimeUnit.SECONDS)
        .readTimeout(40, TimeUnit.SECONDS)
        .build()

    private val mediaCache: Cache? = mediaCacheDir?.let {
        runCatching { Cache(File(it, "seimei-media"), MEDIA_CACHE_BYTES) }.getOrNull()
    }

    private val mediaClient: OkHttpClient? = mediaCache?.let {
        client.newBuilder().cache(it).build()
    }

    private fun request(path: String) = Request.Builder().url(base + path).apply {
        token?.let { header("Authorization", "Bearer $it") }
        // A page session goes with the page's Origin, as the browser sends it
        cookie?.let { header("Cookie", it).header("Origin", base.trimEnd('/')) }
    }

    private suspend fun callJson(build: () -> Request): JSONObject {
        val req = withContext(Dispatchers.IO) { build() }
        return await(req) { JSONObject(it.string()) }
    }

    suspend fun get(path: String): JSONObject = callJson { request(path).build() }

    suspend fun getArray(path: String): JSONArray = await(request(path).build()) { JSONArray(it.string()) }

    suspend fun bytes(path: String): ByteArray {
        val c = if (path.startsWith("api/files/")) (mediaClient ?: client) else client
        return await(request(path).build(), c) { it.bytes() }
    }

    suspend fun text(path: String): String = await(request(path.trimStart('/')).build()) { it.string() }

    suspend fun post(path: String, body: JSONObject = JSONObject()): JSONObject =
        callJson { request(path).post(body.toString().toRequestBody(JSON)).build() }

    suspend fun put(path: String, body: JSONObject = JSONObject()): JSONObject =
        callJson { request(path).put(body.toString().toRequestBody(JSON)).build() }

    suspend fun patch(path: String, body: JSONObject = JSONObject()): JSONObject =
        callJson { request(path).patch(body.toString().toRequestBody(JSON)).build() }

    suspend fun delete(path: String): JSONObject =
        callJson { request(path).delete().build() }

    /**
     * A call as the web page makes it (the password sign-in): with the server's own Origin, keeping the session cookie it sets.
     * The server checks the Origin against its configured one, so [base] must be that address.
     */
    suspend fun postAsPage(path: String, body: JSONObject = JSONObject()): JSONObject = withContext(Dispatchers.IO) {
        val req = request(path).header("Origin", base.trimEnd('/')).post(body.toString().toRequestBody(JSON)).build()
        client.newCall(req).execute().use { r ->
            val text = r.body.string()
            if (!r.isSuccessful) throw HttpError(r.code, text.take(2000))
            r.headers("Set-Cookie").firstOrNull()?.let { cookie = it.substringBefore(';') }
            JSONObject(text)
        }
    }

    val pageSession get() = cookie != null

    /** Ends the password sign-in's session; the phone logs in with its own key from now on. */
    suspend fun endPageSession() {
        if (cookie == null) return
        try {
            postAsPage("api/auth/logout")
        } catch (e: IOException) {
            // It expires on its own; nothing on the phone holds it any more.
        } finally {
            cookie = null
        }
    }

    /** Runs a call that stops at once when its coroutine is cancelled, reading the body with [read] on OkHttp's IO thread. */
    private suspend fun <T> await(req: Request, http: OkHttpClient = client, read: (okhttp3.ResponseBody) -> T): T =
        suspendCancellableCoroutine { cont ->
            val call = http.newCall(req)
            cont.invokeOnCancellation { call.cancel() }
            call.enqueue(object : okhttp3.Callback {
                override fun onFailure(call: okhttp3.Call, e: IOException) {
                    if (cont.isActive) cont.resumeWithException(e)
                }
                override fun onResponse(call: okhttp3.Call, response: okhttp3.Response) = response.use { r ->
                    try {
                        if (!r.isSuccessful) throw HttpError(r.code, r.body.string().take(2000))
                        val value = read(r.body)
                        if (cont.isActive) cont.resume(value)
                    } catch (e: Exception) {
                        if (cont.isActive) cont.resumeWithException(e)
                    }
                }
            })
        }

    /** A 16 kHz mono WAV to transcribe, with the context hint (docs/asr.md): {text, raw, fixed, ...}. */
    suspend fun asr(wav: ByteArray, hint: JSONObject): JSONObject {
        val req = withContext(Dispatchers.IO) {
            // A header is ASCII: anything else in the draft goes as a JSON escape.
            val h = buildString { for (c in hint.toString()) if (c.code < 0x80) append(c) else append("\\u%04x".format(c.code)) }
            request("api/asr").header("X-Seimei-Asr", h).post(wav.toRequestBody(WAV)).build()
        }
        return await(req) { JSONObject(it.string()) }
    }

    /** Streams a file up to the server; [open] is read once, never held in memory whole. */
    suspend fun upload(name: String, open: () -> InputStream): JSONObject {
        val body = object : RequestBody() {
            override fun contentType() = OCTET
            override fun writeTo(sink: BufferedSink) {
                // Anything but an IOException thrown here would crash OkHttp's thread, not fail the call.
                val input = try {
                    open()
                } catch (e: IOException) {
                    throw e
                } catch (e: Exception) {
                    throw IOException("cannot read the file", e)
                }
                input.use { sink.writeAll(it.source()) }
            }
        }
        val req = request("api/upload?name=" + URLEncoder.encode(name, "UTF-8")).post(body).build()
        return await(req) { JSONObject(it.string()) }
    }

    /** Streams a server file into [out], telling [progress] the bytes so far. */
    suspend fun download(path: String, out: OutputStream, progress: (Long) -> Unit = {}) = await(request(path).build()) { body ->
        val src = body.source()
        val buf = okio.Buffer()
        var done = 0L
        out.sink().buffer().use { sink ->
            while (true) {
                val n = src.read(buf, 1L shl 16)
                if (n < 0) break
                sink.write(buf, n)
                done += n
                progress(done)
            }
        }
    }

    @Volatile
    private var current: okhttp3.Call? = null

    /**
     * Closes the event stream's connection now.
     * Cancelling the coroutine alone waits for the blocked read, until the server next writes; meanwhile the server thinks the app is on screen.
     */
    fun closeStream() {
        current?.cancel()
    }

    /** The device's network changed: a connection over the old one can hang until its timeout, so the next calls open new ones. */
    fun dropConnections() {
        client.connectionPool.evictAll()
        current?.cancel()
    }

    /** Reads the event stream until it drops; each data line is one JSON event. */
    suspend fun stream(after: Long, onOpen: () -> Unit, onEvent: (JSONObject) -> Unit) = withContext(Dispatchers.IO) {
        val req = request("api/stream?after=$after").header("Accept", "text/event-stream").build()
        val call = client.newCall(req)
        current = call
        val ctx = currentCoroutineContext()
        ctx[kotlinx.coroutines.Job]?.invokeOnCompletion { call.cancel() }
        call.execute().use { r ->
            if (!r.isSuccessful) throw HttpError(r.code, "stream")
            onOpen()
            val src = r.body.source()
            while (true) {
                ctx.ensureActive()
                val line = src.readUtf8Line() ?: break
                if (line.startsWith("data:")) onEvent(JSONObject(line.substring(5).trim()))
            }
        }
    }

    /** Opens a WebSocket with this login: the voice call's socket. Pings find a dead link; no read timeout between messages, as the partner may be quiet. */
    fun socket(path: String, listener: okhttp3.WebSocketListener): okhttp3.WebSocket =
        client.newBuilder().readTimeout(0, TimeUnit.SECONDS).pingInterval(45, TimeUnit.SECONDS).build()
            .newWebSocket(request(path).build(), listener)

    /** Empties the on-disk media cache (call on IO when logging out or unpairing). */
    fun clearMediaCache() {
        runCatching { mediaCache?.evictAll() }
    }

    /** Releases OkHttp pools, threads, and disk cache when this Api instance is replaced or cleared. */
    fun close() {
        current?.cancel()
        client.dispatcher.executorService.shutdown()
        client.connectionPool.evictAll()
        runCatching { mediaCache?.close() }
    }

    companion object {
        const val MEDIA_CACHE_BYTES = 48L shl 20
        val JSON = "application/json".toMediaType()
        val OCTET = "application/octet-stream".toMediaType()
        val WAV = "audio/wav".toMediaType()
    }
}
