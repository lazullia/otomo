//! r45: 短すぎる聞き取り（相づち・フィラー・1 文字・記号だけ）でターンを起こさない判定。
//!
//! `--drop-trivial-utterance` を付けたときだけ使う（既定オフ。付けなければ r44 までと同じ）。
//! きっかけは r41-2 の測定: Haas は雑音だけを入れても 20 本中 12 本で何か返し、
//! そのうち 11 本が「うん。」か「ん。」だった（docs/records/openamika-turn-r45.md）。
//!
//! 出典: `Mode::Short` の長さの規則は OpenAmika（https://github.com/zeekk0/OpenAmika、
//! speech/api.py の `_is_trivial_utterance`、MIT License、Copyright (c) 2026 MekaHime Inc.）を
//! 参考に、この crate 向けに Rust で書き直したもの（Python のコードは写していない）。
//! 規則の考え方（かなだけなら 3 字以下、漢字だけなら 1 字以下、混在なら 3 字以下、
//! 英字 1 語なら 4 字以下を短すぎるとみなす）は OpenAmika による。MIT の全文は
//! docs/records/openamika-turn-r45.md の末尾にある。`Mode::Fillers`/`Mode::Noise` の語の表はこの crate 独自。

/// 判定のやり方（`--trivial-mode`）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// 記号だけ・かな 1 文字・フィラー（えー・あの・んー…）だけを捨てる。「うん」「はい」は残す
    Fillers,
    /// `Fillers` に「うん」「ん」系を足す。雑音から出る「うん。」を止める代わりに、本物の「うん」も捨てる
    Noise,
    /// OpenAmika に倣った長さの規則。「はい」「いいえ」も捨てる
    Short,
}

impl Mode {
    pub fn parse(s: &str) -> Option<Mode> {
        match s {
            "fillers" => Some(Mode::Fillers),
            "noise" => Some(Mode::Noise),
            "short" => Some(Mode::Short),
            _ => None,
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Mode::Fillers => "fillers",
            Mode::Noise => "noise",
            Mode::Short => "short",
        }
    }
}

/// `--drop-trivial-utterance` だけを付けたときのやり方（目的が雑音の「うん」なので `Noise`）。
pub const DEFAULT_MODE: Mode = Mode::Noise;

/// フィラー・言いよどみ（正規化のあと、ひらがな・長音のまま比べる）。返事として意味を持つ語は入れない。
pub const FILLERS: &[&str] = &[
    "え",
    "えー",
    "えっと",
    "えーと",
    "えーっと",
    "えと",
    "あ",
    "あー",
    "あの",
    "あのー",
    "あっ",
    "う",
    "うー",
    "うーん",
    "うーむ",
    "お",
    "おー",
    "ま",
    "まあ",
    "まー",
    "その",
    "そのー",
    "なんか",
    "ふー",
    "はぁ",
    "ほー",
    "へー",
];

/// `Noise` で足す語（Haas が雑音・無音に返した形。r41-2）。本物の相づちとは区別できない。
pub const NOISE_WORDS: &[&str] = &["ん", "んー", "んん", "んんん", "うん", "うんー", "うむ"];

/// 1 文字でも残す語（かな 1 文字の規則の例外）。
pub const KEEP_SINGLE: &[&str] = &[];

/// 正規化: 全角英数→半角、カタカナ→ひらがな、英字は小文字、文字・数字・長音以外（句読点・記号・空白）は除く。
pub fn normalize(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars() {
        let c = match c as u32 {
            0xFF01..=0xFF5E => char::from_u32(c as u32 - 0xFEE0).unwrap_or(c),
            0x30A1..=0x30F6 => char::from_u32(c as u32 - 0x60).unwrap_or(c),
            _ => c,
        };
        if c == 'ー' || c == '〜' || c == '～' {
            // 長音は 1 つにまとめる（「えーーー」→「えー」）。波線も長音とみなす
            if !out.ends_with('ー') && !out.is_empty() {
                out.push('ー');
            }
            continue;
        }
        if c.is_alphanumeric() {
            out.extend(c.to_lowercase());
        }
    }
    out
}

fn is_kana(c: char) -> bool {
    matches!(c as u32, 0x3041..=0x309F) || c == 'ー'
}

fn is_kanji(c: char) -> bool {
    matches!(c as u32, 0x4E00..=0x9FFF | 0x3400..=0x4DBF | 0xF900..=0xFAFF) || c == '々'
}

/// 短すぎる（ターンを起こさない）なら true。
pub fn is_trivial(text: &str, mode: Mode) -> bool {
    let n = normalize(text);
    if n.is_empty() {
        return true;
    }
    match mode {
        Mode::Fillers | Mode::Noise => {
            let one_kana = n.chars().count() == 1 && n.chars().all(is_kana);
            if one_kana && !KEEP_SINGLE.contains(&n.as_str()) {
                return true;
            }
            if FILLERS.contains(&n.as_str()) {
                return true;
            }
            mode == Mode::Noise && NOISE_WORDS.contains(&n.as_str())
        }
        Mode::Short => {
            let len = n.chars().count();
            if n.chars().all(|c| c.is_ascii_alphabetic()) {
                return len <= 4;
            }
            if n.chars().all(is_kana) {
                return len <= 3;
            }
            if n.chars().all(is_kanji) {
                return len <= 1;
            }
            len <= 3
        }
    }
}

