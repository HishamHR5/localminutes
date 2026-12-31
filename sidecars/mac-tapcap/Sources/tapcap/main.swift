// tapcap: records the audio output of a set of processes with a Core Audio
// process tap (macOS 14.2+). Part of LocalMinutes.
//
//   tapcap list
//       Prints the Core Audio process objects as one JSON array on stdout.
//   tapcap record --pids 714,720 [--rate 16000] [--out -|<file.wav>]
//       Records the mixed output of the given processes as 16-bit mono PCM.
//       `--out -` (default) writes raw s16le samples to stdout.
//   tapcap icon --pid 714
//       Prints the icon of the app that owns the process as a PNG (128 px, base64).
//
// Events and errors go to stderr as one JSON object per line.
// The tap does not mute the tapped processes.
//
// Exit codes: 0 stopped by SIGINT/SIGTERM, 1 error, 2 usage error,
// 3 none of the PIDs has a Core Audio process object,
// 4 the default output device changed (start again), 5 output closed.

import AVFoundation
import AppKit
import CoreAudio
import Darwin
import Foundation

// MARK: - Events

let stderrLock = NSLock()

func emit(_ event: String, _ fields: [String: Any] = [:]) {
    var obj = fields
    obj["event"] = event
    guard var data = try? JSONSerialization.data(withJSONObject: obj, options: [.sortedKeys]) else { return }
    data.append(0x0A)
    stderrLock.lock()
    data.withUnsafeBytes { _ = Darwin.write(STDERR_FILENO, $0.baseAddress, $0.count) }
    stderrLock.unlock()
}

func fail(_ code: Int32, _ message: String, _ status: OSStatus? = nil) -> Never {
    var fields: [String: Any] = ["message": message, "exit_code": Int(code)]
    if let s = status { fields["osstatus"] = Int(s) }
    emit("error", fields)
    exit(code)
}

// MARK: - Core Audio property helpers

func address(_ selector: AudioObjectPropertySelector,
             _ scope: AudioObjectPropertyScope = kAudioObjectPropertyScopeGlobal) -> AudioObjectPropertyAddress {
    AudioObjectPropertyAddress(mSelector: selector, mScope: scope, mElement: kAudioObjectPropertyElementMain)
}

let systemObject = AudioObjectID(kAudioObjectSystemObject)

func readValue<T>(_ object: AudioObjectID, _ selector: AudioObjectPropertySelector, _ initial: T) -> T? {
    var addr = address(selector)
    var size = UInt32(MemoryLayout<T>.size)
    var value = initial
    let status = withUnsafeMutablePointer(to: &value) {
        AudioObjectGetPropertyData(object, &addr, 0, nil, &size, $0)
    }
    return status == noErr ? value : nil
}

func readString(_ object: AudioObjectID, _ selector: AudioObjectPropertySelector) -> String? {
    var addr = address(selector)
    var size = UInt32(MemoryLayout<Unmanaged<CFString>?>.size)
    var value: Unmanaged<CFString>?
    let status = AudioObjectGetPropertyData(object, &addr, 0, nil, &size, &value)
    guard status == noErr, let v = value else { return nil }
    return v.takeRetainedValue() as String
}

func readObjectList(_ object: AudioObjectID, _ selector: AudioObjectPropertySelector) -> [AudioObjectID] {
    var addr = address(selector)
    var size: UInt32 = 0
    guard AudioObjectGetPropertyDataSize(object, &addr, 0, nil, &size) == noErr, size > 0 else { return [] }
    var list = [AudioObjectID](repeating: 0, count: Int(size) / MemoryLayout<AudioObjectID>.size)
    guard AudioObjectGetPropertyData(object, &addr, 0, nil, &size, &list) == noErr else { return [] }
    return list
}

func processObject(forPID pid: pid_t) -> AudioObjectID? {
    var addr = address(kAudioHardwarePropertyTranslatePIDToProcessObject)
    var qualifier = pid
    var object = AudioObjectID(kAudioObjectUnknown)
    var size = UInt32(MemoryLayout<AudioObjectID>.size)
    let status = AudioObjectGetPropertyData(systemObject, &addr, UInt32(MemoryLayout<pid_t>.size), &qualifier,
                                            &size, &object)
    return (status == noErr && object != kAudioObjectUnknown) ? object : nil
}

