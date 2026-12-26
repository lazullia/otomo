//! r19: 呼びかけで聞き始める（DC-ASR-9。オーナーの回答 Q4 = 設計の案の (d)、Q5 = 仮の言葉・設定で変えられる。2026-11-04 07:28 JST）。
//!
//! - 声の文で照合（常駐の既定）: 話し終えごとに Haas で聞き取り、文の頭が呼びかけの言葉のときだけ答える。
//!   呼びかけでない文は捨てる（記録・送信・保存・LLM のどれにも渡さない。記録には「捨てた」ことと長さだけ）
//! - 呼びかけだけで用件が無いときは短い決まった返事をして、用件を待つ聞き取りの窓（既定 8 秒）を開ける
//! - ボタン（窓が前にあるときのスペースキー・窓のクリック）: 次の 1 回は呼びかけなしで受け付ける
//! - 照合は、カタカナ→ひらがな・全角→半角・小書きの仮名・長音・句読点・空白を揃えてから頭で比べる。漢字の書き方の揺れは
//!   呼びかけの言葉に書き方を並べて扱う（例 `コハク|琥珀`）。「ねえ」などの前置きは飛ばす。1 字までの違いを許すかは選べる
//! - 既定の言葉「ルナ」（r73。2026-11-08 にオーナーが「コハク」から替えた。「コハク」はスピーカーフォン・Haas で「東博」「告白」「紅白」と聞き取られた。前置きに「ねえ」）。r19〜r72 は「コハク」。r20 でオーナーの回答により状態は確定（2026-11-04 08:08〜08:11 JST）。1 字の違いを許すのは既定で切る（状態は確定）。`--wake` か設定ファイル（`wake.conf`）で変える（README §3）

/// 既定の呼びかけの言葉（r20 で状態は確定。書き方の揺れを `|` で並べる）
/// r89: 名前だけを言うと Haas が人の名前の漢字で書く（読み上げの声で「瑠那」「瑠奈ちゃん」。`docs/records/history.md` §95）ので、漢字の書き方も並べる
/// r101: 合成の声の「おはよう、ルナちゃん」が「瑠菜ちゃん」になった（§107）ので「瑠菜」も足す
pub const DEFAULT_PHRASES: &str = "ルナ|るな|瑠那|瑠奈|瑠菜|留奈|琉奈|琉那|流奈";
/// r89: 名前の後に付けても呼びかけの一部とみなす言葉（「ルナちゃん」だけなら呼びかけだけ）
const HONORIFICS: &[&str] = &["ちゃん", "チャン", "さん", "くん", "さま", "様"];
/// 既定の、呼びかけだけのときの返事。2026-11-22: `|` で並べた中から、続けて同じにならないように選ぶ
/// （設定の `reply` も `|` で並べられる。声はどれも起動のときに前もって作る）
pub const DEFAULT_REPLY: &str = "はい、なあに？|はーい、どうしたの？|ん、呼んだ？|なあに？|はいはーい";
/// 2026-11-22: 既定の返事のときだけ、時間帯で足す返事（始めの時・終わりの時（含まない）・文）。窓の中なら半分はこれ
pub const TIME_REPLIES: &[(u8, u8, &str)] = &[
    (5, 10, "おはよ、どうしたの？"),
    (0, 4, "はーい、まだ起きてたの？"),
];
/// 既定の聞き取りの窓（ms）
pub const DEFAULT_WINDOW_MS: u64 = 8_000;
/// r76: 返事を話し終えたあと、呼びかけなしで聞く窓（ms）。2026-11-08 のオーナーの回答 Q1「8 秒で一旦良き」。0 で開けない
pub const DEFAULT_FOLLOW_MS: u64 = 8_000;
/// 飛ばす前置き（揃えた後の形）
const FILLERS: &[&str] = &[
    "ねえねえ",
    "ねえ",
    "ねね",
    "ね",
    "おい",
    "あのね",
    "あの",
    "えっと",
    "えと",
    "ちょっと",
    "はい",
    // r114: 2026-11-12 に「じゃあルナ寝るね」が呼びかけにならなかったので足した
    "じやあ", // じゃあ（小さい字は揃えると大きくなる）
    "じや",
    "あのさ",
    "ほら",
    "よし",
];

/// 1 字を揃える（落とす字は None）。
fn norm_char(c: char) -> Option<char> {
    let c = match c as u32 {
        0xFF01..=0xFF5E => char::from_u32(c as u32 - 0xFEE0).unwrap_or(c),
        0x30A1..=0x30F6 => char::from_u32(c as u32 - 0x60).unwrap_or(c),
        _ => c,
    };
    let c = match c {
        'ぁ' => 'あ',
        'ぃ' => 'い',
        'ぅ' => 'う',
        'ぇ' => 'え',
        'ぉ' => 'お',
        'ゃ' => 'や',
        'ゅ' => 'ゆ',
        'ょ' => 'よ',
        'ゎ' => 'わ',
        'ゕ' => 'か',
        'ゖ' => 'け',
        _ => c,
    };
    let keep = matches!(c as u32, 0x3041..=0x3096 | 0x3400..=0x4DBF | 0x4E00..=0x9FFF)
        || c == '々'
        || c.is_ascii_alphanumeric();
    keep.then(|| c.to_ascii_lowercase())
}

/// 揃えた文字の並びと、それぞれの字がもとの文のどこで終わるか（バイト）。
pub(crate) fn norm_map(s: &str) -> (Vec<char>, Vec<usize>) {
    let mut v = Vec::new();
    let mut ends = Vec::new();
    for (i, c) in s.char_indices() {
        if let Some(n) = norm_char(c) {
            v.push(n);
            ends.push(i + c.len_utf8());
        }
    }
    (v, ends)
}

/// 揃えた文（照合用。テストと記録の長さに使う）。
pub fn normalize(s: &str) -> String {
    norm_map(s).0.into_iter().collect()
}

/// r74: かな 1 字の音（子音の組・母音）。揃えた後の字（ひらがな・小書きは大きく）だけ。かなでなければ None。
/// 「ん」「っ」は母音なし（`'-'`）の 1 拍として持つ。
fn kana_cv(c: char) -> Option<(&'static str, char)> {
    // 行ごとに あいうえお の順。無い字は「・」
    const ROWS: &[(&str, &str)] = &[
        ("", "あいうえお"),
        ("k", "かきくけこ"),
        ("g", "がぎぐげご"),
        ("s", "さしすせそ"),
        ("z", "ざじずぜぞ"),
        ("t", "たちつてと"),
        ("d", "だぢづでど"),
        ("n", "なにぬねの"),
        ("h", "はひふへほ"),
        ("b", "ばびぶべぼ"),
        ("p", "ぱぴぷぺぽ"),
        ("m", "まみむめも"),
        ("y", "や・ゆ・よ"),
        ("r", "らりるれろ"),
        ("w", "わゐ・ゑを"),
    ];
    match c {
        'ん' => return Some(("N", '-')),
        'っ' => return Some(("Q", '-')),
        'ゔ' => return Some(("v", 'u')),
        _ => {}
    }
    ROWS.iter().find_map(|(cons, row)| {
        row.chars()
            .position(|k| k == c && k != '・')
            .map(|i| (*cons, ['a', 'i', 'u', 'e', 'o'][i]))
    })
}

