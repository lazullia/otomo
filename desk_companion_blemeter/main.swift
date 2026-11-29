// ble-meter: SwitchBot の CO2 センサー（Meter Pro CO2）の電波（BLE の広告）を Mac で読み、HA にセンサーとして書く。
// HA の SwitchBot クラウド連携が気温・湿度・電池を 0 にする（2026-11-22）ので、Mac の Bluetooth で直に読む。
// 広告を聞くだけ（つながない・書き込まない）。HA へは REST の POST /api/states/<entity>。トークンはファイルから読み、記録に出さない。
// 使い方（docs/ble-meter.md）:
//   ble-meter --config FILE        常駐（数分ごとに HA へ書く）
//   ble-meter --check-config FILE  設定を読むだけ
//   ble-meter --scan [秒]          近くの SwitchBot の温湿度計を探して出す（HA には書かない。mac を調べる用）
//   ble-meter --self-test          読み方の確かめ
import CoreBluetooth
import Foundation

setvbuf(stdout, nil, _IOLBF, 0)

func stamp() -> String {
    let f = ISO8601DateFormatter()
    f.formatOptions = [.withInternetDateTime]
    return f.string(from: Date())
}

func say(_ s: String) {
    print("\(stamp()) ble-meter \(s)")
}

// MARK: - 読み方

struct Reading: Equatable {
    var mac: String
    var model: Character
    var tempC: Double
    var humidity: Int
    var co2: Int?
    var battery: Int?
}

/// 広告の中身（会社の番号 0x0969 の後ろ。CoreBluetooth の生の値は先頭 2 バイトが会社の番号）と、
/// サービスデータ（UUID FD3D）から読む。読み方は HA の公式 SwitchBot 連携（pyswitchbot の adv_parsers/meter.py）と同じ。
/// Meter Pro CO2（形式 '5'）だけ読む（ほかの形式は並びが違うことがある）
func parse(manufacturer raw: [UInt8], service: [UInt8]?) -> Reading? {
    guard raw.count >= 2, raw[0] == 0x69, raw[1] == 0x09 else { return nil }
    let m = Array(raw[2...])
    guard m.count >= 15, let sd = service, sd.count >= 3 else { return nil }
    let model = Character(UnicodeScalar(sd[0] & 0x7f))
    guard model == "5" else { return nil }
    let mac = m[0..<6].map { String(format: "%02X", $0) }.joined(separator: ":")
    let sign: Double = (m[9] & 0x80) != 0 ? 1 : -1
    let t = sign * (Double(m[9] & 0x7f) + Double(m[8] & 0x0f) / 10)
    let h = Int(m[10] & 0x7f)
    let c = Int(m[13]) << 8 | Int(m[14])
    return Reading(mac: mac, model: model, tempC: t, humidity: h, co2: c, battery: Int(sd[2] & 0x7f))
}

func hexBytes(_ s: String) -> [UInt8] {
    var out: [UInt8] = []
    var i = s.startIndex
    while i < s.endIndex, let j = s.index(i, offsetBy: 2, limitedBy: s.endIndex) {
        out.append(UInt8(s[i..<j], radix: 16) ?? 0)
        i = j
    }
    return out
}

func normMac(_ s: String) -> String {
    let h = s.uppercased().filter { $0.isHexDigit }
    guard h.count == 12 else { return "" }
    return stride(from: 0, to: 12, by: 2).map { i -> String in
        let a = h.index(h.startIndex, offsetBy: i)
        return String(h[a..<h.index(a, offsetBy: 2)])
    }.joined(separator: ":")
}

func fmt1(_ v: Double) -> String {
    let r = (v * 10).rounded() / 10
    return r == r.rounded() ? String(format: "%.0f", r) : String(format: "%.1f", r)
}

// MARK: - 設定

struct Msg: Error { let s: String }

struct Config {
    var enabled = false
    var mac = ""
    var haURL = "http://127.0.0.1:8123"
    var tokenFile = ""
    var prefix = "sensor.desk_meter"
    var name = "机の温湿度計"
    var everyS = 300.0
    var changeS = 60.0
    var lostS = 1800.0
}

