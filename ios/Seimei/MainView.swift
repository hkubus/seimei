import SeimeiKit
import SwiftUI

/// Root authenticated shell: clean minimal top header, full-height interactive edge-swipe sidebar, and destination stack.
struct MainView: View {
    @Bindable var model: Model
    @Environment(\.tokens) private var t

    @State private var drawerOpen = false
    @State private var dragTranslation: CGFloat?
    @State private var trackingOpen = false
    @State private var rejectedOpen = false
    @State private var trackingClose = false
    @State private var rejectedClose = false

    private var drawerBadgeCount: Int {
        let unreadThreads = model.threads.filter { !$0.archived }.reduce(0) { $0 + $1.unreadCount }
        let askingWorkers = model.workers.filter { !$0.archived && $0.state == "asking" }.count
        return model.waitingApprovals + unreadThreads + askingWorkers
    }

    var body: some View {
        GeometryReader { geo in
            let width = min(312, max(280, geo.size.width * 0.82))
            let progress = drawerProgress(width: width)
            let drawerOffset = (progress - 1) * width

            ZStack(alignment: .leading) {
                mainStack
                    .simultaneousGesture(
                        openDrawerGesture(width: width),
                        including: (!drawerOpen && model.navPath.isEmpty) ? .all : .subviews
                    )

                drawerScrim(progress: progress, width: width)

                DrawerSheet(
                    model: model,
                    progress: progress,
                    drawerWidth: width,
                    close: closeDrawer
                )
                .offset(x: drawerOffset)
                .allowsHitTesting(drawerOpen || dragTranslation != nil)
                .accessibilityHidden(!drawerOpen)
                .simultaneousGesture(
                    closeDrawerGesture(width: width),
                    including: drawerOpen ? .all : .subviews
                )
            }
            .sensoryFeedback(.impact(weight: .light), trigger: drawerOpen)
            .sensoryFeedback(.selection, trigger: model.destination)
        }
    }

    // MARK: - Navigation Stack & Minimal Header

    private var mainStack: some View {
        NavigationStack(path: $model.navPath) {
            content
                .frame(maxWidth: .infinity, maxHeight: .infinity)
                .background(t.surface.ignoresSafeArea())
                .safeAreaInset(edge: .top, spacing: 0) {
                    topHeader
                }
                .toolbar(.hidden, for: .navigationBar)
                .navigationDestination(for: DetailRoute.self) { route in
                    destinationView(for: route)
                }
        }
        .tint(t.primary)
    }

    @ViewBuilder
    private func destinationView(for route: DetailRoute) -> some View {
        switch route {
        case .thread(let id):
            ThreadDetailView(threadId: id, model: model)
        case .worker(let id):
            WorkerDetailView(workerId: id, model: model)
        }
    }

    private var topHeader: some View {
        HStack(spacing: 12) {
            menuButton

            Text(title)
                .font(.system(size: 17, weight: .semibold))
                .foregroundStyle(t.text)
                .lineLimit(1)

            Spacer()

            if !model.online {
                ProgressView()
                    .controlSize(.small)
                    .tint(t.text3)
                    .frame(width: 34, height: 34)
                    .glassSurface(in: Circle(), tint: t.container)
                    .transition(.scale(scale: 0.8).combined(with: .opacity))
            }
        }
        .glassGroup(spacing: 10)
        .padding(.horizontal, 14)
        .padding(.top, 4)
        .padding(.bottom, 6)
        .animation(Motion.snappy, value: model.online)
    }

    private var menuButton: some View {
        Button {
            openDrawer()
        } label: {
            ZStack(alignment: .topTrailing) {
                Image(systemName: "line.3.horizontal")
                    .font(.system(size: 17, weight: .semibold))
                    .foregroundStyle(t.text)
                    .frame(width: 40, height: 40)
                    .glassSurface(in: Circle(), tint: t.container, interactive: true)
                if drawerBadgeCount > 0 {
                    Circle()
                        .fill(t.primary)
                        .frame(width: 9, height: 9)
                        .offset(x: -2, y: 2)
                        .transition(.scale.combined(with: .opacity))
                }
            }
        }
        .buttonStyle(.plain)
        .accessibilityLabel("Open sidebar")
        .animation(Motion.snappy, value: drawerBadgeCount > 0)
    }

    // MARK: - Scrim & Interactive Drawer Gestures

    private func drawerScrim(progress: CGFloat, width: CGFloat) -> some View {
        Color.black
            .opacity(0.45 * Double(progress))
            .ignoresSafeArea()
            .allowsHitTesting(progress > 0.01)
            .onTapGesture {
                closeDrawer()
            }
            .gesture(closeDrawerGesture(width: width))
    }

    private func drawerProgress(width: CGFloat) -> CGFloat {
        guard width > 0 else { return 0 }
        let base: CGFloat = drawerOpen ? width : 0
        let raw = base + (dragTranslation ?? 0)
        return min(1, max(0, raw / width))
    }

