import SeimeiKit
import SwiftUI

/// Lists active and finished shikigami in `t.container` cards.
struct AgentsView: View {
    @Bindable var model: Model
    @Environment(\.tokens) private var t

    private var active: [WorkerInfo] {
        model.workers.filter { !$0.archived }
    }

    var body: some View {
        ScrollView {
            LazyVStack(spacing: 10) {
                if active.isEmpty {
                    Text("No shikigami yet")
                        .font(.system(size: 14))
                        .foregroundStyle(t.text3)
                        .padding(.top, 48)
                } else {
                    ForEach(active) { worker in
                        NavigationLink(value: DetailRoute.worker(worker.id)) {
                            workerCard(worker)
                        }
                        .buttonStyle(.plain)
                    }
                }
            }
            .padding(16)
            .animation(Motion.spring, value: active)
        }
        .background(t.surface)
    }

    private func workerCard(_ worker: WorkerInfo) -> some View {
        let subtitle = (worker.state == "running" && !worker.doing.isEmpty) ? worker.doing : worker.summary
        return VStack(alignment: .leading, spacing: 6) {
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
            if !subtitle.isEmpty {
                Text(subtitle)
                    .font(.system(size: 14))
                    .foregroundStyle(worker.state == "running" && !worker.doing.isEmpty ? t.primary : t.text2)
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
        .background(t.container, in: RoundedRectangle(cornerRadius: 16, style: .continuous))
        .contentShape(RoundedRectangle(cornerRadius: 16, style: .continuous))
    }
}

/// Live transcript and controls for one shikigami worker, updated in real time by SSE `"w"` events.
struct WorkerDetailView: View {
    let workerId: String
    @Bindable var model: Model
    @Environment(\.tokens) private var t

    @State private var draft = ""

    private var worker: WorkerInfo? {
        model.worker(id: workerId)
    }

    private var isActiveDetail: Bool {
        model.detailKind == "worker" && model.detailId == workerId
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

    private var isRunning: Bool {
        worker?.state == "running"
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
        .navigationTitle(worker?.name ?? "Agent")
        .navigationBarTitleDisplayMode(.inline)
        .toolbar(.visible, for: .navigationBar)
        .toolbar {
            if isRunning {
                ToolbarItem(placement: .topBarTrailing) {
                    Button("Stop", role: .destructive) {
                        model.stopDetail(kind: "worker", id: workerId)
                    }
                }
            }
        }
        .task(id: workerId) {
            await model.openDetail(kind: "worker", id: workerId)
        }
        .onDisappear {
            model.closeDetail(id: workerId)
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

                    if isRunning {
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
        .onChange(of: isRunning) { _, running in
            guard running else { return }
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
        let statusText = (worker?.doing.isEmpty == false) ? (worker?.doing ?? "Working...") : "Working..."
        return HStack(spacing: 8) {
            ProgressView().controlSize(.small).tint(t.primary)
            Text(statusText)
                .font(.system(size: 13))
                .foregroundStyle(t.text3)
                .lineLimit(1)
        }
        .padding(.vertical, 4)
        .id("worker-busy")
        .transition(.opacity)
    }

    private var composer: some View {
        let name = worker?.name ?? "agent"
        return HStack(alignment: .bottom, spacing: 8) {
            TextField("Message \(name)", text: $draft, axis: .vertical)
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
                model.sendDetailMessage(kind: "worker", id: workerId, text: text)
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
