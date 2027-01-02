package com.hisamiowo.seimei

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.isImeVisible
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TextField
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

// Swarms: named groups of shikigami that share one goal and one message board (crates/core/src/swarm.rs).
// The list rides the stream's "swarms" snapshot; the page reads its row from the same list, so it stays live.

/** The swarm states and the words the cards use for them. */
fun swarmStatusText(s: Swarm): String = when (s.status) {
    "running" -> if (s.busy > 0) "Working" else "Running"
    "paused" -> "Paused"
    "done" -> "Settled"
    "stopped" -> "Stopped"
    else -> s.status.cap()
}

/** The colour a swarm's status wears: working in primary, asking in warn, settled quiet. */
@Composable
fun swarmStatusColor(s: Swarm): Color {
    val t = LocalTokens.current
    val cs = MaterialTheme.colorScheme
    return when {
        s.asking -> t.warn
        s.status == "running" && s.busy > 0 -> cs.primary
        s.status == "paused" -> t.warn
        else -> LocalExtra.current.text3
    }
}

/** One member's state as a short pill word. */
fun memberStateText(m: SwarmMember): String = when (m.state) {
    "starting" -> "starting"
    "running" -> "working"
    "asking" -> "asks"
    "gone" -> "gone"
    else -> m.state.ifEmpty { "idle" }
}

@Composable
fun memberStateColor(m: SwarmMember): Color {
    val t = LocalTokens.current
    val cs = MaterialTheme.colorScheme
    return when (m.state) {
        "asking" -> t.warn
        in ACTIVE -> cs.primary
        "gone" -> cs.error
        else -> LocalExtra.current.text3
    }
}

// ---------- the card in the agents list ----------

@Composable
fun SwarmCard(s: Swarm, onClick: () -> Unit) {
    val t = LocalTokens.current
    val cs = MaterialTheme.colorScheme
    val x = LocalExtra.current
    Column(
        Modifier.fillMaxWidth().clip(RoundedCornerShape(20.dp)).background(cs.surfaceContainer)
            .clickable(onClick = onClick).padding(start = 14.dp, end = 16.dp, top = 12.dp, bottom = 12.dp),
        verticalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Box(Modifier.size(40.dp).clip(RoundedCornerShape(12.dp)).background(cs.primaryContainer),
                contentAlignment = Alignment.Center) {
                Icon(Icons.agents, null, Modifier.size(20.dp), tint = cs.onPrimaryContainer)
            }
            Spacer(Modifier.width(12.dp))
            Column(Modifier.weight(1f)) {
                Text(s.title, style = MaterialTheme.typography.bodyLarge, fontWeight = FontWeight.SemiBold,
                    maxLines = 1, overflow = TextOverflow.Ellipsis)
                val sub = swarmStatusText(s) +
                    " · ${s.members.size} ${if (s.members.size == 1) "member" else "members"}" +
                    if (s.ownerThreadName.isNotEmpty()) " · ${s.ownerThreadName}" else ""
                Text(sub, style = MaterialTheme.typography.labelMedium, color = swarmStatusColor(s), maxLines = 1, overflow = TextOverflow.Ellipsis)
            }
            // Hops spent of the budget, then the cost when the server has priced it.
            Column(horizontalAlignment = Alignment.End) {
                Text("${s.hopCount}/${s.maxHops}", style = MaterialTheme.typography.labelMedium.copy(fontFeatureSettings = "tnum"),
                    color = x.text3)
                if (s.costUsd > 0) Text("$${"%.2f".format(s.costUsd)}",
                    style = MaterialTheme.typography.labelSmall.copy(fontFeatureSettings = "tnum"), color = x.text3)
            }
        }
        if (s.goal.isNotEmpty()) {
            Text(s.goal, style = MaterialTheme.typography.bodyMedium, color = x.text2,
                maxLines = 2, overflow = TextOverflow.Ellipsis)
        }
        // One pill per member: its roster name and what it is doing now.
        if (s.members.isNotEmpty()) {
            Row(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                for (m in s.members.take(4)) {
                    Text("${m.name} ${memberStateText(m)}",
                        Modifier.clip(RoundedCornerShape(8.dp)).background(cs.surfaceContainerHigh)
                            .padding(horizontal = 8.dp, vertical = 3.dp),
                        style = MaterialTheme.typography.labelSmall, color = memberStateColor(m), maxLines = 1)
                }
                if (s.members.size > 4) {
                    Text("+${s.members.size - 4}", style = MaterialTheme.typography.labelSmall, color = x.text3,
                        modifier = Modifier.padding(horizontal = 4.dp, vertical = 3.dp))
                }
            }
        }
    }
}

