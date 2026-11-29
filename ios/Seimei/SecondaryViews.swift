import SeimeiKit
import SwiftUI
import UIKit

/// Native task board matching Android's `Tasks.kt` surface cards.
struct TasksView: View {
    @Bindable var model: Model
    @Environment(\.tokens) private var t

    var body: some View {
        ScrollView {
            LazyVStack(spacing: 10) {
                if model.tasks.isEmpty {
                    Text("No tasks")
                        .font(.system(size: 14))
                        .foregroundStyle(t.text3)
                        .padding(.top, 48)
                } else {
                    ForEach(model.tasks) { task in
                        Button {
                            model.toggleTask(task)
                        } label: {
                            HStack(alignment: .top, spacing: 12) {
                                Image(systemName: task.isDone ? "checkmark.circle.fill" : "circle")
                                    .font(.system(size: 20))
                                    .foregroundStyle(task.isDone ? t.ok : t.outline)
                                    .padding(.top, 1)
                                VStack(alignment: .leading, spacing: 3) {
                                    Text(task.title)
                                        .font(.system(size: 15, weight: .medium))
                                        .strikethrough(task.isDone)
                                        .foregroundStyle(task.isDone ? t.text3 : t.text)
                                    if !task.note.isEmpty {
                                        Text(task.note)
                                            .font(.system(size: 13))
                                            .foregroundStyle(t.text2)
                                    }
                                }
                                Spacer()
                            }
                            .padding(14)
                            .background(t.container, in: RoundedRectangle(cornerRadius: 16))
                        }
                        .buttonStyle(.plain)
                    }
                }
            }
            .padding(16)
        }
        .background(t.surface)
        .refreshable { model.refreshTasks() }
        .task { model.refreshTasks() }
    }
}

/// Cross-session search across chat, shikigami, and side threads with a Liquid Glass search pill.
struct SearchView: View {
    @Bindable var model: Model
    @Environment(\.tokens) private var t
    @State private var query = ""

    var body: some View {
        VStack(spacing: 0) {
            HStack(spacing: 8) {
                Image(systemName: "magnifyingglass").foregroundStyle(t.text3)
                TextField("Search chat and sessions", text: $query)
                    .font(.system(size: 16))
                    .foregroundStyle(t.text)
                    .submitLabel(.search)
                    .onSubmit { model.search(query: query) }
                if !query.isEmpty {
                    Button {
                        query = ""
                        model.search(query: "")
                    } label: {
                        Image(systemName: "xmark.circle.fill").foregroundStyle(t.text3)
                    }
                    .buttonStyle(.plain)
                }
            }
            .padding(.horizontal, 14)
            .padding(.vertical, 10)
            .glassSurface(in: Capsule(), tint: t.containerHigh)
            .padding(.horizontal, 16)
            .padding(.vertical, 8)

            ScrollView {
                LazyVStack(spacing: 10) {
                    if model.searching {
                        ProgressView().tint(t.primary).padding(.top, 32)
                    } else if model.searchHits.isEmpty && !query.isEmpty {
                        Text("No matches for \"\(query)\"")
                            .font(.system(size: 14))
                            .foregroundStyle(t.text3)
                            .padding(.top, 32)
                    } else {
                        ForEach(model.searchHits) { hit in
                            VStack(alignment: .leading, spacing: 5) {
                                HStack {
                                    Text(hit.whereLabel)
                                        .font(.caption.weight(.semibold))
                                        .foregroundStyle(t.primary)
                                    Spacer()
                                    if hit.t > 0 {
                                        Text(dayLabel(hit.t)).font(.caption2).foregroundStyle(t.text3)
                                    }
                                }
                                Text(hit.text)
                                    .font(.system(size: 14))
                                    .foregroundStyle(t.text)
                                    .lineLimit(4)
                            }
                            .padding(14)
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .background(t.container, in: RoundedRectangle(cornerRadius: 16))
                        }
                    }
                }
                .padding(16)
            }
        }
        .background(t.surface)
    }
}

/// Shows 5-hour and weekly usage meters in Android-styled `t.container` cards.
struct UsageView: View {
    @Bindable var model: Model
    @Environment(\.tokens) private var t

