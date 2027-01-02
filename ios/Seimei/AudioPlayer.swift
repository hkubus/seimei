import AVFoundation
import Foundation
import Observation
import SeimeiKit
import SwiftUI

/// Serializes AVAudioSession and AVAudioPlayer XPC/init work off the main actor.
enum AudioSessionQueue {
    static let shared = DispatchQueue(label: "seimei.audio.session", qos: .userInitiated)

    static func run<T: Sendable>(_ work: @escaping @Sendable () throws -> T) async throws -> T {
        try await withCheckedThrowingContinuation { cont in
            shared.async {
                do {
                    cont.resume(returning: try work())
                } catch {
                    cont.resume(throwing: error)
                }
            }
        }
    }

    static func perform<T: Sendable>(_ work: @escaping @Sendable () -> T) async -> T {
        await withCheckedContinuation { cont in
            shared.async {
                cont.resume(returning: work())
            }
        }
    }

    static func run(_ work: @escaping @Sendable () -> Void) {
        shared.async(execute: work)
    }
}

/// Single-active inline audio player for audio file cards; auto-pauses any other playing card.
@MainActor
@Observable
final class AudioClipPlayer {
    static let shared = AudioClipPlayer()
    nonisolated static let maxCacheBytes: Int64 = 50 * 1024 * 1024
    private static let maxTrackedMetadata = 128

    nonisolated static var cacheDirectory: URL {
        URL.temporaryDirectory.appendingPathComponent("seimei-audio-cache", isDirectory: true)
    }

