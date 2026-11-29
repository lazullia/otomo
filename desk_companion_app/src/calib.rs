//! r11: 声の主に合わせる母音の基準を作る（準備のとき）。合わせ用の文を区切らずに丸ごと作らせ、
//! 倍率（r6 と同じ推し量り）と、正解の母音の並びに沿った母音ごとの基準（`calibrate_refs`）を作る。声はメモリの中だけで、すぐ 0 にして捨てる。

use desk_companion_proto::state::Vowel;
use desk_companion_proto::vowel::{
    analyze_frames, calibrate_refs_from, estimate_scale_from, VowelConfig, VowelRefs,
};

use crate::veval::kana_vowels;
use crate::voice::{collect_whole, VoiceSource};

/// 合わせ用の文（r10・r11 の既定は 1 つめだけ。`R11_CAL`）。確かめ用の語・文（r6 の 15 個）とは別の文にしている。
pub const R11_CAL: usize = 1;
pub const CAL_TEXTS: [&str; 3] = [
    "あ、い、う、え、お。",
    "お、え、う、い、あ。",
    "あえ、いお、うあ。",
];

#[derive(Debug, Clone, Default)]
pub struct Calibration {
    pub scale: Option<f32>,
    pub refs: Option<VowelRefs>,
    /// 合わせに使った声のある窓の数
    pub frames: usize,
    /// 作るのにかかった時間の合計（ms）
    pub ms: u128,
    pub rate: u32,
}

impl Calibration {
    /// r11 の既定の設定（README §15。r6 の比べ（確かめ用 15 個）で選んだ。仮置き）: 母音ごとの基準、前後 2 窓で揃える、距離の上限 0.35。
    /// 基準が作れなかったときは倍率だけ。
    pub fn config_r11(&self) -> VowelConfig {
        VowelConfig {
            smooth: 2,
            max_distance: 0.35,
            ..self.config(true)
        }
    }

    /// 口の取り出しに使う設定（基準があれば基準、無ければ倍率）。
    pub fn config(&self, use_refs: bool) -> VowelConfig {
        VowelConfig {
            scale: self.scale.unwrap_or(1.0),
            refs: if use_refs { self.refs } else { None },
            ..VowelConfig::default()
        }
    }
}

/// F1・F2 の並びと正解から作る（純粋。テスト用にも使う）。
pub fn from_formants(fs: &[(f32, f32)], truth: &[Vowel]) -> (Option<f32>, Option<VowelRefs>) {
    let scale = estimate_scale_from(fs, 10);
    let refs = calibrate_refs_from(fs, truth, scale.unwrap_or(1.0), 3, 0.6);
    (scale, refs)
}

/// 声の作り手に `texts` を丸ごと作らせて合わせる。
pub fn calibrate(v: &mut dyn VoiceSource, texts: &[&str], limit_s: u64) -> Calibration {
    let mut fs: Vec<(f32, f32)> = Vec::new();
    let mut truth: Vec<Vowel> = Vec::new();
    let mut out = Calibration::default();
    for t in texts {
        let (mut s, rate, ms) = collect_whole(v, t, limit_s);
        out.ms += ms;
        if rate != 0 {
            out.rate = rate;
            fs.extend(
                analyze_frames(&s, rate, VowelConfig::default())
                    .iter()
                    .filter_map(|f| f.formants),
            );
            truth.extend(kana_vowels(t));
        }
        s.iter_mut().for_each(|x| *x = 0);
    }
    out.frames = fs.len();
    let (scale, refs) = from_formants(&fs, &truth);
    out.scale = scale;
    out.refs = refs;
    out
}