func executablePath(_ pid: pid_t) -> String? {
    var buffer = [CChar](repeating: 0, count: 4096)
    let n = proc_pidpath(pid, &buffer, UInt32(buffer.count))
    return n > 0 ? String(cString: buffer) : nil
}

func isRunningOutput(_ object: AudioObjectID) -> Bool {
    (readValue(object, kAudioProcessPropertyIsRunningOutput, UInt32(0)) ?? 0) != 0
}

func defaultOutputDevice() -> AudioDeviceID? {
    let id = readValue(systemObject, kAudioHardwarePropertyDefaultOutputDevice, AudioDeviceID(kAudioObjectUnknown))
    return (id == nil || id == kAudioObjectUnknown) ? nil : id
}

// MARK: - list

func listProcesses() {
    var result: [[String: Any]] = []
    for object in readObjectList(systemObject, kAudioHardwarePropertyProcessObjectList) {
        let pid = readValue(object, kAudioProcessPropertyPID, pid_t(-1)) ?? -1
        var entry: [String: Any] = [
            "object_id": Int(object),
            "pid": Int(pid),
            "bundle_id": readString(object, kAudioProcessPropertyBundleID) ?? "",
            "running_input": (readValue(object, kAudioProcessPropertyIsRunningInput, UInt32(0)) ?? 0) != 0,
            "running_output": isRunningOutput(object),
        ]
        if pid > 0, let path = executablePath(pid) { entry["path"] = path }
        result.append(entry)
    }
    let data = (try? JSONSerialization.data(withJSONObject: result, options: [.sortedKeys])) ?? Data("[]".utf8)
    FileHandle.standardOutput.write(data)
    FileHandle.standardOutput.write(Data("\n".utf8))
}

// MARK: - icon

/// The outermost `.app` folder: helper processes sit inside the app of their parent.
func appBundlePath(_ executable: String) -> String? {
    guard let end = executable.range(of: ".app/") else { return nil }
    return String(executable[..<end.lowerBound]) + ".app"
}

func printIcon(_ args: [String]) {
    guard args.count == 2, args[0] == "--pid", let pid = pid_t(args[1]), pid > 0 else { usage() }
    guard let path = executablePath(pid), let app = appBundlePath(path) else {
        fail(1, "process \(pid) is not part of an app")
    }
    let icon = NSWorkspace.shared.icon(forFile: app)
    let side = 128
    guard let bitmap = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: side, pixelsHigh: side, bitsPerSample: 8,
                                        samplesPerPixel: 4, hasAlpha: true, isPlanar: false,
                                        colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0),
          let context = NSGraphicsContext(bitmapImageRep: bitmap)
    else { fail(1, "cannot draw the icon") }
    NSGraphicsContext.current = context
    context.imageInterpolation = .high
    icon.draw(in: NSRect(x: 0, y: 0, width: side, height: side))
    context.flushGraphics()
    guard let png = bitmap.representation(using: .png, properties: [:]) else { fail(1, "cannot write the icon") }
    print(png.base64EncodedString())
}

// MARK: - Output sinks

protocol Sink: AnyObject {
    /// Returns false when the output is closed.
    func write(_ samples: UnsafeBufferPointer<Int16>) -> Bool
    func close()
}

final class StdoutSink: Sink {
    func write(_ samples: UnsafeBufferPointer<Int16>) -> Bool {
        guard let base = samples.baseAddress else { return true }
        var raw = UnsafeRawPointer(base)
        var left = samples.count * MemoryLayout<Int16>.size
        while left > 0 {
            let n = Darwin.write(STDOUT_FILENO, raw, left)
            if n < 0 {
                if errno == EINTR { continue }
                return false
            }
            left -= n
            raw += n
        }
        return true
    }

    func close() {}
}

/// 16-bit mono WAV file. The header sizes are written on close.
final class WavSink: Sink {
    let handle: FileHandle
    let rate: UInt32
    var dataBytes: UInt32 = 0

