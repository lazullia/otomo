pub const SHORT_CHARS: usize = 4;
pub const ASK_COOLDOWN_MS: u64 = 60_000;
pub const FAST_MIN_CHARS: usize = 8;
pub const FAST_CHARS_PER_S: u64 = 20;
pub const REPEAT_TIMES: usize = 4;
pub const WEAK_MS: u64 = 600;
pub const WEAK_DB: f32 = -30.0;
pub const WEAK_MAX_CHARS: usize = 8;

pub const ASK_LINES: &[&str] = &[
    "ん、今なんて言った？もう一回言って",
    "よく聞こえなかった。もう一度はっきり言って",
    "今のはちゃんと聞き取れなかった。もう一回",
];

const CLEAR: &[&str] = &[
    "はい",
    "うん",
    "うむ",
    "ええ",
    "いいえ",
    "いや",
    "いいよ",
    "だめ",
    "やだ",
    "ok",
    "おけ",
    "まって",
    "やめて",
    "ちがう",
    "そう",
    "そうだ",
    "そうそう",
    "そうかも",
    "そっか",
    "なるほど",
    "ほんと",
    "本当",
    "本当に",
    "まじ",
    "うそ",
    "すごい",
    "いいね",
    "よし",
    "ねえ",
    "おはよ",
    "おはよう",
    "おやすみ",
    "ただいま",
    "またね",
    "ばいばい",
    "じゃあね",
    "ありがと",
    "どうも",
    "ごめん",
    "おけー",
    "おっけー",
    "わかった",
    "りょうかい",
    "了解",
    "疲れた",
    "つかれた",
    "眠い",
    "ねむい",
    "暑い",
    "寒い",
    "お腹すいた",
    "どう",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Doubt {
    Script,
    Repeat,
    Weak,
    Mimetic,
    Joined,
    Fast,
    Number,
    Short,
}

impl Doubt {
    pub fn name(self) -> &'static str {
        match self {
            Doubt::Script => "日本語に無い字",
            Doubt::Repeat => "同じ音のくり返し",
            Doubt::Weak => "小さく短い声",
            Doubt::Mimetic => "擬音だけ",
            Doubt::Joined => "言いかけとつないだ文",
            Doubt::Fast => "声の長さに比べて字が多すぎる",
            Doubt::Number => "数字",
            Doubt::Short => "短い一言",
        }
    }
    fn asks(self) -> bool {
        matches!(self, Doubt::Script | Doubt::Repeat | Doubt::Weak)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Act {
    Hint(String),
    Ask(&'static str),
}

const NOTE: &str = "（聞き取りの注: ";

fn hint(d: Doubt, held: Option<&str>) -> String {
    let body = match (d, held) {
        (Doubt::Joined, Some(h)) => format!(
            "頭の「{h}」は言いかけの切れ端をつないだもので、聞き間違いかもしれません。そこを深読みせず、後ろの話を中心に受けてください。意味が通らなければ、短く一言だけ聞き返してください"
        ),
        (Doubt::Mimetic, _) => "相手の今の言葉は擬音だけで、声ではない物音かもしれません。擬音から話を作ったり広げたりせず、一言だけ軽く受けてください".to_string(),
        (Doubt::Number, _) => "数字は聞き間違えやすいです。数字を使って約束や答えをするときは、聞こえた数字をそのまま言って合っているか短く確かめてください".to_string(),
        (Doubt::Short, _) => "相手の今の言葉は短い一言で、聞き間違いかもしれません。深読みしたり決めつけたりせず、前の話の流れのまま軽く受けてください。意味が分からなければ「ん？」くらいの一言だけ聞き返し、質問を重ねたり話を広げたりしないでください".to_string(),
        (d, _) => format!(
            "相手の今の言葉は聞き間違いの可能性が高いです（{}）。その言葉を信じて話を作ったり広げたりせず、聞こえた言葉を一つだけ出して、それで合っているか短く確かめてください",
            d.name()
        ),
    };
    format!("{NOTE}{body}）\n")
}

fn is_japanese_or_ascii(c: char) -> bool {
    let u = c as u32;
    c.is_ascii()
        || matches!(u, 0x3040..=0x30FF | 0x31F0..=0x31FF | 0xFF01..=0xFF9F | 0x3000..=0x303F)
        || crate::jis_kanji::is_jis_kanji(c)
        || matches!(c, '々' | '〆' | 'ー' | '〜' | '～' | '…' | '・')
}

fn foreign_letter(text: &str) -> bool {
    text.chars()
        .any(|c| c.is_alphanumeric() && !is_japanese_or_ascii(c))
}

fn repeats(n: &[char]) -> bool {
    (2..=4).any(|unit| {
        n.len() >= unit * REPEAT_TIMES
            && (0..=n.len() - unit * REPEAT_TIMES).any(|s| {
                let u = &n[s..s + unit];
                u.iter().any(|c| *c != u[0])
                    && (1..REPEAT_TIMES).all(|k| &n[s + k * unit..s + (k + 1) * unit] == u)
            })
    })
}

fn is_kana(c: char) -> bool {
    matches!(c as u32, 0x3041..=0x3096) || c == 'ー'
}

fn mimetic(n: &[char]) -> bool {
    let len = n.len();
    (len == 4 || len == 6)
        && n.iter().all(|c| is_kana(*c))
        && {
            let h = len / 2;
            n[..h] == n[h..] && n[..h].iter().any(|c| *c != n[0])
        }
}

fn weak(voice: Option<(u64, f32)>) -> bool {
    voice.is_some_and(|(ms, db)| ms < WEAK_MS && db < WEAK_DB)
}

fn too_fast(chars: usize, voice: Option<(u64, f32)>) -> bool {
    match voice {
        Some((ms, _)) if chars >= FAST_MIN_CHARS => {
            (chars as u64) * 1000 > FAST_CHARS_PER_S * ms.max(1)
        }
        _ => false,
    }
}

fn has_digit(text: &str) -> bool {
    text.chars().any(|c| c.is_ascii_digit() || matches!(c as u32, 0xFF10..=0xFF19))
}

fn clear(s: &str) -> bool {
    let base = s.trim_end_matches(['ね', 'よ', 'な', 'か']);
    let half = s.chars().count() / 2;
    let doubled = (s.chars().count() % 2 == 0 && half > 0)
        .then(|| s.chars().take(half).collect::<String>())
        .filter(|h| s == format!("{h}{h}"));
    CLEAR.iter().any(|w| {
        let w = crate::wake::normalize(w);
        w == s || w == base || doubled.as_deref() == Some(w.as_str())
    })
}

pub fn judge(text: &str, voice: Option<(u64, f32)>, held: Option<&str>) -> Option<Doubt> {
    if foreign_letter(text) {
        return Some(Doubt::Script);
    }
    let n: Vec<char> = crate::wake::normalize(text).chars().collect();
    if n.is_empty() {
        return None;
    }
    if repeats(&n) {
        return Some(Doubt::Repeat);
    }
    let s: String = n.iter().collect();
    if mimetic(&n) && !clear(&s) {
        return Some(Doubt::Mimetic);
    }
    if held.is_some() {
        return Some(Doubt::Joined);
    }
    if weak(voice) && n.len() <= WEAK_MAX_CHARS && !clear(&s) {
        return Some(Doubt::Weak);
    }
    if too_fast(n.len(), voice) {
        return Some(Doubt::Fast);
    }
    if has_digit(text) {
        return Some(Doubt::Number);
    }
    if n.len() <= SHORT_CHARS && !clear(&s) {
        return Some(Doubt::Short);
    }
    None
}

#[derive(Debug, Default)]
pub struct HeardDoubt {
    asked_at: Option<u64>,
    turn: usize,
}

impl HeardDoubt {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn act(
        &mut self,
        text: &str,
        voice: Option<(u64, f32)>,
        held: Option<&str>,
        now: u64,
    ) -> Option<(Doubt, Act)> {
        let d = judge(text, voice, held)?;
        let cooled = self
            .asked_at
            .is_none_or(|at| now.saturating_sub(at) >= ASK_COOLDOWN_MS);
        let a = if d.asks() && cooled {
            self.asked_at = Some(now);
            let line = ASK_LINES[self.turn % ASK_LINES.len()];
            self.turn += 1;
            Act::Ask(line)
        } else {
            Act::Hint(hint(d, held))
        };
        Some((d, a))
    }
}

pub fn all_lines() -> impl Iterator<Item = &'static str> {
    ASK_LINES.iter().copied()
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOUD: Option<(u64, f32)> = Some((1500, -20.0));

    #[test]
    fn short_unclear_words_are_doubted() {
        for t in ["電気", "ニュー", "それ", "あれね", "かな", "む", "は"] {
            assert_eq!(judge(t, LOUD, None), Some(Doubt::Short), "{t}");
        }
    }

    #[test]
    fn clear_short_answers_and_normal_talk_pass() {
        for t in [
            "はい",
            "うん。",
            "いいよ",
            "ありがと",
            "おやすみー",
            "疲れたよ",
            "まって",
            "そうだね",
            "そうだよ",
            "おっけー",
            "そっか",
            "寒いね",
            "本当に？",
            "どう？",
            "今日は暑いね",
            "明日の天気どう？",
            "ルナ、今何時？",
            "Xcodeもう三時間目だよ",
            "",
        ] {
            assert_eq!(judge(t, LOUD, None), None, "{t}");
        }
    }

    #[test]
    fn foreign_script_is_doubted() {
        for t in ["我们走吧", "안녕하세요", "привет", "今日は这个"] {
            assert_eq!(judge(t, None, None), Some(Doubt::Script), "{t}");
        }
        assert_eq!(judge("今日は東京へ行く", None, None), None);
        assert_eq!(judge("ＡＢＣのことを話そう", None, None), None);
    }

    #[test]
    fn repeated_sounds_are_doubted() {
        assert_eq!(judge("あのあのあのあのね", None, None), Some(Doubt::Repeat));
        assert_eq!(judge("ごめんごめんごめんごめん", None, None), Some(Doubt::Repeat));
        assert_eq!(judge("ねえねえねえ", LOUD, None), None);
        assert_eq!(judge("はははははははは", LOUD, None), None);
    }

    #[test]
    fn mimetic_words_from_the_log_are_doubted() {
        for t in ["くんくん", "くすくす", "もぐもぐ", "クンクン。", "ぺこぺこ"] {
            assert_eq!(judge(t, LOUD, None), Some(Doubt::Mimetic), "{t}");
        }
        assert_eq!(judge("ねえねえ", LOUD, None), None);
        assert_eq!(judge("うんうん", LOUD, None), None);
        assert_eq!(judge("ああ", LOUD, None), Some(Doubt::Short));
    }

    #[test]
    fn weak_short_voice_is_doubted_but_clear_words_pass() {
        let quiet = Some((440, -36.0));
        assert_eq!(judge("音楽止め", quiet, None), Some(Doubt::Weak));
        assert_eq!(judge("こんにちは", Some((320, -31.0)), None), Some(Doubt::Weak));
        assert_eq!(judge("うん", quiet, None), None);
        assert_eq!(judge("おやすみ", quiet, None), None);
        assert_eq!(judge("音楽止め", Some((440, -20.0)), None), Some(Doubt::Short));
        assert_eq!(judge("今日はいい天気だったね", Some((440, -36.0)), None), Some(Doubt::Fast));
    }

    #[test]
    fn joined_fragments_are_doubted() {
        assert_eq!(judge("この、映画の話", LOUD, Some("この")), Some(Doubt::Joined));
        let mut h = HeardDoubt::new();
        let (_, a) = h.act("この、映画の話", LOUD, Some("この"), 0).unwrap();
        assert!(matches!(a, Act::Hint(ref s) if s.contains("「この」")), "{a:?}");
    }

    #[test]
    fn too_many_chars_for_the_voice_is_doubted() {
        let t = "明日の朝の会議の資料をまとめておいて";
        assert_eq!(judge(t, Some((800, -20.0)), None), Some(Doubt::Fast));
        assert_eq!(judge(t, Some((2500, -20.0)), None), None);
        assert_eq!(judge(t, None, None), None);
    }

    #[test]
    fn numbers_get_a_confirm_hint() {
        assert_eq!(judge("明日は7時に起こして", LOUD, None), Some(Doubt::Number));
        assert_eq!(judge("１５分後に教えて", LOUD, None), Some(Doubt::Number));
        let mut h = HeardDoubt::new();
        let (_, a) = h.act("明日は7時に起こして", LOUD, None, 0).unwrap();
        assert!(matches!(a, Act::Hint(ref s) if s.contains("数字")), "{a:?}");
    }

    #[test]
    fn sure_doubts_ask_once_then_hint_until_cooled() {
        let mut h = HeardDoubt::new();
        let quiet = Some((440, -36.0));
        let (_, a) = h.act("音楽止め", quiet, None, 1_000).unwrap();
        assert_eq!(a, Act::Ask(ASK_LINES[0]));
        let (_, a) = h.act("音楽止め", quiet, None, 20_000).unwrap();
        assert!(matches!(a, Act::Hint(ref s) if s.contains("小さく短い声")), "{a:?}");
        let (_, a) = h.act("我们走吧", None, None, 1_000 + ASK_COOLDOWN_MS).unwrap();
        assert_eq!(a, Act::Ask(ASK_LINES[1]));
    }

    #[test]
    fn hints_only_for_the_rest() {
        let mut h = HeardDoubt::new();
        for (t, v, held) in [
            ("電気", LOUD, None),
            ("くんくん", Some((540, -36.0)), None),
            ("この、映画の話", LOUD, Some("この")),
            ("明日の朝の会議の資料をまとめておいて", Some((500, -20.0)), None),
        ] {
            let (_, a) = h.act(t, v, held, 0).unwrap();
            assert!(matches!(a, Act::Hint(ref s) if s.starts_with(NOTE)), "{t} {a:?}");
        }
        assert!(h.act("今日は暑いね", LOUD, None, 0).is_none());
    }

    #[test]
    fn ask_lines_fit_the_reply_rules() {
        for l in all_lines() {
            assert!(l.chars().count() <= 60, "{l}");
            assert!(!l.contains("です") && !l.contains("ます"), "{l}");
        }
    }
}
