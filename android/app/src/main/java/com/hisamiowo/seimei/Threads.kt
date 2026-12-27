package com.hisamiowo.seimei

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.selection.selectable
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.RadioButton
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TextField
import androidx.compose.material3.TextFieldDefaults
import androidx.compose.ui.semantics.Role
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshotFlow
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.repeatOnLifecycle
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import org.json.JSONObject

// Side threads: their list and archive, and the sheets of a thread's page (details, its model, send to seimei, make it a shikigami).
// The page itself is the agent page's (Agents.kt, kind "thread").

@Composable
fun ThreadsTab(vm: Seimei) {
    // Relative times move on while the screen is visible.
    val lifecycle = LocalLifecycleOwner.current.lifecycle
    val now by produceState(System.currentTimeMillis(), lifecycle) {
        lifecycle.repeatOnLifecycle(Lifecycle.State.STARTED) {
            while (true) {
                value = System.currentTimeMillis()
                delay(30_000)
            }
        }
    }
    if (vm.threadArchOpen) return ThreadArchive(vm, now)
    val (open, work, idle) = remember(vm.threads) {
        val list = vm.threads.map(::fromThread)
        Triple(list, list.filter { it.state == "work" }, list.filter { it.state != "work" })
    }
    if (open.isEmpty() && vm.threadsArchived == 0) {
        Column(Modifier.fillMaxSize().padding(32.dp), verticalArrangement = Arrangement.Center, horizontalAlignment = Alignment.CenterHorizontally) {
            Text("No side threads yet", fontWeight = FontWeight.Medium, style = MaterialTheme.typography.titleMedium)
            Text("Start one with the compose button, or hold a message.", Modifier.padding(top = 6.dp), style = MaterialTheme.typography.bodyMedium,
                color = LocalExtra.current.text3, textAlign = TextAlign.Center)
        }
        return
    }
    val list = rememberLazyListState()
    LaunchedEffect(list) { snapshotFlow { list.canScrollBackward }.collect { vm.lifted = it } }
    LazyColumn(Modifier.fillMaxSize(), state = list, contentPadding = PaddingValues(start = 12.dp, end = 12.dp, bottom = 24.dp)) {
        for ((title, color, rows) in listOf(Triple("Working", 0, work), Triple("Idle", 1, idle))) {
            if (rows.isEmpty()) continue
            item("h-$title") { GroupTitle(title, if (color == 0) MAUVE else LocalExtraText3) }
            itemsIndexed(rows, key = { _, it -> "t-${it.id}" }) { i, a ->
                val shape = segment(i, rows.size)
                if (a.state == "idle") SwipeToArchive(a, vm, shape) { AgentRow(a, now, shape = shape, gap = false) { vm.open(a) } }
                else AgentRow(a, now, shape = shape) { vm.open(a) }
            }
        }
        if (vm.threadsArchived > 0) item("archived") {
            ArchivedRow(vm.threadsArchived, "${vm.threadsArchived} thread${if (vm.threadsArchived == 1) "" else "s"}") {
                vm.threadArchOpen = true
                vm.loadThreads()
            }
        }
    }
}