func parseConfig(_ text: String) -> Result<Config, Msg> {
    guard let d = text.data(using: .utf8),
        let o = try? JSONSerialization.jsonObject(with: d) as? [String: Any]
    else { return .failure(Msg(s: "JSON の形でない")) }
    var c = Config()
    for (k, v) in o {
        if k.hasPrefix("_") { continue }
        switch k {
        case "enabled":
            guard let b = v as? Bool else { return .failure(Msg(s: "enabled は true / false")) }
            c.enabled = b
        case "mac":
            guard let s = v as? String, !normMac(s).isEmpty else { return .failure(Msg(s: "mac は 12 桁の 16 進（B0:E9:… の形）")) }
            c.mac = normMac(s)
        case "ha_url":
            guard let s = v as? String, s.hasPrefix("http://") || s.hasPrefix("https://") else { return .failure(Msg(s: "ha_url は http(s)://")) }
            c.haURL = s.hasSuffix("/") ? String(s.dropLast()) : s
        case "token_file":
            guard let s = v as? String, s.hasPrefix("/") else { return .failure(Msg(s: "token_file は / で始まる道")) }
            c.tokenFile = s
        case "entity_prefix":
            guard let s = v as? String, s.hasPrefix("sensor."), s.count > 7,
                s.dropFirst(7).allSatisfy({ $0.isLowercase || $0.isNumber || $0 == "_" })
            else { return .failure(Msg(s: "entity_prefix は sensor. の後が小文字・数字・_")) }
            c.prefix = s
        case "name":
            guard let s = v as? String, !s.isEmpty else { return .failure(Msg(s: "name が空")) }
            c.name = s
        case "every_s", "change_s", "lost_s":
            guard let n = v as? Double ?? (v as? Int).map(Double.init), n >= 10, n <= 86400 else {
                return .failure(Msg(s: "\(k) は 10〜86400 秒"))
            }
            if k == "every_s" { c.everyS = n } else if k == "change_s" { c.changeS = n } else { c.lostS = n }
        default:
            return .failure(Msg(s: "知らない鍵 \(k)"))
        }
    }
    if c.mac.isEmpty { return .failure(Msg(s: "mac が要る（ble-meter --scan で調べる）")) }
    if c.tokenFile.isEmpty { return .failure(Msg(s: "token_file が要る")) }
    return .success(c)
}

/// HA に書くもの（entity, 値, 属性）
func entities(_ r: Reading, _ c: Config) -> [(String, String, [String: String])] {
    var out: [(String, String, [String: String])] = [
        ("\(c.prefix)_temperature", fmt1(r.tempC), ["unit_of_measurement": "°C", "device_class": "temperature", "friendly_name": "\(c.name) 温度"]),
        ("\(c.prefix)_humidity", "\(r.humidity)", ["unit_of_measurement": "%", "device_class": "humidity", "friendly_name": "\(c.name) 湿度"]),
    ]
    if let co2 = r.co2 {
        out.append(("\(c.prefix)_carbon_dioxide", "\(co2)", ["unit_of_measurement": "ppm", "device_class": "carbon_dioxide", "friendly_name": "\(c.name) 二酸化炭素"]))
    }
    if let b = r.battery {
        out.append(("\(c.prefix)_battery", "\(b)", ["unit_of_measurement": "%", "device_class": "battery", "friendly_name": "\(c.name) 電池"]))
    }
    return out
}

/// 書くか: 初めて・前に書いてから every_s・値が変わって change_s
func due(last: (Date, Reading)?, now: Date, r: Reading, c: Config) -> Bool {
    guard let (at, prev) = last else { return true }
    let gap = now.timeIntervalSince(at)
    return gap >= c.everyS || (prev != r && gap >= c.changeS)
}

// MARK: - HA へ

func post(_ c: Config, token: String, entity: String, state: String, attrs: [String: String]) -> String {
    guard let url = URL(string: "\(c.haURL)/api/states/\(entity)") else { return "URL が作れない" }
    var rq = URLRequest(url: url, timeoutInterval: 10)
    rq.httpMethod = "POST"
    rq.setValue("Bearer \(token)", forHTTPHeaderField: "Authorization")
    rq.setValue("application/json", forHTTPHeaderField: "Content-Type")
    rq.httpBody = try? JSONSerialization.data(withJSONObject: ["state": state, "attributes": attrs.merging(["state_class": "measurement"]) { a, _ in a }])
    let sem = DispatchSemaphore(value: 0)
    var res = "答えが無い"
    URLSession.shared.dataTask(with: rq) { _, resp, err in
        if let h = resp as? HTTPURLResponse {
            res = (200..<300).contains(h.statusCode) ? "ok" : "HTTP \(h.statusCode)"
        } else if let e = err as? URLError {
            res = "つながらない（\(e.code.rawValue)）"
        }
        sem.signal()
    }.resume()
    _ = sem.wait(timeout: .now() + 12)
    return res
}

// MARK: - 聞く

