import ActivityKit
import SeimeiKit
import SwiftUI
import WidgetKit

/// Dynamic Island and Lock Screen Live Activity for active turns, agents, and waiting approvals.
struct SeimeiLiveActivity: Widget {
    var body: some WidgetConfiguration {
        ActivityConfiguration(for: SeimeiActivityAttributes.self) { context in
            LockScreenActivityView(brand: context.attributes.brand, state: context.state)
                .widgetURL(context.state.route.url)
                .activityBackgroundTint(ActivityPalette.lockScreenSurface)
                .activitySystemActionForegroundColor(.white)
        } dynamicIsland: { context in
            DynamicIsland {
                DynamicIslandExpandedRegion(.leading) {
                    ExpandedLeadingView(brand: context.attributes.brand, state: context.state)
                }
                DynamicIslandExpandedRegion(.trailing) {
                    ExpandedTrailingView(state: context.state)
                }
                DynamicIslandExpandedRegion(.bottom) {
                    ExpandedBottomView(state: context.state)
                }
            } compactLeading: {
                CompactLeadingView(state: context.state)
            } compactTrailing: {
                CompactTrailingView(state: context.state)
            } minimal: {
                MinimalActivityView(state: context.state)
            }
            .widgetURL(context.state.route.url)
            .keylineTint(ActivityPalette.accent(for: context.state.phase))
        }
    }
}

private enum ActivityPalette {
    static let running = Color(red: 0.796, green: 0.651, blue: 0.969)
    static let waiting = Color(red: 0.980, green: 0.702, blue: 0.340)
    static let done = Color(red: 0.651, green: 0.890, blue: 0.631)
    static let lockScreenSurface = Color(red: 0.118, green: 0.118, blue: 0.180).opacity(0.90)

    static func accent(for phase: LiveActivityPhase) -> Color {
        switch phase {
        case .running: return running
        case .waiting: return waiting
        case .done: return done
        }
    }

    static func iconName(for phase: LiveActivityPhase) -> String {
        switch phase {
        case .running: return "sparkles"
        case .waiting: return "exclamationmark.circle.fill"
        case .done: return "checkmark.circle.fill"
        }
    }
}

private struct CompactLeadingView: View {
    let state: SeimeiActivityAttributes.ContentState

    var body: some View {
        Image(systemName: ActivityPalette.iconName(for: state.phase))
            .font(.system(size: 13, weight: .semibold))
            .foregroundStyle(ActivityPalette.accent(for: state.phase))
            .padding(.leading, 2)
    }
}

private struct CompactTrailingView: View {
    let state: SeimeiActivityAttributes.ContentState

    var body: some View {
        let color = ActivityPalette.accent(for: state.phase)
        let badgeCount = state.totalItemCount
        HStack(spacing: 4) {
            if state.phase == .done {
                Text("Done")
                    .font(.caption2.weight(.semibold))
                    .foregroundStyle(color)
                    .lineLimit(1)
                    .fixedSize()
            } else {
                Text(state.startedAt, style: .timer)
                    .font(.caption2.weight(.semibold).monospacedDigit())
                    .foregroundStyle(state.needsApproval ? color : .primary)
                    .lineLimit(1)
                    .minimumScaleFactor(0.8)
                    .multilineTextAlignment(.trailing)
                    .frame(minWidth: 28, maxWidth: 44, alignment: .trailing)

                if badgeCount > 1 {
                    Text("\(badgeCount)")
                        .font(.system(size: 10, weight: .bold).monospacedDigit())
                        .foregroundStyle(.black)
                        .lineLimit(1)
                        .fixedSize()
                        .padding(.horizontal, 5)
                        .padding(.vertical, 1)
                        .background(color, in: Capsule())
                }
            }
        }
        .padding(.trailing, 2)
    }
}

private struct MinimalActivityView: View {
    let state: SeimeiActivityAttributes.ContentState

    var body: some View {
        let color = ActivityPalette.accent(for: state.phase)
        let badgeCount = state.totalItemCount
        if state.phase == .running && badgeCount > 1 {
            Text("\(badgeCount)")
                .font(.caption2.weight(.bold).monospacedDigit())
                .foregroundStyle(color)
                .lineLimit(1)
                .minimumScaleFactor(0.8)
        } else {
            Image(systemName: ActivityPalette.iconName(for: state.phase))
                .font(.system(size: 13, weight: .semibold))
                .foregroundStyle(color)
        }
    }
}

private struct ExpandedLeadingView: View {
    let brand: String
    let state: SeimeiActivityAttributes.ContentState

