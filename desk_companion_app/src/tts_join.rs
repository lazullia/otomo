//! r163: 台本の読み上げ・おやすみモードの、文の切れ目のつなぎ（`--tts-join`、既定オフ）。
//!
//! オーナーの話（2026-11-16）「台本の読み上げだと…文の切れ目に結構崩れがちになっちゃう」。調べ（`docs/records/history.md` §164）:
//! - `--script-read` は声の様子を替えない（`set_style` を呼ばない）ので、`SentenceSplit` が読点「、」（8 字以上）でも
//!   切っていた。r101 は「読点で終わる切れ端は切れやすい」と、おやすみモードだけ読点で切らないようにしていた（§108）
//! - 切れ端ごとに別の頼みで作るので、閉じかっこ「」』」が次の切れ端の頭に回る・見出しの行が次の文に句点なしでつながる
//! - 切れ端の頭と終わりの無音の長さは作り手しだいで、切れ目の間がそろわない・頭や終わりが大きいまま切れる
//!
//! この型は、切り方（`split_pieces`・`split_script` の手直し）と、届いた切れ端の頭と終わりの整え（`shape`）と、
//! 測り（`edges`・`boundary`）だけを持つ。声・出口は run の中。オフなら何もしない（呼ばれない）。

/// 切れ端の最小の字数（これより短いものは次とつなげる）。短い文の長さの上限（12 モーラ）にかかりにくい長さ
pub const MIN_CHARS: usize = 14;
/// 読点で切らない上限（これより長い 1 文だけ、半分を過ぎた読点で切る）
pub const LONG_CHARS: usize = 100;
/// 無音とみる大きさ（10 ms ごとの RMS、dBFS）
pub const SILENT_DB: f64 = -45.0;
/// 頭に残す無音（ms）
pub const HEAD_KEEP_MS: u32 = 30;
/// 終わりに残す無音（ms）。次の切れ端の頭と合わせて、文の間になる
pub const TAIL_KEEP_MS: u32 = 220;
/// 頭と終わりのなめらかな立ち上がり・立ち下がり（ms）
pub const FADE_MS: u32 = 6;

fn ender(c: char) -> bool {
    matches!(c, '。' | '！' | '？' | '!' | '?')
}

/// 文の終わりの後ろに付けたままにする字（閉じかっこ・…・―）
fn closer(c: char) -> bool {
    matches!(
        c,
        '」' | '』' | '）' | ')' | '】' | '〉' | '》' | '”' | '’' | '…' | '―' | '〜' | '～'
    )
}

/// 声に渡す切れ端に分ける（`--tts-join` のとき）。文の終わり「。！？」と、その後ろの閉じかっこ・「…」を 1 つにし、
/// 読点では切らない（`LONG_CHARS` を超える 1 文だけ、半分を過ぎた読点で切る）。`min_chars` より短い切れ端は次とつなげ、
/// 最後の短いものは前とつなげる。頭の空白は落とす。空の切れ端は出さない
pub fn split_pieces(text: &str, min_chars: usize) -> Vec<String> {
    let cs: Vec<char> = text.chars().collect();
    let mut sentences: Vec<String> = Vec::new();
    let mut cur = String::new();
    let mut i = 0;
    while i < cs.len() {
        let c = cs[i];
        cur.push(c);
        i += 1;
        if ender(c) {
            while i < cs.len() && (closer(cs[i]) || ender(cs[i])) {
                cur.push(cs[i]);
                i += 1;
            }
            sentences.push(std::mem::take(&mut cur));
        }
    }
    if !cur.trim().is_empty() {
        sentences.push(cur);
    }
    let mut pieces: Vec<String> = Vec::new();
    for s in sentences {
        let s = s.trim_start().to_string();
        if s.trim().is_empty() {
            continue;
        }
        if s.chars().count() <= LONG_CHARS {
            pieces.push(s);
            continue;
        }
        let half = s.chars().count() / 2;
        // 1 文を 2 つまでにする（半分を過ぎた最初の読点で 1 度だけ切る）
        let mut p = String::new();
        let (mut n, mut cut) = (0, false);
        for c in s.chars() {
            p.push(c);
            n += 1;
            if !cut && c == '、' && n >= half {
                pieces.push(std::mem::take(&mut p));
                cut = true;
            }
        }
        if !p.trim().is_empty() {
            pieces.push(p);
        }
    }
    let mut out: Vec<String> = Vec::new();
    let mut carry = String::new();
    for p in pieces {
        carry.push_str(&p);
        if carry.chars().count() >= min_chars {
            out.push(std::mem::take(&mut carry));
        }
    }
    if !carry.trim().is_empty() {
        match out.last_mut() {
            Some(last) => last.push_str(&carry),
            None => out.push(carry),
        }
    }
    out
}

