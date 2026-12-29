import SeimeiKit
import SwiftUI
import UIKit

/// Persistent per-project threads list (Pinned / Threads / Archived) matching web/threads.js.
struct ThreadsView: View {
    @Bindable var model: Model
    @Environment(\.tokens) private var t
    @State private var archiveQuery = ""
    @State private var pendingDelete: ThreadInfo?

    private var showArchive: Bool { model.showArchivedThreads }

    private var activeThreads: [ThreadInfo] {
        model.threads
            .filter { !$0.archived }
            .sorted { a, b in
                if a.pinned != b.pinned { return a.pinned }
                let ta = a.updated > 0 ? a.updated : a.created
                let tb = b.updated > 0 ? b.updated : b.created
                return ta > tb
            }
    }

    private var pinnedThreads: [ThreadInfo] {
        activeThreads.filter(\.pinned)
    }

    private var regularThreads: [ThreadInfo] {
        activeThreads.filter { !$0.pinned }
    }

    var body: some View {
        Group {
            if showArchive {
                archiveList
            } else {
                mainList
            }
        }
        .alert(
            "Delete \(pendingDelete?.name ?? "thread")?",
            isPresented: Binding(get: { pendingDelete != nil }, set: { if !$0 { pendingDelete = nil } })
        ) {
            Button("Cancel", role: .cancel) { pendingDelete = nil }
            Button("Delete", role: .destructive) {
                if let th = pendingDelete {
                    pendingDelete = nil
                    Task {
                        if let err = await model.threadDelete(id: th.id) {
                            model.showToast(err)
                        }
                    }
                }
            }
        } message: {
            Text("Removes this project thread and its log permanently. Running shikigami, swarms, and watches move back to Main.")
        }
    }

    private var mainList: some View {
        ScrollView {
            LazyVStack(alignment: .leading, spacing: 2) {
                if activeThreads.isEmpty && model.threadsArchived == 0 {
                    emptyState
                } else {
                    if !pinnedThreads.isEmpty {
                        groupHeader("Pinned", color: t.primary)
                        ForEach(Array(pinnedThreads.enumerated()), id: \.element.id) { idx, th in
                            rowWithMenu(th, shape: segmentShape(index: idx, count: pinnedThreads.count))
                        }
                    }

                    if !regularThreads.isEmpty {
                        groupHeader("Threads", color: t.text3)
                        ForEach(Array(regularThreads.enumerated()), id: \.element.id) { idx, th in
                            rowWithMenu(th, shape: segmentShape(index: idx, count: regularThreads.count))
                        }
                    }

                    if model.threadsArchived > 0 {
                        ArchivedSectionRow(
                            subtitle: "\(model.threadsArchived) thread\(model.threadsArchived == 1 ? "" : "s")"
                        ) {
                            withAnimation(Motion.snappy) { model.showArchivedThreads = true }
                            Task { await model.refreshThreads(includeArchived: true) }
                        }
                        .padding(.top, 12)
                    }
                }
            }
            .padding(.horizontal, 12)
            .padding(.bottom, 24)
            .animation(Motion.spring, value: model.threads)
        }
        .background(t.surfaceLow)
        .refreshable {
            await model.refreshThreads(includeArchived: false)
        }
        .task {
            await model.refreshThreads(includeArchived: false)
        }
    }

    private func rowWithMenu(_ th: ThreadInfo, shape: UnevenRoundedRectangle) -> some View {
        threadRow(th, shape: shape)
            .contextMenu {
                Button {
                    model.toggleThreadPinned(id: th.id, pinned: !th.pinned)
                } label: {
                    Label(th.pinned ? "Unpin" : "Pin", systemImage: th.pinned ? "pin.slash" : "pin")
                }
                Button {
                    model.settingsThreadId = th.id
                } label: {
                    Label("Thread settings", systemImage: "slider.horizontal.3")
                }
                Button {
                    model.setThreadArchived(id: th.id, archived: !th.archived)
                } label: {
                    Label(th.archived ? "Unarchive" : "Archive", systemImage: th.archived ? "tray.and.arrow.up" : "archivebox")
                }
                Button(role: .destructive) {
                    pendingDelete = th
                } label: {
                    Label("Delete thread", systemImage: "trash")
                }
            }
    }