@Composable
private fun ThreadArchive(vm: Seimei, now: Long) {
    val close = {
        vm.threadArchOpen = false
        vm.threadArchQuery = ""
    }
    val gesture = predictiveBack(onBack = close)
    val all = remember(vm.allThreads) { (vm.allThreads ?: emptyList()).filter { it.optBoolean("archived") }.map(::fromThread) }
    val q = vm.threadArchQuery.trim().lowercase()
    val hits = remember(all, q) { if (q.isEmpty()) all else all.filter { a -> a.find.any { it.lowercase().contains(q) } } }
    LazyColumn(Modifier.fillMaxSize().then(gesture), contentPadding = PaddingValues(start = 12.dp, end = 12.dp, bottom = 24.dp)) {
        item("ahead") {
            Row(Modifier.fillMaxWidth().padding(top = 4.dp), verticalAlignment = Alignment.CenterVertically) {
                IconButton(close, Modifier.size(48.dp)) { Icon(Icons.back, "Back to side threads", Modifier.size(22.dp)) }
                Text("Archived", Modifier.weight(1f), fontSize = 18.sp, fontWeight = FontWeight.Medium)
                Text(if (q.isEmpty()) "${all.size}" else "${hits.size} of ${all.size}",
                    style = MaterialTheme.typography.bodySmall.copy(fontFeatureSettings = "tnum"), color = LocalExtra.current.text3,
                    modifier = Modifier.padding(end = 8.dp))
            }
        }
        item("search") {
            TextField(vm.threadArchQuery, { vm.threadArchQuery = it }, Modifier.fillMaxWidth().padding(top = 4.dp, bottom = 8.dp), singleLine = true,
                placeholder = { Text("Search") },
                leadingIcon = { Icon(Icons.search, null, Modifier.size(20.dp)) },
                trailingIcon = { if (vm.threadArchQuery.isNotEmpty()) IconButton({ vm.threadArchQuery = "" }) { Icon(Icons.close, "Clear search", Modifier.size(18.dp)) } },
                shape = RoundedCornerShape(24.dp), colors = fieldColors())
        }
        if (hits.isEmpty()) item("none") {
            Text(if (q.isEmpty()) "Nothing archived. Quiet ones move here after a day." else "No matches",
                Modifier.fillMaxWidth().padding(32.dp), color = LocalExtra.current.text3, style = MaterialTheme.typography.bodyMedium, textAlign = TextAlign.Center)
        }
        itemsIndexed(hits, key = { _, it -> "ta-${it.id}" }) { i, a ->
            val shape = segment(i, hits.size)
            SwipeToArchive(a, vm, shape) { AgentRow(a, now, q, shape = shape, gap = false) { vm.open(a) } }
        }
    }
}

@Composable
fun fieldColors() = MaterialTheme.colorScheme.let { cs ->
    TextFieldDefaults.colors(
        focusedContainerColor = cs.surfaceContainerHigh, unfocusedContainerColor = cs.surfaceContainerHigh,
        disabledContainerColor = cs.surfaceContainerHigh,
        focusedIndicatorColor = Color.Transparent, unfocusedIndicatorColor = Color.Transparent, disabledIndicatorColor = Color.Transparent,
    )
}

/** Cancel and the filled action at the end of a sheet. */
@Composable
private fun SheetButtons(ok: String, enabled: Boolean, cancel: () -> Unit, run: () -> Unit) {
    Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.End) {
        TextButton(cancel) { Text("Cancel") }
        Spacer(Modifier.width(8.dp))
        Button(run, enabled = enabled) { Text(ok) }
    }
}

@Composable
private fun Label(text: String) = Text(text, fontSize = 13.sp, color = LocalExtra.current.text3)

/** Send to seimei: the thread writes a short summary, the user edits it, and it goes into the chat as their message. */
@Composable
fun SendSheet(vm: Seimei, pg: Page, done: () -> Unit) {
    var text by remember { mutableStateOf("") }
    var ready by remember { mutableStateOf(false) }
    var busy by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }
    val scope = rememberCoroutineScope()
    LaunchedEffect(pg.id) {
        vm.threadSummary(pg.id).onSuccess { text = it }.onFailure { error = "Couldn't generate summary (${it.message}). Enter one below." }
        ready = true
    }
    Sheet(done, "Send to ${vm.brand}") {
        TextField(text, { text = it }, Modifier.fillMaxWidth().heightIn(min = 140.dp), enabled = ready,
            placeholder = { Text(if (ready) "What ${vm.brand} should know" else "Writing a summary…") },
            textStyle = MaterialTheme.typography.bodyLarge, shape = RoundedCornerShape(16.dp), colors = fieldColors(),
            keyboardOptions = KeyboardOptions(capitalization = KeyboardCapitalization.Sentences))
        error?.let { Text(it, fontSize = 13.sp, color = MaterialTheme.colorScheme.error) }
        SheetButtons("Send", ready && !busy && text.isNotBlank(), done) {
            busy = true
            scope.launch {
                error = vm.threadPost(pg.id, text.trim())
                busy = false
                if (error == null) done()
            }
        }
    }
}

