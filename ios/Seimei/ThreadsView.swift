import SeimeiKit
import SwiftUI

/// Lists side threads and lets the user open or start a new one.
struct ThreadsView: View {
    @Bindable var model: Model
    @State private var newPrompt = ""
    @State private var creating = false

    var body: some View {
        let active = model.threads.filter { !$0.archived }
        List {
            if active.isEmpty {
                ContentUnavailableView("No side threads", systemImage: "text.bubble", description: Text("Start a read-only side thread to look something up."))
            } else {
                ForEach(active) { thread in
                    NavigationLink(destination: ThreadDetailView(thread: thread, model: model)) {
                        HStack {
                            VStack(alignment: .leading, spacing: 3) {
                                Text(thread.name).font(.headline)
                                if !thread.model.isEmpty {
                                    Text(thread.model).font(.caption).foregroundStyle(.secondary)
                                }
                            }
                            Spacer()
                            if thread.busy {
                                ProgressView().controlSize(.small)
                            } else if thread.unread {
                                Circle().fill(model.theme.accent).frame(width: 8, height: 8)
                            }
                        }
                    }
                }
            }
        }
        .toolbar {
            ToolbarItem(placement: .topBarTrailing) {
                Button {
                    creating = true
                } label: {
                    Image(systemName: "plus")
                }
            }
        }
        .alert("New side thread", isPresented: $creating) {
            TextField("Question or topic", text: $newPrompt)
            Button("Cancel", role: .cancel) { newPrompt = "" }
            Button("Start") {
                let text = newPrompt.trimmingCharacters(in: .whitespacesAndNewlines)
                newPrompt = ""
                guard !text.isEmpty else { return }
                Task { _ = try? await model.api.post("api/threads", ["text": text]) }
            }
        }
    }
}

/// Live view of a single side thread.
struct ThreadDetailView: View {
    let thread: ThreadInfo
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
                TextField("Reply in thread", text: $draft, axis: .vertical)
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
                        _ = try? await model.api.post("api/threads/\(Api.escape(thread.id))/send", ["text": text])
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
        .navigationTitle(thread.name)
        .task(id: thread.id) {
            _ = try? await model.api.post("api/threads/\(Api.escape(thread.id))/seen")
            await load()
        }
    }

    private func load() async {
        loading = true
        defer { loading = false }
        if let r = try? await model.api.get("api/threads/\(Api.escape(thread.id))"),
           let evs = r["events"] as? [[String: Any]] {
            let log = ChatLog(lane: "c")
            for ev in evs { log.add(ev) }
            items = log.items
        }
    }
}