    var body: some View {
        ScrollView {
            VStack(spacing: 12) {
                let windows = (model.usageJSON["windows"] as? [String: Any]) ?? model.usageJSON
                let five = windows["five_hour"] as? [String: Any]
                let week = windows["seven_day"] as? [String: Any]
                if five == nil && week == nil {
                    Text("No usage data yet")
                        .font(.system(size: 14))
                        .foregroundStyle(t.text3)
                        .padding(.top, 48)
                } else {
                    if let five { meterCard("5-hour window", five) }
                    if let week { meterCard("Weekly window", week) }
                }
            }
            .padding(16)
        }
        .background(t.surface)
        .refreshable { model.refreshUsage() }
        .task { model.refreshUsage() }
    }

    @ViewBuilder
    private func meterCard(_ title: String, _ obj: [String: Any]) -> some View {
        let pct = min(max(jsonDouble(obj, "utilization"), 0), 1)
        let resets = jsonDouble(obj, "resets_at")
        VStack(alignment: .leading, spacing: 8) {
            HStack {
                Text(title).font(.system(size: 16, weight: .semibold)).foregroundStyle(t.text)
                Spacer()
                Text("\(Int((pct * 100).rounded()))%")
                    .font(.system(size: 15, weight: .semibold).monospacedDigit())
                    .foregroundStyle(pct >= 0.85 ? t.error : t.primary)
            }
            ProgressView(value: pct, total: 1.0)
                .tint(pct >= 0.85 ? t.error : t.primary)
            if resets > 0 {
                Text("Resets \(shortClock(resets))")
                    .font(.caption)
                    .foregroundStyle(t.text3)
            }
        }
        .padding(16)
        .background(t.container, in: RoundedRectangle(cornerRadius: 16))
    }
}

/// Lists active watch rules and webhooks with one-tap URL copy and removal.
struct WatchesView: View {
    @Bindable var model: Model
    @Environment(\.tokens) private var t

    var body: some View {
        ScrollView {
            LazyVStack(spacing: 10) {
                if model.watches.isEmpty {
                    Text("No watches or webhooks")
                        .font(.system(size: 14))
                        .foregroundStyle(t.text3)
                        .padding(.top, 48)
                } else {
                    ForEach(model.watches) { rule in
                        VStack(alignment: .leading, spacing: 8) {
                            HStack {
                                Text(rule.title.isEmpty ? rule.trigger : rule.title)
                                    .font(.system(size: 15, weight: .semibold))
                                    .foregroundStyle(t.text)
                                Spacer()
                                Text(rule.trigger)
                                    .font(.caption2.weight(.semibold))
                                    .foregroundStyle(t.onTonal)
                                    .padding(.horizontal, 8)
                                    .padding(.vertical, 3)
                                    .background(t.tonal, in: Capsule())
                            }
                            if !rule.target.isEmpty {
                                Text(rule.target)
                                    .font(.caption.monospaced())
                                    .foregroundStyle(t.text2)
                            }
                            if !rule.url.isEmpty {
                                HStack {
                                    Text(rule.url)
                                        .font(.caption2.monospaced())
                                        .foregroundStyle(t.text3)
                                        .lineLimit(1)
                                    Spacer()
                                    Button {
                                        UIPasteboard.general.string = rule.url
                                    } label: {
                                        Image(systemName: "doc.on.doc")
                                            .foregroundStyle(t.primary)
                                    }
                                    .buttonStyle(.plain)
                                }
                            }
                            HStack {
                                Spacer()
                                Button {
                                    model.removeWatch(rule.id)
                                } label: {
                                    Text("Remove")
                                        .font(.caption.weight(.medium))
                                        .foregroundStyle(t.error)
                                }
                                .buttonStyle(.plain)
                            }
                        }
                        .padding(14)
                        .background(t.container, in: RoundedRectangle(cornerRadius: 16))
                    }
                }
            }
            .padding(16)
        }
        .background(t.surface)
        .refreshable { model.refreshWatches() }
        .task { model.refreshWatches() }
    }
}