/** Details: model/effort/permissions (tunable), folder, context, compact, rename, shikigami, archive, delete. */
@Composable
fun ThreadDetails(vm: Seimei, pg: Page) {
    var view by remember { mutableStateOf("details") }
    var confirmDelete by remember { mutableStateOf(false) }
    var compacting by remember { mutableStateOf(false) }
    val scope = rememberCoroutineScope()
    val r = pg.row
    val close = { pg.details = false }
    if (confirmDelete) {
        AlertDialog(
            onDismissRequest = { confirmDelete = false },
            title = { Text("Delete ${r.str("name")}?") },
            text = { Text("Removes this side thread and its log permanently.") },
            confirmButton = {
                Button({
                    confirmDelete = false
                    scope.launch {
                        val err = vm.threadDelete(pg.id)
                        if (err != null) vm.snack = err else close()
                    }
                }, colors = ButtonDefaults.buttonColors(containerColor = MaterialTheme.colorScheme.error)) {
                    Text("Delete")
                }
            },
            dismissButton = { TextButton({ confirmDelete = false }) { Text("Cancel") } },
        )
    }
    when (view) {
        "change" -> ThreadChangeSheet(vm, pg) { view = "details" }
        "rename" -> RenameThreadSheet(vm, pg) { view = "details" }
        "shikigami" -> ShikigamiSheet(vm, pg, back = { view = "details" }, done = close)
        else -> Sheet(close, r.str("name")) {
            Text("Side thread", fontSize = 13.sp, color = LocalExtra.current.text3)
            val tunable = r.str("shikigami").isEmpty()
            val models = vm.modelsFor(r, thread = true)
            val efforts = vm.effortsFor(r, thread = true)
            val mode = r.str("mode").ifEmpty { "default" }
            if (tunable) {
                val count = 1 + (if (models.isNotEmpty()) 1 else 0) + (if (efforts.isNotEmpty()) 1 else 0)
                var idx = 0
                Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
                    if (models.isNotEmpty()) TuneFact("Model", r.str("model"), segment(idx++, count)) { view = "change" }
                    if (efforts.isNotEmpty()) TuneFact("Effort", r.str("effort").ifEmpty { "default" }, segment(idx++, count)) { view = "change" }
                    TuneFact("Permissions", MODE_LABEL[mode] ?: mode, segment(idx, count)) { view = "change" }
                }
            }
            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                val cwd = r.str("cwd")
                if (cwd.isNotEmpty()) Fact("Folder", home(cwd), mono = true)
                if (!tunable || models.isEmpty()) Fact("Model", r.str("model"))
                if (!tunable) {
                    if (r.str("effort").isNotEmpty()) Fact("Effort", r.str("effort"))
                    Fact("Permissions", MODE_LABEL[mode] ?: mode)
                }
                Fact("Context", r.context()?.let { "$it% used" } ?: "")
                Fact("Started", atTime(r.optDouble("created")).let { if (it.startsWith("at ")) "today $it" else it }.cap())
            }
            if (tunable) {
                val busy = r.str("state") in setOf("running", "starting")
                FilledTonalButton({
                    compacting = true
                    scope.launch {
                        val err = vm.threadCompact(pg.id)
                        compacting = false
                        if (err != null) vm.snack = err else close()
                    }
                }, Modifier.fillMaxWidth().heightIn(min = 48.dp), enabled = !busy && !compacting) {
                    Text(if (compacting) "Compacting…" else "Compact context")
                }
                FilledTonalButton({ view = "rename" }, Modifier.fillMaxWidth().heightIn(min = 48.dp)) {
                    Text("Rename")
                }
                FilledTonalButton({ view = "shikigami" }, Modifier.fillMaxWidth().heightIn(min = 48.dp)) {
                    Icon(Icons.agents, null, Modifier.size(18.dp))
                    Spacer(Modifier.width(8.dp))
                    Text("Make this a shikigami")
                }
            }
            val a = fromThread(r)
            FilledTonalButton({
                close()
                vm.setArchived(a, !a.archived)
            }, Modifier.fillMaxWidth().heightIn(min = 48.dp)) {
                Icon(Icons.shelf, null, Modifier.size(18.dp))
                Spacer(Modifier.width(8.dp))
                Text(if (a.archived) "Unarchive" else "Archive")
            }
            TextButton({ confirmDelete = true }, Modifier.fillMaxWidth().heightIn(min = 48.dp),
                colors = ButtonDefaults.textButtonColors(contentColor = MaterialTheme.colorScheme.error)) {
                Text("Delete thread")
            }
        }
    }
}