/// r74: 音の近さ。同じ拍の数で、どの拍も子音が同じ、母音の違いが 1 拍まで（2 拍以上の言葉だけ。全部かなのときだけ）。
/// 例: 「るな」に「れな」「らな」は当たる、「なる」「るん」「瑠奈」は当たらない。
fn sound_close(a: &[char], p: &[char]) -> bool {
    if p.len() < 2 || a.len() != p.len() {
        return false;
    }
    let mut vowel_diff = 0;
    for (&x, &y) in a.iter().zip(p) {
        let (Some((cx, vx)), Some((cy, vy))) = (kana_cv(x), kana_cv(y)) else {
            return false;
        };
        if cx != cy {
            return false;
        }
        vowel_diff += usize::from(vx != vy);
    }
    vowel_diff <= 1
}

/// 2026-11-11: 文がまるごと名前だけで、最初の拍の子音だけが違う（母音は同じ。残りは同じ）。速く言った「ルナ」が
/// 「ブナー」「ぶーな」「ウナ」になっていた（2 日半で 5 回、どれも呼びかけのつもり）。文の途中では当てない
/// 2026-11-11 夜: 後ろに「ん」「お」「っ」が 1 つ付いたものも（「べなん」「でなお」。どちらも呼びかけのつもりで、
/// 次の「ルーノ」でやっと通っていた）
fn first_consonant_slip(a: &[char], p: &[char]) -> bool {
    let a = match a.split_last() {
        Some((l, head)) if a.len() == p.len() + 1 && "んおっ".contains(*l) => head,
        _ => a,
    };
    if p.len() < 2 || a.len() != p.len() || a[1..] != p[1..] || a[0] == p[0] {
        return false;
    }
    let (Some((_, va)), Some((_, vp))) = (kana_cv(a[0]), kana_cv(p[0])) else {
        return false;
    };
    va == vp && va != '-' && p[1..].iter().all(|&c| kana_cv(c).is_some())
}

fn edit_distance(a: &[char], b: &[char]) -> usize {
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.iter().enumerate() {
        let mut cur = vec![i + 1; b.len() + 1];
        for (j, cb) in b.iter().enumerate() {
            cur[j + 1] = (prev[j] + usize::from(ca != cb))
                .min(prev[j + 1] + 1)
                .min(cur[j] + 1);
        }
        prev = cur;
    }
    prev[b.len()]
}

#[derive(Debug, Clone, PartialEq)]
pub struct WakeCfg {
    /// 呼びかけの言葉（もとの形。照合のときに揃える）
    pub phrases: Vec<String>,
    /// 1 字までの違いを許す（3 字以上の言葉だけ）
    pub fuzzy: bool,
    /// r74: 音の近さで当てる（子音が同じで母音の違いが 1 拍まで。かなの言葉だけ）
    pub sound: bool,
    pub window_ms: u64,
    /// r76: 会話の続きの窓（返事を話し終えたあと、呼びかけなしで聞く ms。0 で開けない）
    pub follow_ms: u64,
    pub reply: String,
    /// r90: 捨てた文も記録に書く（`--wake-log-text`。安定するまでの確かめ用。既定は書かない）
    pub log_text: bool,
    /// r99: 文の終わりの呼びかけ（「明日ってさ、ルナ」）も受け付ける（`--wake-tail`。既定オフ）。
    /// 読点・空白などのすぐ後に、言葉がそのまま（揺れなし）で来たときだけ（「触るな」の「るな」を拾わない）
    pub tail: bool,
    pub retry_quiet: bool,
}

impl Default for WakeCfg {
    fn default() -> Self {
        Self {
            phrases: split_phrases(DEFAULT_PHRASES),
            fuzzy: false,
            sound: false,
            window_ms: DEFAULT_WINDOW_MS,
            follow_ms: DEFAULT_FOLLOW_MS,
            reply: DEFAULT_REPLY.into(),
            log_text: false,
            tail: false,
            retry_quiet: true,
        }
    }
}

pub fn split_phrases(s: &str) -> Vec<String> {
    s.split(['|', ',', '、'])
        .map(|p| p.trim().to_string())
        .filter(|p| !normalize(p).is_empty())
        .collect()
}

impl WakeCfg {
    /// 設定ファイル（`キー = 値` の行。`#` から後は注。キー: phrases・fuzzy・window・reply）を読んで上書きする。
    /// 読めない行は飛ばし、その知らせを返す。
    pub fn apply_file_text(&mut self, text: &str) -> Vec<String> {
        let mut notes = Vec::new();
        for (n, line) in text.lines().enumerate() {
            let line = line.split('#').next().unwrap_or("").trim();
            if line.is_empty() {
                continue;
            }
            let Some((k, v)) = line.split_once('=') else {
                notes.push(format!("{} 行目を読めない", n + 1));
                continue;
            };
            let (k, v) = (k.trim(), v.trim().trim_matches('"'));
            match k {
                "phrases" | "wake_phrases" => {
                    let p = split_phrases(v);
                    if p.is_empty() {
                        notes.push(format!("{} 行目: 言葉が空", n + 1));
                    } else {
                        self.phrases = p;
                    }
                }
                "fuzzy" => self.fuzzy = matches!(v, "on" | "true" | "1" | "yes"),
                "sound" => self.sound = matches!(v, "on" | "true" | "1" | "yes"),
                "window" => match v.parse::<f64>() {
                    Ok(s) if s > 0.0 => self.window_ms = (s * 1000.0) as u64,
                    _ => notes.push(format!("{} 行目: 秒を読めない", n + 1)),
                },
                "follow" => match v.parse::<f64>() {
                    Ok(s) if s >= 0.0 => self.follow_ms = (s * 1000.0) as u64,
                    _ => notes.push(format!("{} 行目: 秒を読めない", n + 1)),
                },
                "reply" if !v.is_empty() => self.reply = v.to_string(),
                "retry_reply" => match v {
                    "quiet" | "off" => self.retry_quiet = true,
                    "say" | "on" => self.retry_quiet = false,
                    _ => notes.push(format!("{} 行目: retry_reply は quiet か say", n + 1)),
                },
                _ => notes.push(format!("{} 行目: 知らないキー {k}", n + 1)),
            }
        }
        notes
    }

    pub fn describe(&self) -> String {
        format!(
            "呼びかけの言葉 {}（{}）、1 字の違い {}、音の近さ {}、聞き取りの窓 {} 秒、会話の続きの窓 {}、呼びかけだけのときの返事「{}」、聞き直しで拾った呼びかけだけには{}",
            self.phrases.join("|"),
            if self.phrases == split_phrases(DEFAULT_PHRASES) { "既定" } else { "設定" },
            if self.fuzzy { "許す" } else { "許さない" },
            if self.sound { "許す（母音 1 拍まで）" } else { "許さない" },
            self.window_ms as f64 / 1000.0,
            if self.follow_ms > 0 {
                format!("{} 秒", self.follow_ms as f64 / 1000.0)
            } else {
                "開けない".to_string()
            },
            self.reply,
            if self.retry_quiet { "黙って窓を開ける" } else { "返事をする" }
        )
    }
}

impl WakeCfg {
    /// 返事の候補（`|` で分けたもの）
    pub fn replies(&self) -> Vec<&str> {
        let v: Vec<&str> = self.reply.split('|').map(str::trim).filter(|t| !t.is_empty()).collect();
        if v.is_empty() {
            vec![DEFAULT_REPLY.split('|').next().unwrap_or_default()]
        } else {
            v
        }
    }

    /// 前もって声を作る返事（時間帯の返事も）
    pub fn all_replies(&self) -> Vec<&str> {
        let mut v = self.replies();
        if self.reply == DEFAULT_REPLY {
            v.extend(TIME_REPLIES.iter().map(|x| x.2));
        }
        v
    }

