import AVFoundation
import Foundation

/// Optional silent mixed audio keep-alive so SSE can update the Dynamic Island while backgrounded.
/// Never touches MPNowPlayingInfoCenter and mixes with other audio so music apps keep playing.
@MainActor
final class BackgroundKeepAlive {
    static let maxDuration: TimeInterval = 60 * 60

    private(set) var isActive = false
    var isPlaying: Bool { isActive && engine.isPlaying }
    private let engine = Engine()
    private var generation: UInt64 = 0
    private var timeoutTask: Task<Void, Never>?
    private var observers: [NSObjectProtocol] = []

    /// Starts or primes silent mixed playback; arms the background budget only when requested.
    func start(armTimeout: Bool = false, onTimeout: (@MainActor () -> Void)? = nil) {
        if isActive {
            ensurePlaying()
            if armTimeout && timeoutTask == nil {
                scheduleTimeout(onTimeout: onTimeout)
            }
            return
        }
        isActive = true
        generation &+= 1
        let startGeneration = generation
        engine.setGeneration(startGeneration)
        installObservers()
        if armTimeout {
            scheduleTimeout(onTimeout: onTimeout)
        }
        let preserveClip = AudioClipPlayer.shared.isPlaying || AudioClipPlayer.shared.isLoading
        let engine = self.engine
        AudioSessionQueue.run { [weak self] in
            let ok = engine.start(preserveClipSession: preserveClip, generation: startGeneration)
            if !ok {
                Task { @MainActor [weak self] in
                    guard let self, self.isActive, self.generation == startGeneration else { return }
                    self.stop()
                }
            }
        }
    }

    /// Arms the background duration cap once when entering background, starting playback if not yet primed.
    func enterBackground(onTimeout: (@MainActor () -> Void)? = nil) {
        if isActive {
            ensurePlaying()
            if timeoutTask == nil {
                scheduleTimeout(onTimeout: onTimeout)
            }
            return
        }
        start(armTimeout: true, onTimeout: onTimeout)
    }

    /// Cancels the background duration cap while foregrounded without tearing down a primed session.
    func disarmTimeout() {
        timeoutTask?.cancel()
        timeoutTask = nil
    }

    /// Re-activates the audio session and restarts the silent player if iOS paused or invalidated it.
    func ensurePlaying() {
        guard isActive else { return }
        let currentGeneration = generation
        let preserveClip = AudioClipPlayer.shared.isPlaying || AudioClipPlayer.shared.isLoading
        let engine = self.engine
        AudioSessionQueue.run {
            engine.ensurePlaying(preserveClipSession: preserveClip, generation: currentGeneration)
        }
    }

    /// Re-activates the audio session and waits until the queue attempt finishes before checking `isPlaying`.
    func ensurePlayingAsync() async {
        guard isActive else { return }
        let currentGeneration = generation
        let preserveClip = AudioClipPlayer.shared.isPlaying || AudioClipPlayer.shared.isLoading
        let engine = self.engine
        await AudioSessionQueue.perform {
            engine.ensurePlaying(preserveClipSession: preserveClip, generation: currentGeneration)
        }
    }

    func stop() {
        timeoutTask?.cancel()
        timeoutTask = nil
        for observer in observers {
            NotificationCenter.default.removeObserver(observer)
        }
        observers.removeAll()
        let wasActive = isActive
        isActive = false
        generation &+= 1
        let stopGeneration = generation
        engine.setGeneration(stopGeneration)
        let shouldDeactivate = wasActive && !AudioClipPlayer.shared.isPlaying && !AudioClipPlayer.shared.isLoading
        let engine = self.engine
        AudioSessionQueue.run {
            engine.stop(deactivateSession: shouldDeactivate, generation: stopGeneration)
        }
    }

