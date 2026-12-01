import SeimeiKit
import SwiftUI

/// Android-matching shell: surface background, floating Liquid Glass top bar + `Chat | Trajectory | Tasks` lane tabs,
/// and a left-edge slide-in modal navigation drawer matching `Drawer.kt`.
struct MainView: View {
    @Bindable var model: Model
    @Environment(\.tokens) private var t
    @State private var drawerOpen = false
    @State private var dragOffset: CGFloat = 0

    private let drawerWidth: CGFloat = 304

    private var onMainChat: Bool {
        model.destination == .chat || model.destination == .trajectory || model.destination == .tasks
    }

    private var drawerBadgeCount: Int {
        model.waitingApprovals
            + model.threads.filter { !$0.archived && $0.unread }.count
            + model.workers.filter { !$0.archived && $0.state == "asking" }.count
    }

    var body: some View {
        ZStack(alignment: .leading) {
            // Active screen on Android's exact `t.surface`
            NavigationStack {
                content
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
                    .background(t.surface.ignoresSafeArea())
                    .edgeBar(.top, fallback: t.surface) {
                        topBar
                    }
                    .toolbar(.hidden, for: .navigationBar)
            }
            .tint(t.primary)

            // Scrim when drawer is open
            if drawerOpen {
                Color.black.opacity(0.45)
                    .ignoresSafeArea()
                    .onTapGesture { closeDrawer() }
                    .transition(.opacity)
            }

            // Left-edge slide-in Modal Drawer matching `Drawer.kt`
            if drawerOpen {
                DrawerSheet(model: model, close: closeDrawer)
                    .frame(width: drawerWidth)
                    .offset(x: min(0, dragOffset))
                    .gesture(
                        DragGesture()
                            .onChanged { value in
                                if value.translation.width < 0 {
                                    dragOffset = value.translation.width
                                }
                            }
                            .onEnded { value in
                                if value.translation.width < -80 {
                                    closeDrawer()
                                }
                                withAnimation(.spring(response: 0.28, dampingFraction: 0.86)) {
                                    dragOffset = 0
                                }
                            }
                    )
                    .transition(.move(edge: .leading))
            }
        }
        .animation(.spring(response: 0.3, dampingFraction: 0.88), value: drawerOpen)
    }

    private func closeDrawer() {
        drawerOpen = false
        dragOffset = 0
    }

    // MARK: - Top Bar + Lane Tabs (Liquid Glass floating controls over Android layout)