final class Listener: NSObject, CBCentralManagerDelegate {
    let cfg: Config?
    let token: String
    let scanOnly: Bool
    var found: [String: Reading] = [:]
    var last: (Date, Reading)?
    var lastSeen = Date()
    var lostSaid = false
    var central: CBCentralManager!
    let q = DispatchQueue(label: "ble-meter")

    init(cfg: Config?, token: String, scanOnly: Bool) {
        self.cfg = cfg
        self.token = token
        self.scanOnly = scanOnly
        super.init()
        central = CBCentralManager(delegate: self, queue: q)
        if !scanOnly {
            let t = DispatchSource.makeTimerSource(queue: q)
            t.schedule(deadline: .now() + 60, repeating: 60)
            t.setEventHandler { [weak self] in self?.checkLost() }
            t.resume()
            timer = t
        }
    }
    var timer: DispatchSourceTimer?

    func centralManagerDidUpdateState(_ c: CBCentralManager) {
        switch c.state {
        case .poweredOn:
            say("聞き始める")
            c.scanForPeripherals(withServices: nil, options: [CBCentralManagerScanOptionAllowDuplicatesKey: true])
        case .unauthorized:
            say("Bluetooth の許可が無い（システム設定 → プライバシーとセキュリティ → Bluetooth で BleMeter を許可）")
            exit(3)
        case .poweredOff:
            say("Bluetooth が切れている")
        case .unsupported:
            say("この Mac は Bluetooth LE を使えない")
            exit(3)
        default:
            break
        }
    }

    func centralManager(_ c: CBCentralManager, didDiscover p: CBPeripheral, advertisementData a: [String: Any], rssi: NSNumber) {
        guard let md = a[CBAdvertisementDataManufacturerDataKey] as? Data else { return }
        let sdAll = a[CBAdvertisementDataServiceDataKey] as? [CBUUID: Data]
        let sd = sdAll?[CBUUID(string: "FD3D")].map { [UInt8]($0) }
        guard let r = parse(manufacturer: [UInt8](md), service: sd) else { return }
        if scanOnly {
            if found[r.mac] == nil {
                say("見つけた: mac \(r.mac)（形式 \(r.model)、電波 \(rssi) dBm）気温 \(fmt1(r.tempC))℃ 湿度 \(r.humidity)% CO2 \(r.co2.map(String.init) ?? "-")ppm 電池 \(r.battery.map(String.init) ?? "-")%")
            }
            found[r.mac] = r
            return
        }
        guard let cfg, r.mac == cfg.mac else { return }
        let now = Date()
        lastSeen = now
        if lostSaid {
            lostSaid = false
            say("また見えた")
        }
        guard due(last: last, now: now, r: r, c: cfg) else { return }
        last = (now, r)
        var res: [String] = []
        for (e, v, at) in entities(r, cfg) {
            res.append("\(e.dropFirst(cfg.prefix.count + 1))=\(v) \(post(cfg, token: token, entity: e, state: v, attrs: at))")
        }
        say("書いた: \(res.joined(separator: "、"))（電波 \(rssi) dBm）")
    }

    func checkLost() {
        guard let cfg, !lostSaid, Date().timeIntervalSince(lastSeen) > cfg.lostS else { return }
        lostSaid = true
        say("\(Int(cfg.lostS / 60)) 分見えていない（HA の値は古いまま。ha-bridge は 6 時間より古い値を使わない）")
    }
}

// MARK: - 確かめ

