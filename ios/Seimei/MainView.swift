import SeimeiKit
import SwiftUI

/// Native top-level navigation shell with a slide-over drawer and destination views.
struct MainView: View {
    @Bindable var model: Model
    @State private var drawerOpen = false

    var body: some View {
        NavigationStack {
            content
                .navigationTitle(title)
                .navigationBarTitleDisplayMode(.inline)
                .toolbar {
                    ToolbarItem(placement: .topBarLeading) {
                        Button {
                            drawerOpen = true
                        } label: {
                            Image(systemName: "line.3.horizontal")
                        }
                    }
                    if model.destination == .chat || model.destination == .trajectory {
                        ToolbarItem(placement: .topBarTrailing) {
                            Button {
                                model.destination = model.destination == .chat ? .trajectory : .chat
                            } label: {
                                Image(systemName: model.destination == .chat ? "list.bullet.indent" : "bubble.left.and.bubble.right")
                            }
                            .accessibilityLabel(model.destination == .chat ? "Trajectory" : "Chat")
                        }
                    }
                }
        }
        .tint(model.theme.accent)
        .sheet(isPresented: $drawerOpen) {
            NavigationStack {
                List {
                    Section {
                        navRow(.chat, "Chat", "bubble.left.and.bubble.right", badge: model.waitingApprovals)
                        navRow(.trajectory, "Trajectory", "list.bullet.indent")
                    }
                    Section("Work") {
                        navRow(.agents, "Shikigami", "cpu", badge: model.workers.filter { !$0.archived && $0.state == "running" }.count)
                        navRow(.threads, "Side threads", "text.bubble", badge: model.threads.filter { !$0.archived && $0.unread }.count)
                        navRow(.tasks, "Tasks", "checklist", badge: model.tasks.filter { !$0.isDone }.count)
                    }
                    Section("Tools") {
                        navRow(.search, "Search", "magnifyingglass")
                        navRow(.usage, "Usage", "chart.bar")
                        navRow(.watches, "Watches & Webhooks", "bell.badge")
                    }
                    Section {
                        navRow(.settings, "Settings", "gear")
                        Button(role: .destructive) {
                            drawerOpen = false
                            model.lock()
                        } label: {
                            Label("Lock", systemImage: "lock")
                        }
                    }
                }
                .navigationTitle(Server.shown(model.server))
                .navigationBarTitleDisplayMode(.inline)
                .toolbar {
                    ToolbarItem(placement: .topBarTrailing) {
                        Button("Done") { drawerOpen = false }
                    }
                }
            }
            .presentationDetents([.medium, .large])
        }
    }

    @ViewBuilder
    private var content: some View {
        switch model.destination {
        case .chat:
            ChatView(model: model, lane: "c")
        case .trajectory:
            ChatView(model: model, lane: "t")
        case .agents:
            AgentsView(model: model)
        case .threads:
            ThreadsView(model: model)
        case .tasks:
            TasksView(model: model)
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

    private func navRow(_ dest: Destination, _ label: String, _ icon: String, badge: Int = 0) -> some View {
        Button {
            model.destination = dest
            drawerOpen = false
        } label: {
            HStack {
                Label(label, systemImage: icon)
                    .foregroundStyle(model.destination == dest ? model.theme.accent : .primary)
                Spacer()
                if badge > 0 {
                    Text("\(badge)")
                        .font(.caption2.weight(.semibold))
                        .padding(.horizontal, 7)
                        .padding(.vertical, 2)
                        .background(model.theme.accent.opacity(0.18))
                        .foregroundStyle(model.theme.accent)
                        .clipShape(Capsule())
                }
            }
        }
    }

    private var title: String {
        switch model.destination {
        case .chat: return "seimei"
        case .trajectory: return "Trajectory"
        case .agents: return "Shikigami"
        case .threads: return "Side threads"
        case .tasks: return "Tasks"
        case .search: return "Search"
        case .usage: return "Usage"
        case .watches: return "Watches"
        case .settings: return "Settings"
        }
    }
}
