//! 作業の報告: task-runner が `report_dir` に置いた `report-{id}.json` を読み、Discord に書く形にする。
//!
//! - 全文（`report_channel_id`。オーナーだけが見る所）: 件名・結末・答えの全文（task-runner が伏せ字をかけたもの）
//! - 短く（`report_brief_channel_id`。ほかの人も見る所）: 件名と結末だけ。答えの中身は出さない
//!   （メール・予定・覚えたことが答えに混ざっていても、ここには出ない）
use serde_json::Value;
use std::path::{Path, PathBuf};

/// 1 件のファイルの大きさの上限（バイト。task-runner は 6000 字まで）
pub const MAX_REPORT_BYTES: u64 = 64 * 1024;
/// 件名の上限（字。task-runner と同じ）
pub const TITLE_CHARS: usize = 40;

#[derive(Debug, Clone, PartialEq)]
pub struct Report {
    pub title: String,
    pub status: String,
    pub body: String,
    /// オーナーだけの所（全文）にだけ書き、件名だけの所には書かない（例: お薬の知らせ）
    pub private: bool,
}

pub fn parse(text: &str) -> Option<Report> {
    let v: Value = serde_json::from_str(text).ok()?;
    let s = |k: &str| v.get(k).and_then(Value::as_str).map(|x| x.trim().to_string());
    let title: String = s("title").filter(|t| !t.is_empty())?.chars().take(TITLE_CHARS).collect();
    Some(Report {
        title,
        status: s("status").unwrap_or_default(),
        body: s("body").unwrap_or_default(),
        private: v.get("private").and_then(Value::as_bool).unwrap_or(false),
    })
}

/// 結末を短いことばに（知らない値は「終わった」）
pub fn status_word(status: &str) -> &'static str {
    match status {
        "done" => "できた",
        "failed" => "うまくいかなかった",
        "cancelled" => "止めた",
        "held" => "いったん保留",
        "skipped" => "見送り（回数の上限）",
        "waiting" => "返事待ち",
        _ => "終わった",
    }
}

/// オーナーだけが見る所に書く文
pub fn full(r: &Report) -> String {
    let head = format!("【{}】{}", r.title, status_word(&r.status));
    if r.body.is_empty() {
        head
    } else {
        format!("{head}\n{}", r.body)
    }
}

/// ほかの人も見る所に書く文（件名と結末だけ）
pub fn brief(r: &Report) -> String {
    format!("【{}】{}", r.title, status_word(&r.status))
}

/// 置き場の報告（`report-*.json` のふつうのファイル）を名前の順に
pub fn pending(dir: &Path) -> Vec<PathBuf> {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut v: Vec<PathBuf> = rd
        .flatten()
        .filter(|e| e.file_type().map(|t| t.is_file()).unwrap_or(false))
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("report-") && n.ends_with(".json"))
        })
        .collect();
    v.sort();
    v
}

/// 1 件を読む（大きすぎる・読めないものは None）
pub fn read(p: &Path) -> Option<Report> {
    let m = std::fs::symlink_metadata(p).ok()?;
    if !m.is_file() || m.len() > MAX_REPORT_BYTES {
        return None;
    }
    parse(&std::fs::read_to_string(p).ok()?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn full_has_the_body_and_brief_does_not() {
        let r = parse(r#"{"title":"天気のこと","status":"done","body":"明日は晴れ。予定: 歯医者","created":"x"}"#).unwrap();
        assert_eq!(full(&r), "【天気のこと】できた\n明日は晴れ。予定: 歯医者");
        assert_eq!(brief(&r), "【天気のこと】できた");
        let f = parse(r#"{"title":"t","status":"failed","body":""}"#).unwrap();
        assert_eq!(full(&f), "【t】うまくいかなかった");
        assert_eq!(status_word("what"), "終わった");
        assert!(!r.private);
        let p = parse(r#"{"title":"お薬の時間","status":"waiting","body":"b","private":true}"#).unwrap();
        assert!(p.private);
        assert_eq!(full(&p), "【お薬の時間】返事待ち\nb");
    }

    #[test]
    fn broken_reports_are_none() {
        assert!(parse("x").is_none());
        assert!(parse(r#"{"status":"done"}"#).is_none(), "件名が要る");
        assert!(parse(r#"{"title":"  "}"#).is_none());
        let long = format!(r#"{{"title":"{}"}}"#, "あ".repeat(50));
        assert_eq!(parse(&long).unwrap().title.chars().count(), TITLE_CHARS);
    }

    #[test]
    fn pending_lists_only_report_files() {
        let d = std::env::temp_dir().join(format!("dc-discord-report-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("report-dir.json")).unwrap();
        std::fs::write(d.join("report-b.json"), r#"{"title":"b"}"#).unwrap();
        std::fs::write(d.join("report-a.json"), r#"{"title":"a"}"#).unwrap();
        std::fs::write(d.join("other.json"), "{}").unwrap();
        std::fs::write(d.join("report-c.json.tmp"), "{}").unwrap();
        let v = pending(&d);
        let names: Vec<_> = v.iter().map(|p| p.file_name().unwrap().to_str().unwrap().to_string()).collect();
        assert_eq!(names, vec!["report-a.json", "report-b.json"]);
        assert_eq!(read(&v[0]).unwrap().title, "a");
        std::fs::write(d.join("report-big.json"), " ".repeat(MAX_REPORT_BYTES as usize + 1)).unwrap();
        assert!(read(&d.join("report-big.json")).is_none());
        std::fs::remove_dir_all(&d).unwrap();
    }
}
