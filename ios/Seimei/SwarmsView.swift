import SwiftUI
import SeimeiKit

// Swarms: named groups of shikigami that share one goal and one message board (crates/core/src/swarm.rs).
// The detail view reads its row from model.swarms, which the stream's "swarms" snapshot keeps live.

struct SwarmDetailView: View {
    let swarmId: String
    @Bindable var model: Model
    @Environment(\.tokens) private var t
    @Environment(\.dismiss) private var dismiss

    @State private var draft = ""
    @State private var sending = false
    @State private var confirmClose = false

    private var swarm: SwarmInfo? { model.swarms.first { $0.id == swarmId } }

    var body: some View {
        Group {
            if let s = swarm {
                content(s)
            } else {
                // Closed while open: the snapshot no longer lists it.
                VStack(spacing: 16) {
                    Text("Swarm closed")
                        .font(.system(size: 17, weight: .semibold))
                        .foregroundStyle(t.text2)
                    Button("Back") { dismiss() }
                        .font(.system(size: 14, weight: .semibold))
                        .foregroundStyle(t.primary)
                }
                .frame(maxWidth: .infinity, maxHeight: .infinity)
            }
        }
        .toolbar(.hidden, for: .navigationBar)
        .alert("Close \(swarm?.title ?? "swarm")?", isPresented: $confirmClose) {
            Button("Cancel", role: .cancel) {}
            Button("Close", role: .destructive) {
                Task { await model.swarmClose(swarmId) }
            }
        } message: {
            Text("The swarm leaves the list. Its members keep their worker records.")
        }
    }

    private func statusColor(_ s: SwarmInfo) -> Color {
        if s.hasAsking { return t.warn }
        if s.status == "running" && s.busyCount > 0 { return t.primary }
        if s.status == "paused" { return t.warn }
        return t.text3
    }

    private func memberColor(_ m: SwarmMember) -> Color {
        switch m.state {
        case "asking": return t.warn
        case "starting", "running": return t.primary
        case "gone": return t.error
        default: return t.text3
        }
    }

