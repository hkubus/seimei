import SeimeiKit
import SwiftUI

/// Root authenticated shell: Liquid Glass top controls, Chat/Trajectory/Tasks lanes, full-height edge-swipe drawer, and detail stack.
struct MainView: View {
    @Bindable var model: Model
    @Environment(\.tokens) private var t

    private enum DrawerDragState: Equatable {
        case inactive
        case opening(CGFloat)
        case closing(CGFloat)
    }

    private enum DragLock {
        case none
        case tracking
        case rejected
    }

    // Non-observed gesture tracker so rejected vertical scrolls never invalidate MainView.body.
    private final class DrawerGestureTracker {
        var openLock: DragLock = .none
        var openStart: CGPoint?
        var closeLock: DragLock = .none
        var closeStart: CGPoint?
    }

    @State private var drawerOpen = false
    @State private var containerWidth: CGFloat = 390
    @State private var visitedTrajectory = false
    @State private var visitedTasks = false
    @GestureState(resetTransaction: Transaction(animation: Motion.spring))
    private var dragState: DrawerDragState = .inactive
    @State private var gestureTracker = DrawerGestureTracker()

    var body: some View {
        let width = min(312, max(280, containerWidth * 0.82))
        let progress = drawerProgress(width: width)
        let drawerOffset = (progress - 1) * (width + 2)

        ZStack(alignment: .leading) {
            mainStack
                .simultaneousGesture(
                    openDrawerGesture(width: width),
                    including: (!drawerOpen && model.navPath.isEmpty) ? .all : .subviews
                )

            if drawerOpen || progress > 0 {
                drawerOverlay(progress: progress, width: width, drawerOffset: drawerOffset)
            }
        }
        // Measure width in a background reader so NavigationStack stays full-height through safe areas.
        .background {
            GeometryReader { geo in
                Color.clear
                    .onAppear { containerWidth = geo.size.width }
                    .onChange(of: geo.size.width) { _, w in containerWidth = w }
            }
        }
        .sensoryFeedback(.impact(weight: .light), trigger: drawerOpen)
        .sensoryFeedback(.selection, trigger: model.destination)
        .onChange(of: drawerOpen) { _, isOpen in
            if isOpen {
                Task { await model.refreshWatches(force: false) }
            }
        }
        .onChange(of: dragState) { _, next in
            if next == .inactive {
                gestureTracker.openLock = .none
                gestureTracker.openStart = nil
                gestureTracker.closeLock = .none
                gestureTracker.closeStart = nil
            }
        }
        .sheet(isPresented: $model.showCreateThreadSheet) {
            ThreadFormSheet(editing: nil, model: model)
        }
        .sheet(item: Binding(
            get: { model.settingsThreadId.map { ThreadIdBox(id: $0) } },
            set: { if $0 == nil { model.settingsThreadId = nil } }
        )) { box in
            ThreadSettingsSheet(threadId: box.id, model: model)
        }
    }

    // MARK: - Navigation Stack & Header

    private var mainStack: some View {
        NavigationStack(path: $model.navPath) {
            destinationHost
                .frame(maxWidth: .infinity, maxHeight: .infinity)
                .background(t.surfaceLow, ignoresSafeAreaEdges: .bottom)
                .safeAreaInset(edge: .top, spacing: 0) {
                    VStack(spacing: 0) {
                        topHeader
                        if model.destination == .chat {
                            laneTabs
                        }
                        if model.showUpdateBanner {
                            updateBanner
                        }
                    }
                    .background(t.surface)
                    .animation(Motion.snappy, value: model.showUpdateBanner)
                }
                .toolbar(.hidden, for: .navigationBar)
                .background(
                    InteractivePopEnabler(
                        enabled: !drawerOpen && !model.navPath.isEmpty,
                        depth: model.navPath.count
                    )
                    .frame(width: 0, height: 0)
                    .allowsHitTesting(false)
                )
                .navigationDestination(for: DetailRoute.self) { route in
                    destinationView(for: route)
                }
        }
        .tint(t.primary)
    }

    @ViewBuilder
    private func destinationView(for route: DetailRoute) -> some View {
        switch route {
        case .worker(let id):
            WorkerDetailView(workerId: id, model: model)
        case .session(let pid):
            SessionDetailView(pid: pid, model: model)
        case .swarm(let id):
            SwarmDetailView(swarmId: id, model: model)
        }
    }

    private var harnessSubtitle: String? {
        if let th = model.activeThread {
            if !th.project.isEmpty && th.project != th.name {
                return th.project
            }
            let h = th.harness.trimmingCharacters(in: .whitespacesAndNewlines)
            let name = h.hasPrefix("acp:") ? String(h.dropFirst(4)) : h
            return name.isEmpty ? nil : "on \(name)"
        }
        let trimmed = model.harness.trimmingCharacters(in: .whitespacesAndNewlines)
        let name = trimmed.hasPrefix("acp:") ? String(trimmed.dropFirst(4)) : trimmed
        return name.isEmpty ? nil : "on \(name)"
    }

    private var headerStatus: (text: String, color: Color)? {
        if model.destination != .chat && !model.online, let since = model.awaySince {
            return ("Offline since \(shortClock(since.timeIntervalSince1970))", t.error)
        }
        if !model.online && model.awaySince == nil {
            return ("Connecting\u{2026}", t.primary)
        }
        if model.online && !model.dispatcherConnected && model.destination == .chat && model.activeThreadId == nil {
            return ("Session starting\u{2026}", t.primary)
        }
        return nil
    }