fn ms_len(rate: u32, ms: u32) -> usize {
    (rate as usize * ms as usize / 1000).max(1)
}

fn frame_db(s: &[i16]) -> f64 {
    if s.is_empty() {
        return -120.0;
    }
    let e = s.iter().map(|&x| (x as f64) * (x as f64)).sum::<f64>() / s.len() as f64;
    20.0 * (e.sqrt() / 32768.0 + 1e-9).log10()
}

/// 頭・終わりの無音の長さ（標本。10 ms ごとの RMS が `SILENT_DB` 以下の続き）。全部が無音なら (len, len)
pub fn silent_ends(s: &[i16], rate: u32) -> (usize, usize) {
    let f = ms_len(rate, 10);
    let frames: Vec<bool> = s.chunks(f).map(|c| frame_db(c) <= SILENT_DB).collect();
    let Some(first) = frames.iter().position(|&q| !q) else {
        return (s.len(), s.len());
    };
    let last = frames.iter().rposition(|&q| !q).unwrap_or(first);
    let head = first * f;
    let tail = s.len().saturating_sub((last + 1) * f);
    (head, tail)
}

/// r163: 届いた切れ端の頭と終わりを整える（`--tts-join`）。頭の無音は `HEAD_KEEP_MS`、終わりの無音は `TAIL_KEEP_MS` まで
/// 詰め（短ければそのまま。足さない）、声の頭と終わりに `FADE_MS` の立ち上がり・立ち下がりを付ける（つなぎ目の「プツッ」を消す）。
/// 全部が無音なら触らない
pub fn shape(s: &mut Vec<i16>, rate: u32) {
    if rate == 0 || s.is_empty() {
        return;
    }
    let (head, tail) = silent_ends(s, rate);
    if head >= s.len() {
        return;
    }
    let keep_t = ms_len(rate, TAIL_KEEP_MS);
    if tail > keep_t {
        let n = s.len() - (tail - keep_t);
        s.truncate(n);
    }
    let keep_h = ms_len(rate, HEAD_KEEP_MS);
    if head > keep_h {
        s.drain(..head - keep_h);
    }
    let k = ms_len(rate, FADE_MS).min(s.len() / 2).max(1);
    let n = s.len();
    for i in 0..k {
        let g = i as f64 / k as f64;
        s[i] = (s[i] as f64 * g).round() as i16;
        let j = n - 1 - i;
        s[j] = (s[j] as f64 * g).round() as i16;
    }
}

/// 1 つの切れ端の頭と終わりの様子（測り用）
#[derive(Debug, Clone, PartialEq)]
pub struct Edge {
    /// 頭・終わりの無音（ms）
    pub lead_ms: f64,
    pub trail_ms: f64,
    /// 最初・最後の 10 ms の大きさ（dBFS）
    pub head_db: f64,
    pub tail_db: f64,
    /// 最初・最後の標本
    pub first: i16,
    pub last: i16,
    /// 声のある所の、頭・終わりの 300 ms の大きさ（dBFS）
    pub open_db: f64,
    pub close_db: f64,
}

impl Edge {
    /// 終わりが大きいまま止まった（r23b の「切れ」と同じ -30 dBFS）
    pub fn cut_tail(&self) -> bool {
        self.tail_db > -30.0
    }
    /// 頭が大きいまま始まった
    pub fn cut_head(&self) -> bool {
        self.head_db > -30.0
    }
}

