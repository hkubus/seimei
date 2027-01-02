import BackgroundTasks
import CryptoKit
import Foundation
import ImageIO
import LocalAuthentication
import Network
import Observation
import SeimeiKit
import SwiftUI
import UIKit
import UniformTypeIdentifiers
import UserNotifications

/// Back after this long in the background, the app locks and asks for Face ID again.
private let lockAfter: TimeInterval = 5 * 60

/// What a notification's action sends once the app is unlocked.
struct Answer {
    let post: Post
    /// What the user is told when it does not land.
    let failed: String
}

/// Top-level native destinations in the app's navigation drawer, matching Android's tabs.
enum Destination: Hashable {
    case chat
    case search
    case tasks
    case agents
    case watches
    case files
    case usage
    case settings
}

struct ProjectSuggestion: Identifiable, Hashable {
    let name: String
    let cwd: String
    let hasThread: Bool
    var id: String { name }
}

/// Pushed detail route inside the main navigation stack.
enum DetailRoute: Hashable {
    case worker(String)
    case session(Int64)
    case swarm(String)
}

/// Cached conversation state for Main or a background project thread.
private final class ConversationCache {
    var rawEvents: [[String: Any]] = []
    var seenEventIds: Set<Int64> = []
    var lastEventId: Int64 = 0
    var firstEventId: Int64 = 0
    var hasOlder = false
    var hasLoadedOlderPages = false
    var asks: AsksTracker
    var chatLog: ChatLog
    var trajLog: ChatLog
    var waitingApprovals = 0
    var pendingMessages: [PendingMessage] = []
    var liveStreams: [LiveStream] = []
    var pendingDeltas: [String: (text: String, lane: String, re: Int64)] = [:]
    var replyTo: ReplyTo? = nil
    var dispatcherConnected = false
    var dispatcherBusy = false
    var queuedCount = 0
    var turnStarted: Double = 0
    var turnSteps = 0
    var turnDoing = ""
    var harness = ""

    init() {
        let a = AsksTracker()
        self.asks = a
        self.chatLog = ChatLog(lane: "c", asks: a, compactTurns: true)
        self.trajLog = ChatLog(lane: "t", asks: a)
    }

    init(seeding th: ThreadInfo) {
        self.init()
        self.dispatcherConnected = th.connected
        self.dispatcherBusy = th.busy
        self.queuedCount = th.queued
        self.turnStarted = th.turnStarted
        self.turnSteps = th.turnSteps
        self.turnDoing = th.turnDoing
        self.harness = th.harness
    }
}

/// A pending outgoing message before the server echoes it back on the stream.
struct PendingMessage: Identifiable, Equatable {
    let id: String
    let text: String
    let imageData: [Data]
    let fileNames: [String]
    let filesData: [(name: String, data: Data)]
    let reply: ReplyTo?
    var mode: String? = nil
    var expectsReply = true
    var failed = false

    static func == (lhs: PendingMessage, rhs: PendingMessage) -> Bool {
        lhs.id == rhs.id && lhs.text == rhs.text && lhs.failed == rhs.failed
            && lhs.imageData.count == rhs.imageData.count && lhs.fileNames == rhs.fileNames
            && lhs.reply == rhs.reply && lhs.mode == rhs.mode
    }
}

/// One live streaming reply.
struct LiveStream: Identifiable, Equatable {
    let id: String
    var text: String
    var lane: String
    var re: Int64
}

/// A non-blocking bottom toast/snackbar with an optional action button (Undo / Retry).
struct ToastItem: Identifiable, Equatable {
    let id = UUID()
    let message: String
    let actionLabel: String?
    let action: (@MainActor () -> Void)?

    static func == (lhs: ToastItem, rhs: ToastItem) -> Bool {
        lhs.id == rhs.id
    }
}

/// Ensures each BGAppRefreshTask completes exactly once across expiration and async fetch.
@MainActor
private final class BackgroundRefreshRunner {
    private var task: BGAppRefreshTask?
    private var fetchTask: Task<Void, Never>?

    init(task: BGAppRefreshTask) {
        self.task = task
    }

    func attach(_ fetch: Task<Void, Never>) {
        fetchTask = fetch
    }

    func finish(success: Bool) {
        guard let activeTask = task else { return }
        task = nil
        fetchTask?.cancel()
        fetchTask = nil
        activeTask.setTaskCompleted(success: success)
    }
}

/// Thread-safe timestamp updated by SSE pings and events without waking the main actor.
private final class StreamClock: @unchecked Sendable {
    private let lock = NSLock()
    private var lastActivity: Date = .distantPast

    func touch() {
        lock.lock()
        lastActivity = Date()
        lock.unlock()
    }

    var age: TimeInterval {
        lock.lock()
        let last = lastActivity
        lock.unlock()
        return Date().timeIntervalSince(last)
    }
}

/// Bounded on-disk cache exclusively for immutable `/api/files/*` responses, kept separate from `.ephemeral` API/SSE.
private actor MediaDiskCache {
    private static let maxBytes: Int64 = 48 * 1024 * 1024
    private static let maxSingleFileBytes = 16 * 1024 * 1024
    private static let touchInterval: TimeInterval = 3600

    private let directory: URL
    private var minEpoch: UInt64 = 0

    init() {
        let base = FileManager.default.urls(for: .cachesDirectory, in: .userDomainMask).first
            ?? URL.temporaryDirectory
        self.directory = base.appendingPathComponent("seimei-media-cache", isDirectory: true)
    }

    func existingURL(server: String, path: String, epoch: UInt64) -> URL? {
        guard epoch >= minEpoch else { return nil }
        let url = fileURL(server: server, path: path)
        guard let values = try? url.resourceValues(forKeys: [.fileSizeKey, .contentModificationDateKey]),
              let size = values.fileSize, size > 0 else {
            return nil
        }
        if let modified = values.contentModificationDate,
           Date().timeIntervalSince(modified) > Self.touchInterval {
            try? FileManager.default.setAttributes([.modificationDate: Date()], ofItemAtPath: url.path)
        }
        return url
    }

    func store(_ data: Data, server: String, path: String, epoch: UInt64) -> URL? {
        guard epoch >= minEpoch,
              !data.isEmpty, data.count <= Self.maxSingleFileBytes else {
            return nil
        }
        let fm = FileManager.default
        do {
            try fm.createDirectory(at: directory, withIntermediateDirectories: true)
            let url = fileURL(server: server, path: path)
            try data.write(to: url, options: [.atomic, .completeFileProtectionUntilFirstUserAuthentication])
            pruneIfNeeded(keeping: url)
            return url
        } catch {
            return nil
        }
    }

    func purge(minEpoch: UInt64) {
        self.minEpoch = max(self.minEpoch, minEpoch)
        try? FileManager.default.removeItem(at: directory)
    }

    private func fileURL(server: String, path: String) -> URL {
        let digest = SHA256.hash(data: Data("\(server)\n\(path)".utf8))
        let name = digest.map { String(format: "%02x", $0) }.joined()
        return directory.appendingPathComponent(name, isDirectory: false)
    }

    private func pruneIfNeeded(keeping keepURL: URL) {
        let fm = FileManager.default
        let keys: Set<URLResourceKey> = [.fileSizeKey, .contentModificationDateKey, .isRegularFileKey]
        guard let urls = try? fm.contentsOfDirectory(
            at: directory, includingPropertiesForKeys: Array(keys), options: [.skipsHiddenFiles]
        ) else {
            return
        }
        var entries: [(url: URL, size: Int64, mtime: Date)] = []
        var total: Int64 = 0
        for url in urls {
            guard let vals = try? url.resourceValues(forKeys: keys),
                  vals.isRegularFile == true else { continue }
            let size = Int64(vals.fileSize ?? 0)
            total += size
            entries.append((url, size, vals.contentModificationDate ?? .distantPast))
        }
        guard total > Self.maxBytes else { return }
        entries.sort { $0.mtime < $1.mtime }
        for entry in entries where total > Self.maxBytes {
            if entry.url == keepURL { continue }
            try? fm.removeItem(at: entry.url)
            total -= entry.size
        }
    }
}

/// Hardware-encrypted bounded snapshot of recent Main chat events for instant cold-launch hydration.
private actor ChatDiskCache {
    private static let maxBytes = 1_048_576

    private let fileURL: URL
    private var minEpoch: UInt64 = 0

    init() {
        let base = FileManager.default.urls(for: .cachesDirectory, in: .userDomainMask).first
            ?? URL.temporaryDirectory
        self.fileURL = base.appendingPathComponent("seimei-chat-cache.json", isDirectory: false)
    }

    func save(data: Data, epoch: UInt64) {
        guard epoch >= minEpoch, data.count <= Self.maxBytes else { return }
        try? data.write(to: fileURL, options: [.atomic, .completeFileProtection])
    }

    func loadRawData(epoch: UInt64) -> Data? {
        guard epoch >= minEpoch,
              let data = try? Data(contentsOf: fileURL),
              !data.isEmpty, data.count <= Self.maxBytes else {
            return nil
        }
        return data
    }

    func purge(minEpoch: UInt64) {
        self.minEpoch = max(self.minEpoch, minEpoch)
        try? FileManager.default.removeItem(at: fileURL)
    }
}

/// The app's state: pairing in UserDefaults, session token in memory, live SSE stream and native screen models.
@MainActor
@Observable
final class Model {
    static let shared = Model()

    enum Phase: Equatable {
        case unpaired, locked, open
    }

    // Auth & lifecycle
    private(set) var phase: Phase
    private(set) var server: String
    private(set) var pairServer: String?
    private(set) var name: String
    private(set) var brand: String
    private(set) var faceID: Bool
    private(set) var token: String?
    private(set) var cookie: String?
    private(set) var busy = false
    var error: String?
    var toast: ToastItem?
    private var toastTask: Task<Void, Never>?

    // Navigation & appearance
    var destination: Destination = .chat {
        didSet {
            if destination == .chat && activeThreadId == nil && navPath.isEmpty { unreadChat = 0 }
            sendPresence(focused: true)
        }
    }
    /// Active lane inside Chat: "c" (Chat) or "t" (Trajectory).
    var chatLane: String = "c" {
        didSet {
            if chatLane == "c" && destination == .chat && activeThreadId == nil && navPath.isEmpty { unreadChat = 0 }
        }
    }
    /// Currently open project thread id inside the primary Chat shell, or nil for Main.
    private(set) var activeThreadId: String? = nil
    var activeThread: ThreadInfo? {
        guard let id = activeThreadId else { return nil }
        return thread(id: id)
    }
    var showCreateThreadSheet = false
    var settingsThreadId: String? = nil
    var tasksShowAllProjects = false
    var activeTasksProjectFilter: String? {
        let p = activeThread?.project.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        return p.isEmpty ? nil : p
    }
    var navPath: [DetailRoute] = [] {
        didSet {
            if destination == .chat && activeThreadId == nil && navPath.isEmpty { unreadChat = 0 }
            sendPresence(focused: true)
        }
    }
    var composerHeight: CGFloat = 68
    var themeId: String {
        didSet { UserDefaults.standard.set(themeId, forKey: "themeId") }
    }
    var themeMode: ThemeMode {
        didSet { UserDefaults.standard.set(themeMode.rawValue, forKey: "themeMode") }
    }
    var catppuccinAccent: String {
        didSet { UserDefaults.standard.set(catppuccinAccent, forKey: "catppuccinAccent") }
    }
    var backgroundLiveUpdates: Bool {
        didSet {
            UserDefaults.standard.set(backgroundLiveUpdates, forKey: "backgroundLiveUpdates")
            if backgroundLiveUpdates {
                keepAliveTimedOut = false
                reconcileBackgroundKeepAlive()
            } else {
                backgroundKeepAlive.stop()
                stopBackgroundSync()
            }
        }
    }
    var theme: SeimeiTheme { SeimeiTheme.named(themeId) }

    func resolvedTokens(for systemScheme: ColorScheme) -> Tokens {
        let effective: ColorScheme = themeMode.preferredColorScheme ?? systemScheme
        return theme.tokens(for: effective, accent: catppuccinAccent)
    }

    // Live connection & dispatcher state
    private(set) var online = false
    private(set) var awaySince: Date?
    private(set) var dispatcherConnected = false
    private(set) var dispatcherBusy = false
    private(set) var queuedCount = 0
    private(set) var turnStarted: Double = 0
    private(set) var turnSteps = 0
    private(set) var turnDoing = ""
    private(set) var harness = ""
    private(set) var serverBuild = ServerBuildInfo()
    private(set) var dismissedServerProtocol: Int
    private(set) var liveStreams: [LiveStream] = []
    private(set) var unreadChat = 0

    var liveTextTotalCount: Int {
        liveStreams.reduce(0) { $0 + $1.text.count }
    }

    func quoteText(for id: Int64) -> String? {
        chatLog.said[id]
    }

    // Chat & trajectory feeds + persisted composer state
    struct LiveRowUpdateBatch: Equatable {
        let seq: Int
        let updates: [ChatRowUpdate]
    }

    private var chatItemsVersion: UInt64 = 0
    private var trajectoryItemsVersion: UInt64 = 0
    var chatItems: [ChatItem] {
        _ = chatItemsVersion
        return chatLog.items
    }
    var trajectoryItems: [ChatItem] {
        _ = trajectoryItemsVersion
        return trajLog.items
    }
    /// O(1) key index lookup for the active lane's ChatLog.
    func chatIndexOfKey(_ key: String, lane: String = "c") -> Int? {
        (lane == "t" ? trajLog : chatLog).indexOfKey(key)
    }
    private(set) var historyGeneration = 0
    private(set) var liveRowUpdateBatch = LiveRowUpdateBatch(seq: 0, updates: [])
    private(set) var pendingMessages: [PendingMessage] = []
    private(set) var hasOlder = false
    private(set) var loadingOlder = false
    private(set) var waitingApprovals = 0
    private(set) var decidingAids: Set<String> = []
    var replyTo: ReplyTo?
    var gotoItemKey: String?
    var flashingItemKey: String?
    var chatDraft: String {
        didSet { scheduleDraftSave() }
    }
    var chatAttachedImages: [Data] = []
    var chatAttachedFiles: [(name: String, data: Data)] = []

    // Live detail feed for an open side thread, shikigami worker, or user session
    private(set) var detailKind: String?
    private(set) var detailId: String?
    private var detailItemsVersion: UInt64 = 0
    var detailItems: [ChatItem] {
        _ = detailItemsVersion
        return detailLog.items
    }
    private(set) var detailLoadGeneration = 0
    private(set) var detailPending: [PendingMessage] = []
    private(set) var detailLoading = false
    private(set) var detailReach: String?
    private(set) var detailDiff: SessionDiffSummary?
    private(set) var detailVia: String?
    private(set) var detailLiveTool: String?
    private(set) var detailLiveWhat: String?
    private(set) var detailLiveLines: [String] = []
    private(set) var detailMetrics: [String: Any]?

    // Secondary screens
    private(set) var workers: [WorkerInfo] = []
    private(set) var swarms: [SwarmInfo] = []
    private(set) var slashCommands: [SlashCommand] = []
    private(set) var allWorkers: [WorkerInfo]?
    private(set) var sessions: [SessionInfo] = []
    private(set) var threads: [ThreadInfo] = []
    private(set) var allThreads: [ThreadInfo]?
    private(set) var threadsArchived = 0
    private(set) var threadsFailed = false
    private(set) var threadsDefaults: [String: Any] = [:]
    private(set) var recentCwds: [String] = []
    private(set) var projectSuggestions: [ProjectSuggestion] = []
    private(set) var harnessesJSON: [String: Any] = [:]
    private(set) var threadMetrics: [String: Any]? = nil
    private(set) var taskBoard: TaskBoard?
    private(set) var taskArchive: [TaskItem] = []
    var tasks: [TaskItem] { taskBoard?.tasks ?? [] }
    private(set) var watches: [WatchRule] = []
    private(set) var gallery: [GalleryItem]?
    private(set) var galleryFailed = false
    private(set) var secrets: [SecretEntry] = []
    private(set) var auditEntries: [AuditEntry] = []
    private(set) var usageJSON: [String: Any] = [:]
    private(set) var usageTodayJSON: [String: Any] = [:]
    private(set) var costJSON: [String: Any] = [:]
    private(set) var searchHits: [SearchHit] = []
    private(set) var searchMore = false
    private(set) var searchedQuery = ""
    private(set) var searching = false
    private(set) var pushTestStatus: String?

    // Internal stream, cache & log state (non-UI, excluded from @Observable tracking).
    @ObservationIgnored private var device: String?
    @ObservationIgnored private var pendingPushToken: Data?
    @ObservationIgnored private var pendingAnswers: [Answer] = []
    @ObservationIgnored private var away: Date? = .distantPast
    @ObservationIgnored private let http: URLSession = {
        let config = URLSessionConfiguration.ephemeral
        config.urlCache = nil
        config.requestCachePolicy = .reloadIgnoringLocalCacheData
        return URLSession(configuration: config)
    }()
    @ObservationIgnored private let imageCache = NSCache<NSString, UIImage>()
    @ObservationIgnored private let thumbCache = NSCache<NSString, UIImage>()
    @ObservationIgnored private var inFlightImages: [String: (id: UUID, task: Task<UIImage?, Never>)] = [:]
    @ObservationIgnored private let mediaDiskCache = MediaDiskCache()
    @ObservationIgnored private let chatDiskCache = ChatDiskCache()
    @ObservationIgnored private var diskCacheEpoch: UInt64 = 0
    private static let liveRawEventLimit = 600
    private static let olderHistoryRawEventLimit = 2000
    private static let detailRawEventLimit = 800
    private static let maxCachedThreads = 6

