//! shiori-bert-jp の重みだけを読む（trust_remote_code は使わない）。CPU のみ。

use crate::tokenize::Tokenizer;
use candle_core::{DType, Device, IndexOp, Tensor};
use candle_nn::{Linear, Module, VarBuilder};
use candle_transformers::models::bert::{BertModel, Config, HiddenAct};
use std::path::Path;
use std::time::Instant;
use unicode_normalization::UnicodeNormalization;

/// モデルカードどおり全角コロン。
pub const TAG_SEP: &str = "：";
pub const USER: &str = "利用者";
pub const PARTNER: &str = "相棒";
const K_BEFORE: usize = 2;
const K_AFTER: usize = 2;

pub struct ShioriModel {
    bert: BertModel,
    head: Linear,
    device: Device,
}

#[derive(Debug, Clone)]
pub struct BoundaryResult {
    pub index: usize,
    pub logits: [f32; 3],
    pub probs: [f32; 3],
    pub piece_boundary: bool,
    pub topic_boundary: bool,
    pub latency_s: f64,
}

impl ShioriModel {
    pub fn load(model_dir: &Path) -> Result<Self, String> {
        let device = Device::Cpu;
        let wt = model_dir.join("model.safetensors");
        if !wt.is_file() {
            return Err(format!("重みが無い（{}）", wt.display()));
        }
        // candle 0.9 の mmap 読み。重みファイルを書き換える処理はしない。
        let vb = unsafe {
            VarBuilder::from_mmaped_safetensors(&[wt.as_path()], DType::F32, &device)
                .map_err(|e| format!("重みを読めない: {e}"))?
        };
        let config = Config {
            vocab_size: 32768,
            hidden_size: 768,
            num_hidden_layers: 12,
            num_attention_heads: 12,
            intermediate_size: 3072,
            hidden_act: HiddenAct::Gelu,
            hidden_dropout_prob: 0.1,
            max_position_embeddings: 512,
            type_vocab_size: 2,
            initializer_range: 0.02,
            layer_norm_eps: 1e-12,
            pad_token_id: 0,
            position_embedding_type: Default::default(),
            use_cache: true,
            classifier_dropout: Some(0.1),
            model_type: Some("bert".to_string()),
        };
        let bert = BertModel::load(vb.pp("bert"), &config)
            .map_err(|e| format!("BERT を載せられない: {e}"))?;
        let head = candle_nn::linear(768, 3, vb.pp("classifier"))
            .map_err(|e| format!("分類の頭を載せられない: {e}"))?;
        Ok(Self { bert, head, device })
    }

    pub fn infer_ids(
        &self,
        ids: &[u32],
        token_type_ids: &[u32],
        attention_mask: &[u32],
    ) -> Result<([f32; 3], [f32; 3], f64), String> {
        let t0 = Instant::now();
        let input_ids = Tensor::new(ids, &self.device)
            .and_then(|t| t.unsqueeze(0))
            .map_err(|e| format!("入力を作れない: {e}"))?;
        let tt = Tensor::new(token_type_ids, &self.device)
            .and_then(|t| t.unsqueeze(0))
            .map_err(|e| format!("入力を作れない: {e}"))?;
        let am = Tensor::new(attention_mask, &self.device)
            .and_then(|t| t.unsqueeze(0))
            .map_err(|e| format!("入力を作れない: {e}"))?;
        let hidden = self
            .bert
            .forward(&input_ids, &tt, Some(&am))
            .map_err(|e| format!("推論できない: {e}"))?;
        let cls = hidden.i((0, 0)).map_err(|e| format!("推論できない: {e}"))?;
        let logits_t = self
            .head
            .forward(&cls.unsqueeze(0).map_err(|e| format!("推論できない: {e}"))?)
            .map_err(|e| format!("推論できない: {e}"))?;
        let logits_vec = logits_t
            .squeeze(0)
            .and_then(|t| t.to_vec1::<f32>())
            .map_err(|e| format!("推論できない: {e}"))?;
        if logits_vec.len() < 3 {
            return Err("分類の出力が足りない".into());
        }
        let logits = [logits_vec[0], logits_vec[1], logits_vec[2]];
        Ok((logits, softmax3(logits), t0.elapsed().as_secs_f64()))
    }

    pub fn segment(
        &self,
        tok: &Tokenizer,
        utterances: &[(String, String)],
    ) -> Result<Vec<BoundaryResult>, String> {
        let s: Vec<String> = utterances
            .iter()
            .map(|(spk, txt)| {
                let nfc: String = txt.nfc().collect();
                format!("{spk}{TAG_SEP}{nfc}")
            })
            .collect();
        let mut out = Vec::new();
        for i in 1..s.len() {
            let start = i.saturating_sub(K_BEFORE);
            let end = (i + K_AFTER).min(s.len());
            let left = s[start..i].concat();
            let right = s[i..end].concat();
            let (ids, tt, am) = tok.encode_pair(&left, &right)?;
            let (logits, probs, latency_s) = self.infer_ids(&ids, &tt, &am)?;
            out.push(BoundaryResult {
                index: i,
                logits,
                probs,
                piece_boundary: probs[1] + probs[2] >= 0.5,
                topic_boundary: probs[2] >= 0.5,
                latency_s,
            });
        }
        Ok(out)
    }
}

fn softmax3(logits: [f32; 3]) -> [f32; 3] {
    let m = logits.iter().cloned().fold(f32::NEG_INFINITY, f32::max);
    let ex = [
        (logits[0] - m).exp(),
        (logits[1] - m).exp(),
        (logits[2] - m).exp(),
    ];
    let s = ex[0] + ex[1] + ex[2];
    [ex[0] / s, ex[1] / s, ex[2] / s]
}

/// 公開 API 互換（句点分割）。本体の夜間処理は (b') を使う。
pub fn flatten_turns(turns: &[(String, String)]) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for (spk, text) in turns {
        for p in crate::split::split_punctuated(text) {
            out.push((spk.clone(), p));
        }
    }
    out
}

/// 記憶の 1 行（聞いた文・返事）を話者付きにする。空の側は落とす。
pub fn speakers_from_turns(turns: &[(String, String)]) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for (heard, reply) in turns {
        if !heard.trim().is_empty() {
            out.push((USER.to_string(), heard.clone()));
        }
        if !reply.trim().is_empty() {
            out.push((PARTNER.to_string(), reply.clone()));
        }
    }
    out
}