pub fn edges(s: &[i16], rate: u32) -> Edge {
    let ten = ms_len(rate, 10).min(s.len().max(1));
    let (h, t) = silent_ends(s, rate);
    let voiced = if h >= s.len() {
        &s[..0]
    } else {
        &s[h..s.len() - t]
    };
    let w = ms_len(rate, 300).min(voiced.len());
    let ms = |n: usize| n as f64 * 1000.0 / rate.max(1) as f64;
    Edge {
        lead_ms: ms(h),
        trail_ms: ms(t),
        head_db: frame_db(&s[..ten.min(s.len())]),
        tail_db: frame_db(&s[s.len().saturating_sub(ten)..]),
        first: s.first().copied().unwrap_or(0),
        last: s.last().copied().unwrap_or(0),
        open_db: frame_db(&voiced[..w]),
        close_db: frame_db(&voiced[voiced.len() - w..]),
    }
}

/// 2 つの切れ端のつなぎ目（測り用）
#[derive(Debug, Clone, PartialEq)]
pub struct Boundary {
    /// 声と声の間の無音（前の終わりの無音 ＋ 足した無音 ＋ 次の頭の無音、ms）
    pub gap_ms: f64,
    /// つなぎ目の標本の跳び（|前の最後 − 次の最初|）
    pub jump: i32,
    /// 前の終わり 300 ms と次の頭 300 ms の大きさの差（dB、次 − 前）
    pub rms_jump_db: f64,
    pub cut_tail: bool,
    pub cut_head: bool,
}

/// つなぎ目の「プツッ」とみる跳び（標本）
pub const CLICK_JUMP: i32 = 2_000;

impl Boundary {
    pub fn click(&self) -> bool {
        self.jump >= CLICK_JUMP
    }
}

