//! 音楽の再生（既定オフ、`--music` でオン。設定ファイルは `music = true`）。
//!
//! 最初の再生先は YouTube Music だけ。あとから Apple Music や Spotify を足せるように、
//! 検索 URL と「再生側の音量だけを変えられるか」は [`Service`] に分けてある。
//!
//! - 「ジャズかけて」「音楽かけて」のように、曲・人・ジャンルを「かけて」「流して」「再生して」で頼まれたら、
//!   既定のブラウザで `https://music.youtube.com/search?q=<urlencoded>` を開く（`/usr/bin/open`。Mac だけ）。
//!   音そのものは落とさない・抜き出さない（yt-dlp も API 鍵も使わない）
//! - 止める・一時停止・次・再開は、システムのメディアキーを送る。再生中の曲名は読まない
//!   （非公開の MediaRemote は使わない。macOS 15.4 以降の now-playing も読まない）
//! - 聞いている間（相手が話している）と話している間は、音楽だけを下げる。システムの音量は変えない
//!   （ルナの声まで小さくなるため）。YouTube Music は再生側の音量だけを分ける公開の方法が無いので、
//!   その間はメディアキーで一時停止し、終わったら戻す。音量を分けられる再生先は、割合だけ下げて戻す
//! - フラグがオフのとき、または音楽をかけていないときは、何もしない（ほかの「止めて」「次」に渡す）
//!
//! 検索を開けても、ブラウザが自動で鳴らし始めるとは限らない。そのときは特定の曲を約束せず、
//! [`OPENED_LINE`] を話す。

use std::fmt;

use crate::wake::normalize;

/// `--music` を付けるまでオフ。設定ファイルに書かないときと同じ。
pub const DEFAULT_ENABLED: bool = false;

/// 会話中に下げる再生側の音量（1.0 が元）。システムの音量ではない。
pub const DUCK_GAIN: f32 = 0.25;
/// 戻したあとの再生側の音量。
pub const FULL_GAIN: f32 = 1.0;

/// 検索は開いた。鳴り始めはブラウザ次第なので、曲名は言わない。
pub const OPENED_LINE: &str = "検索を開いたよ。再生が始まらなかったら、一度再生を押してね。";
pub const OPEN_FAILED_LINE: &str = "検索を開けなかったよ。";
pub const STOPPED_LINE: &str = "音楽、止めたよ。";
pub const PAUSED_LINE: &str = "音楽、一時停止したよ。";
pub const NEXT_LINE: &str = "次に送るね。";
pub const RESUME_LINE: &str = "再開するね。";
const FAILED_LINE: &str = "ごめん、今は操作できなかったよ。";

/// 声の頼みとみなす、かけて、の前の言葉の上限（字）。長い文は普段の返事に渡す。
const MAX_PLAY_CHARS: usize = 40;
/// 止めて・次・再開とみなす文の上限（揃えた字数）。
const MAX_CMD_CHARS: usize = 24;

/// 再生先。今は YouTube Music だけ。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Service {
    YouTubeMusic,
}

impl Service {
    /// 検索の URL。曲の中身は取らない。
    pub fn search_url(self, query: &str) -> String {
        match self {
            Service::YouTubeMusic => youtube_music_search_url(query),
        }
    }

    /// システムの音量を変えずに、この再生側の音量だけを変えられるか。
    /// YouTube Music はブラウザ再生で、公開の方法が無い（非公開 API には頼らない）。
    pub fn can_set_gain(self) -> bool {
        match self {
            Service::YouTubeMusic => false,
        }
    }
}

/// `https://music.youtube.com/search?q=` に、クエリをパーセントエンコードして足す。
pub fn youtube_music_search_url(query: &str) -> String {
    format!(
        "https://music.youtube.com/search?q={}",
        percent_encode(query.trim())
    )
}

fn percent_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char);
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// 声の頼み。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Intent {
    /// この言葉で検索を開く（曲名・人・ジャンル。空にはしない）
    Play {
        query: String,
    },
    Pause,
    Stop,
    Next,
    Resume,
}

const PLAY_TAILS: &[&str] = &[
    "かけてください",
    "掛けてください",
    "流してください",
    "再生してください",
    "かけてくれる",
    "掛けてくれる",
    "かけてほしい",
    "掛けてほしい",
    "流してほしい",
    "かけてくれ",
    "かけといて",
    "かけて",
    "掛けて",
    "流して",
    "再生して",
];

/// 「聴きたい」「聞きたい」。音楽・曲・歌があるか、曲名・人・ジャンルの明示があるときだけ。
const LISTEN_TAILS: &[&str] = &["聴きたいです", "聞きたいです", "聴きたい", "聞きたい"];
const LISTEN_MARKS: &[&str] = &["音楽", "曲", "歌", "ミュージック"];
/// 話を聞く・意見を聞くなど。曲の頼みではない。
const LISTEN_NOT: &[&str] = &[
    "話",
    "お話",
    "意見",
    "説明",
    "わけ",
    "理由",
    "感想",
    "答え",
    "返事",
    "相談",
    "続き",
    "もっと",
    "もうちょっと",
    "ちゃんと",
    "詳しく",
    "くわしく",
    "よく",
];