    private var archiveList: some View {
        let archived = (model.allThreads ?? []).filter(\.archived).sorted { $0.updated > $1.updated }
        let q = archiveQuery.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let hits = q.isEmpty ? archived : archived.filter {
            $0.name.lowercased().contains(q)
                || $0.project.lowercased().contains(q)
                || $0.cwd.lowercased().contains(q)
                || $0.last.lowercased().contains(q)
        }
        return ScrollView {
            LazyVStack(alignment: .leading, spacing: 2) {
                HStack(spacing: 8) {
                    Button {
                        withAnimation(Motion.snappy) {
                            model.showArchivedThreads = false
                            archiveQuery = ""
                        }
                    } label: {
                        Image(systemName: "chevron.left")
                            .font(.system(size: 16, weight: .semibold))
                            .foregroundStyle(t.text)
                            .frame(width: 42, height: 42)
                            .contentShape(Circle())
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel("Back")
                    Text("Archived")
                        .font(.system(size: 18, weight: .medium))
                        .foregroundStyle(t.text)
                    Spacer()
                    Text(q.isEmpty ? "\(archived.count)" : "\(hits.count) of \(archived.count)")
                        .font(.caption.monospacedDigit())
                        .foregroundStyle(t.text3)
                        .padding(.trailing, 8)
                }
                .padding(.top, 4)

                HStack(spacing: 8) {
                    Image(systemName: "magnifyingglass").foregroundStyle(t.text3)
                    TextField("Search", text: $archiveQuery)
                        .font(.system(size: 15))
                        .foregroundStyle(t.text)
                    if !archiveQuery.isEmpty {
                        Button { archiveQuery = "" } label: {
                            Image(systemName: "xmark.circle.fill")
                                .font(.system(size: 17))
                                .foregroundStyle(t.text3)
                                .frame(width: 36, height: 36)
                                .contentShape(Circle())
                        }
                        .buttonStyle(.plain)
                        .accessibilityLabel("Clear search")
                    }
                }
                .padding(.leading, 14)
                .padding(.trailing, archiveQuery.isEmpty ? 14 : 4)
                .frame(minHeight: 42)
                .background(t.containerHigh, in: Capsule())
                .padding(.vertical, 8)

                if hits.isEmpty {
                    Text(q.isEmpty ? "Nothing archived yet." : "No matches")
                        .font(.system(size: 14))
                        .foregroundStyle(t.text3)
                        .frame(maxWidth: .infinity)
                        .padding(.top, 32)
                } else {
                    ForEach(Array(hits.enumerated()), id: \.element.id) { idx, th in
                        rowWithMenu(th, shape: segmentShape(index: idx, count: hits.count))
                    }
                }
            }
            .padding(.horizontal, 12)
            .padding(.bottom, 24)
        }
        .background(t.surfaceLow)
    }

    private var emptyState: some View {
        VStack(spacing: 12) {
            Text("No project threads yet")
                .font(.system(size: 16, weight: .medium))
                .foregroundStyle(t.text)
            Text("Create a persistent thread for each project or domain.")
                .font(.system(size: 14))
                .foregroundStyle(t.text3)
                .multilineTextAlignment(.center)
            Button {
                model.showCreateThreadSheet = true
            } label: {
                Text("New project thread")
                    .font(.system(size: 14, weight: .semibold))
                    .foregroundStyle(t.onPrimary)
                    .padding(.horizontal, 20)
                    .frame(height: 40)
                    .background(t.primary, in: Capsule())
                    .contentShape(Capsule())
            }
            .buttonStyle(.plain)
            .padding(.top, 4)
        }
        .frame(maxWidth: .infinity)
        .padding(.horizontal, 32)
        .padding(.top, 80)
    }

    private func groupHeader(_ title: String, color: Color) -> some View {
        Text(title)
            .font(.system(size: 14, weight: .semibold))
            .foregroundStyle(color)
            .padding(.leading, 16)
            .padding(.top, 18)
            .padding(.bottom, 6)
    }

    private func threadRow(_ th: ThreadInfo, shape: UnevenRoundedRectangle) -> some View {
        let isAsk = th.pendingCards > 0 || !th.card.isEmpty
        return Button {
            model.selectThread(th.id)
        } label: {
            HStack(spacing: 12) {
                ZStack {
                    RoundedRectangle(cornerRadius: 14, style: .continuous)
                        .fill(isAsk ? t.warn : (th.busy ? t.primary : t.containerHigh))
                        .frame(width: 42, height: 42)
                    if th.busy && !isAsk {
                        ProgressView().controlSize(.mini).tint(t.onPrimary)
                    } else {
                        Image(systemName: isAsk ? "exclamationmark" : "text.bubble")
                            .font(.system(size: 17, weight: isAsk ? .bold : .regular))
                            .foregroundStyle(isAsk ? t.onWarn : t.text2)
                    }
                }

                VStack(alignment: .leading, spacing: 3) {
                    HStack(spacing: 6) {
                        if th.pinned {
                            Image(systemName: "pin.fill")
                                .font(.system(size: 11))
                                .foregroundStyle(isAsk ? t.onWarnContainer : t.primary)
                        }
                        Text(th.name)
                            .font(.system(size: 15, weight: (isAsk || th.unread) ? .semibold : .medium))
                            .foregroundStyle(isAsk ? t.onWarnContainer : t.text)
                            .lineLimit(1)
                        if !th.project.isEmpty && th.project != th.name {
                            Text(th.project)
                                .font(.system(size: 11, weight: .medium))
                                .foregroundStyle(isAsk ? t.onWarnContainer.opacity(0.85) : t.text2)
                                .padding(.horizontal, 6)
                                .padding(.vertical, 1)
                                .background(
                                    isAsk ? t.onWarnContainer.opacity(0.14) : t.containerHigh,
                                    in: Capsule()
                                )
                                .lineLimit(1)
                        }
                        Spacer(minLength: 4)
                        let ts = th.updated > 0 ? th.updated : th.created
                        if ts > 0 {
                            Text(th.archived ? whenText(ts) : shortAge(ts))
                                .font(.caption2.monospacedDigit())
                                .foregroundStyle(isAsk ? t.onWarnContainer.opacity(0.75) : t.text3)
                        }
                    }

                    HStack(spacing: 6) {
                        let preview: String = {
                            if isAsk { return th.card.isEmpty ? "\(max(1, th.pendingCards)) waiting" : th.card }
                            if th.busy { return th.doing.isEmpty ? (th.turnDoing.isEmpty ? "Working\u{2026}" : th.turnDoing) : th.doing }
                            if !th.last.isEmpty { return th.last }
                            if !th.cwd.isEmpty { return th.cwd }
                            return "Ready to chat"
                        }()
                        Text(preview)
                            .font(.system(size: 13))
                            .foregroundStyle(isAsk ? t.onWarnContainer.opacity(0.85) : (th.busy ? t.primary : t.text3))
                            .lineLimit(1)
                        Spacer(minLength: 4)
                        if th.pendingCards > 0 {
                            Text(th.pendingCards > 99 ? "99+" : "\(th.pendingCards)")
                                .font(.system(size: 11, weight: .bold).monospacedDigit())
                                .foregroundStyle(t.onWarn)
                                .padding(.horizontal, 7)
                                .padding(.vertical, 2)
                                .background(t.warn, in: Capsule())
                        } else if th.unreadCount > 0 {
                            Text(th.unreadCount > 99 ? "99+" : "\(th.unreadCount)")
                                .font(.system(size: 11, weight: .bold).monospacedDigit())
                                .foregroundStyle(t.onPrimary)
                                .padding(.horizontal, 7)
                                .padding(.vertical, 2)
                                .background(t.primary, in: Capsule())
                        }
                    }
                }
            }
            .padding(.horizontal, 12)
            .padding(.vertical, 11)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(isAsk ? t.warnContainer : t.container, in: shape)
            .contentShape(shape)
        }
        .buttonStyle(.plain)
    }
}

/// Shared Archived section shortcut row used on Threads, Agents, and Tasks.
struct ArchivedSectionRow: View {
    let subtitle: String
    let action: () -> Void
    @Environment(\.tokens) private var t

