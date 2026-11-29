//! 返事の毒の強さ（`--tone LEVEL`、既定オフ）。オーナーの話（2026-11-27）「光属性すぎる」「めんどくさいこと言われた時は毒も」
//! 「声で変えられるように」。
//!
//! - 強さは 3 つ: やさしめ（指示はそのまま）・ふつう（めんどくさい頼みに一言の毒）・毒多め（ふだんの話でもからかう）
//! - 返事の頼みを組むときに、指示（`--llm-system`）の「やさしく、短く返事を」の所へ強さの文を入れる（[`apply`]）。
//!   知らせ・イベントの指示には入れない。強さは共有の数（`ReplyStyle::tone`）で、返事を作る側が頼みのたびに読む
//! - 声の「毒多めでいいよ」「もうちょっと優しくして」「毒なしで」「いつもの感じに戻して」で替える（[`parse`]）。
//!   LLM には渡さず決めた文で答える。`--tone-state FILE` があれば、替えた強さを書いて立て直しても残す
use std::path::PathBuf;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::Arc;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    Gentle = 0,
    Normal = 1,
    Spicy = 2,
}

impl Level {
    pub fn from_u8(n: u8) -> Level {
        match n {
            0 => Level::Gentle,
            1 => Level::Normal,
            _ => Level::Spicy,
        }
    }

    /// 引数・状態ファイルの名前（英語の名前でも日本語の名前でも読む）
    pub fn parse_name(s: &str) -> Option<Level> {
        match s.trim() {
            "gentle" | "やさしめ" => Some(Level::Gentle),
            "normal" | "ふつう" => Some(Level::Normal),
            "spicy" | "毒多め" => Some(Level::Spicy),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Level::Gentle => "gentle",
            Level::Normal => "normal",
            Level::Spicy => "spicy",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Level::Gentle => "やさしめ",
            Level::Normal => "ふつう",
            Level::Spicy => "毒多め",
        }
    }

    fn step(self, up: bool) -> Level {
        let n = self as u8;
        Level::from_u8(if up { (n + 1).min(Level::Spicy as u8) } else { n.saturating_sub(1) })
    }
}

/// 指示の中の、強さの文を入れる所（`system-v4.txt` の文）。ここの「やさしく、」を外して強さの文を続ける
pub const ANCHOR: &str = "相手の話に、やさしく、短く返事をしてください。";
const ANCHOR_NEW: &str = "相手の話に、短く返事をしてください。";

/// 毒も嫌味も言わない・言うときの決まりのうち、強さによらない部分
const GUARD: &str = "ただし相手が落ち込んでいる・疲れている・具合が悪い・何かがうまくいかなくて困っているときは、毒は言わずにやさしく寄り添ってください。知識や調べものの答えを聞かれたときは、毒は入れずに答えだけを言ってください。悪口・見た目や人柄を責める言葉・本気で突き放す言い方・頼みを断るだけの返事はしないでください。「また」「何回」「何度も」「さっきも」などくり返しを責める言い方は、前のやり取りで本当に同じことを言われたときだけにしてください。";

/// ふつう（`eval/llm/system-v5.txt` の文に、「また」の決まりを足したもの）
pub const NORMAL: &str = "いつもやさしいだけでなく、ときどき軽い毒や嫌味もまぜてください。特に、めんどくさい頼み・無茶ぶり・わがまま・同じことのくり返し・言い訳を言われたときは、少しあきれたり、ちくっと一言言い返したりしてください。毒は短い一言だけにして、そのあとは必ず頼みに応えるか話に付き合ってください。付き合うときの言い方は「まったくもう」「はいはい」「仕方ないなあ」「今回だけだよ」などから毎回変えてください。";