const LEADS: &[&str] = &[
    "ねえ、ルナ、",
    "ねえルナ、",
    "ねえ、ルナ",
    "ルナちゃん、",
    "瑠那、",
    "瑠奈、",
    "るな、",
    "ルナ、",
    "ルナ ",
    "ねえ、",
    "ねえ",
    "ルナ",
    "るな",
];

/// タイマー・家電・ポモドーロは音楽にしない。
const NOT_MUSIC: &[&str] = &[
    "タイマー",
    "たいま",
    "timer",
    "ポモドーロ",
    "エアコン",
    "えあこん",
    "暖房",
    "冷房",
    "電気",
    "ライト",
    "テレビ",
    "電話",
    "アラーム",
    "目覚まし",
];

const PAUSE_WORDS: &[&str] = &[
    "一時停止",
    "一時停止して",
    "ポーズ",
    "一回止めて",
    "いったん止めて",
    "音楽一時停止",
    "曲一時停止",
    "音楽ポーズ",
];

const STOP_WORDS: &[&str] = &[
    "止めて",
    "とめて",
    "停止",
    "停止して",
    "ストップ",
    "やめて",
    "音楽止めて",
    "音楽とめて",
    "曲止めて",
    "再生止めて",
    "音楽停止",
    "音楽ストップ",
    "曲ストップ",
    "音楽やめて",
    "曲やめて",
];

const NEXT_WORDS: &[&str] = &[
    "次",
    "つぎ",
    "次の曲",
    "次の歌",
    "次いって",
    "次へ",
    "スキップ",
    "スキップして",
    "曲送り",
];

const RESUME_WORDS: &[&str] = &[
    "再開",
    "再開して",
    "続けて",
    "続き",
    "再生",
    "再生して",
    "再生再開",
    "もう一回",
    "もう一度",
];

/// 聞き取った文が音楽の頼みなしか。タイマー・ポモドーロ・家電は None（そっちの流れに渡す）。
pub fn intent(heard: &str) -> Option<Intent> {
    let heard = strip_lead_wake(heard.trim());
    if heard.is_empty() {
        return None;
    }
    if let Some(query) = play_query(&heard) {
        return Some(Intent::Play { query });
    }
    if let Some(query) = listen_want_query(&heard) {
        return Some(Intent::Play { query });
    }
    let p = normalize(&trim_command(&heard));
    if p.is_empty() || p.chars().count() > MAX_CMD_CHARS {
        return None;
    }
    if matches_any(&p, PAUSE_WORDS) {
        return Some(Intent::Pause);
    }
    if matches_any(&p, STOP_WORDS) {
        return Some(Intent::Stop);
    }
    if matches_any(&p, NEXT_WORDS) {
        return Some(Intent::Next);
    }
    if matches_any(&p, RESUME_WORDS) {
        return Some(Intent::Resume);
    }
    None
}

fn matches_any(polished: &str, words: &[&str]) -> bool {
    words.iter().any(|w| normalize(w) == polished)
}

fn strip_lead_wake(s: &str) -> String {
    let mut t = s.trim().to_string();
    loop {
        let mut next = None;
        for lead in LEADS {
            if let Some(rest) = t.strip_prefix(lead) {
                let rest = rest.trim();
                if !rest.is_empty() {
                    next = Some(rest.to_string());
                    break;
                }
            }
        }
        match next {
            Some(n) => t = n,
            None => break,
        }
    }
    t
}

/// 終わりの「よ」「ね」「ください」などを外す（コマンドの照合用）。
fn trim_command(s: &str) -> String {
    let mut s = s.trim().to_string();
    loop {
        let before = s.clone();
        s = s
            .trim()
            .trim_end_matches([
                'よ', 'ね', 'な', 'わ', '！', '!', '。', '.', '、', ',', '？', '?', ' ', '　',
            ])
            .trim()
            .to_string();
        for tail in ["ください", "下さい", "ちょうだい", "お願い"] {
            if let Some(rest) = s.strip_suffix(tail) {
                if !rest.is_empty() {
                    s = rest.trim().to_string();
                }
            }
        }
        if s == before {
            break;
        }
    }
    s
}

fn play_query(heard: &str) -> Option<String> {
    let s = trim_command(heard);
    let mut query = None;
    for tail in PLAY_TAILS {
        if let Some(q) = s.strip_suffix(tail) {
            query = Some(q.to_string());
            break;
        }
    }
    let q = clean_query(&query?);
    if q.is_empty() || q.chars().count() > MAX_PLAY_CHARS {
        return None;
    }
    if excluded(&q) || duration_only(&q) {
        return None;
    }
    Some(generic_query(&q))
}

/// 「音楽聴きたい」「ジャズ聴きたい」。裸の「聴きたい」や「話を聞きたい」は対象外。
fn listen_want_query(heard: &str) -> Option<String> {
    let s = trim_command(heard);
    let mut query = None;
    for tail in LISTEN_TAILS {
        if let Some(q) = s.strip_suffix(tail) {
            query = Some(q.to_string());
            break;
        }
    }
    let q = clean_query(&query?);
    if q.is_empty() || q.chars().count() > MAX_PLAY_CHARS {
        return None;
    }
    if excluded(&q) || duration_only(&q) {
        return None;
    }
    let n = normalize(&q);
    if LISTEN_MARKS.iter().any(|w| n.contains(&normalize(w))) {
        return Some(generic_query(&q));
    }
    if LISTEN_NOT.iter().any(|w| n == normalize(w) || n.ends_with(&normalize(w))) {
        return None;
    }
    Some(generic_query(&q))
}

