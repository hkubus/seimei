import PhotosUI
import SeimeiKit
import SwiftUI
import UIKit
import UniformTypeIdentifiers

/// Native chat and trajectory feed anchored to the bottom, matching Android's ChatUi with Liquid Glass controls.
struct ChatView: View {
    @Bindable var model: Model
    let lane: String
    @Environment(\.tokens) private var t
    @Environment(\.scenePhase) private var scenePhase

    // Non-observed visibility tracker so normal scrolling never invalidates ChatView.body.
    private final class VisibleRowsTracker {
        var visibleKeys: Set<String> = []
    }

    @State private var pickingPhotos = false
    @State private var selectedPhotos: [PhotosPickerItem] = []
    @State private var pickingFile = false
    @State private var pinTracker = BottomPinTracker(pinned: true)
    @State private var isPinned = true
    @State private var pingState = OffscreenPingState()
    @State private var visibility = VisibleRowsTracker()
    @State private var settleTask: Task<Void, Never>?
    @State private var scrollViewHolder = ScrollViewHolder()
    @State private var lightboxFile: String?
    @State private var downloadShareURL: URL?
    @State private var composerHeight: CGFloat = 68

    private var items: [ChatItem] {
        lane == "t" ? model.trajectoryItems : model.chatItems
    }

    private var bottomSignature: String {
        let last = items.last
        let hasTrace: Bool
        if case .msg(_, _, _, _, _, _, _, _, _, _, _, _, _, let trace, _) = last {
            hasTrace = trace != nil
        } else {
            hasTrace = false
        }
        return "\(items.count):\(last?.id ?? ""):\(hasTrace)"
    }

    var body: some View {
        ScrollViewReader { proxy in
            messageScroll(proxy: proxy)
                .safeAreaInset(edge: .bottom, spacing: 0) {
                    if lane == "c" || lane == "t" {
                        ChatComposerView(
                            model: model,
                            lane: lane,
                            pickingPhotos: $pickingPhotos,
                            pickingFile: $pickingFile
                        )
                        .background {
                            GeometryReader { geo in
                                Color.clear
                                    .onAppear { updateComposerHeight(geo.size.height) }
                                    .onChange(of: geo.size.height) { _, h in updateComposerHeight(h) }
                            }
                        }
                    }
                }
                .overlay(alignment: .bottomTrailing) {
                    ZStack {
                        if !isPinned && !items.isEmpty {
                            latestButton(proxy: proxy)
                                .transition(.scale(scale: 0.85).combined(with: .opacity))
                        }
                    }
                    .padding(.trailing, 16)
                    .padding(.bottom, max(64, composerHeight + 12))
                    .animation(Motion.snappy, value: isPinned)
                }
                .overlay(alignment: .top) {
                    ZStack {
                        if lane == "c" && !pingState.isEmpty {
                            offscreenPingPill
                                .transition(.move(edge: .top).combined(with: .opacity))
                        }
                    }
                    .padding(.top, 10)
                    .animation(Motion.snappy, value: pingState)
                }
        }
        .photosPicker(isPresented: $pickingPhotos, selection: $selectedPhotos, maxSelectionCount: 4, matching: .images)
        .fileImporter(isPresented: $pickingFile, allowedContentTypes: [.data, .item]) { result in
            handleFileImport(result)
        }
        .onChange(of: selectedPhotos) { _, picked in
            handlePhotoSelection(picked)
        }
        .fullScreenCover(isPresented: Binding(get: { lightboxFile != nil }, set: { if !$0 { lightboxFile = nil } })) {
            if let file = lightboxFile {
                ImageLightboxView(file: file, model: model) { lightboxFile = nil }
            }
        }
        .sheet(isPresented: Binding(get: { downloadShareURL != nil }, set: { if !$0 { downloadShareURL = nil } })) {
            if let url = downloadShareURL {
                ShareSheet(items: [url])
            }
        }
        .onDisappear {
            settleTask?.cancel()
            settleTask = nil
            visibility.visibleKeys.removeAll()
        }
    }

    private func updateComposerHeight(_ height: CGFloat) {
        guard height > 0 else { return }
        if abs(composerHeight - height) > 0.5 {
            composerHeight = height
        }
        if model.chatLane == lane && abs(model.composerHeight - height) > 0.5 {
            model.composerHeight = height
        }
    }

    private func scrollToBottom(proxy: ScrollViewProxy, animated: Bool) {
        if let scrollView = scrollViewHolder.scrollView,
           scrollView.bounds.height > 0,
           scrollView.contentSize.height > 0 {
            let insets = scrollView.adjustedContentInset
            let minY = -insets.top
            let maxY = max(minY, scrollView.contentSize.height + insets.bottom - scrollView.bounds.height)
            let currentY = scrollView.contentOffset.y
            // Stop active deceleration or top overscroll before jumping so UIKit does not cancel the scroll.
            if scrollView.isDecelerating || currentY < minY {
                scrollView.setContentOffset(
                    CGPoint(x: scrollView.contentOffset.x, y: max(minY, currentY)),
                    animated: false
                )
            }
            if animated {
                if Double(maxY - scrollView.contentOffset.y) > BottomPinState.repinThreshold {
                    scrollView.setContentOffset(CGPoint(x: scrollView.contentOffset.x, y: maxY), animated: true)
                    return
                }
            } else {
                if abs(maxY - scrollView.contentOffset.y) > 1 {
                    scrollView.setContentOffset(CGPoint(x: scrollView.contentOffset.x, y: maxY), animated: false)
                }
                proxy.scrollTo("bottom", anchor: .bottom)
                return
            }
        }
        if animated {
            withAnimation(Motion.spring) {
                if let lastId = items.last?.id {
                    proxy.scrollTo(lastId, anchor: .bottom)
                }
                proxy.scrollTo("bottom", anchor: .bottom)
            }
        } else {
            if let lastId = items.last?.id {
                proxy.scrollTo(lastId, anchor: .bottom)
            }
            proxy.scrollTo("bottom", anchor: .bottom)
        }
    }

    private func pinToBottom(proxy: ScrollViewProxy, animated: Bool, settle: Bool) {
        guard model.gotoItemKey == nil else { return }
        pinTracker.beginPin(now: Date().timeIntervalSinceReferenceDate, settleFor: settle ? 1.0 : 0.25)
        if !isPinned { isPinned = true }
        settleTask?.cancel()
        scrollToBottom(proxy: proxy, animated: animated)
        guard settle else { return }
        settleTask = runBottomSettle(
            proxy: proxy,
            delaysMs: animated ? [340, 180, 240] : [30, 70, 150, 250],
            isPinned: { pinTracker.state.pinned },
            isInteracting: { pinTracker.state.userInteracting },
            isLoadingOlder: { model.loadingOlder },
            needsTick: { !pinTracker.state.hasGeometry || pinTracker.state.lastDistance > BottomPinState.repinThreshold },
            scrollToBottom: { scrollToBottom(proxy: proxy, animated: false) },
            onFinish: {
                guard pinTracker.state.pinned, !pinTracker.state.userInteracting, !model.loadingOlder,
                      pinTracker.state.hasGeometry,
                      pinTracker.state.lastDistance > BottomPinState.reattachThreshold else { return }
                pinTracker.unpin { pinned in
                    if isPinned != pinned { isPinned = pinned }
                }
            }
        )
    }

    /// Newest unsettled approval/asking card above the visible rows, matching web's jumpToLatest.
    /// Returns nil when no such card sits above the viewport, so the button falls back to the bottom.
    private func attentionJumpKey() -> String? {
        guard lane == "c" else { return nil }
        let ordered = items
        guard let minVisible = ordered.firstIndex(where: { visibility.visibleKeys.contains($0.id) }) else { return nil }
        for idx in stride(from: ordered.count - 1, through: 0, by: -1) {
            let item = ordered[idx]
            guard item.isUnsettledAttention else { continue }
            if idx < minVisible { return item.id }
        }
        return nil
    }

    private func latestButton(proxy: ScrollViewProxy) -> some View {
        Button {
            model.gotoItemKey = nil
            if let key = attentionJumpKey() {
                pinTracker.unpin()
                if isPinned { isPinned = false }
                settleTask?.cancel()
                model.jumpToItem(key)
            } else {
                pinToBottom(proxy: proxy, animated: true, settle: true)
            }
        } label: {
            HStack(spacing: 5) {
                Image(systemName: "arrow.down")
                    .font(.system(size: 13, weight: .semibold))
                Text("Latest")
                    .font(.system(size: 13, weight: .semibold))
            }
            .foregroundStyle(t.text)
            .padding(.horizontal, 14)
            .frame(height: 40)
            .glassSurface(in: Capsule(), tint: t.containerHigh, interactive: true)
            .contentShape(Capsule())
        }
        .buttonStyle(.plain)
    }

