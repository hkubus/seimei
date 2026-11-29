import SeimeiKit
import SwiftUI

/// Lists active and finished shikigami in Android-styled `t.container` cards.
struct AgentsView: View {
    @Bindable var model: Model
    @Environment(\.tokens) private var t

    var body: some View {
        let active = model.workers.filter { !$0.archived }
        ScrollView {
            LazyVStack(spacing: 10) {
                if active.isEmpty {
                    Text("No shikigami yet")
                        .font(.system(size: 14))
                        .foregroundStyle(t.text3)
                        .padding(.top, 48)
                } else {
                    ForEach(active) { worker in
                        NavigationLink(destination: WorkerDetailView(worker: worker, model: model)) {
                            VStack(alignment: .leading, spacing: 6) {
                                HStack {
                                    Text(worker.name)
                                        .font(.system(size: 16, weight: .semibold))
                                        .foregroundStyle(t.text)
                                    Spacer()
                                    Text(worker.state)
                                        .font(.caption.weight(.semibold))
                                        .foregroundStyle(worker.state == "running" ? t.onPrimary : t.text2)
                                        .padding(.horizontal, 8)
                                        .padding(.vertical, 3)
                                        .background(worker.state == "running" ? t.primary : t.containerHigh, in: Capsule())
                                }
                                if !worker.summary.isEmpty {
                                    Text(worker.summary)
                                        .font(.system(size: 14))
                                        .foregroundStyle(t.text2)
                                        .lineLimit(2)
                                }
                                HStack(spacing: 8) {
                                    if !worker.model.isEmpty { Text(worker.model) }
                                    if !worker.cwd.isEmpty { Text(worker.cwd).lineLimit(1) }
                                }
                                .font(.caption2)
                                .foregroundStyle(t.text3)
                            }
                            .padding(14)
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .background(t.container, in: RoundedRectangle(cornerRadius: 16))
                        }
                        .buttonStyle(.plain)
                    }
                }
            }
            .padding(16)
        }
        .background(t.surface)
    }
}

/// Live transcript and controls for one shikigami worker.
struct WorkerDetailView: View {
    let worker: WorkerInfo
    @Bindable var model: Model
    @Environment(\.tokens) private var t

    @State private var items: [ChatItem] = []
    @State private var draft = ""
    @State private var loading = true

    var body: some View {
        ScrollView {
            if loading {
                ProgressView().tint(t.primary).padding(.top, 48)
            } else {
                LazyVStack(alignment: .leading, spacing: 12) {
                    ForEach(items) { item in
                        ChatRowView(item: item, model: model, lane: "c")
                    }
                }
                .padding(16)
            }
        }
        .background(t.surface)
        .edgeBar(.bottom, fallback: t.surface) {
            HStack(spacing: 8) {
                TextField("Message \(worker.name)", text: $draft, axis: .vertical)
                    .lineLimit(1...4)
                    .font(.system(size: 16))
                    .foregroundStyle(t.text)
                    .padding(.horizontal, 16)
                    .padding(.vertical, 10)
                    .glassSurface(in: RoundedRectangle(cornerRadius: 24), tint: t.containerHigh)
                Button {
                    let text = draft.trimmingCharacters(in: .whitespacesAndNewlines)
                    guard !text.isEmpty else { return }
                    draft = ""
                    Task {
                        _ = try? await model.api.post("api/workers/\(Api.escape(worker.id))/send", ["text": text])
                        await load()
                    }
                } label: {
                    let ready = !draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
                    Image(systemName: "arrow.up")
                        .font(.system(size: 16, weight: .bold))
                        .foregroundStyle(ready ? t.onPrimary : t.text3)
                        .frame(width: 40, height: 40)
                        .background(ready ? t.primary : t.containerHigh, in: Circle())
                }
                .buttonStyle(.plain)
                .disabled(draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
            }
            .glassGroup(spacing: 8)
            .padding(.horizontal, 12)
            .padding(.vertical, 8)
        }
        .navigationTitle(worker.name)
        .toolbar(.visible, for: .navigationBar)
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