fn clean_query(q: &str) -> String {
    let mut q = q.trim().to_string();
    loop {
        let next = q
            .trim()
            .trim_end_matches(['を', 'は', 'が', ' ', '　', '、', ','])
            .trim()
            .to_string();
        if next == q {
            break;
        }
        q = next;
    }
    q
}

fn excluded(query: &str) -> bool {
    let n = normalize(query);
    if n == "声" || n == "こえ" {
        return true;
    }
    NOT_MUSIC.iter().any(|w| n.contains(&normalize(w)))
}

/// 「3分かけて」のように、長さだけならタイマー側に渡す。
fn duration_only(query: &str) -> bool {
    let n: String = normalize(query).chars().filter(|c| *c != 'の').collect();
    let has_unit =
        n.contains('分') || n.contains('秒') || n.contains("時間") || n.contains("じかん");
    if !has_unit {
        return false;
    }
    n.chars().all(|c| {
        c.is_ascii_digit()
            || matches!(
                c,
                '０'
                    ..='９'
                        | '〇'
                        | '零'
                        | '一'
                        | '二'
                        | '三'
                        | '四'
                        | '五'
                        | '六'
                        | '七'
                        | '八'
                        | '九'
                        | '十'
                        | '百'
                        | '分'
                        | '秒'
                        | '時'
                        | '間'
                        | '半'
                        | 'ぷ'
                        | 'ん'
                        | 'ふ'
                        | 'び'
                        | 'ょ'
                        | 'う'
                        | 'じ'
                        | 'か'
            )
    })
}

/// 「何かかけて」は検索語が薄いので「音楽」にする。曲名はそのまま。
fn generic_query(q: &str) -> String {
    let n = normalize(q);
    const THIN: &[&str] = &["何か", "なんか", "なんでも", "適当"];
    if THIN.iter().any(|w| normalize(w) == n) {
        "音楽".to_string()
    } else {
        q.to_string()
    }
}

/// 送る操作。システムの音量を変える効果は無い。
#[derive(Debug, Clone, PartialEq)]
pub enum Effect {
    OpenSearch(String),
    Media(MediaKey),
    /// 再生側の音量だけ（1.0 が元）。システムの音量ではない。
    SetGain(f32),
}

impl Effect {
    fn log_line(&self) -> String {
        match self {
            Effect::OpenSearch(_) => "音楽: YouTube Music の検索をブラウザで開く".to_string(),
            Effect::Media(MediaKey::PlayPause) => {
                "音楽: メディアキー（再生・一時停止）を送る".to_string()
            }
            Effect::Media(MediaKey::Next) => "音楽: メディアキー（次）を送る".to_string(),
            Effect::SetGain(g) if *g < FULL_GAIN => {
                format!("音楽: 再生側の音量を {g:.2} にする（システムの音量は変えない）")
            }
            Effect::SetGain(_) => {
                "音楽: 再生側の音量を 1.00 に戻す（システムの音量は変えない）".to_string()
            }
        }
    }
}

/// メディアキー。再生と一時停止は 1 つのトグル。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaKey {
    PlayPause,
    Next,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Run {
    Idle,
    Playing { hold: Hold },
    Paused,
}

/// 会話のための下げ方。ユーザーが止めた一時停止とは分ける（終わったら戻すのはこちらだけ）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Hold {
    None,
    /// メディアキーで一時停止している（音量を分けられない再生先）
    DuckPause,
    /// 再生側の音量だけを下げている
    DuckGain,
}

struct Action {
    say: &'static str,
    effects: Vec<Effect>,
}

/// 再生の状態。フラグがオフ、またはかけていないときは効果を出さない。
#[derive(Debug, Clone)]
struct Session {
    enabled: bool,
    can_gain: bool,
    service: Service,
    run: Run,
    listening: bool,
    speaking: bool,
    /// 再開と言われたあと、今の聞き取り・発話が終わるまでは下げ直さない
    let_play: bool,
}

impl Default for Session {
    fn default() -> Self {
        Self {
            enabled: DEFAULT_ENABLED,
            can_gain: false,
            service: Service::YouTubeMusic,
            run: Run::Idle,
            listening: false,
            speaking: false,
            let_play: false,
        }
    }
}

impl Session {
    fn youtube() -> Self {
        Self {
            enabled: true,
            can_gain: Service::YouTubeMusic.can_set_gain(),
            ..Self::default()
        }
    }

    /// 試験用。音量を分けて下げられる再生先。
    #[cfg(test)]
    fn with_gain() -> Self {
        Self {
            enabled: true,
            can_gain: true,
            ..Self::default()
        }
    }

    fn enabled(&self) -> bool {
        self.enabled
    }

    fn is_playing(&self) -> bool {
        matches!(self.run, Run::Playing { .. })
    }

    fn request(&mut self, intent: Intent) -> Option<Action> {
        if !self.enabled {
            return None;
        }
        let saved = self.clone();
        let action = self.dispatch(intent);
        if action.is_none() {
            *self = saved;
        }
        action
    }

