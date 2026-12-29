package com.hisamiowo.seimei

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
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
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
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
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.repeatOnLifecycle
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import org.json.JSONObject

// Project threads: Pinned / Threads / Archived list, settings sheet, and create/edit sheet.

@Composable
fun ThreadsTab(vm: Seimei) {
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
    val (open, pinned, regular) = remember(vm.threads) {
        val list = sortedOpenThreads(vm.threads).map(::fromThread)
        Triple(list, list.filter { it.pinned }, list.filter { !it.pinned })
    }
    if (open.isEmpty() && vm.threadsArchived == 0) {
        Column(Modifier.fillMaxSize().padding(32.dp), verticalArrangement = Arrangement.Center, horizontalAlignment = Alignment.CenterHorizontally) {
            Text("No project threads yet", fontWeight = FontWeight.Medium, style = MaterialTheme.typography.titleMedium)
            Text(
                "Create a persistent thread for each project or domain.",
                Modifier.padding(top = 6.dp, bottom = 16.dp),
                style = MaterialTheme.typography.bodyMedium,
                color = LocalExtra.current.text3,
                textAlign = TextAlign.Center,
            )
            Button({ vm.showCreateThread = true }) { Text("New project thread") }
        }
        return
    }
    val list = rememberLazyListState()
    LaunchedEffect(list) { snapshotFlow { list.canScrollBackward }.collect { vm.lifted = it } }
    LazyColumn(Modifier.fillMaxSize(), state = list, contentPadding = PaddingValues(start = 12.dp, end = 12.dp, bottom = 24.dp)) {
        for ((title, isPinned, rows) in listOf(Triple("Pinned", true, pinned), Triple("Threads", false, regular))) {
            if (rows.isEmpty()) continue
            item("h-$title") { GroupTitle(title, if (isPinned) MAUVE else LocalExtraText3) }
            itemsIndexed(rows, key = { _, it -> "t-${it.id}" }) { i, a ->
                val shape = segment(i, rows.size)
                SwipeToArchive(a, vm, shape) {
                    AgentRow(a, now, shape = shape, gap = false) { vm.selectThread(a.id) }
                }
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
                IconButton(close, Modifier.size(48.dp)) { Icon(Icons.back, "Back to threads", Modifier.size(22.dp)) }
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
            Text(if (q.isEmpty()) "Nothing archived yet." else "No matches",
                Modifier.fillMaxWidth().padding(32.dp), color = LocalExtra.current.text3, style = MaterialTheme.typography.bodyMedium, textAlign = TextAlign.Center)
        }
        itemsIndexed(hits, key = { _, it -> "ta-${it.id}" }) { i, a ->
            val shape = segment(i, hits.size)
            SwipeToArchive(a, vm, shape) { AgentRow(a, now, q, shape = shape, gap = false) { vm.selectThread(a.id) } }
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

private fun deriveProjectKey(cwd: String, name: String): String {
    val trimmed = cwd.trim().trimEnd('/')
    if (trimmed.isNotEmpty() && trimmed != "~") {
        val last = trimmed.substringAfterLast('/')
        if (last.isNotEmpty() && last != "~") return last
    }
    return name.trim()
}

/** Settings and lifecycle sheet for a persistent project thread. */
@Composable
fun ThreadSettingsSheet(vm: Seimei, threadId: String, close: () -> Unit) {
    var editing by remember { mutableStateOf(false) }
    var confirmDelete by remember { mutableStateOf(false) }
    var busyAction by remember { mutableStateOf(false) }
    val scope = rememberCoroutineScope()
    val row = vm.threads.firstOrNull { it.str("id") == threadId } ?: vm.allThreads?.firstOrNull { it.str("id") == threadId }
    LaunchedEffect(threadId) { vm.loadThreadMetrics(threadId) }

    if (row == null) {
        Sheet(close, "Thread settings") {
            Text("Thread not found.", color = LocalExtra.current.text3)
        }
        return
    }
    if (editing) {
        ThreadFormSheet(vm, editing = row) { editing = false }
        return
    }
    if (confirmDelete) {
        AlertDialog(
            onDismissRequest = { confirmDelete = false },
            title = { Text("Delete ${row.str("name")}?") },
            text = { Text("Removes this project thread and its log permanently. Running shikigami, swarms, and watches move back to Main.") },
            confirmButton = {
                Button({
                    confirmDelete = false
                    scope.launch {
                        val err = vm.threadDelete(threadId)
                        if (err != null) vm.snack = err else close()
                    }
                }, colors = ButtonDefaults.buttonColors(containerColor = MaterialTheme.colorScheme.error)) {
                    Text("Delete")
                }
            },
            dismissButton = { TextButton({ confirmDelete = false }) { Text("Cancel") } },
        )
    }

    val tk = LocalTokens.current
    val cs = MaterialTheme.colorScheme
    val proj = row.str("project")
    val isLead = row.str("spawned_by") == "main"
    val subtitle = listOfNotNull(
        proj.takeIf { it.isNotEmpty() }?.let { "Project: $it" },
        if (isLead) "Project lead" else null,
    ).joinToString(" - ").ifEmpty { "Project thread" }
    val card = row.str("card")
    val goal = row.str("goal")
    val mode = row.str("mode").ifEmpty { "default" }
    val pinned = row.optBoolean("pinned")
    val archived = row.optBoolean("archived")
    val isBusy = row.optBoolean("busy") || row.str("state") in setOf("running", "starting")

    Sheet(close, row.str("name")) {
        Text(subtitle, fontSize = 13.sp, color = LocalExtra.current.text3)

        if (card.isNotEmpty()) {
            Row(
                Modifier.fillMaxWidth().clip(RoundedCornerShape(14.dp)).background(tk.warnContainer).padding(12.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Icon(Icons.lock, null, Modifier.size(16.dp), tint = tk.onWarnContainer)
                Text("Needs you: $card", style = MaterialTheme.typography.bodyMedium, color = tk.onWarnContainer)
            }
        }
        if (goal.isNotEmpty()) {
            Column(Modifier.fillMaxWidth().clip(RoundedCornerShape(14.dp)).background(cs.surfaceContainerHigh).padding(12.dp)) {
                Label("Goal")
                Text(goal, style = MaterialTheme.typography.bodyMedium)
            }
        }

        Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
            val mText = row.str("model").ifEmpty { "Default" }.let { m ->
                val ef = row.str("effort")
                if (ef.isNotEmpty()) "$m ($ef)" else m
            }
            TuneFact("Model", mText, segment(0, 3)) { editing = true }
            TuneFact("Permissions", MODE_LABEL[mode] ?: mode, segment(1, 3)) { editing = true }
            TuneFact("Folder & Settings", home(row.str("cwd")).ifEmpty { "Default" }, segment(2, 3)) { editing = true }
        }

        Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
            if (row.str("harness").isNotEmpty()) Fact("Harness", row.str("harness"), mono = true)
            val budget = row.optInt("worker_budget")
            if (budget > 0) Fact("Worker budget", "$budget max")
            Fact("Context", row.context()?.let { "$it% used" } ?: "")
            val created = row.optDouble("created", 0.0)
            if (created > 0) Fact("Created", atTime(created).let { if (it.startsWith("at ")) "today $it" else it }.cap())
            vm.threadMetrics?.let { m ->
                val usd = m.optDouble("usd", 0.0)
                if (usd > 0) Fact("Cost", "$" + "%.2f".format(usd))
            }
        }

        FilledTonalButton({ vm.toggleThreadPinned(threadId, !pinned) }, Modifier.fillMaxWidth().heightIn(min = 48.dp)) {
            Icon(Icons.pin, null, Modifier.size(18.dp))
            Spacer(Modifier.width(8.dp))
            Text(if (pinned) "Unpin thread" else "Pin thread")
        }
        FilledTonalButton({
            busyAction = true
            scope.launch {
                val err = vm.rolloverThread(threadId)
                busyAction = false
                if (err != null) vm.snack = err else close()
            }
        }, Modifier.fillMaxWidth().heightIn(min = 48.dp), enabled = !isBusy && !busyAction) {
            Icon(Icons.restarted, null, Modifier.size(18.dp))
            Spacer(Modifier.width(8.dp))
            Text("Start fresh session (/new)")
        }
        FilledTonalButton({
            busyAction = true
            scope.launch {
                val err = vm.threadCompact(threadId)
                busyAction = false
                if (err != null) vm.snack = err else close()
            }
        }, Modifier.fillMaxWidth().heightIn(min = 48.dp), enabled = !isBusy && !busyAction) {
            Text("Compact context")
        }
        val a = fromThread(row)
        FilledTonalButton({
            close()
            vm.setArchived(a, !archived)
        }, Modifier.fillMaxWidth().heightIn(min = 48.dp)) {
            Icon(Icons.shelf, null, Modifier.size(18.dp))
            Spacer(Modifier.width(8.dp))
            Text(if (archived) "Unarchive" else "Archive")
        }
        TextButton(
            { confirmDelete = true },
            Modifier.fillMaxWidth().heightIn(min = 48.dp),
            colors = ButtonDefaults.textButtonColors(contentColor = cs.error),
        ) {
            Text("Delete thread")
        }
    }
}

/** Create or edit sheet for a persistent per-project thread. */
@Composable
fun ThreadFormSheet(vm: Seimei, editing: JSONObject?, close: () -> Unit) {
    LaunchedEffect(Unit) { if (vm.threadsDefaults == null) vm.loadThreads() }
    val cs = MaterialTheme.colorScheme
    val isEdit = editing != null
    val def = vm.threadsDefaults

    var name by remember { mutableStateOf(editing?.str("name").orEmpty()) }
    var cwd by remember { mutableStateOf(home(editing?.str("cwd") ?: def?.str("cwd")?.ifEmpty { null } ?: vm.lastCwd)) }
    var project by remember { mutableStateOf(editing?.str("project").orEmpty()) }
    var projectTouched by remember { mutableStateOf(isEdit) }
    var harness by remember { mutableStateOf(editing?.str("harness") ?: def?.str("harness")?.ifEmpty { null } ?: vm.threadHarness.ifEmpty { vm.defaultHarness }) }
    val probe = remember(harness) { JSONObject().put("harness", harness) }
    val models = vm.modelsFor(probe, thread = true)
    val efforts = vm.effortsFor(probe, thread = true)
    var model by remember { mutableStateOf(editing?.str("model") ?: def?.str("model")?.ifEmpty { null } ?: models.firstOrNull().orEmpty()) }
    var effort by remember { mutableStateOf(editing?.str("effort") ?: def?.str("effort")?.ifEmpty { null } ?: if (efforts.isEmpty()) "" else "high") }
    var mode by remember { mutableStateOf((editing?.str("mode") ?: def?.str("mode")).orEmpty().ifEmpty { "default" }) }
    var instructions by remember { mutableStateOf(editing?.str("instructions").orEmpty()) }
    var busy by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }
    val scope = rememberCoroutineScope()

    LaunchedEffect(def) {
        if (editing == null && def != null) {
            if (cwd.isEmpty() && def.str("cwd").isNotEmpty()) cwd = home(def.str("cwd"))
            if (harness.isEmpty() && def.str("harness").isNotEmpty()) harness = def.str("harness")
            if (model.isEmpty() && def.str("model").isNotEmpty()) model = def.str("model")
            if (effort.isEmpty() && def.str("effort").isNotEmpty()) effort = def.str("effort")
            if (mode == "default" && def.str("mode").isNotEmpty()) mode = def.str("mode")
        }
    }

    val syncProject = { nextCwd: String, nextName: String ->
        if (!projectTouched) project = deriveProjectKey(nextCwd, nextName)
    }

    val harnessKeys = remember(vm.harnesses) { vm.harnesses.keys.sorted() }
    val shownModes = buildList {
        addAll(listOf("plan", "default", "acceptEdits", "bypassPermissions"))
        if (mode !in this) add(3, mode)
    }

    Sheet(close, if (editing != null) "Edit ${editing.str("name")}" else "New project thread") {
        @Composable
        fun ColumnScope.field(
            label: String,
            value: String,
            set: (String) -> Unit,
            mono: Boolean = false,
            hint: String = "",
            lines: Int = 1,
        ) {
            Label(label)
            TextField(
                value, set, Modifier.fillMaxWidth(),
                singleLine = lines == 1, minLines = lines,
                placeholder = if (hint.isEmpty()) null else ({ Text(hint) }),
                textStyle = if (mono) MaterialTheme.typography.bodyMedium.copy(fontFamily = FontFamily.Monospace) else MaterialTheme.typography.bodyLarge,
                shape = RoundedCornerShape(16.dp), colors = fieldColors(),
            )
        }

        field("Name", name, { name = it; syncProject(cwd, it) }, hint = "e.g. webapp, infra")
        field("Folder (optional)", cwd, { cwd = it; syncProject(it, name) }, mono = true, hint = "~/project")
        if (vm.recentCwds.isNotEmpty()) {
            Row(Modifier.fillMaxWidth().sideScroll(rememberScrollState()), horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                for (path in vm.recentCwds.take(6)) {
                    val shown = home(path)
                    Box(
                        Modifier.clip(CircleShape).background(cs.surfaceContainerHigh)
                            .clickable { cwd = shown; syncProject(shown, name) }
                            .padding(horizontal = 10.dp, vertical = 6.dp),
                    ) {
                        Text(shown, fontSize = 12.sp, fontFamily = FontFamily.Monospace, color = LocalExtra.current.text2, maxLines = 1, overflow = TextOverflow.Ellipsis)
                    }
                }
            }
        }
        field("Board project", project, { project = it; projectTouched = true }, hint = "Auto-derived from folder or name")

        if (harnessKeys.size > 1) {
            Label("Harness")
            Pills(harnessKeys, harness) { picked ->
                harness = picked
                val nextProbe = JSONObject().put("harness", picked)
                val ms = vm.modelsFor(nextProbe, thread = true)
                val es = vm.effortsFor(nextProbe, thread = true)
                if (ms.isNotEmpty() && model !in ms) model = ms.first()
                effort = if (es.isEmpty()) "" else if (effort in es) effort else es.firstOrNull { it == "high" } ?: es.first()
            }
        }
        if (models.isNotEmpty()) {
            Label("Model")
            Pills(models, model.ifEmpty { models.first() }) { model = it }
        }
        if (efforts.isNotEmpty()) {
            Label("Effort")
            Pills(efforts, effort) { effort = it }
        }
        Label("Permissions")
        Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
            shownModes.forEachIndexed { i, m ->
                val picked = m == mode
                val note = MODE_NOTE[m].orEmpty()
                Row(
                    Modifier.fillMaxWidth().heightIn(min = 48.dp).clip(segment(i, shownModes.size))
                        .background(if (picked) cs.primaryContainer else cs.surfaceContainerHigh)
                        .selectable(selected = picked, role = Role.RadioButton) { mode = m }
                        .padding(horizontal = 14.dp, vertical = 8.dp),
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
        field("Instructions (optional)", instructions, { instructions = it }, hint = "Extra project context or conventions", lines = 3)
        error?.let { Text(it, fontSize = 13.sp, color = cs.error) }

        val okLabel = if (busy) (if (isEdit) "Saving…" else "Creating…") else (if (isEdit) "Save" else "Create")
        SheetButtons(okLabel, !busy && name.isNotBlank(), close) {
            busy = true
            error = null
            val cleanInstr = instructions.trim()
            val body = JSONObject()
                .put("name", name.trim())
                .put("cwd", cwd.trim())
                .put("project", project.trim())
                .put("mode", mode.ifEmpty { "default" })
                .put("instructions", if (cleanInstr.isEmpty()) JSONObject.NULL else cleanInstr)
            if (harness.isNotEmpty()) body.put("harness", harness)
            if (model.isNotEmpty()) body.put("model", model)
            if (effort.isNotEmpty()) body.put("effort", effort)
            scope.launch {
                if (editing != null) {
                    error = vm.updateProjectThread(editing.str("id"), body)
                    busy = false
                    if (error == null) close()
                } else {
                    val res = vm.createProjectThread(body)
                    busy = false
                    res.onSuccess { close() }.onFailure { error = it.message ?: "Couldn't create thread." }
                }
            }
        }
    }
}

/** A tonal pill under a message, e.g. "Reply in chat". */
@Composable
fun TonalPill(text: String, onClick: () -> Unit) {
    val t = LocalTokens.current
    Text(text, Modifier.padding(top = 11.dp).heightIn(min = 48.dp).clip(CircleShape).background(t.tonal)
        .clickable(onClick = onClick).padding(horizontal = 16.dp, vertical = 14.dp),
        fontSize = 14.sp, lineHeight = 20.sp, fontWeight = FontWeight.Medium, color = t.onTonal)
}