    @ObservationIgnored private let pathMonitor = NWPathMonitor()
    @ObservationIgnored private var networkAvailable = true
    @ObservationIgnored private var networkInterfaceMask: UInt8 = 0
    @ObservationIgnored private var networkWaiters: [UUID: CheckedContinuation<Void, Never>] = [:]
    @ObservationIgnored private var streamTask: Task<Void, Never>?
    @ObservationIgnored private var streamOpenedAt: Date?
    @ObservationIgnored private var replayingReset = false
    @ObservationIgnored private var batchingEvents = false
    @ObservationIgnored private var liveActivitySyncDirty = false
    @ObservationIgnored private var hasLoadedOlderPages = false
    @ObservationIgnored private var memoryWarningObserver: NSObjectProtocol?
    @ObservationIgnored private let streamClock = StreamClock()
    @ObservationIgnored private var consecutiveBehindSyncs = 0
    @ObservationIgnored private var backgroundSyncTask: Task<Void, Never>?
    @ObservationIgnored private var sendGraceTask: Task<Void, Never>?
    @ObservationIgnored private var sendGraceActive = false
    @ObservationIgnored private var awayGraceTask: Task<Void, Never>?
    @ObservationIgnored private var seenTasks: [String: (id: UUID, task: Task<Void, Never>)] = [:]
    @ObservationIgnored private var searchTask: Task<Void, Never>?
    @ObservationIgnored private var sessionPollTask: Task<Void, Never>?
    @ObservationIgnored private var sessionRefreshTask: Task<Void, Never>?
    @ObservationIgnored private var deltaFlushTask: Task<Void, Never>?
    @ObservationIgnored private var draftSaveTask: Task<Void, Never>?
    @ObservationIgnored private var presenceTask: Task<Void, Never>?
    @ObservationIgnored private var presenceBgTask: UIBackgroundTaskIdentifier = .invalid
    @ObservationIgnored private var liveActivityBgTask: UIBackgroundTaskIdentifier = .invalid
    @ObservationIgnored private let liveActivity = LiveActivityManager()
    @ObservationIgnored private let backgroundKeepAlive = BackgroundKeepAlive()
    @ObservationIgnored private var keepAliveTimedOut = false
    @ObservationIgnored private var currentScenePhase: ScenePhase = .inactive
    @ObservationIgnored private var pendingDeepLink: DeepLinkRoute?
    @ObservationIgnored private var loadingHistory = false
    @ObservationIgnored private var batchingLiveActivitySync = false
    @ObservationIgnored private var lastPresenceKey: String?
    @ObservationIgnored private var watchesFetchedAt: Date = .distantPast
    @ObservationIgnored private var pendingDeltas: [String: (text: String, lane: String, re: Int64)] = [:]
    @ObservationIgnored private var mainCache = ConversationCache()
    @ObservationIgnored private var threadCaches: [String: ConversationCache] = [:]
    @ObservationIgnored private var threadCacheOrder: [String] = []
    @ObservationIgnored private var threadSwitchGen = 0
    @ObservationIgnored private var searchSeq = 0
    @ObservationIgnored private var detailGen = 0
    @ObservationIgnored private var rawEvents: [[String: Any]] = []
    @ObservationIgnored private var seenEventIds: Set<Int64> = []
    @ObservationIgnored private var lastEventId: Int64 = 0
    @ObservationIgnored private var firstEventId: Int64 = 0
    @ObservationIgnored private var chatLog = ChatLog(lane: "c", compactTurns: true)
    @ObservationIgnored private var trajLog = ChatLog(lane: "t")
    @ObservationIgnored private var asks = AsksTracker()
    @ObservationIgnored private var detailLog = ChatLog(lane: "c")
    @ObservationIgnored private var detailRawEvents: [[String: Any]] = []
    @ObservationIgnored private var detailIndexById: [Int64: Int] = [:]
    @ObservationIgnored private var detailLastEventId: Int64 = 0
    @ObservationIgnored private var detailGapAt: Int64 = 0
    @ObservationIgnored private var detailSessionNext: Int64?
    @ObservationIgnored private var detailSessionId: String?
    @ObservationIgnored private var publishedChatLogId: ObjectIdentifier?
    @ObservationIgnored private var publishedChatRevision: UInt64 = 0
    @ObservationIgnored private var publishedTrajLogId: ObjectIdentifier?
    @ObservationIgnored private var publishedTrajRevision: UInt64 = 0
    @ObservationIgnored private var publishedDetailLogId: ObjectIdentifier?
    @ObservationIgnored private var publishedDetailRevision: UInt64 = 0

    private init() {
        let defaults = UserDefaults.standard
        let device = defaults.string(forKey: "device")
        self.device = device
        server = defaults.string(forKey: "server") ?? ""
        name = defaults.string(forKey: "name") ?? ""
        brand = Brand.normalize(defaults.string(forKey: "brand"))
        faceID = defaults.object(forKey: "faceID") as? Bool ?? true
        themeId = defaults.string(forKey: "themeId") ?? "catppuccin"
        themeMode = ThemeMode(rawValue: defaults.string(forKey: "themeMode") ?? "") ?? .system
        catppuccinAccent = defaults.string(forKey: "catppuccinAccent") ?? CatppuccinAccent.defaultId
        backgroundLiveUpdates = defaults.object(forKey: "backgroundLiveUpdates") as? Bool ?? true
        chatDraft = defaults.string(forKey: "chatDraft") ?? ""
        dismissedServerProtocol = defaults.integer(forKey: "dismissedServerProtocol")
        imageCache.countLimit = 64
        imageCache.totalCostLimit = 32 * 1024 * 1024
        thumbCache.countLimit = 32
        phase = device == nil ? .unpaired : .locked
        pathMonitor.pathUpdateHandler = { [weak self] path in
            let available = path.status == .satisfied
            var mask: UInt8 = 0
            if path.usesInterfaceType(.wifi) { mask |= 1 }
            if path.usesInterfaceType(.cellular) { mask |= 2 }
            if path.usesInterfaceType(.wiredEthernet) { mask |= 4 }
            Task { @MainActor [weak self] in
                self?.updateNetworkAvailability(available, interfaceMask: mask)
            }
        }
        pathMonitor.start(queue: DispatchQueue(label: "seimei.net", qos: .utility))
        AudioClipPlayer.shared.onSessionRelease = { [weak self] in
            guard let self, self.backgroundKeepAlive.isActive else { return false }
            self.backgroundKeepAlive.restoreSessionAfterClip()
            return true
        }
        memoryWarningObserver = NotificationCenter.default.addObserver(
            forName: UIApplication.didReceiveMemoryWarningNotification,
            object: nil,
            queue: nil
        ) { [weak self] _ in
            Task { @MainActor [weak self] in
                self?.handleMemoryWarning()
            }
        }
    }

    /// Drops transient caches and trims active logs under iOS memory pressure.
    private func handleMemoryWarning() {
        imageCache.removeAllObjects()
        thumbCache.removeAllObjects()
        MarkdownParser.clearInlineMathCache()
        threadCaches.removeAll()
        threadCacheOrder.removeAll()
        hasLoadedOlderPages = false
        mainCache.hasLoadedOlderPages = false
        trimActiveHistoryIfNeeded(forceLiveCap: true)
        trimCacheIfNeeded(mainCache, forceLiveCap: true)
        if detailId == nil {
            detailLog = ChatLog(lane: "c")
            detailRawEvents.removeAll()
            detailIndexById.removeAll()
        } else {
            trimDetailHistoryIfNeeded()
        }
        if !AudioClipPlayer.shared.isPlaying {
            Task.detached(priority: .utility) {
                AudioClipPlayer.pruneCache()
            }
        }
        publishDetailLog()
        publishLogs()
    }

    private func updateNetworkAvailability(_ available: Bool, interfaceMask: UInt8) {
        let prevMask = networkInterfaceMask
        networkAvailable = available
        if available {
            networkInterfaceMask = interfaceMask
            let waiters = Array(networkWaiters.values)
            networkWaiters.removeAll()
            for w in waiters { w.resume() }
            // Reconnect immediately on Wi-Fi <-> cellular handoff instead of waiting on a dead socket.
            if prevMask != 0 && interfaceMask != 0 && prevMask != interfaceMask,
               phase == .open, isAuthenticated, streamTask != nil,
               currentScenePhase != .background || backgroundKeepAlive.isActive || liveActivityBgTask != .invalid {
                startStream()
            }
        }
    }

    private func waitForNetwork() async {
        guard !networkAvailable, !Task.isCancelled else { return }
        let waiterId = UUID()
        await withTaskCancellationHandler {
            await withCheckedContinuation { cont in
                if networkAvailable || Task.isCancelled {
                    cont.resume()
                } else {
                    networkWaiters[waiterId] = cont
                }
            }
        } onCancel: {
            Task { @MainActor [weak self] in
                self?.cancelNetworkWaiter(waiterId)
            }
        }
    }

    private func cancelNetworkWaiter(_ id: UUID) {
        networkWaiters.removeValue(forKey: id)?.resume()
    }

    private func draftKey(for threadId: String?) -> String {
        if let tid = threadId, !tid.isEmpty {
            return "threadDraft:\(tid)"
        }
        return "chatDraft"
    }

    private func scheduleDraftSave() {
        let key = draftKey(for: activeThreadId)
        draftSaveTask?.cancel()
        draftSaveTask = Task { [weak self] in
            try? await Task.sleep(nanoseconds: 500_000_000)
            guard let self, !Task.isCancelled else { return }
            UserDefaults.standard.set(self.chatDraft, forKey: key)
        }
    }

    private func flushDraftSave() {
        draftSaveTask?.cancel()
        draftSaveTask = nil
        UserDefaults.standard.set(chatDraft, forKey: draftKey(for: activeThreadId))
    }

    static var canFaceID: Bool {
        LAContext().canEvaluatePolicy(.deviceOwnerAuthenticationWithBiometrics, error: nil)
    }

    var api: Api {
        Api(server: server, token: token, cookie: cookie, session: http)
    }

    var isAuthenticated: Bool {
        token != nil || cookie != nil
    }

    /// True when the connected server reports a higher `client_protocol` than this Xcode build.
    var isServerAhead: Bool {
        serverBuild.isServerAhead(of: AppInfo.clientProtocol)
    }

    /// True when the subtle top update banner should show in MainView.
    var showUpdateBanner: Bool {
        serverBuild.shouldShowBanner(
            localProtocol: AppInfo.clientProtocol,
            dismissedProtocol: dismissedServerProtocol
        )
    }

    func dismissUpdateBanner() {
        guard let remote = serverBuild.clientProtocol else { return }
        dismissedServerProtocol = remote
        UserDefaults.standard.set(remote, forKey: "dismissedServerProtocol")
    }

    /// Total waiting items for the drawer badge: pending cards/unread threads, asking agents, and unread chat out of view.
    var drawerBadgeCount: Int {
        let viewingThread = destination == .chat && chatLane == "c" && navPath.isEmpty ? activeThreadId : nil
        let threadAlerts = threads.filter { !$0.archived && $0.id != viewingThread }.reduce(0) {
            $0 + ($1.pendingCards > 0 ? $1.pendingCards : $1.unreadCount)
        }
        let askingWorkers = workers.filter { !$0.archived && $0.ownerThread.isEmpty && $0.state == "asking" }.count
        let askingSessions = sessions.filter { !$0.archived && $0.uiState == "ask" }.count
        let mainVisible = destination == .chat && activeThreadId == nil && chatLane == "c" && navPath.isEmpty
        return threadAlerts + askingWorkers + askingSessions + (mainVisible ? 0 : unreadChat)
    }

    /// Five-hour utilization fraction (0...1) for the drawer UsageRing.
    var fiveHourUtilization: Double? {
        if let windows = usageJSON["windows"] as? [String: Any],
           let five = windows["five_hour"] as? [String: Any],
           let u = (five["utilization"] as? NSNumber)?.doubleValue {
            return min(max(u, 0), 1)
        }
        if let byH = usageJSON["by_harness"] as? [String: Any] {
            for (_, v) in byH {
                if let h = v as? [String: Any],
                   let windows = h["windows"] as? [String: Any],
                   let five = windows["five_hour"] as? [String: Any],
                   let u = (five["utilization"] as? NSNumber)?.doubleValue {
                    return min(max(u, 0), 1)
                }
            }
        }
        return nil
    }

    // MARK: - Non-blocking Toast / Snackbar

    func showToast(_ message: String, actionLabel: String? = nil, action: (@MainActor () -> Void)? = nil) {
        toastTask?.cancel()
        withAnimation(Motion.snappy) {
            toast = ToastItem(message: message, actionLabel: actionLabel, action: action)
        }
        let currentId = toast?.id
        let durationNs: UInt64 = action == nil ? 3_200_000_000 : 5_000_000_000
        toastTask = Task { [weak self] in
            try? await Task.sleep(nanoseconds: durationNs)
            guard let self, self.toast?.id == currentId else { return }
            withAnimation(Motion.snappy) { self.toast = nil }
        }
    }

    func dismissToast() {
        toastTask?.cancel()
        withAnimation(Motion.snappy) { toast = nil }
    }

    // MARK: - Scene lifecycle

    func scene(_ scene: ScenePhase) {
        currentScenePhase = scene
        switch scene {
        case .inactive:
            flushDraftSave()
            sessionPollTask?.cancel()
            sessionPollTask = nil
            reconcileBackgroundKeepAlive()
        case .background:
            away = Date()
            keepAliveTimedOut = false
            flushDraftSave()
            persistMainHistorySnapshot()
            // Evict RAM image caches and trim inactive thread caches; disk media cache stays warm for resume.
            imageCache.removeAllObjects()
            thumbCache.removeAllObjects()
            evictThreadCaches(keepingAtMost: 2)
            sendPresence(focused: false, immediate: true)
            if shouldKeepAlive {
                syncLiveActivity()
                liveActivity.flushPendingUpdateIfNeeded()
                liveActivity.scheduleBackgroundRefresh()
                beginLiveActivityBackgroundGrace()
                if backgroundLiveUpdates {
                    backgroundKeepAlive.enterBackground { [weak self] in
                        self?.handleKeepAliveTimeout()
                    }
                }
                if streamTask == nil {
                    startStream()
                }
                startBackgroundSync()
            } else {
                backgroundKeepAlive.stop()
                stopBackgroundSync()
                endLiveActivityBgTask()
                stopStream()
            }
        case .active:
            keepAliveTimedOut = false
            stopBackgroundSync()
            backgroundKeepAlive.disarmTimeout()
            endLiveActivityBgTask()
            liveActivity.cancelBackgroundRefresh()
            UNUserNotificationCenter.current().removeAllDeliveredNotifications()
            if away != nil {
                lockIfStale()
                away = nil
                if phase == .locked {
                    unlock()
                } else if phase == .open {
                    if streamTask == nil || !online {
                        startStream()
                    } else {
                        sendPresence(focused: true, immediate: true)
                    }
                    if detailKind == "session", let pid = detailId {
                        startSessionPolling(pid: pid, gen: detailGen)
                    }
                }
            } else if phase == .open, detailKind == "session", let pid = detailId, sessionPollTask == nil {
                startSessionPolling(pid: pid, gen: detailGen)
            }
            if phase == .open {
                syncLiveActivity()
            } else {
                backgroundKeepAlive.stop()
            }
        @unknown default:
            break
        }
    }

    private func lockIfStale() {
        if phase == .open, let since = away, Date().timeIntervalSince(since) > lockAfter {
            lock(clearLiveActivity: false)
        }
    }

    // MARK: - Pairing, Login, Lock, Unpair

    func checkServer(_ typed: String) {
        guard !busy else { return }
        let origin: String
        do {
            origin = try Server.normalize(typed)
        } catch {
            self.error = (error as? Server.Refusal)?.why
            return
        }
        error = nil
        busy = true
        Task {
            let place = Server.shown(origin)
            let pairing = Pairing(api: Api(server: origin, session: http))
            do {
                let serverBrand = try await pairing.hello()
                setBrand(serverBrand)
                pairServer = origin
                busy = false
            } catch {
                busy = false
                switch error as? ApiError {
                case .wrongHost:
                    self.error = "\(place) is \(brand), but its config.toml gives another address as origin. Use that one."
                case .network:
                    self.error = "Couldn't reach \(place)"
                default:
                    self.error = "\(place) answers, but it isn't \(brand)"
                }
            }
        }
    }

    func changeServer() {
        error = nil
        pairServer = nil
    }

    func pair(server typed: String, code: String, name: String, faceID: Bool) {
        guard !busy else { return }
        let origin: String
        do {
            origin = try Server.normalize(typed)
        } catch {
            self.error = (error as? Server.Refusal)?.why
            return
        }
        if PairCode.normalize(code).isEmpty {
            error = "Type the pairing code"
            return
        }
        if faceID && !Model.canFaceID {
            error = "Set up Face ID on this iPhone first, or turn off Unlock with Face ID."
            return
        }
        error = nil
        busy = true
        Task {
            let place = Server.shown(origin)
            let pairing = Pairing(api: Api(server: origin, session: http))
            do {
                let serverBrand = try await pairing.hello()
                setBrand(serverBrand)
            } catch {
                busy = false
                self.error = pairHelloError(error, place: place)
                return
            }
            do {
                let key = try PhoneKey.create(faceID: faceID)
                let device = try await pairing.claim(code: code, name: name, key: key)
                remember(server: origin, device: device, name: name, faceID: faceID)
            } catch {
                PhoneKey.delete()
                busy = false
                self.error = pairClaimError(error, place: place)
                return
            }
            pairServer = nil
            busy = false
            phase = .locked
            unlock()
        }
    }

    func pairWithPassword(server typed: String, password: String, name: String, faceID: Bool) {
        guard !busy else { return }
        let origin: String
        do {
            origin = try Server.normalize(typed)
        } catch {
            self.error = (error as? Server.Refusal)?.why
            return
        }
        guard !password.isEmpty else {
            error = "Type the password"
            return
        }
        if faceID && !Model.canFaceID {
            error = "Set up Face ID on this iPhone first, or turn off Unlock with Face ID."
            return
        }
        error = nil
        busy = true
        Task {
            let place = Server.shown(origin)
            let baseApi = Api(server: origin, session: http)
            do {
                let serverBrand = try await Pairing(api: baseApi).hello()
                setBrand(serverBrand)
                let (_, sessionCookie) = try await baseApi.postAsPage("api/auth/password", ["password": password])
                let authed = Api(server: origin, cookie: sessionCookie, session: http)
                let pairAns = try await authed.post("api/devices/pair")
                guard let code = pairAns["code"] as? String, !code.isEmpty else {
                    throw ApiError.badAnswer
                }
                let key = try PhoneKey.create(faceID: faceID)
                let device = try await Pairing(api: baseApi).claim(code: code, name: name, key: key)
                _ = try? await authed.post("api/auth/logout")
                remember(server: origin, device: device, name: name, faceID: faceID)
            } catch {
                PhoneKey.delete()
                busy = false
                switch error as? ApiError {
                case .unauthorized:
                    self.error = "Wrong password"
                case .network:
                    self.error = "Couldn't reach \(place)"
                case .status(_, let said):
                    self.error = "The server said: \(said)"
                default:
                    self.error = "Couldn't pair with password."
                }
                return
            }
            pairServer = nil
            busy = false
            phase = .locked
            unlock()
        }
    }