@Composable
private fun RenameThreadSheet(vm: Seimei, pg: Page, back: () -> Unit) {
    var name by remember { mutableStateOf(pg.row.str("name")) }
    var busy by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }
    val scope = rememberCoroutineScope()
    Sheet(back, "Rename side thread") {
        TextField(name, { name = it }, Modifier.fillMaxWidth(), singleLine = true,
            shape = RoundedCornerShape(16.dp), colors = fieldColors())
        error?.let { Text(it, fontSize = 13.sp, color = MaterialTheme.colorScheme.error) }
        SheetButtons("Save", !busy && name.isNotBlank(), back) {
            val trimmed = name.trim()
            if (trimmed == pg.row.str("name")) return@SheetButtons back()
            busy = true
            scope.launch {
                error = vm.threadRename(pg.id, trimmed)
                busy = false
                if (error == null) back()
            }
        }
    }
}

@Composable
private fun ThreadChangeSheet(vm: Seimei, pg: Page, back: () -> Unit) {
    val cs = MaterialTheme.colorScheme
    val models = vm.modelsFor(pg.row, thread = true)
    val efforts = vm.effortsFor(pg.row, thread = true)
    val curModel = pg.row.str("model")
    val curEffort = pg.row.str("effort")
    val curMode = pg.row.str("mode").ifEmpty { "default" }
    var model by remember { mutableStateOf(curModel.ifEmpty { models.firstOrNull() ?: "opus" }) }
    var effort by remember { mutableStateOf(curEffort.ifEmpty { efforts.firstOrNull() ?: "high" }) }
    var mode by remember { mutableStateOf(curMode) }
    var busy by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }
    val scope = rememberCoroutineScope()
    val shown = buildList {
        addAll(listOf("plan", "default", "acceptEdits", "bypassPermissions"))
        if (curMode !in this) add(3, curMode)
    }
    Sheet(back, "Change ${pg.row.str("name")}") {
        if (efforts.isNotEmpty()) {
            Label("Effort")
            Pills(efforts, effort) { effort = it }
        }
        if (models.isNotEmpty()) {
            Label("Model")
            Pills(models, model) { model = it }
        }
        Text("From its next message. A new model rebuilds the cache once.", fontSize = 13.sp, lineHeight = 18.sp, color = LocalExtra.current.text3)
        Label("Permissions")
        Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
            shown.forEachIndexed { i, m ->
                val picked = m == mode
                val note = MODE_NOTE[m].orEmpty()
                Row(
                    Modifier.fillMaxWidth().heightIn(min = 48.dp).clip(segment(i, shown.size))
                        .background(if (picked) cs.primaryContainer else cs.surfaceContainerHigh)
                        .selectable(selected = picked, role = Role.RadioButton) { mode = m }
                        .padding(horizontal = 14.dp, vertical = 10.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    RadioButton(selected = picked, onClick = null)
                    Spacer(Modifier.width(12.dp))
                    Column(Modifier.weight(1f)) {
                        Text(MODE_LABEL[m] ?: m, style = MaterialTheme.typography.bodyLarge,
                            color = if (picked) cs.onPrimaryContainer else cs.onSurface)
                        if (note.isNotEmpty()) Text(note, style = MaterialTheme.typography.bodySmall,
                            color = if (picked) cs.onPrimaryContainer.copy(alpha = .8f) else LocalExtra.current.text3)
                    }
                }
            }
        }
        error?.let { Text(it, fontSize = 13.sp, color = cs.error) }
        SheetButtons("Apply", !busy, back) {
            busy = true
            scope.launch {
                val newModel = if (models.isNotEmpty() && model != curModel) model else null
                val newEffort = if (efforts.isNotEmpty() && effort != curEffort) effort else null
                var err: String? = null
                if (newModel != null || newEffort != null) {
                    err = vm.threadTune(pg.id, model = newModel, effort = newEffort)
                }
                if (err == null && mode != curMode) {
                    err = vm.threadMode(pg.id, mode)
                }
                busy = false
                error = err
                if (err == null) back()
            }
        }
    }
}