    private func openDrawerGesture(width: CGFloat) -> some Gesture {
        DragGesture(minimumDistance: 12, coordinateSpace: .global)
            .onChanged { value in
                guard !drawerOpen && model.navPath.isEmpty else { return }
                if !trackingOpen && !rejectedOpen {
                    let nearEdge = value.startLocation.x <= 44
                    let horizontal = value.translation.width > 0
                        && abs(value.translation.width) > abs(value.translation.height) * 1.15
                    if nearEdge && horizontal {
                        trackingOpen = true
                        dismissKeyboard()
                    } else {
                        rejectedOpen = true
                    }
                }
                guard trackingOpen else { return }
                dragTranslation = max(0, min(width, value.translation.width))
            }
            .onEnded { value in
                let wasTracking = trackingOpen
                trackingOpen = false
                rejectedOpen = false
                guard wasTracking else { return }
                let shouldOpen = value.translation.width > width * 0.32
                    || value.predictedEndTranslation.width > width * 0.52
                withAnimation(Motion.spring) {
                    drawerOpen = shouldOpen
                    dragTranslation = nil
                }
            }
    }

    private func closeDrawerGesture(width: CGFloat) -> some Gesture {
        DragGesture(minimumDistance: 10, coordinateSpace: .global)
            .onChanged { value in
                guard drawerOpen else { return }
                if !trackingClose && !rejectedClose {
                    let horizontalLeft = value.translation.width < 0
                        && abs(value.translation.width) > abs(value.translation.height) * 1.1
                    if horizontalLeft {
                        trackingClose = true
                    } else if abs(value.translation.height) > 8 {
                        rejectedClose = true
                    }
                }
                guard trackingClose else { return }
                dragTranslation = min(0, max(-width, value.translation.width))
            }
            .onEnded { value in
                let wasTracking = trackingClose
                trackingClose = false
                rejectedClose = false
                guard wasTracking else { return }
                let shouldClose = value.translation.width < -width * 0.30
                    || value.predictedEndTranslation.width < -width * 0.48
                withAnimation(Motion.spring) {
                    drawerOpen = !shouldClose
                    dragTranslation = nil
                }
            }
    }

    private func openDrawer() {
        dismissKeyboard()
        withAnimation(Motion.spring) {
            drawerOpen = true
            dragTranslation = nil
        }
    }

    private func closeDrawer() {
        withAnimation(Motion.spring) {
            drawerOpen = false
            dragTranslation = nil
        }
    }

    // MARK: - Destination Content

    @ViewBuilder
    private var content: some View {
        ZStack {
            destinationScreen
                .id(model.destination)
                .transition(.opacity)
        }
        .animation(Motion.snappy, value: model.destination)
    }

    @ViewBuilder
    private var destinationScreen: some View {
        switch model.destination {
        case .chat:
            ChatView(model: model, lane: "c")
        case .trajectory:
            ChatView(model: model, lane: "t")
        case .tasks:
            TasksView(model: model)
        case .agents:
            AgentsView(model: model)
        case .threads:
            ThreadsView(model: model)
        case .search:
            SearchView(model: model)
        case .usage:
            UsageView(model: model)
        case .watches:
            WatchesView(model: model)
        case .settings:
            SettingsView(model: model)
        }
    }

    private var title: String {
        switch model.destination {
        case .chat: return model.brand
        case .trajectory: return "Trajectory"
        case .tasks: return "Tasks"
        case .agents: return "Agents"
        case .threads: return "Side threads"
        case .search: return "Search"
        case .usage: return "Usage"
        case .watches: return "Watches"
        case .settings: return "Settings"
        }
    }
}

/// Full-height edge-to-edge navigation sidebar with full-width interactive rows.
struct DrawerSheet: View {
    @Bindable var model: Model
    let progress: CGFloat
    let drawerWidth: CGFloat
    let close: () -> Void
    @Environment(\.tokens) private var t

    private var recentThreads: [ThreadInfo] {
        Array(model.threads.filter { !$0.archived }.prefix(3))
    }

    private var recentWorkers: [WorkerInfo] {
        Array(model.workers.filter { !$0.archived }.prefix(4))
    }

    private var recentWatches: [WatchRule] {
        Array(model.watches.prefix(3))
    }

    private var openTaskCount: Int {
        model.tasks.filter { !$0.isDone }.count
    }