    private var topHeader: some View {
        HStack(spacing: 10) {
            MenuBadgeButton(model: model, action: openDrawer)

            VStack(alignment: .leading, spacing: 1) {
                HStack(alignment: .firstTextBaseline, spacing: 7) {
                    Text(title)
                        .font(.system(size: 20, weight: .semibold))
                        .foregroundStyle(t.text)
                        .lineLimit(1)
                    if model.destination == .chat, let h = harnessSubtitle {
                        Text(h)
                            .font(.system(size: 12, weight: .medium))
                            .foregroundStyle(t.text3)
                            .lineLimit(1)
                    }
                }
                if let st = headerStatus {
                    Text(st.text)
                        .font(.system(size: 12, weight: .medium).monospacedDigit())
                        .foregroundStyle(st.color)
                        .lineLimit(1)
                }
            }

            Spacer(minLength: 8)

            if !model.online && model.awaySince == nil {
                ProgressView()
                    .controlSize(.small)
                    .tint(t.text3)
                    .frame(width: 34, height: 34)
                    .glassSurface(in: Circle(), tint: t.container)
                    .transition(.scale(scale: 0.8).combined(with: .opacity))
            }

            if model.destination == .chat, let tid = model.activeThreadId {
                Button {
                    model.settingsThreadId = tid
                } label: {
                    Image(systemName: "slider.horizontal.3")
                        .font(.system(size: 16, weight: .semibold))
                        .foregroundStyle(t.text)
                        .frame(width: 42, height: 42)
                        .glassSurface(in: Circle(), tint: t.container, interactive: true)
                        .contentShape(Circle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel("Thread settings")
            }

            if model.destination == .chat {
                Button {
                    model.showCreateThreadSheet = true
                } label: {
                    Image(systemName: "plus")
                        .font(.system(size: 17, weight: .semibold))
                        .foregroundStyle(t.text)
                        .frame(width: 42, height: 42)
                        .glassSurface(in: Circle(), tint: t.container, interactive: true)
                        .contentShape(Circle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel("Add project thread")
            }
        }
        .padding(.horizontal, 14)
        .padding(.top, 4)
        .padding(.bottom, 6)
        .animation(Motion.snappy, value: model.online)
    }

    private var updateBanner: some View {
        HStack(spacing: 10) {
            Image(systemName: "arrow.up.circle")
                .font(.system(size: 15, weight: .semibold))
                .foregroundStyle(t.onPrimaryContainer)
            VStack(alignment: .leading, spacing: 1) {
                Text("Server is ahead of this iOS build")
                    .font(.system(size: 13, weight: .semibold))
                    .foregroundStyle(t.onPrimaryContainer)
                    .lineLimit(1)
                Text(updateBannerDetail)
                    .font(.system(size: 11, weight: .medium).monospacedDigit())
                    .foregroundStyle(t.onPrimaryContainer.opacity(0.8))
                    .lineLimit(1)
            }
            Spacer(minLength: 4)
            Button {
                withAnimation(Motion.snappy) {
                    model.dismissUpdateBanner()
                }
            } label: {
                Image(systemName: "xmark")
                    .font(.system(size: 12, weight: .semibold))
                    .foregroundStyle(t.onPrimaryContainer.opacity(0.8))
                    .frame(width: 28, height: 28)
                    .contentShape(Circle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel("Dismiss update notice")
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 8)
        .background(t.primaryContainer, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
        .padding(.horizontal, 12)
        .padding(.top, 4)
        .padding(.bottom, 6)
        .transition(.move(edge: .top).combined(with: .opacity))
    }

    private var updateBannerDetail: String {
        let proto = model.serverBuild.clientProtocol.map { "v\($0)" } ?? ""
        let commit = model.serverBuild.buildCommit.map { " (\($0))" } ?? ""
        let prefix = proto.isEmpty ? "Rebuild in Xcode" : "Server \(proto)\(commit) · app v\(AppInfo.clientProtocol) - rebuild in Xcode"
        return prefix
    }

    /// Chat | Trajectory | Tasks lane tabs matching Android's LaneTabs.
    private var laneTabs: some View {
        HStack(spacing: 4) {
            laneTab(label: "Chat", id: "c")
            laneTab(label: "Trajectory", id: "t")
            laneTab(label: "Tasks", id: "k")
            Spacer()
        }
        .padding(.horizontal, 12)
        .padding(.bottom, 2)
    }

    private func laneTab(label: String, id: String) -> some View {
        let selected = model.chatLane == id
        return Button {
            withAnimation(Motion.spring) {
                model.chatLane = id
            }
        } label: {
            VStack(spacing: 0) {
                Text(label)
                    .font(.system(size: 14, weight: selected ? .semibold : .medium))
                    .foregroundStyle(selected ? t.text : t.text3)
                    .padding(.horizontal, 12)
                    .frame(height: 38)
                UnevenRoundedRectangle(
                    topLeadingRadius: 3, bottomLeadingRadius: 0,
                    bottomTrailingRadius: 0, topTrailingRadius: 3
                )
                .fill(selected ? t.primary : Color.clear)
                .frame(height: 3)
                .padding(.horizontal, 8)
            }
            .fixedSize(horizontal: true, vertical: false)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
    }

    // MARK: - Scrim & Interactive Drawer Gestures

    private func drawerOverlay(progress: CGFloat, width: CGFloat, drawerOffset: CGFloat) -> some View {
        ZStack(alignment: .leading) {
            Color.black
                .opacity(0.45 * Double(progress))
                .ignoresSafeArea()
                .contentShape(Rectangle())
                .onTapGesture {
                    closeDrawer()
                }

            DrawerSheet(
                model: model,
                progress: progress,
                drawerWidth: width,
                close: closeDrawer
            )
            .offset(x: drawerOffset)
        }
        .allowsHitTesting(drawerOpen)
        .accessibilityHidden(!drawerOpen)
        .simultaneousGesture(
            closeDrawerGesture(width: width),
            including: drawerOpen ? .all : .subviews
        )
    }

    private func drawerProgress(width: CGFloat) -> CGFloat {
        guard width > 0 else { return 0 }
        let base: CGFloat = drawerOpen ? width : 0
        let delta: CGFloat
        switch dragState {
        case .opening(let dx): delta = dx
        case .closing(let dx): delta = dx
        case .inactive: delta = 0
        }
        return min(1, max(0, (base + delta) / width))
    }

    private func openDrawerGesture(width: CGFloat) -> some Gesture {
        let tracker = gestureTracker
        return DragGesture(minimumDistance: 20, coordinateSpace: .global)
            .updating($dragState) { value, state, _ in
                guard !drawerOpen && model.navPath.isEmpty else { return }
                if tracker.openStart != value.startLocation {
                    tracker.openStart = value.startLocation
                    tracker.openLock = .none
                }
                if tracker.openLock == .rejected { return }
                switch state {
                case .inactive:
                    let nearEdge = value.startLocation.x <= 48
                    let dx = value.translation.width
                    let dy = value.translation.height
                    if nearEdge && dx > 0 && abs(dx) > abs(dy) * 1.15 {
                        tracker.openLock = .tracking
                        state = .opening(max(0, min(width, dx)))
                    } else {
                        tracker.openLock = .rejected
                    }
                case .opening:
                    state = .opening(max(0, min(width, value.translation.width)))
                case .closing:
                    break
                }
            }
            .onChanged { value in
                guard !drawerOpen && model.navPath.isEmpty else { return }
                if tracker.openStart != value.startLocation {
                    tracker.openStart = value.startLocation
                    tracker.openLock = .none
                }
                if tracker.openLock == .none {
                    let nearEdge = value.startLocation.x <= 48
                    let dx = value.translation.width
                    let dy = value.translation.height
                    if nearEdge && dx > 0 && abs(dx) > abs(dy) * 1.15 {
                        tracker.openLock = .tracking
                        dismissKeyboard()
                    } else {
                        tracker.openLock = .rejected
                    }
                } else if tracker.openLock == .tracking {
                    dismissKeyboard()
                }
            }
            .onEnded { value in
                let wasTracking = tracker.openLock == .tracking
                tracker.openLock = .none
                tracker.openStart = nil
                guard wasTracking else { return }
                let shouldOpen = value.translation.width > width * 0.30
                    || value.predictedEndTranslation.width > width * 0.48
                if shouldOpen {
                    withAnimation(Motion.spring) {
                        drawerOpen = true
                    }
                }
            }
    }

    private func closeDrawerGesture(width: CGFloat) -> some Gesture {
        let tracker = gestureTracker
        return DragGesture(minimumDistance: 20, coordinateSpace: .global)
            .updating($dragState) { value, state, _ in
                guard drawerOpen else { return }
                if tracker.closeStart != value.startLocation {
                    tracker.closeStart = value.startLocation
                    tracker.closeLock = .none
                }
                if tracker.closeLock == .rejected { return }
                switch state {
                case .inactive:
                    let dx = value.translation.width
                    let dy = value.translation.height
                    if dx < 0 && abs(dx) > abs(dy) {
                        tracker.closeLock = .tracking
                        state = .closing(min(0, max(-width, dx)))
                    } else {
                        tracker.closeLock = .rejected
                    }
                case .closing:
                    state = .closing(min(0, max(-width, value.translation.width)))
                case .opening:
                    break
                }
            }
            .onChanged { value in
                guard drawerOpen else { return }
                if tracker.closeStart != value.startLocation {
                    tracker.closeStart = value.startLocation
                    tracker.closeLock = .none
                }
                if tracker.closeLock == .none {
                    let dx = value.translation.width
                    let dy = value.translation.height
                    tracker.closeLock = (dx < 0 && abs(dx) > abs(dy)) ? .tracking : .rejected
                }
            }
            .onEnded { value in
                let wasTracking = tracker.closeLock == .tracking
                tracker.closeLock = .none
                tracker.closeStart = nil
                guard wasTracking else { return }
                let shouldClose = value.translation.width < -width * 0.28
                    || value.predictedEndTranslation.width < -width * 0.45
                if shouldClose {
                    withAnimation(Motion.spring) {
                        drawerOpen = false
                    }
                }
            }
    }

    private func openDrawer() {
        dismissKeyboard()
        withAnimation(Motion.spring) {
            drawerOpen = true
        }
    }

    private func closeDrawer() {
        withAnimation(Motion.spring) {
            drawerOpen = false
        }
    }

    // MARK: - Destination Content (sheet surfaceLow with 28 pt top corners)

    @ViewBuilder
    private var destinationHost: some View {
        ZStack {
            switch model.destination {
            case .chat:
                chatLanesContent
            case .search:
                SearchView(model: model)
            case .agents:
                AgentsView(model: model)
            case .watches:
                WatchesView(model: model)
            case .files:
                FilesView(model: model)
            case .usage:
                UsageView(model: model)
            case .settings:
                SettingsView(model: model)
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(t.surfaceLow, ignoresSafeAreaEdges: .bottom)
        // Round only the top corners against the header without clipping the bottom safe area.
        .overlay(alignment: .top) {
            TopCornerCutout(radius: 28)
                .fill(t.surface, style: FillStyle(eoFill: true))
                .frame(height: 44)
                .clipped()
                .allowsHitTesting(false)
        }
        .animation(Motion.snappy, value: model.destination)
    }

    @ViewBuilder
    private var chatLanesContent: some View {
        ZStack {
            let isChat = model.chatLane != "t" && model.chatLane != "k"
            ChatView(model: model, lane: "c")
                .opacity(isChat ? 1 : 0)
                .allowsHitTesting(isChat)
                .accessibilityHidden(!isChat)
                .zIndex(isChat ? 1 : 0)

            if visitedTrajectory || model.chatLane == "t" {
                let isTraj = model.chatLane == "t"
                ChatView(model: model, lane: "t")
                    .opacity(isTraj ? 1 : 0)
                    .allowsHitTesting(isTraj)
                    .accessibilityHidden(!isTraj)
                    .zIndex(isTraj ? 1 : 0)
            }

            if visitedTasks || model.chatLane == "k" {
                let isTasks = model.chatLane == "k"
                TasksView(model: model)
                    .opacity(isTasks ? 1 : 0)
                    .allowsHitTesting(isTasks)
                    .accessibilityHidden(!isTasks)
                    .zIndex(isTasks ? 1 : 0)
            }
        }
        .onChange(of: model.chatLane, initial: true) { _, lane in
            if lane == "t" { visitedTrajectory = true }
            if lane == "k" { visitedTasks = true }
        }
    }

    private var title: String {
        switch model.destination {
        case .chat: return model.activeThread?.name ?? model.brand
        case .search: return "Search"
        case .agents: return "Agents"
        case .watches: return "Watches"
        case .files: return "Files"
        case .usage: return "Usage"
        case .settings: return "Settings"
        }
    }
}

private struct ThreadIdBox: Identifiable {
    let id: String
}

/// Full-height edge-to-edge navigation sidebar matching Android's DrawerSheet.
struct DrawerSheet: View {
    @Bindable var model: Model
    let progress: CGFloat
    let drawerWidth: CGFloat
    let close: () -> Void
    @Environment(\.tokens) private var t
    @State private var archivedExpanded = false

    private var openThreads: [ThreadInfo] {
        model.threads
            .filter { !$0.archived }
            .sorted { a, b in
                if a.pinned != b.pinned { return a.pinned }
                let ta = a.updated > 0 ? a.updated : a.created
                let tb = b.updated > 0 ? b.updated : b.created
                return ta > tb
            }
    }

    private enum RecentAgent: Identifiable {
        case worker(WorkerInfo)
        case session(SessionInfo)

        var id: String {
            switch self {
            case .worker(let w): return "w:\(w.id)"
            case .session(let s): return "s:\(s.pid)"
            }
        }
        var name: String {
            switch self {
            case .worker(let w): return w.name
            case .session(let s): return s.name
            }
        }
        var project: String {
            switch self {
            case .worker(let w): return w.project
            case .session(let s): return s.project
            }
        }
        var uiState: String {
            switch self {
            case .worker(let w):
                if w.state == "asking" { return "ask" }
                if w.state == "running" || w.state == "starting" { return "work" }
                return "done"
            case .session(let s):
                return s.uiState
            }
        }
        var updated: Double {
            switch self {
            case .worker(let w): return w.updated
            case .session(let s): return s.updated
            }
        }
        var rank: Int {
            switch uiState {
            case "ask": return 0
            case "work": return 1
            default: return 2
            }
        }
    }

    private var recentAgents: [RecentAgent] {
        // Swarm members and thread-owned workers show in their group, not as standalone rows.
        let ws = model.workers
            .filter { !$0.archived && $0.state != "released" && $0.swarmId.isEmpty && $0.ownerThread.isEmpty }
            .map(RecentAgent.worker)
        let ss = model.sessions.filter { !$0.archived }.map(RecentAgent.session)
        return Array((ws + ss).sorted {
            if $0.rank != $1.rank { return $0.rank < $1.rank }
            return $0.updated > $1.updated
        }.prefix(4))
    }

    private var recentWatches: [WatchRule] {
        Array(model.watches.prefix(3))
    }

    var body: some View {
        ZStack(alignment: .leading) {
            drawerBackground

            VStack(spacing: 0) {
                ScrollView(showsIndicators: false) {
                    VStack(alignment: .leading, spacing: 2) {
                        brandAndThreadsSection
                        drawerRule
                        searchItem
                        drawerRule
                        agentsSection
                        drawerRule
                        watchesSection
                        drawerRule
                        filesItem
                    }
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(.horizontal, 12)
                    .padding(.top, 12)
                    .padding(.bottom, 12)
                }

                drawerFooter
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
        }
        .frame(width: drawerWidth)
        .contentShape(Rectangle())
    }

    private var drawerBackground: some View {
        UnevenRoundedRectangle(
            topLeadingRadius: 0,
            bottomLeadingRadius: 0,
            bottomTrailingRadius: 20,
            topTrailingRadius: 20,
            style: .continuous
        )
        .fill(t.container)
        .padding(.leading, -36)
        .shadow(color: .black.opacity(0.32 * Double(progress)), radius: 22, x: 4, y: 0)
        .ignoresSafeArea()
    }

    // MARK: - Sections

    private func threadInitial(_ name: String, _ project: String) -> String {
        let pick: (String) -> Character? = { $0.first(where: { $0.isLetter || $0.isNumber }) }
        if let ch = pick(name) ?? pick(project) {
            return String(ch).uppercased()
        }
        return "P"
    }

    private func shortThreadCwd(_ cwd: String) -> String {
        let parts = cwd.split(separator: "/").map(String.init).filter { !$0.isEmpty }
        if parts.isEmpty { return "" }
        if parts.count == 1 { return "/\(parts[0])" }
        if parts.count == 2 && (parts[0] == "home" || parts[0] == "Users") { return "~" }
        return "\(parts[parts.count - 2])/\(parts[parts.count - 1])"
    }

    private func threadSubtitle(_ th: ThreadInfo) -> String {
        let cwdShort = shortThreadCwd(th.cwd)
        let proj = th.project.trimmingCharacters(in: .whitespacesAndNewlines)
        let name = th.name.trimmingCharacters(in: .whitespacesAndNewlines)
        let differs = !proj.isEmpty && proj.caseInsensitiveCompare(name) != .orderedSame
        if differs && !cwdShort.isEmpty { return "\(proj) - \(cwdShort)" }
        if differs { return proj }
        return cwdShort.isEmpty ? "Project thread" : cwdShort
    }

    @ViewBuilder
    private var brandAndThreadsSection: some View {
        let chatBadge = model.unreadChat
        drawerItem(
            label: model.brand,
            selected: model.destination == .chat && model.activeThreadId == nil && model.navPath.isEmpty,
            badge: chatBadge > 0 ? (chatBadge > 99 ? "99+" : "\(chatBadge)") : nil
        ) {
            ZStack {
                Circle().fill(t.primaryContainer).frame(width: 26, height: 26)
                SeimanGlyph(size: 16, color: t.onPrimaryContainer)
            }
        } action: {
            withAnimation(Motion.snappy) { model.selectThread(nil) }
            close()
        }

        VStack(alignment: .leading, spacing: 4) {
            ForEach(openThreads) { th in
                let isSelected = model.destination == .chat && model.activeThreadId == th.id && model.navPath.isEmpty
                let isAsk = th.pendingCards > 0 || !th.card.isEmpty
                let isWorking = th.busy || th.state == "running" || th.state == "starting"
                let hasUnread = th.unreadCount > 0 && !isSelected
                let badgeText: String? = {
                    if th.pendingCards > 0 { return th.pendingCards > 99 ? "99+" : "\(th.pendingCards)" }
                    if hasUnread { return th.unreadCount > 99 ? "99+" : "\(th.unreadCount)" }
                    return nil
                }()
                let subText = isAsk ? "Needs approval" : (isWorking ? "Working..." : threadSubtitle(th))
                let subColor: Color = {
                    if isSelected { return isAsk || isWorking ? t.onPrimaryContainer : t.onPrimaryContainer.opacity(0.78) }
                    if isAsk { return t.warn }
                    if isWorking { return t.primary }
                    return t.text3
                }()
                let ts = th.updated > 0 ? th.updated : th.created
                let timeText: String = {
                    guard badgeText == nil, ts > 0 else { return "" }
                    return isWorking ? shortAge(ts) : whenText(ts)
                }()
                Button {
                    withAnimation(Motion.snappy) { model.selectThread(th.id) }
                    close()
                } label: {
                    HStack(spacing: 10) {
                        ZStack {
                            RoundedRectangle(cornerRadius: 10, style: .continuous)
                                .fill(isAsk ? t.warn : (isWorking || isSelected ? t.primary : t.tonal))
                                .frame(width: 30, height: 30)
                            if isAsk {
                                Image(systemName: "questionmark")
                                    .font(.system(size: 14, weight: .bold))
                                    .foregroundStyle(t.onWarn)
                            } else if isWorking {
                                Image(systemName: "sparkles")
                                    .font(.system(size: 14, weight: .semibold))
                                    .foregroundStyle(t.onPrimary)
                            } else {
                                Text(threadInitial(th.name, th.project))
                                    .font(.system(size: 13.5, weight: .bold))
                                    .foregroundStyle(isSelected ? t.onPrimary : t.onTonal)
                            }
                        }

                        VStack(alignment: .leading, spacing: 1) {
                            HStack(spacing: 5) {
                                Text(th.name)
                                    .font(.system(size: 14, weight: (isSelected || hasUnread || isAsk) ? .semibold : .medium))
                                    .foregroundStyle(isSelected ? t.onPrimaryContainer : (isAsk ? t.warn : t.text))
                                    .lineLimit(1)
                                if th.pinned {
                                    Image(systemName: "pin.fill")
                                        .font(.system(size: 10))
                                        .foregroundStyle(isSelected ? t.onPrimaryContainer.opacity(0.8) : t.text3)
                                }
                            }
                            Text(subText)
                                .font(.system(size: 12, weight: (isAsk || isWorking) ? .medium : .regular))
                                .foregroundStyle(subColor)
                                .lineLimit(1)
                        }

                        Spacer(minLength: 4)

                        if let badgeText {
                            Text(badgeText)
                                .font(.system(size: 11, weight: .bold).monospacedDigit())
                                .foregroundStyle(isAsk ? t.onWarn : t.onPrimary)
                                .padding(.horizontal, 6)
                                .padding(.vertical, 2)
                                .background(isAsk ? t.warn : t.primary, in: Capsule())
                        } else if !timeText.isEmpty {
                            Text(timeText)
                                .font(.system(size: 11.5).monospacedDigit())
                                .foregroundStyle(isSelected ? t.onPrimaryContainer.opacity(0.75) : t.text3)
                        }
                    }
                    .padding(.horizontal, 10)
                    .padding(.vertical, 7)
                    .frame(minHeight: 50)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .background(
                        isSelected ? t.primaryContainer : t.containerHigh.opacity(0.45),
                        in: RoundedRectangle(cornerRadius: 14, style: .continuous)
                    )
                    .contentShape(RoundedRectangle(cornerRadius: 14, style: .continuous))
                }
                .buttonStyle(.plain)
                .contextMenu {
                    Button {
                        model.toggleThreadPinned(id: th.id, pinned: !th.pinned)
                    } label: {
                        Label(th.pinned ? "Unpin" : "Pin", systemImage: th.pinned ? "pin.slash" : "pin")
                    }
                    Button {
                        close()
                        model.settingsThreadId = th.id
                    } label: {
                        Label("Thread settings", systemImage: "slider.horizontal.3")
                    }
                    Button {
                        model.setThreadArchived(id: th.id, archived: true)
                    } label: {
                        Label("Archive", systemImage: "archivebox")
                    }
                }
            }

            Button {
                close()
                model.showCreateThreadSheet = true
            } label: {
                HStack(spacing: 10) {
                    ZStack {
                        RoundedRectangle(cornerRadius: 7, style: .continuous)
                            .fill(t.tonal.opacity(0.8))
                            .frame(width: 24, height: 24)
                        Image(systemName: "plus")
                            .font(.system(size: 13, weight: .semibold))
                            .foregroundStyle(t.onTonal)
                    }
                    Text("New project")
                        .font(.system(size: 13, weight: .medium))
                        .foregroundStyle(t.text2)
                    Spacer()
                }
                .padding(.horizontal, 10)
                .padding(.vertical, 6)
                .frame(minHeight: 40)
                .frame(maxWidth: .infinity, alignment: .leading)
                .overlay {
                    RoundedRectangle(cornerRadius: 12, style: .continuous)
                        .stroke(t.outlineVariant.opacity(0.55), lineWidth: 1)
                }
                .contentShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
            }
            .buttonStyle(.plain)
            .accessibilityLabel("New project")

            if model.threadsArchived > 0 {
                Button {
                    withAnimation(Motion.snappy) { archivedExpanded.toggle() }
                    if archivedExpanded {
                        Task { await model.refreshThreads(includeArchived: true) }
                    }
                } label: {
                    HStack(spacing: 6) {
                        Image(systemName: archivedExpanded ? "chevron.down" : "chevron.right")
                            .font(.system(size: 11, weight: .semibold))
                            .foregroundStyle(t.text3)
                        Text("Archived (\(model.threadsArchived))")
                            .font(.system(size: 12.5, weight: .medium))
                            .foregroundStyle(t.text3)
                        Spacer()
                    }
                    .padding(.horizontal, 12)
                    .frame(minHeight: 32)
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)

                if archivedExpanded {
                    let archived = (model.allThreads ?? []).filter(\.archived).sorted { $0.updated > $1.updated }
                    ForEach(archived) { th in
                        let isSelected = model.destination == .chat && model.activeThreadId == th.id && model.navPath.isEmpty
                        Button {
                            withAnimation(Motion.snappy) { model.selectThread(th.id) }
                            close()
                        } label: {
                            Text(th.name)
                                .font(.system(size: 13))
                                .foregroundStyle(isSelected ? t.onPrimaryContainer : t.text3)
                                .lineLimit(1)
                                .padding(.leading, 22)
                                .padding(.trailing, 12)
                                .frame(minHeight: 32)
                                .frame(maxWidth: .infinity, alignment: .leading)
                                .background(isSelected ? t.primaryContainer : Color.clear, in: Capsule())
                                .contentShape(Capsule())
                        }
                        .buttonStyle(.plain)
                        .contextMenu {
                            Button {
                                model.setThreadArchived(id: th.id, archived: false)
                            } label: {
                                Label("Unarchive", systemImage: "tray.and.arrow.up")
                            }
                        }
                    }
                }
            }
        }
        .padding(.leading, 10)
        .overlay(alignment: .leading) {
            Rectangle()
                .fill(t.outlineVariant.opacity(0.75))
                .frame(width: 2)
        }
        .padding(.leading, 12)
        .padding(.top, 4)
        .padding(.bottom, 6)
    }

    @ViewBuilder
    private var searchItem: some View {
        drawerItem(label: "Search", selected: model.destination == .search && model.navPath.isEmpty) {
            Image(systemName: "magnifyingglass").font(.system(size: 16))
        } action: {
            select(.search)
        }
    }

    @ViewBuilder
    private var agentsSection: some View {
        sectionHeader("Agents", selected: model.destination == .agents && model.navPath.isEmpty) {
            select(.agents)
        }
        ForEach(recentAgents) { agent in
            let isSelected: Bool = {
                switch agent {
                case .worker(let w): return model.navPath.last == .worker(w.id)
                case .session(let s): return model.navPath.last == .session(s.pid)
                }
            }()
            let timeText: String = {
                guard agent.updated > 0 else { return "" }
                return agent.uiState == "done" ? whenText(agent.updated) : shortAge(agent.updated)
            }()
            drawerItem(
                label: agent.name,
                sub: (agent.project.isEmpty || agent.project == agent.name) ? "" : agent.project,
                selected: isSelected,
                trailText: timeText
            ) {
                agentMiniTile(agent)
            } action: {
                withAnimation(Motion.snappy) {
                    switch agent {
                    case .worker(let w): model.openWorker(w.id)
                    case .session(let s): model.openSession(s.pid)
                    }
                }
                close()
            }
        }
    }

    @ViewBuilder
    private var watchesSection: some View {
        sectionHeader("Watches", selected: model.destination == .watches && model.navPath.isEmpty) {
            select(.watches)
        }
        ForEach(recentWatches) { rule in
            drawerItem(
                label: rule.title.isEmpty ? rule.sub : rule.title,
                selected: false,
                trailText: (rule.group == "time" && rule.at > 0) ? dueLabel(rule.at) : ""
            ) {
                Image(systemName: watchIcon(rule.group)).font(.system(size: 16))
            } action: {
                select(.watches)
            }
        }
    }

    private var filesItem: some View {
        drawerItem(label: "Files", selected: model.destination == .files && model.navPath.isEmpty) {
            Image(systemName: "photo.on.rectangle.angled").font(.system(size: 16))
        } action: {
            select(.files)
        }
    }

    private var drawerFooter: some View {
        VStack(alignment: .leading, spacing: 2) {
            drawerRule
            let pctText = model.fiveHourUtilization.map { "\(Int(($0 * 100).rounded()))%" } ?? ""
            drawerItem(
                label: "Usage",
                selected: model.destination == .usage && model.navPath.isEmpty,
                trailText: pctText
            ) {
                UsageRing(fraction: model.fiveHourUtilization ?? 0)
            } action: {
                select(.usage)
            }
            drawerItem(label: "Settings", selected: model.destination == .settings && model.navPath.isEmpty) {
                Image(systemName: "slider.horizontal.3").font(.system(size: 16))
            } action: {
                select(.settings)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(.horizontal, 12)
        .padding(.bottom, 10)
    }

    // MARK: - Row Builders

    private func select(_ dest: Destination) {
        withAnimation(Motion.snappy) {
            model.navigate(to: dest)
        }
        close()
    }

    private var drawerRule: some View {
        Rectangle()
            .fill(t.containerHighest)
            .frame(height: 1)
            .padding(.horizontal, 14)
            .padding(.vertical, 6)
    }

    private func sectionHeader(_ label: String, selected: Bool, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            HStack(spacing: 8) {
                Text(label)
                    .font(.system(size: 13, weight: .semibold))
                    .foregroundStyle(selected ? t.primary : t.text2)
                Spacer(minLength: 8)
                Image(systemName: "chevron.right")
                    .font(.system(size: 11, weight: .semibold))
                    .foregroundStyle(selected ? t.primary : t.text3)
            }
            .padding(.horizontal, 14)
            .frame(maxWidth: .infinity, minHeight: 42, alignment: .leading)
            .contentShape(Rectangle())
        }
        .buttonStyle(DrawerRowButtonStyle(selected: selected, tokens: t))
    }

    private func drawerItem<Icon: View>(
        label: String,
        sub: String = "",
        selected: Bool,
        badge: String? = nil,
        badgeWarn: Bool = false,
        trailText: String = "",
        busy: Bool = false,
        @ViewBuilder icon: () -> Icon,
        action: @escaping () -> Void
    ) -> some View {
        Button(action: action) {
            HStack(spacing: 12) {
                icon()
                    .frame(width: 26, height: 26)
                    .foregroundStyle(selected ? t.onPrimaryContainer : t.text2)
                VStack(alignment: .leading, spacing: 1) {
                    Text(label)
                        .font(.system(size: 14, weight: selected ? .semibold : .medium))
                        .foregroundStyle(selected ? t.onPrimaryContainer : t.text)
                        .lineLimit(1)
                    if !sub.isEmpty {
                        Text(sub)
                            .font(.system(size: 11))
                            .foregroundStyle(selected ? t.onPrimaryContainer.opacity(0.75) : t.text3)
                            .lineLimit(1)
                    }
                }
                Spacer(minLength: 8)
                if busy {
                    ProgressView()
                        .controlSize(.mini)
                        .tint(selected ? t.onPrimaryContainer : t.primary)
                } else if let badge {
                    Text(badge)
                        .font(.system(size: 12, weight: .semibold).monospacedDigit())
                        .foregroundStyle(badgeWarn ? t.onWarn : (selected ? t.onPrimaryContainer : t.primary))
                        .padding(.horizontal, badgeWarn ? 7 : 0)
                        .padding(.vertical, badgeWarn ? 2 : 0)
                        .background(badgeWarn ? AnyShapeStyle(t.warn) : AnyShapeStyle(Color.clear), in: Capsule())
                } else if !trailText.isEmpty {
                    Text(trailText)
                        .font(.system(size: 12).monospacedDigit())
                        .foregroundStyle(selected ? t.onPrimaryContainer.opacity(0.8) : t.text3)
                }
            }
            .padding(.horizontal, 14)
            .frame(maxWidth: .infinity, minHeight: 48, alignment: .leading)
            .contentShape(Rectangle())
        }
        .buttonStyle(DrawerRowButtonStyle(selected: selected, tokens: t))
    }

    private func agentMiniTile(_ agent: RecentAgent) -> some View {
        let (bg, fg, sym): (Color, Color, String) = {
            switch agent {
            case .worker(let w):
                switch w.state {
                case "asking": return (t.warn, t.onWarn, "questionmark")
                case "running", "starting": return (t.primary, t.onPrimary, "sparkles")
                case "failed": return (t.containerHigh, t.error, "exclamationmark")
                case "stopped": return (t.containerHigh, t.text2, "stop.fill")
                default: return (t.containerHigh, t.text2, "checkmark")
                }
            case .session(let s):
                switch s.uiState {
                case "ask": return (t.warn, t.onWarn, "questionmark")
                case "work": return (t.primary, t.onPrimary, "terminal")
                default: return (t.containerHighest, t.text2, "clock")
                }
            }
        }()
        return ZStack {
            Circle().fill(bg).frame(width: 24, height: 24)
            Image(systemName: sym).font(.system(size: 11, weight: .bold)).foregroundStyle(fg)
        }
    }
}

/// Circular usage progress ring matching Android's UsageRing in the drawer footer.
struct UsageRing: View {
    let fraction: Double
    @Environment(\.tokens) private var t

    var body: some View {
        let clamped = min(max(fraction, 0), 1)
        let color = clamped >= 0.85 ? t.error : (clamped >= 0.65 ? t.warn : t.primary)
        ZStack {
            Circle()
                .stroke(t.containerHighest, lineWidth: 2.5)
            Circle()
                .trim(from: 0, to: clamped)
                .stroke(color, style: StrokeStyle(lineWidth: 2.5, lineCap: .round))
                .rotationEffect(.degrees(-90))
        }
        .frame(width: 20, height: 20)
    }
}

func watchIcon(_ group: String) -> String {
    switch group {
    case "time": return "clock"
    case "exits": return "terminal"
    case "hook": return "link"
    case "reboot": return "arrow.clockwise"
    default: return "bell.badge"
    }
}

/// Full-width tactile button style for sidebar rows and section headers.
private struct DrawerRowButtonStyle: ButtonStyle {
    let selected: Bool
    let tokens: Tokens

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(
                fill(pressed: configuration.isPressed),
                in: RoundedRectangle(cornerRadius: 24, style: .continuous)
            )
            .contentShape(RoundedRectangle(cornerRadius: 24, style: .continuous))
            .scaleEffect(configuration.isPressed ? 0.985 : 1.0)
            .animation(Motion.snappy, value: configuration.isPressed)
    }

    private func fill(pressed: Bool) -> Color {
        if selected {
            return pressed ? tokens.primaryContainer.opacity(0.8) : tokens.primaryContainer
        }
        return pressed ? tokens.containerHigh.opacity(0.85) : Color.clear
    }
}

/// Isolates drawer badge observation (threads, workers, sessions, unreadChat) from MainView.body.
private struct MenuBadgeButton: View {
    var model: Model
    let action: () -> Void
    @Environment(\.tokens) private var t

    var body: some View {
        let count = model.drawerBadgeCount
        Button(action: action) {
            Image(systemName: "line.3.horizontal")
                .font(.system(size: 17, weight: .semibold))
                .foregroundStyle(t.text)
                .frame(width: 42, height: 42)
                .glassSurface(in: Circle(), tint: t.container, interactive: true)
                .contentShape(Circle())
                .overlay(alignment: .topTrailing) {
                    if count > 0 {
                        Text(count > 99 ? "99+" : "\(count)")
                            .font(.system(size: 10, weight: .bold).monospacedDigit())
                            .foregroundStyle(t.onPrimary)
                            .padding(.horizontal, 5)
                            .frame(minWidth: 18, minHeight: 18)
                            .background(t.primary, in: Capsule())
                            .offset(x: 4, y: -3)
                            .allowsHitTesting(false)
                            .transition(.scale.combined(with: .opacity))
                    }
                }
        }
        .buttonStyle(.plain)
        .accessibilityLabel(count > 0 ? "Open sidebar, \(count) waiting" : "Open sidebar")
        .animation(Motion.snappy, value: count)
    }
}

/// Even-odd shape painting only the top-left and top-right rounded corner spandrels.
private struct TopCornerCutout: Shape {
    let radius: CGFloat

    func path(in rect: CGRect) -> Path {
        var path = Path()
        path.addRect(rect)
        // Extend below rect.maxY (paired with .clipped()) so no bottom edge seam appears.
        let inner = CGRect(x: rect.minX, y: rect.minY, width: rect.width, height: rect.height + radius)
        path.addPath(
            UnevenRoundedRectangle(
                topLeadingRadius: radius,
                bottomLeadingRadius: 0,
                bottomTrailingRadius: 0,
                topTrailingRadius: radius,
                style: .continuous
            )
            .path(in: inner)
        )
        return path
    }
}
