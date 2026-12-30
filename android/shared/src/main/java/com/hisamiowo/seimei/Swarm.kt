package com.hisamiowo.seimei

import org.json.JSONObject

/** One shikigami in a swarm: its worker id and the name it answers to on the board. */
data class SwarmMember(
    val workerId: String, val name: String, val role: String,
    /** The member's live state, rolled up from its worker row; "gone" when the worker is no more. */
    val state: String = "", val summary: String = "",
)

/** One message on a swarm's board. */
data class SwarmPost(val id: Long, val from: String, val text: String, val mentions: List<String>, val ts: Double)

/** A swarm as the server's row sees it: its state plus the live roll-up of its members. */
data class Swarm(
    val id: String, val title: String, val goal: String, val status: String,
    val members: List<SwarmMember>, val board: List<SwarmPost>,
    val hopCount: Int, val maxHops: Int,
    val costUsd: Double, val tokens: Long,
    val ownerThread: String = "", val ownerThreadName: String = "",
) {
    /** Members still working: starting, running or asking. */
    val busy get() = members.count { it.state in ACTIVE }
    val asking get() = members.any { it.state == "asking" }
    /** Settled, stopped, or closed with no active or asking members left. */
    val isFinished get() = status !in setOf("running", "paused") && busy == 0 && !asking
}

fun JSONObject.swarmMember() = SwarmMember(
    str("worker_id"), str("name"), str("role"),
    str("state"), str("summary"),
)

fun JSONObject.swarmPost() = SwarmPost(
    optLong("id"), str("from"), str("text"),
    optJSONArray("mentions")?.let { a -> List(a.length()) { a.optString(it) } } ?: emptyList(),
    optDouble("ts", 0.0).let { if (it.isNaN()) 0.0 else it },
)

/** A swarm row from the list snapshot or the get call (crates/core/src/swarm.rs row()). */
fun JSONObject.swarm() = Swarm(
    str("id"), str("title"), str("goal"), str("status"),
    optJSONArray("members").objects().map { it.swarmMember() },
    optJSONArray("board").objects().map { it.swarmPost() },
    optInt("hop_count"), optInt("max_hops"),
    optDouble("cost_usd", 0.0).let { if (it.isNaN()) 0.0 else it },
    optLong("tokens", 0L),
    str("owner_thread"), str("owner_thread_name"),
)

/** A worker row's swarm id, when it sits in one. */
fun JSONObject.swarmId() = str("swarm_id").ifEmpty { null }

/** What a swarm event says happened, as a short line (swarm.rs events.add). */
fun swarmEventText(event: String, from: String): String = when (event) {
    "created" -> "started"
    "post" -> if (from.isNotEmpty()) "$from posted" else "new post"
    "paused" -> "paused"
    "stopped" -> "stopped"
    "done" -> "settled"
    "closed" -> "closed"
    else -> event
}