    var body: some View {
        Button(action: action) {
            HStack(spacing: 14) {
                ZStack {
                    RoundedRectangle(cornerRadius: 14, style: .continuous)
                        .fill(t.containerHigh)
                        .frame(width: 42, height: 42)
                    Image(systemName: "archivebox")
                        .font(.system(size: 18))
                        .foregroundStyle(t.text3)
                }
                VStack(alignment: .leading, spacing: 2) {
                    Text("Archived")
                        .font(.system(size: 16, weight: .medium))
                        .foregroundStyle(t.text)
                    Text(subtitle)
                        .font(.system(size: 13))
                        .foregroundStyle(t.text3)
                }
                Spacer()
                Image(systemName: "chevron.right")
                    .font(.system(size: 14, weight: .semibold))
                    .foregroundStyle(t.text3)
            }
            .padding(.horizontal, 12)
            .padding(.vertical, 10)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(t.container, in: RoundedRectangle(cornerRadius: 20, style: .continuous))
            .contentShape(RoundedRectangle(cornerRadius: 20, style: .continuous))
        }
        .buttonStyle(.plain)
    }
}

/// Circular context usage ring button for detail page headers.
struct ContextRingButton: View {
    let percent: Int?
    @Environment(\.tokens) private var t

    var body: some View {
        let frac = Double(percent ?? 0) / 100.0
        let color: Color = (percent ?? 0) >= 85 ? t.error : ((percent ?? 0) >= 65 ? t.warn : t.primary)
        ZStack {
            Circle().stroke(t.containerHighest, lineWidth: 2.5).padding(3)
            Circle()
                .trim(from: 0, to: min(1, max(0, frac)))
                .stroke(color, style: StrokeStyle(lineWidth: 2.5, lineCap: .round))
                .rotationEffect(.degrees(-90))
                .padding(3)
            if let p = percent {
                Text("\(p)")
                    .font(.system(size: 10, weight: .semibold).monospacedDigit())
                    .foregroundStyle(t.text2)
            } else {
                Image(systemName: "info")
                    .font(.system(size: 13, weight: .semibold))
                    .foregroundStyle(t.text2)
            }
        }
        .frame(width: 40, height: 40)
        .glassSurface(in: Circle(), tint: t.container, interactive: true)
        .contentShape(Circle())
    }
}

/// Shared composer for Worker and Session detail pages with photo/file attachments and Stop button.
struct DetailComposer: View {
    let placeholder: String
    @Binding var draft: String
    @Binding var attachedImages: [Data]
    @Binding var attachedFiles: [(name: String, data: Data)]
    let isBusy: Bool
    let onPickPhotos: () -> Void
    let onPickFile: () -> Void
    let onStop: (() -> Void)?
    let onSend: () -> Void
    @Environment(\.tokens) private var t

    private var canSend: Bool {
        !draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            || !attachedImages.isEmpty
            || !attachedFiles.isEmpty
    }