    fn dispatch(&mut self, intent: Intent) -> Option<Action> {
        match intent {
            Intent::Play { query } => {
                let url = self.service.search_url(&query);
                self.run = Run::Playing { hold: Hold::None };
                self.let_play = false;
                let mut effects = vec![Effect::OpenSearch(url)];
                effects.extend(self.reconcile());
                Some(Action {
                    say: OPENED_LINE,
                    effects,
                })
            }
            Intent::Stop => self.stop(),
            Intent::Pause => self.pause(),
            Intent::Next => self.next_track(),
            Intent::Resume => self.resume(),
        }
    }

    fn stop(&mut self) -> Option<Action> {
        let effects = match self.run {
            Run::Idle => return None,
            Run::Paused
            | Run::Playing {
                hold: Hold::DuckPause,
            } => Vec::new(),
            Run::Playing { hold: Hold::None } => vec![Effect::Media(MediaKey::PlayPause)],
            Run::Playing {
                hold: Hold::DuckGain,
            } => {
                vec![
                    Effect::SetGain(FULL_GAIN),
                    Effect::Media(MediaKey::PlayPause),
                ]
            }
        };
        self.run = Run::Idle;
        self.let_play = false;
        Some(Action {
            say: STOPPED_LINE,
            effects,
        })
    }

    fn pause(&mut self) -> Option<Action> {
        let effects = match self.run {
            Run::Playing { hold: Hold::None } => vec![Effect::Media(MediaKey::PlayPause)],
            Run::Playing {
                hold: Hold::DuckPause,
            } => Vec::new(),
            Run::Playing {
                hold: Hold::DuckGain,
            } => {
                vec![
                    Effect::SetGain(FULL_GAIN),
                    Effect::Media(MediaKey::PlayPause),
                ]
            }
            _ => return None,
        };
        self.run = Run::Paused;
        self.let_play = false;
        Some(Action {
            say: PAUSED_LINE,
            effects,
        })
    }

    fn next_track(&mut self) -> Option<Action> {
        match self.run {
            Run::Idle => None,
            _ => Some(Action {
                say: NEXT_LINE,
                effects: vec![Effect::Media(MediaKey::Next)],
            }),
        }
    }

    fn resume(&mut self) -> Option<Action> {
        match self.run {
            Run::Paused => {
                self.run = Run::Playing { hold: Hold::None };
                self.let_play = self.listening || self.speaking;
                Some(Action {
                    say: RESUME_LINE,
                    effects: vec![Effect::Media(MediaKey::PlayPause)],
                })
            }
            Run::Playing {
                hold: Hold::DuckPause,
            } => {
                self.let_play = true;
                self.run = Run::Playing { hold: Hold::None };
                Some(Action {
                    say: RESUME_LINE,
                    effects: vec![Effect::Media(MediaKey::PlayPause)],
                })
            }
            Run::Playing {
                hold: Hold::DuckGain,
            } => {
                self.let_play = true;
                self.run = Run::Playing { hold: Hold::None };
                Some(Action {
                    say: RESUME_LINE,
                    effects: vec![Effect::SetGain(FULL_GAIN)],
                })
            }
            _ => None,
        }
    }

    /// 聞いている・話しているかが変わったときだけ、下げ・戻しを出す。
    /// かけていないとき（待ち・ユーザーの一時停止）は空。
    fn sync(&mut self, listening: bool, speaking: bool) -> Vec<Effect> {
        if !self.enabled {
            return Vec::new();
        }
        let changed = self.listening != listening || self.speaking != speaking;
        self.listening = listening;
        self.speaking = speaking;
        if !listening && !speaking {
            self.let_play = false;
        }
        if !changed || !self.is_playing() {
            return Vec::new();
        }
        self.reconcile()
    }

    fn wants_duck(&self) -> bool {
        if self.let_play {
            return false;
        }
        self.is_playing() && (self.listening || self.speaking)
    }

    fn reconcile(&mut self) -> Vec<Effect> {
        let want = self.wants_duck();
        let hold = match self.run {
            Run::Playing { hold } => hold,
            _ => return Vec::new(),
        };
        let have = matches!(hold, Hold::DuckPause | Hold::DuckGain);
        if want == have {
            return Vec::new();
        }
        if want {
            if self.can_gain {
                self.run = Run::Playing {
                    hold: Hold::DuckGain,
                };
                vec![Effect::SetGain(DUCK_GAIN)]
            } else {
                self.run = Run::Playing {
                    hold: Hold::DuckPause,
                };
                vec![Effect::Media(MediaKey::PlayPause)]
            }
        } else {
            self.run = Run::Playing { hold: Hold::None };
            match hold {
                Hold::DuckGain => vec![Effect::SetGain(FULL_GAIN)],
                Hold::DuckPause => vec![Effect::Media(MediaKey::PlayPause)],
                Hold::None => Vec::new(),
            }
        }
    }
}

/// 声に出す返事。`notes` は記録用（検索語そのものは書かない）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Answer {
    pub intent: Intent,
    pub say: String,
    pub notes: Vec<String>,
    pub happy: bool,
}