/// 毒多め
pub const SPICY: &str = "相手の顔・見た目・体型・性格のことは、どんなときも言わないでください。そのうえで、やさしいだけでなく、毒や嫌味を多めにまぜてください。ふつうの話でも、相手の言ったことやしたことを、ちょっとからかったり皮肉を言ったりしてかまいません。呼び方は「君」のままにしてください。めんどくさい頼み・無茶ぶり・わがまま・同じことのくり返し・言い訳を言われたときは、遠慮なくあきれたり、ちくっと言い返したりしてください。毒は一言か二言にして、そのあとは必ず頼みに応えるか話に付き合ってください。付き合うときの言い方は「まったくもう」「はいはい」「仕方ないなあ」「今回だけだよ」などから毎回変えてください。";

/// 強さの文を指示に入れる。やさしめは指示のまま。入れる所（[`ANCHOR`]）が無い指示なら、終わりに足す
pub fn apply(system: &str, level: Level) -> String {
    let body = match level {
        Level::Gentle => return system.to_string(),
        Level::Normal => NORMAL,
        Level::Spicy => SPICY,
    };
    if system.contains(ANCHOR) {
        system.replacen(ANCHOR, &format!("{ANCHOR_NEW}{body}{GUARD}"), 1)
    } else {
        format!("{}\n{body}{GUARD}", system.trim_end())
    }
}

/// 声の頼み
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ask {
    Set(Level),
    /// 一段やさしく（false）・一段毒を多く（true）
    Step(bool),
}

const KEYS: &[&str] = &["毒", "嫌味", "いやみ", "イヤミ", "辛口", "意地悪"];
/// 毒をなしに
const OFF: &[&str] = &["なし", "無し", "やめて", "抜いて", "いらない", "要らない", "言わないで", "ゼロ"];
/// 一段減らす
const DOWN: &[&str] = &["少なめ", "控えめ", "弱め", "減らして", "抑えて", "少なく", "弱く"];
/// いつもに戻す
const BACK: &[&str] = &["戻して", "戻って", "どおり", "通り", "普通に", "ふつうに"];
/// 一段増やす
const UP: &[&str] = &["多め", "強め", "増やして", "きつめ", "多く", "強く", "もっと"];
/// 頼みの言い終わり（「上司が毒舌になった」のような話を拾わないため）
const ENDS: &[&str] = &[
    "して", "してね", "してよ", "で", "でね", "いい", "いいよ", "お願い", "ちょうだい", "やめて", "戻して", "戻って", "減らして", "増やして",
    "抑えて", "抜いて", "言わないで", "いらない", "要らない",
];
/// 言い切りの「優しくして」は一段やさしく
const SOFTER: &[&str] = &[
    "優しくして",
    "やさしくして",
    "優しくしてよ",
    "やさしくしてよ",
    "もっと優しくして",
    "もっとやさしくして",
    "もうちょっと優しくして",
    "もうちょっとやさしくして",
    "もう少し優しくして",
    "もう少しやさしくして",
];
const NORMAL_SAYS: &[&str] = &["いつものルナに戻して", "いつもの感じに戻して", "いつものルナに戻って"];
/// 長い文は頼みとみなさない（ふだんの話に言葉が入っただけのことが多い）
const MAX_CHARS: usize = 24;

/// 聞いた文が強さを替える頼みか
pub fn parse(heard: &str) -> Option<Ask> {
    let mut s: String = heard
        .chars()
        .filter(|c| !c.is_whitespace() && !"、。,.!！〜ー~…".contains(*c))
        .collect();
    if s.contains('?') || s.contains('？') || s.chars().count() > MAX_CHARS {
        return None;
    }
    for head in ["ルナ", "るな"] {
        if let Some(r) = s.strip_prefix(head) {
            s = r.to_string();
        }
    }
    if SOFTER.contains(&s.as_str()) {
        return Some(Ask::Step(false));
    }
    if NORMAL_SAYS.contains(&s.as_str()) {
        return Some(Ask::Set(Level::Normal));
    }
    let has = |l: &[&str]| l.iter().any(|w| s.contains(w));
    if !has(KEYS) || !ENDS.iter().any(|e| s.ends_with(e)) {
        return None;
    }
    if has(OFF) {
        Some(Ask::Set(Level::Gentle))
    } else if has(DOWN) {
        Some(Ask::Step(false))
    } else if has(BACK) {
        Some(Ask::Set(Level::Normal))
    } else if has(UP) {
        Some(Ask::Step(true))
    } else {
        None
    }
}