    func passwordLogin(password: String) {
        guard !busy, !password.isEmpty, !server.isEmpty else { return }
        error = nil
        busy = true
        Task {
            do {
                let (ans, sessionCookie) = try await Api(server: server, session: http).postAsPage(
                    "api/auth/password", ["password": password]
                )
                if let tok = ans["token"] as? String, !tok.isEmpty {
                    token = tok
                } else {
                    cookie = sessionCookie
                }
                busy = false
                phase = .open
                await hydrateCachedMainHistoryIfNeeded()
                applyPendingDeepLink()
                registerPush()
                flushPendingPushToken()
                sendPendingAnswers()
                startStream()
            } catch {
                busy = false
                switch error as? ApiError {
                case .unauthorized:
                    self.error = "Wrong password"
                case .network:
                    self.error = "Couldn't reach \(Server.shown(server))"
                default:
                    self.error = "Login failed. Try again."
                }
            }
        }
    }

    private func pairHelloError(_ error: Error, place: String) -> String {
        switch error as? ApiError {
        case .wrongHost:
            return "\(place) is \(brand), but its config.toml gives another address as origin. Use that one."
        case .network:
            return "Couldn't reach \(place)"
        default:
            return "\(place) answers, but it isn't \(brand)"
        }
    }

    private func pairClaimError(_ error: Error, place: String) -> String {
        switch error as? ApiError {
        case .unauthorized:
            return "Wrong or expired code"
        case .network:
            return "Couldn't reach \(place)"
        case .status(_, let said):
            return "The server said: \(said)"
        case nil:
            return "Couldn't make this iPhone's key: \(error.localizedDescription)"
        default:
            return "The server's answer made no sense. Is this \(brand)?"
        }
    }

    func unlock() {
        guard phase == .locked, !busy, let device else { return }
        guard UIApplication.shared.applicationState != .background else { return }
        guard let key = PhoneKey.load(brand: brand) else {
            forget(why: "This iPhone's key is gone. Pair it again with a new code.")
            return
        }
        error = nil
        busy = true
        Task {
            do {
                token = try await Pairing(api: api).login(device: device, key: key)
                cookie = nil
                busy = false
                phase = .open
                await hydrateCachedMainHistoryIfNeeded()
                applyPendingDeepLink()
                registerPush()
                flushPendingPushToken()
                sendPendingAnswers()
                startStream()
            } catch {
                busy = false
                switch error as? ApiError {
                case .unpaired:
                    forget(why: "This iPhone was unpaired on the server. Pair it again with a new code.")
                case .network:
                    self.error = "Couldn't reach \(Server.shown(server))"
                case nil:
                    self.error =
                        "Face ID didn't unlock the key. If Face ID changed since pairing, unpair and pair again."
                default:
                    self.error = "Login failed. Try again, or unpair and pair again."
                }
            }
        }
    }

    func lock(clearLiveActivity: Bool = true) {
        clearSendGrace()
        consecutiveBehindSyncs = 0
        AudioClipPlayer.shared.stop()
        backgroundKeepAlive.stop()
        stopBackgroundSync()
        endLiveActivityBgTask()
        if clearLiveActivity {
            liveActivity.endImmediately()
            imageCache.removeAllObjects()
            thumbCache.removeAllObjects()
            for (_, entry) in inFlightImages { entry.task.cancel() }
            inFlightImages.removeAll()
            MarkdownParser.clearInlineMathCache()
            diskCacheEpoch &+= 1
            let nextEpoch = diskCacheEpoch
            let mediaCache = mediaDiskCache
            let historyCache = chatDiskCache
            Task {
                await mediaCache.purge(minEpoch: nextEpoch)
                await historyCache.purge(minEpoch: nextEpoch)
            }
        }
        stopStream()
        if isAuthenticated {
            let old = api
            Task { _ = try? await old.post("api/auth/logout") }
        }
        token = nil
        cookie = nil
        online = false
        awaySince = nil
        phase = .locked
    }

    func unpair() {
        guard !busy else { return }
        stopStream()
        let currentDevice = device
        let existingApi = isAuthenticated ? api : nil
        busy = true
        Task {
            if let currentDevice, let existingApi {
                _ = try? await existingApi.post("api/devices/\(Api.escape(currentDevice))/revoke")
            }
            busy = false
            forget(why: nil)
        }
    }

    private func forget(why: String?) {
        clearSendGrace()
        consecutiveBehindSyncs = 0
        AudioClipPlayer.shared.stop(clearCache: true)
        backgroundKeepAlive.stop()
        stopBackgroundSync()
        endLiveActivityBgTask()
        liveActivity.endImmediately()
        pendingDeepLink = nil
        PhoneKey.delete()
        setBrand(nil)
        remember(server: server, device: nil, name: name, faceID: faceID)
        pairServer = nil
        token = nil
        cookie = nil
        pendingAnswers = []
        pendingMessages = []
        rawEvents = []
        seenEventIds = []
        lastEventId = 0
        firstEventId = 0
        hasOlder = false
        hasLoadedOlderPages = false
        loadingOlder = false
        asks = AsksTracker()
        chatLog = ChatLog(lane: "c", asks: asks, compactTurns: true)
        trajLog = ChatLog(lane: "t", asks: asks)
        publishLogs()
        historyGeneration = 0
        waitingApprovals = 0
        decidingAids = []
        replyTo = nil
        liveStreams = []
        dispatcherBusy = false
        turnStarted = 0
        turnSteps = 0
        turnDoing = ""
        queuedCount = 0
        dispatcherConnected = false
        serverBuild = ServerBuildInfo()
        online = false
        awaySince = nil
        unreadChat = 0
        detailKind = nil
        detailId = nil
        detailLog = ChatLog(lane: "c")
        publishDetailLog()
        detailLoadGeneration = 0
        detailPending = []
        detailRawEvents = []
        detailIndexById = [:]
        detailLastEventId = 0
        detailGapAt = 0
        detailSessionNext = nil
        detailSessionId = nil
        detailLoading = false
        detailMetrics = nil
        navPath = []
        activeThreadId = nil
        showCreateThreadSheet = false
        settingsThreadId = nil
        tasksShowAllProjects = false
        mainCache = ConversationCache()
        threadCaches = [:]
        threadCacheOrder = []
        threadSwitchGen += 1
        threadsDefaults = [:]
        recentCwds = []
        projectSuggestions = []
        harnessesJSON = [:]
        threadMetrics = nil
        destination = .chat
        chatLane = "c"
        workers = []
        allWorkers = nil
        sessions = []
        threads = []
        allThreads = nil
        threadsArchived = 0
        taskBoard = nil
        taskArchive = []
        watches = []
        gallery = nil
        secrets = []
        auditEntries = []
        usageJSON = [:]
        usageTodayJSON = [:]
        costJSON = [:]
        searchHits = []
        searchMore = false
        searchedQuery = ""
        imageCache.removeAllObjects()
        thumbCache.removeAllObjects()
        for (_, entry) in inFlightImages { entry.task.cancel() }
        inFlightImages.removeAll()
        MarkdownParser.clearInlineMathCache()
        diskCacheEpoch &+= 1
        let nextEpoch = diskCacheEpoch
        let mediaCache = mediaDiskCache
        let historyCache = chatDiskCache
        Task {
            await mediaCache.purge(minEpoch: nextEpoch)
            await historyCache.purge(minEpoch: nextEpoch)
        }
        phase = .unpaired
        error = why
        UNUserNotificationCenter.current().removeAllDeliveredNotifications()
    }

    private func remember(server: String, device: String?, name: String, faceID: Bool) {
        self.server = server
        self.device = device
        self.name = name
        self.faceID = faceID
        let defaults = UserDefaults.standard
        defaults.set(server, forKey: "server")
        defaults.set(device, forKey: "device")
        defaults.set(name, forKey: "name")
        defaults.set(faceID, forKey: "faceID")
    }

    private func setBrand(_ raw: String?) {
        let next = Brand.normalize(raw)
        if next != brand {
            brand = next
        }
        UserDefaults.standard.set(next, forKey: "brand")
    }

    // MARK: - Live SSE Stream & History

    func retryNow() {
        startStream()
    }

    func startStream() {
        guard phase == .open, isAuthenticated else { return }
        stopStream()
        scheduleAwayGrace()
        streamTask = Task { [weak self] in
            var backoff: Double = 1
            while !Task.isCancelled {
                guard let self else { return }
                await self.waitForNetwork()
                guard !Task.isCancelled else { return }
                self.streamOpenedAt = nil
                do {
                    // Only download full history on cold start; subsequent reconnects resume incrementally via ?after=.
                    let mainLast = self.activeThreadId == nil ? self.lastEventId : self.mainCache.lastEventId
                    if mainLast == 0 {
                        try await self.loadHistory()
                    }
                    let after = self.activeThreadId == nil ? self.lastEventId : self.mainCache.lastEventId
                    let currentApi = self.api
                    let clock = self.streamClock
                    try await currentApi.stream(
                        after: after,
                        onOpen: { [weak self] in
                            clock.touch()
                            await MainActor.run {
                                guard let self else { return }
                                self.streamOpenedAt = Date()
                                self.awayGraceTask?.cancel()
                                self.awaySince = nil
                                self.online = true
                                self.sendPresence(focused: self.currentScenePhase == .active, immediate: true)
                            }
                            await self?.refreshTasks()
                            if await self?.activeThreadId != nil {
                                await self?.refreshActiveThread(reset: false)
                            }
                            if await self?.detailId != nil {
                                await self?.refreshDetail(reset: false)
                            }
                        },
                        onPing: {
                            clock.touch()
                        },
                        onEvents: { [weak self] evs in
                            clock.touch()
                            await MainActor.run {
                                guard let self else { return }
                                self.performEventBatch {
                                    for ev in evs {
                                        self.handleEvent(ev)
                                    }
                                }
                            }
                        }
                    )
                } catch ApiError.unauthorized {
                    self.lock()
                    return
                } catch is CancellationError {
                    return
                } catch {
                    self.online = false
                    if self.awaySince == nil {
                        self.scheduleAwayGrace()
                    }
                }
                if let openedAt = self.streamOpenedAt, Date().timeIntervalSince(openedAt) > 10 {
                    backoff = 1
                }
                self.streamOpenedAt = nil
                let jittered = backoff * Double.random(in: 0.8...1.2)
                do {
                    try await Task.sleep(nanoseconds: UInt64(jittered * 1_000_000_000))
                } catch {
                    return
                }
                let maxBackoff: Double = self.hasActiveWork ? 15 : 60
                backoff = min(backoff * 2, maxBackoff)
            }
        }
    }

    private func scheduleAwayGrace() {
        awayGraceTask?.cancel()
        awayGraceTask = Task { [weak self] in
            try? await Task.sleep(nanoseconds: 8_000_000_000)
            guard let self, !Task.isCancelled, !self.online else { return }
            self.awaySince = Date()
        }
    }

    private func stopStream() {
        streamTask?.cancel()
        streamTask = nil
        awayGraceTask?.cancel()
        awayGraceTask = nil
        sessionPollTask?.cancel()
        sessionPollTask = nil
        sessionRefreshTask?.cancel()
        sessionRefreshTask = nil
        deltaFlushTask?.cancel()
        deltaFlushTask = nil
        pendingDeltas.removeAll()
        searchTask?.cancel()
        searchTask = nil
        presenceTask?.cancel()
        presenceTask = nil
        streamOpenedAt = nil
        replayingReset = false
        online = false
    }

    private func loadHistory() async throws {
        let r = try await api.get("api/history?limit=200")
        loadingHistory = true
        defer {
            loadingHistory = false
            syncLiveActivity()
        }
        if let serverBrand = r["name"] as? String { setBrand(serverBrand) }
        if let rawCmds = r["commands"] {
            let parsed = SlashCommand.list(from: rawCmds)
            if !parsed.isEmpty { slashCommands = parsed }
        }
        if slashCommands.isEmpty { refreshCommands() }
        applyServerBuild(r)
        let evs = (r["events"] as? [[String: Any]]) ?? []
        rawEvents = evs
        seenEventIds = Set(evs.compactMap {
            let id = jsonInt64($0, "id")
            return id > 0 ? id : nil
        })
        lastEventId = jsonInt64(r, "last")
        firstEventId = evs.first.map { jsonInt64($0, "id") } ?? 0
        hasOlder = firstEventId > 1
        hasLoadedOlderPages = false
        replayingReset = false
        if let st = r["state"] as? [String: Any] { applyState(st) }
        if let ws = r["workers"] as? [[String: Any]] { workers = ws.compactMap(WorkerInfo.init) }
        if let ss = r["sessions"] as? [[String: Any]] { sessions = ss.compactMap(SessionInfo.init) }
        if let th = r["threads"] as? [String: Any] { applyThreads(th) }
        if let h = r["harnesses"] as? [String: Any] { harnessesJSON = h }
        // The history bootstrap carries the swarms too, so a restart shows them before any mutation.
        if let sw = r["swarms"] as? [[String: Any]] {
            let next = sw.compactMap(SwarmInfo.init)
            if swarms != next { swarms = next }
        }
        if let u = r["usage"] as? [String: Any] { usageJSON = u }
        if let tb = r["tasks"] as? [String: Any] { taskBoard = TaskBoard(json: tb) }
        let echoed = Set(evs.map { jsonStr($0, "cid") }.filter { !$0.isEmpty })
        pendingMessages.removeAll { echoed.contains($0.id) }
        rebuildLogs()
        historyGeneration += 1
        persistMainHistorySnapshot()
    }

    func loadOlder() {
        guard !loadingOlder, hasOlder, firstEventId > 1 else { return }
        let targetThread = activeThreadId
        let beforeId = firstEventId
        loadingOlder = true
        Task {
            defer {
                if activeThreadId == targetThread {
                    loadingOlder = false
                }
            }
            do {
                let path = targetThread.map { "api/threads/\(Api.escape($0))?before=\(beforeId)&limit=200" }
                    ?? "api/history?before=\(beforeId)&limit=200"
                let r = try await api.get(path)
                guard activeThreadId == targetThread else { return }
                let evs = (r["events"] as? [[String: Any]]) ?? []
                if evs.isEmpty {
                    hasOlder = false
                } else {
                    rawEvents.insert(contentsOf: evs, at: 0)
                    for ev in evs {
                        let id = jsonInt64(ev, "id")
                        if id > 0 { seenEventIds.insert(id) }
                    }
                    hasLoadedOlderPages = true
                    firstEventId = jsonInt64(rawEvents[0], "id")
                    hasOlder = firstEventId > 1
                    rebuildLogs()
                }
            } catch {
                // Keep hasOlder intact on transient network failure so the user can retry.
            }
        }
    }

    private func rebuildLogs() {
        asks = AsksTracker()
        chatLog = ChatLog(lane: "c", asks: asks, compactTurns: true)
        trajLog = ChatLog(lane: "t", asks: asks)
        for ev in rawEvents {
            routeEvent(ev)
        }
        chatLog.compactLegacy(includeLast: !dispatcherBusy)
        // History replay and scrollback must never trigger live off-screen pings.
        _ = chatLog.drainUpdates()
        publishLogs()
    }

    /// Routes events to their lane: `"t"` and swarm events go to Trajectory; chat events stay in Chat.
    private func routeEvent(_ ev: [String: Any]) {
        if jsonStr(ev, "lane") == "t" || jsonStr(ev, "type") == "swarm" {
            trajLog.add(ev)
        } else {
            chatLog.add(ev)
        }
    }

    private func publishLogs() {
        var changed = false
        let chatId = ObjectIdentifier(chatLog)
        if publishedChatLogId != chatId || publishedChatRevision != chatLog.revision {
            publishedChatLogId = chatId
            publishedChatRevision = chatLog.revision
            chatItemsVersion &+= 1
            changed = true
        }
        let trajId = ObjectIdentifier(trajLog)
        if publishedTrajLogId != trajId || publishedTrajRevision != trajLog.revision {
            publishedTrajLogId = trajId
            publishedTrajRevision = trajLog.revision
            trajectoryItemsVersion &+= 1
            changed = true
        }
        let nextWaiting = chatLog.waitingApprovals
        if waitingApprovals != nextWaiting {
            waitingApprovals = nextWaiting
            changed = true
        }
        if changed {
            syncLiveActivity()
        }
    }

    private func publishDetailLog() {
        let detailIdObj = ObjectIdentifier(detailLog)
        if publishedDetailLogId != detailIdObj || publishedDetailRevision != detailLog.revision {
            publishedDetailLogId = detailIdObj
            publishedDetailRevision = detailLog.revision
            detailItemsVersion &+= 1
        }
    }

    /// Defers log publishes, off-screen ping drains, and ActivityKit syncs until an event chunk finishes.
    private func performEventBatch(_ body: () -> Void) {
        let outerEvents = !batchingEvents
        let outerLA = !batchingLiveActivitySync
        batchingEvents = true
        batchingLiveActivitySync = true
        body()
        if outerEvents {
            batchingEvents = false
            trimActiveHistoryIfNeeded()
            publishLogs()
            let updates = chatLog.drainUpdates()
            if !replayingReset && !updates.isEmpty {
                liveRowUpdateBatch = LiveRowUpdateBatch(seq: liveRowUpdateBatch.seq + 1, updates: updates)
            }
        }
        if outerLA {
            batchingLiveActivitySync = false
            if liveActivitySyncDirty {
                liveActivitySyncDirty = false
                syncLiveActivity()
            }
        }
    }