pub fn boundary(prev: &Edge, next: &Edge, inserted_ms: f64) -> Boundary {
    Boundary {
        gap_ms: prev.trail_ms + inserted_ms + next.lead_ms,
        jump: (prev.last as i32 - next.first as i32).abs(),
        rms_jump_db: next.open_db - prev.close_db,
        cut_tail: prev.cut_tail(),
        cut_head: next.cut_head(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(ms: u32, amp: f64, rate: u32) -> Vec<i16> {
        let n = (rate * ms / 1000) as usize;
        (0..n)
            .map(|i| {
                ((i as f64 * 2.0 * std::f64::consts::PI * 220.0 / rate as f64).sin() * amp) as i16
            })
            .collect()
    }

    #[test]
    fn closing_quotes_stay_with_their_sentence() {
        let p = split_pieces(
            "「今日は、風がやさしいな。」ミトは返事のかわりに、のどを鳴らしました。",
            1,
        );
        assert_eq!(
            p,
            vec![
                "「今日は、風がやさしいな。」",
                "ミトは返事のかわりに、のどを鳴らしました。"
            ]
        );
        let p = split_pieces("目がさめただけなのですが……。手紙は、うすい水色でした。", 1);
        assert_eq!(p[0], "目がさめただけなのですが……。");
        let p = split_pieces(
            "「おじいさん！　おじいさん！　港に船が入ってきたんです。」",
            1,
        );
        assert_eq!(p[0], "「おじいさん！");
        assert_eq!(p[1], "おじいさん！", "頭の全角の空白は落とす");
    }

    #[test]
    fn no_split_at_commas_and_short_ones_are_merged() {
        let p = split_pieces(
            "ミトは、しっぽの先だけが白く、夜になると、小さな星のように光るのでした。",
            MIN_CHARS,
        );
        assert_eq!(p.len(), 1, "読点では切らない");
        let p = split_pieces(
            "「どうだい。」「……思っていたより、ずっと、きれいです。」",
            MIN_CHARS,
        );
        assert_eq!(
            p,
            vec!["「どうだい。」「……思っていたより、ずっと、きれいです。」"]
        );
        // 最後の短いものは前へ
        let p = split_pieces(
            "その夜も、灯台の光はまわっていました。おしまい。",
            MIN_CHARS,
        );
        assert_eq!(p, vec!["その夜も、灯台の光はまわっていました。おしまい。"]);
        assert!(split_pieces("", MIN_CHARS).is_empty());
        assert!(split_pieces("　\n", MIN_CHARS).is_empty());
        assert_eq!(split_pieces("一", MIN_CHARS), vec!["一"]);
    }

    #[test]
    fn very_long_sentence_is_cut_once_after_its_middle() {
        let long = format!(
            "{}、{}、{}。",
            "あ".repeat(40),
            "い".repeat(40),
            "う".repeat(40)
        );
        let p = split_pieces(&long, MIN_CHARS);
        assert_eq!(p.len(), 2);
        assert!(p[0].ends_with('、') && p[0].chars().count() > LONG_CHARS / 2);
        assert_eq!(p.concat(), long, "字は落とさない");
    }

    #[test]
    fn shape_trims_long_silences_and_fades_edges() {
        let r = 48_000;
        let mut s = vec![0i16; r as usize / 2]; // 500 ms の無音
        s.extend(tone(400, 12_000.0, r));
        s.extend(vec![0i16; r as usize]); // 1 秒の無音
        shape(&mut s, r);
        let e = edges(&s, r);
        assert!((e.lead_ms - HEAD_KEEP_MS as f64).abs() <= 10.0, "{e:?}");
        assert!((e.trail_ms - TAIL_KEEP_MS as f64).abs() <= 10.0, "{e:?}");
        assert_eq!((s[0], *s.last().unwrap()), (0, 0));
        // 大きいまま止まる切れ端も、終わりは 0 へ下がる（跳びが無い）
        let mut c = tone(300, 12_000.0, r);
        c.truncate(c.len() - 37);
        shape(&mut c, r);
        assert_eq!(*c.last().unwrap(), 0);
        assert!(c[c.len() - 2].abs() < 3_000);
        // 無音だけ・空は触らない
        let mut z = vec![0i16; 480];
        shape(&mut z, r);
        assert_eq!(z.len(), 480);
        let mut e0: Vec<i16> = vec![];
        shape(&mut e0, r);
    }

    #[test]
    fn short_silences_are_not_padded() {
        let r = 48_000;
        let mut s = tone(300, 9_000.0, r);
        let n = s.len();
        shape(&mut s, r);
        assert_eq!(s.len(), n, "足さない");
    }

    #[test]
    fn boundary_measures_gap_click_and_level() {
        let r = 48_000;
        let mut a = vec![0i16; 4_800];
        a.extend(tone(500, 16_000.0, r));
        let a_last = a.len() - 3;
        a.truncate(a_last); // 大きいまま切れる
        let mut b = vec![0i16; 9_600];
        b.extend(tone(500, 4_000.0, r));
        b.extend(vec![0i16; 4_800]);
        let (ea, eb) = (edges(&a, r), edges(&b, r));
        assert!(ea.cut_tail() && !eb.cut_head());
        assert!((eb.lead_ms - 200.0).abs() <= 10.0 && (eb.trail_ms - 100.0).abs() <= 10.0);
        let bd = boundary(&ea, &eb, 1_200.0);
        assert!((bd.gap_ms - 1_400.0).abs() <= 10.0);
        assert!((bd.rms_jump_db + 12.0).abs() < 1.0, "{bd:?}");
        assert_eq!(bd.click(), bd.jump >= CLICK_JUMP);
        let mut a2 = a.clone();
        shape(&mut a2, r);
        let bd2 = boundary(&edges(&a2, r), &eb, 0.0);
        // 声の途中で切れたこと（cut_tail）は整えても戻らない。跳び（プツッ）は消える
        assert!(bd2.cut_tail && !bd2.click(), "{bd2:?}");
        assert_eq!(*a2.last().unwrap(), 0);
    }
}