// ---------- the swarm page ----------

@Composable
fun SwarmPage(vm: Seimei, id: String) {
    val row = vm.swarms.firstOrNull { it.str("id") == id }
    val gesture = predictiveBack { vm.closeSwarm() }
    val cs = MaterialTheme.colorScheme
    Surface(Modifier.fillMaxSize().then(gesture), color = cs.surface) {
        if (row == null) {
            // Closed while open: the snapshot no longer lists it.
            Column(Modifier.fillMaxSize().statusBarsPadding().navigationBarsPadding()) {
                Row(Modifier.fillMaxWidth().heightIn(min = 64.dp).padding(start = 4.dp, end = 8.dp),
                    verticalAlignment = Alignment.CenterVertically) {
                    IconButton(vm::closeSwarm, Modifier.size(48.dp)) { Icon(Icons.back, "Back", Modifier.size(22.dp)) }
                    Text("Swarm closed", style = MaterialTheme.typography.titleLarge)
                }
            }
            return@Surface
        }
        val s = remember(row) { row.swarm() }
        var confirmClose by remember(id) { mutableStateOf(false) }
        val list = rememberLazyListState()
        // The IME brings its own inset; the navigation bar padding applies only when it is not showing.
        @OptIn(ExperimentalLayoutApi::class)
        val imeVisible = WindowInsets.isImeVisible
        Column(Modifier.fillMaxSize().statusBarsPadding().imePadding().then(if (!imeVisible) Modifier.navigationBarsPadding() else Modifier)) {
            Row(Modifier.fillMaxWidth().heightIn(min = 64.dp).padding(start = 4.dp, end = 8.dp),
                verticalAlignment = Alignment.CenterVertically) {
                IconButton(vm::closeSwarm, Modifier.size(48.dp)) { Icon(Icons.back, "Back", Modifier.size(22.dp)) }
                Column(Modifier.weight(1f)) {
                    Text(s.title, style = MaterialTheme.typography.titleLarge, maxLines = 1, overflow = TextOverflow.Ellipsis)
                    Text(swarmStatusText(s) + " · hops ${s.hopCount}/${s.maxHops}" +
                        (if (s.costUsd > 0) " · $" + "%.2f".format(s.costUsd) else "") +
                        (if (s.tokens > 0) " · ${s.tokens} tokens" else ""),
                        style = MaterialTheme.typography.labelMedium, color = swarmStatusColor(s), maxLines = 1)
                }
            }
            LazyColumn(Modifier.weight(1f).fillMaxWidth(), state = list,
                contentPadding = PaddingValues(start = 12.dp, end = 12.dp, bottom = 12.dp),
                verticalArrangement = Arrangement.spacedBy(8.dp)) {
                if (s.goal.isNotEmpty()) item("goal", contentType = "goal") {
                    Text(s.goal, style = MaterialTheme.typography.bodyMedium, color = LocalExtra.current.text2,
                        modifier = Modifier.fillMaxWidth().clip(RoundedCornerShape(16.dp))
                            .background(cs.surfaceContainer).padding(14.dp))
                }
                item("roster", contentType = "roster") {
                    Column(Modifier.fillMaxWidth().clip(RoundedCornerShape(16.dp)).background(cs.surfaceContainer).padding(14.dp),
                        verticalArrangement = Arrangement.spacedBy(8.dp)) {
                        Text("Roster", style = MaterialTheme.typography.labelLarge, color = LocalExtra.current.text3)
                        for (m in s.members) {
                            Row(Modifier.fillMaxWidth().heightIn(min = 48.dp).clip(RoundedCornerShape(10.dp))
                                .clickable { vm.openWorker(m.workerId) }.padding(vertical = 4.dp),
                                verticalAlignment = Alignment.CenterVertically) {
                                Box(Modifier.size(8.dp).clip(CircleShape).background(memberStateColor(m)))
                                Spacer(Modifier.width(10.dp))
                                Column(Modifier.weight(1f)) {
                                    Text(m.name + if (m.role.isNotEmpty()) " · ${m.role}" else "",
                                        style = MaterialTheme.typography.bodyMedium, fontWeight = FontWeight.Medium, maxLines = 1)
                                    if (m.summary.isNotEmpty()) Text(m.summary, style = MaterialTheme.typography.labelSmall,
                                        color = LocalExtra.current.text3, maxLines = 1, overflow = TextOverflow.Ellipsis)
                                }
                                Text(memberStateText(m), style = MaterialTheme.typography.labelSmall, color = memberStateColor(m))
                                Spacer(Modifier.width(4.dp))
                                Icon(Icons.chev, null, Modifier.size(16.dp), tint = LocalExtra.current.text3)
                            }
                        }
                    }
                }
                item("board-head", contentType = "head") {
                    Text("Board", style = MaterialTheme.typography.labelLarge, color = LocalExtra.current.text3,
                        modifier = Modifier.padding(top = 4.dp, start = 4.dp))
                }
                if (s.board.isEmpty()) item("board-empty", contentType = "empty") {
                    Text("No posts yet. Say hello below.", style = MaterialTheme.typography.bodyMedium,
                        color = LocalExtra.current.text3, modifier = Modifier.padding(16.dp))
                }
                items(s.board, key = { "p${it.id}" }, contentType = { "post" }) { p ->
                    val mine = p.from == "coordinator"
                    Column(Modifier.fillMaxWidth().clip(RoundedCornerShape(16.dp))
                        .background(if (mine) cs.primaryContainer else cs.surfaceContainer).padding(12.dp),
                        verticalArrangement = Arrangement.spacedBy(4.dp)) {
                        Row(verticalAlignment = Alignment.CenterVertically) {
                            Text(p.from, style = MaterialTheme.typography.labelMedium, fontWeight = FontWeight.SemiBold,
                                color = if (mine) cs.onPrimaryContainer else MaterialTheme.colorScheme.onSurface,
                                modifier = Modifier.weight(1f))
                            if (p.mentions.isNotEmpty()) Text("-> " + p.mentions.joinToString(", "),
                                style = MaterialTheme.typography.labelSmall, color = LocalExtra.current.text3)
                            Spacer(Modifier.width(8.dp))
                            Text(whenText(p.ts), style = MaterialTheme.typography.labelSmall, color = LocalExtra.current.text3)
                        }
                        Md(p.text, 14, if (mine) cs.onPrimaryContainer else MaterialTheme.colorScheme.onSurface)
                    }
                }
            }
            // The composer: isolated so typing does not recompose SwarmPage or re-parse the board.
            if (s.status == "running" || s.status == "done") {
                SwarmComposer(vm, s.id)
            }
            // Pause / Resume / Stop / Close, by what the status allows.
            Row(Modifier.fillMaxWidth().padding(start = 12.dp, end = 12.dp, bottom = 10.dp),
                horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                if (s.status == "running") {
                    OutlinedButton({ vm.swarmPause(s.id) }, Modifier.weight(1f)) { Text("Pause") }
                }
                if (s.status == "paused") {
                    OutlinedButton({ vm.swarmResume(s.id) }, Modifier.weight(1f)) { Text("Resume") }
                }
                if (s.status == "running" || s.status == "paused") {
                    OutlinedButton({ vm.swarmStop(s.id) }, Modifier.weight(1f)) { Text("Stop") }
                }
                OutlinedButton({ confirmClose = true }, Modifier.weight(1f)) { Text("Close") }
            }
        }
        if (confirmClose) {
            androidx.compose.material3.AlertDialog(
                onDismissRequest = { confirmClose = false },
                title = { Text("Close ${s.title}?") },
                text = { Text("The swarm leaves the list. Its members keep their worker records." ) },
                confirmButton = {
                    TextButton({
                        confirmClose = false
                        vm.swarmClose(s.id, false)
                    }) { Text("Close") }
                },
                dismissButton = { TextButton({ confirmClose = false }) { Text("Cancel") } },
            )
        }
    }
}