    /// Caps active `rawEvents` and `ChatLog` items while preserving user-loaded older pages up to a hard ceiling.
    private func trimActiveHistoryIfNeeded(forceLiveCap: Bool = false) {
        let limit = (!forceLiveCap && hasLoadedOlderPages) ? Self.olderHistoryRawEventLimit : Self.liveRawEventLimit
        if rawEvents.count > limit {
            let dropCount = rawEvents.count - limit
            for i in 0..<dropCount {
                let droppedId = jsonInt64(rawEvents[i], "id")
                if droppedId > 0 { seenEventIds.remove(droppedId) }
            }
            rawEvents.removeFirst(dropCount)
            firstEventId = rawEvents.first.map { jsonInt64($0, "id") } ?? 0
            hasOlder = firstEventId > 1
        }
        chatLog.trimHead(keepingLast: limit)
        trajLog.trimHead(keepingLast: limit)
    }

    private func trimCacheIfNeeded(_ cache: ConversationCache, forceLiveCap: Bool = false) {
        let limit = (!forceLiveCap && cache.hasLoadedOlderPages) ? Self.olderHistoryRawEventLimit : Self.liveRawEventLimit
        if cache.rawEvents.count > limit {
            let dropCount = cache.rawEvents.count - limit
            for i in 0..<dropCount {
                let droppedId = jsonInt64(cache.rawEvents[i], "id")
                if droppedId > 0 { cache.seenEventIds.remove(droppedId) }
            }
            cache.rawEvents.removeFirst(dropCount)
            cache.firstEventId = cache.rawEvents.first.map { jsonInt64($0, "id") } ?? 0
            cache.hasOlder = cache.firstEventId > 1
        }
        cache.chatLog.trimHead(keepingLast: limit)
        cache.trajLog.trimHead(keepingLast: limit)
        cache.waitingApprovals = cache.chatLog.waitingApprovals
    }

    private func trimDetailHistoryIfNeeded() {
        let limit = Self.detailRawEventLimit
        if detailRawEvents.count > limit {
            let dropCount = detailRawEvents.count - limit
            detailRawEvents.removeFirst(dropCount)
            detailIndexById.removeAll(keepingCapacity: true)
            for (idx, e) in detailRawEvents.enumerated() {
                let eid = jsonInt64(e, "id")
                if eid > 0 { detailIndexById[eid] = idx }
            }
        }
        detailLog.trimHead(keepingLast: limit)
    }

    private func evictThreadCaches(keepingAtMost cap: Int) {
        while threadCacheOrder.count > cap {
            let oldest = threadCacheOrder.removeFirst()
            threadCaches.removeValue(forKey: oldest)
        }
    }

    private func handleStreamReset() {
        replayingReset = true
        if activeThreadId == nil {
            rawEvents = []
            seenEventIds = []
            lastEventId = 0
            firstEventId = 0
            hasOlder = false
            hasLoadedOlderPages = false
            asks = AsksTracker()
            chatLog = ChatLog(lane: "c", asks: asks, compactTurns: true)
            trajLog = ChatLog(lane: "t", asks: asks)
            pendingDeltas.removeAll()
            liveStreams = []
            waitingApprovals = 0
            historyGeneration += 1
            if !batchingEvents {
                publishLogs()
            }
        } else {
            mainCache = ConversationCache()
            syncLiveActivity()
        }
    }

    private func flushPendingDeltas() {
        deltaFlushTask?.cancel()
        deltaFlushTask = nil
        guard !pendingDeltas.isEmpty else { return }
        let batch = pendingDeltas
        pendingDeltas.removeAll()
        var next = liveStreams
        for (streamKey, entry) in batch {
            if let idx = next.firstIndex(where: { $0.id == streamKey }) {
                next[idx].text += entry.text
            } else {
                next.append(LiveStream(id: streamKey, text: entry.text, lane: entry.lane, re: entry.re))
            }
        }
        liveStreams = next
    }

    private func applyServerBuild(_ obj: [String: Any]) {
        guard obj["build_commit"] != nil || obj["client_protocol"] != nil else { return }
        let parsed = ServerBuildInfo(json: obj)
        let merged = ServerBuildInfo(
            buildCommit: parsed.buildCommit ?? serverBuild.buildCommit,
            clientProtocol: parsed.clientProtocol ?? serverBuild.clientProtocol
        )
        if merged != serverBuild {
            serverBuild = merged
        }
    }

    private func applyState(_ st: [String: Any]) {
        applyServerBuild(st)
        let wasBusy = dispatcherBusy
        let nextConnected = (st["connected"] as? Bool) ?? false
        let nextBusy = (st["busy"] as? Bool) ?? false
        let nextQueued = max(0, Int(jsonInt64(st, "queued")))
        let nextStarted = jsonDouble(st, "turn_started")
        let nextSteps = max(0, Int(jsonInt64(st, "turn_steps")))
        let nextDoing = jsonStr(st, "turn_doing")
        let nextHarness = jsonStr(st, "harness")
        if dispatcherConnected != nextConnected { dispatcherConnected = nextConnected }
        if dispatcherBusy != nextBusy { dispatcherBusy = nextBusy }
        if queuedCount != nextQueued { queuedCount = nextQueued }
        if turnStarted != nextStarted { turnStarted = nextStarted }
        if turnSteps != nextSteps { turnSteps = nextSteps }
        if turnDoing != nextDoing { turnDoing = nextDoing }
        if harness != nextHarness { harness = nextHarness }
        if !dispatcherBusy {
            pendingDeltas.removeValue(forKey: "main")
            if liveStreams.contains(where: { $0.id == "main" }) {
                liveStreams.removeAll { $0.id == "main" }
            }
            if wasBusy {
                chatLog.compactLegacy(includeLast: true)
                if !batchingEvents {
                    publishLogs()
                    let updates = chatLog.drainUpdates()
                    if historyGeneration > 0 && !replayingReset && !updates.isEmpty {
                        liveRowUpdateBatch = LiveRowUpdateBatch(seq: liveRowUpdateBatch.seq + 1, updates: updates)
                    }
                }
            }
        }
        syncLiveActivity()
    }

    private func applyThreads(_ obj: [String: Any]) {
        let list = (obj["list"] as? [[String: Any]]) ?? (obj["threads"] as? [[String: Any]]) ?? []
        let next = list.compactMap(ThreadInfo.init)
        if threads != next { threads = next }
        if let def = obj["defaults"] as? [String: Any] {
            threadsDefaults = def
        }
        if let cwds = obj["recent_cwds"] as? [String] {
            recentCwds = cwds
        }
        if let projs = obj["projects"] as? [[String: Any]] {
            projectSuggestions = projs.compactMap { p in
                let name = jsonStr(p, "name").trimmingCharacters(in: .whitespacesAndNewlines)
                guard !name.isEmpty else { return nil }
                return ProjectSuggestion(
                    name: name,
                    cwd: jsonStr(p, "cwd"),
                    hasThread: (p["has_thread"] as? Bool) ?? false
                )
            }
        }
        if let h = obj["harnesses"] as? [String: Any] {
            harnessesJSON = h
        }
        if let n = (obj["archived"] as? NSNumber)?.intValue {
            let clamped = max(0, n)
            if threadsArchived != clamped { threadsArchived = clamped }
        }
        syncLiveActivity()
    }

    private func insertRawEvent(_ ev: [String: Any], id: Int64) {
        if id <= 0 || (rawEvents.last.map { jsonInt64($0, "id") } ?? 0) < id {
            rawEvents.append(ev)
            return
        }
        var idx = rawEvents.count
        while idx > 0 && jsonInt64(rawEvents[idx - 1], "id") > id {
            idx -= 1
        }
        rawEvents.insert(ev, at: idx)
    }

    private func applyStoredEventToCache(_ ev: [String: Any], cache: ConversationCache, advanceCursor: Bool) {
        let type = jsonStr(ev, "type")
        let id = jsonInt64(ev, "id")
        if advanceCursor {
            if id <= cache.lastEventId { return }
            cache.lastEventId = id
        }
        if id > 0 && cache.seenEventIds.contains(id) {
            if type == "user" {
                let cid = jsonStr(ev, "cid")
                if !cid.isEmpty { cache.pendingMessages.removeAll { $0.id == cid } }
            }
            return
        }
        if id > 0 { cache.seenEventIds.insert(id) }
        if cache.firstEventId == 0 || (id > 0 && id < cache.firstEventId) {
            cache.firstEventId = id
            cache.hasOlder = id > 1
        }
        if type == "assistant" {
            let isCommand = (ev["command"] as? String).map { !$0.isEmpty } ?? false
            if !isCommand {
                cache.pendingDeltas.removeValue(forKey: "main")
                cache.liveStreams.removeAll { $0.id == "main" }
            }
        }
        if type == "user" {
            let cid = jsonStr(ev, "cid")
            if !cid.isEmpty { cache.pendingMessages.removeAll { $0.id == cid } }
        }
        if id <= 0 || (cache.rawEvents.last.map { jsonInt64($0, "id") } ?? 0) < id {
            cache.rawEvents.append(ev)
        } else {
            var idx = cache.rawEvents.count
            while idx > 0 && jsonInt64(cache.rawEvents[idx - 1], "id") > id { idx -= 1 }
            cache.rawEvents.insert(ev, at: idx)
        }
        if jsonStr(ev, "lane") == "t" || type == "swarm" {
            cache.trajLog.add(ev)
        } else {
            cache.chatLog.add(ev)
        }
        _ = cache.chatLog.drainUpdates()
        trimCacheIfNeeded(cache)
        if cache === mainCache {
            syncLiveActivity()
        }
    }

    private func applyStateToCache(_ st: [String: Any], cache: ConversationCache) {
        let wasBusy = cache.dispatcherBusy
        cache.dispatcherConnected = (st["connected"] as? Bool) ?? false
        cache.dispatcherBusy = (st["busy"] as? Bool) ?? false
        cache.queuedCount = max(0, Int(jsonInt64(st, "queued")))
        cache.turnStarted = jsonDouble(st, "turn_started")
        cache.turnSteps = max(0, Int(jsonInt64(st, "turn_steps")))
        cache.turnDoing = jsonStr(st, "turn_doing")
        cache.harness = jsonStr(st, "harness")
        if !cache.dispatcherBusy {
            cache.pendingDeltas.removeValue(forKey: "main")
            cache.liveStreams.removeAll { $0.id == "main" }
            if wasBusy {
                cache.chatLog.compactLegacy(includeLast: true)
                _ = cache.chatLog.drainUpdates()
                cache.waitingApprovals = cache.chatLog.waitingApprovals
            }
        }
        if cache === mainCache {
            syncLiveActivity()
        }
    }

    private func applyDeltaToCache(_ ev: [String: Any], cache: ConversationCache) {
        let rawStream = jsonStr(ev, "stream")
        let streamKey = rawStream.isEmpty ? "main" : rawStream
        guard streamKey == "main" else { return }
        let deltaLane = jsonStr(ev, "lane") == "t" ? "t" : "c"
        let chunk = jsonStr(ev, "text")
        guard !chunk.isEmpty else { return }
        if let idx = cache.liveStreams.firstIndex(where: { $0.id == streamKey }) {
            cache.liveStreams[idx].text += chunk
        } else {
            cache.liveStreams.append(LiveStream(id: streamKey, text: chunk, lane: deltaLane, re: jsonInt64(ev, "re")))
        }
    }

    private func enqueueActiveDelta(_ ev: [String: Any]) {
        let rawStream = jsonStr(ev, "stream")
        let streamKey = rawStream.isEmpty ? "main" : rawStream
        guard streamKey == "main" else { return }
        let deltaLane = jsonStr(ev, "lane") == "t" ? "t" : "c"
        let chunk = jsonStr(ev, "text")
        guard !chunk.isEmpty else { return }
        if var existing = pendingDeltas[streamKey] {
            existing.text += chunk
            pendingDeltas[streamKey] = existing
        } else {
            pendingDeltas[streamKey] = (text: chunk, lane: deltaLane, re: jsonInt64(ev, "re"))
        }
        if deltaFlushTask == nil {
            deltaFlushTask = Task { [weak self] in
                try? await Task.sleep(nanoseconds: 66_000_000)
                guard let self, !Task.isCancelled else { return }
                self.flushPendingDeltas()
            }
        }
    }

    // Applies the user event returned by POST /api/send or /api/threads/{id}/send right away.
    private func applyImmediateSendEvent(_ ev: [String: Any], threadId: String?) {
        if activeThreadId != threadId {
            if let tid = threadId {
                if let cache = threadCaches[tid] {
                    applyStoredEventToCache(ev, cache: cache, advanceCursor: false)
                }
            } else {
                applyStoredEventToCache(ev, cache: mainCache, advanceCursor: false)
            }
            return
        }
        let cid = jsonStr(ev, "cid")
        if !cid.isEmpty && pendingMessages.contains(where: { $0.id == cid }) {
            pendingMessages.removeAll { $0.id == cid }
        }
        let id = jsonInt64(ev, "id")
        guard id > 0, !seenEventIds.contains(id) else { return }
        seenEventIds.insert(id)
        if firstEventId == 0 || id < firstEventId {
            firstEventId = id
            hasOlder = id > 1
        }
        insertRawEvent(ev, id: id)
        routeEvent(ev)
        trimActiveHistoryIfNeeded()
        publishLogs()
        let updates = chatLog.drainUpdates()
        if !updates.isEmpty {
            liveRowUpdateBatch = LiveRowUpdateBatch(seq: liveRowUpdateBatch.seq + 1, updates: updates)
        }
    }

    private func applyActiveStoredEvent(_ ev: [String: Any], countUnread: Bool) {
        let type = jsonStr(ev, "type")
        let id = jsonInt64(ev, "id")
        if id <= lastEventId { return }
        lastEventId = id
        if id > 0 && seenEventIds.contains(id) {
            if type == "user" {
                let cid = jsonStr(ev, "cid")
                if !cid.isEmpty && pendingMessages.contains(where: { $0.id == cid }) {
                    pendingMessages.removeAll { $0.id == cid }
                }
            }
            return
        }
        if id > 0 { seenEventIds.insert(id) }
        if firstEventId == 0 || (id > 0 && id < firstEventId) {
            firstEventId = id
            hasOlder = id > 1
        }
        if type == "assistant" {
            let isCommand = (ev["command"] as? String).map { !$0.isEmpty } ?? false
            if !isCommand {
                clearSendGrace()
                pendingDeltas.removeValue(forKey: "main")
                if liveStreams.contains(where: { $0.id == "main" }) {
                    liveStreams.removeAll { $0.id == "main" }
                }
            }
        }
        if type == "user" {
            let cid = jsonStr(ev, "cid")
            if !cid.isEmpty && pendingMessages.contains(where: { $0.id == cid }) {
                pendingMessages.removeAll { $0.id == cid }
            }
        }
        if type == "approval_done" {
            let aid = jsonStr(ev, "aid")
            if decidingAids.contains(aid) { decidingAids.remove(aid) }
            if !aid.isEmpty {
                UNUserNotificationCenter.current().removeDeliveredNotifications(withIdentifiers: [aid])
            }
        }
        if countUnread && !replayingReset && (type == "assistant" || type == "approval") && jsonStr(ev, "lane") != "t" {
            let mainVisible = destination == .chat && activeThreadId == nil && chatLane == "c" && navPath.isEmpty
            if !mainVisible { unreadChat += 1 }
        }
        insertRawEvent(ev, id: id)
        routeEvent(ev)
        if !batchingEvents {
            trimActiveHistoryIfNeeded()
            publishLogs()
            let updates = chatLog.drainUpdates()
            if !replayingReset && !updates.isEmpty {
                liveRowUpdateBatch = LiveRowUpdateBatch(seq: liveRowUpdateBatch.seq + 1, updates: updates)
            }
        }
    }

    private func handleEvent(_ ev: [String: Any]) {
        let type = jsonStr(ev, "type")
        if ev["id"] != nil {
            if activeThreadId == nil {
                applyActiveStoredEvent(ev, countUnread: true)
            } else {
                if type == "approval_done" {
                    let aid = jsonStr(ev, "aid")
                    if decidingAids.contains(aid) { decidingAids.remove(aid) }
                    if !aid.isEmpty {
                        UNUserNotificationCenter.current().removeDeliveredNotifications(withIdentifiers: [aid])
                    }
                }
                if !replayingReset && (type == "assistant" || type == "approval") && jsonStr(ev, "lane") != "t" {
                    unreadChat += 1
                }
                applyStoredEventToCache(ev, cache: mainCache, advanceCursor: true)
            }
            return
        }
        switch type {
        case "reset":
            handleStreamReset()
        case "state":
            if replayingReset {
                replayingReset = false
                let nextBusy = (ev["busy"] as? Bool) ?? false
                if activeThreadId == nil {
                    chatLog.compactLegacy(includeLast: !nextBusy)
                    _ = chatLog.drainUpdates()
                    historyGeneration += 1
                } else {
                    mainCache.chatLog.compactLegacy(includeLast: !nextBusy)
                    _ = mainCache.chatLog.drainUpdates()
                }
            }
            if activeThreadId == nil {
                applyState(ev)
            } else {
                applyServerBuild(ev)
                applyStateToCache(ev, cache: mainCache)
            }
        case "t_state":
            let tid = jsonStr(ev, "thread")
            guard !tid.isEmpty else { return }
            let st = (ev["state"] as? [String: Any]) ?? ev
            if activeThreadId == tid {
                applyState(st)
            } else if let cache = threadCaches[tid] {
                applyStateToCache(st, cache: cache)
            }
        case "delta":
            if activeThreadId == nil {
                enqueueActiveDelta(ev)
            } else {
                applyDeltaToCache(ev, cache: mainCache)
            }
        case "workers":
            if let list = ev["list"] as? [[String: Any]] {
                let next = list.compactMap(WorkerInfo.init)
                if workers != next {
                    workers = next
                    syncLiveActivity()
                }
            }
        case "sessions":
            if let list = (ev["list"] as? [[String: Any]]) ?? (ev["sessions"] as? [[String: Any]]) {
                let next = list.compactMap(SessionInfo.init)
                if sessions != next {
                    sessions = next
                    syncLiveActivity()
                }
            }
        case "w":
            let wid = jsonStr(ev, "worker")
            if !wid.isEmpty, let inner = ev["ev"] as? [String: Any] {
                if activeThreadId == wid {
                    if inner["id"] != nil {
                        applyActiveStoredEvent(inner, countUnread: false)
                        if lastEventId > 0 { scheduleMarkThreadSeen(id: wid, last: lastEventId) }
                    }
                    return
                }
                if let cache = threadCaches[wid] {
                    if inner["id"] != nil {
                        if jsonStr(inner, "type") == "approval_done" {
                            let aid = jsonStr(inner, "aid")
                            if decidingAids.contains(aid) { decidingAids.remove(aid) }
                            if !aid.isEmpty {
                                UNUserNotificationCenter.current().removeDeliveredNotifications(withIdentifiers: [aid])
                            }
                        }
                        applyStoredEventToCache(inner, cache: cache, advanceCursor: true)
                    }
                    return
                }
            }
            handleWorkerEvent(ev)
        case "w_delta":
            let wid = jsonStr(ev, "worker")
            if activeThreadId == wid {
                enqueueActiveDelta(ev)
            } else if let cache = threadCaches[wid] {
                applyDeltaToCache(ev, cache: cache)
            }
        case "s":
            if detailKind == "session", let pidStr = detailId, jsonStr(ev, "pid") == pidStr || "\(jsonInt64(ev, "pid"))" == pidStr {
                scheduleSessionRefresh()
            }
        case "threads":
            applyThreads(ev)
        case "tasks":
            let next = TaskBoard(json: ev)
            if taskBoard != next {
                taskBoard = next
                syncLiveActivity()
            }
        case "usage":
            usageJSON = ev
        case "swarms":
            if let list = ev["list"] as? [[String: Any]] {
                let next = list.compactMap(SwarmInfo.init)
                if swarms != next { swarms = next }
            }
        default:
            break
        }
    }

