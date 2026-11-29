//! 母音の取り出しの確かめ: 窓ごとの母音を「続いた母音の並び」にまとめ、正解（かなから作る）と編集距離で比べる。

use desk_companion_proto::state::Vowel;
use desk_companion_proto::vowel::FrameResult;

/// かな 1 文字の母音（ん・っ・記号は None。長音「ー」は前の母音を続ける扱いで None）。
pub fn kana_vowel(c: char) -> Option<Vowel> {
    const A: &str = "あかさたなはまやらわがざだばぱぁゃアカサタナハマヤラワガザダバパァャ";
    const I: &str = "いきしちにひみりぎじぢびぴぃイキシチニヒミリギジヂビピィ";
    const U: &str = "うくすつぬふむゆるぐずづぶぷぅゅゥクスツヌフムユルグズヅブプゥュウ";
    const E: &str = "えけせてねへめれげぜでべぺぇエケセテネヘメレゲゼデベペェ";
    const O: &str = "おこそとのほもよろをごぞどぼぽぉょオコソトノホモヨロヲゴゾドボポォョ";
    if A.contains(c) {
        Some(Vowel::A)
    } else if I.contains(c) {
        Some(Vowel::I)
    } else if U.contains(c) {
        Some(Vowel::U)
    } else if E.contains(c) {
        Some(Vowel::E)
    } else if O.contains(c) {
        Some(Vowel::O)
    } else {
        None
    }
}

/// かなの文から母音の並び（拗音の小さい字は前の字の母音を置き換える）。
pub fn kana_vowels(s: &str) -> Vec<Vowel> {
    let mut out: Vec<Vowel> = Vec::new();
    for c in s.chars() {
        let small = "ゃゅょャュョぁぃぅぇぉァィゥェォ".contains(c);
        if let Some(v) = kana_vowel(c) {
            if small && !out.is_empty() {
                *out.last_mut().unwrap() = v;
            } else {
                out.push(v);
            }
        }
    }
    out
}

/// 窓ごとの母音を、`min_run` 窓以上続いたものだけ残して、同じ母音の続きを 1 つにまとめる。
pub fn collapse(frames: &[FrameResult], min_run: usize) -> Vec<Vowel> {
    let mut runs: Vec<(Vowel, usize)> = Vec::new();
    for f in frames {
        match (f.vowel, runs.last_mut()) {
            (Some(v), Some((lv, n))) if *lv == v => *n += 1,
            (Some(v), _) => runs.push((v, 1)),
            (None, _) => {}
        }
    }
    let mut out: Vec<Vowel> = Vec::new();
    for (v, n) in runs {
        if n >= min_run && out.last() != Some(&v) {
            out.push(v);
        }
    }
    out
}

/// 正解と同じ母音が続くところは 1 つにまとめて比べる（「あが」の a a は a 1 つ。窓からは区別できないため）。
pub fn dedup(v: &[Vowel]) -> Vec<Vowel> {
    let mut out: Vec<Vowel> = Vec::new();
    for &x in v {
        if out.last() != Some(&x) {
            out.push(x);
        }
    }
    out
}

pub fn edit_distance(a: &[Vowel], b: &[Vowel]) -> usize {
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for (i, x) in a.iter().enumerate() {
        let mut cur = vec![i + 1; b.len() + 1];
        for (j, y) in b.iter().enumerate() {
            cur[j + 1] = (prev[j] + usize::from(x != y))
                .min(prev[j + 1] + 1)
                .min(cur[j] + 1);
        }
        prev = cur;
    }
    prev[b.len()]
}

pub fn show(v: &[Vowel]) -> String {
    v.iter()
        .map(|x| match x {
            Vowel::A => 'あ',
            Vowel::I => 'い',
            Vowel::U => 'う',
            Vowel::E => 'え',
            Vowel::O => 'お',
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kana_to_vowels() {
        assert_eq!(show(&kana_vowels("あじあたいりく")), "あいああいいう");
        assert_eq!(show(&kana_vowels("えいぶんがく")), "えいうあう");
        assert_eq!(show(&kana_vowels("きょう")), "おう");
        assert_eq!(show(&dedup(&kana_vowels("はなび"))), "あい");
    }

    #[test]
    fn distance() {
        let a = kana_vowels("あいう");
        assert_eq!(edit_distance(&a, &a), 0);
        assert_eq!(edit_distance(&a, &kana_vowels("あえう")), 1);
        assert_eq!(edit_distance(&a, &[]), 3);
    }
}