    /// 地域の `hour` 時の返事を 1 つ。`roll` は選ぶための乱数、`last` は前の返事（続けて同じにしない）
    pub fn pick_reply(&self, hour: u8, roll: u64, last: Option<&str>) -> String {
        if self.reply == DEFAULT_REPLY && roll % 2 == 0 {
            if let Some(t) = TIME_REPLIES
                .iter()
                .find(|(a, b, t)| (*a..*b).contains(&hour) && last != Some(*t))
            {
                return t.2.to_string();
            }
        }
        let v: Vec<&str> = self.replies().into_iter().filter(|t| last != Some(*t)).collect();
        match v.len() {
            0 => self.replies()[0].to_string(),
            n => v[(roll / 2) as usize % n].to_string(),
        }
    }
}

/// 照合の結果。
#[derive(Debug, Clone, PartialEq)]
pub enum Match {
    /// 呼びかけがあった。`rest` は呼びかけの後の用件（もとの文の形。空なら呼びかけだけ）、`fuzzy` は 1 字違いで当てたか、
    /// `sound` は音の近さで当てたか（r74）
    Wake {
        rest: String,
        fuzzy: bool,
        sound: bool,
    },
    /// 呼びかけでない
    No,
}

/// r90: 聞き直す文の長さの上限（揃えた字）。名前だけ・「ねえルナ」・「ルナちゃん」が入る長さ
pub const RETRY_MAX_CHARS: usize = 5;

/// r90: `--haas-keywords` で聞き直す価値がある文か。1〜5 字で、かな・漢字だけ、母音・「ん」だけではない
/// （鼻歌・相づちは「ん」「ああ」「うーん」や英字になりやすく、寄せると「ルナ」になる。2026-11-08 23:16 の常駐）。
/// 2026-11-11: 1 字も（速く言った「ルナ」が「む」「ぐ」「ニ」など 1 字になり、聞き直しもしていなかった）
pub fn worth_retry(text: &str) -> bool {
    let n: Vec<char> = normalize(text).chars().collect();
    (1..=RETRY_MAX_CHARS).contains(&n.len())
        && n.iter().all(|c| !c.is_ascii())
        && n.iter().any(|c| !"あいうえおんっ".contains(*c))
}

/// r89: 呼びかけの後の残り（もとの文の形、区切りの前）を整える。名前にすぐ続いて区切り（句読点・空白・終わり）で
/// 終わる「ちゃん」などは落とす（「ルナ、さんま」「ルナちゃんと聞いて」は落とさない）。伸ばした音・母音 1 字だけ
/// （「ルナー」→「ルノア」の「ア」）なら空にする
fn tidy_rest(rest: &str) -> String {
    let mut r = rest;
    for h in HONORIFICS {
        if let Some(x) = r.strip_prefix(h) {
            if x.chars().next().is_none_or(|c| norm_char(c).is_none()) {
                r = x;
            }
            break;
        }
    }
    let r = r
        .trim_start_matches(|c: char| norm_char(c).is_none())
        .trim_end();
    let n: Vec<char> = normalize(r).chars().collect();
    if n.len() <= 1 && n.iter().all(|c| "あいうえおん".contains(*c)) {
        return String::new();
    }
    r.to_string()
}

/// 文の頭が呼びかけかを見る。
pub fn match_wake(cfg: &WakeCfg, text: &str) -> Match {
    let (t, ends) = norm_map(text);
    // 前置きを飛ばした始まりの候補（0 を含む）
    let mut starts = vec![0usize];
    let mut k = 0;
    while k < starts.len() {
        let s = starts[k];
        for f in FILLERS {
            let f: Vec<char> = f.chars().collect();
            if t.len() >= s + f.len()
                && t[s..s + f.len()] == f[..]
                && !starts.contains(&(s + f.len()))
            {
                starts.push(s + f.len());
            }
        }
        k += 1;
    }
    let rest_from = |end: usize| -> String {
        let b = if end == 0 { 0 } else { ends[end - 1] };
        tidy_rest(&text[b..])
    };
    let phrases: Vec<Vec<char>> = cfg
        .phrases
        .iter()
        .map(|p| normalize(p).chars().collect())
        .collect();
    for &s in &starts {
        for p in &phrases {
            if t.len() >= s + p.len() && t[s..s + p.len()] == p[..] {
                return Match::Wake {
                    rest: rest_from(s + p.len()),
                    fuzzy: false,
                    sound: false,
                };
            }
        }
    }
    if cfg.sound {
        for &s in &starts {
            for p in &phrases {
                if t.len() >= s + p.len() && sound_close(&t[s..s + p.len()], p) {
                    return Match::Wake {
                        rest: rest_from(s + p.len()),
                        fuzzy: false,
                        sound: true,
                    };
                }
            }
        }
        for p in &phrases {
            if first_consonant_slip(&t, p) {
                return Match::Wake {
                    rest: String::new(),
                    fuzzy: false,
                    sound: true,
                };
            }
        }
        // r115: 崩れた名前の直後に「ー」・句読点・空白があり、その後に用件が続くもの（2026-11-12 朝「べなーおはよう」）。
        // 切れ目が無いもの（「ブナの木」「ぶなしめじ」）は当てない
        for &s in &starts {
            for p in &phrases {
                let e = s + p.len();
                let cut = t.len() > e
                    && text[ends[e - 1]..]
                        .chars()
                        .next()
                        .is_some_and(|c| norm_char(c).is_none());
                if cut && first_consonant_slip(&t[s..e], p) {
                    return Match::Wake {
                        rest: rest_from(e),
                        fuzzy: false,
                        sound: true,
                    };
                }
            }
        }
    }
    if cfg.fuzzy {
        for &s in &starts {
            for p in phrases.iter().filter(|p| p.len() >= 3) {
                // 長さ n・n-1・n+1 のうち、違いが 1 字以内のもの。同じなら、もとの文で区切り（句読点・空白・終わり）に
                // 当たるものを先に、次に長さ n を選ぶ
                let boundary = |end: usize| {
                    text[ends[end - 1]..]
                        .chars()
                        .next()
                        .is_none_or(|c| norm_char(c).is_none())
                };
                let best = [p.len(), p.len() - 1, p.len() + 1]
                    .into_iter()
                    .filter(|&m| t.len() >= s + m && edit_distance(&t[s..s + m], p) <= 1)
                    .min_by_key(|&m| {
                        (
                            edit_distance(&t[s..s + m], p),
                            !boundary(s + m),
                            m != p.len(),
                        )
                    });
                if let Some(m) = best {
                    return Match::Wake {
                        rest: rest_from(s + m),
                        fuzzy: true,
                        sound: false,
                    };
                }
            }
        }
    }
    Match::No
}