    var body: some View {
        ZStack(alignment: .leading) {
            drawerBackground

            VStack(spacing: 0) {
                ScrollView(showsIndicators: false) {
                    VStack(alignment: .leading, spacing: 2) {
                        primarySection
                        drawerRule
                        threadsSection
                        drawerRule
                        agentsSection
                        drawerRule
                        watchesSection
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

    @ViewBuilder
    private var primarySection: some View {
        drawerItem(
            label: model.brand,
            selected: model.destination == .chat && model.navPath.isEmpty,
            badge: model.waitingApprovals > 0 ? "\(model.waitingApprovals)" : nil
        ) {
            ZStack {
                Circle().fill(t.primaryContainer).frame(width: 26, height: 26)
                Image(systemName: "sparkles")
                    .font(.system(size: 12, weight: .semibold))
                    .foregroundStyle(t.onPrimaryContainer)
            }
        } action: {
            select(.chat)
        }

        drawerItem(label: "Trajectory", selected: model.destination == .trajectory) {
            Image(systemName: "list.bullet.indent").font(.system(size: 16))
        } action: {
            select(.trajectory)
        }

        drawerItem(
            label: "Tasks",
            selected: model.destination == .tasks,
            badge: openTaskCount > 0 ? "\(openTaskCount)" : nil
        ) {
            Image(systemName: "checklist").font(.system(size: 16))
        } action: {
            select(.tasks)
        }

        drawerItem(label: "Search", selected: model.destination == .search) {
            Image(systemName: "magnifyingglass").font(.system(size: 16))
        } action: {
            select(.search)
        }
    }

    @ViewBuilder
    private var threadsSection: some View {
        sectionHeader("Side threads", selected: model.destination == .threads && model.navPath.isEmpty) {
            select(.threads)
        }
        ForEach(recentThreads) { th in
            let isSelected = model.navPath.last == .thread(th.id)
            drawerItem(
                label: th.name,
                sub: th.busy ? (th.doing.isEmpty ? "Working..." : th.doing) : th.last,
                selected: isSelected,
                badge: th.unreadCount > 0 ? "\(th.unreadCount)" : nil,
                busy: th.busy
            ) {
                Image(systemName: "text.bubble").font(.system(size: 16))
            } action: {
                withAnimation(Motion.snappy) {
                    model.openThread(th.id)
                }
                close()
            }
        }
    }

    @ViewBuilder
    private var agentsSection: some View {
        sectionHeader("Agents", selected: model.destination == .agents && model.navPath.isEmpty) {
            select(.agents)
        }
        ForEach(recentWorkers) { w in
            let isSelected = model.navPath.last == .worker(w.id)
            drawerItem(label: w.name, sub: w.model, selected: isSelected) {
                workerMiniTile(w)
            } action: {
                withAnimation(Motion.snappy) {
                    model.openWorker(w.id)
                }
                close()
            }
        }
    }

    @ViewBuilder
    private var watchesSection: some View {
        sectionHeader("Watches", selected: model.destination == .watches) {
            select(.watches)
        }
        ForEach(recentWatches) { rule in
            drawerItem(label: rule.title.isEmpty ? rule.trigger : rule.title, selected: false) {
                Image(systemName: "bell.badge").font(.system(size: 16))
            } action: {
                select(.watches)
            }
        }
    }

    private var drawerFooter: some View {
        VStack(alignment: .leading, spacing: 2) {
            drawerRule
            drawerItem(label: "Usage", selected: model.destination == .usage) {
                Image(systemName: "chart.bar").font(.system(size: 16))
            } action: {
                select(.usage)
            }
            drawerItem(label: "Settings", selected: model.destination == .settings) {
                Image(systemName: "slider.horizontal.3").font(.system(size: 16))
            } action: {
                select(.settings)
            }
            drawerItem(label: "Lock", selected: false) {
                Image(systemName: "lock").font(.system(size: 16))
            } action: {
                close()
                model.lock()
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
            .padding(.horizontal, 8)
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
            .frame(maxWidth: .infinity, minHeight: 40, alignment: .leading)
        }
        .buttonStyle(DrawerRowButtonStyle(selected: selected, tokens: t))
    }

    private func drawerItem<Icon: View>(
        label: String,
        sub: String = "",
        selected: Bool,
        badge: String? = nil,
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
                        .foregroundStyle(selected ? t.onPrimaryContainer : t.primary)
                        .padding(.horizontal, 7)
                        .padding(.vertical, 2)
                        .background(
                            (selected ? t.onPrimaryContainer.opacity(0.14) : t.primaryContainer),
                            in: Capsule()
                        )
                }
            }
            .padding(.horizontal, 14)
            .frame(maxWidth: .infinity, minHeight: 48, alignment: .leading)
        }
        .buttonStyle(DrawerRowButtonStyle(selected: selected, tokens: t))
    }

    private func workerMiniTile(_ w: WorkerInfo) -> some View {
        let (bg, fg, sym): (Color, Color, String) = {
            switch w.state {
            case "asking": return (t.warn, t.onWarn, "questionmark")
            case "running": return (t.primary, t.onPrimary, "sparkles")
            case "failed": return (t.containerHigh, t.error, "exclamationmark")
            default: return (t.containerHigh, t.text2, "checkmark")
            }
        }()
        return ZStack {
            Circle().fill(bg).frame(width: 24, height: 24)
            Image(systemName: sym).font(.system(size: 11, weight: .bold)).foregroundStyle(fg)
        }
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
                in: RoundedRectangle(cornerRadius: 12, style: .continuous)
            )
            .contentShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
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