    var body: some View {
        VStack(spacing: 6) {
            if !attachedImages.isEmpty || !attachedFiles.isEmpty {
                ScrollView(.horizontal, showsIndicators: false) {
                    HStack(spacing: 8) {
                        ForEach(Array(attachedImages.enumerated()), id: \.offset) { idx, data in
                            ZStack(alignment: .topTrailing) {
                                if let ui = Model.shared.thumbnailImage(for: data) {
                                    Image(uiImage: ui)
                                        .resizable().scaledToFill()
                                        .frame(width: 56, height: 56)
                                        .clipShape(RoundedRectangle(cornerRadius: 10, style: .continuous))
                                }
                                Button {
                                    if attachedImages.indices.contains(idx) { attachedImages.remove(at: idx) }
                                } label: {
                                    Image(systemName: "xmark.circle.fill")
                                        .font(.system(size: 16))
                                        .foregroundStyle(t.text, t.surfaceLowest)
                                        .padding(3)
                                        .frame(width: 36, height: 36, alignment: .topTrailing)
                                        .contentShape(Circle())
                                }
                                .buttonStyle(.plain)
                                .accessibilityLabel("Remove photo")
                            }
                        }
                        ForEach(Array(attachedFiles.enumerated()), id: \.offset) { idx, file in
                            HStack(spacing: 4) {
                                Image(systemName: "doc").foregroundStyle(t.primary)
                                Text(file.name).foregroundStyle(t.text).lineLimit(1)
                                Button {
                                    if attachedFiles.indices.contains(idx) { attachedFiles.remove(at: idx) }
                                } label: {
                                    Image(systemName: "xmark")
                                        .font(.system(size: 11, weight: .semibold))
                                        .foregroundStyle(t.text3)
                                        .frame(width: 36, height: 36)
                                        .contentShape(Circle())
                                }
                                .buttonStyle(.plain)
                                .accessibilityLabel("Remove \(file.name)")
                            }
                            .font(.caption)
                            .padding(.leading, 12)
                            .padding(.trailing, 2)
                            .frame(minHeight: 36)
                            .background(t.containerHigh, in: Capsule())
                        }
                    }
                    .padding(.horizontal, 14)
                }
            }

            HStack(alignment: .bottom, spacing: 8) {
                Menu {
                    Button(action: onPickPhotos) { Label("Photo", systemImage: "photo") }
                    Button(action: onPickFile) { Label("File", systemImage: "doc") }
                } label: {
                    Image(systemName: "plus")
                        .font(.system(size: 16, weight: .semibold))
                        .foregroundStyle(t.text2)
                        .frame(width: 42, height: 42)
                        .glassSurface(in: Circle(), tint: t.container, interactive: true)
                        .contentShape(Circle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel("Attach photo or file")

                TextField(placeholder, text: $draft, axis: .vertical)
                    .lineLimit(1...6)
                    .font(.system(size: 16))
                    .foregroundStyle(t.text)
                    .padding(.horizontal, 16)
                    .padding(.vertical, 10)
                    .frame(minHeight: 42)
                    .glassSurface(in: RoundedRectangle(cornerRadius: 22, style: .continuous), tint: t.containerHigh)

                if isBusy && !canSend, let onStop {
                    Button(action: onStop) {
                        Image(systemName: "stop.fill")
                            .font(.system(size: 14, weight: .bold))
                            .foregroundStyle(t.onPrimaryContainer)
                            .frame(width: 42, height: 42)
                            .background(t.primaryContainer, in: Circle())
                            .contentShape(Circle())
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel("Stop")
                } else {
                    Button(action: onSend) {
                        Image(systemName: "arrow.up")
                            .font(.system(size: 16, weight: .bold))
                            .foregroundStyle(canSend ? t.onPrimary : t.text3)
                            .frame(width: 42, height: 42)
                            .background(canSend ? t.primary : t.containerHigh.opacity(0.75), in: Circle())
                            .contentShape(Circle())
                    }
                    .buttonStyle(.plain)
                    .disabled(!canSend)
                    .accessibilityLabel("Send")
                }
            }
            .glassGroup(spacing: 8)
            .padding(.horizontal, 12)
            .padding(.top, 4)
            .padding(.bottom, 4)
        }
    }
}

struct DetailPendingBubble: View {
    let pending: PendingMessage
    let onRetry: () -> Void
    @Environment(\.tokens) private var t

    private var shape: UnevenRoundedRectangle {
        UnevenRoundedRectangle(topLeadingRadius: 20, bottomLeadingRadius: 20, bottomTrailingRadius: 4, topTrailingRadius: 20, style: .continuous)
    }

    var body: some View {
        HStack {
            Spacer(minLength: 44)
            VStack(alignment: .trailing, spacing: 4) {
                if !pending.text.isEmpty {
                    Text(pending.text)
                        .font(.system(size: 16))
                        .padding(.horizontal, 16)
                        .padding(.vertical, 11)
                        .background(pending.failed ? t.errorContainer : t.primaryContainer.opacity(0.62), in: shape)
                        .foregroundStyle(pending.failed ? t.onErrorContainer : t.onPrimaryContainer)
                        .onTapGesture { if pending.failed { onRetry() } }
                }
                if pending.failed {
                    Button("Not sent. Tap to retry.", action: onRetry)
                        .font(.caption2.weight(.medium))
                        .foregroundStyle(t.error)
                        .buttonStyle(.plain)
                }
            }
        }
    }
}

// MARK: - Project Thread Settings & Create/Edit Sheets

private let threadModeOptions: [(id: String, label: String, note: String)] = [
    ("plan", "Plan first", "Propose a plan first"),
    ("default", "Ask first", "Ask before edits and commands"),
    ("acceptEdits", "Allow edits", "Commands still ask"),
    ("bypassPermissions", "Bypass", "Deny rules still apply"),
]

private func threadModeLabel(_ id: String) -> String {
    threadModeOptions.first(where: { $0.id == id })?.label ?? (id.isEmpty ? "Ask first" : id)
}

private func deriveProjectKey(cwd: String, name: String) -> String {
    let trimmed = cwd.trimmingCharacters(in: .whitespacesAndNewlines)
        .trimmingCharacters(in: CharacterSet(charactersIn: "/"))
    if !trimmed.isEmpty && trimmed != "~" {
        let last = URL(fileURLWithPath: trimmed).lastPathComponent
        if !last.isEmpty && last != "/" && last != "~" { return last }
    }
    return name.trimmingCharacters(in: .whitespacesAndNewlines)
}

struct ThreadSettingsSheet: View {
    let threadId: String
    @Bindable var model: Model
    @Environment(\.tokens) private var t
    @Environment(\.dismiss) private var dismiss

    @State private var showEdit = false
    @State private var confirmDelete = false
    @State private var busyAction = false
    @State private var error: String?

    private var thread: ThreadInfo? { model.thread(id: threadId) }

    var body: some View {
        NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: 14) {
                    if let th = thread {
                        let subParts = [
                            th.project.isEmpty ? nil : "Project: \(th.project)",
                            th.spawnedBy == "main" ? "Project lead" : nil,
                        ].compactMap { $0 }
                        Text(subParts.isEmpty ? "Project thread" : subParts.joined(separator: " - "))
                            .font(.caption)
                            .foregroundStyle(t.text3)

                        if !th.card.isEmpty {
                            HStack(spacing: 8) {
                                Image(systemName: "lock.fill").font(.caption).foregroundStyle(t.onWarnContainer)
                                Text("Needs you: \(th.card)")
                                    .font(.system(size: 13, weight: .medium))
                                    .foregroundStyle(t.onWarnContainer)
                            }
                            .padding(12)
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .background(t.warnContainer, in: RoundedRectangle(cornerRadius: 14, style: .continuous))
                        }

                        if !th.goal.isEmpty {
                            VStack(alignment: .leading, spacing: 2) {
                                Text("Goal").font(.caption.weight(.semibold)).foregroundStyle(t.text3)
                                Text(th.goal).font(.system(size: 14)).foregroundStyle(t.text)
                            }
                            .padding(12)
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .background(t.containerHigh, in: RoundedRectangle(cornerRadius: 14, style: .continuous))
                        }

                        Button { showEdit = true } label: {
                            VStack(spacing: 10) {
                                let m = th.model.isEmpty ? "Default" : th.model
                                let mText = th.effort.isEmpty ? m : "\(m) (\(th.effort))"
                                navFactRow("Model", value: mText)
                                Divider().overlay(t.containerHighest)
                                navFactRow("Permissions", value: threadModeLabel(th.mode))
                                Divider().overlay(t.containerHighest)
                                navFactRow("Folder & Settings", value: th.cwd.isEmpty ? "Default" : th.cwd)
                            }
                            .padding(14)
                            .background(t.containerHigh, in: RoundedRectangle(cornerRadius: 16, style: .continuous))
                        }
                        .buttonStyle(.plain)

                        VStack(spacing: 8) {
                            if !th.harness.isEmpty { factRow("Harness", value: th.harness) }
                            if let budget = th.workerBudget { factRow("Worker budget", value: "\(budget) max") }
                            if let pct = th.contextPercent { factRow("Context", value: "\(pct)% used") }
                            if th.created > 0 { factRow("Created", value: whenText(th.created)) }
                            if let raw = model.threadMetrics {
                                let m = (raw["metrics"] as? [String: Any]) ?? raw
                                let usd = jsonDouble(m, "usd")
                                if usd > 0 { factRow("Cost", value: String(format: "$%.2f", usd)) }
                            }
                        }
                        .padding(14)
                        .background(t.containerHigh, in: RoundedRectangle(cornerRadius: 16, style: .continuous))

                        actionButton(
                            th.pinned ? "Unpin thread" : "Pin thread",
                            icon: th.pinned ? "pin.slash" : "pin",
                            tone: .tonal,
                            disabled: false
                        ) {
                            model.toggleThreadPinned(id: th.id, pinned: !th.pinned)
                        }

                        actionButton(
                            "Start fresh session (/new)",
                            icon: "arrow.clockwise",
                            tone: .tonal,
                            disabled: th.busy || busyAction
                        ) {
                            busyAction = true
                            Task {
                                error = await model.rolloverThread(id: th.id)
                                busyAction = false
                                if error == nil { dismiss() }
                            }
                        }

                        actionButton(
                            "Compact context",
                            icon: "arrow.triangle.2.circlepath",
                            tone: .neutral,
                            disabled: th.busy || busyAction
                        ) {
                            busyAction = true
                            Task {
                                error = await model.threadCompact(id: th.id)
                                busyAction = false
                                if error == nil { dismiss() }
                            }
                        }

                        actionButton(
                            th.archived ? "Unarchive" : "Archive",
                            icon: th.archived ? "tray.and.arrow.up" : "archivebox",
                            tone: .neutral,
                            disabled: false
                        ) {
                            dismiss()
                            model.setThreadArchived(id: th.id, archived: !th.archived)
                        }

                        actionButton("Delete thread", icon: "trash", tone: .danger, disabled: false) {
                            confirmDelete = true
                        }

                        if let error {
                            Text(error).font(.caption).foregroundStyle(t.error)
                        }
                    } else {
                        Text("Thread not found.").font(.system(size: 14)).foregroundStyle(t.text3)
                    }
                }
                .padding(20)
            }
            .background(t.container.ignoresSafeArea())
            .navigationTitle(thread?.name ?? "Thread settings")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .topBarTrailing) {
                    Button("Done") { dismiss() }
                }
            }
            .alert("Delete \(thread?.name ?? "thread")?", isPresented: $confirmDelete) {
                Button("Cancel", role: .cancel) {}
                Button("Delete", role: .destructive) {
                    Task {
                        if let err = await model.threadDelete(id: threadId) {
                            error = err
                        } else {
                            dismiss()
                        }
                    }
                }
            } message: {
                Text("Removes this project thread and its log permanently. Running shikigami, swarms, and watches move back to Main.")
            }
            .sheet(isPresented: $showEdit) {
                if let th = thread {
                    ThreadFormSheet(editing: th, model: model)
                }
            }
        }
        .presentationDetents([.medium, .large])
        .task { await model.loadThreadMetrics(id: threadId) }
    }

    private enum BtnTone { case tonal, neutral, danger }

    private func actionButton(_ label: String, icon: String, tone: BtnTone, disabled: Bool, action: @escaping () -> Void) -> some View {
        let fg: Color = disabled ? t.text3 : (tone == .danger ? t.error : (tone == .tonal ? t.onTonal : t.text))
        let bg: Color = disabled ? t.containerHigh.opacity(0.6) : (tone == .danger ? t.errorContainer.opacity(0.35) : (tone == .tonal ? t.tonal : t.containerHigh))
        return Button(action: action) {
            Label(label, systemImage: icon)
                .font(.system(size: 15, weight: .medium))
                .foregroundStyle(fg)
                .frame(maxWidth: .infinity)
                .frame(height: 46)
                .background(bg, in: Capsule())
                .contentShape(Capsule())
        }
        .buttonStyle(.plain)
        .disabled(disabled)
    }

    private func navFactRow(_ label: String, value: String) -> some View {
        HStack(spacing: 8) {
            Text(label).font(.system(size: 14)).foregroundStyle(t.text3)
            Spacer()
            Text(value).font(.system(size: 14, weight: .medium)).foregroundStyle(t.text).lineLimit(1)
            Image(systemName: "chevron.right").font(.caption.weight(.semibold)).foregroundStyle(t.text3)
        }
    }

    private func factRow(_ label: String, value: String) -> some View {
        HStack {
            Text(label).font(.system(size: 14)).foregroundStyle(t.text3)
            Spacer()
            Text(value).font(.system(size: 14, weight: .medium)).foregroundStyle(t.text).lineLimit(1)
        }
    }
}