    private var offscreenPingPill: some View {
        HStack(spacing: 0) {
            Button {
                jumpToOffscreenPing()
            } label: {
                HStack(spacing: 6) {
                    Circle()
                        .fill(t.primary)
                        .frame(width: 6, height: 6)
                        .overlay(
                            Circle()
                                .stroke(t.primary.opacity(0.28), lineWidth: 3)
                        )
                    Image(systemName: "arrow.up")
                        .font(.system(size: 11, weight: .semibold))
                    Text(pingState.label)
                        .font(.system(size: 12.5, weight: .semibold))
                        .lineLimit(1)
                }
                .foregroundStyle(t.text)
                .padding(.leading, 12)
                .padding(.trailing, 8)
                .frame(height: 34)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel("Jump to \(pingState.label)")

            Button {
                withAnimation(Motion.snappy) {
                    pingState.clear()
                }
            } label: {
                Image(systemName: "xmark")
                    .font(.system(size: 10, weight: .semibold))
                    .foregroundStyle(t.text3)
                    .frame(width: 28, height: 34)
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel("Dismiss")
        }
        .padding(.trailing, 4)
        .glassSurface(in: Capsule(), tint: t.containerHigh, interactive: true)
        .shadow(color: Color.black.opacity(0.14), radius: 6, y: 2)
    }

    private func jumpToOffscreenPing() {
        if let key = attentionJumpKey() {
            pinTracker.unpin()
            if isPinned { isPinned = false }
            settleTask?.cancel()
            model.jumpToItem(key)
            return
        }
        var next = pingState
        guard let target = next.popTarget(orderedIds: items.map(\.id)) else { return }
        withAnimation(Motion.snappy) {
            pingState = next
        }
        pinTracker.unpin()
        if isPinned { isPinned = false }
        settleTask?.cancel()
        model.jumpToItem(target.key)
    }

    private func messageScroll(proxy: ScrollViewProxy) -> some View {
        ScrollView {
            LazyVStack(alignment: .leading, spacing: 12) {
                if model.hasOlder {
                    loadOlderButton
                }

                if items.isEmpty && model.pendingMessages.isEmpty && model.awaySince == nil {
                    emptyState
                }

                ForEach(items) { item in
                    ChatRowView(
                        item: item,
                        model: model,
                        lane: lane,
                        flashing: model.flashingItemKey == item.id,
                        allowRunningSpinner: model.dispatcherBusy || model.quickBusy > 0,
                        onOpenImage: { lightboxFile = $0 },
                        onDownloadFile: { downloadFile($0) }
                    )
                    .id(item.id)
                    .onAppear {
                        visibility.visibleKeys.insert(item.id)
                        if lane == "c" && !pingState.isEmpty {
                            var next = pingState
                            if next.markVisible(
                                key: item.id,
                                orderedIds: items.map(\.id),
                                visibleKeys: visibility.visibleKeys
                            ) {
                                withAnimation(Motion.snappy) {
                                    pingState = next
                                }
                            }
                        }
                    }
                    .onDisappear {
                        visibility.visibleKeys.remove(item.id)
                    }
                }

                if lane == "c" {
                    pendingBubbles
                }

                LiveStreamsSection(model: model, lane: lane, lastItemId: items.last?.id, onFallbackScroll: {
                    guard pinTracker.state.pinned, !pinTracker.state.userInteracting, !pinTracker.state.hasGeometry else { return }
                    proxy.scrollTo("bottom", anchor: .bottom)
                })

                if !model.online, let since = model.awaySince {
                    awayCard(since: since)
                }

                Color.clear
                    .frame(height: 1)
                    .id("bottom")
                    .onAppear {
                        if !pinTracker.state.hasGeometry && !pinTracker.state.userInteracting {
                            pinTracker.setPinned(true)
                            if !isPinned { isPinned = true }
                        }
                    }
                    .onDisappear {
                        if !pinTracker.state.hasGeometry && pinTracker.state.userInteracting {
                            pinTracker.setPinned(false)
                            if isPinned { isPinned = false }
                        }
                    }
            }
            .padding(.horizontal, 16)
            .padding(.top, 12)
            .background(alignment: .topLeading) {
                ScrollViewIntrospector(holder: scrollViewHolder)
                    .frame(width: 0, height: 0)
                    .allowsHitTesting(false)
            }
        }
        .defaultScrollAnchor(.bottom)
        .scrollDismissesKeyboard(.interactively)
        .background(t.surfaceLow)
        .trackBottomScroll(
            tracker: pinTracker,
            loadingOlder: model.loadingOlder,
            onPinnedChange: { pinned in
                if isPinned != pinned { isPinned = pinned }
            },
            onUserScrollStart: {
                settleTask?.cancel()
            },
            onRepin: {
                guard pinTracker.state.pinned, !pinTracker.state.userInteracting, !model.loadingOlder, model.gotoItemKey == nil else {
                    return
                }
                scrollToBottom(proxy: proxy, animated: false)
            }
        )
        .onAppear {
            if model.chatLane == lane, let target = model.gotoItemKey {
                model.gotoItemKey = nil
                pinTracker.unpin()
                if isPinned { isPinned = false }
                settleTask?.cancel()
                proxy.scrollTo(target, anchor: .center)
                DispatchQueue.main.async {
                    proxy.scrollTo(target, anchor: .center)
                }
            } else {
                pinToBottom(proxy: proxy, animated: false, settle: true)
            }
        }
        .onChange(of: model.chatLane) { _, activeLane in
            guard activeLane == lane else { return }
            if abs(model.composerHeight - composerHeight) > 0.5 {
                model.composerHeight = composerHeight
            }
            if let target = model.gotoItemKey {
                model.gotoItemKey = nil
                pinTracker.unpin()
                if isPinned { isPinned = false }
                settleTask?.cancel()
                withAnimation(Motion.spring) {
                    proxy.scrollTo(target, anchor: .center)
                }
            }
        }
        .onChange(of: scenePhase) { _, phase in
            if phase == .active && pinTracker.state.pinned && !pinTracker.state.userInteracting && model.gotoItemKey == nil && !items.isEmpty {
                pinToBottom(proxy: proxy, animated: false, settle: true)
            }
        }
        .onChange(of: model.historyGeneration) { _, _ in
            if !pingState.isEmpty { pingState.clear() }
            guard model.gotoItemKey == nil else { return }
            if pinTracker.state.pinned && !pinTracker.state.userInteracting {
                pinToBottom(proxy: proxy, animated: false, settle: true)
            }
        }
        .onChange(of: model.liveRowUpdateBatch) { _, batch in
            guard lane == "c", !batch.updates.isEmpty, !model.loadingOlder else { return }
            let orderedIds = items.map(\.id)
            var next = pingState
            var changed = false
            for update in batch.updates {
                if next.record(
                    key: update.key,
                    kind: update.kind,
                    orderedIds: orderedIds,
                    visibleKeys: visibility.visibleKeys
                ) {
                    changed = true
                }
            }
            if next.prune(orderedIds: orderedIds, visibleKeys: visibility.visibleKeys) {
                changed = true
            }
            if changed {
                withAnimation(Motion.snappy) {
                    pingState = next
                }
            }
        }
        .onChange(of: model.gotoItemKey) { _, target in
            guard model.chatLane == lane, let target else { return }
            model.gotoItemKey = nil
            pinTracker.unpin()
            if isPinned { isPinned = false }
            settleTask?.cancel()
            withAnimation(Motion.spring) {
                proxy.scrollTo(target, anchor: .center)
            }
        }
        .onChange(of: bottomSignature) { oldSig, newSig in
            guard !items.isEmpty, !model.loadingOlder else { return }
            let isOpenApproval: Bool = {
                if case .approval(_, _, _, _, _, _, _, let outcome, _, _, _, _, _, _, _, _) = items.last {
                    return outcome == nil
                }
                return false
            }()
            let wasEmpty = oldSig.hasPrefix("0:")
            let oldLastId = oldSig.split(separator: ":", omittingEmptySubsequences: false).dropFirst().first
            let newLastId = newSig.split(separator: ":", omittingEmptySubsequences: false).dropFirst().first
            if wasEmpty {
                pinToBottom(proxy: proxy, animated: false, settle: true)
            } else if !pinTracker.state.userInteracting && (pinTracker.state.pinned || isOpenApproval) {
                // Non-animated settle when compaction shrinks the list in place; animated when a new row lands.
                pinToBottom(proxy: proxy, animated: oldLastId != newLastId, settle: true)
            }
        }
        .onChange(of: model.pendingMessages.count) { oldCount, newCount in
            guard newCount > oldCount else { return }
            pinToBottom(proxy: proxy, animated: true, settle: true)
        }
        .onChange(of: model.dispatcherBusy) { _, busy in
            guard busy, lane == "c", pinTracker.state.pinned, !pinTracker.state.userInteracting else { return }
            pinToBottom(proxy: proxy, animated: true, settle: false)
        }
        .onChange(of: model.quickBusy) { _, busy in
            guard busy > 0, lane == "c", pinTracker.state.pinned, !pinTracker.state.userInteracting else { return }
            pinToBottom(proxy: proxy, animated: true, settle: false)
        }
    }

    private var emptyState: some View {
        let title: String = {
            if lane == "t" { return "No background activity yet" }
            if let th = model.activeThread { return th.name }
            return "Say hello to \(model.brand)"
        }()
        let subtitle: String = {
            if lane == "t" { return "Worker updates and background turns appear here" }
            if let th = model.activeThread {
                if !th.cwd.isEmpty { return th.cwd }
                if !th.project.isEmpty { return th.project }
                return "Project thread"
            }
            return "Messages, cards, and results show up here"
        }()
        return VStack(spacing: 6) {
            Text(title)
                .font(.system(size: 16, weight: .medium))
                .foregroundStyle(t.text)
            Text(subtitle)
                .font(.system(size: 14))
                .foregroundStyle(t.text3)
                .multilineTextAlignment(.center)
        }
        .frame(maxWidth: .infinity)
        .padding(.vertical, 64)
    }

    private func awayCard(since: Date) -> some View {
        VStack(spacing: 8) {
            Text("Can't reach the server")
                .font(.system(size: 15, weight: .semibold))
                .foregroundStyle(t.text)
            Text("Since \(shortClock(since.timeIntervalSince1970)). Reconnects on its own.")
                .font(.system(size: 13))
                .foregroundStyle(t.text3)
            Button {
                model.retryNow()
            } label: {
                Text("Try now")
                    .font(.system(size: 13, weight: .semibold))
                    .foregroundStyle(t.onTonal)
                    .padding(.horizontal, 16)
                    .frame(minHeight: 36)
                    .background(t.tonal, in: Capsule())
                    .contentShape(Capsule())
            }
            .buttonStyle(.plain)
            .padding(.top, 2)
        }
        .frame(maxWidth: .infinity)
        .padding(16)
        .background(t.container, in: RoundedRectangle(cornerRadius: 20, style: .continuous))
    }

    private var loadOlderButton: some View {
        Button {
            pinTracker.unpin()
            if isPinned { isPinned = false }
            settleTask?.cancel()
            model.loadOlder()
        } label: {
            Group {
                if model.loadingOlder {
                    ProgressView().controlSize(.small).tint(t.primary)
                } else {
                    Text("Load earlier")
                        .font(.system(size: 13, weight: .medium))
                        .foregroundStyle(t.primary)
                }
            }
            .frame(maxWidth: .infinity, minHeight: 40)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
    }

    @ViewBuilder
    private var pendingBubbles: some View {
        ForEach(model.pendingMessages) { pending in
            HStack {
                Spacer(minLength: 44)
                VStack(alignment: .trailing, spacing: 5) {
                    VStack(alignment: .leading, spacing: 6) {
                        if pending.mode == "parallel" || pending.mode == "queue" {
                            Text(pending.mode == "parallel" ? "Alongside" : "Queued")
                                .font(.system(size: 11, weight: .semibold))
                                .foregroundStyle(t.onPrimaryContainer)
                                .padding(.horizontal, 8)
                                .padding(.vertical, 2)
                                .background(t.onPrimaryContainer.opacity(0.14), in: Capsule())
                        }
                        if let reply = pending.reply {
                            HStack(spacing: 5) {
                                Image(systemName: "arrowshape.turn.up.left").font(.system(size: 11))
                                Text(anchorText(reply.text)).font(.caption).lineLimit(1)
                            }
                            .foregroundStyle(t.onPrimaryContainer.opacity(0.8))
                            .padding(.horizontal, 8)
                            .padding(.vertical, 4)
                            .background(t.onPrimaryContainer.opacity(0.12), in: RoundedRectangle(cornerRadius: 8))
                        }
                        if !pending.imageData.isEmpty {
                            HStack(spacing: 6) {
                                ForEach(Array(pending.imageData.enumerated()), id: \.offset) { _, data in
                                    if let ui = model.thumbnailImage(for: data) {
                                        Image(uiImage: ui)
                                            .resizable()
                                            .scaledToFill()
                                            .frame(width: 64, height: 64)
                                            .clipShape(RoundedRectangle(cornerRadius: 10, style: .continuous))
                                    }
                                }
                            }
                        }
                        ForEach(pending.fileNames, id: \.self) { fname in
                            HStack(spacing: 6) {
                                Image(systemName: "doc").font(.caption)
                                Text(fname).font(.caption).lineLimit(1)
                            }
                            .foregroundStyle(t.onPrimaryContainer)
                            .padding(.horizontal, 8)
                            .padding(.vertical, 4)
                            .background(t.onPrimaryContainer.opacity(0.14), in: Capsule())
                        }
                        if !pending.text.isEmpty {
                            Text(pending.text)
                                .font(.callout)
                                .foregroundStyle(pending.failed ? t.onErrorContainer : t.onPrimaryContainer)
                        }
                    }
                    .padding(.horizontal, 16)
                    .padding(.vertical, 11)
                    .background(
                        pending.failed ? t.errorContainer : t.primaryContainer.opacity(0.62),
                        in: userBubbleShape
                    )
                    .overlay(
                        userBubbleShape.stroke(pending.failed ? t.error : Color.clear, lineWidth: 1.5)
                    )
                    .onTapGesture {
                        if pending.failed { model.retryPending(pending) }
                    }

                    if pending.failed {
                        HStack(spacing: 4) {
                            Button {
                                model.retryPending(pending)
                            } label: {
                                Text("Retry")
                                    .font(.caption.weight(.semibold))
                                    .foregroundStyle(t.primary)
                                    .padding(.horizontal, 8)
                                    .frame(minHeight: 36)
                                    .contentShape(Rectangle())
                            }
                            .buttonStyle(.plain)
                            Button {
                                model.dismissPending(pending.id)
                            } label: {
                                Text("Dismiss")
                                    .font(.caption)
                                    .foregroundStyle(t.text3)
                                    .padding(.horizontal, 8)
                                    .frame(minHeight: 36)
                                    .contentShape(Rectangle())
                            }
                            .buttonStyle(.plain)
                        }
                    }
                }
            }
            .transition(.move(edge: .bottom).combined(with: .opacity))
        }
    }

    private var userBubbleShape: UnevenRoundedRectangle {
        UnevenRoundedRectangle(
            topLeadingRadius: 20, bottomLeadingRadius: 20,
            bottomTrailingRadius: 4, topTrailingRadius: 20,
            style: .continuous
        )
    }

    // MARK: - Attachment Handlers

    private func handlePhotoSelection(_ picked: [PhotosPickerItem]) {
        importPickedPhotos(picked, model: model, count: { model.chatAttachedImages.count }, append: { data in
            model.chatAttachedImages.append(data)
        })
        selectedPhotos = []
    }

    private func handleFileImport(_ result: Result<URL, Error>) {
        importAttachmentFile(result, model: model, count: { model.chatAttachedFiles.count }, append: { name, data in
            model.chatAttachedFiles.append((name: name, data: data))
        })
    }

    private func downloadFile(_ file: FileRef) {
        Task {
            do {
                let url = try await model.downloadUpload(file)
                downloadShareURL = url
            } catch {
                model.showToast("Couldn't download \(file.name)")
            }
        }
    }
}

// MARK: - Attachment Import

/// Caps matching Android's Seimei.kt: 6 images, 10 files, 50 MiB each, checked before bytes load.
let maxAttachedImages = 6
let maxAttachedFiles = 10
let maxAttachmentBytes = 50 * 1024 * 1024

@MainActor
func importPickedPhotos(
    _ picked: [PhotosPickerItem], model: Model, count: @escaping () -> Int, append: @escaping (Data) -> Void
) {
    guard !picked.isEmpty else { return }
    Task {
        for item in picked {
            guard count() < maxAttachedImages else {
                model.showToast("At most \(maxAttachedImages) images per message")
                break
            }
            do {
                guard let data = try await item.loadTransferable(type: Data.self) else { continue }
                guard data.count <= maxAttachmentBytes else {
                    model.showToast("That photo is larger than 50 MB")
                    continue
                }
                append(data)
            } catch {
                model.showToast("Couldn't load that photo")
            }
        }
    }
}

@MainActor
func importAttachmentFile(
    _ result: Result<URL, Error>, model: Model, count: () -> Int, append: @escaping (String, Data) -> Void
) {
    guard case .success(let url) = result else {
        model.showToast("Couldn't import that file")
        return
    }
    guard count() < maxAttachedFiles else {
        model.showToast("At most \(maxAttachedFiles) files per message")
        return
    }
    let ok = url.startAccessingSecurityScopedResource()
    defer { if ok { url.stopAccessingSecurityScopedResource() } }
    var size = 0
    if let values = try? url.resourceValues(forKeys: [.fileSizeKey]) {
        size = values.fileSize ?? 0
    }
    guard size <= maxAttachmentBytes else {
        model.showToast("\(url.lastPathComponent) is larger than 50 MB")
        return
    }
    do {
        let data = try Data(contentsOf: url)
        guard data.count <= maxAttachmentBytes else {
            model.showToast("\(url.lastPathComponent) is larger than 50 MB")
            return
        }
        append(url.lastPathComponent, data)
    } catch {
        model.showToast("Couldn't read \(url.lastPathComponent)")
    }
}

// MARK: - Swipe Left To Reply

/// Shared coordinate space and preferences so horizontally scrollable blocks suppress swipe-to-reply.
enum SwipeToReplySpace {
    static var space: NamedCoordinateSpace { .named("SwipeToReply") }
}

struct HorizontalScrollExclusionKey: PreferenceKey {
    static let defaultValue: [CGRect] = []

    static func reduce(value: inout [CGRect], nextValue: () -> [CGRect]) {
        value.append(contentsOf: nextValue())
    }
}

struct HorizontalScrollActiveKey: PreferenceKey {
    static let defaultValue = false

    static func reduce(value: inout Bool, nextValue: () -> Bool) {
        value = value || nextValue()
    }
}

struct SwipeToReply<Content: View>: View {
    let enabled: Bool
    let onReply: () -> Void
    @ViewBuilder let content: () -> Content
    @Environment(\.tokens) private var t

    private enum DragPhase: Equatable {
        case inactive
        case pulling(CGFloat)
    }

    private enum DragLock {
        case none
        case pulling
        case rejected
    }

    // Non-observed gesture tracker so rejected vertical scrolls never invalidate SwipeToReply.body.
    private final class SwipeTracker {
        var lock: DragLock = .none
        var startLocation: CGPoint?
        var crossed = false
        var excludedRects: [CGRect] = []
        var horizontalScrollActive = false
    }

    @GestureState(resetTransaction: Transaction(animation: Motion.snappy))
    private var phase: DragPhase = .inactive
    @State private var tracker = SwipeTracker()
    private let threshold: CGFloat = 60

    private var dx: CGFloat {
        if case .pulling(let v) = phase { return v }
        return 0
    }

    private func isExcluded(_ point: CGPoint) -> Bool {
        if tracker.horizontalScrollActive { return true }
        return tracker.excludedRects.contains { $0.insetBy(dx: -2, dy: -2).contains(point) }
    }

    var body: some View {
        let stateTracker = tracker
        ZStack(alignment: .trailing) {
            if dx > 4 {
                Image(systemName: "arrowshape.turn.up.left.fill")
                    .font(.system(size: 16, weight: .semibold))
                    .foregroundStyle(t.primary)
                    .opacity(Double(min(1, dx / threshold)))
                    .padding(.trailing, 8)
            }
            content()
                .offset(x: -dx)
        }
        // Simultaneous gesture with direction lock and horizontal-scroll exclusion so vertical scroll, tables, and edge swipes stay unblocked.
        .simultaneousGesture(
            DragGesture(minimumDistance: 24, coordinateSpace: SwipeToReplySpace.space)
                .updating($phase) { value, state, _ in
                    guard enabled else { return }
                    if stateTracker.startLocation != value.startLocation {
                        stateTracker.startLocation = value.startLocation
                        stateTracker.lock = .none
                        stateTracker.crossed = false
                    }
                    if stateTracker.lock == .rejected { return }
                    switch state {
                    case .inactive:
                        if isExcluded(value.startLocation) {
                            stateTracker.lock = .rejected
                            return
                        }
                        let tx = value.translation.width
                        let ty = value.translation.height
                        if tx < 0 && abs(tx) > abs(ty) * 1.4 {
                            stateTracker.lock = .pulling
                            state = .pulling(min(threshold * 1.25, -tx))
                        } else {
                            stateTracker.lock = .rejected
                        }
                    case .pulling:
                        if stateTracker.horizontalScrollActive {
                            stateTracker.lock = .rejected
                            state = .inactive
                            return
                        }
                        state = .pulling(max(0, min(threshold * 1.25, -value.translation.width)))
                    }
                }
                .onChanged { value in
                    guard enabled else { return }
                    if stateTracker.startLocation != value.startLocation {
                        stateTracker.startLocation = value.startLocation
                        stateTracker.lock = .none
                        stateTracker.crossed = false
                    }
                    if stateTracker.lock == .none {
                        if isExcluded(value.startLocation) {
                            stateTracker.lock = .rejected
                            return
                        }
                        let tx = value.translation.width
                        let ty = value.translation.height
                        stateTracker.lock = (tx < 0 && abs(tx) > abs(ty) * 1.4) ? .pulling : .rejected
                    }
                    if stateTracker.horizontalScrollActive {
                        stateTracker.lock = .rejected
                        stateTracker.crossed = false
                        return
                    }
                    guard stateTracker.lock == .pulling else { return }
                    let pulled = min(threshold * 1.25, max(0, -value.translation.width))
                    if pulled >= threshold && !stateTracker.crossed {
                        stateTracker.crossed = true
                        UIImpactFeedbackGenerator(style: .light).impactOccurred()
                    }
                }
                .onEnded { value in
                    let shouldReply = stateTracker.lock == .pulling && stateTracker.crossed && !stateTracker.horizontalScrollActive
                        && -value.translation.width >= threshold * 0.8
                    stateTracker.lock = .none
                    stateTracker.startLocation = nil
                    stateTracker.crossed = false
                    if shouldReply { onReply() }
                },
            including: enabled ? .all : .subviews
        )
        .coordinateSpace(SwipeToReplySpace.space)
        .onPreferenceChange(HorizontalScrollExclusionKey.self) { rects in
            if phase == .inactive {
                stateTracker.excludedRects = rects
            }
        }
        .onPreferenceChange(HorizontalScrollActiveKey.self) { active in
            stateTracker.horizontalScrollActive = active
            if active && stateTracker.lock == .pulling {
                stateTracker.lock = .rejected
                stateTracker.crossed = false
            }
        }
        .onChange(of: phase) { _, next in
            if next == .inactive {
                stateTracker.lock = .none
                stateTracker.startLocation = nil
                stateTracker.crossed = false
            }
        }
    }
}

// MARK: - Isolated Streaming & Composer Subviews

/// Isolates high-frequency SSE streaming observation from ChatView's message list.
private struct LiveStreamsSection: View {
    var model: Model
    let lane: String
    let lastItemId: String?
    let onFallbackScroll: () -> Void
    @Environment(\.tokens) private var t

    var body: some View {
        let activeStreams = model.liveStreams.filter { $0.lane == lane && !$0.text.isEmpty }
        Group {
            if !activeStreams.isEmpty {
                ForEach(activeStreams) { stream in
                    let isQuick = stream.id != "main"
                    VStack(alignment: .leading, spacing: 6) {
                        if isQuick {
                            Text("Alongside")
                                .font(.system(size: 11, weight: .semibold))
                                .foregroundStyle(t.onPrimaryContainer)
                                .padding(.horizontal, 8)
                                .padding(.vertical, 2)
                                .background(t.primaryContainer, in: Capsule())
                        }
                        if isQuick, stream.re > 0, lastItemId != "e\(stream.re)", let quoted = model.quoteText(for: stream.re) {
                            HStack(spacing: 6) {
                                Image(systemName: "arrowshape.turn.up.left")
                                    .font(.system(size: 11))
                                    .foregroundStyle(t.text3.opacity(0.8))
                                Text(anchorText(quoted))
                                    .font(.system(size: 12, weight: .medium))
                                    .foregroundStyle(t.text3)
                                    .lineLimit(1)
                            }
                            .padding(.horizontal, 9)
                            .padding(.vertical, 4)
                            .background(t.container, in: RoundedRectangle(cornerRadius: 10, style: .continuous))
                        }
                        MarkdownView(text: stream.text, live: true)
                    }
                    .padding(isQuick ? 12 : 0)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .background(
                        isQuick ? t.container : Color.clear,
                        in: RoundedRectangle(cornerRadius: 16, style: .continuous)
                    )
                    .overlay(alignment: .leading) {
                        if isQuick {
                            RoundedRectangle(cornerRadius: 2)
                                .fill(t.primary)
                                .frame(width: 3)
                                .padding(.vertical, 6)
                        }
                    }
                    .id("live-stream-\(stream.id)")
                }
            } else if (model.dispatcherBusy || model.quickBusy > 0) && lane == "c" && model.waitingApprovals == 0 {
                HStack(spacing: 8) {
                    ProgressView().controlSize(.small).tint(t.primary)
                    Text("Working\u{2026}")
                        .font(.system(size: 13))
                        .foregroundStyle(t.text3)
                }
                .padding(.vertical, 4)
                .id("busy-dot")
                .transition(.opacity)
            }
        }
        .onChange(of: model.liveTextTotalCount) { _, count in
            guard count > 0, model.liveStreams.contains(where: { $0.lane == lane }) else { return }
            onFallbackScroll()
        }
    }
}

/// Isolates per-keystroke chatDraft observation from ChatView's ScrollView and message rows.
private struct ChatComposerView: View {
    @Bindable var model: Model
    let lane: String
    @Binding var pickingPhotos: Bool
    @Binding var pickingFile: Bool
    @Environment(\.tokens) private var t
    @Environment(\.scenePhase) private var scenePhase

    private var canSend: Bool {
        !model.chatDraft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            || !model.chatAttachedImages.isEmpty
            || !model.chatAttachedFiles.isEmpty
    }

    private var showStopButton: Bool {
        model.dispatcherBusy && !canSend
    }

    private var showTaskBar: Bool {
        model.online && model.dispatcherBusy && lane == "c" && model.waitingApprovals == 0
    }

    private var matchingSlashCommands: [SlashCommand] {
        guard lane == "c" else { return [] }
        return SlashCommand.matching(draft: model.chatDraft, in: model.slashCommands)
    }

    private var composerPlaceholder: String {
        if model.dispatcherBusy && model.waitingApprovals == 0 {
            return "Send alongside or follow up\u{2026}"
        }
        if let th = model.activeThread {
            return "Message \(th.name)"
        }
        return "Message \(model.brand)"
    }

    var body: some View {
        let matches = matchingSlashCommands
        VStack(spacing: 8) {
            if !matches.isEmpty {
                slashCommandPicker(matches)
                    .transition(.move(edge: .bottom).combined(with: .opacity))
            }

            if showTaskBar {
                taskProgressBar
                    .transition(.move(edge: .bottom).combined(with: .opacity))
            }

            if let reply = model.replyTo {
                replyBanner(reply)
                    .transition(.move(edge: .bottom).combined(with: .opacity))
            }

            if !model.chatAttachedImages.isEmpty || !model.chatAttachedFiles.isEmpty {
                attachmentStrip
                    .transition(.move(edge: .bottom).combined(with: .opacity))
            }

            composerRow
        }
        .animation(Motion.spring, value: matches.map(\.id))
        .animation(Motion.spring, value: showTaskBar)
        .animation(Motion.spring, value: model.replyTo != nil)
        .animation(Motion.spring, value: model.chatAttachedImages.count + model.chatAttachedFiles.count)
    }

    private func slashCommandPicker(_ commands: [SlashCommand]) -> some View {
        ScrollView {
            LazyVStack(alignment: .leading, spacing: 2) {
                ForEach(commands) { cmd in
                    Button {
                        pickSlashCommand(cmd)
                    } label: {
                        HStack(alignment: .firstTextBaseline, spacing: 8) {
                            HStack(alignment: .firstTextBaseline, spacing: 5) {
                                Text("/\(cmd.name)")
                                    .font(.system(size: 14, weight: .semibold, design: .monospaced))
                                    .foregroundStyle(t.primary)
                                if cmd.hasArgs {
                                    Text(cmd.args)
                                        .font(.system(size: 12, weight: .medium, design: .monospaced))
                                        .foregroundStyle(t.text3)
                                }
                            }
                            Spacer(minLength: 6)
                            if !cmd.summary.isEmpty {
                                Text(cmd.summary)
                                    .font(.caption)
                                    .foregroundStyle(t.text2)
                                    .lineLimit(1)
                                    .truncationMode(.tail)
                            }
                        }
                        .padding(.horizontal, 12)
                        .padding(.vertical, 9)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .contentShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
                    }
                    .buttonStyle(.plain)
                }
            }
            .padding(6)
        }
        .scrollBounceBehavior(.basedOnSize)
        .frame(maxHeight: min(CGFloat(commands.count) * 40 + 14, 220))
        .glassSurface(in: RoundedRectangle(cornerRadius: 18, style: .continuous), tint: t.container)
        .padding(.horizontal, 14)
    }

    private func pickSlashCommand(_ cmd: SlashCommand) {
        if cmd.hasArgs {
            model.chatDraft = "/\(cmd.name) "
        } else {
            model.chatDraft = "/\(cmd.name)"
            model.sendChatComposer()
        }
    }

    private var taskProgressBar: some View {
        HStack(spacing: 8) {
            ProgressView()
                .controlSize(.mini)
                .tint(t.primary)
            TurnElapsedLabel(
                steps: model.turnSteps,
                started: model.turnStarted,
                doing: model.turnDoing,
                queuedCount: model.queuedCount,
                active: scenePhase == .active
            )
            .font(.system(size: 12, weight: .medium))
            .foregroundStyle(t.text2)
            .lineLimit(1)
            .truncationMode(.tail)
            Spacer(minLength: 4)
            Button {
                model.interrupt()
            } label: {
                Image(systemName: "stop.fill")
                    .font(.system(size: 10, weight: .bold))
                    .foregroundStyle(t.text2)
                    .frame(width: 26, height: 26)
                    .background(t.containerHigh, in: Circle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel("Stop running task")
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 7)
        .glassSurface(in: Capsule(), tint: t.container)
        .padding(.horizontal, 14)
    }

    private func replyBanner(_ reply: ReplyTo) -> some View {
        HStack(spacing: 8) {
            Image(systemName: "arrowshape.turn.up.left")
                .font(.caption)
                .foregroundStyle(t.primary)
            Text(anchorText(reply.text))
                .font(.caption)
                .lineLimit(1)
                .foregroundStyle(t.text2)
            Spacer()
            Button {
                withAnimation(Motion.snappy) { model.replyTo = nil }
            } label: {
                Image(systemName: "xmark.circle.fill")
                    .font(.system(size: 17))
                    .foregroundStyle(t.text3)
                    .frame(width: 36, height: 36)
                    .contentShape(Circle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel("Cancel reply")
        }
        .padding(.leading, 14)
        .padding(.trailing, 4)
        .padding(.vertical, 2)
        .glassSurface(in: Capsule(), tint: t.container)
        .padding(.horizontal, 14)
    }

    private var attachmentStrip: some View {
        ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: 8) {
                ForEach(Array(model.chatAttachedImages.enumerated()), id: \.offset) { idx, data in
                    imageAttachmentChip(idx: idx, data: data)
                }
                ForEach(Array(model.chatAttachedFiles.enumerated()), id: \.offset) { idx, file in
                    fileAttachmentChip(idx: idx, name: file.name)
                }
            }
            .padding(.horizontal, 16)
        }
    }

    private func imageAttachmentChip(idx: Int, data: Data) -> some View {
        ZStack(alignment: .topTrailing) {
            if let ui = model.thumbnailImage(for: data) {
                Image(uiImage: ui)
                    .resizable()
                    .scaledToFill()
                    .frame(width: 56, height: 56)
                    .clipShape(RoundedRectangle(cornerRadius: 10, style: .continuous))
            }
            Button {
                withAnimation(Motion.snappy) {
                    if model.chatAttachedImages.indices.contains(idx) {
                        model.chatAttachedImages.remove(at: idx)
                    }
                }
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

    private func fileAttachmentChip(idx: Int, name: String) -> some View {
        HStack(spacing: 5) {
            Image(systemName: "doc").foregroundStyle(t.primary)
            Text(name).foregroundStyle(t.text).lineLimit(1)
            Button {
                withAnimation(Motion.snappy) {
                    if model.chatAttachedFiles.indices.contains(idx) {
                        model.chatAttachedFiles.remove(at: idx)
                    }
                }
            } label: {
                Image(systemName: "xmark")
                    .font(.system(size: 11, weight: .semibold))
                    .foregroundStyle(t.text3)
                    .frame(width: 36, height: 36)
                    .contentShape(Circle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel("Remove \(name)")
        }
        .font(.caption)
        .padding(.leading, 12)
        .padding(.trailing, 2)
        .frame(minHeight: 36)
        .background(t.containerHigh, in: Capsule())
    }

    private var composerRow: some View {
        HStack(alignment: .bottom, spacing: 8) {
            Menu {
                Button {
                    pickingPhotos = true
                } label: {
                    Label("Photo", systemImage: "photo")
                }
                Button {
                    pickingFile = true
                } label: {
                    Label("File", systemImage: "doc")
                }
            } label: {
                Image(systemName: "plus")
                    .font(.system(size: 17, weight: .semibold))
                    .foregroundStyle(t.text2)
                    .frame(width: 42, height: 42)
                    .glassSurface(in: Circle(), tint: t.container, interactive: true)
                    .contentShape(Circle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel("Attach photo or file")

            TextField(composerPlaceholder, text: $model.chatDraft, axis: .vertical)
                .lineLimit(1...7)
                .font(.callout)
                .foregroundStyle(t.text)
                .padding(.horizontal, 16)
                .padding(.vertical, 10)
                .frame(minHeight: 42)
                .glassSurface(in: RoundedRectangle(cornerRadius: 22, style: .continuous), tint: t.containerHigh)

            if showStopButton {
                Button {
                    model.interrupt()
                } label: {
                    Image(systemName: "stop.fill")
                        .font(.system(size: 14, weight: .bold))
                        .foregroundStyle(t.onPrimaryContainer)
                        .frame(width: 42, height: 42)
                        .background(t.primaryContainer, in: Circle())
                        .contentShape(Circle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel("Stop")
                .transition(.scale(scale: 0.78).combined(with: .opacity))
            } else {
                Button {
                    model.sendChatComposer()
                } label: {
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
                .transition(.scale(scale: 0.78).combined(with: .opacity))
            }
        }
        .glassGroup(spacing: 8)
        .padding(.horizontal, 12)
        .padding(.top, 4)
        .padding(.bottom, 4)
        .animation(Motion.snappy, value: showStopButton)
        .animation(Motion.snappy, value: canSend)
    }
}

/// Leaf elapsed-time label so 1 Hz ticks only rebuild this Text and pause when inactive or without a start timestamp.
private struct TurnElapsedLabel: View {
    let steps: Int
    let started: Double
    let doing: String
    let queuedCount: Int
    let active: Bool

    var body: some View {
        if active && started > 0 {
            TimelineView(.periodic(from: .now, by: 1)) { ctx in
                Text(label(now: ctx.date.timeIntervalSince1970))
            }
        } else {
            Text(label(now: Date().timeIntervalSince1970))
        }
    }

    private func label(now: Double) -> String {
        var parts = ["Working"]
        if steps > 0 {
            parts.append(steps == 1 ? "1 step" : "\(steps) steps")
        }
        if started > 0 {
            let dur = formatTraceDuration(max(1, now - started))
            if !dur.isEmpty { parts.append(dur) }
        }
        if !doing.isEmpty {
            parts.append("\(doing)\u{2026}")
        }
        if queuedCount > 0 {
            parts.append("\(queuedCount) queued")
        }
        return parts.joined(separator: " \u{00B7} ")
    }
}

// MARK: - Chat Row Renderer

struct ChatRowView: View {
    let item: ChatItem
    @Bindable var model: Model
    let lane: String
    var flashing: Bool = false
    var allowRunningSpinner: Bool = true
    var allowReply: Bool = true
    var onOpenImage: ((String) -> Void)? = nil
    var onDownloadFile: ((FileRef) -> Void)? = nil

    @Environment(\.tokens) private var t
    @State private var showTimestamp = false
    @State private var expanded = false
    @State private var expandedTrace = false
    @State private var expandedCallIds: Set<String> = []
    @State private var expandedWorkerDone = false
    @State private var showNoteField = false
    @State private var noteInput = ""
    @State private var secretInput = ""
    @State private var secretRevealed = false
    @State private var secretError: String?
    @State private var now = Date()

    private var userBubbleShape: UnevenRoundedRectangle {
        UnevenRoundedRectangle(
            topLeadingRadius: 20, bottomLeadingRadius: 20,
            bottomTrailingRadius: 4, topTrailingRadius: 20,
            style: .continuous
        )
    }

    var body: some View {
        rowContent
            .padding(.horizontal, flashing ? 6 : 0)
            .padding(.vertical, flashing ? 4 : 0)
            .background(
                flashing ? t.primary.opacity(0.18) : Color.clear,
                in: RoundedRectangle(cornerRadius: 16, style: .continuous)
            )
            .overlay(
                RoundedRectangle(cornerRadius: 16, style: .continuous)
                    .stroke(flashing ? t.primary.opacity(0.55) : Color.clear, lineWidth: 1.5)
            )
            .animation(Motion.snappy, value: flashing)
    }

    @ViewBuilder
    private var rowContent: some View {
        switch item {
        case .day(_, let ts):
            dayRow(ts)
        case .msg(let key, let role, let text, let images, let ts, let files, let anchor, let replyId, let thread, let threadName, let sender, _, let voiced, let trace, let tag):
            if role == "user" {
                userMessageRow(
                    text: text, images: images, ts: ts, files: files, anchor: anchor,
                    thread: thread, threadName: threadName, sender: sender, voiced: voiced, tag: tag,
                    reply: replyTarget(key: key, text: text)
                )
            } else {
                assistantMessageRow(
                    text: text, ts: ts, anchor: anchor, replyId: replyId,
                    voiced: voiced, trace: trace, tag: tag
                )
            }
        case .fold(_, let text, let goto):
            foldRow(text: text, goto: goto)
        case .trig(_, let text):
            triggerRow(text)
        case .note(_, let text, let level, let count, _):
            noteRow(text: text, level: level, count: count)
        case .activity(_, let steps):
            activityRow(steps: steps)
        case .worker(_, let event, let name, let wid, let text, let wModel, _, let effort, let settled, let swarmId, let swarmTitle):
            workerRow(event: event, name: name, wid: wid, text: text, wModel: wModel, effort: effort, settled: settled,
                swarmId: swarmId, swarmTitle: swarmTitle)
        case .swarm(_, let event, let swarmId, let title, let text, let from, let hop):
            swarmEventRow(event: event, swarmId: swarmId, title: title, text: text, from: from, hop: hop)
        case .shown(_, let file, let caption, let w, let h, let from, let worker):
            shownRow(file: file, caption: caption, w: w, h: h, from: from, worker: worker)
        case .sent(_, let file, let caption, let ts, let from, let worker):
            sentRow(file: file, caption: caption, ts: ts, from: from, worker: worker)
        case .approval(_, let aid, let who, let action, let target, let detail, let expires, let outcome, let options, let sub, let subagent, let done, let secret, let worker, let swarmId, let swarmTitle):
            approvalRow(
                aid: aid, who: who, action: action, target: target, detail: detail,
                expires: expires, outcome: outcome, options: options, sub: sub, subagent: subagent,
                done: done, secret: secret, worker: worker, swarmId: swarmId, swarmTitle: swarmTitle
            )
        }
    }

    private func dayRow(_ ts: Double) -> some View {
        Text(dayLabel(ts))
            .font(.system(size: 12, weight: .semibold))
            .foregroundStyle(t.text3)
            .frame(maxWidth: .infinity)
            .padding(.vertical, 6)
    }

    /// Reply target for a row's own event id, so the context menu can quote any message.
    private func replyTarget(key: String, text: String) -> ReplyTo? {
        guard key.hasPrefix("e"), let eventId = Int64(key.dropFirst()) else { return nil }
        return ReplyTo(id: eventId, text: text, lane: lane)
    }

    private func userMessageRow(
        text: String, images: [String], ts: Double, files: [FileRef], anchor: SeimeiKit.Anchor?,
        thread: String, threadName: String, sender: String, voiced: Bool, tag: MessageTag?,
        reply: ReplyTo? = nil
    ) -> some View {
        VStack(alignment: .trailing, spacing: 4) {
            if !thread.isEmpty {
                Button {
                    model.selectThread(thread)
                } label: {
                    HStack(spacing: 5) {
                        Image(systemName: "text.bubble").font(.system(size: 11))
                        Text("From \(threadName.isEmpty ? "thread" : threadName)")
                            .font(.system(size: 12, weight: .medium))
                    }
                    .foregroundStyle(t.text3)
                    .padding(.vertical, 4)
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
            }

            if !sender.isEmpty {
                Text(sender)
                    .font(.caption.weight(.medium))
                    .foregroundStyle(t.text3)
            }

            HStack {
                Spacer(minLength: 42)
                VStack(alignment: .leading, spacing: 6) {
                    if let tag {
                        let label = tag == .alongside ? "Alongside" : (tag == .steered ? "Steered" : "Queued")
                        Text(label)
                            .font(.system(size: 11, weight: .semibold))
                            .foregroundStyle(t.onPrimaryContainer)
                            .padding(.horizontal, 8)
                            .padding(.vertical, 2)
                            .background(t.onPrimaryContainer.opacity(0.14), in: Capsule())
                    }
                    if let anchor {
                        anchorChip(anchor, onUser: true)
                    }
                    if !images.isEmpty {
                        LazyVGrid(
                            columns: [GridItem(.adaptive(minimum: 84), spacing: 6)],
                            alignment: .leading,
                            spacing: 6
                        ) {
                            ForEach(images, id: \.self) { img in
                                ServerImageView(file: img, thumb: true, model: model, aspectRatio: 1)
                                    .frame(height: 110)
                                    .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
                                    .onTapGesture { onOpenImage?(img) }
                            }
                        }
                    }
                    ForEach(files, id: \.id) { f in
                        if f.isPlayableAudio && !expiredUpload(ts) {
                            AudioFilePlayerView(file: f, model: model, onUser: true) {
                                onDownloadFile?(f)
                            }
                        } else {
                            FileChipView(file: f, expired: expiredUpload(ts), onUser: true) {
                                onDownloadFile?(f)
                            }
                        }
                    }
                    if !text.isEmpty {
                        HStack(alignment: .top, spacing: 6) {
                            if voiced {
                                Image(systemName: "waveform")
                                    .font(.caption)
                                    .foregroundStyle(t.onPrimaryContainer.opacity(0.75))
                                    .padding(.top, 3)
                            }
                            Text(text)
                                .font(.callout)
                                .foregroundStyle(t.onPrimaryContainer)
                                .textSelection(.enabled)
                        }
                    }
                }
                .padding(.horizontal, 16)
                .padding(.vertical, 11)
                .background(t.primaryContainer, in: userBubbleShape)
                .onTapGesture {
                    withAnimation(Motion.snappy) { showTimestamp.toggle() }
                }
                .contextMenu {
                    if let reply {
                        Button {
                            withAnimation(Motion.snappy) { model.replyTo = reply }
                        } label: {
                            Label("Reply", systemImage: "arrowshape.turn.up.left")
                        }
                    }
                    Button {
                        UIPasteboard.general.string = text
                    } label: {
                        Label("Copy", systemImage: "doc.on.doc")
                    }
                }
            }

            if showTimestamp && ts > 0 {
                Text(shortClock(ts))
                    .font(.caption2.monospacedDigit())
                    .foregroundStyle(t.text3)
                    .transition(.opacity)
            }
        }
    }

    private func assistantMessageRow(
        text: String, ts: Double, anchor: SeimeiKit.Anchor?, replyId: Int64,
        voiced: Bool, trace: TurnTrace?, tag: MessageTag?
    ) -> some View {
        let quote = allowReply ? item.quote(lane: lane) : nil
        let isQuick = tag == .alongside
        return SwipeToReply(enabled: quote != nil) {
            if let q = quote {
                withAnimation(Motion.snappy) { model.replyTo = q }
            }
        } content: {
            VStack(alignment: .leading, spacing: 6) {
                if isQuick {
                    Text("Alongside")
                        .font(.system(size: 11, weight: .semibold))
                        .foregroundStyle(t.onPrimaryContainer)
                        .padding(.horizontal, 8)
                        .padding(.vertical, 2)
                        .background(t.primaryContainer, in: Capsule())
                }
                if let anchor {
                    anchorChip(anchor, onUser: false)
                }
                if voiced {
                    HStack(spacing: 5) {
                        Image(systemName: "waveform").font(.caption2)
                        Text("Voice").font(.caption2.weight(.medium))
                    }
                    .foregroundStyle(t.text3)
                }
                if let trace {
                    turnTraceSection(trace)
                }
                MarkdownView(text: text)
                if lane == "t" && replyId > 0, let q = quote {
                    tonalActionPill("Reply in chat") {
                        model.replyTo = q
                        model.showLane("c")
                    }
                }
                if showTimestamp && ts > 0 {
                    Text(shortClock(ts))
                        .font(.caption2.monospacedDigit())
                        .foregroundStyle(t.text3)
                        .transition(.opacity)
                }
            }
            .padding(isQuick ? 12 : 0)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(
                isQuick ? t.container : Color.clear,
                in: RoundedRectangle(cornerRadius: 16, style: .continuous)
            )
            .overlay(alignment: .leading) {
                if isQuick {
                    RoundedRectangle(cornerRadius: 2)
                        .fill(t.primary)
                        .frame(width: 3)
                        .padding(.vertical, 6)
                }
            }
            .contentShape(Rectangle())
            .onTapGesture {
                withAnimation(Motion.snappy) { showTimestamp.toggle() }
            }
            .contextMenu {
                if let q = quote {
                    Button {
                        model.replyTo = q
                        if lane == "t" { model.showLane("c") }
                    } label: {
                        Label("Reply", systemImage: "arrowshape.turn.up.left")
                    }
                }
                Button {
                    UIPasteboard.general.string = text
                    model.showToast("Copied")
                } label: {
                    Label("Copy", systemImage: "doc.on.doc")
                }
            }
        }
    }

    private func turnTraceSection(_ trace: TurnTrace) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            Button {
                withAnimation(Motion.spring) { expandedTrace.toggle() }
            } label: {
                HStack(spacing: 6) {
                    if trace.failed > 0 {
                        Image(systemName: "exclamationmark.circle.fill")
                            .font(.caption2)
                            .foregroundStyle(t.error)
                    } else {
                        Image(systemName: "list.bullet")
                            .font(.caption2)
                            .foregroundStyle(t.text3)
                    }
                    Text(turnTraceSummary(trace))
                        .font(.system(size: 12, weight: .medium))
                        .foregroundStyle(trace.failed > 0 ? t.error : t.text3)
                        .lineLimit(1)
                    Image(systemName: "chevron.right")
                        .font(.system(size: 9, weight: .semibold))
                        .foregroundStyle(t.text3)
                        .rotationEffect(.degrees(expandedTrace ? 90 : 0))
                }
                .padding(.horizontal, 10)
                .padding(.vertical, 5)
                .background(t.container, in: Capsule())
            }
            .buttonStyle(.plain)

            if expandedTrace {
                VStack(alignment: .leading, spacing: 7) {
                    if trace.items.isEmpty {
                        Text("Load earlier messages to inspect steps.")
                            .font(.caption)
                            .foregroundStyle(t.text3)
                    } else {
                        ForEach(Array(trace.items.enumerated()), id: \.offset) { _, step in
                            traceStepRow(step)
                        }
                    }
                }
                .padding(10)
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(t.container, in: RoundedRectangle(cornerRadius: 14, style: .continuous))
                .transition(.opacity.combined(with: .move(edge: .top)))
            }
        }
    }

    @ViewBuilder
    private func traceStepRow(_ step: ActivityStep) -> some View {
        switch step {
        case .thought(let thought):
            Text(thought)
                .font(.caption)
                .foregroundStyle(t.text2)
                .padding(.vertical, 2)
        case .tool(let c):
            toolCallRow(c)
        case .interim(_, let interimText):
            Text(interimText)
                .font(.caption)
                .foregroundStyle(t.text2)
                .padding(.leading, 8)
                .padding(.vertical, 3)
                .overlay(alignment: .leading) {
                    Rectangle()
                        .fill(t.containerHighest)
                        .frame(width: 2)
                }
        }
    }

    private func anchorChip(_ anchor: SeimeiKit.Anchor, onUser: Bool) -> some View {
        let fg = onUser ? t.onPrimaryContainer : t.text3
        let bg = onUser ? t.onPrimaryContainer.opacity(0.12) : t.container
        return Button {
            model.showLane(anchor.lane, goto: anchor.goto)
        } label: {
            HStack(spacing: 6) {
                Image(systemName: "arrowshape.turn.up.left")
                    .font(.system(size: 11))
                    .foregroundStyle(fg.opacity(0.8))
                Text(anchor.text)
                    .font(.system(size: 12, weight: .medium))
                    .foregroundStyle(fg)
                    .lineLimit(1)
            }
            .padding(.horizontal, 9)
            .padding(.vertical, 6)
            .background(bg, in: RoundedRectangle(cornerRadius: 10, style: .continuous))
            .contentShape(RoundedRectangle(cornerRadius: 10, style: .continuous))
        }
        .buttonStyle(.plain)
    }

    private func tonalActionPill(_ label: String, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            Text(label)
                .font(.system(size: 14, weight: .medium))
                .foregroundStyle(t.onTonal)
                .padding(.horizontal, 16)
                .frame(minHeight: 40)
                .background(t.tonal, in: Capsule())
                .contentShape(Capsule())
        }
        .buttonStyle(.plain)
        .padding(.top, 4)
    }

    private func foldRow(text: String, goto: String) -> some View {
        Button {
            model.showLane("t", goto: goto)
        } label: {
            HStack(spacing: 6) {
                Image(systemName: "arrow.triangle.branch").font(.caption2)
                Text(text).font(.caption).lineLimit(2)
                Spacer()
                Image(systemName: "chevron.right").font(.caption2)
            }
            .foregroundStyle(t.text3)
            .padding(.horizontal, 12)
            .padding(.vertical, 8)
            .background(t.container, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
            .contentShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
        }
        .buttonStyle(.plain)
    }

    private func triggerRow(_ text: String) -> some View {
        Text(text)
            .font(.caption.weight(.medium))
            .foregroundStyle(t.text3)
            .padding(.top, 4)
    }

    private func noteRow(text: String, level: String, count: Int) -> some View {
        let fg: Color = level == "error" ? t.error : (level == "warn" ? t.warn : (level == "handoff" ? t.text2 : t.text3))
        let label = count > 1 ? "\(text) (\u{00D7}\(count))" : text
        return Group {
            if level == "handoff" {
                Text(label)
                    .font(.caption.weight(.medium))
                    .foregroundStyle(fg)
                    .padding(.horizontal, 12)
                    .padding(.vertical, 5)
                    .background(t.containerHigh, in: Capsule())
                    .frame(maxWidth: .infinity)
                    .padding(.vertical, 3)
            } else {
                Text(label)
                    .font(.caption)
                    .foregroundStyle(fg)
                    .frame(maxWidth: .infinity)
                    .multilineTextAlignment(.center)
                    .padding(.vertical, 3)
            }
        }
    }

    private func activityRow(steps: [ActivityStep]) -> some View {
        let calls = steps.compactMap { s -> ToolCall? in
            if case .tool(let c) = s { return c }
            return nil
        }
        let running = allowRunningSpinner && calls.contains { $0.running }
        let label = activitySummary(steps: steps)

        return VStack(alignment: .leading, spacing: 6) {
            Button {
                withAnimation(Motion.spring) { expanded.toggle() }
            } label: {
                HStack(spacing: 7) {
                    if running {
                        ProgressView().controlSize(.mini).tint(t.primary)
                    } else {
                        Image(systemName: "wrench.and.screwdriver")
                            .font(.caption2)
                            .foregroundStyle(t.text3)
                    }
                    Text(label)
                        .font(.system(size: 13, weight: .medium))
                        .foregroundStyle(t.text2)
                        .lineLimit(1)
                    Image(systemName: "chevron.right")
                        .font(.system(size: 10, weight: .semibold))
                        .foregroundStyle(t.text3)
                        .rotationEffect(.degrees(expanded ? 90 : 0))
                }
                .padding(.horizontal, 12)
                .frame(minHeight: 36)
                .background(t.container, in: Capsule())
                .contentShape(Capsule())
            }
            .buttonStyle(.plain)

            if expanded {
                VStack(alignment: .leading, spacing: 6) {
                    ForEach(Array(steps.enumerated()), id: \.offset) { _, step in
                        traceStepRow(step)
                    }
                }
                .padding(10)
                .background(t.container, in: RoundedRectangle(cornerRadius: 14, style: .continuous))
                .transition(.opacity.combined(with: .move(edge: .top)))
            }
        }
    }

    private func toolCallRow(_ c: ToolCall) -> some View {
        let isOpen = expandedCallIds.contains(c.id)
        let hasDetail = !c.command.isEmpty || !c.out.isEmpty
        return VStack(alignment: .leading, spacing: 4) {
            Button {
                guard hasDetail else { return }
                withAnimation(Motion.snappy) {
                    if isOpen { expandedCallIds.remove(c.id) } else { expandedCallIds.insert(c.id) }
                }
            } label: {
                HStack(alignment: .top, spacing: 6) {
                    Image(systemName: c.running ? "ellipsis.circle" : (c.error ? "xmark.circle.fill" : "checkmark.circle.fill"))
                        .font(.caption2)
                        .foregroundStyle(c.error ? t.error : (c.running ? t.primary : t.ok))
                        .padding(.top, 2)
                    VStack(alignment: .leading, spacing: 1) {
                        Text(c.name).font(.caption.weight(.semibold)).foregroundStyle(t.text)
                        if !c.summary.isEmpty {
                            Text(c.summary)
                                .font(.caption2.monospaced())
                                .foregroundStyle(t.text3)
                                .lineLimit(isOpen ? nil : 2)
                        }
                    }
                    Spacer()
                    if hasDetail {
                        Image(systemName: "chevron.right")
                            .font(.system(size: 9, weight: .semibold))
                            .foregroundStyle(t.text3)
                            .rotationEffect(.degrees(isOpen ? 90 : 0))
                    }
                }
                .padding(.vertical, 4)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)

            if isOpen {
                if !c.command.isEmpty {
                    Text("$ \(c.command)")
                        .font(.system(size: 11, design: .monospaced))
                        .foregroundStyle(t.text2)
                        .padding(8)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .background(t.surfaceLowest, in: RoundedRectangle(cornerRadius: 8))
                }
                if !c.out.isEmpty {
                    ScrollView {
                        Text(String(c.out.prefix(4000)))
                            .font(.system(size: 11, design: .monospaced))
                            .foregroundStyle(c.error ? t.error : t.text3)
                            .frame(maxWidth: .infinity, alignment: .leading)
                    }
                    .frame(maxHeight: 160)
                    .padding(8)
                    .background(t.surfaceLowest, in: RoundedRectangle(cornerRadius: 8))
                }
            }
        }
    }

    // MARK: - Worker Cards (4 distinct Android styles)

    @ViewBuilder
    private func workerRow(
        event: String, name: String, wid: String, text: String,
        wModel: String, effort: String, settled: String?,
        swarmId: String = "", swarmTitle: String = ""
    ) -> some View {
        switch event {
        case "summoned":
            Button {
                model.openWorker(wid)
            } label: {
                let meta = [wModel, effort].filter { !$0.isEmpty }.joined(separator: " \u{00B7} ")
                HStack(spacing: 6) {
                    Image(systemName: "sparkles").font(.caption2).foregroundStyle(t.primary)
                    Text("\(name) summoned" + (meta.isEmpty ? "" : " \u{00B7} \(meta)"))
                        .font(.caption.weight(.medium))
                        .foregroundStyle(t.text3)
                        .lineLimit(1)
                }
                .padding(.vertical, 6)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)

        case "failed":
            let first = text.split(separator: "\n", maxSplits: 1).first.map(String.init) ?? "Failed"
            Button {
                model.openWorker(wid)
            } label: {
                HStack(spacing: 10) {
                    Image(systemName: "exclamationmark.triangle.fill")
                        .font(.system(size: 15))
                        .foregroundStyle(t.error)
                    VStack(alignment: .leading, spacing: 2) {
                        Text("\(name) failed")
                            .font(.system(size: 14, weight: .semibold))
                            .foregroundStyle(t.onErrorContainer)
                        Text(first)
                            .font(.system(size: 13))
                            .foregroundStyle(t.onErrorContainer.opacity(0.85))
                            .lineLimit(2)
                    }
                    Spacer()
                    Image(systemName: "chevron.right").font(.caption).foregroundStyle(t.onErrorContainer.opacity(0.6))
                }
                .padding(14)
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(t.errorContainer, in: RoundedRectangle(cornerRadius: 18, style: .continuous))
                .contentShape(RoundedRectangle(cornerRadius: 18, style: .continuous))
            }
            .buttonStyle(.plain)

        case "asking":
            VStack(alignment: .leading, spacing: 10) {
                // A member of a swarm wears its badge above the question card.
                if !swarmTitle.isEmpty {
                    swarmBadge(title: swarmTitle, swarmId: swarmId)
                }
                HStack(spacing: 10) {
                    ZStack {
                        RoundedRectangle(cornerRadius: 10, style: .continuous)
                            .fill(t.warn)
                            .frame(width: 30, height: 30)
                        Image(systemName: "questionmark")
                            .font(.system(size: 13, weight: .bold))
                            .foregroundStyle(t.onWarn)
                    }
                    VStack(alignment: .leading, spacing: 1) {
                        Text(name)
                            .font(.system(size: 15, weight: .semibold))
                            .foregroundStyle(t.onWarnContainer)
                        Text(settled ?? "Needs your answer")
                            .font(.caption.weight(.medium))
                            .foregroundStyle(t.onWarnContainer.opacity(0.78))
                    }
                    Spacer()
                    if settled == nil {
                        Button {
                            model.settleWorkerAsk(id: wid)
                        } label: {
                            Image(systemName: "checkmark.circle")
                                .font(.system(size: 20))
                                .foregroundStyle(t.onWarnContainer.opacity(0.8))
                                .frame(width: 40, height: 40)
                                .contentShape(Circle())
                        }
                        .buttonStyle(.plain)
                        .accessibilityLabel("Mark settled")
                    }
                }
                if !text.isEmpty {
                    MarkdownView(text: text)
                }
                if settled == nil {
                    Button {
                        model.openWorker(wid)
                    } label: {
                        Text("Answer")
                            .font(.system(size: 14, weight: .semibold))
                            .foregroundStyle(t.onWarn)
                            .frame(maxWidth: .infinity)
                            .frame(height: 42)
                            .background(t.warn, in: Capsule())
                            .contentShape(Capsule())
                    }
                    .buttonStyle(.plain)
                }
            }
            .padding(14)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(settled == nil ? t.warnContainer : t.container, in: RoundedRectangle(cornerRadius: 22, style: .continuous))

        default:
            // "done" card with segmented header + expandable markdown body
            VStack(alignment: .leading, spacing: 2) {
                let doneHeaderShape = segmentShape(index: 0, count: text.isEmpty ? 1 : 2)
                Button {
                    model.openWorker(wid)
                } label: {
                    HStack(spacing: 8) {
                        Image(systemName: "checkmark.circle.fill").foregroundStyle(t.ok)
                        Text("\(name) finished")
                            .font(.system(size: 14, weight: .semibold))
                            .foregroundStyle(t.text)
                        Spacer()
                        Image(systemName: "chevron.right").font(.caption2).foregroundStyle(t.text3)
                    }
                    .padding(.horizontal, 14)
                    .padding(.vertical, 11)
                    .background(t.container, in: doneHeaderShape)
                    .contentShape(doneHeaderShape)
                }
                .buttonStyle(.plain)

                if !text.isEmpty {
                    VStack(alignment: .leading, spacing: 8) {
                        let clipped = !expandedWorkerDone && text.count > 260
                        MarkdownView(text: clipped ? String(text.prefix(260)) + "\u{2026}" : text)
                        if text.count > 260 {
                            Button {
                                withAnimation(Motion.spring) { expandedWorkerDone.toggle() }
                            } label: {
                                Text(expandedWorkerDone ? "Show less" : "Show more")
                                    .font(.system(size: 13, weight: .semibold))
                                    .foregroundStyle(t.primary)
                                    .padding(.vertical, 6)
                                    .contentShape(Rectangle())
                            }
                            .buttonStyle(.plain)
                        }
                    }
                    .padding(14)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .background(t.container, in: segmentShape(index: 1, count: 2))
                }
            }
        }
    }

    // MARK: - Swarm cards and badges

    /// The `[swarm: title]` badge a member's question or approval card wears when it sits in a swarm.
    @ViewBuilder
    private func swarmBadge(title: String, swarmId: String) -> some View {
        Button {
            model.openSwarm(swarmId)
        } label: {
            Text("[swarm: \(title)]")
                .font(.system(size: 11, weight: .medium))
                .foregroundStyle(t.text2)
                .padding(.horizontal, 8)
                .padding(.vertical, 3)
                .background(t.containerHigh, in: Capsule())
        }
        .buttonStyle(.plain)
    }

    /// A swarm lifecycle or board event in the chat: one line that opens the swarm's page.
    private func swarmEventRow(event: String, swarmId: String, title: String, text: String, from: String, hop: Int) -> some View {
        Button {
            model.openSwarm(swarmId)
        } label: {
            HStack(spacing: 10) {
                Image(systemName: "person.3.fill")
                    .font(.system(size: 14))
                    .foregroundStyle(t.primary)
                VStack(alignment: .leading, spacing: 2) {
                    Text("Swarm \(title.isEmpty ? swarmId : title) \(swarmEventText(event: event, from: from))")
                        .font(.system(size: 14, weight: .medium))
                        .foregroundStyle(t.text)
                        .lineLimit(1)
                    if event == "post" && !text.isEmpty {
                        Text(text)
                            .font(.system(size: 12))
                            .foregroundStyle(t.text3)
                            .lineLimit(1)
                    }
                }
                Spacer()
                if hop > 0 {
                    Text("hop \(hop)")
                        .font(.system(size: 11))
                        .foregroundStyle(t.text3)
                }
                Image(systemName: "chevron.right")
                    .font(.caption)
                    .foregroundStyle(t.text3)
            }
            .padding(.horizontal, 14)
            .padding(.vertical, 10)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(t.container, in: RoundedRectangle(cornerRadius: 14, style: .continuous))
            .contentShape(RoundedRectangle(cornerRadius: 14, style: .continuous))
        }
        .buttonStyle(.plain)
    }

    private func shownRow(file: String, caption: String, w: Int, h: Int, from: String, worker: String) -> some View {
        let ratio: CGFloat? = (w > 0 && h > 0) ? CGFloat(w) / CGFloat(h) : nil
        return VStack(alignment: .leading, spacing: 5) {
            if !from.isEmpty {
                Button {
                    if !worker.isEmpty { model.openWorker(worker) }
                } label: {
                    Text(from)
                        .font(.caption.weight(.medium))
                        .foregroundStyle(worker.isEmpty ? t.text3 : t.primary)
                }
                .buttonStyle(.plain)
            }
            ServerImageView(file: file, thumb: true, model: model, aspectRatio: ratio)
                .frame(maxHeight: 360)
                .clipShape(RoundedRectangle(cornerRadius: 16, style: .continuous))
                .onTapGesture { onOpenImage?(file) }
            if !caption.isEmpty {
                Text(caption).font(.caption).foregroundStyle(t.text3)
            }
        }
    }

    private func sentRow(file: FileRef, caption: String, ts: Double, from: String, worker: String) -> some View {
        VStack(alignment: .leading, spacing: 4) {
            if !from.isEmpty {
                Button {
                    if !worker.isEmpty { model.openWorker(worker) }
                } label: {
                    Text(from)
                        .font(.caption.weight(.medium))
                        .foregroundStyle(worker.isEmpty ? t.text3 : t.primary)
                }
                .buttonStyle(.plain)
            }
            if file.isPlayableAudio && !expiredUpload(ts) {
                AudioFilePlayerView(file: file, model: model, onUser: false) {
                    onDownloadFile?(file)
                }
            } else {
                FileChipView(file: file, expired: expiredUpload(ts), onUser: false) {
                    onDownloadFile?(file)
                }
            }
            if !caption.isEmpty {
                Text(caption).font(.caption).foregroundStyle(t.text3)
            }
        }
    }

    // MARK: - Approval, Question, Plan, Edit & Secret Cards

    @ViewBuilder
    private func approvalRow(
        aid: String, who: String, action: String, target: String, detail: String,
        expires: Double, outcome: String?, options: [ApprovalOption], sub: String, subagent: Bool,
        done: ApprovalDone?, secret: SecretRequest?, worker: String = "",
        swarmId: String = "", swarmTitle: String = ""
    ) -> some View {
        let settled = outcome != nil
        let busy = model.decidingAids.contains(aid)
        let expired = !settled && approvalExpired(expires: expires, now: now.timeIntervalSince1970)
        let actor = (who.isEmpty || who == "seimei") ? model.brand : who
        let isQuestion = action == "question"

        let iconName: String = {
            if secret != nil { return "key.fill" }
            if isQuestion { return "questionmark" }
            switch action {
            case "plan": return "list.bullet.rectangle"
            case "edit": return "pencil"
            default: return "lock.fill"
            }
        }()

        VStack(alignment: .leading, spacing: 10) {
            // A card of a swarm member wears the swarm's badge: the event's own tag (approvals.rs), or the worker row.
            let badgeTitle = !swarmTitle.isEmpty ? swarmTitle : (model.workers.first(where: { $0.id == worker })?.swarmTitle ?? "")
            let badgeId = !swarmId.isEmpty ? swarmId : (model.workers.first(where: { $0.id == worker })?.swarmId ?? "")
            if !badgeTitle.isEmpty && !badgeId.isEmpty {
                swarmBadge(title: badgeTitle, swarmId: badgeId)
            }
            // Card header
            HStack(alignment: .center, spacing: 12) {
                ZStack {
                    RoundedRectangle(cornerRadius: 11, style: .continuous)
                        .fill(settled ? t.containerHigh : t.primaryContainer)
                        .frame(width: 34, height: 34)
                    Image(systemName: iconName)
                        .font(.system(size: 14, weight: .semibold))
                        .foregroundStyle(settled ? t.text3 : t.onPrimaryContainer)
                }

                VStack(alignment: .leading, spacing: 2) {
                    HStack(alignment: .firstTextBaseline, spacing: 6) {
                        if let secret {
                            Text("\(actor) asks for a secret")
                                .font(.system(size: 15, weight: .semibold))
                                .foregroundStyle(t.text)
                            Spacer(minLength: 4)
                            Text(secret.name)
                                .font(.caption.monospaced())
                                .foregroundStyle(t.text3)
                        } else if isQuestion {
                            Text("\(actor) asks you")
                                .font(.system(size: 15, weight: .semibold))
                                .foregroundStyle(t.text)
                            if !sub.isEmpty {
                                Text(sub)
                                    .font(.caption.weight(.medium))
                                    .foregroundStyle(t.text2)
                                    .padding(.horizontal, 7)
                                    .padding(.vertical, 2)
                                    .background(t.containerHigh, in: Capsule())
                            }
                            Spacer(minLength: 0)
                        } else {
                            Text("\(actor) wants to \(target)")
                                .font(.system(size: 15, weight: .semibold))
                                .foregroundStyle(t.text)
                            if subagent {
                                Text("subagent")
                                    .font(.caption2.weight(.medium))
                                    .foregroundStyle(t.text3)
                                    .padding(.horizontal, 6)
                                    .padding(.vertical, 2)
                                    .background(t.containerHigh, in: Capsule())
                            }
                            Spacer(minLength: 0)
                        }
                    }

                    if !sub.isEmpty && !isQuestion && secret == nil {
                        Text(sub)
                            .font(.caption)
                            .foregroundStyle(t.text3)
                    }
                }
            }

            // Detail body: plan markdown, edit diff, or monospace detail, capped so the actions stay reachable.
            if !detail.isEmpty && secret == nil {
                if action == "plan" {
                    detailScroll {
                        MarkdownView(text: detail)
                            .padding(10)
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .background(t.surfaceLow, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
                    }
                } else if action == "edit" {
                    detailScroll { diffBox(detail) }
                } else if isQuestion {
                    detailScroll {
                        Text(detail)
                            .font(.system(size: 15))
                            .foregroundStyle(t.text)
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .textSelection(.enabled)
                    }
                } else {
                    detailScroll {
                        Text(detail)
                            .font(.system(size: 13, design: .monospaced))
                            .foregroundStyle(t.text2)
                            .padding(10)
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .background(t.surfaceLowest, in: RoundedRectangle(cornerRadius: 10, style: .continuous))
                            .textSelection(.enabled)
                    }
                }
            }

            if !settled && expires > 0 {
                ApprovalExpiryView(expires: expires)
            }

            if settled {
                settledBadge(action: action, outcome: outcome ?? "", done: done, secret: secret, expires: expires)
            } else if let secret {
                secretCardBody(aid: aid, secret: secret, busy: busy, expired: expired)
            } else {
                approvalActions(aid: aid, action: action, isQuestion: isQuestion, options: options, busy: busy, expired: expired)
            }
        }
        .padding(14)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(t.container, in: RoundedRectangle(cornerRadius: 20, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 20, style: .continuous)
                .stroke(settled ? t.containerHighest : t.primary, lineWidth: settled ? 1 : 1.5)
        )
        .opacity(busy ? 0.65 : 1.0)
        .animation(Motion.snappy, value: settled)
        .task {
            // Tick once a second so an open card disables its actions the moment it expires.
            guard !settled, expires > 0 else { return }
            while !Task.isCancelled {
                try? await Task.sleep(nanoseconds: 1_000_000_000)
                now = Date()
            }
        }
    }

    /// Approval detail in an internal scroll view capped at 220pt so Allow/Deny stay immediately reachable.
    private func detailScroll<Content: View>(@ViewBuilder _ content: () -> Content) -> some View {
        ScrollView {
            content()
                .frame(maxWidth: .infinity, alignment: .leading)
        }
        .frame(maxHeight: 220)
    }

    private func diffBox(_ raw: String) -> some View {
        ScrollView(.horizontal, showsIndicators: false) {
            VStack(alignment: .leading, spacing: 1) {
                ForEach(Array(raw.components(separatedBy: "\n").enumerated()), id: \.offset) { _, line in
                    let isAdd = line.hasPrefix("+") && !line.hasPrefix("+++")
                    let isDel = line.hasPrefix("-") && !line.hasPrefix("---")
                    Text(line)
                        .font(.system(size: 12, design: .monospaced))
                        .foregroundStyle(isAdd ? t.ok : (isDel ? t.error : t.text2))
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .padding(.horizontal, 6)
                        .background(isAdd ? t.okContainer.opacity(0.4) : (isDel ? t.errorContainer.opacity(0.4) : Color.clear))
                        .textSelection(.enabled)
                }
            }
            .padding(.vertical, 6)
        }
        .background(t.surfaceLowest, in: RoundedRectangle(cornerRadius: 10, style: .continuous))
    }

    private func settledBadge(
        action: String, outcome: String, done: ApprovalDone?, secret: SecretRequest?, expires: Double
    ) -> some View {
        let ok = outcome == "approved"
        let neutral = outcome == "cancelled" || outcome == "restart"
        let chosen = done?.chosen ?? ""
        let note = done?.note ?? ""
        let by = done?.by ?? ""
        let label: String = {
            if secret != nil || action == "secret" {
                switch outcome {
                case "approved":
                    let name = secret?.name ?? ""
                    return name.isEmpty ? "Given" : "Given, saved as \(name)"
                case "denied": return "Refused"
                case "expired": return "No answer in time, not given"
                default: break
                }
            }
            if action == "question" {
                switch outcome {
                case "approved":
                    if !chosen.isEmpty { return "Answered: \(chosen)" }
                    if !note.isEmpty { return "Answered: \u{201C}\(note)\u{201D}" }
                    return "Answered"
                case "expired": return "No answer in time"
                case "denied": return by == "chat" ? "You answered in the chat" : "Skipped"
                default: break
                }
            }
            if outcome == "approved" {
                if action == "plan" && (chosen.isEmpty || chosen == "Allow") {
                    return "Went ahead"
                }
                if chosen == "Allow" { return "Allowed once" }
                if !chosen.isEmpty {
                    let formatted = chosen
                        .replacingOccurrences(of: "Always allow", with: "Always allowed")
                        .replacingOccurrences(of: "Allow ", with: "Allowed ")
                    return note.isEmpty ? formatted : "\(formatted) \u{2014} \(note)"
                }
                return "Allowed"
            }
            if outcome == "denied" {
                if by == "chat" { return "Denied: you wrote in the chat" }
                if !note.isEmpty { return "Denied: \u{201C}\(note)\u{201D}" }
                return "Denied"
            }
            if outcome == "expired" {
                return expires > 0 ? "No answer in time, denied" : "No answer, denied"
            }
            if outcome == "restart" { return "Canceled by a restart" }
            if outcome == "cancelled" { return "Canceled" }
            return outcome
        }()
        return HStack(spacing: 6) {
            Image(systemName: ok ? "checkmark.circle.fill" : (neutral ? "minus.circle.fill" : "xmark.circle.fill"))
                .foregroundStyle(ok ? t.ok : (neutral ? t.text3 : t.error))
            Text(label)
                .font(.caption.weight(.medium))
                .foregroundStyle(t.text2)
        }
    }

    @ViewBuilder
    private func approvalActions(aid: String, action: String, isQuestion: Bool, options: [ApprovalOption], busy: Bool, expired: Bool) -> some View {
        let extra = options.filter { $0.kind != "allow" && $0.kind != "once" && $0.kind != "deny" }
        let allowOpt = options.first { $0.kind == "allow" || $0.kind == "once" }
        let denyOpt = options.first { $0.kind == "deny" }
        let trimmedNote = noteInput.trimmingCharacters(in: .whitespacesAndNewlines)
        let writingDenyNote = !isQuestion && !trimmedNote.isEmpty

        if !extra.isEmpty {
            VStack(spacing: 2) {
                ForEach(Array(extra.enumerated()), id: \.element.id) { idx, opt in
                    let shape = segmentShape(index: idx, count: extra.count, outer: 16, inner: 4)
                    Button {
                        model.decideApproval(aid: aid, approve: true, option: opt.id, note: trimmedNote)
                    } label: {
                        HStack(spacing: 10) {
                            if opt.broad {
                                Image(systemName: "exclamationmark.triangle.fill")
                                    .font(.caption)
                                    .foregroundStyle(t.warn)
                            }
                            VStack(alignment: .leading, spacing: 2) {
                                Text(opt.label)
                                    .font(.system(size: 14, weight: .medium))
                                    .foregroundStyle(opt.broad ? t.onWarnContainer : t.text)
                                let meta = [opt.rule, opt.whereText].filter { !$0.isEmpty }.joined(separator: " \u{00B7} ")
                                if !meta.isEmpty {
                                    Text(meta)
                                        .font(.caption2.monospaced())
                                        .foregroundStyle(opt.broad ? t.onWarnContainer.opacity(0.8) : t.text3)
                                        .lineLimit(2)
                                }
                            }
                            Spacer()
                        }
                        .padding(.horizontal, 14)
                        .padding(.vertical, 10)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .background(opt.broad ? t.warnContainer : t.containerHigh, in: shape)
                        .contentShape(shape)
                    }
                    .buttonStyle(.plain)
                    .disabled(busy || expired || writingDenyNote)
                }
            }
        }

        if showNoteField {
            TextField(isQuestion ? "Write an answer" : "Add a note", text: $noteInput, axis: .vertical)
                .lineLimit(2...6)
                .font(.system(size: 14))
                .foregroundStyle(t.text)
                .padding(.horizontal, 12)
                .padding(.vertical, 9)
                .background(t.containerHigh, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
        }

        HStack(spacing: 8) {
            Button {
                withAnimation(Motion.snappy) { showNoteField.toggle() }
            } label: {
                Image(systemName: "pencil")
                    .font(.system(size: 14, weight: .semibold))
                    .foregroundStyle(showNoteField ? t.onPrimaryContainer : t.text2)
                    .frame(width: 42, height: 42)
                    .background(showNoteField ? t.primaryContainer : t.containerHigh, in: Circle())
                    .contentShape(Circle())
            }
            .buttonStyle(.plain)
            .disabled(expired)
            .accessibilityLabel(isQuestion ? "Write an answer" : "Add a note")

            let denyLabel: String = {
                if writingDenyNote {
                    return action == "plan" ? "Keep planning" : "Deny with note"
                }
                return denyOpt?.label ?? (isQuestion ? "Skip" : "Deny")
            }()
            Button {
                model.decideApproval(aid: aid, approve: false, option: denyOpt?.id ?? "deny", note: trimmedNote)
            } label: {
                Text(denyLabel)
                    .font(.system(size: 14, weight: .semibold))
                    .foregroundStyle(writingDenyNote ? t.onPrimary : t.onTonal)
                    .frame(maxWidth: .infinity)
                    .frame(height: 42)
                    .background(writingDenyNote ? t.primary : t.tonal, in: Capsule())
                    .contentShape(Capsule())
            }
            .buttonStyle(.plain)
            .disabled(busy || expired)

            if !isQuestion || showNoteField || !trimmedNote.isEmpty || allowOpt != nil {
                let allowDisabled = busy || expired || writingDenyNote || (isQuestion && allowOpt == nil && trimmedNote.isEmpty)
                Button {
                    let chosenOption = isQuestion ? (allowOpt?.id ?? "other") : (allowOpt?.id ?? "once")
                    model.decideApproval(aid: aid, approve: true, option: chosenOption, note: trimmedNote)
                } label: {
                    HStack(spacing: 5) {
                        Image(systemName: "checkmark").font(.system(size: 13, weight: .bold))
                        Text(allowOpt?.label ?? (isQuestion ? "Answer" : "Allow"))
                            .font(.system(size: 14, weight: .semibold))
                    }
                    .foregroundStyle(allowDisabled ? t.text3 : t.onPrimary)
                    .frame(maxWidth: .infinity)
                    .frame(height: 42)
                    .background(allowDisabled ? t.containerHigh : t.primary, in: Capsule())
                    .contentShape(Capsule())
                }
                .buttonStyle(.plain)
                .disabled(allowDisabled)
            }
        }
    }

    @ViewBuilder
    private func secretCardBody(aid: String, secret: SecretRequest, busy: Bool, expired: Bool) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            if !secret.label.isEmpty {
                Text(secret.label)
                    .font(.system(size: 14, weight: .medium))
                    .foregroundStyle(t.text)
            }
            if !secret.reason.isEmpty {
                Text(secret.reason)
                    .font(.caption)
                    .foregroundStyle(t.text2)
            }
            if secret.replaces {
                Text("Replaces the existing \(secret.name) file.")
                    .font(.caption.weight(.medium))
                    .foregroundStyle(t.warn)
            }
            HStack(alignment: .top, spacing: 8) {
                secretInputField(secret: secret)
                    .frame(maxWidth: .infinity)
                Button {
                    secretRevealed.toggle()
                } label: {
                    Image(systemName: secretRevealed ? "eye.slash" : "eye")
                        .font(.system(size: 15, weight: .semibold))
                        .foregroundStyle(t.text2)
                        .frame(width: 44, height: 44)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel(secretRevealed ? "Hide secret value" : "Reveal secret value")
            }
            if let err = secretError {
                Text(err).font(.caption).foregroundStyle(t.error)
            }
            HStack(spacing: 8) {
                Button {
                    secretInput = ""
                    secretError = nil
                    model.decideApproval(aid: aid, approve: false)
                } label: {
                    Text("Refuse")
                        .font(.system(size: 14, weight: .semibold))
                        .foregroundStyle(t.onTonal)
                        .frame(maxWidth: .infinity)
                        .frame(height: 42)
                        .background(t.tonal, in: Capsule())
                        .contentShape(Capsule())
                }
                .buttonStyle(.plain)
                .disabled(busy || expired)

                Button {
                    let val = secretInput
                    Task {
                        let err = await model.submitSecret(aid: aid, value: val)
                        if let err {
                            secretError = err
                        } else {
                            secretInput = ""
                            secretError = nil
                        }
                    }
                } label: {
                    Text("Give")
                        .font(.system(size: 14, weight: .semibold))
                        .foregroundStyle(t.onPrimary)
                        .frame(maxWidth: .infinity)
                        .frame(height: 42)
                        .background(t.primary, in: Capsule())
                        .contentShape(Capsule())
                }
                .buttonStyle(.plain)
                .disabled(busy || expired || secretInput.isEmpty)
            }
        }
    }

    /// Masked by default with a reveal toggle on both paths; a multiline secret shows bullets until revealed.
    @ViewBuilder
    private func secretInputField(secret: SecretRequest) -> some View {
        if secret.multiline {
            if secretRevealed {
                TextEditor(text: $secretInput)
                    .font(.system(size: 13, design: .monospaced))
                    .frame(minHeight: 72)
                    .scrollContentBackground(.hidden)
                    .padding(8)
                    .background(t.surfaceLowest, in: RoundedRectangle(cornerRadius: 10, style: .continuous))
            } else {
                Button {
                    secretRevealed = true
                } label: {
                    Text(String(repeating: "\u{2022}", count: max(8, secretInput.count)))
                        .font(.system(size: 13, design: .monospaced))
                        .foregroundStyle(t.text3)
                        .frame(maxWidth: .infinity, minHeight: 72, alignment: .topLeading)
                        .padding(8)
                        .background(t.surfaceLowest, in: RoundedRectangle(cornerRadius: 10, style: .continuous))
                        .contentShape(RoundedRectangle(cornerRadius: 10, style: .continuous))
                }
                .buttonStyle(.plain)
                .accessibilityLabel("Secret value hidden. Activate to reveal and edit.")
            }
        } else if secretRevealed {
            TextField("Secret value", text: $secretInput)
                .font(.system(size: 14, design: .monospaced))
                .padding(10)
                .background(t.surfaceLowest, in: RoundedRectangle(cornerRadius: 10, style: .continuous))
        } else {
            SecureField("Secret value", text: $secretInput)
                .font(.system(size: 14, design: .monospaced))
                .padding(10)
                .background(t.surfaceLowest, in: RoundedRectangle(cornerRadius: 10, style: .continuous))
        }
    }
}

// MARK: - Approval Expiry Countdown

private struct ApprovalExpiryView: View {
    let expires: Double
    @Environment(\.tokens) private var t

    var body: some View {
        TimelineView(.periodic(from: .now, by: 1.0)) { context in
            let rem = Int(ceil(expires - context.date.timeIntervalSince1970))
            let color: Color = rem <= 10 ? t.error : (rem <= 30 ? t.warn : t.text3)
            HStack(spacing: 4) {
                Image(systemName: "clock")
                    .font(.system(size: 11))
                Text(Self.format(remaining: rem))
                    .font(.caption.monospacedDigit())
            }
            .foregroundStyle(color)
        }
    }

    private static func format(remaining: Int) -> String {
        if remaining <= 0 { return "Expired" }
        if remaining < 60 { return "\(remaining)s left" }
        if remaining < 3600 {
            return String(format: "%d:%02d left", remaining / 60, remaining % 60)
        }
        return "\(remaining / 3600)h \((remaining % 3600) / 60)m left"
    }
}

// MARK: - Downloadable File Chip

struct FileChipView: View {
    let file: FileRef
    let expired: Bool
    var onUser: Bool = false
    let onTap: () -> Void
    @Environment(\.tokens) private var t

    var body: some View {
        Button {
            if !expired { onTap() }
        } label: {
            HStack(spacing: 10) {
                Image(systemName: "doc.fill")
                    .font(.system(size: 16))
                    .foregroundStyle(onUser ? t.onPrimaryContainer : t.primary)
                VStack(alignment: .leading, spacing: 1) {
                    Text(file.name.isEmpty ? file.id : file.name)
                        .font(.system(size: 14, weight: .medium))
                        .foregroundStyle(onUser ? t.onPrimaryContainer : t.text)
                        .lineLimit(1)
                    Text(expired ? "Expired" : file.sizeText)
                        .font(.caption2)
                        .foregroundStyle(onUser ? t.onPrimaryContainer.opacity(0.75) : t.text3)
                }
                Spacer(minLength: 4)
                if !expired {
                    Image(systemName: "arrow.down.circle")
                        .font(.system(size: 16))
                        .foregroundStyle(onUser ? t.onPrimaryContainer.opacity(0.8) : t.text3)
                }
            }
            .padding(.horizontal, 12)
            .padding(.vertical, 9)
            .background(
                onUser ? t.onPrimaryContainer.opacity(0.14) : t.container,
                in: RoundedRectangle(cornerRadius: 14, style: .continuous)
            )
            .contentShape(RoundedRectangle(cornerRadius: 14, style: .continuous))
            .opacity(expired ? 0.55 : 1)
        }
        .buttonStyle(.plain)
        .disabled(expired)
    }
}

// MARK: - Cached Server Image & Pinch-to-Zoom Lightbox

struct ServerImageView: View {
    let file: String
    var thumb: Bool = true
    let model: Model
    var aspectRatio: CGFloat? = nil
    var contentMode: ContentMode = .fill

    @Environment(\.tokens) private var t
    @State private var image: UIImage?
    @State private var failed = false

    private var cacheKey: String {
        thumb ? "api/files/\(Api.escape(file))?w=thumb" : "api/files/\(Api.escape(file))"
    }

    var body: some View {
        Group {
            if let img = image ?? model.cachedImage(for: cacheKey) {
                Image(uiImage: img)
                    .resizable()
                    .aspectRatio(contentMode: contentMode)
            } else if failed {
                HStack(spacing: 6) {
                    Image(systemName: "photo")
                    Text("Couldn't load image")
                }
                .font(.caption)
                .foregroundStyle(t.text3)
                .frame(maxWidth: .infinity, minHeight: 120)
                .background(t.container)
            } else {
                ZStack {
                    t.container
                    ProgressView().tint(t.primary)
                }
                .frame(maxWidth: .infinity)
                .aspectRatio(aspectRatio ?? 1.5, contentMode: .fit)
                .frame(minHeight: 120, maxHeight: 320)
            }
        }
        .task(id: cacheKey) {
            if let hit = model.cachedImage(for: cacheKey) {
                image = hit
                return
            }
            if let loaded = await model.loadImage(file: file, thumb: thumb) {
                image = loaded
            } else {
                failed = true
            }
        }
    }
}

struct ImageLightboxView: View {
    let file: String
    let model: Model
    let close: () -> Void
    @Environment(\.tokens) private var t

    @State private var image: UIImage?
    @State private var scale: CGFloat = 1
    @State private var lastScale: CGFloat = 1
    @State private var saved = false
    @GestureState(resetTransaction: Transaction(animation: Motion.spring))
    private var dismissOffset: CGFloat = 0

    var body: some View {
        ZStack {
            Color.black
                .opacity(max(0.25, 1.0 - Double(abs(dismissOffset)) / 360.0))
                .ignoresSafeArea()

            Group {
                if let image {
                    Image(uiImage: image)
                        .resizable()
                        .scaledToFit()
                        .scaleEffect(scale)
                        .gesture(
                            MagnifyGesture()
                                .onChanged { value in
                                    scale = min(5, max(1, lastScale * value.magnification))
                                }
                                .onEnded { _ in
                                    lastScale = scale
                                }
                        )
                        .onTapGesture(count: 2) {
                            withAnimation(Motion.spring) {
                                scale = scale > 1.1 ? 1 : 2.5
                                lastScale = scale
                            }
                        }
                } else {
                    ProgressView().tint(.white)
                }
            }
            .offset(y: dismissOffset)
            .simultaneousGesture(
                DragGesture(minimumDistance: 24)
                    .updating($dismissOffset) { value, state, _ in
                        guard scale <= 1.01 else { return }
                        let dy = value.translation.height
                        let dx = value.translation.width
                        if dy > 0 && abs(dy) > abs(dx) {
                            state = dy
                        }
                    }
                    .onEnded { value in
                        guard scale <= 1.01 else { return }
                        let dy = value.translation.height
                        let dx = value.translation.width
                        guard dy > 0 && abs(dy) > abs(dx) else { return }
                        if dy > 90 || value.predictedEndTranslation.height > 160 {
                            close()
                        }
                    },
                including: scale <= 1.01 ? .all : .subviews
            )

            VStack {
                HStack {
                    Button(action: close) {
                        Image(systemName: "xmark")
                            .font(.system(size: 16, weight: .semibold))
                            .foregroundStyle(.white)
                            .frame(width: 44, height: 44)
                            .background(.ultraThinMaterial, in: Circle())
                            .contentShape(Circle())
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel("Close")
                    Spacer()
                    if let image {
                        Button {
                            UIImageWriteToSavedPhotosAlbum(image, nil, nil, nil)
                            withAnimation(Motion.snappy) { saved = true }
                        } label: {
                            HStack(spacing: 5) {
                                Image(systemName: saved ? "checkmark" : "square.and.arrow.down")
                                Text(saved ? "Saved" : "Save")
                            }
                            .font(.system(size: 14, weight: .semibold))
                            .foregroundStyle(.white)
                            .padding(.horizontal, 14)
                            .frame(height: 42)
                            .background(.ultraThinMaterial, in: Capsule())
                            .contentShape(Capsule())
                        }
                        .buttonStyle(.plain)
                    }
                }
                .padding(.horizontal, 16)
                .padding(.top, 12)
                Spacer()
            }
        }
        .task(id: file) {
            image = await model.loadImage(file: file, thumb: false)
        }
    }
}

// MARK: - Bottom-Pinned Scroll Tracking

/// Non-observed holder for BottomPinState so 60-120 Hz scroll updates never invalidate ScrollView bodies.
@MainActor
final class BottomPinTracker {
    var state: BottomPinState

    init(pinned: Bool = true) {
        self.state = BottomPinState(pinned: pinned)
    }

    func beginPin(now: Double, settleFor: Double = 0.9) {
        state.beginPin(now: now, settleFor: settleFor)
    }

    func unpin(onPinnedChange: ((Bool) -> Void)? = nil) {
        let wasPinned = state.pinned
        state.unpin()
        if state.pinned != wasPinned { onPinnedChange?(state.pinned) }
    }

    func setPinned(_ pinned: Bool) {
        state.pinned = pinned
    }

    func setUserInteracting(_ active: Bool, now: Double? = nil, onPinnedChange: ((Bool) -> Void)? = nil) {
        let wasPinned = state.pinned
        state.setUserInteracting(active, now: now)
        if state.pinned != wasPinned { onPinnedChange?(state.pinned) }
    }

    func updateGeometry(
        oldContentHeight: Double,
        newContentHeight: Double,
        oldViewportHeight: Double,
        newViewportHeight: Double,
        distanceFromBottom: Double,
        loadingOlder: Bool,
        now: Double,
        onPinnedChange: ((Bool) -> Void)? = nil
    ) -> Bool {
        let wasPinned = state.pinned
        let needsRepin = state.updateGeometry(
            oldContentHeight: oldContentHeight,
            newContentHeight: newContentHeight,
            oldViewportHeight: oldViewportHeight,
            newViewportHeight: newViewportHeight,
            distanceFromBottom: distanceFromBottom,
            loadingOlder: loadingOlder,
            now: now
        )
        if state.pinned != wasPinned { onPinnedChange?(state.pinned) }
        return needsRepin
    }
}

private struct ScrollBottomMetrics: Equatable {
    let contentHeight: Double
    let viewportHeight: Double
    let distanceFromBottom: Double
}

@MainActor
private final class ScrollViewHolder {
    weak var scrollView: UIScrollView?
}

/// Captures the enclosing UIScrollView so jump-to-bottom can stop momentum and scroll directly.
private struct ScrollViewIntrospector: UIViewRepresentable {
    let holder: ScrollViewHolder

    func makeUIView(context: Context) -> ProbeView {
        let view = ProbeView()
        view.onAttach = { [weak holder] scrollView in
            if holder?.scrollView !== scrollView {
                holder?.scrollView = scrollView
            }
        }
        return view
    }

    func updateUIView(_ uiView: ProbeView, context: Context) {
        uiView.onAttach = { [weak holder] scrollView in
            if holder?.scrollView !== scrollView {
                holder?.scrollView = scrollView
            }
        }
        uiView.resolveScrollView()
    }

    final class ProbeView: UIView {
        var onAttach: (@MainActor (UIScrollView) -> Void)?

        override init(frame: CGRect) {
            super.init(frame: frame)
            isHidden = true
            isUserInteractionEnabled = false
        }

        required init?(coder: NSCoder) {
            nil
        }

        override func didMoveToSuperview() {
            super.didMoveToSuperview()
            resolveScrollView()
        }

        override func didMoveToWindow() {
            super.didMoveToWindow()
            resolveScrollView()
            DispatchQueue.main.async { [weak self] in
                self?.resolveScrollView()
            }
        }

        func resolveScrollView() {
            var current = superview
            while let view = current {
                if let scrollView = view as? UIScrollView {
                    onAttach?(scrollView)
                    return
                }
                current = view.superview
            }
        }
    }
}

@MainActor
func runBottomSettle(
    proxy: ScrollViewProxy,
    delaysMs: [UInt64] = [30, 70, 150, 250],
    isPinned: @escaping @MainActor () -> Bool,
    isInteracting: @escaping @MainActor () -> Bool,
    isLoadingOlder: @escaping @MainActor () -> Bool = { false },
    needsTick: @escaping @MainActor () -> Bool,
    scrollToBottom: (@MainActor () -> Void)? = nil,
    onFinish: (@MainActor () -> Void)? = nil
) -> Task<Void, Never> {
    Task { @MainActor in
        // Re-anchor across initial LazyVStack measurement passes so tall markdown/image rows settle at the real bottom.
        for delayMs in delaysMs {
            try? await Task.sleep(nanoseconds: delayMs * 1_000_000)
            guard !Task.isCancelled, isPinned(), !isInteracting(), !isLoadingOlder() else { return }
            if needsTick() {
                if let scrollToBottom {
                    scrollToBottom()
                } else {
                    proxy.scrollTo("bottom", anchor: .bottom)
                }
            }
        }
        if let onFinish {
            try? await Task.sleep(nanoseconds: 160 * 1_000_000)
            guard !Task.isCancelled else { return }
            onFinish()
        }
    }
}

extension View {
    /// Tracks bottom-pinning cleanly on iOS 18+ via ScrollGeometry/ScrollPhase and falls back to drag-aware tracking on iOS 17.
    @ViewBuilder
    func trackBottomScroll(
        tracker: BottomPinTracker,
        loadingOlder: Bool = false,
        onPinnedChange: ((Bool) -> Void)? = nil,
        onUserScrollStart: @escaping () -> Void,
        onRepin: @escaping () -> Void
    ) -> some View {
        if #available(iOS 18.0, *) {
            self
                .onScrollPhaseChange { _, newPhase in
                    let now = Date().timeIntervalSinceReferenceDate
                    let touchActive = newPhase == .tracking || newPhase == .interacting
                    if touchActive {
                        onUserScrollStart()
                        tracker.setUserInteracting(true, now: now, onPinnedChange: onPinnedChange)
                    } else if newPhase == .decelerating {
                        // Ignore trailing momentum during an explicit jump-to-bottom settle window.
                        if !tracker.state.isSettling(at: now) {
                            onUserScrollStart()
                            tracker.setUserInteracting(true, now: now, onPinnedChange: onPinnedChange)
                        }
                    } else {
                        tracker.setUserInteracting(false, now: now, onPinnedChange: onPinnedChange)
                    }
                }
                .onScrollGeometryChange(for: ScrollBottomMetrics.self) { geo in
                    let contentHeight = Double(geo.contentSize.height).rounded()
                    let viewportHeight = BottomPinState.visibleViewportHeight(
                        containerHeight: Double(geo.containerSize.height),
                        contentInsetTop: Double(geo.contentInsets.top),
                        contentInsetBottom: Double(geo.contentInsets.bottom)
                    )
                    let distance = BottomPinState.distanceFromBottom(
                        contentHeight: Double(geo.contentSize.height),
                        contentInsetTop: Double(geo.contentInsets.top),
                        contentInsetBottom: Double(geo.contentInsets.bottom),
                        containerHeight: Double(geo.containerSize.height),
                        contentOffsetY: Double(geo.contentOffset.y)
                    )
                    return ScrollBottomMetrics(
                        contentHeight: contentHeight,
                        viewportHeight: viewportHeight,
                        distanceFromBottom: distance
                    )
                } action: { old, new in
                    let needsRepin = tracker.updateGeometry(
                        oldContentHeight: old.contentHeight,
                        newContentHeight: new.contentHeight,
                        oldViewportHeight: old.viewportHeight,
                        newViewportHeight: new.viewportHeight,
                        distanceFromBottom: new.distanceFromBottom,
                        loadingOlder: loadingOlder,
                        now: Date().timeIntervalSinceReferenceDate,
                        onPinnedChange: onPinnedChange
                    )
                    if needsRepin {
                        DispatchQueue.main.async {
                            onRepin()
                        }
                    }
                }
        } else {
            self.simultaneousGesture(
                DragGesture(minimumDistance: 8)
                    .onChanged { value in
                        if !tracker.state.userInteracting {
                            onUserScrollStart()
                            tracker.setUserInteracting(true, onPinnedChange: onPinnedChange)
                        }
                        // Finger dragging down scrolls content up toward older messages.
                        if value.translation.height > 12 {
                            tracker.unpin(onPinnedChange: onPinnedChange)
                        }
                    }
                    .onEnded { _ in
                        tracker.setUserInteracting(false, onPinnedChange: onPinnedChange)
                    }
            )
        }
    }
}