/// r46: 声の長さ・強さとの併用の既定のしきい値。**実マイク未測定の仮値**（保守的に、捨てる側を狭く置いた）。
/// 声の部分がこれより短ければ「短い」（ms）。VAD の `min_voiced_ms` 300 ms より短いものは、もともと届かない。
pub const DEFAULT_SHORT_MS: u64 = 350;
/// 声の窓の RMS がこれより小さければ「小さい」（dBFS）。r41-2 の合成では普通の声が約 -23 dBFS、小声条件で約 -38 dBFS。
pub const DEFAULT_QUIET_DB: f32 = -45.0;

/// r46: 併用のしきい値（`--trivial-short-ms`・`--trivial-quiet-db`）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Acoustic {
    pub short_ms: u64,
    pub quiet_db: f32,
}

impl Default for Acoustic {
    fn default() -> Self {
        Self {
            short_ms: DEFAULT_SHORT_MS,
            quiet_db: DEFAULT_QUIET_DB,
        }
    }
}

impl Acoustic {
    /// 声が短い、または小さい
    pub fn weak(&self, voiced_ms: u64, voiced_db: f32) -> bool {
        voiced_ms < self.short_ms || voiced_db < self.quiet_db
    }
}

/// r46: 判定の結果。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// 文字が当たらない（音響に関わらず残す）
    Keep,
    /// 文字は当たったが、声が普通の長さ・強さなので残す（併用のときだけ）
    KeepByVoice,
    /// 捨てる
    Drop,
}

/// r46: 文字の規則と、あれば声の長さ・強さで決める。`acoustic` が無ければ r45 と同じ（文字だけ）。
/// 併用で声の数値が無い（マイク以外）ときは、文字だけで決める。
pub fn judge(
    text: &str,
    mode: Mode,
    acoustic: Option<Acoustic>,
    voice: Option<(u64, f32)>,
) -> Verdict {
    if !is_trivial(text, mode) {
        return Verdict::Keep;
    }
    match (acoustic, voice) {
        (Some(a), Some((ms, db))) if !a.weak(ms, db) => Verdict::KeepByVoice,
        _ => Verdict::Drop,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_basic() {
        assert_eq!(normalize("ウン。"), "うん");
        assert_eq!(normalize(" えーーーっと… "), "えーっと");
        assert_eq!(normalize("ＯＫ！"), "ok");
        assert_eq!(normalize("？！。"), "");
    }

    #[test]
    fn fillers_keeps_real_answers() {
        for t in [
            "はい。",
            "うん。",
            "いいえ",
            "ええ",
            "そう",
            "うんうん",
            "水",
            "元気？",
            "ねえ。",
        ] {
            assert!(!is_trivial(t, Mode::Fillers), "{t}");
        }
        for t in ["", "。", "えーっと", "あのー", "れ", "ん。", "ア"] {
            assert!(is_trivial(t, Mode::Fillers), "{t}");
        }
    }

    #[test]
    fn noise_drops_un() {
        assert!(is_trivial("うん。", Mode::Noise));
        assert!(is_trivial("ん。", Mode::Noise));
        assert!(is_trivial("んー", Mode::Noise));
        assert!(!is_trivial("はい", Mode::Noise));
        assert!(!is_trivial("うんうん", Mode::Noise));
        assert!(!is_trivial("こんにちは。", Mode::Noise));
    }

    #[test]
    fn short_like_openamika() {
        assert!(is_trivial("はい", Mode::Short));
        assert!(is_trivial("いいえ", Mode::Short));
        assert!(is_trivial("水", Mode::Short));
        assert!(is_trivial("ok", Mode::Short));
        assert!(!is_trivial("天気", Mode::Short));
        assert!(!is_trivial("こんにちは", Mode::Short));
        assert!(!is_trivial("hello", Mode::Short));
    }

    #[test]
    fn acoustic_boundaries() {
        let a = Acoustic::default();
        assert!(a.weak(349, -20.0));
        assert!(!a.weak(350, -20.0));
        assert!(a.weak(800, -45.1));
        assert!(!a.weak(800, -45.0));
    }

    #[test]
    fn judge_combined() {
        let a = Some(Acoustic::default());
        // 普通の「うん」は残す
        assert_eq!(
            judge("うん。", Mode::Noise, a, Some((500, -25.0))),
            Verdict::KeepByVoice
        );
        // 短いだけ・小さいだけのどちらでも捨てる
        assert_eq!(
            judge("うん。", Mode::Noise, a, Some((320, -25.0))),
            Verdict::Drop
        );
        assert_eq!(
            judge("うん。", Mode::Noise, a, Some((900, -50.0))),
            Verdict::Drop
        );
        // 文字が当たらなければ、短く小さくても捨てない
        assert_eq!(
            judge("こんにちは", Mode::Noise, a, Some((300, -60.0))),
            Verdict::Keep
        );
        assert_eq!(
            judge("はい", Mode::Noise, a, Some((300, -60.0))),
            Verdict::Keep
        );
        // 声の数値が無ければ文字だけ
        assert_eq!(judge("うん", Mode::Noise, a, None), Verdict::Drop);
    }

    #[test]
    fn judge_without_acoustic_is_r45() {
        for t in ["うん", "はい", "えーっと", "こんにちは", "", "ね"] {
            for m in [Mode::Fillers, Mode::Noise, Mode::Short] {
                let v = judge(t, m, None, Some((5000, -10.0)));
                assert_eq!(v == Verdict::Drop, is_trivial(t, m), "{t} {m:?}");
                assert_ne!(v, Verdict::KeepByVoice);
            }
        }
    }

    #[test]
    fn mode_parse() {
        for m in [Mode::Fillers, Mode::Noise, Mode::Short] {
            assert_eq!(Mode::parse(m.name()), Some(m));
        }
        assert_eq!(Mode::parse("x"), None);
    }
}