// ---------- the swarm composer (isolated from SwarmPage) ----------

@Composable
private fun SwarmComposer(vm: Seimei, swarmId: String) {
    val cs = MaterialTheme.colorScheme
    var draft by remember(swarmId) { mutableStateOf("") }
    var busy by remember(swarmId) { mutableStateOf(false) }
    Row(Modifier.fillMaxWidth().padding(start = 12.dp, end = 12.dp, top = 4.dp, bottom = 8.dp),
        verticalAlignment = Alignment.CenterVertically) {
        TextField(draft, { draft = it }, Modifier.weight(1f), singleLine = true,
            placeholder = { Text("Message the swarm") },
            shape = RoundedCornerShape(24.dp), colors = fieldColors(),
            keyboardOptions = KeyboardOptions(imeAction = ImeAction.Send),
            keyboardActions = KeyboardActions(onSend = {
                if (draft.trim().isNotEmpty() && !busy) {
                    busy = true
                    vm.swarmPost(swarmId, draft.trim()) { busy = false; draft = "" }
                }
            }))
        Spacer(Modifier.width(8.dp))
        val canPost = draft.isNotBlank() && !busy
        IconButton({
            busy = true
            vm.swarmPost(swarmId, draft.trim()) { busy = false; draft = "" }
        }, Modifier.size(48.dp).clip(CircleShape).background(if (canPost) cs.primary else cs.primary.copy(alpha = .38f))
            .semantics { contentDescription = "Post" }, enabled = canPost) {
            if (busy) Loader(20.dp, contained = false, color = cs.onPrimary)
            else Icon(Icons.send, null, Modifier.size(20.dp), tint = cs.onPrimary)
        }
    }
}