    private func scheduleSessionRefresh() {
        guard sessionRefreshTask == nil else { return }
        sessionRefreshTask = Task { [weak self] in
            try? await Task.sleep(nanoseconds: 500_000_000)
            guard let self, !Task.isCancelled else { return }
            self.sessionRefreshTask = nil
            await self.refreshDetail(reset: false)
        }
    }

    nonisolated static func thumbnailCacheKey(_ data: Data) -> String {
        let head = data.prefix(16).base64EncodedString()
        return "\(data.count):\(head)"
    }

    /// Downsamples with ImageIO so full-resolution photos are never decoded into memory.
    nonisolated static func makeThumbnail(_ data: Data) -> UIImage? {
        guard let source = CGImageSourceCreateWithData(data as CFData, nil) else { return nil }
        let options: [CFString: Any] = [
            kCGImageSourceCreateThumbnailFromImageAlways: true,
            kCGImageSourceCreateThumbnailWithTransform: true,
            kCGImageSourceThumbnailMaxPixelSize: 160,
            kCGImageSourceShouldCacheImmediately: true,
        ]
        guard let cg = CGImageSourceCreateThumbnailAtIndex(source, 0, options as CFDictionary) else {
            return nil
        }
        return UIImage(cgImage: cg)
    }

    func cacheThumbnail(_ thumb: UIImage, for data: Data) {
        thumbCache.setObject(thumb, forKey: Self.thumbnailCacheKey(data) as NSString)
    }

    /// Returns a cached downsampled thumbnail for local photo attachment Data so SwiftUI body never decodes multi-MB JPEGs repeatedly.
    func thumbnailImage(for data: Data) -> UIImage? {
        let key = Self.thumbnailCacheKey(data) as NSString
        if let cached = thumbCache.object(forKey: key) {
            return cached
        }
        guard let thumb = Self.makeThumbnail(data) else { return nil }
        thumbCache.setObject(thumb, forKey: key)
        return thumb
    }

    // MARK: - Image Cache & File Downloads

    /// Decodes a display-sized bitmap via ImageIO so multi-megapixel photos never decode full raw RGBA.
    private nonisolated static func decodeDisplayImage(fromSource source: CGImageSource, maxPixelSize: Int) -> UIImage? {
        let options: [CFString: Any] = [
            kCGImageSourceCreateThumbnailFromImageAlways: true,
            kCGImageSourceCreateThumbnailWithTransform: true,
            kCGImageSourceThumbnailMaxPixelSize: max(64, maxPixelSize),
            kCGImageSourceShouldCacheImmediately: true,
        ]
        guard let cg = CGImageSourceCreateThumbnailAtIndex(source, 0, options as CFDictionary) else {
            return nil
        }
        return UIImage(cgImage: cg)
    }

    private nonisolated static func decodeDisplayImage(fromURL url: URL, maxPixelSize: Int) -> UIImage? {
        autoreleasepool {
            if let source = CGImageSourceCreateWithURL(url as CFURL, [kCGImageSourceShouldCache: false] as CFDictionary),
               let img = decodeDisplayImage(fromSource: source, maxPixelSize: maxPixelSize) {
                return img
            }
            return UIImage(contentsOfFile: url.path)?.preparingForDisplay()
        }
    }

    private nonisolated static func decodeDisplayImage(fromData data: Data, maxPixelSize: Int) -> UIImage? {
        autoreleasepool {
            if let source = CGImageSourceCreateWithData(data as CFData, [kCGImageSourceShouldCache: false] as CFDictionary),
               let img = decodeDisplayImage(fromSource: source, maxPixelSize: maxPixelSize) {
                return img
            }
            return UIImage(data: data)?.preparingForDisplay()
        }
    }

    private nonisolated static func decodedByteCost(_ image: UIImage) -> Int {
        if let cg = image.cgImage {
            return max(1, cg.bytesPerRow * cg.height)
        }
        return max(1, Int(image.size.width * image.size.height * image.scale * image.scale * 4))
    }

    func imageCacheKey(file: String, thumb: Bool, maxPixelSize: Int? = nil) -> String {
        let path = thumb ? "api/files/\(Api.escape(file))?w=thumb" : "api/files/\(Api.escape(file))"
        if let maxPixelSize {
            return "\(path)#\(max(64, maxPixelSize))"
        }
        return path
    }

    func cachedImage(for key: String) -> UIImage? {
        imageCache.object(forKey: key as NSString)
    }

    func loadImage(file: String, thumb: Bool, maxPixelSize: Int? = nil) async -> UIImage? {
        let path = thumb ? "api/files/\(Api.escape(file))?w=thumb" : "api/files/\(Api.escape(file))"
        let key = imageCacheKey(file: file, thumb: thumb, maxPixelSize: maxPixelSize)
        if let hit = imageCache.object(forKey: key as NSString) {
            return hit
        }
        if let existing = inFlightImages[key] {
            return await existing.task.value
        }
        let targetMaxPx = max(64, maxPixelSize ?? (thumb ? 1080 : 2048))
        let currentServer = server
        let currentApi = api
        let diskCache = mediaDiskCache
        let epoch = diskCacheEpoch
        let reqId = UUID()
        let task = Task<UIImage?, Never> { [weak self] in
            defer {
                if let self, self.inFlightImages[key]?.id == reqId {
                    self.inFlightImages.removeValue(forKey: key)
                }
            }
            if let diskURL = await diskCache.existingURL(server: currentServer, path: path, epoch: epoch) {
                let decoded = await Task.detached(priority: .utility) {
                    Model.decodeDisplayImage(fromURL: diskURL, maxPixelSize: targetMaxPx)
                }.value
                if let img = decoded {
                    if let self, self.diskCacheEpoch == epoch {
                        self.imageCache.setObject(img, forKey: key as NSString, cost: Model.decodedByteCost(img))
                    }
                    return img
                }
            }
            guard let (data, http) = try? await currentApi.bytes(path),
                  (200..<300).contains(http.statusCode),
                  !data.isEmpty else {
                return nil
            }
            let storedURL = await diskCache.store(
                data, server: currentServer, path: path, epoch: epoch
            )
            let decoded = await Task.detached(priority: .utility) {
                if let storedURL {
                    return Model.decodeDisplayImage(fromURL: storedURL, maxPixelSize: targetMaxPx)
                }
                return Model.decodeDisplayImage(fromData: data, maxPixelSize: targetMaxPx)
            }.value
            guard let img = decoded else { return nil }
            let cost = max(Model.decodedByteCost(img), data.count)
            if let self, self.diskCacheEpoch == epoch {
                self.imageCache.setObject(img, forKey: key as NSString, cost: cost)
            }
            return img
        }
        inFlightImages[key] = (reqId, task)
        return await task.value
    }

    /// Hydrates recent Main events from the encrypted disk snapshot so cold launch renders before network finishes.
    private func hydrateCachedMainHistoryIfNeeded() async {
        guard activeThreadId == nil, rawEvents.isEmpty, lastEventId == 0, !server.isEmpty else { return }
        let expectedServer = server
        let epoch = diskCacheEpoch
        guard let rawData = await chatDiskCache.loadRawData(epoch: epoch) else { return }
        guard activeThreadId == nil, rawEvents.isEmpty, lastEventId == 0,
              server == expectedServer, diskCacheEpoch == epoch else { return }
        guard let obj = try? JSONSerialization.jsonObject(with: rawData) as? [String: Any],
              jsonStr(obj, "server") == expectedServer,
              let evs = obj["events"] as? [[String: Any]], !evs.isEmpty else {
            return
        }
        let cachedLast = jsonInt64(obj, "last")
        guard cachedLast > 0 else { return }
        rawEvents = evs
        seenEventIds = Set(evs.compactMap {
            let id = jsonInt64($0, "id")
            return id > 0 ? id : nil
        })
        lastEventId = cachedLast
        firstEventId = evs.first.map { jsonInt64($0, "id") } ?? 0
        hasOlder = firstEventId > 1
        rebuildLogs()
        historyGeneration += 1
        if slashCommands.isEmpty { refreshCommands() }
    }

    /// Persists up to 200 recent Main events to the encrypted disk cache off the main actor.
    private func persistMainHistorySnapshot() {
        guard phase == .open, !server.isEmpty else { return }
        let events = activeThreadId == nil ? rawEvents : mainCache.rawEvents
        let last = activeThreadId == nil ? lastEventId : mainCache.lastEventId
        guard last > 0, !events.isEmpty else { return }
        let tail = Array(events.suffix(200))
        let payload: [String: Any] = [
            "server": server,
            "last": last,
            "events": tail,
        ]
        guard JSONSerialization.isValidJSONObject(payload),
              let data = try? JSONSerialization.data(withJSONObject: payload) else {
            return
        }
        let cache = chatDiskCache
        let epoch = diskCacheEpoch
        Task {
            await cache.save(data: data, epoch: epoch)
        }
    }

    func downloadUpload(_ file: FileRef) async throws -> URL {
        let (data, _) = try await api.bytes("api/uploads/\(Api.escape(file.id))")
        let safeName = file.name.isEmpty ? file.id : URL(fileURLWithPath: file.name).lastPathComponent
        let url = URL.temporaryDirectory.appendingPathComponent(safeName)
        try await Task.detached(priority: .utility) {
            try data.write(to: url, options: .atomic)
        }.value
        return url
    }

    func cachedAudioURL(_ file: FileRef) async throws -> URL {
        let dir = AudioClipPlayer.cacheDirectory
        let ext = file.audioExtension ?? "audio"
        let safeId = file.id.filter { $0.isLetter || $0.isNumber || $0 == "-" || $0 == "_" }
        let dest = dir.appendingPathComponent("\(safeId.isEmpty ? "clip" : safeId).\(ext)")
        let hit = await Task.detached(priority: .utility) { () -> Bool in
            if let attrs = try? FileManager.default.attributesOfItem(atPath: dest.path),
               let bytes = attrs[.size] as? NSNumber, bytes.int64Value > 0 {
                try? FileManager.default.setAttributes([.modificationDate: Date()], ofItemAtPath: dest.path)
                return true
            }
            return false
        }.value
        if hit { return dest }
        let (data, http) = try await api.bytes("api/uploads/\(Api.escape(file.id))")
        guard (200..<300).contains(http.statusCode) else {
            throw http.statusCode == 401 ? ApiError.unauthorized : ApiError.status(http.statusCode, "HTTP \(http.statusCode)")
        }
        try await Task.detached(priority: .utility) {
            try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
            try data.write(to: dest, options: .atomic)
            AudioClipPlayer.pruneCache(keeping: dest)
        }.value
        return dest
    }

    // MARK: - Navigation & Jumping

    func navigate(to dest: Destination) {
        navPath = []
        if dest == .tasks {
            tasksShowAllProjects = true
        }
        destination = dest
    }

    func showLane(_ lane: String, goto key: String? = nil) {
        if lane == "k" {
            navigate(to: .tasks)
            return
        }
        navPath = []
        destination = .chat
        chatLane = lane == "t" ? "t" : "c"
        if let key {
            jumpToItem(key)
        }
    }

    func jumpToItem(_ key: String) {
        gotoItemKey = key
        flashingItemKey = key
        Task { [weak self] in
            try? await Task.sleep(nanoseconds: 1_400_000_000)
            if self?.flashingItemKey == key {
                self?.flashingItemKey = nil
            }
        }
    }

    private func parkActiveConversation() {
        flushDraftSave()
        flushPendingDeltas()
        let snap = ConversationCache()
        snap.rawEvents = rawEvents
        snap.seenEventIds = seenEventIds
        snap.lastEventId = lastEventId
        snap.firstEventId = firstEventId
        snap.hasOlder = hasOlder
        snap.hasLoadedOlderPages = hasLoadedOlderPages
        snap.asks = asks
        snap.chatLog = chatLog
        snap.trajLog = trajLog
        snap.waitingApprovals = waitingApprovals
        snap.pendingMessages = pendingMessages
        snap.liveStreams = liveStreams
        snap.pendingDeltas = pendingDeltas
        snap.replyTo = replyTo
        snap.dispatcherConnected = dispatcherConnected
        snap.dispatcherBusy = dispatcherBusy
        snap.queuedCount = queuedCount
        snap.turnStarted = turnStarted
        snap.turnSteps = turnSteps
        snap.turnDoing = turnDoing
        snap.harness = harness
        if let prev = activeThreadId {
            snap.hasLoadedOlderPages = false
            trimCacheIfNeeded(snap, forceLiveCap: true)
            threadCaches[prev] = snap
            threadCacheOrder.removeAll { $0 == prev }
            threadCacheOrder.append(prev)
            evictThreadCaches(keepingAtMost: Self.maxCachedThreads)
        } else {
            mainCache = snap
        }
    }

    /// Switches the Chat/Trajectory shell between Main (`nil`) and a project thread, resetting to Chat unless a lane is passed.
    func selectThread(_ targetId: String?, lane: String? = nil, goto key: String? = nil) {
        navPath = []
        destination = .chat
        chatLane = lane == "t" ? "t" : "c"
        if activeThreadId != targetId {
            parkActiveConversation()
            let next: ConversationCache
            if let tid = targetId {
                threadCacheOrder.removeAll { $0 == tid }
                if let cached = threadCaches.removeValue(forKey: tid) {
                    next = cached
                } else if let th = thread(id: tid) {
                    next = ConversationCache(seeding: th)
                } else {
                    next = ConversationCache()
                }
            } else {
                next = mainCache
            }
            rawEvents = next.rawEvents
            seenEventIds = next.seenEventIds
            lastEventId = next.lastEventId
            firstEventId = next.firstEventId
            hasOlder = next.hasOlder
            hasLoadedOlderPages = next.hasLoadedOlderPages
            asks = next.asks
            chatLog = next.chatLog
            trajLog = next.trajLog
            publishedChatLogId = ObjectIdentifier(chatLog)
            publishedChatRevision = chatLog.revision
            publishedTrajLogId = ObjectIdentifier(trajLog)
            publishedTrajRevision = trajLog.revision
            chatItemsVersion &+= 1
            trajectoryItemsVersion &+= 1
            waitingApprovals = next.waitingApprovals
            pendingMessages = next.pendingMessages
            liveStreams = next.liveStreams
            pendingDeltas = next.pendingDeltas
            replyTo = next.replyTo
            dispatcherConnected = next.dispatcherConnected
            dispatcherBusy = next.dispatcherBusy
            queuedCount = next.queuedCount
            turnStarted = next.turnStarted
            turnSteps = next.turnSteps
            turnDoing = next.turnDoing
            harness = next.harness
            chatAttachedImages = []
            chatAttachedFiles = []
            loadingOlder = false
            gotoItemKey = nil
            flashingItemKey = nil
            tasksShowAllProjects = false
            activeThreadId = targetId
            chatDraft = UserDefaults.standard.string(forKey: draftKey(for: targetId)) ?? ""
            historyGeneration += 1
        }
        if targetId == nil && chatLane == "c" {
            unreadChat = 0
        }
        sendPresence(focused: true, immediate: true)
        if let key {
            jumpToItem(key)
        }
        if targetId != nil {
            Task { await refreshActiveThread(reset: false) }
        }
    }

    func refreshActiveThread(reset: Bool = false) async {
        guard let tid = activeThreadId else { return }
        threadSwitchGen += 1
        let gen = threadSwitchGen
        let cursor = reset ? 0 : lastEventId
        let path = cursor > 0
            ? "api/threads/\(Api.escape(tid))?after=\(cursor)"
            : "api/threads/\(Api.escape(tid))?limit=200"
        guard let r = try? await api.get(path), threadSwitchGen == gen, activeThreadId == tid else { return }
        let serverReset = (r["reset"] as? Bool) ?? false
        let evs = (r["events"] as? [[String: Any]]) ?? []
        if cursor == 0 || reset || serverReset {
            batchingLiveActivitySync = true
            if let row = r["thread"] as? [String: Any], let updated = ThreadInfo(json: row) {
                upsertThread(updated)
            }
            if let st = r["state"] as? [String: Any] {
                applyState(st)
            }
            rawEvents = evs
            seenEventIds = Set(evs.compactMap {
                let id = jsonInt64($0, "id")
                return id > 0 ? id : nil
            })
            let lastFromResp = jsonInt64(r, "last")
            let maxEv = evs.map { jsonInt64($0, "id") }.max() ?? 0
            lastEventId = max(lastFromResp, maxEv)
            firstEventId = evs.first.map { jsonInt64($0, "id") } ?? 0
            hasOlder = firstEventId > 1
            hasLoadedOlderPages = false
            let echoed = Set(evs.map { jsonStr($0, "cid") }.filter { !$0.isEmpty })
            pendingMessages.removeAll { echoed.contains($0.id) }
            rebuildLogs()
            historyGeneration += 1
            batchingLiveActivitySync = false
            liveActivitySyncDirty = false
            syncLiveActivity()
        } else {
            performEventBatch {
                if let row = r["thread"] as? [String: Any], let updated = ThreadInfo(json: row) {
                    upsertThread(updated)
                }
                if let st = r["state"] as? [String: Any] {
                    applyState(st)
                }
                for ev in evs {
                    applyActiveStoredEvent(ev, countUnread: false)
                }
            }
        }
        if lastEventId > 0 {
            scheduleMarkThreadSeen(id: tid, last: lastEventId)
        }
    }