    private var topBar: some View {
        VStack(spacing: 8) {
            HStack(spacing: 12) {
                Button {
                    drawerOpen = true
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
                        }
                    }
                }
                .buttonStyle(.plain)

                if onMainChat {
                    laneTabs
                } else {
                    Text(title)
                        .font(.system(size: 17, weight: .semibold))
                        .foregroundStyle(t.text)
                        .padding(.horizontal, 14)
                        .frame(height: 40)
                        .glassSurface(in: Capsule(), tint: t.container)
                }

                Spacer()

                if !model.online {
                    ProgressView()
                        .controlSize(.small)
                        .tint(t.text3)
                        .frame(width: 36, height: 36)
                        .glassSurface(in: Circle(), tint: t.container)
                }
            }
            .glassGroup(spacing: 10)
            .padding(.horizontal, 14)
            .padding(.top, 6)
            .padding(.bottom, 6)
        }
    }

    /// `Chat | Trajectory | Tasks` pill switcher matching Android's `LaneTabs` with Liquid Glass styling.
    private var laneTabs: some View {
        HStack(spacing: 2) {
            lanePill("Chat", dest: .chat)
            lanePill("Trajectory", dest: .trajectory)
            lanePill("Tasks", dest: .tasks)
        }
        .padding(4)
        .glassSurface(in: Capsule(), tint: t.container)
    }

    private func lanePill(_ label: String, dest: Destination) -> some View {
        let active = model.destination == dest
        return Button {
            withAnimation(.spring(response: 0.25, dampingFraction: 0.85)) {
                model.destination = dest
            }
        } label: {
            Text(label)
                .font(.system(size: 13, weight: active ? .semibold : .medium))
                .foregroundStyle(active ? t.onPrimaryContainer : t.text2)
                .padding(.horizontal, 12)
                .padding(.vertical, 7)
                .background(active ? t.primaryContainer : Color.clear, in: Capsule())
        }
        .buttonStyle(.plain)
    }

    @ViewBuilder
    private var content: some View {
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

/// Modal left-edge drawer mirroring Android's `Drawer.kt` structure, colors, and pill highlights.
struct DrawerSheet: View {
    @Bindable var model: Model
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

    var body: some View {
        VStack(spacing: 0) {
            ScrollView {
                VStack(alignment: .leading, spacing: 2) {
                    drawerItem(
                        label: model.brand,
                        selected: model.destination == .chat || model.destination == .trajectory || model.destination == .tasks,
                        badge: model.waitingApprovals > 0 ? "\(model.waitingApprovals)" : nil
                    ) {
                        ZStack {
                            Circle().fill(t.primaryContainer).frame(width: 26, height: 26)
                            Image(systemName: "sparkles")
                                .font(.system(size: 12, weight: .semibold))
                                .foregroundStyle(t.onPrimaryContainer)
                        }
                    } action: {
                        model.destination = .chat
                        close()
                    }

                    drawerItem(label: "Search", selected: model.destination == .search) {
                        Image(systemName: "magnifyingglass").font(.system(size: 17))
                    } action: {
                        model.destination = .search
                        close()
                    }

                    drawerRule

                    sectionHeader("Side threads") {
                        model.destination = .threads
                        close()
                    }
                    ForEach(recentThreads) { th in
                        drawerItem(label: th.name, selected: false, badge: th.unread ? "1" : nil) {
                            Image(systemName: "text.bubble").font(.system(size: 16))
                        } action: {
                            model.activeThreadId = th.id
                            model.destination = .threads
                            close()
                        }
                    }

                    drawerRule

                    sectionHeader("Agents") {
                        model.destination = .agents
                        close()
                    }
                    ForEach(recentWorkers) { w in
                        drawerItem(label: w.name, sub: w.model, selected: false) {
                            workerMiniTile(w)
                        } action: {
                            model.activeWorkerId = w.id
                            model.destination = .agents
                            close()
                        }
                    }

                    drawerRule

                    sectionHeader("Watches") {
                        model.destination = .watches
                        close()
                    }
                    ForEach(recentWatches) { rule in
                        drawerItem(label: rule.title.isEmpty ? rule.trigger : rule.title, selected: false) {
                            Image(systemName: "bell.badge").font(.system(size: 16))
                        } action: {
                            model.destination = .watches
                            close()
                        }
                    }
                }
                .padding(.top, 12)
            }

            VStack(spacing: 2) {
                drawerRule
                drawerItem(label: "Usage", selected: model.destination == .usage) {
                    Image(systemName: "chart.bar").font(.system(size: 17))
                } action: {
                    model.destination = .usage
                    close()
                }
                drawerItem(label: "Settings", selected: model.destination == .settings) {
                    Image(systemName: "slider.horizontal.3").font(.system(size: 17))
                } action: {
                    model.destination = .settings
                    close()
                }
                drawerItem(label: "Lock", selected: false) {
                    Image(systemName: "lock").font(.system(size: 17))
                } action: {
                    close()
                    model.lock()
                }
            }
            .padding(.bottom, 12)
        }
        .background(t.container.ignoresSafeArea())
        .clipShape(
            UnevenRoundedRectangle(
                topLeadingRadius: 0, bottomLeadingRadius: 0,
                bottomTrailingRadius: 16, topTrailingRadius: 16
            )
        )
        .shadow(color: .black.opacity(0.3), radius: 18, x: 4, y: 0)
    }

    private var drawerRule: some View {
        Rectangle()
            .fill(t.containerHighest)
            .frame(height: 1)
            .padding(.horizontal, 24)
            .padding(.vertical, 8)
    }

    private func sectionHeader(_ label: String, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            HStack {
                Text(label)
                    .font(.system(size: 13, weight: .semibold))
                    .foregroundStyle(t.text2)
                Spacer()
                Image(systemName: "chevron.right")
                    .font(.system(size: 12, weight: .semibold))
                    .foregroundStyle(t.text3)
            }
            .padding(.horizontal, 24)
            .frame(minHeight: 42)
        }
        .buttonStyle(.plain)
    }

    private func drawerItem<Icon: View>(
        label: String,
        sub: String = "",
        selected: Bool,
        badge: String? = nil,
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
                        .font(.system(size: 14, weight: .medium))
                        .foregroundStyle(selected ? t.onPrimaryContainer : t.text)
                        .lineLimit(1)
                    if !sub.isEmpty {
                        Text(sub)
                            .font(.system(size: 11))
                            .foregroundStyle(t.text3)
                            .lineLimit(1)
                    }
                }
                Spacer()
                if let badge {
                    Text(badge)
                        .font(.system(size: 12, weight: .semibold).monospacedDigit())
                        .foregroundStyle(t.primary)
                }
            }
            .padding(.horizontal, 16)
            .frame(height: 52)
            .background(selected ? t.primaryContainer : Color.clear, in: Capsule())
            .padding(.horizontal, 12)
        }
        .buttonStyle(.plain)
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