struct ThreadFormSheet: View {
    let editing: ThreadInfo?
    @Bindable var model: Model
    @Environment(\.tokens) private var t
    @Environment(\.dismiss) private var dismiss

    @State private var name: String
    @State private var cwd: String
    @State private var project: String
    @State private var projectTouched: Bool
    @State private var selectedHarness: String
    @State private var selectedModel: String
    @State private var selectedEffort: String
    @State private var selectedMode: String
    @State private var instructions: String
    @State private var submitting = false
    @State private var error: String?

    init(editing: ThreadInfo?, model: Model) {
        self.editing = editing
        self.model = model
        if let th = editing {
            _name = State(initialValue: th.name)
            _cwd = State(initialValue: th.cwd)
            _project = State(initialValue: th.project)
            _projectTouched = State(initialValue: true)
            _selectedHarness = State(initialValue: th.harness)
            _selectedModel = State(initialValue: th.model)
            _selectedEffort = State(initialValue: th.effort)
            _selectedMode = State(initialValue: th.mode.isEmpty ? "default" : th.mode)
            _instructions = State(initialValue: th.instructions)
        } else {
            let def = model.threadsDefaults
            _name = State(initialValue: "")
            _cwd = State(initialValue: jsonStr(def, "cwd"))
            _project = State(initialValue: "")
            _projectTouched = State(initialValue: false)
            let h = jsonStr(def, "harness")
            _selectedHarness = State(initialValue: h.isEmpty ? model.harness : h)
            _selectedModel = State(initialValue: jsonStr(def, "model"))
            let ef = jsonStr(def, "effort")
            _selectedEffort = State(initialValue: ef.isEmpty ? "high" : ef)
            let md = jsonStr(def, "mode")
            _selectedMode = State(initialValue: md.isEmpty ? "default" : md)
            _instructions = State(initialValue: "")
        }
    }