    func openWorker(_ id: String) {
        let route = DetailRoute.worker(id)
        if navPath.last != route { navPath.append(route) }
    }

    func openSession(_ pid: Int64) {
        let route = DetailRoute.session(pid)
        if navPath.last != route { navPath.append(route) }
    }

    func openSwarm(_ id: String) {
        let route = DetailRoute.swarm(id)
        if navPath.last != route { navPath.append(route) }
    }

    // MARK: - Swarms

    /// A post to the swarm's board (swarms.rs post): wakes the @mentioned idle members.
    func swarmPost(_ id: String, text: String) async {
        do {
            _ = try await api.post("api/swarms/\(Api.escape(id))/post", ["text": text])
        } catch {
            showToast("Couldn't post to the swarm")
        }
    }

    /// Pauses a running swarm (swarms.rs pause): no new board posts; its members keep running.
    func swarmPause(_ id: String) async {
        do {
            _ = try await api.post("api/swarms/\(Api.escape(id))/pause")
        } catch {
            showToast("Couldn't pause the swarm")
        }
    }

    /// Resumes a paused swarm (swarms.rs resume): running again, so the board takes posts.
    func swarmResume(_ id: String) async {
        do {
            _ = try await api.post("api/swarms/\(Api.escape(id))/resume")
        } catch {
            showToast("Couldn't resume the swarm")
        }
    }

    /// Stops every running member and marks the swarm stopped (swarms.rs stop).
    func swarmStop(_ id: String) async {
        do {
            _ = try await api.post("api/swarms/\(Api.escape(id))/stop")
        } catch {
            showToast("Couldn't stop the swarm")
        }
    }

    /// Closes the swarm; with removeWorktrees, also drops the members' worktree folders (swarms.rs close).
    func swarmClose(_ id: String, removeWorktrees: Bool = false) async {
        do {
            _ = try await api.post("api/swarms/\(Api.escape(id))/close", ["remove_worktrees": removeWorktrees])
            if case .swarm(let openId) = navPath.last, openId == id {
                navPath.removeLast()
            }
        } catch {
            showToast("Couldn't close the swarm")
        }
    }

    func openHit(_ hit: SearchHit) {
        switch hit.place {
        case "thread":
            selectThread(hit.log, lane: hit.lane == "t" ? "t" : "c", goto: "e\(hit.eventId)")
        case "worker":
            openWorker(hit.log)
        default:
            selectThread(nil, lane: hit.lane == "t" ? "t" : "c", goto: "e\(hit.eventId)")
        }
    }

    func thread(id: String) -> ThreadInfo? {
        threads.first { $0.id == id } ?? allThreads?.first { $0.id == id }
    }

    func worker(id: String) -> WorkerInfo? {
        workers.first { $0.id == id } ?? allWorkers?.first { $0.id == id }
    }

    func session(pid: Int64) -> SessionInfo? {
        sessions.first { $0.pid == pid }
    }

    // MARK: - Live Side Thread, Worker & Session Detail

    func openDetail(kind: String, id: String) async {
        detailGen += 1
        let gen = detailGen
        sessionPollTask?.cancel()
        sessionPollTask = nil
        detailKind = kind
        detailId = id
        detailPending = []
        detailRawEvents = []
        detailIndexById = [:]
        detailLastEventId = 0
        detailGapAt = 0
        detailSessionNext = nil
        detailSessionId = nil
        detailReach = nil
        detailDiff = nil
        detailVia = nil
        detailLiveTool = nil
        detailLiveWhat = nil
        detailLiveLines = []
        detailMetrics = nil
        detailLog = ChatLog(lane: "c")
        publishDetailLog()
        detailLoading = true
        await refreshDetail(reset: true, expectedGen: gen)
        if kind == "session" && detailGen == gen {
            startSessionPolling(pid: id, gen: gen)
        }
    }

    func closeDetail(id: String) {
        guard detailId == id else { return }
        detailGen += 1
        sessionPollTask?.cancel()
        sessionPollTask = nil
        seenTasks[id]?.task.cancel()
        seenTasks[id] = nil
        detailKind = nil
        detailId = nil
        detailLog = ChatLog(lane: "c")
        publishDetailLog()
        detailLoadGeneration = 0
        detailPending = []
        detailRawEvents = []
        detailIndexById = [:]
        detailLastEventId = 0
        detailGapAt = 0
        detailSessionNext = nil
        detailSessionId = nil
        detailReach = nil
        detailDiff = nil
        detailVia = nil
        detailLiveTool = nil
        detailLiveWhat = nil
        detailLiveLines = []
        detailMetrics = nil
        detailLoading = false
        sessionRefreshTask?.cancel()
        sessionRefreshTask = nil
    }

    private func startSessionPolling(pid: String, gen: Int) {
        sessionPollTask?.cancel()
        sessionPollTask = Task { [weak self] in
            while !Task.isCancelled {
                // SSE "s" events poke refresh immediately; this timer is only a low-frequency safety net.
                let isWorking = self?.sessions.first(where: { String($0.pid) == pid })?.uiState == "work"
                let interval: UInt64 = isWorking ? 12_000_000_000 : 45_000_000_000
                do {
                    try await Task.sleep(nanoseconds: interval)
                } catch {
                    return
                }
                guard !Task.isCancelled, let self,
                      self.detailGen == gen, self.detailKind == "session", self.detailId == pid else { return }
                await self.refreshDetail(reset: false, expectedGen: gen)
            }
        }
    }

    func refreshDetail(after: Int64? = nil, reset: Bool = false, expectedGen: Int? = nil) async {
        guard let kind = detailKind, let id = detailId else { return }
        let gen = expectedGen ?? detailGen
        let base: String
        switch kind {
        case "thread": base = "api/threads/\(Api.escape(id))"
        case "session": base = "api/sessions/\(Api.escape(id))"
        default: base = "api/workers/\(Api.escape(id))"
        }
        let path: String
        if reset {
            path = base
        } else if kind == "session" {
            if let next = detailSessionNext {
                path = "\(base)?from=\(next)"
            } else {
                path = base
            }
        } else {
            let cursor = after ?? detailLastEventId
            path = cursor > 0 ? "\(base)?after=\(cursor)" : base
        }
        defer {
            if detailGen == gen && detailKind == kind && detailId == id {
                detailLoading = false
            }
        }
        guard var r = try? await api.get(path), detailGen == gen, detailKind == kind && detailId == id else { return }
        var forceReset = reset
        if kind == "session" {
            let row = r["session"] as? [String: Any]
            let incomingSid = row.map { jsonStr($0, "session_id") } ?? ""
            let incomingNext = (r["next"] as? NSNumber)?.int64Value
            let serverReset = (r["reset"] as? Bool) ?? false
            let sidChanged = !incomingSid.isEmpty && detailSessionId != nil && detailSessionId != incomingSid
            let shrunk = detailSessionNext != nil && incomingNext != nil && incomingNext! < detailSessionNext!
            if (sidChanged || shrunk) && !serverReset && !reset {
                // Transcript switched or truncated: refetch from the beginning in place.
                guard let fresh = try? await api.get(base), detailGen == gen, detailKind == kind && detailId == id else { return }
                r = fresh
                forceReset = true
            }
            if let freshRow = r["session"] as? [String: Any] {
                let sid = jsonStr(freshRow, "session_id")
                if !sid.isEmpty { detailSessionId = sid }
                if let updated = SessionInfo(json: freshRow) {
                    upsertSession(updated)
                }
            }
            if let next = (r["next"] as? NSNumber)?.int64Value {
                detailSessionNext = next
            }
            let reach = jsonStr(r, "reach")
            detailReach = reach.isEmpty ? nil : reach
            if let diffObj = r["diff"] as? [String: Any], let parsed = SessionDiffSummary(json: diffObj) {
                detailDiff = parsed
            }
            let via = jsonStr(r, "via")
            detailVia = via.isEmpty ? nil : via
            let doing = r["doing"] as? [String: Any]
            let live = r["live"] as? [String: Any]
            let tool = doing.map { jsonStr($0, "tool") } ?? ""
            let what = doing.map { jsonStr($0, "what") } ?? ""
            let outputStr = live.map { jsonStr($0, "output") } ?? ""
            let outputLines: [String]
            if !outputStr.isEmpty {
                outputLines = outputStr.components(separatedBy: "\n").filter { !$0.isEmpty }
            } else if let lines = live?["lines"] as? [String] {
                outputLines = lines
            } else {
                outputLines = []
            }
            detailLiveTool = tool.isEmpty ? nil : tool
            detailLiveWhat = what.isEmpty ? nil : what
            detailLiveLines = outputLines
        } else if kind == "thread", let row = r["thread"] as? [String: Any], let updated = ThreadInfo(json: row) {
            upsertThread(updated)
        } else if kind == "worker", let row = r["worker"] as? [String: Any], let updated = WorkerInfo(json: row) {
            upsertWorker(updated)
        }
        let evs = (r["events"] as? [[String: Any]]) ?? []
        let serverReset = (r["reset"] as? Bool) ?? false
        let initialSessionReset = kind == "session" && detailRawEvents.isEmpty
        applyDetailEvents(evs, reset: forceReset || serverReset || initialSessionReset)
        if kind == "thread" && detailLastEventId > 0 {
            scheduleMarkThreadSeen(id: id, last: detailLastEventId)
        }
    }

    func sendDetailMessage(
        kind: String, id: String, text: String,
        images: [Data] = [], files: [(name: String, data: Data)] = []
    ) {
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty || !images.isEmpty || !files.isEmpty else { return }
        // No offline early return: the pending bubble keeps the draft and fails into "Not sent. Tap to retry."
        let cid = UUID().uuidString
        let pending = PendingMessage(
            id: cid, text: trimmed, imageData: images,
            fileNames: files.map(\.name), filesData: files, reply: nil
        )
        if detailKind == kind && detailId == id {
            detailPending.append(pending)
        }
        syncLiveActivity()
        postDetailPending(kind: kind, id: id, pending: pending)
    }

    func retryDetailPending(kind: String, id: String, _ pending: PendingMessage) {
        if let idx = detailPending.firstIndex(where: { $0.id == pending.id }) {
            detailPending[idx].failed = false
        }
        postDetailPending(kind: kind, id: id, pending: pending)
    }

    private func postDetailPending(kind: String, id: String, pending: PendingMessage) {
        let path: String
        switch kind {
        case "thread": path = "api/threads/\(Api.escape(id))/send"
        case "session": path = "api/sessions/\(Api.escape(id))/send"
        default: path = "api/workers/\(Api.escape(id))/send"
        }
        Task {
            do {
                var uploadedIds: [String] = []
                for f in pending.filesData {
                    let res = try await api.upload(name: f.name, data: f.data)
                    let fid = jsonStr(res, "id")
                    if !fid.isEmpty { uploadedIds.append(fid) }
                }
                let rawImages = pending.imageData
                let preparedImages: [Data] = await Task.detached(priority: .userInitiated) {
                    rawImages.map { Model.encodePhotoJPEG($0) ?? $0 }
                }.value
                for (idx, jpegData) in preparedImages.enumerated() {
                    let res = try await api.upload(name: "photo-\(idx + 1).jpg", data: jpegData)
                    let fid = jsonStr(res, "id")
                    if !fid.isEmpty { uploadedIds.append(fid) }
                }
                var body: [String: Any] = ["text": pending.text]
                if !uploadedIds.isEmpty { body["files"] = uploadedIds }
                _ = try await api.post(path, body)
                startSendGrace()
                if detailKind == kind && detailId == id {
                    await refreshDetail(reset: false)
                }
            } catch {
                if let idx = detailPending.firstIndex(where: { $0.id == pending.id }) {
                    detailPending[idx].failed = true
                }
                clearSendGrace()
                syncLiveActivity()
            }
        }
    }

    func stopDetail(kind: String, id: String) {
        let path = kind == "thread" ? "api/threads/\(Api.escape(id))/stop" : "api/workers/\(Api.escape(id))/stop"
        Task { _ = try? await api.post(path) }
    }

    func loadWorkerMetrics(id: String) async {
        if let r = try? await api.get("api/workers/\(Api.escape(id))/metrics"), detailId == id {
            detailMetrics = (r["metrics"] as? [String: Any]) ?? r
        }
    }

    func workerTune(id: String, model: String, effort: String) async -> String? {
        do {
            _ = try await api.post("api/workers/\(Api.escape(id))/tune", ["model": model, "effort": effort])
            await refreshDetail(reset: false)
            return nil
        } catch {
            return "Couldn't update settings."
        }
    }

    func settleWorkerAsk(id: String) {
        Task {
            _ = try? await api.post("api/workers/\(Api.escape(id))/settle")
            await refreshWorkers()
        }
    }

    func setWorkerArchived(id: String, archived: Bool) {
        Task {
            do {
                _ = try await api.post("api/workers/\(Api.escape(id))/archive", ["archived": archived])
                await refreshWorkers()
                showToast(archived ? "Archived" : "Unarchived", actionLabel: "Undo") { [weak self] in
                    self?.setWorkerArchived(id: id, archived: !archived)
                }
            } catch {
                showToast("Couldn't update archive state")
            }
        }
    }

    func refreshWorkers() async {
        if let r = try? await api.get("api/workers") {
            let list = (r["workers"] as? [[String: Any]]) ?? (r["list"] as? [[String: Any]]) ?? []
            let nextAll = list.compactMap(WorkerInfo.init)
            let nextActive = nextAll.filter { !$0.archived }
            if allWorkers != nextAll { allWorkers = nextAll }
            if workers != nextActive {
                workers = nextActive
                syncLiveActivity()
            }
        }
    }

    func refreshThreads(includeArchived: Bool = false) async {
        let path = includeArchived ? "api/threads?archived=1" : "api/threads"
        if let r = try? await api.get(path) {
            threadsFailed = false
            if let list = (r["threads"] as? [[String: Any]]) ?? (r["list"] as? [[String: Any]]) {
                let parsed = list.compactMap(ThreadInfo.init)
                allThreads = parsed
                let open = parsed.filter { !$0.archived }
                if !includeArchived || threads.isEmpty {
                    threads = open
                }
                threadsArchived = parsed.filter(\.archived).count
            }
            if let def = r["defaults"] as? [String: Any] {
                threadsDefaults = def
            }
            if let cwds = r["recent_cwds"] as? [String] {
                recentCwds = cwds
            }
            if let projs = r["projects"] as? [[String: Any]] {
                projectSuggestions = projs.compactMap { p in
                    let name = jsonStr(p, "name").trimmingCharacters(in: .whitespacesAndNewlines)
                    guard !name.isEmpty else { return nil }
                    return ProjectSuggestion(
                        name: name,
                        cwd: jsonStr(p, "cwd"),
                        hasThread: (p["has_thread"] as? Bool) ?? false
                    )
                }
            }
        } else {
            threadsFailed = true
        }
    }

    func createProjectThread(
        name: String,
        cwd: String,
        project: String,
        harness: String,
        model: String,
        effort: String,
        mode: String,
        instructions: String,
        icon: String? = nil
    ) async -> String? {
        let cleanName = name.trimmingCharacters(in: .whitespacesAndNewlines)
        let cleanCwd = cwd.trimmingCharacters(in: .whitespacesAndNewlines)
        let cleanProject = project.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !cleanName.isEmpty || !cleanProject.isEmpty || !cleanCwd.isEmpty else {
            return "Project or folder is required."
        }
        do {
            let r = try await api.createThread(
                name: cleanName,
                cwd: cleanCwd,
                project: cleanProject,
                harness: harness,
                model: model,
                effort: effort,
                mode: mode,
                instructions: instructions,
                icon: icon
            )
            guard let row = r["thread"] as? [String: Any], let created = ThreadInfo(json: row) else {
                return "Couldn't create thread."
            }
            upsertThread(created)
            selectThread(created.id)
            return nil
        } catch ApiError.status(_, let said) {
            return said.isEmpty ? "Couldn't create thread." : said
        } catch {
            return "Couldn't create thread."
        }
    }

    func updateProjectThread(id: String, body: [String: Any]) async -> String? {
        do {
            let r = try await api.updateThread(id: id, body: body)
            let row = (r["thread"] as? [String: Any]) ?? r
            if let updated = ThreadInfo(json: row) {
                upsertThread(updated)
            }
            return nil
        } catch ApiError.status(_, let said) {
            return said.isEmpty ? "Couldn't update thread." : said
        } catch {
            return "Couldn't update thread."
        }
    }

    func toggleThreadPinned(id: String, pinned: Bool) {
        Task {
            if let err = await updateProjectThread(id: id, body: ["pinned": pinned]) {
                showToast(err)
            }
        }
    }

    func rolloverThread(id: String) async -> String? {
        do {
            let r = try await api.post("api/threads/\(Api.escape(id))/new", [:])
            let msg = jsonStr(r, "text")
            showToast(msg.isEmpty ? "Started a fresh session." : msg)
            return nil
        } catch ApiError.status(_, let said) {
            return said.isEmpty ? "Couldn't start a fresh session." : said
        } catch {
            return "Couldn't start a fresh session."
        }
    }

    func loadThreadMetrics(id: String) async {
        threadMetrics = nil
        if let r = try? await api.get("api/threads/\(Api.escape(id))/metrics") {
            threadMetrics = (r["metrics"] as? [String: Any]) ?? r
        }
    }

    func threadCompact(id: String) async -> String? {
        do {
            let res = try await api.post("api/threads/\(Api.escape(id))/compact", [:])
            let msg = jsonStr(res, "text")
            showToast(msg.isEmpty ? "Compacting context now." : msg)
            return nil
        } catch {
            return "Couldn't compact context."
        }
    }