    var body: some View {
        let color = ActivityPalette.accent(for: state.phase)
        Group {
            if state.needsApproval {
                HStack(spacing: 4) {
                    Image(systemName: ActivityPalette.iconName(for: .waiting))
                        .font(.system(size: 11, weight: .semibold))
                    Text(state.approvalCount > 1 ? "\(state.approvalCount) waiting" : "Needs OK")
                        .font(.system(size: 11, weight: .semibold).monospacedDigit())
                        .lineLimit(1)
                }
                .foregroundStyle(.black)
                .fixedSize()
                .padding(.horizontal, 8)
                .padding(.vertical, 3)
                .background(color, in: Capsule())
            } else {
                HStack(spacing: 6) {
                    ZStack {
                        Circle()
                            .fill(color.opacity(0.20))
                            .frame(width: 22, height: 22)
                        Image(systemName: ActivityPalette.iconName(for: state.phase))
                            .font(.system(size: 11, weight: .semibold))
                            .foregroundStyle(color)
                    }
                    Text(brand)
                        .font(.caption.weight(.semibold))
                        .foregroundStyle(.secondary)
                        .lineLimit(1)
                        .truncationMode(.tail)
                }
            }
        }
        .padding(.leading, 4)
    }
}

private struct ExpandedTrailingView: View {
    let state: SeimeiActivityAttributes.ContentState

    var body: some View {
        let color = ActivityPalette.accent(for: state.phase)
        let totalCount = state.totalItemCount
        let showCountBadge = totalCount > 2 || (state.runningCount > 1 && state.items.count <= 1)
        HStack(spacing: 5) {
            if state.phase == .done {
                Text("Done")
                    .font(.caption.weight(.semibold))
                    .foregroundStyle(color)
                    .lineLimit(1)
                    .fixedSize()
            } else {
                if showCountBadge {
                    Text("\(totalCount)")
                        .font(.system(size: 11, weight: .bold).monospacedDigit())
                        .foregroundStyle(color)
                        .lineLimit(1)
                        .fixedSize()
                        .padding(.horizontal, 6)
                        .padding(.vertical, 2)
                        .background(color.opacity(0.18), in: Capsule())
                }
                Text(state.startedAt, style: .timer)
                    .font(.caption.weight(.semibold).monospacedDigit())
                    .foregroundStyle(state.needsApproval ? color : .primary)
                    .lineLimit(1)
                    .minimumScaleFactor(0.85)
                    .multilineTextAlignment(.trailing)
                    .frame(minWidth: 34, maxWidth: 52, alignment: .trailing)
            }
        }
        .padding(.trailing, 4)
    }
}

private struct ExpandedBottomView: View {
    let state: SeimeiActivityAttributes.ContentState

