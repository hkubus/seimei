import AVFoundation
import Foundation

/// Optional silent mixed audio keep-alive so SSE can update the Dynamic Island while backgrounded.
/// Never touches MPNowPlayingInfoCenter and mixes with other audio so music apps keep playing.
@MainActor
final class BackgroundKeepAlive {
    static let maxDuration: TimeInterval = 60 * 60

    private(set) var isActive = false
    private var player: AVAudioPlayer?
    private var timeoutTask: Task<Void, Never>?
    private var interruptionObserver: NSObjectProtocol?

    func start(onTimeout: (@MainActor () -> Void)? = nil) {
        guard !isActive else { return }
        let session = AVAudioSession.sharedInstance()
        do {
            try session.setCategory(.playback, mode: .default, options: [.mixWithOthers])
            try session.setActive(true)
            let audioPlayer = try AVAudioPlayer(data: Self.silentWavData, fileTypeHint: AVFileType.wav.rawValue)
            audioPlayer.numberOfLoops = -1
            audioPlayer.volume = 0
            audioPlayer.prepareToPlay()
            guard audioPlayer.play() else {
                try? session.setActive(false, options: [.notifyOthersOnDeactivation])
                return
            }
            player = audioPlayer
            isActive = true
            observeInterruptions()
            scheduleTimeout(onTimeout: onTimeout)
        } catch {
            stop()
        }
    }

    func stop() {
        timeoutTask?.cancel()
        timeoutTask = nil
        if let observer = interruptionObserver {
            NotificationCenter.default.removeObserver(observer)
            interruptionObserver = nil
        }
        player?.stop()
        player = nil
        let wasActive = isActive
        isActive = false
        if wasActive {
            try? AVAudioSession.sharedInstance().setActive(false, options: [.notifyOthersOnDeactivation])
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

    private func observeInterruptions() {
        interruptionObserver = NotificationCenter.default.addObserver(
            forName: AVAudioSession.interruptionNotification,
            object: AVAudioSession.sharedInstance(),
            queue: nil
        ) { [weak self] notification in
            let rawType = notification.userInfo?[AVAudioSessionInterruptionTypeKey] as? UInt
            let type = rawType.flatMap(AVAudioSession.InterruptionType.init(rawValue:))
            Task { @MainActor [weak self] in
                guard let self, self.isActive, type == .ended else { return }
                try? AVAudioSession.sharedInstance().setActive(true)
                self.player?.play()
            }
        }
    }

    /// One second of 8 kHz, 16-bit, mono silent PCM wrapped in a minimal WAV header.
    private static let silentWavData: Data = {
        let sampleRate: UInt32 = 8_000
        let channels: UInt16 = 1
        let bitsPerSample: UInt16 = 16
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
        data.append(Data(count: Int(dataSize)))
        return data
    }()
}