    /// Restores silent mixed playback after an inline audio clip pauses or finishes.
    func restoreSessionAfterClip() {
        guard isActive else { return }
        let currentGeneration = generation
        let engine = self.engine
        AudioSessionQueue.run {
            engine.restoreAfterClip(generation: currentGeneration)
        }
    }

    private func scheduleTimeout(onTimeout: (@MainActor () -> Void)?) {
        timeoutTask?.cancel()
        timeoutTask = Task { [weak self] in
            do {
                try await Task.sleep(for: .seconds(Self.maxDuration))
            } catch {
                return
            }
            guard let self, !Task.isCancelled, self.isActive else { return }
            self.stop()
            onTimeout?()
        }
    }

    private func installObservers() {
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
                guard let self, self.isActive, type == .ended else { return }
                self.ensurePlaying()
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
                guard let self, self.isActive else { return }
                if reason == .oldDeviceUnavailable || !self.engine.isPlaying {
                    self.ensurePlaying()
                }
            }
        }

        let mediaReset = center.addObserver(
            forName: AVAudioSession.mediaServicesWereResetNotification,
            object: nil,
            queue: nil
        ) { [weak self] _ in
            Task { @MainActor [weak self] in
                guard let self, self.isActive else { return }
                let currentGeneration = self.generation
                let preserveClip = AudioClipPlayer.shared.isPlaying || AudioClipPlayer.shared.isLoading
                let engine = self.engine
                AudioSessionQueue.run {
                    engine.resetAndRestart(preserveClipSession: preserveClip, generation: currentGeneration)
                }
            }
        }

        observers = [interruption, routeChange, mediaReset]
    }

    /// Runs AVAudioSession XPC, WAV synthesis, and AVAudioPlayer lifecycle solely on `AudioSessionQueue.shared`.
    private final class Engine: @unchecked Sendable {
        /// Non-zero volume paired with a -90 dBFS infrasonic wave keeps CoreAudio rendering without audible output.
        private static let playbackVolume: Float = 0.5
        private let stateLock = NSLock()
        private var player: AVAudioPlayer?
        private var activeGeneration: UInt64 = 0

        var isPlaying: Bool {
            stateLock.lock()
            let playing = player?.isPlaying == true
            stateLock.unlock()
            return playing
        }

        func setGeneration(_ generation: UInt64) {
            stateLock.lock()
            activeGeneration = generation
            stateLock.unlock()
        }

        private func currentGeneration() -> UInt64 {
            stateLock.lock()
            let current = activeGeneration
            stateLock.unlock()
            return current
        }

        func start(preserveClipSession: Bool, generation: UInt64) -> Bool {
            guard currentGeneration() == generation else { return false }
            let session = AVAudioSession.sharedInstance()
            do {
                try configureAndActivateSession(session, preserveClipSession: preserveClipSession)
                let audioPlayer = try makePlayer()
                guard audioPlayer.play() else {
                    if !preserveClipSession && currentGeneration() == generation {
                        try? session.setActive(false)
                    }
                    return false
                }
                stateLock.lock()
                if activeGeneration != generation {
                    stateLock.unlock()
                    audioPlayer.stop()
                    return false
                }
                let previous = player
                player = audioPlayer
                stateLock.unlock()
                previous?.stop()
                return true
            } catch {
                stop(deactivateSession: !preserveClipSession, generation: generation)
                return false
            }
        }

        func ensurePlaying(preserveClipSession: Bool, generation: UInt64) {
            guard currentGeneration() == generation else { return }
            stateLock.lock()
            let existing = player
            stateLock.unlock()
            if let existing, existing.isPlaying { return }
            let session = AVAudioSession.sharedInstance()
            do {
                try configureAndActivateSession(session, preserveClipSession: preserveClipSession)
                if let existing, currentGeneration() == generation, existing.play() {
                    return
                }
                let fresh = try makePlayer()
                if fresh.play() {
                    stateLock.lock()
                    if activeGeneration != generation {
                        stateLock.unlock()
                        fresh.stop()
                        return
                    }
                    player = fresh
                    stateLock.unlock()
                }
            } catch {
                // Keep active state so interruption-end or the next sync tick can resume playback.
            }
        }

        func restoreAfterClip(generation: UInt64) {
            guard currentGeneration() == generation else { return }
            let session = AVAudioSession.sharedInstance()
            do {
                try session.setCategory(.playback, mode: .default, options: [.mixWithOthers])
                try session.setActive(true)
                ensurePlaying(preserveClipSession: false, generation: generation)
            } catch {
                // Keep active state so interruption-end or the next sync tick can recover.
            }
        }

        func resetAndRestart(preserveClipSession: Bool, generation: UInt64) {
            guard currentGeneration() == generation else { return }
            stateLock.lock()
            player = nil
            stateLock.unlock()
            ensurePlaying(preserveClipSession: preserveClipSession, generation: generation)
        }

        func stop(deactivateSession: Bool, generation: UInt64) {
            stateLock.lock()
            let current = player
            player = nil
            let stillCurrent = activeGeneration == generation
            stateLock.unlock()
            current?.stop()
            if deactivateSession && stillCurrent {
                // Mix-with-others never interrupts other apps, so avoid notifying them to resume on deactivation.
                try? AVAudioSession.sharedInstance().setActive(false)
            }
        }

        private func configureAndActivateSession(_ session: AVAudioSession, preserveClipSession: Bool) throws {
            // Keep an active inline audio clip's non-mixing playback session intact while it plays.
            if !preserveClipSession {
                try session.setCategory(.playback, mode: .default, options: [.mixWithOthers])
            }
            try session.setActive(true)
        }

        private func makePlayer() throws -> AVAudioPlayer {
            let audioPlayer = try AVAudioPlayer(data: Self.silentWavData, fileTypeHint: AVFileType.wav.rawValue)
            audioPlayer.numberOfLoops = -1
            audioPlayer.volume = Self.playbackVolume
            audioPlayer.prepareToPlay()
            return audioPlayer
        }

        /// One second of 44.1 kHz, 16-bit, mono infrasonic 10 Hz PCM at 2 LSB amplitude (-84 dBFS raw, -90 dBFS at 0.5 volume).
        /// Non-zero samples prevent iOS from treating the buffer as pure digital silence and suspending the audio assertion.
        private static let silentWavData: Data = {
            let sampleRate: UInt32 = 44_100
            let channels: UInt16 = 1
            let bitsPerSample: UInt16 = 16
            let sampleCount = Int(sampleRate)
            let byteRate: UInt32 = sampleRate * UInt32(channels) * UInt32(bitsPerSample / 8)
            let blockAlign: UInt16 = channels * (bitsPerSample / 8)
            let dataSize: UInt32 = byteRate
            let riffSize: UInt32 = 36 + dataSize

            var data = Data(capacity: Int(44 + dataSize))
            func appendLE<T: FixedWidthInteger>(_ value: T) {
                var le = value.littleEndian
                withUnsafeBytes(of: &le) { data.append(contentsOf: $0) }
            }
            data.append(contentsOf: "RIFF".utf8)
            appendLE(riffSize)
            data.append(contentsOf: "WAVE".utf8)
            data.append(contentsOf: "fmt ".utf8)
            appendLE(UInt32(16))
            appendLE(UInt16(1))
            appendLE(channels)
            appendLE(sampleRate)
            appendLE(byteRate)
            appendLE(blockAlign)
            appendLE(bitsPerSample)
            data.append(contentsOf: "data".utf8)
            appendLE(dataSize)
            // Ten full cycles in one second meet cleanly at zero so looping produces no click.
            let step = (2.0 * Double.pi * 10.0) / Double(sampleCount)
            for i in 0..<sampleCount {
                let sample = Int16((sin(step * Double(i)) * 2.0).rounded())
                appendLE(sample)
            }
            return data
        }()
    }
}