/// Native Settings matching Android's theme swatches, stored Secrets list, `.jsonl.gz` export, and Lock/Unpair.
struct SettingsView: View {
    @Bindable var model: Model
    @Environment(\.tokens) private var t
    @State private var exporting = false
    @State private var exportURL: URL?

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 16) {
                sectionCard("Server") {
                    row("Address", value: Server.shown(model.server))
                    if !model.name.isEmpty { row("Device", value: model.name) }
                    if !model.harness.isEmpty { row("Harness", value: model.harness) }
                }

                sectionCard("Theme") {
                    HStack(spacing: 10) {
                        ForEach(SeimeiTheme.all) { theme in
                            let selected = model.themeId == theme.id
                            Button {
                                model.themeId = theme.id
                            } label: {
                                VStack(spacing: 6) {
                                    Circle()
                                        .fill(theme.dark.primary)
                                        .frame(width: 28, height: 28)
                                        .overlay(
                                            Circle().stroke(selected ? t.text : Color.clear, lineWidth: 2)
                                        )
                                    Text(theme.name)
                                        .font(.caption2.weight(selected ? .semibold : .regular))
                                        .foregroundStyle(selected ? t.text : t.text3)
                                        .lineLimit(1)
                                }
                                .frame(maxWidth: .infinity)
                                .padding(.vertical, 8)
                                .background(selected ? t.primaryContainer : t.containerHigh, in: RoundedRectangle(cornerRadius: 12))
                            }
                            .buttonStyle(.plain)
                        }
                    }
                }

                sectionCard("Secrets") {
                    if model.secrets.isEmpty {
                        Text("No saved secrets")
                            .font(.system(size: 14))
                            .foregroundStyle(t.text3)
                    } else {
                        ForEach(model.secrets) { secret in
                            HStack {
                                VStack(alignment: .leading, spacing: 2) {
                                    Text(secret.label).font(.system(size: 14, weight: .medium)).foregroundStyle(t.text)
                                    Text(secret.name).font(.caption.monospaced()).foregroundStyle(t.text3)
                                }
                                Spacer()
                                Button {
                                    model.deleteSecret(secret.name)
                                } label: {
                                    Image(systemName: "trash").foregroundStyle(t.error)
                                }
                                .buttonStyle(.plain)
                            }
                        }
                    }
                }

                sectionCard("Data") {
                    Button {
                        exporting = true
                        Task {
                            defer { exporting = false }
                            do {
                                exportURL = try await model.downloadExport()
                            } catch {
                                model.notice = "Couldn't export data."
                            }
                        }
                    } label: {
                        HStack {
                            Label("Export data (.jsonl.gz)", systemImage: "square.and.arrow.up")
                                .font(.system(size: 15, weight: .medium))
                                .foregroundStyle(t.primary)
                            Spacer()
                            if exporting { ProgressView().controlSize(.small).tint(t.primary) }
                        }
                    }
                    .buttonStyle(.plain)
                    .disabled(exporting)
                }

                HStack(spacing: 10) {
                    Button {
                        model.lock()
                    } label: {
                        Text("Lock now")
                            .font(.system(size: 14, weight: .semibold))
                            .foregroundStyle(t.onTonal)
                            .frame(maxWidth: .infinity)
                            .padding(.vertical, 12)
                            .background(t.tonal, in: Capsule())
                    }
                    .buttonStyle(.plain)

                    Button {
                        model.unpair()
                    } label: {
                        Text("Unpair iPhone")
                            .font(.system(size: 14, weight: .semibold))
                            .foregroundStyle(t.onErrorContainer)
                            .frame(maxWidth: .infinity)
                            .padding(.vertical, 12)
                            .background(t.errorContainer, in: Capsule())
                    }
                    .buttonStyle(.plain)
                }
            }
            .padding(16)
        }
        .background(t.surface)
        .task { model.refreshSecrets() }
        .sheet(isPresented: Binding(get: { exportURL != nil }, set: { if !$0 { exportURL = nil } })) {
            if let url = exportURL {
                ShareSheet(items: [url])
            }
        }
    }

    private func sectionCard<Content: View>(_ title: String, @ViewBuilder content: () -> Content) -> some View {
        VStack(alignment: .leading, spacing: 10) {
            Text(title)
                .font(.caption.weight(.semibold))
                .foregroundStyle(t.text3)
                .padding(.horizontal, 4)
            VStack(alignment: .leading, spacing: 10) {
                content()
            }
            .padding(14)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(t.container, in: RoundedRectangle(cornerRadius: 16))
        }
    }

    private func row(_ label: String, value: String) -> some View {
        HStack {
            Text(label).font(.system(size: 14)).foregroundStyle(t.text2)
            Spacer()
            Text(value).font(.system(size: 14, weight: .medium)).foregroundStyle(t.text)
        }
    }
}

/// UIKit share sheet bridge for exporting `.jsonl.gz` files to Files or AirDrop.
struct ShareSheet: UIViewControllerRepresentable {
    let items: [Any]

    func makeUIViewController(context: Context) -> UIActivityViewController {
        UIActivityViewController(activityItems: items, applicationActivities: nil)
    }

    func updateUIViewController(_ uiViewController: UIActivityViewController, context: Context) {}
}
