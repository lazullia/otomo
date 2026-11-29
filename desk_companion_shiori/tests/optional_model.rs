//! 重みと辞書と MeCab があるときだけ、合成文で 1 回推論する。
//! 会話の本文は記録に出さない。空きメモリが足りなければ読み込まない。

use desk_companion_shiori::{memory_is_tight, macos_free_mb, macos_free_pct, ShioriSegmenter, TopicSegmenter};
use std::path::PathBuf;
use std::time::Instant;

fn env_path(k: &str) -> Option<PathBuf> {
    std::env::var_os(k).map(PathBuf::from).filter(|p| p.exists())
}

#[test]
fn optional_synthetic_inference_when_weights_present() {
    let model = match env_path("SHIORI_MODEL_DIR") {
        Some(p) if p.join("model.safetensors").is_file() && p.join("vocab.txt").is_file() => p,
        _ => {
            eprintln!("SHIORI_MODEL_DIR が無いのでモデル試験は飛ばす");
            return;
        }
    };
    let dic = match env_path("SHIORI_UNIDIC_DIR") {
        Some(p) if p.join("sys.dic").is_file() => p,
        _ => {
            eprintln!("SHIORI_UNIDIC_DIR が無いのでモデル試験は飛ばす");
            return;
        }
    };
    if memory_is_tight(20, 1500) {
        eprintln!(
            "空きメモリが足りないのでモデル試験は飛ばす（free={:?}% / {:?} MB）",
            macos_free_pct(),
            macos_free_mb()
        );
        return;
    }
    let t0 = Instant::now();
    let mut seg = match ShioriSegmenter::load(&model, &dic) {
        Ok(s) => s,
        Err(e) => {
            // MeCab 未リンクなど。失敗として落とすのではなく、環境不足なら飛ばす。
            if e.contains("MeCab") {
                eprintln!("MeCab が無いのでモデル試験は飛ばす（{e}）");
                return;
            }
            panic!("モデルを載せられない: {e}");
        }
    };
    let load_ms = t0.elapsed().as_millis();
    // 合成文のみ。中身は件数と遅延だけ報告する。
    let utt = vec![
        ("利用者".into(), "今日の天気はどうなるかな".into()),
        ("相棒".into(), "午後から雨が降りそうです".into()),
        ("利用者".into(), "そういえば来週の予定はどうする".into()),
    ];
    let t1 = Instant::now();
    let spans = seg.segment(&utt).expect("推論");
    let infer_ms = t1.elapsed().as_millis();
    assert!(!spans.is_empty());
    eprintln!(
        "shiori optional: load {load_ms} ms, infer {infer_ms} ms, utterances {}, topics {}, free {:?}% / {:?} MB",
        utt.len(),
        spans.len(),
        macos_free_pct(),
        macos_free_mb()
    );
    drop(seg);
}
