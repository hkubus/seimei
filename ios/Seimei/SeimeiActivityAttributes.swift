import ActivityKit
import Foundation
import SeimeiKit

/// ActivityKit attributes and dynamic state shared between Seimei and SeimeiWidgets.
struct SeimeiActivityAttributes: ActivityAttributes {
    struct ContentState: Codable, Hashable, Sendable {
        var title: String
        var detail: String
        var runningCount: Int
        var needsApproval: Bool
        var approvalCount: Int
        var startedAt: Date
        var phase: LiveActivityPhase
        var route: LiveActivityRoute

        init(snapshot: LiveActivitySnapshot) {
            self.title = snapshot.title
            self.detail = snapshot.detail
            self.runningCount = snapshot.runningCount
            self.needsApproval = snapshot.needsApproval
            self.approvalCount = snapshot.approvalCount
            self.startedAt = snapshot.startedAt
            self.phase = snapshot.phase
            self.route = snapshot.route
        }

        var snapshot: LiveActivitySnapshot {
            LiveActivitySnapshot(
                title: title,
                detail: detail,
                runningCount: runningCount,
                needsApproval: needsApproval,
                approvalCount: approvalCount,
                startedAt: startedAt,
                phase: phase,
                route: route
            )
        }
    }

    var brand: String
}