func selfTest() -> Bool {
    var ok = true
    func check(_ c: Bool, _ what: String) {
        if !c { print("NG: \(what)"); ok = false }
    }
    // 2026-11-22 に実機から読んだ広告（会社の番号 0x0969 を前に付けた形）
    let raw = [0x69, 0x09] + hexBytes("b0e9fe9b790c08e4039324000401cd00")
    let r = parse(manufacturer: raw, service: hexBytes("350064"))
    check(r == Reading(mac: "B0:E9:FE:9B:79:0C", model: "5", tempC: 19.3, humidity: 36, co2: 461, battery: 100), "実機の広告 \(String(describing: r))")
    // 氷点下（符号の bit が 0）
    var neg = raw
    neg[11] = 0x05
    check(parse(manufacturer: neg, service: hexBytes("350064"))?.tempC == -5.3, "氷点下")
    check(parse(manufacturer: raw, service: hexBytes("770064")) == nil, "ほかの形式は読まない")
    check(parse(manufacturer: Array(raw.prefix(10)), service: hexBytes("350064")) == nil, "短い広告")
    check(parse(manufacturer: [0x4c, 0x00] + raw.dropFirst(2), service: hexBytes("350064")) == nil, "ほかの会社")
    check(normMac("b0e9fe9b790c") == "B0:E9:FE:9B:79:0C" && normMac("xx").isEmpty, "mac の形")
    check(fmt1(19.3) == "19.3" && fmt1(20.0) == "20" && fmt1(-5.3) == "-5.3", "数の形")
    switch parseConfig(#"{"_c":"x","enabled":true,"mac":"b0:e9:fe:9b:79:0c","token_file":"/t","every_s":120}"#) {
    case .success(let c): check(c.enabled && c.mac == "B0:E9:FE:9B:79:0C" && c.everyS == 120 && c.prefix == "sensor.desk_meter", "設定")
    case .failure(let e): check(false, "設定 \(e.s)")
    }
    if case .success = parseConfig(#"{"mac":"b0e9fe9b790c","token_file":"/t","typo":1}"#) { check(false, "知らない鍵") }
    if case .success = parseConfig(#"{"mac":"b0e9fe9b790c","token_file":"/t","entity_prefix":"sensor.A b"}"#) { check(false, "entity の形") }
    if case .success = parseConfig(#"{"token_file":"/t"}"#) { check(false, "mac が要る") }
    if let r, case .success(let c) = parseConfig(#"{"mac":"b0e9fe9b790c","token_file":"/t"}"#) {
        let e = entities(r, c)
        check(e.map { $0.0 } == ["sensor.desk_meter_temperature", "sensor.desk_meter_humidity", "sensor.desk_meter_carbon_dioxide", "sensor.desk_meter_battery"], "entity")
        check(e[0].1 == "19.3" && e[2].1 == "461", "値")
        let t0 = Date(timeIntervalSince1970: 1000)
        check(due(last: nil, now: t0, r: r, c: c), "初めては書く")
        check(!due(last: (t0, r), now: t0 + 100, r: r, c: c), "同じ値は every_s まで書かない")
        check(due(last: (t0, r), now: t0 + 300, r: r, c: c), "every_s で書く")
        var r2 = r
        r2.co2 = 900
        check(!due(last: (t0, r), now: t0 + 30, r: r2, c: c) && due(last: (t0, r), now: t0 + 60, r: r2, c: c), "変わったら change_s で書く")
    }
    print(ok ? "self-test: ok" : "self-test: NG")
    return ok
}

// MARK: - 始め

let args = CommandLine.arguments
func arg(_ k: String) -> String? {
    guard let i = args.firstIndex(of: k), i + 1 < args.count else { return nil }
    return args[i + 1]
}

if args.contains("--self-test") {
    exit(selfTest() ? 0 : 1)
}
if args.contains("--scan") {
    let secs = arg("--scan").flatMap(Double.init) ?? 15
    let l = Listener(cfg: nil, token: "", scanOnly: true)
    DispatchQueue.main.asyncAfter(deadline: .now() + secs) {
        l.q.sync { say("探し終えた（\(l.found.count) 台）") }
        exit(0)
    }
    RunLoop.main.run()
}
guard let path = arg("--config") ?? arg("--check-config") else {
    print("使い方: ble-meter --config FILE | --check-config FILE | --scan [秒] | --self-test")
    exit(2)
}
guard let text = try? String(contentsOfFile: path, encoding: .utf8) else {
    say("設定が読めない")
    exit(2)
}
let cfg: Config
switch parseConfig(text) {
case .success(let c): cfg = c
case .failure(let e):
    say("設定の誤り: \(e.s)")
    exit(2)
}
if args.contains("--check-config") {
    print("enabled=\(cfg.enabled)\nmac=\(cfg.mac)\nha_url=\(cfg.haURL)\nentity_prefix=\(cfg.prefix)\nevery_s=\(Int(cfg.everyS)) change_s=\(Int(cfg.changeS)) lost_s=\(Int(cfg.lostS))")
    print("token_file=\(FileManager.default.isReadableFile(atPath: cfg.tokenFile) ? "読める" : "読めない")")
    exit(0)
}
if !cfg.enabled {
    say("enabled が false なので何もしない")
    exit(0)
}
guard let tok = try? String(contentsOfFile: cfg.tokenFile, encoding: .utf8).trimmingCharacters(in: .whitespacesAndNewlines), !tok.isEmpty else {
    say("トークンのファイルが読めない")
    exit(2)
}
signal(SIGTERM) { _ in exit(0) }
signal(SIGINT) { _ in exit(0) }
say("始める（mac \(cfg.mac)、\(Int(cfg.everyS)) 秒ごと・変わったら \(Int(cfg.changeS)) 秒あけて、\(cfg.prefix)_*）")
let listener = Listener(cfg: cfg, token: tok, scanOnly: false)
RunLoop.main.run()