    private var harnessEntries: [(key: String, label: String, models: [String], efforts: [String])] {
        let map = (model.harnessesJSON["list"] as? [String: Any]) ?? model.harnessesJSON
        return map.keys.sorted().compactMap { k -> (String, String, [String], [String])? in
            guard let v = map[k] as? [String: Any] else { return nil }
            let rawLabel = jsonStr(v, "label").isEmpty ? jsonStr(v, "name") : jsonStr(v, "label")
            let fallback = k.hasPrefix("acp:") ? String(k.dropFirst(4)) : k
            let models = (v["models"] as? [String]) ?? []
            let supportsEffort = (v["effort"] as? Bool) ?? (v["supports_effort"] as? Bool) ?? true
            let rawEfforts = (v["efforts"] as? [String]) ?? []
            let efforts = supportsEffort ? (rawEfforts.isEmpty ? ["low", "medium", "high", "xhigh", "max"] : rawEfforts) : []
            return (k, rawLabel.isEmpty ? fallback : rawLabel, models, efforts)
        }
    }

    private var activeModels: [String] {
        if let entry = harnessEntries.first(where: { $0.key == selectedHarness }), !entry.models.isEmpty {
            return entry.models
        }
        return ["opus", "sonnet", "haiku"]
    }

    private var activeEfforts: [String] {
        if let entry = harnessEntries.first(where: { $0.key == selectedHarness }) {
            return entry.efforts
        }
        return ["low", "medium", "high", "xhigh", "max"]
    }