    /// Evicts oldest cached audio clips when the temp cache exceeds `maxCacheBytes`.
    nonisolated static func pruneCache(keeping keepURL: URL? = nil) {
        let fm = FileManager.default
        let dir = cacheDirectory
        let keys: Set<URLResourceKey> = [.fileSizeKey, .contentModificationDateKey, .isRegularFileKey]
        guard let urls = try? fm.contentsOfDirectory(
            at: dir, includingPropertiesForKeys: Array(keys), options: [.skipsHiddenFiles]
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
        guard total > maxCacheBytes else { return }
        entries.sort { $0.mtime < $1.mtime }
        for entry in entries where total > maxCacheBytes {
            if let keepURL, entry.url == keepURL { continue }
            try? fm.removeItem(at: entry.url)
            total -= entry.size
        }
    }

    private(set) var activeFileId: String?
    private(set) var isPlaying = false
    private(set) var isLoading = false
    private(set) var currentTime: TimeInterval = 0
    private(set) var duration: TimeInterval = 0
    private(set) var errorFileId: String?
    private(set) var errorMessage: String?
    /// Incremented only on state transitions (load, pause, seek, finish), never on playback ticks.
    private(set) var metaVersion = 0

    /// Returns true if another audio owner (such as BackgroundKeepAlive) reclaimed the session.
    @ObservationIgnored var onSessionRelease: (@MainActor () -> Bool)?

    @ObservationIgnored private var player: AVAudioPlayer?
    @ObservationIgnored private var delegateBox: PlayerDelegate?
    @ObservationIgnored private var loadTask: Task<Void, Never>?
    @ObservationIgnored private var tickTask: Task<Void, Never>?
    @ObservationIgnored private var observers: [NSObjectProtocol] = []
    @ObservationIgnored private var positionsById: [String: TimeInterval] = [:]
    @ObservationIgnored private var durationsById: [String: TimeInterval] = [:]

    private init() {}

    func savedPosition(for id: String) -> TimeInterval {
        positionsById[id] ?? 0
    }

    func knownDuration(for id: String) -> TimeInterval {
        durationsById[id] ?? 0
    }

    func toggle(file: FileRef, model: Model) {
        if activeFileId == file.id {
            if isLoading {
                stop()
                return
            }
            if isPlaying {
                pause()
                return
            }
            if player != nil {
                resumeCurrent()
                return
            }
        }

        // Auto-pause any previously playing card while remembering its playhead for A/B comparison.
        if let prevId = activeFileId, let prev = player {
            positionsById[prevId] = prev.currentTime
            prev.stop()
        }
        loadTask?.cancel()
        loadTask = nil
        stopTicker()
        player = nil
        delegateBox = nil

        activeFileId = file.id
        isPlaying = false
        isLoading = true
        errorFileId = nil
        errorMessage = nil
        currentTime = positionsById[file.id] ?? 0
        duration = durationsById[file.id] ?? 0
        metaVersion &+= 1

        loadTask = Task { [weak self] in
            guard let self else { return }
            do {
                let localURL = try await model.cachedAudioURL(file)
                guard !Task.isCancelled, self.activeFileId == file.id else { return }

                let fileId = file.id
                let delegate = PlayerDelegate(
                    onFinish: { [weak self] in
                        Task { @MainActor [weak self] in
                            self?.handleDidFinish(fileId: fileId)
                        }
                    },
                    onDecodeError: { [weak self] in
                        Task { @MainActor [weak self] in
                            self?.handleDecodeError(fileId: fileId)
                        }
                    }
                )
                let prepared = try await AudioSessionQueue.run {
                    let session = AVAudioSession.sharedInstance()
                    try session.setCategory(.playback, mode: .default, options: [])
                    try session.setActive(true)
                    let audioPlayer = try AVAudioPlayer(contentsOf: localURL)
                    audioPlayer.delegate = delegate
                    audioPlayer.prepareToPlay()
                    return PreparedPlayer(player: audioPlayer, duration: audioPlayer.duration)
                }
                guard !Task.isCancelled, self.activeFileId == file.id else {
                    prepared.player.stop()
                    self.releaseSessionIfIdle()
                    return
                }

                let audioPlayer = prepared.player
                let total = prepared.duration
                self.trimMetadataIfNeeded(keeping: file.id)
                self.durationsById[file.id] = total
                let saved = self.positionsById[file.id] ?? 0
                if saved > 0, total > 0, saved < total - 0.25 {
                    audioPlayer.currentTime = saved
                }

                guard audioPlayer.play() else {
                    self.fail(fileId: file.id, message: "Couldn't start playback; tap download.")
                    return
                }

                self.delegateBox = delegate
                self.player = audioPlayer
                self.duration = total
                self.currentTime = audioPlayer.currentTime
                self.isLoading = false
                self.isPlaying = true
                self.metaVersion &+= 1
                self.installObservers()
                self.startTicker()
            } catch is CancellationError {
                return
            } catch {
                guard self.activeFileId == file.id else { return }
                let msg = file.audioExtension == "ogg" || file.audioExtension == "opus" || file.audioExtension == "oga"
                    ? "Format not supported on iOS; tap download."
                    : "Couldn't play audio; tap download."
                self.fail(fileId: file.id, message: msg)
            }
        }
    }

    func pause() {
        loadTask?.cancel()
        loadTask = nil
        stopTicker()
        if let player, let id = activeFileId {
            player.pause()
            let t = player.currentTime
            positionsById[id] = t
            currentTime = t
        }
        isPlaying = false
        isLoading = false
        metaVersion &+= 1
        releaseSessionIfIdle()
    }

    func seek(file: FileRef, to seconds: TimeInterval) {
        let dur = activeFileId == file.id ? duration : (durationsById[file.id] ?? 0)
        let clamped = dur > 0 ? max(0, min(seconds, dur)) : max(0, seconds)
        positionsById[file.id] = clamped
        if activeFileId == file.id {
            player?.currentTime = clamped
            currentTime = clamped
        }
        metaVersion &+= 1
    }

    func stop(clearCache: Bool = false) {
        loadTask?.cancel()
        loadTask = nil
        stopTicker()
        if !clearCache, let id = activeFileId, let player {
            positionsById[id] = player.currentTime
        }
        player?.stop()
        player = nil
        delegateBox = nil
        removeObservers()
        activeFileId = nil
        isPlaying = false
        isLoading = false
        currentTime = 0
        duration = 0
        errorFileId = nil
        errorMessage = nil
        releaseSessionIfIdle()
        if clearCache {
            positionsById.removeAll()
            durationsById.removeAll()
            let dir = Self.cacheDirectory
            Task.detached(priority: .utility) {
                try? FileManager.default.removeItem(at: dir)
            }
        }
        metaVersion &+= 1
    }

    private func trimMetadataIfNeeded(keeping id: String) {
        if positionsById.count > Self.maxTrackedMetadata {
            let kept = positionsById[id]
            positionsById.removeAll(keepingCapacity: true)
            if let kept { positionsById[id] = kept }
        }
        if durationsById.count > Self.maxTrackedMetadata {
            let kept = durationsById[id]
            durationsById.removeAll(keepingCapacity: true)
            if let kept { durationsById[id] = kept }
        }
    }

    private func resumeCurrent() {
        guard player != nil, let id = activeFileId else { return }
        loadTask?.cancel()
        isLoading = true
        metaVersion &+= 1
        loadTask = Task { [weak self] in
            guard let self else { return }
            do {
                try await AudioSessionQueue.run {
                    let session = AVAudioSession.sharedInstance()
                    try session.setCategory(.playback, mode: .default, options: [])
                    try session.setActive(true)
                }
            } catch {
                if self.activeFileId == id {
                    self.fail(fileId: id, message: "Couldn't activate audio; tap download.")
                }
                return
            }
            guard !Task.isCancelled, self.activeFileId == id, let player = self.player else {
                self.releaseSessionIfIdle()
                return
            }
            if player.duration > 0, player.currentTime >= player.duration - 0.1 {
                player.currentTime = 0
                self.positionsById[id] = 0
            }
            guard player.play() else {
                self.fail(fileId: id, message: "Couldn't resume playback; tap download.")
                return
            }
            self.errorFileId = nil
            self.errorMessage = nil
            self.isLoading = false
            self.isPlaying = true
            self.currentTime = player.currentTime
            self.metaVersion &+= 1
            self.installObservers()
            self.startTicker()
        }
    }

    private func handleDidFinish(fileId: String) {
        guard activeFileId == fileId else { return }
        stopTicker()
        // Release decoded AVAudioPlayer buffers once playback finishes; re-tapping reloads from local cache.
        player?.stop()
        player = nil
        delegateBox = nil
        removeObservers()
        isPlaying = false
        currentTime = 0
        positionsById[fileId] = 0
        metaVersion &+= 1
        releaseSessionIfIdle()
    }

    private func handleDecodeError(fileId: String) {
        guard activeFileId == fileId else { return }
        fail(fileId: fileId, message: "Audio decode error; tap download.")
    }

    private func fail(fileId: String, message: String) {
        stopTicker()
        player?.stop()
        player = nil
        delegateBox = nil
        isLoading = false
        isPlaying = false
        errorFileId = fileId
        errorMessage = message
        metaVersion &+= 1
        releaseSessionIfIdle()
    }

    private func startTicker() {
        stopTicker()
        tickTask = Task { [weak self] in
            while !Task.isCancelled {
                do {
                    try await Task.sleep(for: .milliseconds(100))
                } catch {
                    return
                }
                guard let self, !Task.isCancelled, self.isPlaying, let p = self.player else { return }
                self.currentTime = p.currentTime
            }
        }
    }

    private func stopTicker() {
        tickTask?.cancel()
        tickTask = nil
    }

    private func releaseSessionIfIdle() {
        guard !isPlaying, !isLoading else { return }
        if onSessionRelease?() == true {
            return
        }
        AudioSessionQueue.run {
            try? AVAudioSession.sharedInstance().setActive(false, options: .notifyOthersOnDeactivation)
        }
    }

    private func installObservers() {
        guard observers.isEmpty else { return }
        let center = NotificationCenter.default
        let session = AVAudioSession.sharedInstance()

        let interruption = center.addObserver(
            forName: AVAudioSession.interruptionNotification,
            object: session,
            queue: nil
        ) { [weak self] notification in
            let rawType = notification.userInfo?[AVAudioSessionInterruptionTypeKey] as? UInt
            let type = rawType.flatMap(AVAudioSession.InterruptionType.init(rawValue:))
            Task { @MainActor [weak self] in
                guard let self, self.isPlaying, type == .began else { return }
                self.pause()
            }
        }

        let routeChange = center.addObserver(
            forName: AVAudioSession.routeChangeNotification,
            object: session,
            queue: nil
        ) { [weak self] notification in
            let rawReason = notification.userInfo?[AVAudioSessionRouteChangeReasonKey] as? UInt
            let reason = rawReason.flatMap(AVAudioSession.RouteChangeReason.init(rawValue:))
            Task { @MainActor [weak self] in
                guard let self, self.isPlaying, reason == .oldDeviceUnavailable else { return }
                self.pause()
            }
        }

        observers = [interruption, routeChange]
    }

    private func removeObservers() {
        for observer in observers {
            NotificationCenter.default.removeObserver(observer)
        }
        observers.removeAll()
    }

    private struct PreparedPlayer: @unchecked Sendable {
        let player: AVAudioPlayer
        let duration: TimeInterval
    }

    private final class PlayerDelegate: NSObject, AVAudioPlayerDelegate, @unchecked Sendable {
        private let onFinish: @Sendable () -> Void
        private let onDecodeError: @Sendable () -> Void

        init(onFinish: @escaping @Sendable () -> Void, onDecodeError: @escaping @Sendable () -> Void) {
            self.onFinish = onFinish
            self.onDecodeError = onDecodeError
        }

        func audioPlayerDidFinishPlaying(_ player: AVAudioPlayer, successfully flag: Bool) {
            onFinish()
        }

        func audioPlayerDecodeErrorDidOccur(_ player: AVAudioPlayer, error: Error?) {
            onDecodeError()
        }
    }
}

/// Inline audio player card rendered for playable audio file attachments.
struct AudioFilePlayerView: View {
    let file: FileRef
    let model: Model
    var onUser: Bool = false
    let onDownload: () -> Void