// ---------- the chat card for a swarm event, and the badge on a member's card ----------

/** A swarm lifecycle or board event in the chat: one line that opens the swarm's page. */
@Composable
fun SwarmEventCard(e: Item.Swarm, vm: Seimei) {
    val cs = MaterialTheme.colorScheme
    val x = LocalExtra.current
    Row(
        Modifier.fillMaxWidth().heightIn(min = 48.dp).clip(RoundedCornerShape(12.dp)).background(cs.surfaceContainer)
            .clickable { vm.openSwarm(e.swarm) }.padding(start = 16.dp, end = 8.dp, top = 8.dp, bottom = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Icon(Icons.agents, null, Modifier.size(18.dp), tint = cs.primary)
        Spacer(Modifier.width(10.dp))
        Column(Modifier.weight(1f)) {
            Text("Swarm ${e.title.ifEmpty { e.swarm }} ${swarmEventText(e.event, e.from)}", fontSize = 14.sp, lineHeight = 20.sp,
                color = cs.onSurface, fontWeight = FontWeight.Medium, maxLines = 1, overflow = TextOverflow.Ellipsis)
            if (e.event == "post" && e.text.isNotEmpty()) {
                Text(e.text, fontSize = 12.sp, lineHeight = 16.sp, color = x.text3,
                    maxLines = 1, overflow = TextOverflow.Ellipsis)
            }
        }
        if (e.hop > 0) Text("hop ${e.hop}", style = MaterialTheme.typography.labelSmall, color = x.text3,
            modifier = Modifier.padding(end = 4.dp))
        Icon(Icons.chev, null, Modifier.size(20.dp), tint = x.text3)
    }
}

/** The `[swarm: title]` badge a member's question or approval card wears when it sits in a swarm. */
@Composable
fun SwarmBadge(swarmTitle: String, onClick: () -> Unit) {
    if (swarmTitle.isEmpty()) return
    val cs = MaterialTheme.colorScheme
    // The pill stays small; its touch area reaches the 48dp target.
    Box(Modifier.heightIn(min = 48.dp).clickable(onClick = onClick), contentAlignment = Alignment.Center) {
        Text("[swarm: $swarmTitle]",
            Modifier.clip(RoundedCornerShape(8.dp)).background(cs.secondaryContainer)
                .padding(horizontal = 6.dp, vertical = 2.dp),
            style = MaterialTheme.typography.labelSmall, color = cs.onSecondaryContainer, maxLines = 1)
    }
}
