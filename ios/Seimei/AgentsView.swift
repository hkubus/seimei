import SeimeiKit
import SwiftUI

/// Lists active and finished shikigami and opens their live transcript.
struct AgentsView: View {
    @Bindable var model: Model

    var body: some View {
        let active = model.workers.filter { !$0.archived }
        List {
            if active.isEmpty {
                ContentUnavailableView("No shikigami", systemImage: "cpu", description: Text("Workers summoned by seimei show here."))
            } else {
                ForEach(active) { worker in
                    NavigationLink(destination: WorkerDetailView(worker: worker, model: model)) {
                        VStack(alignment: .leading, spacing: 4) {
                            HStack {
                                Text(worker.name).font(.headline)
                                Spacer()
                                Text(worker.state)
                                    .font(.caption.weight(.medium))
                                    .foregroundStyle(worker.state == "running" ? model.theme.accent : .secondary)
                            }
                            if !worker.summary.isEmpty {
                                Text(worker.summary)
                                    .font(.footnote)
                                    .foregroundStyle(.secondary)
                                    .lineLimit(2)
                            }
                            HStack(spacing: 8) {
                                if !worker.model.isEmpty { Text(worker.model) }
                                if !worker.cwd.isEmpty { Text(worker.cwd).lineLimit(1) }
                            }
                            .font(.caption2)
                            .foregroundStyle(.tertiary)
                        }
                        .padding(.vertical, 2)
                    }
                }
            }
        }
    }
}

/// Live transcript and controls for one shikigami worker.
struct WorkerDetailView: View {
    let worker: WorkerInfo
    @Bindable var model: Model

    @State private var items: [ChatItem] = []
    @State private var draft = ""
    @State private var loading = true

    var body: some View {
        VStack(spacing: 0) {
            if loading {
                ProgressView().frame(maxWidth: .infinity, maxHeight: .infinity)
            } else {
                ScrollView {
                    LazyVStack(alignment: .leading, spacing: 10) {
                        ForEach(items) { item in
                            ChatRowView(item: item, model: model, lane: "c")
                        }
                    }
                    .padding(14)
                }
            }
            Divider()
            HStack(spacing: 8) {
                TextField("Message \(worker.name)", text: $draft, axis: .vertical)
                    .lineLimit(1...4)
                    .padding(.horizontal, 12)
                    .padding(.vertical, 8)
                    .background(Color(.secondarySystemBackground))
                    .clipShape(RoundedRectangle(cornerRadius: 18))
                Button {
                    let text = draft.trimmingCharacters(in: .whitespacesAndNewlines)
                    guard !text.isEmpty else { return }
                    draft = ""
                    Task {
                        _ = try? await model.api.post("api/workers/\(Api.escape(worker.id))/send", ["text": text])
                        await load()
                    }
                } label: {
                    Image(systemName: "arrow.up.circle.fill").font(.title2)
                }
                .disabled(draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
            }
            .padding(.horizontal, 12)
            .padding(.vertical, 8)
        }
        .navigationTitle(worker.name)
        .toolbar {
            if worker.state == "running" {
                ToolbarItem(placement: .topBarTrailing) {
                    Button("Stop", role: .destructive) {
                        Task { _ = try? await model.api.post("api/workers/\(Api.escape(worker.id))/stop") }
                    }
                }
            }
        }
        .task(id: worker.id) {
            await load()
        }
    }

    private func load() async {
        loading = true
        defer { loading = false }
        if let r = try? await model.api.get("api/workers/\(Api.escape(worker.id))"),
           let evs = r["events"] as? [[String: Any]] {
            let log = ChatLog(lane: "c")
            for ev in evs { log.add(ev) }
            items = log.items
        }
    }
}
