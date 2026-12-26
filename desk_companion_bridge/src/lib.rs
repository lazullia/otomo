//! r49: アドオン（ha-bridge・cal-bridge・mail-bridge）の共通部分。r36〜r43 で 3 つの crate に同じ形で写されていたものをまとめた（ふるまいは同じ）。
//!
//! - [`event_line`]: 本体の `--ext-events` へ渡す 1 行 JSON（`{"source","kind","entity","value","ts","prompt","fallback","priority"}`）
//! - [`Sink`]: 本体の Unix ソケット（または標準出力）へ書く。切れたら 1 度だけつなぎ直し、覚えている部屋の様子（kind "context"）を先に渡す
//! - [`Clock`]: 確かめ用の時計（設定の `clock_start`・`clock_speed`）
//! - [`log`]: 標準エラーへの記録（`[名前 経過秒s] …`）
//! - [`cfg`]: 設定の JSON の読みの小さな助け（数・真偽・文字列）
use std::io::Write;
use std::os::unix::net::UnixStream;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

/// 本体へ渡す 1 件（JSON にする前）。
#[derive(Debug, Clone, Copy)]
pub struct Event<'a> {
    pub kind: &'a str,
    pub entity: &'a str,
    pub value: &'a str,
    pub prompt: &'a str,
    pub fallback: &'a str,
    pub priority: &'a str,
}

/// 本体へ渡す 1 行（改行で終わる）。`ts` はそのまま書く（丸めは呼ぶ側）。
pub fn event_line(source: &str, e: &Event, ts: f64) -> String {
    let mut s = serde_json::json!({
        "source": source,
        "kind": e.kind,
        "entity": e.entity,
        "value": e.value,
        "ts": ts,
        "prompt": e.prompt,
        "fallback": e.fallback,
        "priority": e.priority,
    })
    .to_string();
    s.push('\n');
    s
}

/// ミリ秒に丸めた時刻（ha・cal の `ts`）。
pub fn round_ms(ts: f64) -> f64 {
    (ts * 1000.0).round() / 1000.0
}

/// いまの UNIX 秒。
pub fn unix_now() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

/// 標準エラーへの記録。中身（トークン・予定名・件名など）は呼ぶ側で入れないこと。
pub fn log(name: &str, t0: Instant, m: &str) {
    eprintln!("[{name} {:>8.1}s] {m}", t0.elapsed().as_secs_f64());
}

/// 確かめ用の時計: `start`（無ければ今）から `speed` 倍で進む。
#[derive(Debug, Clone, Copy)]
pub struct Clock {
    start: f64,
    base: Instant,
    pub speed: f64,
    /// 実の時計でない（`clock_start` があるか、`speed` が 1 でない）
    pub simulated: bool,
}

impl Clock {
    pub fn new(start: Option<f64>, speed: f64) -> Self {
        Clock {
            start: start.unwrap_or_else(unix_now),
            base: Instant::now(),
            speed,
            simulated: speed != 1.0 || start.is_some(),
        }
    }
    /// 実の時計なら壁時計そのもの（`Instant` は macOS のスリープ中に進まないので、起点からの経過で出すと
    /// スリープから戻ったあと実時刻より遅れる）。確かめ用の時計だけ起点＋経過×速さ。
    pub fn now(&self) -> f64 {
        if !self.simulated {
            return unix_now();
        }
        self.start + self.base.elapsed().as_secs_f64() * self.speed
    }
}

/// 本体のソケット（`--stdout` なら標準出力）へ 1 行ずつ書く。
pub struct Sink {
    path: String,
    stdout: bool,
    conn: Option<UnixStream>,
    /// r37: 部屋の様子（kind "context"）の最新を entity ごとに覚え、本体に（つなぎ直すたびに）先に渡す。
    /// 本体がアドオンより後に起動しても、初期状態（暗さ・予定の時間帯）を失わないように
    ctx: Vec<(String, String)>,
}

impl Sink {
    pub fn new(path: impl Into<String>, stdout: bool) -> Self {
        Sink {
            path: path.into(),
            stdout,
            conn: None,
            ctx: Vec::new(),
        }
    }

    /// `kind` が "context" なら entity ごとに覚えてから送る。
    pub fn send_event(&mut self, e: &Event, line: &str) -> Result<(), String> {
        if e.kind == "context" {
            self.ctx.retain(|(k, _)| k != e.entity);
            self.ctx.push((e.entity.to_string(), line.to_string()));
        }
        self.send(line)
    }