/// 替えたときの決めた文
pub fn answer(from: Level, to: Level) -> String {
    if from == to {
        return match to {
            Level::Gentle => "もうこれ以上はやさしくならないよ。今がいちばんやさしめ。".into(),
            Level::Spicy => "もうこれ以上は毒を増やせないよ。今がいちばん多め。".into(),
            Level::Normal => "今もう、いつもの感じだよ。".into(),
        };
    }
    match to {
        Level::Gentle => "わかった、これからはやさしめにするね。".into(),
        Level::Normal => "わかった、いつもの感じでいくね。".into(),
        Level::Spicy => "はいはい、これからは毒多めでいくから覚悟してね。".into(),
    }
}

/// 強さとその置き場
#[derive(Debug)]
pub struct Tone {
    level: Arc<AtomicU8>,
    state: Option<PathBuf>,
}

impl Tone {
    /// `handle` は返事を作る側と分け合う強さ（`--tone` の値が入っている）。置き場に強さが書いてあればそれにする。
    /// 読めない中身は記録の一言を返して `--tone` のまま
    pub fn new(handle: Arc<AtomicU8>, state: Option<PathBuf>) -> (Tone, Option<String>) {
        let mut note = None;
        let default = Level::from_u8(handle.load(Ordering::Relaxed));
        let mut level = default;
        if let Some(p) = &state {
            if let Ok(s) = std::fs::read_to_string(p) {
                match Level::parse_name(&s) {
                    Some(l) => level = l,
                    None => note = Some(format!("毒の強さ: {} が読めないので {} にする", p.display(), default.label())),
                }
            }
        }
        handle.store(level as u8, Ordering::Relaxed);
        (Tone { level: handle, state }, note)
    }

    pub fn level(&self) -> Level {
        Level::from_u8(self.level.load(Ordering::Relaxed))
    }

    /// 聞いた文が頼みなら替えて、決めた文と記録の一言を返す
    pub fn voice(&mut self, heard: &str) -> Option<(String, String)> {
        let ask = parse(heard)?;
        let from = self.level();
        let to = match ask {
            Ask::Set(l) => l,
            Ask::Step(up) => from.step(up),
        };
        let mut note = format!("毒の強さ: {} → {}", from.label(), to.label());
        if to != from {
            self.level.store(to as u8, Ordering::Relaxed);
            if let Some(p) = &self.state {
                if let Err(e) = write_state(p, to) {
                    note.push_str(&format!("（{} に書けない: {}。立て直すまではこのまま）", p.display(), e.kind()));
                }
            }
        }
        Some((answer(from, to), note))
    }
}

fn write_state(p: &std::path::Path, l: Level) -> std::io::Result<()> {
    let tmp = p.with_extension("tmp");
    std::fs::write(&tmp, format!("{}\n", l.name()))?;
    std::fs::rename(&tmp, p)
}

#[cfg(test)]
mod tests {
    use super::*;

    const V4: &str = include_str!("../../prompts/system-v4.txt");
    const V5: &str = include_str!("../../prompts/system-v5.txt");
    const V6: &str = include_str!("../../prompts/system-v6.txt");

    #[test]
    fn v6_keeps_the_anchor_and_only_changes_the_head() {
        assert!(V6.contains(ANCHOR));
        let head = "あなたは机の上にいる小さな相棒です。";
        let tail = V4.strip_prefix(head).unwrap();
        assert!(V6.starts_with("あなたは机の上にいる小さな相棒のルナです。") && V6.ends_with(tail));
        for l in [Level::Normal, Level::Spicy] {
            let a = apply(V6, l);
            assert!(a.contains(GUARD) && a.contains("好意や感謝には気づいています") && !a.contains("やさしく、短く"));
        }
    }

