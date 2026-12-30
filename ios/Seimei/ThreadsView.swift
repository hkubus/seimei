import SeimeiKit
import SwiftUI
import UIKit

/// Shared Archived section shortcut row used on Agents and Tasks.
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
    var interactive: Bool = true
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
        .glassSurface(in: Circle(), tint: t.container, interactive: interactive)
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
                    .font(.callout)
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

/// Compact 4x4 icon grid picker for project threads.
private struct ProjectIconPicker: View {
    let selectedKey: String
    var tileBackground: Color? = nil
    let onSelect: (String) -> Void
    @Environment(\.tokens) private var t

    private let columns = Array(repeating: GridItem(.flexible(), spacing: 8), count: 4)

    var body: some View {
        let baseBg = tileBackground ?? t.containerHigh
        LazyVGrid(columns: columns, spacing: 8) {
            ForEach(ProjectIcons.all) { opt in
                let isSelected = selectedKey == opt.key
                Button {
                    onSelect(opt.key)
                } label: {
                    Image(systemName: opt.symbol)
                        .font(.system(size: 17, weight: isSelected ? .semibold : .medium))
                        .foregroundStyle(isSelected ? t.onPrimary : t.text2)
                        .frame(maxWidth: .infinity)
                        .frame(height: 44)
                        .background(
                            isSelected ? t.primary : baseBg,
                            in: RoundedRectangle(cornerRadius: 12, style: .continuous)
                        )
                        .contentShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
                }
                .buttonStyle(.plain)
                .accessibilityLabel(opt.label)
                .accessibilityAddTraits(isSelected ? .isSelected : [])
            }
        }
    }
}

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

                        VStack(alignment: .leading, spacing: 10) {
                            HStack {
                                Text("Icon")
                                    .font(.caption.weight(.semibold))
                                    .foregroundStyle(t.text3)
                                Spacer()
                                Text(ProjectIcons.label(for: th.icon))
                                    .font(.caption)
                                    .foregroundStyle(t.text3)
                            }
                            ProjectIconPicker(
                                selectedKey: ProjectIcons.normalizedKey(th.icon),
                                tileBackground: t.container
                            ) { key in
                                let wire = ProjectIcons.wireValue(for: key)
                                Task {
                                    error = await model.updateProjectThread(id: th.id, body: ["icon": wire])
                                }
                            }
                        }
                        .padding(14)
                        .background(t.containerHigh, in: RoundedRectangle(cornerRadius: 16, style: .continuous))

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
    @State private var selectedIcon: String
    @State private var projectTouched: Bool
    @State private var selectedHarness: String
    @State private var selectedModel: String
    @State private var selectedEffort: String
    @State private var selectedMode: String
    @State private var instructions: String
    @State private var optionsOpen: Bool
    @State private var submitting = false
    @State private var error: String?

    init(editing: ThreadInfo?, model: Model) {
        self.editing = editing
        self.model = model
        if let th = editing {
            _name = State(initialValue: th.name)
            _cwd = State(initialValue: th.cwd)
            _project = State(initialValue: th.project)
            _selectedIcon = State(initialValue: ProjectIcons.normalizedKey(th.icon))
            _projectTouched = State(initialValue: true)
            _selectedHarness = State(initialValue: th.harness)
            _selectedModel = State(initialValue: th.model)
            _selectedEffort = State(initialValue: th.effort)
            _selectedMode = State(initialValue: th.mode.isEmpty ? "default" : th.mode)
            _instructions = State(initialValue: th.instructions)
            _optionsOpen = State(initialValue: true)
        } else {
            let def = model.threadsDefaults
            _name = State(initialValue: "")
            _cwd = State(initialValue: "")
            _project = State(initialValue: "")
            _selectedIcon = State(initialValue: ProjectIcons.defaultKey)
            _projectTouched = State(initialValue: false)
            let h = jsonStr(def, "harness")
            _selectedHarness = State(initialValue: h.isEmpty ? model.harness : h)
            _selectedModel = State(initialValue: jsonStr(def, "model"))
            let ef = jsonStr(def, "effort")
            _selectedEffort = State(initialValue: ef.isEmpty ? "high" : ef)
            let md = jsonStr(def, "mode")
            _selectedMode = State(initialValue: md.isEmpty ? "default" : md)
            _instructions = State(initialValue: "")
            _optionsOpen = State(initialValue: false)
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

    private var hasIdent: Bool {
        !project.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            || !cwd.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            || !name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }

    private var optionsSummary: String {
        let m = selectedModel.isEmpty ? (activeModels.first ?? "Default") : selectedModel
        let modeLbl = threadModeOptions.first(where: { $0.id == selectedMode })?.label ?? selectedMode
        var parts = [m.capitalized]
        if !selectedEffort.isEmpty && !activeEfforts.isEmpty { parts.append(selectedEffort.capitalized) }
        parts.append(modeLbl)
        return parts.joined(separator: " - ")
    }

    var body: some View {
        NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: 14) {
                    if editing == nil {
                        suggestionsSection
                    }

                    fieldLabel("Project")
                    TextField("webapp", text: $project)
                        .textInputAutocapitalization(.never)
                        .autocorrectionDisabled()
                        .padding(.horizontal, 14)
                        .padding(.vertical, 12)
                        .background(t.containerHigh, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
                        .onChange(of: project) { _, next in
                            if next != deriveProjectKey(cwd: cwd, name: name) {
                                projectTouched = true
                            }
                        }

                    fieldLabel("Folder")
                    TextField("~/src/webapp", text: $cwd)
                        .font(.system(size: 14, design: .monospaced))
                        .textInputAutocapitalization(.never)
                        .autocorrectionDisabled()
                        .padding(.horizontal, 14)
                        .padding(.vertical, 12)
                        .background(t.containerHigh, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
                        .onChange(of: cwd) { _, _ in syncDerivedProject() }

                    HStack {
                        fieldLabel("Icon")
                        Spacer()
                        Text(ProjectIcons.label(for: selectedIcon))
                            .font(.caption)
                            .foregroundStyle(t.text3)
                    }
                    ProjectIconPicker(selectedKey: selectedIcon) { key in
                        selectedIcon = key
                    }

                    if editing != nil {
                        fieldLabel("Display name")
                        TextField("Defaults to project", text: $name)
                            .padding(.horizontal, 14)
                            .padding(.vertical, 12)
                            .background(t.containerHigh, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
                            .onChange(of: name) { _, _ in syncDerivedProject() }
                    } else {
                        optionsToggle
                    }

                    if editing != nil || optionsOpen {
                        optionsSection
                    }

                    if let error {
                        Text(error).font(.caption).foregroundStyle(t.error)
                    }
                }
                .padding(20)
            }
            .background(t.container.ignoresSafeArea())
            .navigationTitle(editing == nil ? "New project" : "Edit \(editing?.name ?? "thread")")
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
                    .disabled(submitting || !hasIdent)
                }
            }
        }
        .presentationDetents([.medium, .large])
        .task {
            await model.refreshThreads(includeArchived: false)
        }
    }

    @ViewBuilder
    private var suggestionsSection: some View {
        let available = Array(model.projectSuggestions.filter { !$0.hasThread }.prefix(6))
        if !available.isEmpty {
            fieldLabel("Suggestions")
            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 8) {
                    ForEach(available) { proj in
                        suggestionChip(proj)
                    }
                }
            }
        }
    }

    private func suggestionChip(_ proj: ProjectSuggestion) -> some View {
        let sel = !project.isEmpty && project.caseInsensitiveCompare(proj.name) == .orderedSame
        let shape = RoundedRectangle(cornerRadius: 8, style: .continuous)
        return Button {
            projectTouched = true
            project = proj.name
            name = proj.name
            if !proj.cwd.isEmpty { cwd = proj.cwd }
        } label: {
            HStack(spacing: 6) {
                if sel {
                    Image(systemName: "checkmark")
                        .font(.system(size: 11, weight: .bold))
                }
                Text(proj.name)
                    .font(.system(size: 12.5, weight: .medium))
            }
            .foregroundStyle(sel ? t.onPrimaryContainer : t.text2)
            .padding(.horizontal, 12)
            .frame(minHeight: 44)
            .background(sel ? t.primaryContainer : t.containerHigh, in: shape)
            .overlay {
                if !sel {
                    shape.stroke(t.outline.opacity(0.45), lineWidth: 1)
                }
            }
        }
        .buttonStyle(.plain)
    }

    private var optionsToggle: some View {
        Button {
            withAnimation(Motion.snappy) { optionsOpen.toggle() }
        } label: {
            HStack(spacing: 10) {
                Text("Options")
                    .font(.system(size: 14, weight: .medium))
                    .foregroundStyle(t.text)
                Spacer(minLength: 8)
                Text(optionsSummary)
                    .font(.system(size: 12.5))
                    .foregroundStyle(t.text3)
                    .lineLimit(1)
                Image(systemName: optionsOpen ? "chevron.down" : "chevron.right")
                    .font(.system(size: 12, weight: .semibold))
                    .foregroundStyle(t.text3)
            }
            .padding(.horizontal, 16)
            .frame(minHeight: 52)
            .background(t.containerHigh, in: RoundedRectangle(cornerRadius: 16, style: .continuous))
            .contentShape(RoundedRectangle(cornerRadius: 16, style: .continuous))
        }
        .buttonStyle(.plain)
    }

    @ViewBuilder
    private var optionsSection: some View {
        if harnessEntries.count > 1 {
            harnessSection
        }
        if !activeModels.isEmpty {
            modelSection
        }
        if !activeEfforts.isEmpty {
            effortSection
        }
        permissionsSection
        fieldLabel("Instructions")
        TextField("Extra project context or conventions", text: $instructions, axis: .vertical)
            .lineLimit(3...6)
            .padding(12)
            .background(t.containerHigh, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
    }

    @ViewBuilder
    private var harnessSection: some View {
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

    @ViewBuilder
    private var modelSection: some View {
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

    @ViewBuilder
    private var effortSection: some View {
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

    @ViewBuilder
    private var permissionsSection: some View {
        fieldLabel("Permissions")
        VStack(spacing: 2) {
            let mcount = threadModeOptions.count
            ForEach(Array(threadModeOptions.enumerated()), id: \.element.id) { idx, opt in
                permissionRow(idx: idx, mcount: mcount, opt: opt)
            }
        }
    }

    private func permissionRow(idx: Int, mcount: Int, opt: (id: String, label: String, note: String)) -> some View {
        let sel = selectedMode == opt.id
        let top: CGFloat = idx == 0 ? 16 : 4
        let bot: CGFloat = idx + 1 >= mcount ? 16 : 4
        let mshape = UnevenRoundedRectangle(
            topLeadingRadius: top,
            bottomLeadingRadius: bot,
            bottomTrailingRadius: bot,
            topTrailingRadius: top,
            style: .continuous
        )
        return Button { selectedMode = opt.id } label: {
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
            .padding(.horizontal, 16)
            .padding(.vertical, 10)
            .background(sel ? t.primaryContainer : t.containerHigh, in: mshape)
        }
        .buttonStyle(.plain)
    }

    private func fieldLabel(_ title: String) -> some View {
        Text(title).font(.caption.weight(.semibold)).foregroundStyle(t.text3)
    }

    private func syncDerivedProject() {
        guard !projectTouched else { return }
        project = deriveProjectKey(cwd: cwd, name: name)
    }

    private func submit() {
        let cleanCwd = cwd.trimmingCharacters(in: .whitespacesAndNewlines)
        let rawName = name.trimmingCharacters(in: .whitespacesAndNewlines)
        let rawProj = project.trimmingCharacters(in: .whitespacesAndNewlines)
        let cleanProj = rawProj.isEmpty ? deriveProjectKey(cwd: cleanCwd, name: rawName) : rawProj
        let cleanName = rawName.isEmpty ? cleanProj : rawName
        guard !cleanName.isEmpty else {
            error = "Project or folder is required."
            return
        }
        submitting = true
        error = nil
        Task {
            if let existing = editing {
                let body = ThreadInfo.patchPayload(
                    name: cleanName,
                    cwd: cleanCwd,
                    project: cleanProj,
                    harness: selectedHarness,
                    model: selectedModel,
                    effort: selectedEffort,
                    mode: selectedMode,
                    instructions: instructions,
                    icon: selectedIcon
                )
                error = await model.updateProjectThread(id: existing.id, body: body)
                submitting = false
                if error == nil { dismiss() }
            } else {
                error = await model.createProjectThread(
                    name: cleanName,
                    cwd: cleanCwd,
                    project: cleanProj,
                    harness: selectedHarness,
                    model: selectedModel,
                    effort: selectedEffort,
                    mode: selectedMode,
                    instructions: instructions,
                    icon: selectedIcon
                )
                submitting = false
                if error == nil { dismiss() }
            }
        }
    }
}
