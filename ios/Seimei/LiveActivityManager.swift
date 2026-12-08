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
    private var coordinator = LiveActivityCoordinator()
    private var userDismissedRun = false
    private var operationTask: Task<Void, Never>?
    private var completionTimerTask: Task<Void, Never>?
    private var pendingOnSettled: (@MainActor () -> Void)?

    init() {
        restoreExistingActivities()
    }

    var lastSnapshot: LiveActivitySnapshot? {
        coordinator.lastSnapshot
    }

    var isWorking: Bool {
        coordinator.isWorking
    }

    var hasPendingCompletion: Bool {
        coordinator.hasPendingCompletion
    }

    var hasActiveActivity: Bool {
        activeActivity() != nil
    }

    /// Reattaches to an activity that outlived an app relaunch and ends stale extras.
    private func restoreExistingActivities() {
        let active = Activity<SeimeiActivityAttributes>.activities.filter { $0.activityState == .active }
        guard let first = active.first else { return }
        currentActivity = first
        let effect = coordinator.restore(
            snapshot: first.content.state.snapshot,
            staleDate: first.content.staleDate
        )
        applyRestoredEffect(effect, activity: first)
        for extra in active.dropFirst() {
            enqueue {
                await extra.end(nil, dismissalPolicy: .immediate)
            }
        }
    }

    private func applyRestoredEffect(
        _ effect: LiveActivityEffect,
        activity: Activity<SeimeiActivityAttributes>
    ) {
        switch effect {
        case .holdCompletion(_, let dismissAt, let generation):
            scheduleCompletionDismissal(for: activity, dismissAt: dismissAt, generation: generation)
        case .endImmediately(let finalSnapshot):
            currentActivity = nil
            let finalContent = finalSnapshot.map {
                ActivityContent(state: SeimeiActivityAttributes.ContentState(snapshot: $0), staleDate: nil)
            }
            enqueue {
                await activity.end(finalContent, dismissalPolicy: .immediate)
            }
        default:
            break
        }
    }

    /// Derives the next snapshot and starts, updates, holds completion, or ends the Live Activity in order.
    func sync(
        input: LiveActivityInput,
        isForeground: Bool,
        allowDeferredDismissal: Bool = true,
        onSettled: (@MainActor () -> Void)? = nil
    ) {
        let existing = activeActivity()
        let hadPendingCompletion = coordinator.hasPendingCompletion
        let canStart = !userDismissedRun && isForeground && ActivityAuthorizationInfo().areActivitiesEnabled
        let effect = coordinator.sync(
            input: input,
            hasActiveActivity: existing != nil,
            canStartActivity: canStart,
            allowDeferredDismissal: allowDeferredDismissal
        )

        if !coordinator.isWorking && !coordinator.hasPendingCompletion {
            userDismissedRun = false
            cancelBackgroundRefresh()
        } else if coordinator.hasPendingCompletion {
            userDismissedRun = false
            cancelBackgroundRefresh()
        }

        switch effect {
        case .none:
            if !coordinator.isWorking && !coordinator.hasPendingCompletion {
                onSettled?()
            } else if coordinator.hasPendingCompletion, let onSettled {
                pendingOnSettled = onSettled
            }

        case .start(let snapshot):
            cancelCompletionTimer()
            pendingOnSettled = nil
            let state = SeimeiActivityAttributes.ContentState(snapshot: snapshot)
            let staleDate = Date().addingTimeInterval(15 * 60)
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
            } catch {
                // Live Activities may be disabled or transiently unavailable.
                coordinator.markStartFailed()
            }

        case .update(let snapshot):
            if hadPendingCompletion {
                cancelCompletionTimer()
                pendingOnSettled = nil
            }
            guard let existing else { return }
            let state = SeimeiActivityAttributes.ContentState(snapshot: snapshot)
            let staleDate = Date().addingTimeInterval(15 * 60)
            enqueue {
                let content = ActivityContent(state: state, staleDate: staleDate)
                await existing.update(content)
            }

        case .holdCompletion(let snapshot, let dismissAt, let generation):
            cancelCompletionTimer()
            pendingOnSettled = onSettled
            guard let existing else {
                firePendingOnSettled()
                return
            }
            let doneState = SeimeiActivityAttributes.ContentState(snapshot: snapshot)
            // Keep the activity active for 10s so the completion state stays visible in Dynamic Island as well as Lock Screen.
            enqueue {
                let content = ActivityContent(state: doneState, staleDate: dismissAt)
                await existing.update(content)
            }
            scheduleCompletionDismissal(for: existing, dismissAt: dismissAt, generation: generation)

        case .endAfter(let snapshot, let dismissAt):
            cancelCompletionTimer()
            pendingOnSettled = nil
            guard let existing else {
                onSettled?()
                return
            }
            currentActivity = nil
            let doneState = SeimeiActivityAttributes.ContentState(snapshot: snapshot)
            enqueue {
                let content = ActivityContent(state: doneState, staleDate: nil)
                await existing.end(content, dismissalPolicy: .after(dismissAt))
                onSettled?()
            }

        case .endImmediately(let finalSnapshot):
            cancelCompletionTimer()
            pendingOnSettled = nil
            guard let existing else {
                onSettled?()
                return
            }
            currentActivity = nil
            let finalContent = finalSnapshot.map {
                ActivityContent(state: SeimeiActivityAttributes.ContentState(snapshot: $0), staleDate: nil)
            }
            enqueue {
                await existing.end(finalContent, dismissalPolicy: .immediate)
                onSettled?()
            }
        }
    }

    /// Hands off any active 10-second completion hold to ActivityKit's system dismissal policy before app suspension.
    func flushPendingCompletionToSystem() {
        cancelCompletionTimer()
        let existing = activeActivity()
        let effect = coordinator.handOffCompletionToSystem()
        let settled = takePendingOnSettled()
        switch effect {
        case .endAfter(let snapshot, let dismissAt):
            guard let existing else {
                settled?()
                return
            }
            currentActivity = nil
            let doneState = SeimeiActivityAttributes.ContentState(snapshot: snapshot)
            enqueue {
                let content = ActivityContent(state: doneState, staleDate: nil)
                await existing.end(content, dismissalPolicy: .after(dismissAt))
                settled?()
            }
        case .endImmediately(let finalSnapshot):
            guard let existing else {
                settled?()
                return
            }
            currentActivity = nil
            let finalContent = finalSnapshot.map {
                ActivityContent(state: SeimeiActivityAttributes.ContentState(snapshot: $0), staleDate: nil)
            }
            enqueue {
                await existing.end(finalContent, dismissalPolicy: .immediate)
                settled?()
            }
        default:
            settled?()
        }
    }

    /// Immediately dismisses any active Live Activity (e.g. on logout or unpair).
    func endImmediately() {
        cancelCompletionTimer()
        pendingOnSettled = nil
        coordinator.reset()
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

    private func scheduleCompletionDismissal(
        for activity: Activity<SeimeiActivityAttributes>,
        dismissAt: Date,
        generation: UInt64
    ) {
        let delay = max(0, dismissAt.timeIntervalSinceNow)
        completionTimerTask = Task { @MainActor [weak self] in
            if delay > 0 {
                try? await Task.sleep(for: .seconds(delay))
            }
            guard let self, !Task.isCancelled else { return }
            let effect = self.coordinator.completionTimerFired(generation: generation)
            guard case .endImmediately(let finalSnapshot) = effect else { return }
            self.completionTimerTask = nil
            if self.currentActivity?.id == activity.id {
                self.currentActivity = nil
            }
            let settled = self.takePendingOnSettled()
            let finalContent = finalSnapshot.map {
                ActivityContent(state: SeimeiActivityAttributes.ContentState(snapshot: $0), staleDate: nil)
            }
            self.enqueue {
                await activity.end(finalContent, dismissalPolicy: .immediate)
                settled?()
            }
        }
    }

    private func cancelCompletionTimer() {
        completionTimerTask?.cancel()
        completionTimerTask = nil
    }

    private func takePendingOnSettled() -> (@MainActor () -> Void)? {
        let cb = pendingOnSettled
        pendingOnSettled = nil
        return cb
    }

    private func firePendingOnSettled() {
        takePendingOnSettled()?()
    }

    private func activeActivity() -> Activity<SeimeiActivityAttributes>? {
        if let current = currentActivity {
            switch current.activityState {
            case .active:
                return current
            case .dismissed:
                if !coordinator.hasPendingCompletion {
                    userDismissedRun = true
                }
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