/** Make this a shikigami: a summon with the thread's text as context; the thread is read-only after. */
@Composable
private fun ShikigamiSheet(vm: Seimei, pg: Page, back: () -> Unit, done: () -> Unit) {
    LaunchedEffect(Unit) { if (vm.lastCwd.isEmpty()) vm.loadThreads() }
    val models = vm.modelsFor(pg.row)
    val efforts = vm.effortsFor(pg.row)
    var name by remember { mutableStateOf(pg.row.str("name")) }
    var folder by remember { mutableStateOf<String?>(null) }
    var model by remember { mutableStateOf(pg.row.str("model").ifEmpty { models.firstOrNull() ?: "opus" }) }
    var effort by remember { mutableStateOf("high") }
    var task by remember { mutableStateOf("") }
    var busy by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }
    val scope = rememberCoroutineScope()
    val cwd = folder ?: home(vm.lastCwd).ifEmpty { "~" }
    Sheet(back, "Make this a shikigami") {
        @Composable
        fun ColumnScope.field(label: String, value: String, set: (String) -> Unit, mono: Boolean = false, hint: String = "", lines: Int = 1) {
            Label(label)
            TextField(value, set, Modifier.fillMaxWidth(), singleLine = lines == 1, minLines = lines,
                placeholder = if (hint.isEmpty()) null else ({ Text(hint) }),
                textStyle = if (mono) MaterialTheme.typography.bodyMedium.copy(fontFamily = FontFamily.Monospace) else MaterialTheme.typography.bodyLarge,
                shape = RoundedCornerShape(16.dp), colors = fieldColors())
        }
        field("Name", name, { name = it })
        field("Folder", cwd, { folder = it }, mono = true)
        if (models.isNotEmpty()) {
            Label("Model")
            Pills(models, model) { model = it }
        }
        if (efforts.isNotEmpty()) {
            Label("Effort")
            Pills(efforts, effort) { effort = it }
        }
        field("Task", task, { task = it }, hint = "What it should do", lines = 3)
        error?.let { Text(it, fontSize = 13.sp, color = MaterialTheme.colorScheme.error) }
        SheetButtons("Summon", !busy && task.isNotBlank(), back) {
            busy = true
            val body = JSONObject().put("name", name.trim()).put("cwd", cwd.trim()).put("model", model).put("task", task.trim())
            if (efforts.isNotEmpty()) body.put("effort", effort)
            scope.launch {
                error = vm.threadShikigami(pg.id, body)
                busy = false
                if (error == null) done()
            }
        }
    }
}

/** A tonal pill under a message: "Ask on the side", "Reply in chat". */
@Composable
fun TonalPill(text: String, onClick: () -> Unit) {
    val t = LocalTokens.current
    Text(text, Modifier.padding(top = 11.dp).heightIn(min = 48.dp).clip(androidx.compose.foundation.shape.CircleShape).background(t.tonal)
        .clickable(onClick = onClick).padding(horizontal = 16.dp, vertical = 14.dp),
        fontSize = 14.sp, lineHeight = 20.sp, fontWeight = FontWeight.Medium, color = t.onTonal)
}
