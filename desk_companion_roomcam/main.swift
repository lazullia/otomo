import AVFoundation
import CoreImage
import Foundation
import ImageIO
import UniformTypeIdentifiers

setvbuf(stdout, nil, _IOLBF, 0)

func stamp() -> String {
    let f = ISO8601DateFormatter()
    f.formatOptions = [.withInternetDateTime]
    return f.string(from: Date())
}

func say(_ s: String) {
    print("\(stamp()) room-cam \(s)")
}

func scaledSize(w: Int, h: Int, maxW: Int) -> (Int, Int) {
    guard w > 0, h > 0, maxW > 0 else { return (max(1, w), max(1, h)) }
    if w <= maxW { return (w, h) }
    let nw = maxW
    let nh = max(1, Int((Double(h) * Double(maxW) / Double(w)).rounded()))
    return (nw, nh)
}

func framePacket(_ data: Data) -> Data {
    var len = UInt32(data.count).bigEndian
    var out = Data(bytes: &len, count: 4)
    out.append(data)
    return out
}

func selfTest() -> Bool {
    var ok = true
    func check(_ cond: Bool, _ what: String) {
        if !cond {
            say("確かめ失敗: \(what)")
            ok = false
        }
    }
    check(scaledSize(w: 1280, h: 720, maxW: 768) == (768, 432), "1280x720 -> 768x432")
    check(scaledSize(w: 640, h: 480, maxW: 768) == (640, 480), "小さい絵は拡大しない")
    let pkt = framePacket(Data([1, 2, 3]))
    check(pkt.count == 7 && pkt[0] == 0 && pkt[1] == 0 && pkt[2] == 0 && pkt[3] == 3, "4バイト長ヘッダ")
    say(ok ? "確かめ: 通った" : "確かめ: 落ちた")
    return ok
}

func cameras() -> [AVCaptureDevice] {
    var types: [AVCaptureDevice.DeviceType] = [.builtInWideAngleCamera]
    if #available(macOS 14.0, *) {
        types.append(.external)
    } else {
        types.append(.externalUnknown)
    }
    return AVCaptureDevice.DiscoverySession(deviceTypes: types, mediaType: .video, position: .unspecified).devices
}

func pickCamera(want: String?) -> AVCaptureDevice? {
    let all = cameras()
    if let w = want, let found = all.first(where: { $0.localizedName.localizedCaseInsensitiveContains(w) }) {
        return found
    }
    return all.first(where: { $0.deviceType != .builtInWideAngleCamera }) ?? all.first
}

final class OneShotCapture: NSObject, AVCaptureVideoDataOutputSampleBufferDelegate {
    let warmupFrames: Int
    let maxWidth: Int
    let quality: CGFloat
    let ciContext = CIContext(options: nil)
    let sem = DispatchSemaphore(value: 0)
    var seen = 0
    var done = false
    var jpegData: Data?

    init(warmupFrames: Int, maxWidth: Int, quality: CGFloat) {
        self.warmupFrames = warmupFrames
        self.maxWidth = maxWidth
        self.quality = quality
    }

    func captureOutput(_ output: AVCaptureOutput, didOutput sampleBuffer: CMSampleBuffer, from connection: AVCaptureConnection) {
        if done { return }
        seen += 1
        if seen <= warmupFrames { return }
        guard let pb = CMSampleBufferGetImageBuffer(sampleBuffer) else { return }
        let ci = CIImage(cvPixelBuffer: pb)
        let ext = ci.extent
        let w = Int(ext.width)
        let h = Int(ext.height)
        let (nw, _) = scaledSize(w: w, h: h, maxW: maxWidth)
        let scale = w > 0 ? CGFloat(nw) / CGFloat(w) : 1.0
        let scaled = scale < 0.999 ? ci.transformed(by: CGAffineTransform(scaleX: scale, y: scale)) : ci
        guard let cg = ciContext.createCGImage(scaled, from: scaled.extent) else { return }
        let mutable = CFDataCreateMutable(nil, 0)!
        let typeId = UTType.jpeg.identifier as CFString
        guard let dest = CGImageDestinationCreateWithData(mutable, typeId, 1, nil) else { return }
        let props = [kCGImageDestinationLossyCompressionQuality: quality] as CFDictionary
        CGImageDestinationAddImage(dest, cg, props)
        if CGImageDestinationFinalize(dest) {
            jpegData = mutable as Data
        }
        done = true
        sem.signal()
    }
}

func captureOneJpeg(device: AVCaptureDevice, maxWidth: Int, warmup: Int, timeoutSec: Double) -> Data? {
    let session = AVCaptureSession()
    if session.canSetSessionPreset(.hd1280x720) {
        session.sessionPreset = .hd1280x720
    } else {
        session.sessionPreset = .vga640x480
    }
    guard let input = try? AVCaptureDeviceInput(device: device), session.canAddInput(input) else {
        say("カメラを開けない: \(device.localizedName)")
        return nil
    }
    session.addInput(input)
    let output = AVCaptureVideoDataOutput()
    output.alwaysDiscardsLateVideoFrames = true
    // videoSettings はカメラのネイティブ形式に任せる（CIImage がそのまま読める）
    let shot = OneShotCapture(warmupFrames: warmup, maxWidth: maxWidth, quality: 0.78)
    let q = DispatchQueue(label: "room-cam.capture")
    output.setSampleBufferDelegate(shot, queue: q)
    guard session.canAddOutput(output) else {
        say("出力を繋げない")
        return nil
    }
    session.addOutput(output)
    session.startRunning()
    let waitRes = shot.sem.wait(timeout: .now() + timeoutSec)
    session.stopRunning()
    if waitRes == .timedOut {
        say("撮影が時間切れになった（受信フレーム \(shot.seen) 枚）")
        return nil
    }
    return shot.jpegData
}