    init(path: String, rate: UInt32) throws {
        guard FileManager.default.createFile(atPath: path, contents: nil) else {
            throw NSError(domain: "tapcap", code: 1, userInfo: [NSLocalizedDescriptionKey: "cannot create \(path)"])
        }
        handle = try FileHandle(forWritingTo: URL(fileURLWithPath: path))
        self.rate = rate
        try handle.write(contentsOf: header(dataBytes: 0))
    }

    func header(dataBytes: UInt32) -> Data {
        var d = Data()
        func u32(_ v: UInt32) { withUnsafeBytes(of: v.littleEndian) { d.append(contentsOf: $0) } }
        func u16(_ v: UInt16) { withUnsafeBytes(of: v.littleEndian) { d.append(contentsOf: $0) } }
        d.append(contentsOf: Array("RIFF".utf8)); u32(36 + dataBytes)
        d.append(contentsOf: Array("WAVEfmt ".utf8)); u32(16); u16(1); u16(1)
        u32(rate); u32(rate * 2); u16(2); u16(16)
        d.append(contentsOf: Array("data".utf8)); u32(dataBytes)
        return d
    }

    func write(_ samples: UnsafeBufferPointer<Int16>) -> Bool {
        do {
            try handle.write(contentsOf: Data(buffer: samples))
            dataBytes += UInt32(samples.count * 2)
            return true
        } catch {
            return false
        }
    }

    func close() {
        try? handle.seek(toOffset: 0)
        try? handle.write(contentsOf: header(dataBytes: dataBytes))
        try? handle.close()
    }
}

// MARK: - Recorder

final class Recorder {
    let objects: [AudioObjectID]
    let sink: Sink
    let outFormat: AVAudioFormat
    let queue = DispatchQueue(label: "dev.localminutes.tapcap.io")

    var tapID = AudioObjectID(kAudioObjectUnknown)
    var aggregateID = AudioObjectID(kAudioObjectUnknown)
    var procID: AudioDeviceIOProcID?
    var inFormat: AVAudioFormat?
    var converter: AVAudioConverter?
    var stopped = false

    // Silence check (permission problem): state is touched only on `queue`.
    var lastSoundAt = Date()
    var lastWarningAt: Date?
    var framesOut: UInt64 = 0

    init(objects: [AudioObjectID], rate: Double, sink: Sink) {
        self.objects = objects
        self.sink = sink
        outFormat = AVAudioFormat(commonFormat: .pcmFormatInt16, sampleRate: rate, channels: 1, interleaved: true)!
    }

    func start() {
        // 1. The tap: a mono mix of the processes. Playback stays unmuted.
        let description = CATapDescription(monoMixdownOfProcesses: objects)
        description.uuid = UUID()
        description.name = "LocalMinutes"
        description.muteBehavior = .unmuted
        description.isPrivate = true
        var status = AudioHardwareCreateProcessTap(description, &tapID)
        guard status == noErr else { fail(1, "AudioHardwareCreateProcessTap failed", status) }

        guard var asbd = readValue(tapID, kAudioTapPropertyFormat, AudioStreamBasicDescription()),
              let format = AVAudioFormat(streamDescription: &asbd)
        else { cleanUp(); fail(1, "cannot read the tap format") }
        inFormat = format

        // 2. A private aggregate device that contains the tap. The default
        //    output device is the clock source.
        guard let outputDevice = defaultOutputDevice(),
              let outputUID = readString(outputDevice, kAudioDevicePropertyDeviceUID)
        else { cleanUp(); fail(1, "no default output device") }
        let aggregate: [String: Any] = [
            kAudioAggregateDeviceNameKey: "LocalMinutes tap",
            kAudioAggregateDeviceUIDKey: "dev.localminutes.tapcap.\(UUID().uuidString)",
            kAudioAggregateDeviceMainSubDeviceKey: outputUID,
            kAudioAggregateDeviceIsPrivateKey: true,
            kAudioAggregateDeviceIsStackedKey: false,
            kAudioAggregateDeviceTapAutoStartKey: true,
            kAudioAggregateDeviceSubDeviceListKey: [[kAudioSubDeviceUIDKey: outputUID]],
            kAudioAggregateDeviceTapListKey: [[
                kAudioSubTapDriftCompensationKey: true,
                kAudioSubTapUIDKey: description.uuid.uuidString,
            ]],
        ]
        status = AudioHardwareCreateAggregateDevice(aggregate as CFDictionary, &aggregateID)
        guard status == noErr else { cleanUp(); fail(1, "AudioHardwareCreateAggregateDevice failed", status) }

        // 3. Convert to 16-bit mono at the target rate.
        guard let conv = AVAudioConverter(from: format, to: outFormat) else {
            cleanUp(); fail(1, "cannot convert \(format) to \(outFormat)")
        }
        conv.downmix = true
        converter = conv

        status = AudioDeviceCreateIOProcIDWithBlock(&procID, aggregateID, queue) { [weak self] _, input, _, _, _ in
            self?.process(input)
        }
        guard status == noErr else { cleanUp(); fail(1, "AudioDeviceCreateIOProcIDWithBlock failed", status) }
        status = AudioDeviceStart(aggregateID, procID)
        guard status == noErr else { cleanUp(); fail(1, "AudioDeviceStart failed", status) }

        watchOutputDevice()
        watchSilence()
        emit("started", [
            "objects": objects.map { Int($0) },
            "tap_rate": format.sampleRate,
            "tap_channels": Int(format.channelCount),
            "out_rate": outFormat.sampleRate,
            "output_device": outputUID,
        ])
    }

