package com.hisamiowo.seimei

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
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
import org.json.JSONObject

// The Memory tab (api/memory): notes.md and style.md as they are, each change seimei kept, its diff, and Restore.

private val FILES = listOf("notes.md" to "Notes", "style.md" to "Writing style")
private val NONE = mapOf(
    "notes.md" to ("No notes yet" to "What seimei writes down to remember"),
    "style.md" to ("No writing style yet" to "How you write, for seimei to write like you"),
)

@Composable
fun MemoryTab(vm: Seimei) {
    val x = LocalExtra.current
    val cs = MaterialTheme.colorScheme
    val now = vm.memory ?: return
    var open by remember { mutableStateOf<Pair<JSONObject, Boolean>?>(null) }
    val list = rememberLazyListState()
    LaunchedEffect(list) { snapshotFlow { list.canScrollBackward }.collect { vm.lifted = it } }
    val file = now.optJSONArray("files").objects().firstOrNull { it.str("file") == vm.memoryFile }
    val text = file?.takeUnless { it.isNull("text") }?.optString("text")
    val days = vm.memoryLog.withIndex().groupBy { dayOf(it.value.optDouble("t")) }
    LazyColumn(Modifier.fillMaxSize(), state = list, contentPadding = PaddingValues(start = 12.dp, end = 12.dp, bottom = 24.dp)) {
        item("files") { FileSwitch(vm) }
        if (text != null) item("text") {
            Column {
                Text(text.ifEmpty { " " }, Modifier.fillMaxWidth().padding(top = 12.dp).clip(RoundedCornerShape(18.dp)).background(cs.surfaceContainerHigh)
                    .padding(horizontal = 16.dp, vertical = 14.dp), fontFamily = FontFamily.Monospace, fontSize = 13.sp, lineHeight = 20.sp)
                val t = file?.optDouble("t") ?: Double.NaN
                if (!t.isNaN()) Text("Last change: ${dayLabel(t)}, ${clock(t)}", Modifier.padding(start = 8.dp, top = 6.dp), fontSize = 13.sp, color = x.text3)
            }
        }
        for ((day, changes) in days) {
            item("d$day") { GroupTitle(dayLabel(changes.first().value.optDouble("t")), x.text3) }
            itemsIndexed(changes, key = { _, c -> c.value.optLong("id") }) { i, c -> ChangeRow(c.value, i, changes.size) { open = c.value to (c.index == 0) } }
        }
        if (text == null && vm.memoryLog.isEmpty()) item("none") {
            val (head, line) = NONE.getValue(vm.memoryFile)
            Column(Modifier.fillMaxWidth().padding(start = 32.dp, end = 32.dp, top = 64.dp), horizontalAlignment = Alignment.CenterHorizontally) {
                Text(head, fontWeight = FontWeight.Medium, fontSize = 16.sp)
                Text(line, Modifier.padding(top = 6.dp), fontSize = 14.sp, color = x.text3, textAlign = TextAlign.Center)
            }
        }
    }
    open?.let { (c, newest) -> ChangeSheet(vm, c, newest) { open = null } }
}

/** Notes | Writing style, like the web's segmented control. */
@Composable
private fun FileSwitch(vm: Seimei) {
    val cs = MaterialTheme.colorScheme
    val shape = RoundedCornerShape(20.dp)
    Row(Modifier.fillMaxWidth().padding(top = 4.dp).height(40.dp).clip(shape).border(1.dp, cs.outline, shape)) {
        for ((i, f) in FILES.withIndex()) {
            val (name, label) = f
            val on = name == vm.memoryFile
            if (i > 0) Box(Modifier.width(1.dp).fillMaxHeight().background(cs.outline))
            Box(Modifier.weight(1f).fillMaxHeight().background(if (on) cs.primaryContainer else Color.Transparent)
                .selectable(on, role = Role.Tab) { if (!on) vm.loadMemory(name) }, contentAlignment = Alignment.Center) {
                Text(label, fontSize = 14.sp, color = if (on) cs.onPrimaryContainer else cs.onSurface)
            }
        }
    }
}