func writeAll(fd: Int32, data: Data) {
    data.withUnsafeBytes { raw in
        guard let base = raw.baseAddress else { return }
        var sent = 0
        while sent < data.count {
            let n = write(fd, base.advanced(by: sent), data.count - sent)
            if n <= 0 { break }
            sent += n
        }
    }
}

var sockPath = "/tmp/desk-companion-cam.sock"
var maxWidth = 768
var warmup = 4
var want: String?

var it = CommandLine.arguments.dropFirst().makeIterator()
while let a = it.next() {
    switch a {
    case "--self-test":
        exit(selfTest() ? 0 : 1)
    case "--list":
        for d in cameras() { print("\(d.localizedName)\t\(d.uniqueID)") }
        exit(0)
    case "--sock":
        guard let v = it.next(), !v.isEmpty else { say("--sock の値が無い"); exit(2) }
        sockPath = v
    case "--camera":
        want = it.next()
    case "--max-width":
        guard let v = it.next(), let n = Int(v), (160...1920).contains(n) else { say("--max-width は 160〜1920"); exit(2) }
        maxWidth = n
    case "--warmup":
        guard let v = it.next(), let n = Int(v), (0...40).contains(n) else { say("--warmup は 0〜40"); exit(2) }
        warmup = n
    default:
        say("使い方: room-cam [--sock PATH] [--camera NAME] [--max-width N] [--warmup N] | --list | --self-test")
        exit(2)
    }
}

var stopFlag = false
var listenFd: Int32 = -1

func cleanupAndExit(_ code: Int32) -> Never {
    if listenFd >= 0 { close(listenFd) }
    unlink(sockPath)
    exit(code)
}

signal(SIGINT) { _ in stopFlag = true }
signal(SIGTERM) { _ in stopFlag = true }
signal(SIGPIPE, SIG_IGN)

func serveLoop() {
    unlink(sockPath)
    let fd = socket(AF_UNIX, SOCK_STREAM, 0)
    if fd < 0 {
        say("ソケットを作れない")
        exit(1)
    }
    listenFd = fd
    var addr = sockaddr_un()
    addr.sun_family = sa_family_t(AF_UNIX)
    let pathBytes = Array(sockPath.utf8)
    let maxLen = MemoryLayout.size(ofValue: addr.sun_path)
    if pathBytes.count >= maxLen {
        say("ソケットのパスが長すぎる")
        cleanupAndExit(2)
    }
    withUnsafeMutableBytes(of: &addr.sun_path) { raw in
        for i in 0..<pathBytes.count { raw[i] = pathBytes[i] }
        raw[pathBytes.count] = 0
    }
    let bindRes = withUnsafePointer(to: &addr) { ptr in
        ptr.withMemoryRebound(to: sockaddr.self, capacity: 1) { sp in
            bind(fd, sp, socklen_t(MemoryLayout<sockaddr_un>.size))
        }
    }
    if bindRes != 0 {
        say("ソケットを bind できない: \(sockPath)")
        cleanupAndExit(1)
    }
    chmod(sockPath, 0o600)
    if listen(fd, 4) != 0 {
        say("ソケットを listen できない")
        cleanupAndExit(1)
    }
    let devName = pickCamera(want: want)?.localizedName ?? "未接続"
    say("待機開始: \(sockPath)（カメラ: \(devName)、普段はオフ・依頼時のみ 1 枚撮影）")

    var pfd = pollfd(fd: fd, events: Int16(POLLIN), revents: 0)
    while !stopFlag {
        let pr = poll(&pfd, 1, 250)
        if pr <= 0 { continue }
        let client = accept(fd, nil, nil)
        if client < 0 { continue }
        var reqBuf = [UInt8](repeating: 0, count: 64)
        let n = read(client, &reqBuf, reqBuf.count)
        let cmd = n > 0 ? (String(bytes: reqBuf[0..<n], encoding: .utf8) ?? "").trimmingCharacters(in: .whitespacesAndNewlines) : ""
        if cmd == "ping" {
            writeAll(fd: client, data: Data("ok\n".utf8))
            close(client)
            continue
        }
        if cmd == "snap" {
            guard let dev = pickCamera(want: want) else {
                say("カメラが見つからない")
                writeAll(fd: client, data: framePacket(Data()))
                close(client)
                continue
            }
            if let jpeg = captureOneJpeg(device: dev, maxWidth: maxWidth, warmup: warmup, timeoutSec: 6.0) {
                say("撮影完了（\(jpeg.count) バイト、保存なし）")
                writeAll(fd: client, data: framePacket(jpeg))
            } else {
                writeAll(fd: client, data: framePacket(Data()))
            }
        }
        close(client)
    }
    say("終了する")
    cleanupAndExit(0)
}

func launchServer() {
    DispatchQueue.global(qos: .userInitiated).async {
        serveLoop()
    }
}

switch AVCaptureDevice.authorizationStatus(for: .video) {
case .authorized:
    launchServer()
    RunLoop.main.run()
case .notDetermined:
    say("カメラの許可を確認中（Mac の画面で許可を押してください）")
    AVCaptureDevice.requestAccess(for: .video) { ok in
        if !ok {
            say("カメラの許可がもらえなかった")
            exit(1)
        }
        launchServer()
    }
    RunLoop.main.run()
default:
    say("カメラの許可が無い（システム設定 → プライバシーとセキュリティ → カメラ で RoomCam をオンに）")
    exit(1)
}
