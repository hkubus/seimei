import SeimeiKit
import SwiftUI

/// Lists active side threads with live working/unread status and a floating `+` button.
struct ThreadsView: View {
    @Bindable var model: Model
    @Environment(\.tokens) private var t
    @State private var newPrompt = ""
    @State private var creating = false

    private var active: [ThreadInfo] {
        model.threads.filter { !$0.archived }
    }

    var body: some View {
        ZStack(alignment: .bottomTrailing) {
            threadList
            newThreadButton
        }
        .task {
            await model.refreshThreads()
        }
        .alert("New side thread", isPresented: $creating) {
            TextField("Question or topic", text: $newPrompt)
            Button("Cancel", role: .cancel) { newPrompt = "" }
            Button("Start") {
                let text = newPrompt.trimmingCharacters(in: .whitespacesAndNewlines)
                newPrompt = ""
                guard !text.isEmpty else { return }
                Task {
                    if let created = await model.createThread(text: text) {
                        withAnimation(Motion.spring) {
                            model.navPath.append(.thread(created.id))
                        }
                    }
                }
            }
        }
    }

    private var threadList: some View {
        ScrollView {
            LazyVStack(spacing: 10) {
                if active.isEmpty {
                    Text("No side threads yet")
                        .font(.system(size: 14))
                        .foregroundStyle(t.text3)
                        .padding(.top, 48)
                } else {
                    ForEach(active) { thread in
                        NavigationLink(value: DetailRoute.thread(thread.id)) {
                            threadCard(thread)
                        }
                        .buttonStyle(.plain)
                    }
                }
            }
            .padding(16)
            .animation(Motion.spring, value: active)
        }
        .background(t.surface)
        .refreshable {
            await model.refreshThreads()
        }
    }

    private func threadCard(_ thread: ThreadInfo) -> some View {
        let subtitle = thread.busy
            ? (thread.doing.isEmpty ? "Working..." : thread.doing)
            : (thread.last.isEmpty ? thread.model : thread.last)

        return HStack(spacing: 12) {
            VStack(alignment: .leading, spacing: 4) {
                Text(thread.name)
                    .font(.system(size: 16, weight: .semibold))
                    .foregroundStyle(t.text)
                    .lineLimit(1)
                if !subtitle.isEmpty {
                    Text(subtitle)
                        .font(.system(size: 13))
                        .foregroundStyle(thread.busy ? t.primary : t.text2)
                        .lineLimit(2)
                }
                if !thread.model.isEmpty && subtitle != thread.model {
                    Text(thread.model)
                        .font(.caption2)
                        .foregroundStyle(t.text3)
                }
            }
            Spacer(minLength: 8)
            if thread.busy {
                ProgressView().controlSize(.small).tint(t.primary)
            } else if thread.unreadCount > 0 {
                Text("\(thread.unreadCount)")
                    .font(.caption2.weight(.semibold).monospacedDigit())
                    .foregroundStyle(t.onPrimary)
                    .padding(.horizontal, 7)
                    .padding(.vertical, 3)
                    .background(t.primary, in: Capsule())
            }
        }
        .padding(14)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(t.container, in: RoundedRectangle(cornerRadius: 16, style: .continuous))
        .contentShape(RoundedRectangle(cornerRadius: 16, style: .continuous))
    }

    private var newThreadButton: some View {
        Button {
            creating = true
        } label: {
            Image(systemName: "plus")
                .font(.system(size: 20, weight: .semibold))
                .foregroundStyle(t.onPrimary)
                .frame(width: 56, height: 56)
                .background(t.primary, in: RoundedRectangle(cornerRadius: 16, style: .continuous))
                .shadow(color: .black.opacity(0.25), radius: 8, y: 4)
        }
        .buttonStyle(.plain)
        .padding(20)
        .accessibilityLabel("New side thread")
    }
}

/// Live streaming view of a single side thread, updated in real time by SSE `"w"` and `"threads"` events.
struct ThreadDetailView: View {
    let threadId: String
    @Bindable var model: Model
    @Environment(\.tokens) private var t

    @State private var draft = ""

    private var thread: ThreadInfo? {
        model.thread(id: threadId)
    }

    private var isActiveDetail: Bool {
        model.detailKind == "thread" && model.detailId == threadId
    }

    private var items: [ChatItem] {
        isActiveDetail ? model.detailItems : []
    }

    private var pending: [PendingMessage] {
        isActiveDetail ? model.detailPending : []
    }

    private var isLoading: Bool {
        !isActiveDetail || (model.detailLoading && items.isEmpty)
    }

    private var isBusy: Bool {
        thread?.busy ?? false
    }

    private var canSend: Bool {
        !draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }

