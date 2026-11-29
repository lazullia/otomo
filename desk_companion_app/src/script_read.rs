//! r159: iPad で選んだ台本を、その場で読み上げる（`--script-read`、既定オフ）。
//! オーナーの話（2026-11-15）「台本を選択して任意の時間に読んでくれる機能は有っても良さそう」、
//! 続けて「時間というか、iPadで選択した時にそのまま読み上げモードに移行してもらえる感じかな」。
//! 決めた時刻に読むものではない。`/stories?k=…` の頁で「読む」を押したら、すぐ読み始める。
//!
//! - 置き場は r113 の台本の置き場（`--story-dir`、既定 `$DC_TRIAL/stories`。`--script-dir` で替えられる）
//! - 頁の糸（HTTP）は声を作らない。`Remote` に名前だけの頼み（`Cmd`）を積み、本体の輪（`ScriptRead::poll`）が受け取って
//!   置き場からファイルを読む。読む区切りは r97 の `story::split_script`（短い台本も読む。`SCRIPT_MIN_CHARS` は見ない）
//! - 読んでいる間は、自分から話すもの（知らせ・外のイベント・ラジオ・夜のふりかえり・おやすみモードの始まり）を後に回す
//! - 静かな時間（`--ext-quiet`・知らせの静かな時間）では止めない。自分で選んで始めたものなので（ここは静かな時間を見ない）
//! - 声で「止めて」「やめて」「ストップ」「読み上げやめて」など（呼びかけ無しでよい）で止め、「ちょっと待って」「続けて」で
//!   一時停止・再開。頁の「止める」「一時停止」「再開」も同じ
//! - 記録には台本の中身も名前も書かない。名前の代わりに短い印（`id`）・区切りの番号と数・字数だけ

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// 声で止めたときの一言
pub const STOP_TEXT: &str = "わかった、読むのを止めるね。";
/// 声で一時停止したときの一言
pub const PAUSE_TEXT: &str = "うん、ちょっと待ってるね。";
/// 声で再開したときの一言
pub const RESUME_TEXT: &str = "じゃあ、続きを読むね。";
/// 読み終えたときの短い一言
pub const END_TEXT: &str = "おしまい。";
/// 頁から積める頼みの数の上限（超えたら 503）
pub const QUEUE_MAX: usize = 8;
/// 窓の題・記録に出す名前
pub const LABEL: &str = "台本の読み上げ";

/// 頁から本体への頼み（名前だけ。中身は本体が読む）
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Cmd {
    Play(String),
    Stop,
    Pause,
    Resume,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum State {
    #[default]
    Idle,
    /// 頁が頼んで、本体がまだ受け取っていない
    Starting,
    Playing,
    Paused,
}

impl State {
    pub fn word(self) -> &'static str {
        match self {
            State::Idle => "idle",
            State::Starting => "starting",
            State::Playing => "playing",
            State::Paused => "paused",
        }
    }
}

/// 頁に見せる様子（台本の中身は持たない）
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Status {
    pub state: State,
    /// ファイルの名前（頁に出す。記録には書かない）
    pub name: String,
    /// 今読んでいる（次に読む）区切りの番号（1 から。読み終えたら total）
    pub index: usize,
    pub total: usize,
    /// 前の読み上げの終わり方（`end` / `stop`）
    pub last: Option<&'static str>,
    pub error: Option<String>,
}

#[derive(Default)]
struct Shared {
    cmds: VecDeque<Cmd>,
    status: Status,
}

/// 頁の糸と本体の輪で分け合う所（同じ処理の中だけ）
#[derive(Clone)]
pub struct Remote {
    shared: Arc<Mutex<Shared>>,
    dir: Arc<PathBuf>,
}

/// 頁の頼みを受けられなかった理由
#[derive(Debug, PartialEq, Eq)]
pub enum PlayErr {
    BadName(String),
    NotFound,
    Busy,
}