/// 常駐が持つ音楽。`--music` のときだけ [`LiveCfg`] に載せる。
pub struct Music {
    session: Session,
    apply: fn(&Effect) -> Result<(), String>,
}

impl fmt::Debug for Music {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Music")
            .field("enabled", &self.session.enabled)
            .field("playing", &self.session.is_playing())
            .finish()
    }
}

impl Music {
    /// YouTube Music。再生側の音量は分けられないので、会話中は一時停止して戻す。
    pub fn youtube() -> Self {
        Self {
            session: Session::youtube(),
            apply: plat::apply,
        }
    }

    #[cfg(test)]
    fn new(session: Session, apply: fn(&Effect) -> Result<(), String>) -> Self {
        Self { session, apply }
    }

    #[cfg(test)]
    fn is_playing(&self) -> bool {
        self.session.is_playing()
    }

    /// 音楽の頼みなら返事。オフ・音楽でない文・かけていないときの「止めて」などは None。
    pub fn hear(&mut self, heard: &str) -> Option<Answer> {
        if !self.session.enabled() {
            return None;
        }
        let intent = intent(heard)?;
        let snap = self.session.clone();
        let action = self.session.request(intent.clone())?;
        let mut notes = Vec::new();
        for e in &action.effects {
            notes.push(e.log_line());
            if let Err(err) = (self.apply)(e) {
                notes.push(format!("音楽: {err}"));
                self.session = snap;
                let say = if matches!(e, Effect::OpenSearch(_)) {
                    OPEN_FAILED_LINE
                } else {
                    notes.push("音楽: 送れなかったので、前の状態のまま".to_string());
                    FAILED_LINE
                };
                return Some(Answer {
                    intent,
                    say: say.to_string(),
                    notes,
                    happy: false,
                });
            }
        }
        let happy = matches!(intent, Intent::Play { .. } | Intent::Resume);
        Some(Answer {
            intent,
            say: action.say.to_string(),
            notes,
            happy,
        })
    }

    /// 聞いている・話している間だけ下げる。オフ、またはかけていないときは空。
    pub fn sync(&mut self, listening: bool, speaking: bool) -> Vec<String> {
        let snap = self.session.clone();
        let effects = self.session.sync(listening, speaking);
        if effects.is_empty() {
            return Vec::new();
        }
        let busy = listening || speaking;
        let mut notes = vec![if busy {
            if self.session.can_gain {
                "音楽: 聞いているか話しているので、再生側の音量だけを下げる（システムの音量は変えない）"
                    .to_string()
            } else {
                "音楽: 聞いているか話しているので、音楽を一時停止する（再生側の音量は分けられない。システムの音量は変えない）"
                    .to_string()
            }
        } else if self.session.can_gain {
            "音楽: 聞き終えた・話し終えたので、再生側の音量を元に戻す（システムの音量は変えない）"
                .to_string()
        } else {
            "音楽: 聞き終えた・話し終えたので、音楽を戻す".to_string()
        }];
        for e in &effects {
            notes.push(e.log_line());
            if let Err(err) = (self.apply)(e) {
                notes.push(format!("音楽: {err}"));
                self.session = snap;
                notes.push("音楽: 送れなかったので、下げたことにはしない".to_string());
                break;
            }
        }
        notes
    }
}

/// ブラウザとメディアキー。試験はここを呼ばず、状態の移りだけを見る。
mod plat {
    use super::{Effect, MediaKey};

    pub(super) fn apply(effect: &Effect) -> Result<(), String> {
        match effect {
            Effect::OpenSearch(url) => open_url(url),
            Effect::Media(key) => send_media(*key),
            Effect::SetGain(gain) => set_gain(*gain),
        }
    }

    pub(super) fn open_url(url: &str) -> Result<(), String> {
        if !url.starts_with("https://music.youtube.com/search?") {
            return Err("開く先は YouTube Music の検索だけ".into());
        }
        #[cfg(target_os = "macos")]
        {
            launch_open(url)
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = url;
            Err("検索を開くのは Mac だけ".into())
        }
    }

    #[cfg(target_os = "macos")]
    fn launch_open(url: &str) -> Result<(), String> {
        let out = std::process::Command::new("/usr/bin/open")
            .arg("--")
            .arg(url)
            .output()
            .map_err(|e| format!("検索を開けない: {e}"))?;
        if out.status.success() {
            Ok(())
        } else {
            let err = String::from_utf8_lossy(&out.stderr);
            let err = err.trim();
            if err.is_empty() {
                Err(format!("検索を開けない（open が {}）", out.status))
            } else {
                Err(format!("検索を開けない: {err}"))
            }
        }
    }

    /// 再生側の音量だけを変える公開の方法が無いので、ここでは何も変えない。
    /// システムの音量（マスター）は触らない。
    pub(super) fn set_gain(gain: f32) -> Result<(), String> {
        let _ = gain;
        Err("再生側の音量だけを変える公開の方法が無いので、システムの音量は変えない".into())
    }

    pub(super) fn send_media(key: MediaKey) -> Result<(), String> {
        #[cfg(target_os = "macos")]
        {
            mac::post(key)
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = key;
            Err("メディアキーを送るのは Mac だけ".into())
        }
    }