    var body: some View {
        Group {
            if state.phase == .done || state.items.count <= 1 {
                VStack(alignment: .leading, spacing: 3) {
                    Text(state.title)
                        .font(.subheadline.weight(.semibold))
                        .foregroundStyle(.primary)
                        .lineLimit(1)
                        .truncationMode(.tail)
                        .frame(maxWidth: .infinity, alignment: .leading)
                    if !state.detail.isEmpty {
                        Text(state.detail)
                            .font(.caption)
                            .foregroundStyle(.secondary)
                            .lineLimit(1)
                            .truncationMode(.tail)
                            .frame(maxWidth: .infinity, alignment: .leading)
                    }
                }
            } else {
                let visible = Array(state.items.prefix(2))
                let hiddenCount = max(0, state.items.count - visible.count) + state.extraCount
                VStack(alignment: .leading, spacing: 5) {
                    ForEach(visible) { item in
                        TaskRowView(item: item, primaryColor: .primary, secondaryColor: .secondary)
                    }
                    if hiddenCount > 0 {
                        Text("+\(hiddenCount) more")
                            .font(.caption2.weight(.medium))
                            .foregroundStyle(.secondary)
                            .lineLimit(1)
                            .truncationMode(.tail)
                            .padding(.leading, 12)
                    }
                }
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(.horizontal, 8)
        .padding(.top, 4)
        .padding(.bottom, 4)
    }
}

private struct TaskRowView: View {
    let item: LiveActivityTaskItem
    let primaryColor: Color
    let secondaryColor: Color

    var body: some View {
        HStack(spacing: 6) {
            Circle()
                .fill(ActivityPalette.accent(for: item.phase))
                .frame(width: 6, height: 6)
            Text(item.name)
                .font(.caption.weight(.semibold))
                .foregroundStyle(primaryColor)
                .lineLimit(1)
                .truncationMode(.tail)
            if !item.detail.isEmpty {
                Spacer(minLength: 6)
                Text(item.detail)
                    .font(.caption2)
                    .foregroundStyle(item.phase == .waiting ? ActivityPalette.waiting : secondaryColor)
                    .lineLimit(1)
                    .truncationMode(.tail)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }
}

private struct LockScreenActivityView: View {
    let brand: String
    let state: SeimeiActivityAttributes.ContentState

    var body: some View {
        let color = ActivityPalette.accent(for: state.phase)
        if state.phase == .done || state.items.count <= 1 {
            HStack(alignment: .center, spacing: 12) {
                ZStack {
                    RoundedRectangle(cornerRadius: 11, style: .continuous)
                        .fill(color.opacity(0.20))
                        .frame(width: 38, height: 38)
                    Image(systemName: ActivityPalette.iconName(for: state.phase))
                        .font(.system(size: 17, weight: .semibold))
                        .foregroundStyle(color)
                }

                VStack(alignment: .leading, spacing: 3) {
                    HStack(spacing: 6) {
                        Text(state.title)
                            .font(.subheadline.weight(.semibold))
                            .foregroundStyle(.white)
                            .lineLimit(1)
                            .truncationMode(.tail)

                        if state.needsApproval {
                            Text(state.approvalCount > 1 ? "\(state.approvalCount) waiting" : "Needs OK")
                                .font(.system(size: 11, weight: .semibold).monospacedDigit())
                                .foregroundStyle(.black)
                                .lineLimit(1)
                                .fixedSize()
                                .padding(.horizontal, 7)
                                .padding(.vertical, 2)
                                .background(color, in: Capsule())
                        }
                    }

                    if !state.detail.isEmpty {
                        Text(state.detail)
                            .font(.caption)
                            .foregroundStyle(.white.opacity(0.75))
                            .lineLimit(1)
                            .truncationMode(.tail)
                    }
                }

                Spacer(minLength: 6)

                VStack(alignment: .trailing, spacing: 2) {
                    if state.phase == .done {
                        Text("Done")
                            .font(.caption.weight(.semibold))
                            .foregroundStyle(color)
                            .lineLimit(1)
                            .fixedSize()
                    } else {
                        Text(state.startedAt, style: .timer)
                            .font(.caption.weight(.semibold).monospacedDigit())
                            .foregroundStyle(state.needsApproval ? color : .white)
                            .lineLimit(1)
                            .minimumScaleFactor(0.85)
                            .multilineTextAlignment(.trailing)
                            .frame(minWidth: 34, maxWidth: 54, alignment: .trailing)
                    }
                    Text(brand)
                        .font(.caption2)
                        .foregroundStyle(.white.opacity(0.55))
                        .lineLimit(1)
                        .truncationMode(.tail)
                }
            }
            .padding(.horizontal, 16)
            .padding(.vertical, 14)
        } else {
            let visible = Array(state.items.prefix(3))
            VStack(alignment: .leading, spacing: 8) {
                HStack(alignment: .center, spacing: 8) {
                    ZStack {
                        RoundedRectangle(cornerRadius: 8, style: .continuous)
                            .fill(color.opacity(0.20))
                            .frame(width: 26, height: 26)
                        Image(systemName: ActivityPalette.iconName(for: state.phase))
                            .font(.system(size: 13, weight: .semibold))
                            .foregroundStyle(color)
                    }

                    Text(brand)
                        .font(.subheadline.weight(.semibold))
                        .foregroundStyle(.white)
                        .lineLimit(1)
                        .truncationMode(.tail)

                    if state.needsApproval {
                        Text(state.approvalCount > 1 ? "\(state.approvalCount) waiting" : "Needs OK")
                            .font(.system(size: 11, weight: .semibold).monospacedDigit())
                            .foregroundStyle(.black)
                            .lineLimit(1)
                            .fixedSize()
                            .padding(.horizontal, 7)
                            .padding(.vertical, 2)
                            .background(color, in: Capsule())
                    } else {
                        Text("\(state.totalItemCount) active")
                            .font(.system(size: 11, weight: .semibold).monospacedDigit())
                            .foregroundStyle(color)
                            .lineLimit(1)
                            .fixedSize()
                            .padding(.horizontal, 7)
                            .padding(.vertical, 2)
                            .background(color.opacity(0.20), in: Capsule())
                    }

                    Spacer(minLength: 4)

                    Text(state.startedAt, style: .timer)
                        .font(.caption.weight(.semibold).monospacedDigit())
                        .foregroundStyle(state.needsApproval ? color : .white)
                        .lineLimit(1)
                        .minimumScaleFactor(0.85)
                        .multilineTextAlignment(.trailing)
                        .frame(minWidth: 34, maxWidth: 54, alignment: .trailing)
                }

                VStack(alignment: .leading, spacing: 5) {
                    ForEach(visible) { item in
                        TaskRowView(item: item, primaryColor: .white, secondaryColor: .white.opacity(0.72))
                    }
                    if state.extraCount > 0 {
                        Text("+\(state.extraCount) more")
                            .font(.caption2.weight(.medium))
                            .foregroundStyle(.white.opacity(0.55))
                            .lineLimit(1)
                            .truncationMode(.tail)
                            .padding(.leading, 12)
                    }
                }
            }
            .padding(.horizontal, 16)
            .padding(.vertical, 13)
        }
    }
}