    @Environment(\.tokens) private var t
    @State private var isScrubbing = false
    @State private var scrubTime: Double = 0

    private let player = AudioClipPlayer.shared

    private var isCurrent: Bool { player.activeFileId == file.id }
    private var isPlayingThis: Bool { isCurrent && player.isPlaying }
    private var isLoadingThis: Bool { isCurrent && player.isLoading }

    private var displayDuration: Double {
        if isCurrent {
            return player.duration
        }
        _ = player.metaVersion
        return player.knownDuration(for: file.id)
    }

    private var displayTime: Double {
        if isScrubbing {
            return scrubTime
        }
        if isCurrent {
            return player.currentTime
        }
        _ = player.metaVersion
        return player.savedPosition(for: file.id)
    }

    var body: some View {
        let displayName = file.name.isEmpty ? file.id : file.name
        let dur = displayDuration
        let cur = dur > 0 ? min(displayTime, dur) : displayTime
        let timeText = dur > 0
            ? "\(FileRef.formatAudioTime(cur)) / \(FileRef.formatAudioTime(dur))"
            : FileRef.formatAudioTime(cur)

        VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 10) {
                Button {
                    player.toggle(file: file, model: model)
                } label: {
                    ZStack {
                        Circle()
                            .fill(onUser ? t.onPrimaryContainer : t.primary)
                            .frame(width: 38, height: 38)
                        if isLoadingThis {
                            ProgressView()
                                .controlSize(.small)
                                .tint(onUser ? t.primaryContainer : t.onPrimary)
                        } else {
                            Image(systemName: isPlayingThis ? "pause.fill" : "play.fill")
                                .font(.system(size: 14, weight: .semibold))
                                .foregroundStyle(onUser ? t.primaryContainer : t.onPrimary)
                                .offset(x: isPlayingThis ? 0 : 1)
                        }
                    }
                    .contentShape(Circle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel(isPlayingThis ? "Pause \(displayName)" : "Play \(displayName)")

                VStack(alignment: .leading, spacing: 2) {
                    Text(displayName)
                        .font(.system(size: 14, weight: .medium))
                        .foregroundStyle(onUser ? t.onPrimaryContainer : t.text)
                        .lineLimit(1)
                    HStack(spacing: 6) {
                        if let ext = file.audioExtension {
                            Text(ext.uppercased())
                                .font(.system(size: 10, weight: .semibold, design: .monospaced))
                                .foregroundStyle(onUser ? t.onPrimaryContainer : t.onTonal)
                                .padding(.horizontal, 5)
                                .padding(.vertical, 1)
                                .background(
                                    onUser ? t.onPrimaryContainer.opacity(0.18) : t.tonal,
                                    in: RoundedRectangle(cornerRadius: 4, style: .continuous)
                                )
                        }
                        Text(file.sizeText)
                            .font(.caption2)
                            .foregroundStyle(onUser ? t.onPrimaryContainer.opacity(0.75) : t.text3)
                    }
                }

                Spacer(minLength: 4)

                Button(action: onDownload) {
                    Image(systemName: "arrow.down.circle")
                        .font(.system(size: 18))
                        .foregroundStyle(onUser ? t.onPrimaryContainer.opacity(0.8) : t.text3)
                        .frame(width: 34, height: 34)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel("Download \(displayName)")
            }

            HStack(spacing: 8) {
                Slider(
                    value: Binding(
                        get: { dur > 0 ? cur : 0 },
                        set: { val in
                            scrubTime = val
                            if !isScrubbing {
                                player.seek(file: file, to: val)
                            }
                        }
                    ),
                    in: 0...(dur > 0 ? dur : 1),
                    onEditingChanged: { editing in
                        if editing {
                            if !isScrubbing {
                                scrubTime = cur
                            }
                            isScrubbing = true
                        } else {
                            isScrubbing = false
                            player.seek(file: file, to: scrubTime)
                        }
                    }
                )
                .tint(onUser ? t.onPrimaryContainer : t.primary)
                .disabled(dur <= 0)

                Text(timeText)
                    .font(.system(size: 11, design: .monospaced))
                    .monospacedDigit()
                    .foregroundStyle(onUser ? t.onPrimaryContainer.opacity(0.78) : t.text3)
            }

            if player.errorFileId == file.id, let msg = player.errorMessage {
                Text(msg)
                    .font(.caption2)
                    .foregroundStyle(onUser ? t.onPrimaryContainer : t.error)
            }
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 10)
        .background(
            onUser ? t.onPrimaryContainer.opacity(0.14) : t.container,
            in: RoundedRectangle(cornerRadius: 16, style: .continuous)
        )
    }
}
