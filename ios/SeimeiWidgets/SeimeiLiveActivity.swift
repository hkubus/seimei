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
        HStack(spacing: 4) {
            if state.phase == .done {
                Text("Done")
                    .font(.caption2.weight(.semibold))
                    .foregroundStyle(color)
            } else {
                Text(state.startedAt, style: .timer)
                    .font(.caption2.weight(.semibold).monospacedDigit())
                    .foregroundStyle(state.needsApproval ? color : .primary)
                    .multilineTextAlignment(.trailing)
                    .frame(minWidth: 28, maxWidth: 44, alignment: .trailing)

                if state.runningCount > 1 {
                    Text("\(state.runningCount)")
                        .font(.system(size: 10, weight: .bold).monospacedDigit())
                        .foregroundStyle(.black)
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
        if state.phase == .running && state.runningCount > 1 {
            Text("\(state.runningCount)")
                .font(.caption2.weight(.bold).monospacedDigit())
                .foregroundStyle(color)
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
        HStack(spacing: 6) {
            ZStack {
                Circle()
                    .fill(color.opacity(0.20))
                    .frame(width: 24, height: 24)
                Image(systemName: ActivityPalette.iconName(for: state.phase))
                    .font(.system(size: 12, weight: .semibold))
                    .foregroundStyle(color)
            }
            Text(brand)
                .font(.caption.weight(.semibold))
                .foregroundStyle(.secondary)
                .lineLimit(1)
        }
    }
}

private struct ExpandedTrailingView: View {
    let state: SeimeiActivityAttributes.ContentState

    var body: some View {
        let color = ActivityPalette.accent(for: state.phase)
        HStack(spacing: 6) {
            if state.phase == .done {
                Text("Done")
                    .font(.caption.weight(.semibold))
                    .foregroundStyle(color)
            } else {
                if state.runningCount > 1 {
                    Text("\(state.runningCount) active")
                        .font(.system(size: 11, weight: .semibold).monospacedDigit())
                        .foregroundStyle(color)
                        .padding(.horizontal, 7)
                        .padding(.vertical, 2)
                        .background(color.opacity(0.18), in: Capsule())
                }
                Text(state.startedAt, style: .timer)
                    .font(.caption.weight(.semibold).monospacedDigit())
                    .foregroundStyle(state.needsApproval ? color : .primary)
                    .multilineTextAlignment(.trailing)
                    .frame(minWidth: 34, maxWidth: 52, alignment: .trailing)
            }
        }
    }
}

private struct ExpandedBottomView: View {
    let state: SeimeiActivityAttributes.ContentState

    var body: some View {
        let color = ActivityPalette.accent(for: state.phase)
        VStack(alignment: .leading, spacing: 4) {
            HStack(spacing: 6) {
                Text(state.title)
                    .font(.subheadline.weight(.semibold))
                    .foregroundStyle(.primary)
                    .lineLimit(1)
                Spacer(minLength: 4)
                if state.needsApproval {
                    Text(state.approvalCount > 1 ? "\(state.approvalCount) waiting" : "Needs you")
                        .font(.system(size: 11, weight: .semibold).monospacedDigit())
                        .foregroundStyle(.black)
                        .padding(.horizontal, 8)
                        .padding(.vertical, 2)
                        .background(color, in: Capsule())
                }
            }
            if !state.detail.isEmpty {
                Text(state.detail)
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .lineLimit(2)
                    .frame(maxWidth: .infinity, alignment: .leading)
            }
        }
        .padding(.top, 2)
    }
}

private struct LockScreenActivityView: View {
    let brand: String
    let state: SeimeiActivityAttributes.ContentState

    var body: some View {
        let color = ActivityPalette.accent(for: state.phase)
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

                    if state.needsApproval {
                        Text(state.approvalCount > 1 ? "\(state.approvalCount) waiting" : "Needs you")
                            .font(.system(size: 11, weight: .semibold).monospacedDigit())
                            .foregroundStyle(.black)
                            .padding(.horizontal, 7)
                            .padding(.vertical, 2)
                            .background(color, in: Capsule())
                    } else if state.runningCount > 1 {
                        Text("\(state.runningCount) running")
                            .font(.system(size: 11, weight: .semibold).monospacedDigit())
                            .foregroundStyle(color)
                            .padding(.horizontal, 7)
                            .padding(.vertical, 2)
                            .background(color.opacity(0.20), in: Capsule())
                    }
                }

                if !state.detail.isEmpty {
                    Text(state.detail)
                        .font(.caption)
                        .foregroundStyle(.white.opacity(0.75))
                        .lineLimit(2)
                }
            }

            Spacer(minLength: 4)

            VStack(alignment: .trailing, spacing: 2) {
                if state.phase == .done {
                    Text("Done")
                        .font(.caption.weight(.semibold))
                        .foregroundStyle(color)
                } else {
                    Text(state.startedAt, style: .timer)
                        .font(.caption.weight(.semibold).monospacedDigit())
                        .foregroundStyle(state.needsApproval ? color : .white)
                        .multilineTextAlignment(.trailing)
                        .frame(minWidth: 34, maxWidth: 52, alignment: .trailing)
                }
                Text(brand)
                    .font(.caption2)
                    .foregroundStyle(.white.opacity(0.55))
                    .lineLimit(1)
            }
        }
        .padding(.horizontal, 16)
        .padding(.vertical, 14)
    }
}