    var body: some View {
        NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: 14) {
                    fieldLabel("Name")
                    TextField("e.g. webapp, infra", text: $name)
                        .padding(12)
                        .background(t.containerHigh, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
                        .onChange(of: name) { _, _ in syncDerivedProject() }

                    fieldLabel("Folder (optional)")
                    TextField("~/project", text: $cwd)
                        .font(.system(size: 14, design: .monospaced))
                        .textInputAutocapitalization(.never)
                        .autocorrectionDisabled()
                        .padding(12)
                        .background(t.containerHigh, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
                        .onChange(of: cwd) { _, _ in syncDerivedProject() }

                    if !model.recentCwds.isEmpty {
                        ScrollView(.horizontal, showsIndicators: false) {
                            HStack(spacing: 6) {
                                ForEach(Array(model.recentCwds.prefix(6)), id: \.self) { path in
                                    Button {
                                        cwd = path
                                        syncDerivedProject()
                                    } label: {
                                        Text(path)
                                            .font(.system(size: 11, design: .monospaced))
                                            .foregroundStyle(t.text2)
                                            .padding(.horizontal, 10)
                                            .padding(.vertical, 6)
                                            .background(t.containerHigh, in: Capsule())
                                    }
                                    .buttonStyle(.plain)
                                }
                            }
                        }
                    }

                    fieldLabel("Board project")
                    TextField("Auto-derived from folder or name", text: $project)
                        .textInputAutocapitalization(.never)
                        .autocorrectionDisabled()
                        .padding(12)
                        .background(t.containerHigh, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
                        .onChange(of: project) { _, next in
                            if next != deriveProjectKey(cwd: cwd, name: name) {
                                projectTouched = true
                            }
                        }

                    if harnessEntries.count > 1 {
                        fieldLabel("Harness")
                        HStack(spacing: 6) {
                            ForEach(harnessEntries, id: \.key) { h in
                                let sel = selectedHarness == h.key
                                Button {
                                    selectedHarness = h.key
                                    if !h.models.isEmpty && !h.models.contains(selectedModel) {
                                        selectedModel = h.models[0]
                                    }
                                    if h.efforts.isEmpty {
                                        selectedEffort = ""
                                    } else if !h.efforts.contains(selectedEffort) {
                                        selectedEffort = h.efforts.contains("high") ? "high" : h.efforts[0]
                                    }
                                } label: {
                                    Text(h.label)
                                        .font(.system(size: 13, weight: .semibold))
                                        .foregroundStyle(sel ? t.onPrimary : t.text2)
                                        .frame(maxWidth: .infinity).frame(height: 36)
                                        .background(sel ? t.primary : t.containerHigh, in: Capsule())
                                }
                                .buttonStyle(.plain)
                            }
                        }
                    }

                    if !activeModels.isEmpty {
                        fieldLabel("Model")
                        HStack(spacing: 6) {
                            ForEach(activeModels, id: \.self) { m in
                                let sel = selectedModel == m || (selectedModel.isEmpty && m == activeModels.first)
                                Button { selectedModel = m } label: {
                                    Text(m)
                                        .font(.system(size: 13, weight: .semibold))
                                        .foregroundStyle(sel ? t.onPrimary : t.text2)
                                        .frame(maxWidth: .infinity).frame(height: 36)
                                        .background(sel ? t.primary : t.containerHigh, in: Capsule())
                                }
                                .buttonStyle(.plain)
                            }
                        }
                    }

                    if !activeEfforts.isEmpty {
                        fieldLabel("Effort")
                        HStack(spacing: 6) {
                            ForEach(activeEfforts, id: \.self) { ef in
                                let sel = selectedEffort == ef
                                Button { selectedEffort = ef } label: {
                                    Text(ef)
                                        .font(.system(size: 12, weight: .semibold))
                                        .foregroundStyle(sel ? t.onPrimary : t.text2)
                                        .frame(maxWidth: .infinity).frame(height: 34)
                                        .background(sel ? t.primary : t.containerHigh, in: Capsule())
                                }
                                .buttonStyle(.plain)
                            }
                        }
                    }

                    fieldLabel("Permissions")
                    VStack(spacing: 6) {
                        ForEach(threadModeOptions, id: \.id) { opt in
                            let sel = selectedMode == opt.id
                            Button { selectedMode = opt.id } label: {
                                HStack(spacing: 12) {
                                    Image(systemName: sel ? "largecircle.fill.circle" : "circle")
                                        .foregroundStyle(sel ? t.primary : t.text3)
                                    VStack(alignment: .leading, spacing: 1) {
                                        Text(opt.label)
                                            .font(.system(size: 14, weight: .medium))
                                            .foregroundStyle(sel ? t.onPrimaryContainer : t.text)
                                        Text(opt.note)
                                            .font(.caption)
                                            .foregroundStyle(sel ? t.onPrimaryContainer.opacity(0.8) : t.text3)
                                    }
                                    Spacer()
                                }
                                .padding(.horizontal, 14)
                                .padding(.vertical, 10)
                                .background(sel ? t.primaryContainer : t.containerHigh, in: RoundedRectangle(cornerRadius: 14, style: .continuous))
                            }
                            .buttonStyle(.plain)
                        }
                    }

                    fieldLabel("Instructions (optional)")
                    TextField("Extra project context or conventions", text: $instructions, axis: .vertical)
                        .lineLimit(3...6)
                        .padding(12)
                        .background(t.containerHigh, in: RoundedRectangle(cornerRadius: 12, style: .continuous))

                    if let error {
                        Text(error).font(.caption).foregroundStyle(t.error)
                    }
                }
                .padding(20)
            }
            .background(t.container.ignoresSafeArea())
            .navigationTitle(editing == nil ? "New project thread" : "Edit \(editing?.name ?? "thread")")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .topBarLeading) {
                    Button("Cancel") { dismiss() }
                }
                ToolbarItem(placement: .topBarTrailing) {
                    Button(submitting ? (editing == nil ? "Creating\u{2026}" : "Saving\u{2026}") : (editing == nil ? "Create" : "Save")) {
                        submit()
                    }
                    .fontWeight(.semibold)
                    .disabled(submitting || name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                }
            }
        }
        .presentationDetents([.large])
        .task {
            if model.threadsDefaults.isEmpty {
                await model.refreshThreads(includeArchived: false)
                if editing == nil && cwd.isEmpty {
                    cwd = jsonStr(model.threadsDefaults, "cwd")
                }
            }
        }
    }

    private func fieldLabel(_ title: String) -> some View {
        Text(title).font(.caption.weight(.semibold)).foregroundStyle(t.text3)
    }

    private func syncDerivedProject() {
        guard !projectTouched else { return }
        project = deriveProjectKey(cwd: cwd, name: name)
    }

    private func submit() {
        let cleanName = name.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !cleanName.isEmpty else {
            error = "Name is required."
            return
        }
        submitting = true
        error = nil
        Task {
            if let existing = editing {
                let cleanInstr = instructions.trimmingCharacters(in: .whitespacesAndNewlines)
                var body: [String: Any] = [
                    "name": cleanName,
                    "cwd": cwd.trimmingCharacters(in: .whitespacesAndNewlines),
                    "project": project.trimmingCharacters(in: .whitespacesAndNewlines),
                    "mode": selectedMode.isEmpty ? "default" : selectedMode,
                ]
                if cleanInstr.isEmpty {
                    body["instructions"] = NSNull()
                } else {
                    body["instructions"] = cleanInstr
                }
                if !selectedHarness.isEmpty { body["harness"] = selectedHarness }
                if !selectedModel.isEmpty { body["model"] = selectedModel }
                if !selectedEffort.isEmpty { body["effort"] = selectedEffort }
                error = await model.updateProjectThread(id: existing.id, body: body)
                submitting = false
                if error == nil { dismiss() }
            } else {
                let res = await model.createProjectThread(
                    name: cleanName,
                    cwd: cwd,
                    project: project,
                    harness: selectedHarness,
                    model: selectedModel,
                    effort: selectedEffort,
                    mode: selectedMode,
                    instructions: instructions
                )
                submitting = false
                switch res {
                case .success:
                    dismiss()
                case .failure(let msg):
                    error = msg
                }
            }
        }
    }
}