    /// Runs on `queue` for each tap buffer.
    func process(_ input: UnsafePointer<AudioBufferList>) {
        guard !stopped, let inFormat, let converter,
              let inBuffer = AVAudioPCMBuffer(pcmFormat: inFormat, bufferListNoCopy: input, deallocator: nil),
              inBuffer.frameLength > 0
        else { return }

        if hasSound(inBuffer) { lastSoundAt = Date() }

        let ratio = outFormat.sampleRate / inFormat.sampleRate
        let capacity = AVAudioFrameCount(Double(inBuffer.frameLength) * ratio) + 64
        guard let outBuffer = AVAudioPCMBuffer(pcmFormat: outFormat, frameCapacity: capacity) else { return }
        var given = false
        var error: NSError?
        let status = converter.convert(to: outBuffer, error: &error) { _, inputStatus in
            if given {
                inputStatus.pointee = .noDataNow
                return nil
            }
            given = true
            inputStatus.pointee = .haveData
            return inBuffer
        }
        if status == .error {
            emit("warning", ["message": "conversion failed: \(error?.localizedDescription ?? "unknown")"])
            return
        }
        guard outBuffer.frameLength > 0, let channel = outBuffer.int16ChannelData else { return }
        framesOut += UInt64(outBuffer.frameLength)
        if !sink.write(UnsafeBufferPointer(start: channel[0], count: Int(outBuffer.frameLength))) {
            stop(reason: "output closed")
            exit(5)
        }
    }

    func hasSound(_ buffer: AVAudioPCMBuffer) -> Bool {
        let frames = Int(buffer.frameLength)
        if let f = buffer.floatChannelData {
            for c in 0..<Int(buffer.format.channelCount) {
                for i in 0..<frames where abs(f[c][i]) > 1e-4 { return true }
            }
            return false
        }
        return true // Unknown sample format: do not warn.
    }

    /// The tap returns silence (not an error) when the user has not allowed
    /// audio capture. Warn when a tapped process plays audio but the tap is silent.
    func watchSilence() {
        let timer = DispatchSource.makeTimerSource(queue: queue)
        timer.schedule(deadline: .now() + 2, repeating: 2)
        timer.setEventHandler { [weak self] in
            guard let self, !self.stopped else { return }
            let playing = self.objects.contains(where: isRunningOutput)
            if !playing { self.lastSoundAt = Date(); return }
            let silentFor = Date().timeIntervalSince(self.lastSoundAt)
            let warnedRecently = self.lastWarningAt.map { Date().timeIntervalSince($0) < 60 } ?? false
            if silentFor >= 10 && !warnedRecently {
                self.lastWarningAt = Date()
                emit("silence_while_playing", ["seconds": Int(silentFor)])
            }
        }
        timer.resume()
        silenceTimer = timer
    }
    var silenceTimer: DispatchSourceTimer?