    /// システムの補助キー（再生・次）を HID に送る。now-playing は読まない。
    #[cfg(target_os = "macos")]
    mod mac {
        use super::MediaKey;
        use std::ffi::{c_char, c_void, CString};
        use std::sync::Once;

        /// `NX_KEYTYPE_PLAY`（再生・一時停止のトグル）
        const KEY_PLAY: u16 = 16;
        /// `NX_KEYTYPE_NEXT`
        const KEY_NEXT: u16 = 17;
        /// `NSEventTypeSystemDefined`
        const SYSTEM_DEFINED: u64 = 14;
        /// `NX_SUBTYPE_AUX_CONTROL_BUTTONS`
        const AUX_BUTTONS: i16 = 8;
        /// `kCGHIDEventTap`
        const HID_TAP: u32 = 0;

        #[repr(C)]
        #[derive(Clone, Copy)]
        struct NsPoint {
            x: f64,
            y: f64,
        }

        #[link(name = "objc", kind = "dylib")]
        extern "C" {
            fn objc_getClass(name: *const c_char) -> *mut c_void;
            fn sel_registerName(name: *const c_char) -> *mut c_void;
            /// 宣言は 1 つ。呼び先ごとに型付き関数ポインタへキャストする
            /// （同じシンボルを別シグネチャで 2 度宣言すると `clashing_extern_declarations`）
            fn objc_msgSend();
        }

        type Send0 = unsafe extern "C" fn(*mut c_void, *mut c_void) -> *mut c_void;
        type SendOther = unsafe extern "C" fn(
            *mut c_void,
            *mut c_void,
            u64,
            NsPoint,
            u64,
            f64,
            isize,
            *mut c_void,
            i16,
            isize,
            isize,
        ) -> *mut c_void;

        #[link(name = "AppKit", kind = "framework")]
        extern "C" {
            fn NSApplicationLoad() -> u8;
        }

        #[link(name = "CoreGraphics", kind = "framework")]
        extern "C" {
            fn CGEventPost(tap: u32, event: *mut c_void);
        }

        pub(super) fn post(key: MediaKey) -> Result<(), String> {
            static LOAD: Once = Once::new();
            LOAD.call_once(|| unsafe {
                NSApplicationLoad();
            });
            let code = match key {
                MediaKey::PlayPause => KEY_PLAY,
                MediaKey::Next => KEY_NEXT,
            };
            unsafe { post_both(code) }
        }

        unsafe fn post_both(code: u16) -> Result<(), String> {
            let pool = msg0("NSAutoreleasePool", "new")?;
            let down = other_event(code, true)?;
            post_cg(down)?;
            let up = other_event(code, false)?;
            post_cg(up)?;
            let _ = msg0_id(pool, "drain");
            Ok(())
        }

        unsafe fn other_event(code: u16, down: bool) -> Result<*mut c_void, String> {
            let cls = class("NSEvent")?;
            let sel = sel(
                "otherEventWithType:location:modifierFlags:timestamp:windowNumber:context:subtype:data1:data2:",
            )?;
            let flag: isize = if down { 0x0a } else { 0x0b };
            let mods: u64 = if down { 0xa00 } else { 0xb00 };
            let data1 = ((code as isize) << 16) | (flag << 8);
            let send: SendOther = std::mem::transmute(objc_msgSend as *const ());
            let ev = send(
                cls,
                sel,
                SYSTEM_DEFINED,
                NsPoint { x: 0.0, y: 0.0 },
                mods,
                0.0,
                0,
                std::ptr::null_mut(),
                AUX_BUTTONS,
                data1,
                -1,
            );
            if ev.is_null() {
                Err("メディアキーのイベントを作れない".into())
            } else {
                Ok(ev)
            }
        }

        unsafe fn post_cg(event: *mut c_void) -> Result<(), String> {
            let cg = msg0_id(event, "CGEvent")?;
            CGEventPost(HID_TAP, cg);
            Ok(())
        }

        unsafe fn msg0(cls_name: &str, sel_name: &str) -> Result<*mut c_void, String> {
            let cls = class(cls_name)?;
            msg0_id(cls, sel_name)
        }

        unsafe fn msg0_id(recv: *mut c_void, sel_name: &str) -> Result<*mut c_void, String> {
            let sel = sel(sel_name)?;
            let send: Send0 = std::mem::transmute(objc_msgSend as *const ());
            let v = send(recv, sel);
            if v.is_null() {
                Err(format!("メディアキーを送れない（{sel_name}）"))
            } else {
                Ok(v)
            }
        }

        unsafe fn class(name: &str) -> Result<*mut c_void, String> {
            let c = CString::new(name).map_err(|_| "名前が空".to_string())?;
            let cls = objc_getClass(c.as_ptr());
            if cls.is_null() {
                Err(format!("メディアキーを送れない（{name} が無い）"))
            } else {
                Ok(cls)
            }
        }