impl Remote {
    pub fn new(dir: PathBuf) -> Self {
        Self {
            shared: Arc::default(),
            dir: Arc::new(dir),
        }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// 頼みを積む（積みすぎなら Busy）
    pub fn push(&self, c: Cmd) -> Result<(), PlayErr> {
        let mut g = self.shared.lock().unwrap();
        if g.cmds.len() >= QUEUE_MAX {
            return Err(PlayErr::Busy);
        }
        g.cmds.push_back(c);
        Ok(())
    }

    /// 頁の「読む」。名前を確かめ（r113 の `check_name`。`../` や `/` は断る）、置き場にあるファイルだけを頼む
    pub fn play(&self, name: &str) -> Result<(), PlayErr> {
        let name =
            crate::story_drop::check_name(name).map_err(|e| PlayErr::BadName(e.message()))?;
        if !self.dir.join(&name).is_file() {
            return Err(PlayErr::NotFound);
        }
        // 積むのと様子を替えるのは同じ鍵の中で（本体が間に受け取って「読んでいる」にしたのを上書きしない）
        let mut g = self.shared.lock().unwrap();
        if g.cmds.len() >= QUEUE_MAX {
            return Err(PlayErr::Busy);
        }
        g.cmds.push_back(Cmd::Play(name.clone()));
        g.status = Status {
            state: State::Starting,
            name,
            ..Status::default()
        };
        Ok(())
    }

    fn take(&self) -> Vec<Cmd> {
        self.shared.lock().unwrap().cmds.drain(..).collect()
    }

    fn set(&self, s: Status) {
        self.shared.lock().unwrap().status = s;
    }

    pub fn status(&self) -> Status {
        self.shared.lock().unwrap().status.clone()
    }

    /// 頁が 1 秒ごとに読む様子（中身は入れない）
    pub fn status_json(&self) -> String {
        let s = self.status();
        let opt = |o: Option<&str>| o.map_or("null".to_string(), |v| format!("\"{}\"", esc(v)));
        format!(
            "{{\"state\":\"{}\",\"name\":{},\"index\":{},\"total\":{},\"last\":{},\"error\":{}}}",
            s.state.word(),
            opt(Some(s.name.as_str()).filter(|n| !n.is_empty())),
            s.index,
            s.total,
            opt(s.last),
            opt(s.error.as_deref())
        )
    }
}

fn esc(s: &str) -> String {
    let mut o = String::with_capacity(s.len() + 2);
    for c in s.chars() {
        match c {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            c if (c as u32) < 0x20 => o.push_str(&format!("\\u{:04x}", c as u32)),
            c => o.push(c),
        }
    }
    o
}

/// 記録に書く、名前の代わりの短い印（FNV-1a 32 bit）
pub fn redact(name: &str) -> String {
    let h = name.bytes().fold(0x811c_9dc5u32, |h, b| {
        (h ^ b as u32).wrapping_mul(0x0100_0193)
    });
    format!("{h:08x}")
}

/// 声の頼み
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Voice {
    Stop,
    Pause,
    Resume,
}

/// 聞こえた文が、読んでいる間の止める・待つ・続けるの頼みか（文の丸ごとがその言い方のときだけ。呼びかけは前に付いてよい）
pub fn voice_intent(text: &str) -> Option<Voice> {
    let mut t: String = text
        .chars()
        .filter(|c| {
            !c.is_whitespace()
                && !matches!(
                    c,
                    '、' | '。' | '！' | '？' | '!' | '?' | ',' | '.' | '…' | 'ー' | '〜'
                )
        })
        .collect();
    for w in ["ルナちゃん", "るなちゃん", "ルナ", "るな", "瑠那", "瑠奈"] {
        if let Some(r) = t.strip_prefix(w) {
            t = r.to_string();
            break;
        }
    }
    for w in ["ねえ", "ねぇ", "あの", "ちょっと", "やっぱり", "もう"] {
        if let Some(r) = t.strip_prefix(w).filter(|r| !r.is_empty()) {
            // 「ちょっと待って」の「ちょっと」は下で見る
            if w != "ちょっと" {
                t = r.to_string();
            }
            break;
        }
    }
    for w in ["ください", "くれる", "くれ", "ね", "よ"] {
        if let Some(r) = t.strip_suffix(w).filter(|r| !r.is_empty()) {
            t = r.to_string();
            break;
        }
    }
    let t = t.as_str();
    let head = [
        "",
        "読み上げ",
        "読み上げを",
        "読み上げは",
        "読むの",
        "読むのを",
        "朗読",
        "朗読を",
        "それ",
        "台本",
        "台本を",
    ];
    let stop = [
        "止めて",
        "とめて",
        "停めて",
        "やめて",
        "ストップ",
        "すとっぷ",
        "ストップして",
        "止まって",
        "中止",
        "中止して",
        "おしまい",
        "終わりにして",
        "おわりにして",
    ];
    if head
        .iter()
        .any(|h| stop.iter().any(|s| t == format!("{h}{s}")))
    {
        return Some(Voice::Stop);
    }
    let pause = [
        "ちょっと待って",
        "ちょっとまって",
        "待って",
        "まって",
        "一時停止",
        "一時停止して",
        "ちょっと止まって",
    ];
    if pause.contains(&t) {
        return Some(Voice::Pause);
    }
    let resume = [
        "続けて",
        "つづけて",
        "再開",
        "再開して",
        "続き",
        "続きを読んで",
        "続き読んで",
        "続きから",
        "いいよ続けて",
    ];
    if resume.contains(&t) {
        return Some(Voice::Resume);
    }
    None
}

/// 本体の輪に、次にしてほしいこと
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Next {
    /// 台本の 1 区切りを読む（`index` は 1 から）
    Seg {
        text: String,
        index: usize,
        total: usize,
    },
    /// 決めた一言（止める・待つ・続ける・おしまい）
    Say(&'static str),
}

/// 頼みを受け取った結果（本体の輪が今の声を止めるか、おやすみモードを止めるかを決める）
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Polled {
    /// 新しく読み始めた（おやすみモードは止める）
    pub started: bool,
    /// 今話している台本の区切りを止めてほしい
    pub cut: bool,
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Flight {
    Seg,
    Say,
}

#[derive(Debug)]
struct Reading {
    name: String,
    segs: Vec<String>,
    /// 次に読む区切り（0 から）
    idx: usize,
    paused: bool,
}

/// 本体の輪の側（声を作るのは run）
pub struct ScriptRead {
    remote: Remote,
    cur: Option<Reading>,
    flight: Option<Flight>,
    say: Option<&'static str>,
    next_at: u64,
    /// 区切りの間（ms）
    pub gap_ms: u64,
    /// r163: 区切りを `--tts-join` の切り方にする（`story::split_script_with`）。既定オフ
    pub join: bool,
}

impl ScriptRead {
    pub fn new(dir: PathBuf) -> Self {
        Self {
            remote: Remote::new(dir),
            cur: None,
            flight: None,
            say: None,
            next_at: 0,
            gap_ms: crate::story::SCRIPT_GAP_MS,
            join: false,
        }
    }

    /// 頁の糸に渡す
    pub fn remote(&self) -> Remote {
        self.remote.clone()
    }

    pub fn dir(&self) -> &Path {
        self.remote.dir()
    }

    /// 読み上げの途中か（一時停止も・決めた一言を待っている間も）。この間は自分から話すものを後に回す
    pub fn active(&self) -> bool {
        self.cur.is_some() || self.say.is_some() || self.flight.is_some()
    }

    /// 台本を読んでいる（一時停止も）。声の「止めて」を横取りするのはこの間だけ
    pub fn reading(&self) -> bool {
        self.cur.is_some()
    }

    /// 窓の題に足す様子
    pub fn title(&self) -> Option<String> {
        let r = self.cur.as_ref()?;
        Some(format!(
            " | 📖 {}{}/{}",
            if r.paused { "一時停止 " } else { "" },
            (r.idx + 1).min(r.segs.len()),
            r.segs.len()
        ))
    }

    fn publish(&self) {
        let mut s = self.remote.status();
        match &self.cur {
            Some(r) => {
                s.state = if r.paused {
                    State::Paused
                } else {
                    State::Playing
                };
                s.name = r.name.clone();
                s.index = (r.idx + 1).min(r.segs.len());
                s.total = r.segs.len();
                s.error = None;
            }
            None => {
                // 頁がまた読むを押していれば（本体がまだ受け取っていない）、そのまま
                if s.state != State::Starting {
                    s.state = State::Idle;
                }
            }
        }
        self.remote.set(s);
    }

    fn line(&self, ev: &str, extra: String) -> String {
        let (id, i, n) = self.cur.as_ref().map_or((String::new(), 0, 0), |r| {
            (redact(&r.name), (r.idx + 1).min(r.segs.len()), r.segs.len())
        });
        format!("{LABEL}（r159）: event={ev} id={id} seg={i}/{n}{extra}")
    }

    /// 頁の頼みを受け取る（毎回の輪で）
    pub fn poll(&mut self, now: u64) -> Polled {
        let mut p = Polled::default();
        for c in self.remote.take() {
            match c {
                Cmd::Play(name) => {
                    if self.cur.is_some() {
                        p.notes.push(self.line("stop", " why=replaced".into()));
                    }
                    p.cut |= self.flight == Some(Flight::Seg);
                    self.flight = None;
                    self.say = None;
                    self.cur = None;
                    match self.load(&name) {
                        Ok(segs) => {
                            let chars: usize = segs.iter().map(|s| s.chars().count()).sum();
                            self.cur = Some(Reading {
                                name,
                                segs,
                                idx: 0,
                                paused: false,
                            });
                            self.next_at = now;
                            p.started = true;
                            p.notes
                                .push(self.line("start", format!(" chars={chars} ok=1")));
                            self.publish();
                        }
                        Err(e) => {
                            p.notes.push(format!(
                                "{LABEL}（r159）: event=start id={} ok=0 why={e}",
                                redact(&name)
                            ));
                            self.remote.set(Status {
                                state: State::Idle,
                                name,
                                error: Some(e.to_string()),
                                ..Status::default()
                            });
                        }
                    }
                }
                Cmd::Stop => {
                    if self.cur.is_some() {
                        p.cut |= self.flight == Some(Flight::Seg);
                        p.notes.push(self.finish("stop", " from=page"));
                    }
                }
                Cmd::Pause => {
                    if let Some(r) = self.cur.as_mut().filter(|r| !r.paused) {
                        r.paused = true;
                        p.cut |= self.flight == Some(Flight::Seg);
                        if self.flight == Some(Flight::Seg) {
                            self.flight = None;
                        }
                        p.notes.push(self.line("pause", " from=page".into()));
                        self.publish();
                    }
                }
                Cmd::Resume => {
                    if let Some(r) = self.cur.as_mut().filter(|r| r.paused) {
                        r.paused = false;
                        self.next_at = now;
                        p.notes.push(self.line("resume", " from=page".into()));
                        self.publish();
                    }
                }
            }
        }
        p
    }

    fn load(&self, name: &str) -> Result<Vec<String>, &'static str> {
        let name = crate::story_drop::check_name(name).map_err(|_| "名前が使えない")?;
        let b = std::fs::read(self.dir().join(&name)).map_err(|_| "ファイルを読めない")?;
        if b.len() > crate::story_drop::MAX_BYTES {
            return Err("大きすぎる");
        }
        let b = b.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&b);
        let t = std::str::from_utf8(b).map_err(|_| "UTF-8 ではない")?;
        let segs = crate::story::split_script_with(t, self.join);
        if segs.is_empty() {
            return Err("読めるところがない");
        }
        Ok(segs)
    }

    /// やめる（`end` 読み終えた / `stop` 止めた）。記録の行を返す
    fn finish(&mut self, how: &'static str, extra: &str) -> String {
        let l = self.line(how, extra.to_string());
        let mut s = self.remote.status();
        if let Some(r) = self.cur.take() {
            s.name = r.name;
            s.total = r.segs.len();
            s.index = if how == "end" {
                r.segs.len()
            } else {
                (r.idx + 1).min(r.segs.len())
            };
        }
        if self.flight == Some(Flight::Seg) {
            self.flight = None;
        }
        s.state = State::Idle;
        s.last = Some(how);
        s.error = None;
        self.remote.set(s);
        l
    }

    /// 次にしてほしいこと。`busy` は話しかけの途中・止めた声の残りの受け流しなど（そのときは読まない）
    pub fn want(&mut self, now: u64, busy: bool) -> Option<Next> {
        if self.flight.is_some() || busy {
            return None;
        }
        if let Some(s) = self.say.take() {
            self.flight = Some(Flight::Say);
            return Some(Next::Say(s));
        }
        let r = self.cur.as_ref()?;
        if r.paused || now < self.next_at {
            return None;
        }
        let text = r.segs.get(r.idx)?.clone();
        let (index, total) = (r.idx + 1, r.segs.len());
        self.flight = Some(Flight::Seg);
        self.publish();
        Some(Next::Seg { text, index, total })
    }

    /// 頼んだ 1 回を話し終えた。記録の行（あれば）
    pub fn spoken(&mut self, now: u64) -> Option<String> {
        match self.flight.take()? {
            Flight::Say => {
                self.next_at = now + self.gap_ms;
                None
            }
            Flight::Seg => {
                let r = self.cur.as_mut()?;
                r.idx += 1;
                self.next_at = now + self.gap_ms;
                if r.idx >= r.segs.len() {
                    self.say = Some(END_TEXT);
                    return Some(self.finish("end", " ok=1"));
                }
                self.publish();
                None
            }
        }
    }

    /// 話している途中で声を止めた。`stop` なら読み上げもやめる（黙らせるキー）。そうでなければ（割り込み・頁の頼み）
    /// 同じ区切りを後で頭から読み直す
    pub fn cut(&mut self, stop: bool) -> Option<String> {
        let was = self.flight.take();
        if stop && self.cur.is_some() {
            self.say = None;
            return Some(self.finish("stop", " from=mute"));
        }
        if was == Some(Flight::Seg) && self.cur.is_some() {
            return Some(self.line("cut", " reread=1".into()));
        }
        None
    }

    /// 聞こえた文（呼びかけ無しでも）。読んでいる間の止める・待つ・続けるなら、話す一言と記録の行
    pub fn heard(&mut self, text: &str, now: u64) -> Option<(&'static str, String)> {
        let r = self.cur.as_ref()?;
        let v = voice_intent(text)?;
        let paused = r.paused;
        match v {
            Voice::Stop => {
                let l = self.finish("stop", " from=voice");
                self.say = None;
                self.flight = Some(Flight::Say);
                Some((STOP_TEXT, l))
            }
            Voice::Pause if !paused => {
                self.flight = None;
                if let Some(r) = self.cur.as_mut() {
                    r.paused = true;
                }
                let l = self.line("pause", " from=voice".into());
                self.publish();
                self.flight = Some(Flight::Say);
                Some((PAUSE_TEXT, l))
            }
            Voice::Resume if paused => {
                if let Some(r) = self.cur.as_mut() {
                    r.paused = false;
                }
                self.next_at = now;
                let l = self.line("resume", " from=voice".into());
                self.publish();
                self.flight = Some(Flight::Say);
                Some((RESUME_TEXT, l))
            }
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 前置き・見出しつきの短い台本（800 字より短い。読む区切りは 2 つ）
    const BODY: &str = "---\ntitle: x\n---\n# 台本\n森の奥に、小さな灯りがありました。\n\nきつねがそっと近づきます。きつねがそっと近づきます。きつねがそっと近づきます。きつねがそっと近づきます。きつねがそっと近づきます。きつねがそっと近づきます。きつねがそっと近づきます。きつねがそっと近づきます。きつねがそっと近づきます。きつねがそっと近づきます。\n";

    fn tmpdir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("dc-script-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn all_notes_clean(notes: &[String]) {
        for n in notes {
            assert!(
                !n.contains("森") && !n.contains("きつね") && !n.contains("短い"),
                "記録に中身・名前が無い: {n}"
            );
        }
    }

    #[test]
    fn short_script_is_playable_and_reads_to_the_end() {
        let d = tmpdir("play");
        std::fs::write(d.join("短い.md"), BODY).unwrap();
        assert!(BODY.chars().count() < crate::story::SCRIPT_MIN_CHARS);
        let mut s = ScriptRead::new(d.clone());
        let r = s.remote();
        assert!(!s.active());
        r.play("短い.md").unwrap();
        assert_eq!(r.status().state, State::Starting);
        let p = s.poll(0);
        assert!(p.started && !p.cut);
        let mut notes = p.notes;
        assert!(s.active() && s.reading());
        let st = r.status();
        assert_eq!((st.state, st.index, st.total), (State::Playing, 1, 2));
        // split_script をそのまま使う（前置き・「台本」の見出しは読まない）
        let want = crate::story::split_script(BODY);
        assert_eq!(want.len(), 2);
        let Some(Next::Seg { text, index, total }) = s.want(0, false) else {
            panic!()
        };
        assert_eq!((text.as_str(), index, total), (want[0].as_str(), 1, 2));
        assert_eq!(s.want(0, false), None, "話し終えるまで次は無い");
        assert_eq!(s.spoken(100), None);
        assert_eq!(s.want(100, false), None, "区切りの間を待つ");
        assert_eq!(
            s.want(100 + SCRIPT_GAP, true),
            None,
            "話しかけの途中は読まない"
        );
        assert!(matches!(
            s.want(100 + SCRIPT_GAP, false),
            Some(Next::Seg { index: 2, .. })
        ));
        assert_eq!(r.status().index, 2);
        notes.extend(s.spoken(5_000));
        assert!(notes.last().unwrap().contains("event=end"), "{notes:?}");
        assert!(!s.reading() && s.active(), "おしまいの一言が残る");
        let st = r.status();
        assert_eq!((st.state, st.index, st.last), (State::Idle, 2, Some("end")));
        assert_eq!(s.want(5_000, false), Some(Next::Say(END_TEXT)));
        assert_eq!(s.spoken(6_000), None);
        assert!(!s.active(), "読み終えたら、自分から話すものが戻る");
        all_notes_clean(&notes);
        assert!(!r.status_json().contains("森"), "様子に中身が無い");
        let _ = std::fs::remove_dir_all(&d);
    }

    const SCRIPT_GAP: u64 = crate::story::SCRIPT_GAP_MS;

    #[test]
    fn page_pause_resume_stop_and_replace() {
        let d = tmpdir("ctl");
        std::fs::write(
            d.join("a.md"),
            "一つめ。\n\n".to_string() + &"あ".repeat(150),
        )
        .unwrap();
        std::fs::write(d.join("b.txt"), "べつの話。").unwrap();
        let mut s = ScriptRead::new(d.clone());
        let r = s.remote();
        r.play("a.md").unwrap();
        s.poll(0);
        assert!(matches!(s.want(0, false), Some(Next::Seg { index: 1, .. })));
        // 読んでいる途中の一時停止は今の声を止め、同じ区切りを後で読み直す
        r.push(Cmd::Pause).unwrap();
        let p = s.poll(10);
        assert!(p.cut && p.notes[0].contains("event=pause"));
        assert_eq!(r.status().state, State::Paused);
        assert_eq!(s.cut(false), None, "頁の頼みで止めた声は数えない");
        assert_eq!(s.want(10_000, false), None, "一時停止の間は読まない");
        assert!(s.active(), "一時停止の間も知らせは後に回す");
        r.push(Cmd::Resume).unwrap();
        s.poll(20);
        assert_eq!(r.status().state, State::Playing);
        assert!(matches!(
            s.want(20, false),
            Some(Next::Seg { index: 1, .. })
        ));
        // 別の台本に替える
        r.play("b.txt").unwrap();
        let p = s.poll(30);
        assert!(p.started && p.cut);
        assert_eq!(r.status().name, "b.txt");
        assert_eq!(r.status().total, 1);
        // 止める
        r.push(Cmd::Stop).unwrap();
        let p = s.poll(40);
        assert!(p.notes[0].contains("event=stop"));
        assert!(!s.active());
        let st = r.status();
        assert_eq!((st.state, st.last), (State::Idle, Some("stop")));
        all_notes_clean(&p.notes);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn bad_files_give_an_error_and_do_not_start() {
        let d = tmpdir("bad");
        std::fs::write(d.join("sjis.txt"), b"\x82\xa0").unwrap();
        std::fs::write(d.join("empty.md"), "---\na: b\n---\n# 台本\n").unwrap();
        let mut s = ScriptRead::new(d.clone());
        let r = s.remote();
        for bad in ["../x.md", "a/b.md", ".x.md", "a.doc", ""] {
            assert!(matches!(r.play(bad), Err(PlayErr::BadName(_))), "{bad:?}");
        }
        assert_eq!(r.play("none.md"), Err(PlayErr::NotFound));
        for f in ["sjis.txt", "empty.md"] {
            r.play(f).unwrap();
            let p = s.poll(0);
            assert!(!p.started && p.notes[0].contains("ok=0"));
            assert!(!s.active());
            assert!(r.status().error.is_some());
        }
        for _ in 0..QUEUE_MAX {
            r.push(Cmd::Stop).unwrap();
        }
        assert_eq!(r.push(Cmd::Stop), Err(PlayErr::Busy));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn voice_stops_pauses_and_resumes_without_the_wake_word() {
        for t in [
            "止めて",
            "とめて。",
            "やめて",
            "ストップ",
            "読み上げやめて",
            "読むのを止めて",
            "ルナ、止めて",
            "もうやめて",
            "止めてください",
        ] {
            assert_eq!(voice_intent(t), Some(Voice::Stop), "{t}");
        }
        for t in ["ちょっと待って", "待って", "一時停止"] {
            assert_eq!(voice_intent(t), Some(Voice::Pause), "{t}");
        }
        for t in ["続けて", "再開して", "続きを読んで"] {
            assert_eq!(voice_intent(t), Some(Voice::Resume), "{t}");
        }
        for t in [
            "ゲームやめて",
            "止めてって言ったっけ",
            "今日の天気は",
            "さっきの依頼やめて",
        ] {
            assert_eq!(voice_intent(t), None, "{t}");
        }
        let d = tmpdir("voice");
        std::fs::write(
            d.join("a.md"),
            "一つめ。\n\n".to_string() + &"い".repeat(150),
        )
        .unwrap();
        let mut s = ScriptRead::new(d.clone());
        assert_eq!(s.heard("止めて", 0), None, "読んでいないときは横取りしない");
        s.remote().play("a.md").unwrap();
        s.poll(0);
        assert!(s.want(0, false).is_some());
        // 割り込みで止めた（同じ区切りを読み直す）
        assert!(s.cut(false).unwrap().contains("reread=1"));
        let (say, l) = s.heard("ちょっと待って", 10).unwrap();
        assert_eq!(say, PAUSE_TEXT);
        assert!(l.contains("event=pause"));
        assert_eq!(s.want(10, false), None, "一言を話し終えるまで");
        s.spoken(20);
        assert_eq!(s.want(10_000, false), None, "一時停止");
        assert_eq!(s.heard("ちょっと待って", 30), None, "もう止まっている");
        let (say, _) = s.heard("続けて", 40).unwrap();
        assert_eq!(say, RESUME_TEXT);
        s.spoken(50);
        assert!(matches!(
            s.want(50 + SCRIPT_GAP, false),
            Some(Next::Seg { index: 1, .. })
        ));
        s.cut(false);
        let (say, l) = s.heard("読み上げやめて", 60).unwrap();
        assert_eq!(say, STOP_TEXT);
        assert!(l.contains("event=stop") && l.contains("from=voice"));
        assert!(!s.reading());
        assert_eq!(s.remote().status().last, Some("stop"));
        s.spoken(70);
        assert!(!s.active());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn mute_key_stops_the_reading() {
        let d = tmpdir("mute");
        std::fs::write(d.join("a.md"), "一つめ。").unwrap();
        let mut s = ScriptRead::new(d.clone());
        s.remote().play("a.md").unwrap();
        s.poll(0);
        s.want(0, false);
        assert!(s.cut(true).unwrap().contains("from=mute"));
        assert!(!s.active());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn status_json_has_no_body() {
        let d = tmpdir("json");
        std::fs::write(d.join("「森」.md"), BODY).unwrap();
        let mut s = ScriptRead::new(d.clone());
        let r = s.remote();
        assert_eq!(
            r.status_json(),
            r#"{"state":"idle","name":null,"index":0,"total":0,"last":null,"error":null}"#
        );
        r.play("「森」.md").unwrap();
        s.poll(0);
        let j = r.status_json();
        assert_eq!(
            j,
            r#"{"state":"playing","name":"「森」.md","index":1,"total":2,"last":null,"error":null}"#
        );
        assert!(!j.contains("灯り") && !j.contains("きつね"));
        assert_eq!(redact("a.md"), redact("a.md"));
        assert_ne!(redact("a.md"), redact("b.md"));
        let _ = std::fs::remove_dir_all(&d);
    }
}
