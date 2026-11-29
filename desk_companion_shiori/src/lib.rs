//! r166: shiori-bert-jp（melon1891、Apache-2.0）を Rust / candle（CPU）で動かす。
//! 公式の `trust_remote_code` は使わず、重みと語彙だけを読む。
//! 文の整形は (b')（強い語尾と談話標識の手前で切る）。MeCab はソースから作ったものをリンクする。

pub mod mem;
pub mod model;
pub mod split;
pub mod tokenize;

pub use mem::{macos_free_mb, macos_free_pct, macos_mem_stats, memory_is_tight, parse_mem_stats, stats_are_tight, MemStats, TopicSpan};
pub use model::{flatten_turns, speakers_from_turns, BoundaryResult, ShioriModel, USER, PARTNER};
pub use split::split_b_prime;
pub use tokenize::Tokenizer;

/// 話題の区切り役（試験では偽物を渡せる）。会話の本文を記録に出さないこと。
/// MeCab のタグ器はスレッド安全ではないので、本物の `ShioriSegmenter` は `Send` にしない。
/// 夜間ジョブはワーカー・スレッドの中で生成して、そこでだけ使う。
pub trait TopicSegmenter {
    fn segment(&mut self, utterances: &[(String, String)]) -> Result<Vec<TopicSpan>, String>;
}

/// shiori-bert で (b') 整形済みの発話列を話題に分ける。
pub struct ShioriSegmenter {
    pub tok: Tokenizer,
    pub model: ShioriModel,
}

impl ShioriSegmenter {
    pub fn load(model_dir: &std::path::Path, unidic_dir: &std::path::Path) -> Result<Self, String> {
        let vocab = model_dir.join("vocab.txt");
        let tok = Tokenizer::from_paths(&vocab, unidic_dir)?;
        let model = ShioriModel::load(model_dir)?;
        Ok(Self { tok, model })
    }
}

impl TopicSegmenter for ShioriSegmenter {
    fn segment(&mut self, utterances: &[(String, String)]) -> Result<Vec<TopicSpan>, String> {
        if utterances.is_empty() {
            return Ok(Vec::new());
        }
        let bounds = self
            .model
            .segment(&self.tok, utterances)
            .map_err(|e| e.to_string())?;
        Ok(spans_from_boundaries(utterances.len(), &bounds))
    }
}

/// C2+（話題）で新しい塊を始める。境界が一つも無ければ一日分を 1 塊にする。
pub fn spans_from_boundaries(n: usize, bounds: &[BoundaryResult]) -> Vec<TopicSpan> {
    if n == 0 {
        return Vec::new();
    }
    let mut starts = vec![0usize];
    let mut piece_at = vec![0usize; n];
    for b in bounds {
        if b.index == 0 || b.index >= n {
            continue;
        }
        if b.topic_boundary {
            starts.push(b.index);
        } else if b.piece_boundary {
            piece_at[b.index] += 1;
        }
    }
    starts.sort_unstable();
    starts.dedup();
    let mut out = Vec::new();
    for (i, &start) in starts.iter().enumerate() {
        let end = starts.get(i + 1).copied().unwrap_or(n);
        let piece_breaks: usize = piece_at[start..end].iter().sum();
        out.push(TopicSpan {
            start,
            end,
            n_sentences: end.saturating_sub(start),
            piece_breaks,
        });
    }
    out
}

/// 1 ターン（聞いた文・返事）を (b') で発話にほぐす（話者は 利用者 / 相棒）。
pub fn utterances_from_turns(turns: &[(String, String)]) -> Vec<(String, String)> {
    speakers_from_turns(turns)
        .into_iter()
        .flat_map(|(spk, text)| {
            split_b_prime(&text)
                .into_iter()
                .map(move |p| (spk.clone(), p))
        })
        .collect()
}