    pub fn send(&mut self, line: &str) -> Result<(), String> {
        if self.stdout {
            let mut o = std::io::stdout();
            return o
                .write_all(line.as_bytes())
                .and_then(|_| o.flush())
                .map_err(|e| e.to_string());
        }
        for _ in 0..2 {
            if self.conn.is_none() {
                let mut c = UnixStream::connect(&self.path)
                    .map_err(|e| format!("本体のソケットにつながらない（{}）", e.kind()))?;
                // 新しいつながり: 覚えている部屋の様子を先に渡す（いま送るのが context ならそれは後で送る）
                for (_, l) in self.ctx.iter().filter(|(_, l)| l != line) {
                    if c.write_all(l.as_bytes()).is_err() {
                        break;
                    }
                }
                self.conn = Some(c);
            }
            match self.conn.as_mut().unwrap().write_all(line.as_bytes()) {
                Ok(()) => return Ok(()),
                Err(_) => self.conn = None, // 本体が起動し直した: 1 度だけつなぎ直す
            }
        }
        Err("本体のソケットに書けない".into())
    }
}

/// 設定の JSON の読みの助け（鍵が無ければ既定、型が違えばエラー）。
pub mod cfg {
    use serde_json::Value;

    pub fn num(v: &Value, k: &str, d: f64) -> Result<f64, String> {
        match v.get(k) {
            None => Ok(d),
            Some(x) => x
                .as_f64()
                .ok_or_else(|| format!("{k} は数で書いてください")),
        }
    }

    pub fn boolean(v: &Value, k: &str, d: bool) -> Result<bool, String> {
        match v.get(k) {
            None => Ok(d),
            Some(x) => x
                .as_bool()
                .ok_or_else(|| format!("{k} は true / false で書いてください")),
        }
    }

    pub fn text(v: &Value, k: &str) -> Result<Option<String>, String> {
        match v.get(k) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::String(s)) => Ok(Some(s.clone())),
            _ => Err(format!("{k} は文字列で書いてください")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader};
    use std::os::unix::net::UnixListener;

    fn ev<'a>(kind: &'a str, entity: &'a str, value: &'a str) -> Event<'a> {
        Event {
            kind,
            entity,
            value,
            prompt: "p",
            fallback: "f",
            priority: "low",
        }
    }

    #[test]
    fn line_shape() {
        let l = event_line(
            "ha",
            &ev("door", "binary_sensor.d", "on"),
            round_ms(1.23456),
        );
        assert!(l.ends_with('\n'));
        let v: serde_json::Value = serde_json::from_str(l.trim()).unwrap();
        assert_eq!(v["source"], "ha");
        assert_eq!(v["kind"], "door");
        assert_eq!(v["ts"], 1.235);
        assert_eq!(v["priority"], "low");
        assert_eq!(v.as_object().unwrap().len(), 8);
    }

    #[test]
    fn context_is_replayed_per_entity_on_reconnect() {
        let dir = std::env::temp_dir().join(format!("dc-bridge-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let p = dir.join("s.sock");
        let _ = std::fs::remove_file(&p);
        let mut s = Sink::new(p.to_string_lossy(), false);
        // 本体がまだ無い: つながらない（context は覚える）
        let a = ev("context", "light.a", "dark");
        let la = event_line("ha", &a, 1.0);
        assert!(s.send_event(&a, &la).is_err());
        let a2 = ev("context", "light.a", "bright");
        let la2 = event_line("ha", &a2, 2.0);
        assert!(s.send_event(&a2, &la2).is_err());
        let b = ev("context", "light.b", "dark");
        let lb = event_line("ha", &b, 3.0);
        assert!(s.send_event(&b, &lb).is_err());
        // 本体が立った: 次の 1 件の前に entity ごとの最新を渡す
        let lis = UnixListener::bind(&p).unwrap();
        let d = ev("door", "binary_sensor.d", "on");
        let ld = event_line("ha", &d, 4.0);
        s.send_event(&d, &ld).unwrap();
        drop(s);
        let (c, _) = lis.accept().unwrap();
        let got: Vec<String> = BufReader::new(c)
            .lines()
            .map(|l| l.unwrap() + "\n")
            .collect();
        assert_eq!(got, vec![la2, lb, ld]);
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn clock_speed() {
        let c = Clock::new(Some(100.0), 1.0);
        assert!(c.simulated);
        assert!(c.now() >= 100.0 && c.now() < 101.0);
        assert!(!Clock::new(None, 1.0).simulated);
    }

    #[test]
    fn real_clock_follows_wall_time() {
        // 起点を過去にずらしても（スリープで Instant が止まった分の代わり）、実の時計は壁時計を返す
        let mut c = Clock::new(None, 1.0);
        c.start -= 3600.0;
        assert!((c.now() - unix_now()).abs() < 1.0);
    }
}