/// 聞き取った 1 回をどう扱うか。
#[derive(Debug, Clone, PartialEq)]
pub enum Decision {
    /// 答える。`text` は LLM に渡す文（呼びかけを除いた用件）、`how` は記録用の理由
    Answer { text: String, how: &'static str },
    /// 呼びかけだけ。決まった返事をして、話し終えたら聞き取りの窓を開ける
    WakeOnly,
    /// 捨てる。中身は持たない（長さだけ）
    Discard { chars: usize },
}

/// 窓の中で、呼びかけなしに受け付けたときの理由（r99: 切れ端の判定はこの道だけ）
pub const HOW_WINDOW_PLAIN: &str = "窓の中（呼びかけなしで受け付けた）";
/// Discord の通話中に、呼びかけなしで受け付けた
pub const HOW_CALL_PLAIN: &str = "Discord の通話中（呼びかけなしで受け付けた）";
/// Discord のチャットの文（書いた文なので、呼びかけなしで受け付ける）
pub const HOW_CHAT_PLAIN: &str = "Discord のチャット（呼びかけなしで受け付けた）";

/// r99: 文の終わりの呼びかけ。読点・空白などのすぐ後に言葉（と「ちゃん」など）があり、その前に用件があれば、用件を返す
pub fn match_tail(cfg: &WakeCfg, text: &str) -> Option<String> {
    let body = text.trim_end_matches(|c: char| norm_char(c).is_none());
    let (t, ends) = norm_map(body);
    let mut tails: Vec<Vec<char>> = Vec::new();
    for p in &cfg.phrases {
        let p: Vec<char> = normalize(p).chars().collect();
        if p.is_empty() {
            continue;
        }
        tails.push(p.clone());
        for h in HONORIFICS {
            let mut x = p.clone();
            x.extend(normalize(h).chars());
            tails.push(x);
        }
    }
    for p in tails {
        if t.len() <= p.len() || t[t.len() - p.len()..] != p[..] {
            continue;
        }
        let start = t.len() - p.len();
        let gap_from = ends[start - 1];
        let gap = &body[gap_from..];
        if gap.chars().next().is_none_or(|c| norm_char(c).is_some()) {
            continue;
        }
        let before = body[..gap_from].trim_end().to_string();
        if !normalize(&before).is_empty() {
            return Some(before);
        }
    }
    None
}

/// 記録の 1 行（捨てたときは中身を出さない）。
pub fn log_line(d: &Decision, cfg: &WakeCfg) -> String {
    match d {
        Decision::Answer { how, .. } => format!("呼びかけ: {how}。答える"),
        Decision::WakeOnly => format!(
            "呼びかけだけ。決まった返事をして、{} 秒の聞き取りの窓を開ける",
            cfg.window_ms as f64 / 1000.0
        ),
        Decision::Discard { chars } => {
            format!("呼びかけでない話しかけを捨てた（{chars} 字。中身は記録しない・渡さない）")
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum State {
    Idle,
    /// 聞いていない間に開けると決めた窓（話し終えて聞き始めたら、この ms だけ開ける）
    Pending(u64),
    /// 窓が開いている（この時刻まで）
    Open(u64),
}

/// 呼びかけとボタンの状態（窓・時計に頼らず単体で試せる形）。
#[derive(Debug, Clone)]
pub struct WakeGate {
    pub cfg: WakeCfg,
    /// false なら r18 までと同じ（いつも答える。`--wake-off`）
    pub on: bool,
    /// Discord の通話でオーナーとふたりきりか（既定は `discord_audio::alone_in_call`）。ふたりきりなら、窓が開いているときと同じく呼びかけなしで答える。
    /// ほかの人もいる通話では false（家と同じく呼びかけが要る）
    pub in_call: fn() -> bool,
    /// Discord のチャットの回か（既定は `discord_audio::chat_turn`）。書いた文なので、呼びかけなしで答える
    pub in_chat: fn() -> bool,
    state: State,
    /// 2026-12-03: 聞き直しで拾った呼びかけだけで黙って開けた窓か。この窓では短い文（`RETRY_MAX_CHARS` 字まで。
    /// 相づち・笑い・「ありがとう」など）を捨てる（生活音が「ルナ」に寄って開いた窓に、そばの話し声で返事をしていた）
    quiet: bool,
    /// 2026-11-22: 前の返事と、返事を選ぶ乱数の種・地域の時差（秒）
    last_reply: Option<String>,
    rng: u64,
    pub offset_s: i64,
}

impl WakeGate {
    pub fn new(cfg: WakeCfg, on: bool) -> Self {
        Self {
            cfg,
            on,
            in_call: crate::discord_audio::alone_in_call,
            in_chat: crate::discord_audio::chat_turn,
            state: State::Idle,
            quiet: false,
            last_reply: None,
            rng: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos() as u64)
                .unwrap_or(1),
            offset_s: crate::notice::local_offset_s().unwrap_or(0),
        }
    }

    /// 今の時刻で `next_reply`
    pub fn next_reply_now(&mut self) -> String {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        self.next_reply(now)
    }

    /// 2026-11-22: 呼びかけだけのときの返事を 1 つ選ぶ（`now_unix` の地域の時刻で、続けて同じにならない）
    pub fn next_reply(&mut self, now_unix: i64) -> String {
        self.rng = self
            .rng
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        let hour = crate::notice::local_hour(now_unix, self.offset_s);
        let r = self.cfg.pick_reply(hour, self.rng >> 33, self.last_reply.as_deref());
        self.last_reply = Some(r.clone());
        r
    }

    /// ボタン。聞いている（待っている）なら窓をすぐ開け、そうでなければ聞き始めたときに開ける。
    pub fn button(&mut self, now: u64, listening: bool) {
        // チャットの回の聞き返し（作業の頼み・忘れて）でも、家の窓は開けない。答えは次のチャットで受ける
        if (self.in_chat)() {
            return;
        }
        self.quiet = false;
        self.state = if listening {
            State::Open(now + self.cfg.window_ms)
        } else {
            State::Pending(self.cfg.window_ms)
        };
    }

    pub fn close(&mut self) {
        self.quiet = false;
        self.state = State::Idle;
    }

    pub fn quiet_wake(&mut self, retried: bool, was_open: bool) -> bool {
        if !retried || was_open || !self.cfg.retry_quiet || (self.in_call)() || (self.in_chat)() {
            return false;
        }
        self.state = State::Pending(self.cfg.window_ms);
        self.quiet = true;
        true
    }

    /// 2026-12-03: 黙って開けた窓の中で、呼びかけの無い短い文か（捨てる）
    fn quiet_short(&self, text: &str) -> bool {
        self.quiet
            && matches!(self.state, State::Open(_))
            && normalize(text).chars().count() <= RETRY_MAX_CHARS
    }

    /// r76: 割り込みのとき。窓がまだなら今から `window_ms` 開ける（オーナーの回答 Q2「受け付けてよい」）。開けたら true。
    pub fn open_for_barge(&mut self, now: u64) -> bool {
        if !self.on || matches!(self.state, State::Open(_)) {
            return false;
        }
        self.quiet = false;
        self.state = State::Open(now + self.cfg.window_ms);
        true
    }

    /// 待ちに入った（マイクを開けた）ときに呼ぶ。決めていた窓を開け、開けたらその長さ（ms）。
    pub fn on_listen(&mut self, now: u64) -> Option<u64> {
        if let State::Pending(ms) = self.state {
            self.state = State::Open(now + ms);
            return Some(ms);
        }
        None
    }

    /// 待っている間に呼ぶ。窓の時間が過ぎたら閉じて true（話している途中は閉じない）。
    pub fn tick(&mut self, now: u64, in_speech: bool) -> bool {
        if let State::Open(until) = self.state {
            if now > until && !in_speech {
                self.quiet = false;
                self.state = State::Idle;
                return true;
            }
        }
        false
    }

    /// 窓が開いている・開ける予定か（このあいだは知らせを話さない）。
    pub fn is_open(&self) -> bool {
        self.state != State::Idle
    }

    /// r76: 答えると決めたあと。`follow_ms` が 0 でなければ、返事を話し終えて聞き始めたときに窓を開ける
    fn follow(&mut self) {
        self.state = if self.cfg.follow_ms > 0 {
            State::Pending(self.cfg.follow_ms)
        } else {
            State::Idle
        };
    }

    /// r135: 呼びかけの無い話も答える（`--wake-off`、または窓が開いている）か。聞いている間のあいづちに使う
    pub fn hears_plain(&self) -> bool {
        !self.on || matches!(self.state, State::Open(_))
    }

    /// r135: 下見の文に呼びかけがあるか（状態を変えない）。呼びかけだけでも true（そのあと用件が続く）
    pub fn heard_wake(&self, text: &str) -> bool {
        !self.on || !matches!(match_wake(&self.cfg, text), Match::No)
    }

    /// r78: 状態を変えずに、`judge` なら LLM に渡す文を返す（答えるときだけ。呼びかけだけ・捨てるは None）。先回りの返事に使う
    pub fn peek(&self, text: &str) -> Option<String> {
        if !self.on {
            return Some(text.to_string());
        }
        let open = matches!(self.state, State::Open(_)) || (self.in_call)() || (self.in_chat)();
        match match_wake(&self.cfg, text) {
            Match::Wake { rest, .. } if rest.is_empty() => None,
            Match::Wake { rest, .. } => Some(rest),
            Match::No if open && !self.quiet_short(text) => Some(text.to_string()),
            Match::No => None,
        }
    }

    /// 聞き取った文をどう扱うか決める。
    pub fn judge(&mut self, text: &str) -> Decision {
        if !self.on {
            return Decision::Answer {
                text: text.to_string(),
                how: "照合しない（--wake-off）",
            };
        }
        let m = match_wake(&self.cfg, text);
        let in_call = (self.in_call)();
        let in_chat = (self.in_chat)();
        let d = if in_chat || in_call || matches!(self.state, State::Open(_)) {
            match m {
                Match::Wake { rest, .. } if rest.is_empty() => Decision::WakeOnly,
                Match::Wake { rest, .. } => Decision::Answer {
                    text: rest,
                    how: "窓の中（呼びかけを含む）",
                },
                Match::No if !in_call && self.quiet_short(text) => Decision::Discard {
                    chars: normalize(text).chars().count(),
                },
                Match::No => Decision::Answer {
                    text: text.to_string(),
                    how: if in_chat {
                        HOW_CHAT_PLAIN
                    } else if in_call {
                        HOW_CALL_PLAIN
                    } else {
                        HOW_WINDOW_PLAIN
                    },
                },
            }
        } else {
            match m {
                Match::Wake { rest, .. } if rest.is_empty() => Decision::WakeOnly,
                Match::Wake { rest, fuzzy, sound } => Decision::Answer {
                    text: rest,
                    how: if fuzzy {
                        "呼びかけ（1 字違い）と用件"
                    } else if sound {
                        "呼びかけ（音の近さ）と用件"
                    } else {
                        "呼びかけと用件"
                    },
                },
                Match::No => match self.cfg.tail.then(|| match_tail(&self.cfg, text)).flatten() {
                    Some(rest) => Decision::Answer {
                        text: rest,
                        how: "呼びかけ（文の終わり）と用件",
                    },
                    None => Decision::Discard {
                        chars: normalize(text).chars().count(),
                    },
                },
            }
        };
        // チャットの回は家の聞き取りの窓を開けない（出先で書いたあとに、家のマイクが呼びかけなしで聞かないように）
        match d {
            _ if in_chat => {}
            Decision::WakeOnly => {
                self.quiet = false;
                self.state = State::Pending(self.cfg.window_ms)
            }
            Decision::Answer { .. } => {
                self.quiet = false;
                self.follow()
            }
            // 窓の外で捨てたときは状態を変えない（窓の中では捨てない）
            Decision::Discard { .. } => {}
        }
        d
    }
}

/// 窓のボタンの押した瞬間（キーは押した瞬間が来る。クリックは押し下げの変わり目を見る）。窓が前のときだけ。
#[derive(Debug, Default)]
pub struct ButtonEdge {
    mouse_was_down: bool,
}

impl ButtonEdge {
    /// `active`: 窓が前にある、`key_pressed`: スペースキーを押した瞬間、`mouse_down`: 今左ボタンが下がっている
    pub fn update(&mut self, active: bool, key_pressed: bool, mouse_down: bool) -> bool {
        let click = mouse_down && !self.mouse_was_down;
        self.mouse_was_down = mouse_down;
        active && (key_pressed || click)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 照合の手順の確かめは r72 までの言葉で（既定は r73 から「ルナ」。`default_is_luna` で見る）
    fn cfg() -> WakeCfg {
        WakeCfg {
            phrases: split_phrases("コハク|こはく|琥珀"),
            ..WakeCfg::default()
        }
    }

    /// r75 までの形（会話の続きの窓なし）
    fn cfg_no_follow() -> WakeCfg {
        WakeCfg {
            follow_ms: 0,
            ..cfg()
        }
    }

    #[test]
    fn default_is_luna() {
        let c = WakeCfg::default();
        assert_eq!(
            match_wake(&c, "ルナ、今日の予定教えて"),
            Match::Wake {
                rest: "今日の予定教えて".into(),
                fuzzy: false,
                sound: false
            }
        );
        assert!(matches!(match_wake(&c, "ねえ、るな"), Match::Wake { .. }));
        assert_eq!(match_wake(&c, "コハク、おはよう"), Match::No);
        assert_eq!(match_wake(&c, "今日はルナと話した"), Match::No);
        // r89: 名前だけは漢字で書かれる・「ちゃん」・伸ばした音
        for t in [
            "瑠那",
            "瑠奈ちゃん",
            "瑠菜ちゃん",
            "ルナちゃん。",
            "ルナー",
            "ねえ、瑠那",
        ] {
            assert_eq!(
                match_wake(&c, t),
                Match::Wake {
                    rest: String::new(),
                    fuzzy: false,
                    sound: false
                },
                "{t}"
            );
        }
        assert_eq!(
            match_wake(&c, "瑠奈ちゃん、今日の天気は？"),
            Match::Wake {
                rest: "今日の天気は？".into(),
                fuzzy: false,
                sound: false
            }
        );
        // 「ルナー」が「ルノア」と書かれたとき（音の近さ）: 残りの「ア」は用件にしない
        let s = WakeCfg {
            sound: true,
            ..WakeCfg::default()
        };
        assert_eq!(
            match_wake(&s, "ルノア"),
            Match::Wake {
                rest: String::new(),
                fuzzy: false,
                sound: true
            }
        );
        // 「さん」「ちゃん」で始まる用件は落とさない
        assert!(
            matches!(match_wake(&c, "ルナ、さんま食べたい"), Match::Wake { rest, .. } if rest == "さんま食べたい")
        );
        assert!(
            matches!(match_wake(&c, "ルナちゃんと聞いて"), Match::Wake { rest, .. } if rest == "ちゃんと聞いて")
        );
        // r90: 聞き直すか
        for t in ["瑠那", "瑠奈ちゃん", "春菜", "ルノ"] {
            assert!(worth_retry(t), "{t}");
        }
        for t in [
            "ん",
            "ああ。",
            "うーん",
            "rv",
            "んんん",
            "あいうえ",
            "",
            "今日はいい天気だね",
        ] {
            assert!(!worth_retry(t), "{t}");
        }
        // 用件が 1 字でも、母音・「ん」でなければ残す
        assert!(matches!(match_wake(&c, "ルナ、歌"), Match::Wake { rest, .. } if rest == "歌"));
    }

    #[test]
    fn fast_name_with_a_slipped_first_consonant_is_a_wake_only_when_alone() {
        let mut c = WakeCfg {
            phrases: vec!["ルナ".into()],
            sound: true,
            ..WakeCfg::default()
        };
        for t in ["ブナー", "ぶーな", "ブーナ。", "ウナ", "むな"] {
            assert!(
                matches!(match_wake(&c, t), Match::Wake { ref rest, sound: true, .. } if rest.is_empty()),
                "{t}"
            );
        }
        // 母音が違う・文の途中・残りが違う・名前より長いものは当てない
        for t in ["どな", "バナ", "ブナの木", "あるなあ", "ぶね", "ぶなしめじ"] {
            assert!(matches!(match_wake(&c, t), Match::No), "{t}");
        }
        c.sound = false;
        assert!(matches!(match_wake(&c, "ブナー"), Match::No));
    }

    #[test]
    fn r115_slipped_name_with_a_break_may_be_followed_by_words() {
        // 常駐の wake.conf と同じく「れな」も並べる（「べな」は「れな」の最初の子音の崩れ）
        let c = WakeCfg {
            phrases: split_phrases("ルナ|るな|れな|レナ"),
            sound: true,
            ..WakeCfg::default()
        };
        for (t, rest) in [
            ("べなーおはよう", "おはよう"),
            ("ブナ、今日の天気は？", "今日の天気は？"),
            ("ねえ、むな。聞いて", "聞いて"),
        ] {
            match match_wake(&c, t) {
                Match::Wake {
                    rest: r,
                    sound: true,
                    ..
                } => assert_eq!(r, rest, "{t}"),
                m => panic!("{t}: {m:?}"),
            }
        }
        // 切れ目が無い・母音も替わった・崩れていないのに違う言葉は当てない
        for t in [
            "ブナの木",
            "ぶなしめじ",
            "びーな",
            "かなー、どうかな",
            "どな、それ",
        ] {
            assert_eq!(match_wake(&c, t), Match::No, "{t}");
        }
    }

    #[test]
    fn slipped_name_may_trail_one_n_o_or_small_tsu() {
        let c = WakeCfg {
            phrases: vec!["ルナ".into(), "れな".into()],
            sound: true,
            ..WakeCfg::default()
        };
        // 2026-11-11 夜の「ルナ」（どれも次の言い直しでやっと通っていた）
        for t in ["べなん", "でなお", "ムナッ", "ぶなん。"] {
            assert!(
                matches!(match_wake(&c, t), Match::Wake { ref rest, sound: true, .. } if rest.is_empty()),
                "{t}"
            );
        }
        // 付くのは 1 つだけ・「ん」「お」「っ」だけ・文の途中では当てない
        for t in [
            "でなおす",
            "べなんだ",
            "ぶなか",
            "ぶなう",
            "でなおん",
            "かなん",
            "これなん",
        ] {
            assert!(matches!(match_wake(&c, t), Match::No), "{t}");
        }
    }

    #[test]
    fn one_kana_is_worth_a_retry_but_not_a_vowel_or_n() {
        for t in ["む", "ぐ", "ニ", "く", "キ"] {
            assert!(worth_retry(t), "{t}");
        }
        for t in ["ん", "う", "あ", "っ", "a", ""] {
            assert!(!worth_retry(t), "{t}");
        }
    }

    #[test]
    fn normalize_folds_kana_width_and_punctuation() {
        assert_eq!(normalize("ネェ、コハク！ ＡＢＣ１"), "ねえこはくabc1");
        assert_eq!(normalize("コハク、きょーは"), "こはくきよは");
        assert_eq!(normalize("琥珀。"), "琥珀");
    }

    #[test]
    fn wake_matches_head_with_fillers_and_variants() {
        let c = cfg();
        assert_eq!(
            match_wake(&c, "ねえ、コハク。今日は暑いね"),
            Match::Wake {
                rest: "今日は暑いね".into(),
                fuzzy: false,
                sound: false
            }
        );
        assert_eq!(
            match_wake(&c, "ねぇ琥珀、明日の天気は？"),
            Match::Wake {
                rest: "明日の天気は？".into(),
                fuzzy: false,
                sound: false
            }
        );
        assert_eq!(
            match_wake(&c, "こはく"),
            Match::Wake {
                rest: "".into(),
                fuzzy: false,
                sound: false
            }
        );
        assert_eq!(match_wake(&c, "ＫＯＨＡＫＵ"), Match::No);
        // 頭でなければ当てない
        assert_eq!(match_wake(&c, "今日はコハクと話した"), Match::No);
        assert_eq!(match_wake(&c, "ご飯にしよう"), Match::No);
    }

    #[test]
    fn r114_name_after_jaa_and_other_lead_ins_is_a_wake() {
        let c = WakeCfg::default();
        for (t, rest) in [
            ("じゃあルナ寝るね", "寝るね"),
            ("じゃあ、ルナ、おやすみ", "おやすみ"),
            ("じゃルナ、また明日", "また明日"),
            ("あのさルナ、聞いて", "聞いて"),
            ("ほらルナ", ""),
            ("よし、ルナ。始めよう", "始めよう"),
        ] {
            match match_wake(&c, t) {
                Match::Wake { rest: r, .. } => assert_eq!(r, rest, "{t}"),
                m => panic!("{t}: {m:?}"),
            }
        }
        // 前置きの後でも、名前で始まらなければ呼びかけではない
        for t in ["じゃあ寝るね", "じゃあ明日ルナに聞く", "ほら見て"] {
            assert_eq!(match_wake(&c, t), Match::No, "{t}");
        }
    }

    #[test]
    fn fuzzy_is_opt_in() {
        let mut c = cfg();
        assert_eq!(match_wake(&c, "ねえコハグ、元気？"), Match::No);
        c.fuzzy = true;
        assert_eq!(
            match_wake(&c, "ねえコハグ、元気？"),
            Match::Wake {
                rest: "元気？".into(),
                fuzzy: true,
                sound: false
            }
        );
        assert_eq!(
            match_wake(&c, "ねえコハ、元気？"),
            Match::Wake {
                rest: "元気？".into(),
                fuzzy: true,
                sound: false
            }
        );
        // 2 字違いは当てない
        assert_eq!(match_wake(&c, "ねえコバン"), Match::No);
    }

    /// r74: オーナーの声・スピーカーフォン・Haas で「ルナ」が「れな」と聞き取られた（docs/records/history.md §79）
    #[test]
    fn sound_is_opt_in_and_keeps_consonants() {
        let mut c = WakeCfg::default();
        assert_eq!(match_wake(&c, "れな、今日の予定教えて"), Match::No);
        c.sound = true;
        assert_eq!(
            match_wake(&c, "れな、今日の予定教えて"),
            Match::Wake {
                rest: "今日の予定教えて".into(),
                fuzzy: false,
                sound: true
            }
        );
        for head in ["レナ", "らな", "りな", "ねえ、レナ", "るの、", "ルーナ"] {
            assert!(matches!(match_wake(&c, head), Match::Wake { .. }), "{head}");
        }
        // そのまま当たるものは音の近さの印を付けない
        assert_eq!(
            match_wake(&c, "ルナ"),
            Match::Wake {
                rest: "".into(),
                fuzzy: false,
                sound: false
            }
        );
        // 子音が違う・母音が 2 つ違う・拍の数が違う・漢字は当てない
        for head in [
            "なるほど",
            "るん",
            "れに",
            // 名前だけの「ぬな」は 2026-11-11 から当てる（first_consonant_slip）。文の中では当てない
            "ぬなって",
            "りんご",
            "はな",
            // 漢字は音の近さでは当てない（r89 から「瑠奈」などは言葉の並びに書いてあるので、並びに無い書き方で見る）
            "月奈",
            "今日はれなと話した",
        ] {
            assert_eq!(match_wake(&c, head), Match::No, "{head}");
        }
        // 1 拍の言葉には使わない
        c.phrases = split_phrases("ね");
        assert_eq!(match_wake(&c, "の"), Match::No);
        // 3 拍の言葉
        c.phrases = split_phrases("コハク");
        assert!(matches!(
            match_wake(&c, "こほく、おはよう"),
            Match::Wake { sound: true, .. }
        ));
        assert_eq!(match_wake(&c, "こはぐ"), Match::No);
        assert_eq!(match_wake(&c, "こほこ"), Match::No);
    }

    #[test]
    fn sound_answer_says_how() {
        let c = WakeCfg {
            sound: true,
            ..WakeCfg::default()
        };
        let mut g = WakeGate::new(c, true);
        assert_eq!(
            g.judge("れな、明日の天気は"),
            Decision::Answer {
                text: "明日の天気は".into(),
                how: "呼びかけ（音の近さ）と用件"
            }
        );
        assert_eq!(g.judge("れな"), Decision::WakeOnly);
    }

    #[test]
    fn discard_carries_no_text_and_log_has_no_content() {
        let mut g = WakeGate::new(cfg(), true);
        let secret = "今日の会議はつらかった";
        let d = g.judge(secret);
        assert_eq!(
            d,
            Decision::Discard {
                chars: normalize(secret).chars().count()
            }
        );
        let line = log_line(&d, &g.cfg);
        for w in ["会議", "今日", "つらかった"] {
            assert!(!line.contains(w), "{line}");
        }
    }

    #[test]
    fn wake_only_opens_window_after_reply_and_takes_next_without_wake() {
        let mut g = WakeGate::new(cfg_no_follow(), true);
        assert_eq!(g.judge("ねえ、コハク"), Decision::WakeOnly);
        assert!(g.is_open());
        assert_eq!(g.on_listen(10_000), Some(8_000));
        // 窓の中は呼びかけなしで受け付ける
        assert!(
            matches!(g.judge("明日の天気は"), Decision::Answer { ref text, .. } if text == "明日の天気は")
        );
        // 1 回で閉じる
        assert!(!g.is_open());
        assert!(matches!(g.judge("明日の天気は"), Decision::Discard { .. }));
    }

    /// r76: 会話の続きの窓（オーナーの回答 Q1。既定 8 秒）
    #[test]
    fn tail_wake_after_a_comma() {
        // r99: 2026-11-08 23:31 の常駐で「明日ってさーあ、ルナ」を捨てていた
        let c = WakeCfg {
            tail: true,
            ..WakeCfg::default()
        };
        assert_eq!(
            match_tail(&c, "明日ってさーあ、ルナ").as_deref(),
            Some("明日ってさーあ")
        );
        assert_eq!(
            match_tail(&c, "天気どうかな ルナちゃん？").as_deref(),
            Some("天気どうかな")
        );
        // 区切りがない「触るな」「やるな」、名前だけ、揺れ（音の近さ）は当てない
        for t in [
            "それに触るな",
            "よくやるな。",
            "ルナ",
            "、ルナ",
            "明日ってさ、ルノ",
        ] {
            assert_eq!(match_tail(&c, t), None, "{t}");
        }
        let mut g = WakeGate::new(c, true);
        assert!(matches!(
            g.judge("明日ってさーあ、ルナ"),
            Decision::Answer {
                how: "呼びかけ（文の終わり）と用件",
                ..
            }
        ));
        // 既定（--wake-tail なし）は今までどおり捨てる
        let mut g = WakeGate::new(WakeCfg::default(), true);
        assert!(matches!(
            g.judge("明日ってさーあ、ルナ"),
            Decision::Discard { .. }
        ));
    }

    #[test]
    fn follow_window_after_answer() {
        assert_eq!(WakeCfg::default().follow_ms, 8_000);
        let mut g = WakeGate::new(cfg(), true);
        // 窓の外で捨てたものは窓を開けない
        assert!(matches!(g.judge("今日は暑いね"), Decision::Discard { .. }));
        assert!(!g.is_open());
        // 答えたら、話し終えて聞き始めたときに開ける
        assert!(matches!(
            g.judge("コハク、今日は暑いね"),
            Decision::Answer { .. }
        ));
        assert!(g.is_open());
        assert_eq!(g.on_listen(20_000), Some(8_000));
        // 窓の中の話しかけにも答え、また開ける（会話が続く限り続く）
        assert!(
            matches!(g.judge("そうだね"), Decision::Answer { ref text, .. } if text == "そうだね")
        );
        assert_eq!(g.on_listen(30_000), Some(8_000));
        // 8 秒たったら閉じ、呼びかけの形に戻る
        assert!(!g.tick(37_000, false));
        assert!(g.tick(38_001, false));
        assert!(matches!(g.judge("ありがとう"), Decision::Discard { .. }));
        // 0 なら r75 までと同じ
        let mut g = WakeGate::new(cfg_no_follow(), true);
        assert!(matches!(
            g.judge("コハク、今日は暑いね"),
            Decision::Answer { .. }
        ));
        assert!(!g.is_open());
        assert_eq!(g.on_listen(20_000), None);
    }

    /// r76: 割り込みは呼びかけなしで聞く（オーナーの回答 Q2）
    /// r78: peek は judge と同じ答えの文を返し、状態を変えない
    #[test]
    fn peek_matches_judge_without_changing_state() {
        let mut g = WakeGate::new(cfg(), true);
        assert_eq!(
            g.peek("コハク、今日は暑いね").as_deref(),
            Some("今日は暑いね")
        );
        assert_eq!(g.peek("今日は暑いね"), None);
        assert_eq!(g.peek("コハク"), None);
        assert!(!g.is_open());
        g.button(0, true);
        assert_eq!(g.peek("今日は暑いね").as_deref(), Some("今日は暑いね"));
        assert!(
            matches!(g.judge("今日は暑いね"), Decision::Answer { ref text, .. } if text == "今日は暑いね")
        );
        let off = WakeGate::new(cfg(), false);
        assert_eq!(off.peek("なんでも").as_deref(), Some("なんでも"));
    }

    #[test]
    fn r135_backchannel_only_for_talk_that_will_be_answered() {
        // 窓の外（呼びかけで聞き始める形）では、呼びかけの無い話は捨てるのであいづちしない
        let mut g = WakeGate::new(cfg(), true);
        assert!(!g.hears_plain());
        assert!(!g.heard_wake("今日は暑いね"));
        assert!(g.heard_wake("コハク、今日は暑いね"));
        assert!(g.heard_wake("コハク"));
        // 窓の中・--wake-off では呼びかけが無くてもよい
        g.button(1_000, true);
        assert!(g.hears_plain());
        let off = WakeGate::new(cfg(), false);
        assert!(off.hears_plain() && off.heard_wake("なんでも"));
    }

    #[test]
    fn barge_opens_window() {
        let mut g = WakeGate::new(cfg_no_follow(), true);
        assert!(g.open_for_barge(5_000));
        assert!(matches!(g.judge("ちょっと待って"), Decision::Answer { .. }));
        // すでに開いていれば何もしない・呼びかけを使わないときも何もしない
        g.button(6_000, true);
        assert!(!g.open_for_barge(6_500));
        let mut off = WakeGate::new(cfg(), false);
        assert!(!off.open_for_barge(1_000));
    }

    #[test]
    fn window_expires_but_not_mid_speech() {
        let mut g = WakeGate::new(cfg(), true);
        g.button(1_000, true);
        assert!(!g.tick(8_000, false));
        assert!(!g.tick(9_500, true));
        assert!(g.tick(9_500, false));
        assert!(matches!(g.judge("用件"), Decision::Discard { .. }));
    }

    #[test]
    fn button_while_speaking_waits_until_listening() {
        let mut g = WakeGate::new(cfg(), true);
        g.button(1_000, false);
        assert!(g.is_open());
        assert!(!g.tick(100_000, false));
        assert!(g.on_listen(100_000).is_some());
        assert!(matches!(g.judge("いま何時"), Decision::Answer { .. }));
    }

    #[test]
    fn in_a_discord_call_answers_without_the_wake_word() {
        let mut g = WakeGate::new(WakeCfg::default(), true);
        g.in_call = || true;
        assert_eq!(g.peek("今日の天気は").as_deref(), Some("今日の天気は"));
        match g.judge("今日の天気は") {
            Decision::Answer { text, how } => {
                assert_eq!(text, "今日の天気は");
                assert_eq!(how, HOW_CALL_PLAIN);
            }
            d => panic!("{d:?}"),
        }
        match g.judge("ルナ、今日の天気は") {
            Decision::Answer { text, .. } => assert_eq!(text, "今日の天気は", "呼びかけは外して渡す"),
            d => panic!("{d:?}"),
        }
        g.in_call = || false;
        assert!(matches!(g.judge("今日の天気は"), Decision::Discard { .. }), "通話が終われば元どおり");
    }

    #[test]
    fn a_discord_chat_turn_answers_without_the_wake_word() {
        let mut g = WakeGate::new(WakeCfg::default(), true);
        g.in_chat = || true;
        assert_eq!(g.peek("今日の天気は").as_deref(), Some("今日の天気は"));
        match g.judge("今日の天気は") {
            Decision::Answer { how, .. } => assert_eq!(how, HOW_CHAT_PLAIN),
            d => panic!("{d:?}"),
        }
        assert!(matches!(g.judge("ルナ"), Decision::WakeOnly));
        g.button(1_000, true);
        assert!(!g.is_open(), "チャットの回は家の窓を開けない");
        g.in_chat = || false;
        assert!(matches!(g.judge("今日の天気は"), Decision::Discard { .. }));
    }

    #[test]
    fn wake_off_answers_everything() {
        let mut g = WakeGate::new(cfg(), false);
        assert!(matches!(g.judge("花火"), Decision::Answer { ref text, .. } if text == "花火"));
    }

    #[test]
    fn button_edge_needs_active_window() {
        let mut b = ButtonEdge::default();
        assert!(b.update(true, true, false));
        assert!(!b.update(false, true, false));
        assert!(b.update(true, false, true));
        assert!(!b.update(true, false, true)); // 押し続けは 1 回
        assert!(!b.update(true, false, false));
        assert!(!b.update(false, false, true)); // 後ろの窓のクリックは数えない
    }

    #[test]
    fn retried_wake_only_opens_window_quietly_once() {
        let mut g = WakeGate::new(WakeCfg::default(), true);
        let was_open = g.hears_plain();
        assert_eq!(g.judge("ルナ"), Decision::WakeOnly);
        assert!(g.quiet_wake(true, was_open));
        assert_eq!(g.on_listen(1_000), Some(8_000));
        let was_open = g.hears_plain();
        assert_eq!(g.judge("ルナ"), Decision::WakeOnly);
        assert!(!g.quiet_wake(true, was_open));

        let mut g = WakeGate::new(WakeCfg::default(), true);
        assert_eq!(g.judge("ルナ"), Decision::WakeOnly);
        assert!(!g.quiet_wake(false, false));

        let mut c = WakeCfg::default();
        assert!(c.retry_quiet);
        assert!(c.apply_file_text("retry_reply = say\n").is_empty());
        assert!(!c.retry_quiet);
        let mut g = WakeGate::new(c.clone(), true);
        assert_eq!(g.judge("ルナ"), Decision::WakeOnly);
        assert!(!g.quiet_wake(true, false));
        assert_eq!(c.apply_file_text("retry_reply = maybe\n").len(), 1);
        assert!(c.apply_file_text("retry_reply = quiet\n").is_empty());
        assert!(c.retry_quiet);
    }

    /// 2026-12-03: 黙って開けた窓では、短い文（相づち・笑い）を捨てて窓は開けたまま。長い文・呼びかけは受ける
    #[test]
    fn quiet_window_drops_short_plain_text() {
        let mut g = WakeGate::new(WakeCfg::default(), true);
        g.in_call = || false;
        g.in_chat = || false;
        assert_eq!(g.judge("ルナ"), Decision::WakeOnly);
        assert!(g.quiet_wake(true, false));
        g.on_listen(1_000);
        for t in ["うん。", "フッ", "ありがとう!", "ちょっと。", "すみません"] {
            assert!(matches!(g.judge(t), Decision::Discard { .. }), "{t}");
            assert_eq!(g.peek(t), None, "{t}");
        }
        assert!(g.hears_plain());
        assert_eq!(
            g.judge("今日の天気を教えて"),
            Decision::Answer { text: "今日の天気を教えて".into(), how: HOW_WINDOW_PLAIN }
        );
        // 答えたあとの続きの窓は、いつも通り短い文も受ける
        g.on_listen(2_000);
        assert!(matches!(g.judge("うん。"), Decision::Answer { .. }));

        // 黙った窓の中でもう一度「ルナ」と呼ばれたら、ふつうの窓になる
        let mut g = WakeGate::new(WakeCfg::default(), true);
        g.in_call = || false;
        g.in_chat = || false;
        assert_eq!(g.judge("ルナ"), Decision::WakeOnly);
        assert!(g.quiet_wake(true, false));
        g.on_listen(1_000);
        assert_eq!(g.judge("ルナ"), Decision::WakeOnly);
        g.on_listen(2_000);
        assert!(matches!(g.judge("うん。"), Decision::Answer { .. }));

        // ふつうの呼びかけだけの窓では短い文も受ける
        let mut g = WakeGate::new(WakeCfg::default(), true);
        g.in_call = || false;
        g.in_chat = || false;
        assert_eq!(g.judge("ルナ"), Decision::WakeOnly);
        g.on_listen(1_000);
        assert!(matches!(g.judge("うん。"), Decision::Answer { .. }));
    }

    #[test]
    fn config_file_overrides() {
        let mut c = cfg();
        let notes = c.apply_file_text("# 呼びかけ\nphrases = ミント|みんと\nfuzzy = on\nsound = on\nwindow = 5\nfollow = 0\nreply = \"なに？\"\nbad line\ncolor = red\n");
        assert_eq!(c.phrases, vec!["ミント", "みんと"]);
        assert!(c.fuzzy);
        assert!(c.sound);
        assert_eq!(c.window_ms, 5_000);
        assert_eq!(c.follow_ms, 0);
        assert_eq!(c.reply, "なに？");
        assert_eq!(notes.len(), 2);
        assert!(c.describe().contains("設定"));
        assert!(WakeCfg::default().describe().contains("（既定）"));
    }

    #[test]
    fn replies_rotate_without_repeat_and_by_time() {
        let c = WakeCfg::default();
        assert_eq!(c.replies().len(), 5);
        assert_eq!(c.all_replies().len(), 7, "時間帯の返事も前もって作る");
        // 続けて同じにならない（昼は時間帯の返事なし）
        let mut g = WakeGate::new(WakeCfg::default(), true);
        g.offset_s = 0;
        let noon = 20_000 * 86_400 + 12 * 3600;
        let mut seen = std::collections::HashSet::new();
        let mut last = String::new();
        for _ in 0..60 {
            let r = g.next_reply(noon);
            assert_ne!(r, last);
            assert!(!TIME_REPLIES.iter().any(|t| t.2 == r));
            seen.insert(r.clone());
            last = r;
        }
        assert!(seen.len() >= 4, "{seen:?}");
        // 朝 7 時は「おはよ」も出る
        let morning = 20_000 * 86_400 + 7 * 3600;
        assert!((0..40).any(|_| g.next_reply(morning) == "おはよ、どうしたの？"));
        // 設定の返事は時間帯を足さず、1 つならいつもそれ
        let mut one = WakeCfg::default();
        one.apply_file_text("reply = なに？\n");
        assert_eq!(one.all_replies(), vec!["なに？"]);
        assert_eq!(one.pick_reply(7, 0, Some("なに？")), "なに？");
        let mut two = WakeCfg::default();
        two.apply_file_text("reply = a|b\n");
        assert_eq!(two.pick_reply(7, 0, Some("a")), "b");
    }
}