    private func content(_ s: SwarmInfo) -> some View {
        VStack(spacing: 0) {
            // Header: back, title, status line.
            HStack(spacing: 4) {
                Button { dismiss() } label: {
                    Image(systemName: "chevron.left")
                        .font(.system(size: 18, weight: .semibold))
                        .foregroundStyle(t.primary)
                        .frame(width: 44, height: 44)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                VStack(alignment: .leading, spacing: 2) {
                    Text(s.title)
                        .font(.system(size: 20, weight: .bold))
                        .foregroundStyle(t.text)
                        .lineLimit(1)
                    Text("\(s.statusText) \u{00B7} hops \(s.hopCount)/\(s.maxHops)" +
                        (s.costUsd > 0 ? " \u{00B7} " + String(format: "$%.2f", s.costUsd) : "") +
                        (s.tokens > 0 ? " \u{00B7} \(s.tokens) tokens" : ""))
                        .font(.caption.weight(.medium))
                        .foregroundStyle(statusColor(s))
                        .lineLimit(1)
                }
                Spacer()
            }
            .padding(.horizontal, 8)
            .padding(.top, 4)

            ScrollViewReader { proxy in
                ScrollView {
                    LazyVStack(alignment: .leading, spacing: 10) {
                        if !s.goal.isEmpty {
                            Text(s.goal)
                                .font(.system(size: 14))
                                .foregroundStyle(t.text2)
                                .padding(14)
                                .frame(maxWidth: .infinity, alignment: .leading)
                                .background(t.container, in: RoundedRectangle(cornerRadius: 16, style: .continuous))
                        }

                        // Roster: one row per member, tapping opens the worker.
                        VStack(alignment: .leading, spacing: 8) {
                            Text("Roster")
                                .font(.caption.weight(.semibold))
                                .foregroundStyle(t.text3)
                            ForEach(s.members, id: \.workerId) { m in
                                Button { model.openWorker(m.workerId) } label: {
                                    HStack(spacing: 10) {
                                        Circle()
                                            .fill(memberColor(m))
                                            .frame(width: 8, height: 8)
                                        VStack(alignment: .leading, spacing: 1) {
                                            Text(m.name + (m.role.isEmpty ? "" : " \u{00B7} \(m.role)"))
                                                .font(.system(size: 14, weight: .medium))
                                                .foregroundStyle(t.text)
                                                .lineLimit(1)
                                            if !m.summary.isEmpty {
                                                Text(m.summary)
                                                    .font(.caption2)
                                                    .foregroundStyle(t.text3)
                                                    .lineLimit(1)
                                            }
                                        }
                                        Spacer()
                                        Text(m.stateText)
                                            .font(.caption2.weight(.medium))
                                            .foregroundStyle(memberColor(m))
                                        Image(systemName: "chevron.right")
                                            .font(.caption2)
                                            .foregroundStyle(t.text3)
                                    }
                                    .padding(.vertical, 4)
                                    .contentShape(Rectangle())
                                }
                                .buttonStyle(.plain)
                            }
                        }
                        .padding(14)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .background(t.container, in: RoundedRectangle(cornerRadius: 16, style: .continuous))

                        Text("Board")
                            .font(.caption.weight(.semibold))
                            .foregroundStyle(t.text3)
                            .padding(.leading, 4)

                        if s.board.isEmpty {
                            Text("No posts yet. Say hello below.")
                                .font(.system(size: 14))
                                .foregroundStyle(t.text3)
                                .frame(maxWidth: .infinity)
                                .padding(.vertical, 16)
                        }
                        ForEach(s.board) { p in
                            let mine = p.from == "coordinator"
                            VStack(alignment: .leading, spacing: 4) {
                                HStack {
                                    Text(p.from)
                                        .font(.caption.weight(.semibold))
                                        .foregroundStyle(mine ? t.onPrimaryContainer : t.text)
                                    if !p.mentions.isEmpty {
                                        Text("-> \(p.mentions.joined(separator: ", "))")
                                            .font(.caption2)
                                            .foregroundStyle(t.text3)
                                    }
                                    Spacer()
                                    Text(whenText(p.ts))
                                        .font(.caption2)
                                        .foregroundStyle(t.text3)
                                }
                                MarkdownView(text: p.text)
                            }
                            .padding(12)
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .background(mine ? t.primaryContainer : t.container,
                                in: RoundedRectangle(cornerRadius: 16, style: .continuous))
                            .id(p.id)
                        }
                    }
                    .padding(.horizontal, 12)
                    .padding(.bottom, 12)
                }
                .defaultScrollAnchor(.bottom)
                .onChange(of: s.board.count) { _, count in
                    if let last = s.board.last {
                        withAnimation(Motion.spring) { proxy.scrollTo(last.id, anchor: .bottom) }
                    }
                }
            }

            // The composer: a post to the board, waking the @mentioned idle members.
            if s.status == "running" || s.status == "done" {
                HStack(spacing: 8) {
                    TextField("Message the swarm", text: $draft, axis: .vertical)
                        .font(.system(size: 15))
                        .padding(.horizontal, 14)
                        .padding(.vertical, 10)
                        .background(t.containerHigh, in: Capsule())
                        .lineLimit(1...4)
                        .onSubmit { send(s) }
                    let canPost = !draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty && !sending
                    Button { send(s) } label: {
                        Image(systemName: "arrow.up")
                            .font(.system(size: 16, weight: .bold))
                            .foregroundStyle(canPost ? t.onPrimary : t.text3)
                            .frame(width: 44, height: 44)
                            .background(canPost ? t.primary : t.containerHigh.opacity(0.75), in: Circle())
                            .contentShape(Circle())
                    }
                    .buttonStyle(.plain)
                    .disabled(!canPost)
                    .accessibilityLabel("Post")
                }
                .padding(.horizontal, 12)
                .padding(.vertical, 8)
            }

            // Pause / Resume / Stop / Close, by what the status allows.
            HStack(spacing: 8) {
                if s.status == "running" {
                    Button { Task { await model.swarmPause(s.id) } } label: {
                        Text("Pause")
                            .font(.system(size: 14, weight: .semibold))
                            .foregroundStyle(t.primary)
                            .frame(maxWidth: .infinity)
                            .frame(height: 42)
                            .background(t.containerHigh, in: Capsule())
                    }
                    .buttonStyle(.plain)
                }
                if s.status == "paused" {
                    Button { Task { await model.swarmResume(s.id) } } label: {
                        Text("Resume")
                            .font(.system(size: 14, weight: .semibold))
                            .foregroundStyle(t.primary)
                            .frame(maxWidth: .infinity)
                            .frame(height: 42)
                            .background(t.containerHigh, in: Capsule())
                    }
                    .buttonStyle(.plain)
                }
                if s.status == "running" || s.status == "paused" {
                    Button { Task { await model.swarmStop(s.id) } } label: {
                        Text("Stop")
                            .font(.system(size: 14, weight: .semibold))
                            .foregroundStyle(t.primary)
                            .frame(maxWidth: .infinity)
                            .frame(height: 42)
                            .background(t.containerHigh, in: Capsule())
                    }
                    .buttonStyle(.plain)
                }
                Button { confirmClose = true } label: {
                    Text("Close")
                        .font(.system(size: 14, weight: .semibold))
                        .foregroundStyle(t.error)
                        .frame(maxWidth: .infinity)
                        .frame(height: 42)
                        .background(t.containerHigh, in: Capsule())
                }
                .buttonStyle(.plain)
            }
            .padding(.horizontal, 12)
            .padding(.bottom, 10)
        }
    }

    private func send(_ s: SwarmInfo) {
        let text = draft.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !text.isEmpty, !sending else { return }
        sending = true
        draft = ""
        Task {
            await model.swarmPost(s.id, text: text)
            sending = false
        }
    }
}
