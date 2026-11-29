//! r54: 割り込み（barge-in。話している間に話しかけられたら声を止めて聞く）。`--barge-in` のときだけ（既定オフ）。
//!
//! 考え方は OpenAmika（MIT、`speech/api.py` の割り込みと「どこまで話したか」）を参考にした。コードは写していない。
//!
//! 回り込みの消し込み（AEC）は無い。自分の声で止まらないよう、仮の控えめな決まりにしている（実マイク未測定）:
//! - 声の出始めから `guard_ms`（既定 400 ms）はマイクを止めたまま（その間の音は捨てる）
//! - 話し始め（`Endpointer` の声の始まり）のうえで、声の窓の RMS が `min_db`（既定 -30 dBFS）以上のときだけ止める
//! - 止めたあとの発話は普段どおり聞き取り → 呼びかけの照合（既定オン）を通る。呼びかけが無ければ捨てて待ちに戻る

/// 声の出始めからマイクを開けるまで（ms）。仮の値
pub const DEFAULT_GUARD_MS: u64 = 400;
/// 割り込みとみなす声の強さ（声の窓の RMS、dBFS）。仮の値（実マイク未測定）
pub const DEFAULT_MIN_DB: f32 = -30.0;
/// 「どこまで話したか」に渡す字数
pub const TAIL_CHARS: usize = 4;
/// 作り終えていないときの、1 字あたりの声の長さの見積もり（ms）。仮の値
pub const MS_PER_CHAR: u64 = 130;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BargeIn {
    pub guard_ms: u64,
    pub min_db: f32,
}

impl Default for BargeIn {
    fn default() -> Self {
        Self {
            guard_ms: DEFAULT_GUARD_MS,
            min_db: DEFAULT_MIN_DB,
        }
    }
}

impl BargeIn {
    /// マイクを開けてよいか（声の出始め `sound_start` から `guard_ms` たった）
    pub fn armed(&self, sound_start: Option<u64>, now: u64) -> bool {
        sound_start.is_some_and(|s| now >= s + self.guard_ms)
    }

    /// 止めるか（話し始めの途中で、声の強さがしきい値以上）
    pub fn fires(&self, in_speech: bool, voiced_db: f32) -> bool {
        in_speech && voiced_db >= self.min_db
    }
}

/// 再生位置から、言い終えた部分の最後の `n` 字を見積もる。`total_ms` は声全体の長さ（作り終えていなければ見積もり）。
pub fn spoken_tail(reply: &str, pos_ms: u64, total_ms: u64, n: usize) -> String {
    let chars: Vec<char> = reply.chars().collect();
    if chars.is_empty() || total_ms == 0 || pos_ms == 0 {
        return String::new();
    }
    let k = ((chars.len() as u64 * pos_ms.min(total_ms)) / total_ms) as usize;
    let k = k.min(chars.len());
    chars[k.saturating_sub(n)..k].iter().collect()
}

/// 声全体の長さ（作り終えていれば実際の長さ、まだなら字数からの見積もりと届いた分の大きいほう）
pub fn total_ms(reply: &str, have_ms: u64, done: bool) -> u64 {
    if done {
        have_ms
    } else {
        have_ms.max(reply.chars().count() as u64 * MS_PER_CHAR)
    }
}

/// 次の頼みの頭に付ける短い添え書き（記憶の塊と同じ場所。中身はコンパニオン自身の返事の一部だけ）
pub fn hint(tail: &str) -> Option<String> {
    (!tail.trim().is_empty()).then(|| {
        format!("（あなたの直前の返事は「…{tail}」のあたりで相手に遮られました。必要なら踏まえてください）\n")
    })
}

/// r79: 割り込みと相づちの聞き分け（`--barge-backchannel`、`--barge-in` と併せて使う。既定オフ。
/// `docs/records/duplex-design-r75.md` 4 章）。強い声の話し始めでは止めず音量を下げ、声の部分が `decide_ms` を超えたら止める。
/// それより短く終わった声は聞き取り、相づち・自分の声の回り込みなら音量を戻して話し続け、ほかは止めてその発話に答える
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Backchannel {
    /// これより長く声が続いたら割り込みとして止める（ms）
    pub decide_ms: u64,
    /// 決めるまでの音量（1.0 がそのまま）。0.316 は -10 dB
    pub duck: f32,
}

pub const DEFAULT_DECIDE_MS: u64 = 800;
pub const DEFAULT_DUCK: f32 = 0.316;

impl Default for Backchannel {
    fn default() -> Self {
        Self {
            decide_ms: DEFAULT_DECIDE_MS,
            duck: DEFAULT_DUCK,
        }
    }
}