        unsafe fn sel(name: &str) -> Result<*mut c_void, String> {
            let c = CString::new(name).map_err(|_| "名前が空".to_string())?;
            let s = sel_registerName(c.as_ptr());
            if s.is_null() {
                Err("メディアキーを送れない".into())
            } else {
                Ok(s)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ok(_: &Effect) -> Result<(), String> {
        Ok(())
    }

    fn play(q: &str) -> Option<Intent> {
        Some(Intent::Play {
            query: q.to_string(),
        })
    }

    #[test]
    fn parses_kakeru_stop_next_and_resume() {
        let cases = [
            ("ジャズかけて", play("ジャズ")),
            ("音楽かけて", play("音楽")),
            ("ボカロの曲をかけて", play("ボカロの曲")),
            ("ルナ、音楽かけて", play("音楽")),
            ("おすすめの曲を流して", play("おすすめの曲")),
            ("この曲再生して", play("この曲")),
            ("何かかけて", play("音楽")),
            ("ジャズかけてね", play("ジャズ")),
            ("ジャズかけてください", play("ジャズ")),
            ("音楽かけてほしい", play("音楽")),
            ("ジャズかけてくれる", play("ジャズ")),
            ("曲を流してほしい", play("曲")),
            ("音楽聴きたい", play("音楽")),
            ("歌が聞きたい", play("歌")),
            ("ジャズ聴きたい", play("ジャズ")),
            ("ボカロの曲聴きたい", play("ボカロの曲")),
            ("止めて", Some(Intent::Stop)),
            ("音楽止めて", Some(Intent::Stop)),
            ("止めてね", Some(Intent::Stop)),
            ("一時停止", Some(Intent::Pause)),
            ("ポーズ", Some(Intent::Pause)),
            ("次", Some(Intent::Next)),
            ("次の曲", Some(Intent::Next)),
            ("次の曲お願い", Some(Intent::Next)),
            ("スキップ", Some(Intent::Next)),
            ("再開", Some(Intent::Resume)),
            ("再開して", Some(Intent::Resume)),
            ("再生して", Some(Intent::Resume)),
            ("5分のタイマーかけて", None),
            ("3分かけて", None),
            ("ポモドーロ止めて", None),
            ("エアコンかけて", None),
            ("声をかけて", None),
            ("今日はいい天気だね", None),
            ("", None),
            ("かけて", None),
            ("音楽", None),
            ("音楽どう思う", None),
            ("聴きたい", None),
            ("聞きたい", None),
            ("話を聞きたい", None),
            ("意見を聞きたい", None),
            ("もうちょっと聞きたい", None),
        ];
        for (s, want) in cases {
            assert_eq!(intent(s), want, "{s}");
        }
    }

    #[test]
    fn search_url_is_encoded_youtube_music() {
        assert_eq!(
            youtube_music_search_url("ジャズ"),
            "https://music.youtube.com/search?q=%E3%82%B8%E3%83%A3%E3%82%BA"
        );
        assert_eq!(
            youtube_music_search_url("jazz pop"),
            "https://music.youtube.com/search?q=jazz%20pop"
        );
        assert_eq!(
            youtube_music_search_url("a&b"),
            "https://music.youtube.com/search?q=a%26b"
        );
        assert_eq!(
            Service::YouTubeMusic.search_url("ジャズ"),
            youtube_music_search_url("ジャズ")
        );
        assert!(!Service::YouTubeMusic.can_set_gain());
    }

    #[test]
    fn flag_off_does_nothing() {
        let mut s = Session::default();
        assert_eq!(s.enabled(), DEFAULT_ENABLED);
        assert!(!s.enabled());
        assert!(s
            .request(Intent::Play {
                query: "ジャズ".into(),
            })
            .is_none());
        assert!(s.request(Intent::Stop).is_none());
        assert!(s.sync(true, true).is_empty());
        assert!(!s.is_playing());

        fn boom(_: &Effect) -> Result<(), String> {
            panic!("オフなのに効果を送った");
        }
        let mut m = Music::new(Session::default(), boom);
        assert!(m.hear("音楽かけて").is_none());
        assert!(m.hear("止めて").is_none());
        assert!(m.sync(true, true).is_empty());
    }

    #[test]
    fn idle_transport_does_nothing_until_something_is_playing() {
        let mut s = Session::youtube();
        assert!(s.request(Intent::Stop).is_none());
        assert!(s.request(Intent::Pause).is_none());
        assert!(s.request(Intent::Next).is_none());
        assert!(s.request(Intent::Resume).is_none());
        assert!(s.sync(true, false).is_empty());
        assert!(s.sync(false, true).is_empty());
        let mut m = Music::new(Session::youtube(), ok);
        assert!(m.hear("止めて").is_none());
        assert!(m.hear("次").is_none());
        assert!(m.hear("再開").is_none());
        assert!(m.sync(true, true).is_empty());
    }

    #[test]
    fn play_opens_the_search_and_does_not_name_a_track() {
        let mut s = Session::youtube();
        let a = s
            .request(Intent::Play {
                query: "ジャズ".into(),
            })
            .unwrap();
        assert_eq!(a.say, OPENED_LINE);
        assert_eq!(
            a.effects,
            vec![Effect::OpenSearch(youtube_music_search_url("ジャズ"))]
        );
        assert!(s.is_playing());
        assert!(!a.say.contains("ジャズ"));

        let mut m = Music::new(Session::youtube(), ok);
        let ans = m.hear("ジャズかけて").unwrap();
        assert_eq!(ans.say, OPENED_LINE);
        assert!(ans.happy);
        assert!(ans.notes.iter().any(|n| n.contains("検索")));
        assert!(ans.notes.iter().all(|n| !n.contains("ジャズ")));
        assert!(m.is_playing());
    }

    #[test]
    fn failed_open_says_so_and_stays_idle() {
        fn fail(e: &Effect) -> Result<(), String> {
            match e {
                Effect::OpenSearch(_) => Err("開かない".into()),
                _ => Ok(()),
            }
        }
        let mut m = Music::new(Session::youtube(), fail);
        let ans = m.hear("音楽かけて").unwrap();
        assert_eq!(ans.say, OPEN_FAILED_LINE);
        assert!(!ans.happy);
        assert!(!m.is_playing());
        assert!(m.sync(true, true).is_empty());
    }

    #[test]
    fn duck_and_restore_by_pausing_when_gain_is_unavailable() {
        let mut s = Session::youtube();
        s.request(Intent::Play {
            query: "音楽".into(),
        })
        .unwrap();
        assert_eq!(
            s.sync(true, false),
            vec![Effect::Media(MediaKey::PlayPause)]
        );
        assert!(matches!(
            s.run,
            Run::Playing {
                hold: Hold::DuckPause
            }
        ));
        // 聞いたまま話し始めても、もう下げているので足さない
        assert!(s.sync(true, true).is_empty());
        // 聞き終えても話している間は下げたまま
        assert!(s.sync(false, true).is_empty());
        assert_eq!(
            s.sync(false, false),
            vec![Effect::Media(MediaKey::PlayPause)]
        );
        assert!(matches!(s.run, Run::Playing { hold: Hold::None }));
    }

    #[test]
    fn duck_and_restore_gain_without_a_media_key() {
        let mut s = Session::with_gain();
        s.request(Intent::Play {
            query: "音楽".into(),
        })
        .unwrap();
        assert_eq!(s.sync(false, true), vec![Effect::SetGain(DUCK_GAIN)]);
        assert!(s.sync(true, true).is_empty());
        assert_eq!(s.sync(false, false), vec![Effect::SetGain(FULL_GAIN)]);
        assert!(s
            .sync(true, false)
            .iter()
            .all(|e| !matches!(e, Effect::Media(_))));
    }

    #[test]
    fn stop_while_duck_paused_does_not_send_another_toggle() {
        let mut s = Session::youtube();
        s.request(Intent::Play {
            query: "音楽".into(),
        })
        .unwrap();
        s.sync(true, false);
        let a = s.request(Intent::Stop).unwrap();
        assert!(a.effects.is_empty(), "{:?}", a.effects);
        assert!(!s.is_playing());
        assert!(s.sync(true, false).is_empty());
        assert!(s.sync(false, true).is_empty());
    }

    #[test]
    fn stop_while_gain_ducked_restores_then_pauses() {
        let mut s = Session::with_gain();
        s.request(Intent::Play {
            query: "音楽".into(),
        })
        .unwrap();
        s.sync(false, true);
        let a = s.request(Intent::Stop).unwrap();
        assert_eq!(
            a.effects,
            vec![
                Effect::SetGain(FULL_GAIN),
                Effect::Media(MediaKey::PlayPause),
            ]
        );
        assert!(!s.is_playing());
        assert!(s.sync(false, true).is_empty());
    }

    #[test]
    fn pause_next_and_resume_round_trip() {
        let mut m = Music::new(Session::youtube(), ok);
        m.hear("音楽かけて").unwrap();
        let paused = m.hear("一時停止").unwrap();
        assert_eq!(paused.say, PAUSED_LINE);
        assert!(!m.is_playing());
        assert!(m.hear("次").is_some());
        let again = m.hear("再開").unwrap();
        assert_eq!(again.say, RESUME_LINE);
        assert!(again.happy);
        assert!(m.is_playing());
        let stopped = m.hear("止めて").unwrap();
        assert_eq!(stopped.say, STOPPED_LINE);
        assert!(!m.is_playing());
        assert!(m.hear("次").is_none());
    }

    #[test]
    fn resume_during_listen_does_not_duck_again_until_the_next_listen() {
        let mut s = Session::youtube();
        s.request(Intent::Play {
            query: "音楽".into(),
        })
        .unwrap();
        s.request(Intent::Pause).unwrap();
        assert!(s.sync(true, false).is_empty());
        let a = s.request(Intent::Resume).unwrap();
        assert_eq!(a.effects, vec![Effect::Media(MediaKey::PlayPause)]);
        assert!(s.sync(true, false).is_empty());
        assert!(s.sync(false, false).is_empty());
        assert_eq!(
            s.sync(true, false),
            vec![Effect::Media(MediaKey::PlayPause)]
        );
    }

    #[test]
    fn open_url_refuses_other_hosts_and_set_gain_does_not_change_master() {
        let err = plat::open_url("https://example.com").unwrap_err();
        assert!(err.contains("YouTube Music"), "{err}");
        let err = plat::set_gain(0.2).unwrap_err();
        assert!(err.contains("システム"), "{err}");
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn media_key_is_not_sent_off_mac() {
        assert!(plat::send_media(MediaKey::PlayPause).is_err());
        assert!(plat::send_media(MediaKey::Next).is_err());
        let err = plat::open_url(&youtube_music_search_url("ジャズ")).unwrap_err();
        assert!(err.contains("Mac"), "{err}");
    }
}