    func threadDelete(id: String) async -> String? {
        do {
            _ = try await api.delete("api/threads/\(Api.escape(id))")
            threads.removeAll { $0.id == id }
            allThreads?.removeAll { $0.id == id }
            threadCaches.removeValue(forKey: id)
            threadCacheOrder.removeAll { $0 == id }
            UserDefaults.standard.removeObject(forKey: draftKey(for: id))
            if activeThreadId == id {
                selectThread(nil)
            }
            showToast("Deleted thread")
            return nil
        } catch {
            return "Couldn't delete thread."
        }
    }

    func setThreadArchived(id: String, archived: Bool) {
        Task {
            do {
                _ = try await api.patch("api/threads/\(Api.escape(id))", ["archived": archived])
                if archived && activeThreadId == id {
                    selectThread(nil)
                }
                await refreshThreads(includeArchived: true)
                if let all = allThreads {
                    let open = all.filter { !$0.archived }
                    if threads != open { threads = open }
                }
                showToast(archived ? "Archived" : "Unarchived", actionLabel: "Undo") { [weak self] in
                    self?.setThreadArchived(id: id, archived: !archived)
                }
            } catch {
                showToast("Couldn't update archive state")
            }
        }
    }

    /// One pending seen POST per thread: switching threads must not cancel another thread's mark.
    private func scheduleMarkThreadSeen(id: String, last: Int64) {
        guard last > 0 else { return }
        seenTasks[id]?.task.cancel()
        let reqId = UUID()
        let task = Task { [weak self] in
            defer {
                if let self, self.seenTasks[id]?.id == reqId {
                    self.seenTasks.removeValue(forKey: id)
                }
            }
            try? await Task.sleep(nanoseconds: 800_000_000)
            guard let self, !Task.isCancelled else { return }
            _ = try? await self.api.post("api/threads/\(Api.escape(id))/seen", ["last": last])
        }
        seenTasks[id] = (reqId, task)
    }

    private func upsertThread(_ row: ThreadInfo) {
        if let idx = threads.firstIndex(where: { $0.id == row.id }) {
            if row.archived {
                threads.remove(at: idx)
            } else {
                threads[idx] = row
            }
        } else if !row.archived {
            threads.insert(row, at: 0)
        }
        if var all = allThreads {
            if let idx = all.firstIndex(where: { $0.id == row.id }) {
                all[idx] = row
            } else {
                all.insert(row, at: 0)
            }
            allThreads = all
        }
        syncLiveActivity()
    }

    private func upsertWorker(_ row: WorkerInfo) {
        if let idx = workers.firstIndex(where: { $0.id == row.id }) {
            workers[idx] = row.preservingContext(from: workers[idx])
        } else if !row.archived {
            workers.insert(row, at: 0)
        }
        syncLiveActivity()
    }

    private func upsertSession(_ row: SessionInfo) {
        if let idx = sessions.firstIndex(where: { $0.pid == row.pid }) {
            sessions[idx] = row
        } else {
            sessions.insert(row, at: 0)
        }
        syncLiveActivity()
    }

    private func handleWorkerEvent(_ ev: [String: Any]) {
        guard let openId = detailId,
              jsonStr(ev, "worker") == openId,
              let inner = ev["ev"] as? [String: Any] else {
            return
        }
        let prev = detailLastEventId
        let hasId = inner["id"] != nil
        let eid = hasId ? jsonInt64(inner, "id") : 0
        if hasId && eid > 0 && eid <= prev { return }
        let gapped = hasId && prev > 0 && eid > prev + 1 && detailGapAt != eid
        applyDetailEvents([inner], reset: false)
        if detailKind == "thread" && detailLastEventId > 0 {
            scheduleMarkThreadSeen(id: openId, last: detailLastEventId)
        }
        if gapped {
            detailGapAt = eid
            Task { await refreshDetail(after: prev, reset: false) }
        }
    }

    private func applyDetailEvents(_ evs: [[String: Any]], reset: Bool) {
        if reset {
            detailRawEvents = evs
            detailIndexById = [:]
            detailLastEventId = 0
            detailGapAt = 0
            detailLog = ChatLog(lane: "c")
            for (idx, e) in evs.enumerated() {
                let eid = jsonInt64(e, "id")
                if eid > 0 { detailIndexById[eid] = idx }
                if eid > detailLastEventId { detailLastEventId = eid }
                clearMatchingDetailPending(for: e, exactOnly: true)
                detailLog.add(e)
            }
            trimDetailHistoryIfNeeded()
            publishDetailLog()
            detailLoadGeneration += 1
            return
        }
        guard !evs.isEmpty else { return }
        var fresh: [[String: Any]] = []
        var replaced = false
        var outOfOrder = false
        for e in evs {
            clearMatchingDetailPending(for: e, exactOnly: false)
            let eid = jsonInt64(e, "id")
            if eid > 0, let pos = detailIndexById[eid] {
                let prev = detailRawEvents[pos]
                if jsonStr(e, "text") != jsonStr(prev, "text")
                    || jsonStr(e, "summary") != jsonStr(prev, "summary")
                    || jsonStr(e, "command") != jsonStr(prev, "command") {
                    detailRawEvents[pos] = e
                    replaced = true
                }
            } else {
                if eid > 0 {
                    if eid < detailLastEventId { outOfOrder = true }
                    if eid > detailLastEventId { detailLastEventId = eid }
                    detailIndexById[eid] = detailRawEvents.count
                }
                detailRawEvents.append(e)
                fresh.append(e)
            }
        }
        guard !fresh.isEmpty || replaced else { return }
        if outOfOrder {
            detailRawEvents.sort { jsonInt64($0, "id") < jsonInt64($1, "id") }
            detailIndexById = [:]
            for (idx, e) in detailRawEvents.enumerated() {
                let eid = jsonInt64(e, "id")
                if eid > 0 { detailIndexById[eid] = idx }
            }
        }
        if outOfOrder || replaced {
            detailLog = ChatLog(lane: "c")
            for e in detailRawEvents { detailLog.add(e) }
        } else {
            for e in fresh { detailLog.add(e) }
        }
        trimDetailHistoryIfNeeded()
        publishDetailLog()
    }

    private func clearMatchingDetailPending(for ev: [String: Any], exactOnly: Bool) {
        guard jsonStr(ev, "type") == "user", !detailPending.isEmpty else { return }
        let txt = jsonStr(ev, "text")
        if let idx = detailPending.firstIndex(where: { $0.text == txt }) {
            detailPending.remove(at: idx)
        } else if !exactOnly {
            detailPending.removeFirst()
        }
    }

    private var currentPresenceView: String {
        if !navPath.isEmpty { return "page" }
        switch destination {
        case .chat:
            if let tid = activeThreadId {
                return "thread:\(tid)"
            }
            return chatLane == "t" ? "trajectory" : "chat"
        case .search: return "search"
        case .tasks: return "tasks"
        case .agents: return "agents"
        case .watches: return "watches"
        case .files: return "files"
        case .usage: return "usage"
        case .settings: return "settings"
        }
    }

    private func sendPresence(focused: Bool, immediate: Bool = false) {
        guard phase == .open, isAuthenticated else { return }
        let view = currentPresenceView
        let key = "\(view):\(focused)"
        if !immediate && key == lastPresenceKey { return }
        presenceTask?.cancel()
        let currentApi = api
        if immediate {
            lastPresenceKey = key
            if !focused {
                endPresenceBgTask()
                presenceBgTask = UIApplication.shared.beginBackgroundTask(withName: "presence") { [weak self] in
                    Task { @MainActor in self?.endPresenceBgTask() }
                }
            }
            Task { [weak self] in
                _ = try? await currentApi.post("api/presence", ["view": view, "focused": focused])
                if !focused { self?.endPresenceBgTask() }
            }
            return
        }
        presenceTask = Task { [weak self] in
            try? await Task.sleep(nanoseconds: 150_000_000)
            guard let self, !Task.isCancelled else { return }
            let latestView = self.currentPresenceView
            let latestKey = "\(latestView):\(focused)"
            guard latestKey != self.lastPresenceKey else { return }
            self.lastPresenceKey = latestKey
            _ = try? await currentApi.post("api/presence", ["view": latestView, "focused": focused])
        }
    }

    private func endPresenceBgTask() {
        if presenceBgTask != .invalid {
            UIApplication.shared.endBackgroundTask(presenceBgTask)
            presenceBgTask = .invalid
        }
    }

    // MARK: - Chat Actions

    /// Downsamples via ImageIO to max 1568 px with EXIF orientation baked in and encodes JPEG 0.85 bytes.
    /// Avoids decoding full-resolution bitmaps or inheriting 3x/16-bit Display P3 UIGraphicsImageRenderer defaults.
    private nonisolated static func encodePhotoJPEG(_ data: Data) -> Data? {
        autoreleasepool {
            let sourceOpts: [CFString: Any] = [kCGImageSourceShouldCache: false]
            if let source = CGImageSourceCreateWithData(data as CFData, sourceOpts as CFDictionary) {
                let thumbOpts: [CFString: Any] = [
                    kCGImageSourceCreateThumbnailFromImageAlways: true,
                    kCGImageSourceCreateThumbnailWithTransform: true,
                    kCGImageSourceThumbnailMaxPixelSize: 1568,
                    kCGImageSourceShouldCacheImmediately: false,
                ]
                if let cgImage = CGImageSourceCreateThumbnailAtIndex(source, 0, thumbOpts as CFDictionary) {
                    let out = NSMutableData()
                    if let dest = CGImageDestinationCreateWithData(
                        out as CFMutableData, UTType.jpeg.identifier as CFString, 1, nil
                    ) {
                        let destOpts: [CFString: Any] = [kCGImageDestinationLossyCompressionQuality: 0.85]
                        CGImageDestinationAddImage(dest, cgImage, destOpts as CFDictionary)
                        if CGImageDestinationFinalize(dest) {
                            return out as Data
                        }
                    }
                }
            }
            // Fallback for formats ImageIO could not thumbnail directly; pin 1x sRGB to avoid 3x/P3 blowup.
            guard let image = UIImage(data: data) else { return nil }
            let maxDim: CGFloat = 1568
            let pixelW = image.size.width * image.scale
            let pixelH = image.size.height * image.scale
            let scale = min(1.0, maxDim / max(pixelW, pixelH, 1))
            if scale < 1.0 {
                let newSize = CGSize(
                    width: max(1, (pixelW * scale).rounded()),
                    height: max(1, (pixelH * scale).rounded())
                )
                let format = UIGraphicsImageRendererFormat()
                format.scale = 1.0
                format.preferredRange = .standard
                let renderer = UIGraphicsImageRenderer(size: newSize, format: format)
                let target = renderer.image { _ in image.draw(in: CGRect(origin: .zero, size: newSize)) }
                return target.jpegData(compressionQuality: 0.85)
            }
            return image.jpegData(compressionQuality: 0.85)
        }
    }

    /// Scales an image down to max 1568 px and encodes JPEG 0.85 as raw base64 (server rejects data-URL prefixes).
    private nonisolated static func encodePhotoPayload(_ data: Data) -> [String: String]? {
        autoreleasepool {
            guard let jpeg = encodePhotoJPEG(data) else { return nil }
            return ["data": jpeg.base64EncodedString(), "media_type": "image/jpeg"]
        }
    }

    func sendChatComposer() {
        let text = chatDraft
        let images = chatAttachedImages
        let files = chatAttachedFiles
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty || !images.isEmpty || !files.isEmpty else { return }
        if !online {
            showToast("Can't reach the server yet")
            return
        }
        if destination == .chat && chatLane == "t" {
            chatLane = "c"
        }
        chatDraft = ""
        flushDraftSave()
        chatAttachedImages = []
        chatAttachedFiles = []
        sendMessage(text: trimmed, images: images, files: files)
    }

    func refreshCommands() {
        let currentApi = api
        Task {
            if let list = try? await currentApi.commands(), !list.isEmpty {
                slashCommands = list
            }
        }
    }

    private func isKnownSlashCommand(_ text: String) -> Bool {
        guard text.hasPrefix("/") else { return false }
        let rest = text.dropFirst()
        let name = rest.prefix(while: { !$0.isWhitespace && !$0.isNewline }).lowercased()
        guard !name.isEmpty else { return false }
        return slashCommands.contains { $0.name.lowercased() == name }
    }

    func sendMessage(text: String, images: [Data] = [], files: [(name: String, data: Data)] = []) {
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty || !images.isEmpty || !files.isEmpty else { return }
        let cid = UUID().uuidString
        let reply = replyTo
        replyTo = nil
        let isCmd = images.isEmpty && files.isEmpty && isKnownSlashCommand(trimmed)
        let mode: String? = (!isCmd && dispatcherBusy)
            ? (waitingApprovals == 0 ? "queue" : "steer")
            : nil
        let targetThread = activeThreadId
        let pending = PendingMessage(
            id: cid, text: trimmed, imageData: images,
            fileNames: files.map(\.name), filesData: files, reply: reply, mode: mode, expectsReply: !isCmd
        )
        pendingMessages.append(pending)
        syncLiveActivity()
        postChatPending(pending, threadId: targetThread)
    }

    func retryPending(_ pending: PendingMessage) {
        if let idx = pendingMessages.firstIndex(where: { $0.id == pending.id }) {
            pendingMessages[idx].failed = false
        }
        syncLiveActivity()
        postChatPending(pending, threadId: activeThreadId)
    }

    func dismissPending(_ id: String) {
        pendingMessages.removeAll { $0.id == id }
        syncLiveActivity()
    }

    private func postChatPending(_ pending: PendingMessage, threadId: String?) {
        Task {
            do {
                var uploadedIds: [String] = []
                for f in pending.filesData {
                    let res = try await api.upload(name: f.name, data: f.data)
                    let fid = jsonStr(res, "id")
                    if !fid.isEmpty { uploadedIds.append(fid) }
                }
                let rawImages = pending.imageData
                let encodedImages: [[String: String]] = await Task.detached(priority: .userInitiated) {
                    rawImages.compactMap { Model.encodePhotoPayload($0) }
                }.value
                var body: [String: Any] = [
                    "text": pending.text,
                    "cid": pending.id,
                    "images": encodedImages,
                    "files": uploadedIds,
                ]
                if let reply = pending.reply { body["reply"] = reply.id }
                if let mode = pending.mode { body["mode"] = mode }
                let path = threadId.map { "api/threads/\(Api.escape($0))/send" } ?? "api/send"
                let res = try await api.post(path, body)
                if pending.expectsReply && res["reply"] == nil {
                    startSendGrace()
                }
                if let ev = res["event"] as? [String: Any] {
                    applyImmediateSendEvent(ev, threadId: threadId)
                }
                if let replyEv = res["reply"] as? [String: Any] {
                    applyImmediateSendEvent(replyEv, threadId: threadId)
                }
            } catch {
                if activeThreadId == threadId {
                    if let idx = pendingMessages.firstIndex(where: { $0.id == pending.id }) {
                        pendingMessages[idx].failed = true
                    }
                } else if let tid = threadId {
                    if let cache = threadCaches[tid],
                       let idx = cache.pendingMessages.firstIndex(where: { $0.id == pending.id }) {
                        cache.pendingMessages[idx].failed = true
                    }
                } else if let idx = mainCache.pendingMessages.firstIndex(where: { $0.id == pending.id }) {
                    mainCache.pendingMessages[idx].failed = true
                }
                clearSendGrace()
                syncLiveActivity()
            }
        }
    }

    func interrupt() {
        let path = activeThreadId.map { "api/threads/\(Api.escape($0))/stop" } ?? "api/interrupt"
        Task { _ = try? await api.post(path) }
    }

    func decideApproval(aid: String, approve: Bool, option: String? = nil, note: String? = nil) {
        guard !decidingAids.contains(aid) else { return }
        decidingAids.insert(aid)
        var body: [String: Any] = ["decision": approve ? "approve" : "deny"]
        if let option { body["option"] = option }
        if let note, !note.isEmpty { body["note"] = note }
        Task {
            defer { decidingAids.remove(aid) }
            do {
                _ = try await api.post("api/approvals/\(Api.escape(aid))", body)
            } catch ApiError.status(409, _) {
                showToast("Already answered or expired")
            } catch {
                showToast("Couldn't send your answer")
            }
        }
    }

    func submitSecret(aid: String, value: String) async -> String? {
        guard !decidingAids.contains(aid) else { return nil }
        decidingAids.insert(aid)
        defer { decidingAids.remove(aid) }
        do {
            _ = try await api.post("api/approvals/\(Api.escape(aid))/secret", ["value": value])
            return nil
        } catch ApiError.status(409, _) {
            return "Already answered or expired"
        } catch ApiError.status(_, let said) {
            return said.isEmpty ? "Couldn't send the secret." : said
        } catch {
            return "Couldn't send the secret."
        }
    }

    // MARK: - Secondary Screens (all async for pull-to-refresh)

    func refreshTasks() async {
        if let r = try? await api.get("api/tasks") {
            let next = TaskBoard(json: r)
            if taskBoard != next {
                taskBoard = next
                syncLiveActivity()
            }
        }
    }

    func refreshTaskArchive() async {
        if let r = try? await api.get("api/tasks/archive"),
           let list = r["tasks"] as? [[String: Any]] {
            taskArchive = list.compactMap { TaskItem(json: $0) }
        }
    }

    func toggleTask(_ task: TaskItem) {
        let nextDone = !task.isDone
        let cleanId = task.id.hasPrefix("#") ? String(task.id.dropFirst()) : task.id
        Task {
            do {
                _ = try await api.post("api/tasks/\(Api.escape(cleanId))/tick", ["done": nextDone])
                await refreshTasks()
                showToast(nextDone ? "Done: \(task.title)" : "Reopened: \(task.title)", actionLabel: "Undo") { [weak self] in
                    self?.setTaskDone(cleanId: cleanId, done: !nextDone)
                }
            } catch {
                showToast("Couldn't update task")
            }
        }
    }

    private func setTaskDone(cleanId: String, done: Bool) {
        Task {
            _ = try? await api.post("api/tasks/\(Api.escape(cleanId))/tick", ["done": done])
            await refreshTasks()
        }
    }

    func refreshUsage() async {
        async let u = try? api.get("api/usage")
        async let td = try? api.get("api/usage/today")
        async let c = try? api.get("api/cost")
        if let res = await u { usageJSON = res }
        if let res = await td { usageTodayJSON = res }
        if let res = await c { costJSON = res }
    }