/// 相づちの言葉（揃えた後の形。全体がこれのどれか、またはこれの繰り返しなら相づち）
pub const BACKCHANNELS: &[&str] = &[
    "うん",
    "うんうん",
    // r101: 「うん」が「うむ」と聞き取られることがある（§107）
    "うむ",
    "ん",
    "んー",
    "はい",
    "はいはい",
    "ええ",
    "へえ",
    "へー",
    "へ",
    "ほう",
    "ほー",
    "ふーん",
    "ふん",
    "なるほど",
    "そっか",
    "そうか",
    "そうなんだ",
    "そうなの",
    "そうだね",
    "そうそう",
    "たしかに",
    "確かに",
    "あー",
    "あ",
    "おー",
    "お",
    "すごい",
    "いいね",
    "わかる",
];

fn fold(text: &str) -> String {
    // 長音は揃えると落ちるので、「へー」も「へ」になる
    crate::wake::normalize(text)
}

/// r79: 相づちか（記号・長音・空白を除いた全体が、相づちの言葉か、その 2 回の繰り返し）
pub fn is_backchannel(text: &str) -> bool {
    let t = fold(text);
    if t.is_empty() {
        return false;
    }
    BACKCHANNELS.iter().any(|w| {
        let w = fold(w);
        t == w || t == format!("{w}{w}")
    })
}

/// r79: 聞こえた文のうち、いま話している返事の文にも出てくる 2 字の組の割合（0〜1）。組が 2 つ未満なら 0。
/// 回り込みの安全網（`docs/records/duplex-design-r75.md` 3 章）: これが高ければ自分の声を拾ったとみなす
pub fn echo_overlap(heard: &str, reply: &str) -> f32 {
    let h: Vec<char> = fold(heard).chars().collect();
    let r: Vec<char> = fold(reply).chars().collect();
    if h.len() < 3 {
        return 0.0;
    }
    let grams: Vec<(char, char)> = h.windows(2).map(|w| (w[0], w[1])).collect();
    let in_reply = |g: &(char, char)| r.windows(2).any(|w| (w[0], w[1]) == *g);
    grams.iter().filter(|g| in_reply(g)).count() as f32 / grams.len() as f32
}

/// r79: 自分の声とみなす割合
pub const ECHO_OVERLAP: f32 = 0.5;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backchannels_and_not() {
        for t in [
            "うん",
            "うんうん。",
            "うむ。",
            "へー",
            "なるほど！",
            "そっか",
            "はい",
            "確かに",
        ] {
            assert!(is_backchannel(t), "{t}");
        }
        for t in [
            "待って",
            "ちょっとストップ",
            "うん、でもさ",
            "それは違うよ",
            "",
            "。",
        ] {
            assert!(!is_backchannel(t), "{t}");
        }
    }

    #[test]
    fn echo_overlap_finds_own_voice() {
        let reply = "明日は晴れるみたいだよ。傘はいらないね";
        assert!(echo_overlap("晴れるみたいだよ", reply) >= ECHO_OVERLAP);
        assert!(echo_overlap("傘はいらない", reply) >= ECHO_OVERLAP);
        assert!(echo_overlap("ちょっと待って", reply) < ECHO_OVERLAP);
        assert!(echo_overlap("うん", reply) == 0.0);
    }

    #[test]
    fn guard_waits_for_sound_start() {
        let b = BargeIn::default();
        assert!(!b.armed(None, 10_000));
        assert!(!b.armed(Some(1_000), 1_399));
        assert!(b.armed(Some(1_000), 1_400));
    }

    #[test]
    fn fires_only_when_loud_and_in_speech() {
        let b = BargeIn::default();
        assert!(!b.fires(false, -10.0));
        assert!(!b.fires(true, -35.0));
        assert!(b.fires(true, -30.0));
    }

    #[test]
    fn tail_follows_position() {
        let r = "今日はいい天気だね。散歩しよう。";
        assert_eq!(spoken_tail(r, 0, 2_000, 4), "");
        assert_eq!(spoken_tail(r, 1_000, 2_000, 4), "い天気だ");
        assert_eq!(spoken_tail(r, 5_000, 2_000, 4), "しよう。");
        assert_eq!(spoken_tail("あ", 1_000, 1_000, 4), "あ");
        assert_eq!(spoken_tail("", 1_000, 1_000, 4), "");
    }

    #[test]
    fn total_uses_estimate_until_done() {
        assert_eq!(total_ms("あいう", 100, false), 3 * MS_PER_CHAR);
        assert_eq!(total_ms("あいう", 1_000, false), 1_000);
        assert_eq!(total_ms("あいう", 100, true), 100);
    }

    #[test]
    fn hint_empty_is_none() {
        assert!(hint("  ").is_none());
        assert!(hint("天気だね").unwrap().contains("天気だね"));
    }
}
