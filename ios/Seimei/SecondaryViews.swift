import SeimeiKit
import SwiftUI
import UIKit

/// Native task board with tap-to-toggle completion.
struct TasksView: View {
    @Bindable var model: Model

    var body: some View {
        List {
            if model.tasks.isEmpty {
                ContentUnavailableView("No tasks", systemImage: "checklist")
            } else {
                ForEach(model.tasks) { task in
                    Button {
                        model.toggleTask(task)
                    } label: {
                        HStack(alignment: .top, spacing: 10) {
                            Image(systemName: task.isDone ? "checkmark.circle.fill" : "circle")
                                .foregroundStyle(task.isDone ? .green : .secondary)
                                .padding(.top, 2)
                            VStack(alignment: .leading, spacing: 3) {
                                Text(task.title)
                                    .strikethrough(task.isDone)
                                    .foregroundStyle(task.isDone ? .secondary : .primary)
                                if !task.note.isEmpty {
                                    Text(task.note).font(.caption).foregroundStyle(.secondary)
                                }
                            }
                        }
                    }
                    .buttonStyle(.plain)
                }
            }
        }
        .refreshable { model.refreshTasks() }
        .task { model.refreshTasks() }
    }
}

/// Cross-session search across chat, shikigami, and side threads.
struct SearchView: View {
    @Bindable var model: Model
    @State private var query = ""

    var body: some View {
        List {
            if model.searching {
                ProgressView().frame(maxWidth: .infinity)
            } else if model.searchHits.isEmpty && !query.isEmpty {
                ContentUnavailableView.search(text: query)
            } else {
                ForEach(model.searchHits) { hit in
                    VStack(alignment: .leading, spacing: 4) {
                        HStack {
                            Text(hit.whereLabel)
                                .font(.caption.weight(.semibold))
                                .foregroundStyle(model.theme.accent)
                            Spacer()
                            if hit.t > 0 {
                                Text(dayLabel(hit.t)).font(.caption2).foregroundStyle(.tertiary)
                            }
                        }
                        Text(hit.text)
                            .font(.subheadline)
                            .lineLimit(4)
                    }
                    .padding(.vertical, 2)
                }
            }
        }
        .searchable(text: $query, prompt: "Search chat and sessions")
        .onSubmit(of: .search) {
            model.search(query: query)
        }
    }
}

/// Shows 5-hour and weekly usage meters from `api/usage`.
struct UsageView: View {
    @Bindable var model: Model

    var body: some View {
        List {
            let five = model.usageJSON["five_hour"] as? [String: Any]
            let week = model.usageJSON["seven_day"] as? [String: Any]
            if five == nil && week == nil {
                ContentUnavailableView("No usage data yet", systemImage: "chart.bar")
            } else {
                if let five { meterRow("5-hour window", five) }
                if let week { meterRow("Weekly window", week) }
            }
        }
        .refreshable { model.refreshUsage() }
        .task { model.refreshUsage() }
    }

    @ViewBuilder
    private func meterRow(_ title: String, _ obj: [String: Any]) -> some View {
        let pct = min(max(jsonDouble(obj, "utilization"), 0), 1)
        let resets = jsonDouble(obj, "resets_at")
        VStack(alignment: .leading, spacing: 6) {
            HStack {
                Text(title).font(.headline)
                Spacer()
                Text("\(Int((pct * 100).rounded()))%")
                    .font(.subheadline.monospacedDigit())
                    .foregroundStyle(pct >= 0.85 ? .red : .secondary)
            }
            ProgressView(value: pct, total: 1.0)
                .tint(pct >= 0.85 ? .red : model.theme.accent)
            if resets > 0 {
                Text("Resets \(shortClock(resets))")
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }
        }
        .padding(.vertical, 4)
    }
}

/// Lists active watch rules and webhooks with one-tap URL copy and removal.
struct WatchesView: View {
    @Bindable var model: Model

    var body: some View {
        List {
            if model.watches.isEmpty {
                ContentUnavailableView("No watches or webhooks", systemImage: "bell.badge")
            } else {
                ForEach(model.watches) { rule in
                    VStack(alignment: .leading, spacing: 6) {
                        HStack {
                            Text(rule.title.isEmpty ? rule.trigger : rule.title).font(.headline)
                            Spacer()
                            Text(rule.trigger)
                                .font(.caption2)
                                .padding(.horizontal, 6)
                                .padding(.vertical, 2)
                                .background(Color(.secondarySystemBackground))
                                .clipShape(Capsule())
                        }
                        if !rule.target.isEmpty {
                            Text(rule.target)
                                .font(.caption.monospaced())
                                .foregroundStyle(.secondary)
                        }
                        if !rule.url.isEmpty {
                            HStack {
                                Text(rule.url)
                                    .font(.caption2.monospaced())
                                    .foregroundStyle(.secondary)
                                    .lineLimit(1)
                                Spacer()
                                Button {
                                    UIPasteboard.general.string = rule.url
                                } label: {
                                    Label("Copy URL", systemImage: "doc.on.doc")
                                        .labelStyle(.iconOnly)
                                }
                                .buttonStyle(.borderless)
                            }
                        }
                    }
                    .swipeActions {
                        Button("Remove", role: .destructive) {
                            model.removeWatch(rule.id)
                        }
                    }
                }
            }
        }
        .refreshable { model.refreshWatches() }
        .task { model.refreshWatches() }
    }
}

/// Native Settings: Theme picker, stored Secrets, gzipped JSONL data export, and account lock/unpair.
struct SettingsView: View {
    @Bindable var model: Model
    @State private var exporting = false
    @State private var exportURL: URL?

    var body: some View {
        List {
            Section("Server") {
                LabeledContent("Address", value: Server.shown(model.server))
                if !model.name.isEmpty {
                    LabeledContent("Device", value: model.name)
                }
                if !model.harness.isEmpty {
                    LabeledContent("Harness", value: model.harness)
                }
            }

            Section("Theme") {
                Picker("Color theme", selection: $model.themeId) {
                    ForEach(SeimeiTheme.all, id: \.id) { t in
                        Text(t.name).tag(t.id)
                    }
                }
            }

            Section("Secrets") {
                if model.secrets.isEmpty {
                    Text("No saved secrets").foregroundStyle(.secondary)
                } else {
                    ForEach(model.secrets) { secret in
                        VStack(alignment: .leading, spacing: 2) {
                            Text(secret.label).font(.subheadline.weight(.medium))
                            Text(secret.name).font(.caption.monospaced()).foregroundStyle(.secondary)
                        }
                        .swipeActions {
                            Button("Delete", role: .destructive) {
                                model.deleteSecret(secret.name)
                            }
                        }
                    }
                }
            }

            Section("Data") {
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
                        Spacer()
                        if exporting { ProgressView().controlSize(.small) }
                    }
                }
                .disabled(exporting)
            }

            Section {
                Button("Lock now") { model.lock() }
                Button("Unpair this iPhone", role: .destructive) { model.unpair() }
            }
        }
        .task { model.refreshSecrets() }
        .sheet(isPresented: Binding(get: { exportURL != nil }, set: { if !$0 { exportURL = nil } })) {
            if let url = exportURL {
                ShareSheet(items: [url])
            }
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
