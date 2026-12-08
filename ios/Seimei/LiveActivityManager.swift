import ActivityKit
import BackgroundTasks
import Foundation
import SeimeiKit

/// Manages the local ActivityKit Live Activity lifecycle without APNs push tokens.
@MainActor
final class LiveActivityManager {
    static var backgroundRefreshIdentifier: String {
        (Bundle.main.bundleIdentifier ?? "com.hisamiowo.seimei") + ".refresh"
    }

    private var currentActivity: Activity<SeimeiActivityAttributes>?
    private(set) var lastSnapshot: LiveActivitySnapshot?
    private var lastSyncedState: SeimeiActivityAttributes.ContentState?
    private var userDismissedRun = false
    private var operationTask: Task<Void, Never>?

    init() {
        restoreExistingActivities()
    }

    var isWorking: Bool {
        lastSnapshot?.isActive == true
    }

    var hasActiveActivity: Bool {
        activeActivity() != nil
    }

    /// Reattaches to an activity that outlived an app relaunch and ends stale extras.
    private func restoreExistingActivities() {
        let active = Activity<SeimeiActivityAttributes>.activities.filter { $0.activityState == .active }
        guard let first = active.first else { return }
        currentActivity = first
        let state = first.content.state
        lastSyncedState = state
        lastSnapshot = state.snapshot
        for extra in active.dropFirst() {
            enqueue {
                await extra.end(nil, dismissalPolicy: .immediate)
            }
        }
    }

    /// Derives the next snapshot and starts, updates, or ends the Live Activity in order.
    func sync(
        input: LiveActivityInput,
        isForeground: Bool,
        onSettled: (@MainActor () -> Void)? = nil
    ) {
        let next = LiveActivitySnapshot.derive(from: input, previous: lastSnapshot)

        guard let snapshot = next else {
            lastSnapshot = nil
            lastSyncedState = nil
            userDismissedRun = false
            cancelBackgroundRefresh()
            if let existing = activeActivity() {
                currentActivity = nil
                enqueue {
                    await existing.end(nil, dismissalPolicy: .immediate)
                    onSettled?()
                }
            } else {
                onSettled?()
            }
            return
        }

        if snapshot.phase == .done {
            let doneState = SeimeiActivityAttributes.ContentState(snapshot: snapshot)
            lastSnapshot = nil
            lastSyncedState = nil
            userDismissedRun = false
            cancelBackgroundRefresh()
            if let existing = activeActivity() {
                currentActivity = nil
                let dismissAt = Date().addingTimeInterval(5)
                enqueue {
                    let content = ActivityContent(state: doneState, staleDate: nil)
                    await existing.end(content, dismissalPolicy: .after(dismissAt))
                    onSettled?()
                }
            } else {
                onSettled?()
            }
            return
        }

        lastSnapshot = snapshot
        let state = SeimeiActivityAttributes.ContentState(snapshot: snapshot)
        let staleDate = Date().addingTimeInterval(15 * 60)

        if let existing = activeActivity() {
            guard lastSyncedState != state else { return }
            lastSyncedState = state
            enqueue {
                let content = ActivityContent(state: state, staleDate: staleDate)
                await existing.update(content)
            }
            return
        }

        // Respect manual Lock Screen dismissal until the current run finishes.
        guard !userDismissedRun else { return }
        // ActivityKit only allows starting a new Live Activity while the app is foregrounded.
        guard isForeground, ActivityAuthorizationInfo().areActivitiesEnabled else { return }

        let attributes = SeimeiActivityAttributes(brand: input.brand)
        let content = ActivityContent(state: state, staleDate: staleDate)
        do {
            // pushType: nil keeps the Live Activity local and requires no Push Notifications entitlement.
            let created = try Activity<SeimeiActivityAttributes>.request(
                attributes: attributes,
                content: content,
                pushType: nil
            )
            currentActivity = created
            lastSyncedState = state
        } catch {
            // Live Activities may be disabled or transiently unavailable.
        }
    }

    /// Immediately dismisses any active Live Activity (e.g. on logout or unpair).
    func endImmediately() {
        lastSnapshot = nil
        lastSyncedState = nil
        userDismissedRun = false
        cancelBackgroundRefresh()
        let toEnd = Activity<SeimeiActivityAttributes>.activities
        currentActivity = nil
        guard !toEnd.isEmpty else { return }
        enqueue {
            for activity in toEnd {
                await activity.end(nil, dismissalPolicy: .immediate)
            }
        }
    }

    /// Schedules a BGAppRefreshTask to check server status and settle the Island if suspended.
    func scheduleBackgroundRefresh() {
        let request = BGAppRefreshTaskRequest(identifier: Self.backgroundRefreshIdentifier)
        request.earliestBeginDate = Date(timeIntervalSinceNow: 60)
        try? BGTaskScheduler.shared.submit(request)
    }

    func cancelBackgroundRefresh() {
        BGTaskScheduler.shared.cancel(taskRequestWithIdentifier: Self.backgroundRefreshIdentifier)
    }

    func waitForPendingOperations() async {
        _ = await operationTask?.value
    }

    private func activeActivity() -> Activity<SeimeiActivityAttributes>? {
        if let current = currentActivity {
            switch current.activityState {
            case .active:
                return current
            case .dismissed:
                userDismissedRun = true
                currentActivity = nil
            case .ended, .stale:
                currentActivity = nil
            @unknown default:
                currentActivity = nil
            }
        }
        if let found = Activity<SeimeiActivityAttributes>.activities.first(where: { $0.activityState == .active }) {
            currentActivity = found
            return found
        }
        return nil
    }

    /// Serializes ActivityKit async calls on the main actor so rapid updates and ends stay in order.
    private func enqueue(_ work: @escaping @MainActor () async -> Void) {
        let previous = operationTask
        operationTask = Task { @MainActor in
            _ = await previous?.value
            await work()
        }
    }
}