    #[test]
    fn normal_is_v5_plus_the_repeat_rule_and_gentle_keeps_the_prompt() {
        assert_eq!(apply(V4, Level::Gentle), V4);
        let n = apply(V4.trim(), Level::Normal);
        let rule = "「また」「何回」「何度も」「さっきも」などくり返しを責める言い方は、前のやり取りで本当に同じことを言われたときだけにしてください。";
        assert_eq!(n.replacen(rule, "", 1), V5.trim(), "ふつうは system-v5 に「また」の決まりを足しただけ");
        let s = apply(V4, Level::Spicy);
        assert!(s.contains("毒や嫌味を多めに") && s.contains(GUARD) && !s.contains("やさしく、短く"));
        assert!(apply("ほかの指示。", Level::Normal).ends_with(GUARD), "入れる所が無ければ終わりに");
    }

    #[test]
    fn spoken_requests_change_the_level_and_small_talk_does_not() {
        use Ask::*;
        for (t, want) in [
            ("今日は毒多めでいいよ", Step(true)),
            ("ルナ、もっと毒舌で", Step(true)),
            ("嫌味強めでお願い", Step(true)),
            ("もうちょっと優しくして", Step(false)),
            ("毒少なめにして", Step(false)),
            ("毒もっと少なめで", Step(false)),
            ("毒なしで", Set(Level::Gentle)),
            ("嫌味言わないで", Set(Level::Gentle)),
            ("毒はいつもどおりでいいよ", Set(Level::Normal)),
            ("いつもの感じに戻して", Set(Level::Normal)),
        ] {
            assert_eq!(parse(t), Some(want), "{t}");
        }
        for t in [
            "上司がもっと毒舌になった",
            "フグの毒って強いの？",
            "毒多めってどういう意味？",
            "あの人いつも嫌味ばっかり言うんだよね、ほんとに困るし疲れちゃうよ",
            "優しくしてくれてありがとう",
            "あの人いつも嫌味言うんだよ",
            "あの上司もっと嫌味言うようになったんだよ",
            "今日は暑いね",
        ] {
            assert_eq!(parse(t), None, "{t}");
        }
    }

    #[test]
    fn steps_stop_at_the_ends_and_the_state_survives_a_restart() {
        assert_eq!(Level::Gentle.step(false), Level::Gentle);
        assert_eq!(Level::Gentle.step(true), Level::Normal);
        assert_eq!(Level::Normal.step(true), Level::Spicy);
        assert_eq!(Level::Spicy.step(true), Level::Spicy);
        assert_eq!(Level::Spicy.step(false), Level::Normal);
        assert_eq!(Level::Normal.step(false), Level::Gentle);

        let d = std::env::temp_dir().join(format!("dc-tone-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let p = d.join("tone.txt");
        let h = Arc::new(AtomicU8::new(Level::Normal as u8));
        let (mut t, note) = Tone::new(h.clone(), Some(p.clone()));
        assert!(note.is_none());
        let (say, _) = t.voice("毒多めでいいよ").unwrap();
        assert_eq!(say, answer(Level::Normal, Level::Spicy));
        assert_eq!(Level::from_u8(h.load(Ordering::Relaxed)), Level::Spicy, "返事を作る側にも届く");
        let (say, _) = t.voice("もっと毒多めで").unwrap();
        assert!(say.contains("これ以上"), "上の端では替えずにそう言う");
        assert!(t.voice("今日は暑いね").is_none());
        let normal = || Arc::new(AtomicU8::new(Level::Normal as u8));
        let (t2, _) = Tone::new(normal(), Some(p.clone()));
        assert_eq!(t2.level(), Level::Spicy, "立て直しても残る");
        std::fs::write(&p, "?\n").unwrap();
        let (t3, note) = Tone::new(normal(), Some(p));
        assert_eq!((t3.level(), note.is_some()), (Level::Normal, true));
        std::fs::remove_dir_all(&d).unwrap();
    }
}
