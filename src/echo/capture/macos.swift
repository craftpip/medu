// Audio-only ScreenCaptureKit bridge. stdout: READY\n followed by 48 kHz stereo S16LE.
import Foundation
import ScreenCaptureKit
import AVFoundation

@available(macOS 13.0, *)
final class AudioCapture: NSObject, SCStreamOutput, SCStreamDelegate {
    var stream: SCStream?
    var ready = false
    let queue = DispatchQueue(label: "medu.echo.audio")

    func start() async throws {
        let content = try await SCShareableContent.excludingDesktopWindows(false, onScreenWindowsOnly: false)
        guard let display = content.displays.first else {
            throw NSError(domain: "Medu Echo", code: 1, userInfo: [NSLocalizedDescriptionKey: "No display available for system audio capture"])
        }
        let args = CommandLine.arguments
        let mode = args.count > 1 ? args[1] : "all"
        let parent = getppid()
        let apps = content.applications.filter {
            mode == "except" ? $0.processID != parent : $0.applicationName == mode
        }
        let filter = mode == "all"
            ? SCContentFilter(display: display, excludingApplications: [], exceptingWindows: [])
            : SCContentFilter(display: display, including: apps, exceptingWindows: [])
        let config = SCStreamConfiguration()
        config.capturesAudio = true
        config.excludesCurrentProcessAudio = false
        config.sampleRate = 48_000
        config.channelCount = 2
        config.width = 2
        config.height = 2
        config.minimumFrameInterval = CMTime(value: 1, timescale: 1)
        let stream = SCStream(filter: filter, configuration: config, delegate: self)
        self.stream = stream
        try stream.addStreamOutput(self, type: .audio, sampleHandlerQueue: queue)
        try await stream.startCapture()
        // Serialize the handshake with sample writes.
        queue.sync {
            FileHandle.standardOutput.write(Data("READY\n".utf8))
            ready = true
        }
    }

    func stream(_ stream: SCStream, didStopWithError error: Error) {
        fail(error.localizedDescription)
    }

    func stream(_ stream: SCStream, didOutputSampleBuffer sample: CMSampleBuffer, of type: SCStreamOutputType) {
        guard ready, type == .audio, sample.isValid,
              let desc = sample.formatDescription else { return }
        let format = AVAudioFormat(cmAudioFormatDescription: desc)
        guard format.sampleRate == 48_000, format.channelCount == 2,
              format.commonFormat == .pcmFormatFloat32 else { return }
        let frames = sample.numSamples
        let storage = UnsafeMutableRawPointer.allocate(byteCount: MemoryLayout<AudioBufferList>.size + MemoryLayout<AudioBuffer>.size, alignment: MemoryLayout<AudioBufferList>.alignment)
        defer { storage.deallocate() }
        let pointer = storage.bindMemory(to: AudioBufferList.self, capacity: 1)
        pointer.pointee.mNumberBuffers = 2
        let list = UnsafeMutableAudioBufferListPointer(pointer)
        var block: CMBlockBuffer?
        let status = CMSampleBufferGetAudioBufferListWithRetainedBlockBuffer(
            sample, bufferListSizeNeededOut: nil, bufferListOut: list.unsafeMutablePointer,
            bufferListSize: MemoryLayout<AudioBufferList>.size + MemoryLayout<AudioBuffer>.size,
            blockBufferAllocator: nil, blockBufferMemoryAllocator: nil,
            flags: 0, blockBufferOut: &block)
        guard status == noErr else { return }
        defer { withExtendedLifetime(block) {} }
        var pcm = [Int16](repeating: 0, count: frames * 2)
        for frame in 0..<frames {
            for channel in 0..<2 {
                let buffer = list[format.isInterleaved ? 0 : channel]
                guard let data = buffer.mData else { return }
                let value = data.assumingMemoryBound(to: Float.self)[format.isInterleaved ? frame * 2 + channel : frame]
                pcm[frame * 2 + channel] = Int16(max(-32768, min(32767, (value.isFinite ? value : 0) * 32768)))
            }
        }
        pcm.withUnsafeBytes { FileHandle.standardOutput.write(Data($0)) }
    }
}

func fail(_ message: String) -> Never {
    FileHandle.standardError.write(Data(("MĒDU Echo: \(message). Allow Screen & System Audio Recording in System Settings → Privacy & Security, then retry.\n").utf8))
    exit(1)
}

@main
struct Main {
    static func main() async {
        guard #available(macOS 13.0, *) else { fail("macOS 13 or later is required") }
        let capture = AudioCapture()
        do {
            try await capture.start()
            // The parent closes stdin when capture is dropped or the app exits.
            _ = await Task.detached { FileHandle.standardInput.readDataToEndOfFile() }.value
            try? await capture.stream?.stopCapture()
            withExtendedLifetime(capture) {}
        } catch { fail(error.localizedDescription) }
    }
}