    var body: some View {
        ScrollViewReader { proxy in
            transcriptScroll(proxy: proxy)
                .safeAreaInset(edge: .bottom, spacing: 0) {
                    composer
                }
        }
        .navigationTitle(thread?.name ?? "Side thread")
        .navigationBarTitleDisplayMode(.inline)
        .toolbar(.visible, for: .navigationBar)
        .toolbar {
            if isBusy {
                ToolbarItem(placement: .topBarTrailing) {
                    Button("Stop", role: .destructive) {
                        model.stopDetail(kind: "thread", id: threadId)
                    }
                }
            }
        }
        .task(id: threadId) {
            await model.openDetail(kind: "thread", id: threadId)
        }
        .onDisappear {
            model.closeDetail(id: threadId)
        }
    }

    private func transcriptScroll(proxy: ScrollViewProxy) -> some View {
        ScrollView {
            if isLoading {
                ProgressView()
                    .tint(t.primary)
                    .frame(maxWidth: .infinity)
                    .padding(.top, 48)
            } else {
                LazyVStack(alignment: .leading, spacing: 12) {
                    ForEach(items) { item in
                        ChatRowView(item: item, model: model, lane: "c")
                            .id(item.id)
                    }

                    ForEach(pending) { msg in
                        pendingBubble(msg)
                    }

                    if isBusy {
                        workingRow
                    }

                    Color.clear.frame(height: 8).id("bottom")
                }
                .padding(.horizontal, 16)
                .padding(.vertical, 12)
            }
        }
        .defaultScrollAnchor(.bottom)
        .scrollDismissesKeyboard(.interactively)
        .background(t.surface)
        .onChange(of: items.last?.id) { oldId, newId in
            guard newId != nil else { return }
            if oldId == nil {
                proxy.scrollTo("bottom", anchor: .bottom)
            } else {
                withAnimation(Motion.spring) {
                    proxy.scrollTo("bottom", anchor: .bottom)
                }
            }
        }
        .onChange(of: pending.count) { oldCount, newCount in
            guard newCount > oldCount else { return }
            withAnimation(Motion.spring) {
                proxy.scrollTo("bottom", anchor: .bottom)
            }
        }
        .onChange(of: isBusy) { _, busy in
            guard busy else { return }
            withAnimation(Motion.spring) {
                proxy.scrollTo("bottom", anchor: .bottom)
            }
        }
    }

    private func pendingBubble(_ msg: PendingMessage) -> some View {
        let shape = UnevenRoundedRectangle(
            topLeadingRadius: 20, bottomLeadingRadius: 20,
            bottomTrailingRadius: 6, topTrailingRadius: 20
        )
        return HStack {
            Spacer(minLength: 52)
            VStack(alignment: .trailing, spacing: 4) {
                Text(msg.text)
                    .font(.system(size: 16))
                    .padding(.horizontal, 16)
                    .padding(.vertical, 11)
                    .background(msg.failed ? t.errorContainer : t.primaryContainer.opacity(0.75), in: shape)
                    .foregroundStyle(msg.failed ? t.onErrorContainer : t.onPrimaryContainer)
                if msg.failed {
                    Text("Failed to send")
                        .font(.caption2)
                        .foregroundStyle(t.error)
                }
            }
        }
        .transition(.move(edge: .bottom).combined(with: .opacity))
    }

    private var workingRow: some View {
        let statusText = (thread?.doing.isEmpty == false) ? (thread?.doing ?? "Working...") : "Working..."
        return HStack(spacing: 8) {
            ProgressView().controlSize(.small).tint(t.primary)
            Text(statusText)
                .font(.system(size: 13))
                .foregroundStyle(t.text3)
                .lineLimit(1)
        }
        .padding(.vertical, 4)
        .id("thread-busy")
        .transition(.opacity)
    }

    private var composer: some View {
        HStack(alignment: .bottom, spacing: 8) {
            TextField("Reply in thread", text: $draft, axis: .vertical)
                .lineLimit(1...5)
                .font(.system(size: 16))
                .foregroundStyle(t.text)
                .padding(.horizontal, 16)
                .padding(.vertical, 10)
                .glassSurface(in: RoundedRectangle(cornerRadius: 24, style: .continuous), tint: t.containerHigh)

            Button {
                let text = draft.trimmingCharacters(in: .whitespacesAndNewlines)
                guard !text.isEmpty else { return }
                withAnimation(Motion.snappy) {
                    draft = ""
                }
                model.sendDetailMessage(kind: "thread", id: threadId, text: text)
            } label: {
                Image(systemName: "arrow.up")
                    .font(.system(size: 16, weight: .bold))
                    .foregroundStyle(canSend ? t.onPrimary : t.text3)
                    .frame(width: 40, height: 40)
                    .background(canSend ? t.primary : t.containerHigh, in: Circle())
            }
            .buttonStyle(.plain)
            .disabled(!canSend)
        }
        .glassGroup(spacing: 8)
        .padding(.horizontal, 12)
        .padding(.top, 4)
        .padding(.bottom, 8)
        .animation(Motion.snappy, value: canSend)
    }
}