    /// The aggregate device uses the default output device as clock. When the
    /// user changes the output device, exit with code 4 so the caller starts again.
    func watchOutputDevice() {
        var addr = address(kAudioHardwarePropertyDefaultOutputDevice)
        AudioObjectAddPropertyListenerBlock(systemObject, &addr, queue) { [weak self] _, _ in
            guard let self, !self.stopped else { return }
            emit("output_device_changed")
            self.stop(reason: "output device changed")
            exit(4)
        }
    }

    func stop(reason: String) {
        if stopped { return }
        stopped = true
        cleanUp()
        sink.close()
        emit("stopped", ["reason": reason, "frames": Int(framesOut)])
    }

    func cleanUp() {
        if aggregateID != kAudioObjectUnknown {
            if let procID {
                AudioDeviceStop(aggregateID, procID)
                AudioDeviceDestroyIOProcID(aggregateID, procID)
            }
            AudioHardwareDestroyAggregateDevice(aggregateID)
            aggregateID = AudioObjectID(kAudioObjectUnknown)
        }
        if tapID != kAudioObjectUnknown {
            AudioHardwareDestroyProcessTap(tapID)
            tapID = AudioObjectID(kAudioObjectUnknown)
        }
    }
}

// MARK: - Main

func usage() -> Never {
    let text = """
    usage: tapcap list
           tapcap record --pids <pid,pid,...> [--rate <hz>] [--out -|<file.wav>]

    """
    FileHandle.standardError.write(Data(text.utf8))
    exit(2)
}

var signalSources: [DispatchSourceSignal] = []
var processSources: [DispatchSourceProcess] = []

func record(_ args: [String]) {
    var pids: [pid_t] = []
    var rate = 16_000.0
    var out = "-"
    var i = 0
    while i < args.count {
        let key = args[i]
        guard i + 1 < args.count else { usage() }
        let value = args[i + 1]
        switch key {
        case "--pids": pids = value.split(separator: ",").compactMap { pid_t($0.trimmingCharacters(in: .whitespaces)) }
        case "--rate": rate = Double(value) ?? 0
        case "--out": out = value
        default: usage()
        }
        i += 2
    }
    guard !pids.isEmpty, rate >= 8_000, rate <= 48_000 else { usage() }

    let objects = pids.compactMap(processObject(forPID:))
    guard !objects.isEmpty else {
        fail(3, "none of the PIDs has a Core Audio process object (the app has not used audio yet)")
    }

    let sink: Sink
    if out == "-" {
        sink = StdoutSink()
    } else {
        do { sink = try WavSink(path: out, rate: UInt32(rate)) } catch { fail(1, "\(error.localizedDescription)") }
    }

    let recorder = Recorder(objects: objects, rate: rate, sink: sink)
    signal(SIGPIPE, SIG_IGN)
    for sig in [SIGINT, SIGTERM] {
        signal(sig, SIG_IGN)
        let source = DispatchSource.makeSignalSource(signal: sig, queue: recorder.queue)
        source.setEventHandler {
            recorder.stop(reason: sig == SIGINT ? "SIGINT" : "SIGTERM")
            exit(0)
        }
        source.resume()
        signalSources.append(source)
    }
    // Stop when the parent process ends (for example, after a crash), also
    // while no audio flows and no write can fail.
    let parent = getppid()
    let parentWatch = DispatchSource.makeProcessSource(identifier: parent, eventMask: .exit, queue: recorder.queue)
    parentWatch.setEventHandler {
        recorder.stop(reason: "parent process ended")
        exit(0)
    }
    parentWatch.resume()
    processSources.append(parentWatch)

    recorder.queue.sync { recorder.start() }
    dispatchMain()
}

let arguments = Array(CommandLine.arguments.dropFirst())
switch arguments.first {
case "list": listProcesses()
case "record": record(Array(arguments.dropFirst()))
case "icon": printIcon(Array(arguments.dropFirst()))
default: usage()
}