@Composable
private fun ChangeRow(c: JSONObject, i: Int, n: Int, onClick: () -> Unit) {
    val cs = MaterialTheme.colorScheme
    val tk = LocalTokens.current
    Column(Modifier.fillMaxWidth().padding(bottom = 2.dp).heightIn(min = 56.dp).clip(segment(i, n)).background(cs.surfaceContainer)
        .clickable(onClick = onClick).padding(horizontal = 16.dp, vertical = 10.dp), verticalArrangement = Arrangement.spacedBy(2.dp)) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Text(c.str("message"), Modifier.weight(1f), fontSize = 16.sp, lineHeight = 24.sp, fontWeight = FontWeight.Medium, maxLines = 1,
                overflow = TextOverflow.Ellipsis)
            Text(clock(c.optDouble("t")), Modifier.padding(start = 8.dp), fontSize = 12.sp, color = tk.text3)
        }
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            if (c.optInt("added") > 0) Text("+${c.optInt("added")}", fontSize = 13.sp, color = tk.ok, style = TNUM)
            if (c.optInt("removed") > 0) Text("-${c.optInt("removed")}", fontSize = 13.sp, color = tk.error, style = TNUM)
        }
    }
}

/** A change: what it did to the file, and Restore for any but the newest. */
@Composable
private fun ChangeSheet(vm: Seimei, c: JSONObject, newest: Boolean, done: () -> Unit) {
    val tk = LocalTokens.current
    val file = vm.memoryFile
    var loaded by remember(c) { mutableStateOf(false) }
    var diff by remember(c) { mutableStateOf<String?>(null) }
    LaunchedEffect(c) {
        diff = vm.memoryDiff(file, c.optLong("id"))
        loaded = true
    }
    var confirm by remember { mutableStateOf(false) }
    Sheet(done, c.str("message")) {
        val t = c.optDouble("t")
        Text("$file, ${dayLabel(t)}, ${clock(t)}", fontSize = 14.sp, color = tk.text3)
        val d = diff
        when {
            !loaded -> Text("Loading…", fontSize = 14.sp, color = tk.text3)
            d == null -> Text("Couldn't load the change", fontSize = 14.sp, color = tk.error)
            else -> Diff(d)
        }
        if (!newest) Button({ confirm = true }, Modifier.fillMaxWidth()) { Text("Restore this version") }
    }
    if (confirm) AlertDialog(
        onDismissRequest = { confirm = false },
        title = { Text("Restore this version?") },
        text = { Text("$file goes back to how it was after this change. What it says now stays in the history.") },
        confirmButton = {
            TextButton({
                confirm = false
                vm.restoreMemory(file, c.optLong("id"))
                done()
            }) { Text("Restore") }
        },
        dismissButton = { TextButton({ confirm = false }) { Text("Cancel") } },
    )
}

/** Unified diff hunks: added lines on green, removed on red, a rule between hunks; "\ No newline" is the diff's, not the file's. */
@Composable
private fun Diff(diff: String) {
    val tk = LocalTokens.current
    val lines = diff.lines().dropLastWhile { it.isEmpty() }
    Column(Modifier.fillMaxWidth().clip(RoundedCornerShape(12.dp)).background(tk.containerHigh).padding(vertical = 8.dp)) {
        if (lines.isEmpty()) Text("No change to this file", Modifier.padding(horizontal = 12.dp), fontSize = 13.sp, color = tk.text3)
        for ((i, line) in lines.withIndex()) {
            when {
                line.startsWith("@@") -> if (i > 0) HorizontalDivider(Modifier.padding(horizontal = 12.dp, vertical = 6.dp), color = tk.outline)
                line.startsWith("\\") -> {}
                else -> {
                    val (sign, bg) = when (line.firstOrNull()) {
                        '+' -> "+" to tk.ok.copy(alpha = 0.14f)
                        '-' -> "-" to tk.error.copy(alpha = 0.14f)
                        else -> " " to Color.Transparent
                    }
                    Text("$sign ${line.drop(1)}", Modifier.fillMaxWidth().background(bg).padding(horizontal = 12.dp), fontFamily = FontFamily.Monospace,
                        fontSize = 13.sp, lineHeight = 20.sp, color = tk.text)
                }
            }
        }
    }
}