    func refreshWatches(force: Bool = true) async {
        if !force && Date().timeIntervalSince(watchesFetchedAt) < 30 { return }
        if let r = try? await api.get("api/watches"), let list = r["watches"] as? [[String: Any]] {
            watchesFetchedAt = Date()
            let next = list.compactMap(WatchRule.init)
            if watches != next { watches = next }
        }
    }

    func removeWatch(_ id: String) {
        Task {
            do {
                _ = try await api.post("api/watches/\(Api.escape(id))/remove")
                await refreshWatches()
                showToast("Watch removed")
            } catch {
                showToast("Couldn't remove the watch")
            }
        }
    }

    func refreshGallery() async {
        do {
            let r = try await api.get("api/gallery")
            let list = (r["items"] as? [[String: Any]]) ?? []
            gallery = list.compactMap(GalleryItem.init)
            galleryFailed = false
        } catch {
            // Keep the last good list; FilesView shows a failed state with Retry instead of "No files yet".
            galleryFailed = true
            if gallery == nil { gallery = [] }
        }
    }

    func refreshSecrets() async {
        if let r = try? await api.get("api/secrets"), let list = r["secrets"] as? [[String: Any]] {
            secrets = list.compactMap(SecretEntry.init)
        }
    }

    func deleteSecret(_ name: String) {
        Task {
            _ = try? await api.post("api/secrets/\(Api.escape(name))/delete")
            await refreshSecrets()
            showToast("Deleted \(name)")
        }
    }

    func refreshAudit() async {
        if let r = try? await api.get("api/audit?limit=300"),
           let list = r["calls"] as? [[String: Any]] {
            auditEntries = list.enumerated().compactMap { AuditEntry(json: $1, index: $0) }
        }
    }

    func sendTestPush() {
        pushTestStatus = "Sending\u{2026}"
        Task {
            do {
                _ = try await api.post("api/devices/push/test")
                pushTestStatus = "Sent"
            } catch {
                pushTestStatus = "Couldn't send test notification"
            }
        }
    }

    func search(query: String, more: Bool = false, debounceMs: UInt64 = 0) {
        let q = query.trimmingCharacters(in: .whitespacesAndNewlines)
        searchTask?.cancel()
        if q.isEmpty {
            searchedQuery = ""
            searchHits = []
            searchMore = false
            searching = false
            return
        }
        searchSeq += 1
        let seq = searchSeq
        searchTask = Task { [weak self] in
            if debounceMs > 0 {
                try? await Task.sleep(nanoseconds: debounceMs * 1_000_000)
                if Task.isCancelled { return }
            }
            guard let self, self.searchSeq == seq else { return }
            self.searching = true
            defer { if self.searchSeq == seq { self.searching = false } }
            var path = "api/search?q=" + Api.escape(q)
            if more, let lastT = self.searchHits.last?.t, lastT > 0 {
                path += "&before=\(lastT)"
            }
            if let r = try? await self.api.get(path), self.searchSeq == seq {
                let raw = (r["hits"] as? [[String: Any]]) ?? (r["results"] as? [[String: Any]]) ?? []
                let parsed = raw.compactMap(SearchHit.init)
                self.searchedQuery = q
                self.searchMore = (r["more"] as? Bool) ?? false
                if more {
                    self.searchHits.append(contentsOf: parsed)
                } else {
                    self.searchHits = parsed
                }
            }
        }
    }

    func downloadExport() async throws -> URL {
        let (data, response) = try await api.bytes("api/export")
        let suggested = response.suggestedFilename ?? "\(Brand.slug(brand))-export.jsonl.gz"
        let url = URL.temporaryDirectory.appendingPathComponent(suggested)
        try await Task.detached(priority: .utility) {
            try data.write(to: url, options: .atomic)
        }.value
        return url
    }

    // MARK: - Live Activity, Deep Links & Background Refresh

    private var hasActiveWork: Bool {
        let mainBusy = activeThreadId == nil
            ? (dispatcherBusy || waitingApprovals > 0)
            : (mainCache.dispatcherBusy || mainCache.waitingApprovals > 0)
        if mainBusy || dispatcherBusy || waitingApprovals > 0 { return true }
        if workers.contains(where: { !$0.archived && $0.isActive }) { return true }
        if sessions.contains(where: { !$0.archived && ($0.uiState == "work" || $0.uiState == "ask") }) { return true }
        if threads.contains(where: { !$0.archived && $0.busy }) { return true }
        return false
    }

    private var hasPendingOutgoing: Bool {
        sendGraceActive
            || pendingMessages.contains(where: { !$0.failed })
            || detailPending.contains(where: { !$0.failed })
    }

    private var hasOptimisticLiveSend: Bool {
        sendGraceActive
            || pendingMessages.contains(where: { !$0.failed && $0.expectsReply })
            || detailPending.contains(where: { !$0.failed })
    }

    private var shouldKeepAlive: Bool {
        phase == .open && isAuthenticated && (hasActiveWork || liveActivity.hasPendingCompletion || hasPendingOutgoing)
    }

    /// Bridges the brief gap after POST /api/send returns before SSE delivers busy state.
    private func startSendGrace() {
        sendGraceTask?.cancel()
        sendGraceActive = true
        sendGraceTask = Task { @MainActor [weak self] in
            do {
                try await Task.sleep(for: .seconds(5))
            } catch {
                return
            }
            guard let self, !Task.isCancelled else { return }
            self.sendGraceActive = false
            self.sendGraceTask = nil
            self.syncLiveActivity()
        }
    }

    private func clearSendGrace() {
        sendGraceTask?.cancel()
        sendGraceTask = nil
        sendGraceActive = false
    }

    private func makeLiveActivityInput() -> LiveActivityInput {
        let mBusy = activeThreadId == nil ? dispatcherBusy : mainCache.dispatcherBusy
        let mDoing = activeThreadId == nil ? turnDoing : mainCache.turnDoing
        let mStarted = activeThreadId == nil ? turnStarted : mainCache.turnStarted
        let mSteps = activeThreadId == nil ? turnSteps : mainCache.turnSteps
        let mLog = activeThreadId == nil ? chatLog : mainCache.chatLog
        let mItems = mLog.items
        let mWaiting = activeThreadId == nil ? waitingApprovals : mainCache.waitingApprovals
        return LiveActivityInput(
            brand: brand,
            dispatcherBusy: mBusy,
            turnDoing: mDoing,
            turnStarted: mStarted,
            turnSteps: max(mSteps, LiveActivityInput.extractChatStepCount(from: mItems)),
            workers: workers,
            sessions: sessions,
            threads: threads,
            tasks: tasks,
            pendingApprovals: mWaiting > 0 ? PendingApprovalInfo.fromChatItems(mLog.openApprovalItems, brand: brand) : [],
            pendingApprovalCount: mWaiting,
            chatToolDetail: LiveActivityInput.extractChatDetail(from: mItems),
            chatError: LiveActivityInput.extractChatError(from: mItems),
            hasPendingOutgoing: hasOptimisticLiveSend
        )
    }

    private func syncLiveActivity() {
        guard !loadingHistory, phase == .open else { return }
        if batchingLiveActivitySync {
            liveActivitySyncDirty = true
            return
        }
        liveActivitySyncDirty = false
        if hasActiveWork && sendGraceActive {
            clearSendGrace()
        }
        let input = makeLiveActivityInput()
        let isForeground = currentScenePhase != .background
        liveActivity.sync(input: input, isForeground: isForeground) { [weak self] in
            self?.finishBackgroundWorkIfIdle()
        }
        reconcileBackgroundKeepAlive()
    }

    /// Primes silent mixed audio while still foregrounded so iOS allows playback to continue into background.
    private func reconcileBackgroundKeepAlive() {
        guard backgroundLiveUpdates, shouldKeepAlive, !keepAliveTimedOut else {
            backgroundKeepAlive.stop()
            if currentScenePhase == .background {
                finishBackgroundWorkIfIdle()
            }
            return
        }
        if currentScenePhase == .background {
            backgroundKeepAlive.enterBackground { [weak self] in
                self?.handleKeepAliveTimeout()
            }
            if backgroundSyncTask == nil {
                startBackgroundSync()
            }
        } else if currentScenePhase == .inactive {
            backgroundKeepAlive.start()
        } else if backgroundKeepAlive.isActive {
            backgroundKeepAlive.stop()
        }
    }

    private func startBackgroundSync() {
        stopBackgroundSync()
        backgroundSyncTask = Task { [weak self] in
            while !Task.isCancelled {
                do {
                    try await Task.sleep(for: .seconds(12))
                } catch {
                    return
                }
                guard let self, !Task.isCancelled else { return }
                await self.performBackgroundSync()
            }
        }
    }

    private func stopBackgroundSync() {
        backgroundSyncTask?.cancel()
        backgroundSyncTask = nil
    }

    /// Periodically refreshes state, workers, threads, and task steps while backgrounded and recovers stalled SSE.
    private func performBackgroundSync() async {
        guard currentScenePhase == .background, phase == .open, isAuthenticated else {
            stopBackgroundSync()
            return
        }
        guard backgroundKeepAlive.isActive || liveActivityBgTask != .invalid else {
            stopBackgroundSync()
            return
        }
        guard hasActiveWork || liveActivity.hasPendingCompletion || hasPendingOutgoing else {
            finishBackgroundWorkIfIdle()
            return
        }
        if backgroundKeepAlive.isActive {
            backgroundKeepAlive.ensurePlaying()
        }
        if streamTask == nil || (online && streamClock.age > 45) {
            startStream()
        }
        if online && streamClock.age <= 25 {
            return
        }
        let currentApi = api
        async let summaryResp = try? currentApi.get("api/history?limit=0")
        async let tasksResp = try? currentApi.get("api/tasks")
        let summary = await summaryResp
        let tasksJSON = await tasksResp
        guard currentScenePhase == .background, phase == .open, isAuthenticated else { return }

        batchingLiveActivitySync = true
        var needsStreamRestart = false
        if let r = summary {
            if let st = r["state"] as? [String: Any] {
                if activeThreadId == nil {
                    applyState(st)
                } else {
                    applyServerBuild(st)
                    applyStateToCache(st, cache: mainCache)
                }
            }
            if let ws = r["workers"] as? [[String: Any]] {
                let next = ws.compactMap(WorkerInfo.init)
                if workers != next { workers = next }
            }
            if let th = r["threads"] as? [String: Any] {
                applyThreads(th)
            }
            if let sw = r["swarms"] as? [[String: Any]] {
                let next = sw.compactMap(SwarmInfo.init)
                if swarms != next { swarms = next }
            }
            let serverLast = jsonInt64(r, "last")
            let mainLast = activeThreadId == nil ? lastEventId : mainCache.lastEventId
            if !online {
                needsStreamRestart = true
                consecutiveBehindSyncs = 0
            } else if serverLast > mainLast {
                consecutiveBehindSyncs += 1
                if streamClock.age > 10 || consecutiveBehindSyncs >= 2 {
                    needsStreamRestart = true
                    consecutiveBehindSyncs = 0
                }
            } else {
                consecutiveBehindSyncs = 0
            }
        }
        if let tb = tasksJSON {
            let next = TaskBoard(json: tb)
            if taskBoard != next { taskBoard = next }
        }
        batchingLiveActivitySync = false
        if needsStreamRestart {
            startStream()
        }
        syncLiveActivity()
        if !hasActiveWork && !liveActivity.hasPendingCompletion && !hasPendingOutgoing {
            finishBackgroundWorkIfIdle()
        }
    }

    private func beginLiveActivityBackgroundGrace() {
        endLiveActivityBgTask()
        liveActivityBgTask = UIApplication.shared.beginBackgroundTask(withName: "seimei.live-activity") { [weak self] in
            Task { @MainActor [weak self] in
                guard let self else { return }
                if self.backgroundKeepAlive.isActive {
                    await self.backgroundKeepAlive.ensurePlayingAsync()
                }
                if !self.backgroundKeepAlive.isPlaying {
                    if self.liveActivity.hasPendingCompletion {
                        self.liveActivity.flushPendingCompletionToSystem()
                    }
                    await self.liveActivity.waitForPendingOperations()
                    self.stopBackgroundSync()
                    self.stopStream()
                    if self.hasActiveWork {
                        self.liveActivity.scheduleBackgroundRefresh()
                    }
                }
                self.endLiveActivityBgTask()
            }
        }
    }

    private func endLiveActivityBgTask() {
        if liveActivityBgTask != .invalid {
            UIApplication.shared.endBackgroundTask(liveActivityBgTask)
            liveActivityBgTask = .invalid
        }
    }

    private func handleKeepAliveTimeout() {
        guard currentScenePhase == .background else { return }
        keepAliveTimedOut = true
        stopBackgroundSync()
        if liveActivity.hasPendingCompletion {
            liveActivity.flushPendingCompletionToSystem()
        }
        if hasActiveWork {
            liveActivity.scheduleBackgroundRefresh()
        }
        stopStream()
        endLiveActivityBgTask()
    }

    private func finishBackgroundWorkIfIdle() {
        guard !hasActiveWork, !liveActivity.hasPendingCompletion, !hasPendingOutgoing else { return }
        backgroundKeepAlive.stop()
        stopBackgroundSync()
        guard currentScenePhase == .background else { return }
        stopStream()
        endLiveActivityBgTask()
    }

    func handleDeepLink(_ url: URL) {
        guard let route = DeepLinkRoute.parse(url) else { return }
        if phase == .open {
            applyDeepLink(route)
        } else {
            pendingDeepLink = route
            if phase == .locked {
                unlock()
            }
        }
    }

    private func applyPendingDeepLink() {
        guard let route = pendingDeepLink else { return }
        applyDeepLink(route)
    }

    private func applyDeepLink(_ route: DeepLinkRoute) {
        pendingDeepLink = nil
        switch route {
        case .chat(let threadId):
            selectThread(threadId, lane: "c")
        case .agents:
            navigate(to: .agents)
        case .tasks:
            navigate(to: .tasks)
        case .watches:
            navigate(to: .watches)
        }
    }

    /// Runs when iOS wakes the app for BGAppRefreshTask to sync or end the Live Activity.
    func handleBackgroundRefresh(_ task: BGAppRefreshTask) {
        let runner = BackgroundRefreshRunner(task: task)
        task.expirationHandler = {
            Task { @MainActor in
                runner.finish(success: false)
            }
        }

        guard isAuthenticated, !server.isEmpty else {
            runner.finish(success: false)
            return
        }

        let currentApi = api
        let fallbackBrand = brand
        let activeSessions = sessions.filter { !$0.archived && ($0.uiState == "work" || $0.uiState == "ask") }
        let fetch = Task { @MainActor [weak self] in
            do {
                async let historyReq = currentApi.get("api/history?limit=100")
                async let tasksReq = try? currentApi.get("api/tasks")
                var response = try await historyReq
                if let tasksJSON = await tasksReq {
                    response["tasks"] = tasksJSON
                }
                let refreshedSessions: [SessionInfo] = await withTaskGroup(
                    of: (Int, SessionInfo).self, returning: [SessionInfo].self
                ) { group in
                    for (idx, session) in activeSessions.enumerated() {
                        group.addTask {
                            if let detail = try? await currentApi.get("api/sessions/\(session.pid)"),
                               let row = detail["session"] as? [String: Any],
                               let parsed = SessionInfo(json: row) {
                                return (idx, parsed)
                            }
                            return (idx, session)
                        }
                    }
                    var results = Array(activeSessions)
                    for await (idx, session) in group {
                        results[idx] = session
                    }
                    return results
                }
                guard let self, !Task.isCancelled else {
                    runner.finish(success: false)
                    return
                }
                let input = LiveActivityInput.fromHistoryJSON(
                    response,
                    fallbackBrand: fallbackBrand,
                    fallbackSessions: refreshedSessions
                )
                self.liveActivity.sync(input: input, isForeground: false, allowDeferredDismissal: false)
                await self.liveActivity.waitForPendingOperations()
                if self.liveActivity.isWorking {
                    self.liveActivity.scheduleBackgroundRefresh()
                }
                runner.finish(success: true)
            } catch {
                runner.finish(success: false)
            }
        }
        runner.attach(fetch)
    }

    // MARK: - Push & Notification Actions

    private func registerPush() {
        UNUserNotificationCenter.current().requestAuthorization(options: [.alert, .sound]) { _, _ in }
        UIApplication.shared.registerForRemoteNotifications()
    }

    func pushToken(_ deviceToken: Data) {
        pendingPushToken = deviceToken
        flushPendingPushToken()
    }

    private func flushPendingPushToken() {
        guard phase == .open, isAuthenticated, let deviceToken = pendingPushToken else { return }
        #if DEBUG
        let sandbox = true
        #else
        let sandbox = false
        #endif
        let body = PushNote.registration(deviceToken: deviceToken, sandbox: sandbox)
        let currentApi = api
        Task { _ = try? await currentApi.post("api/devices/push", body) }
    }

    func act(on note: PushNote, action: String, text: String?) {
        switch action {
        case "allow", "deny":
            guard let post = note.decision(action == "allow") else { return }
            answer(Answer(post: post, failed: "Couldn't send your answer. Answer the card in the chat."))
        case "reply":
            let said = (text ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
            guard !said.isEmpty else { return }
            answer(Answer(post: note.replyRequest(text: said), failed: "Couldn't send your reply."))
        default:
            if let thread = note.thread {
                selectThread(thread)
            } else {
                selectThread(nil)
            }
        }
    }

    private func answer(_ item: Answer) {
        pendingAnswers.append(item)
        if phase == .open {
            sendPendingAnswers()
        } else {
            unlock()
        }
    }

    private func sendPendingAnswers() {
        guard phase == .open, !pendingAnswers.isEmpty else { return }
        let items = pendingAnswers
        pendingAnswers = []
        Task {
            for item in items {
                do {
                    _ = try await api.post(item.post.path, item.post.body)
                } catch ApiError.unauthorized {
                    pendingAnswers.append(item)
                    lock()
                    return
                } catch ApiError.status(409, _) {
                    // Already answered.
                } catch {
                    showToast(item.failed)
                }
            }
        }
    }
}
