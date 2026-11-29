import SeimeiKit
import SwiftUI

/// Lists side threads in Android-styled `t.container` cards with a floating Liquid Glass `+` button.
struct ThreadsView: View {
    @Bindable var model: Model
    @Environment(\.tokens) private var t
    @State private var newPrompt = ""
    @State private var creating = false

    var body: some View {
        let active = model.threads.filter { !$0.archived }
        ZStack(alignment: .bottomTrailing) {
            ScrollView {
                LazyVStack(spacing: 10) {
                    if active.isEmpty {
                        Text("No side threads yet")
                            .font(.system(size: 14))
                            .foregroundStyle(t.text3)
                            .padding(.top, 48)
                    } else {
                        ForEach(active) { thread in
                            NavigationLink(destination: ThreadDetailView(thread: thread, model: model)) {
                                HStack {
                                    VStack(alignment: .leading, spacing: 4) {
                                        Text(thread.name)
                                            .font(.system(size: 16, weight: .semibold))
                                            .foregroundStyle(t.text)
                                        if !thread.model.isEmpty {
                                            Text(thread.model)
                                                .font(.caption)
                                                .foregroundStyle(t.text3)
                                        }
                                    }
                                    Spacer()
                                    if thread.busy {
                                        ProgressView().controlSize(.small).tint(t.primary)
                                    } else if thread.unread {
                                        Circle().fill(t.primary).frame(width: 9, height: 9)
                                    }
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

            Button {
                creating = true
            } label: {
                Image(systemName: "plus")
                    .font(.system(size: 20, weight: .semibold))
                    .foregroundStyle(t.onPrimary)
                    .frame(width: 56, height: 56)
                    .background(t.primary, in: RoundedRectangle(cornerRadius: 16))
                    .shadow(color: .black.opacity(0.25), radius: 8, y: 4)
            }
            .buttonStyle(.plain)
            .padding(20)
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
                TextField("Reply in thread", text: $draft, axis: .vertical)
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
                        _ = try? await model.api.post("api/threads/\(Api.escape(thread.id))/send", ["text": text])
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
        .navigationTitle(thread.name)
        .toolbar(.visible, for: .navigationBar)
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
