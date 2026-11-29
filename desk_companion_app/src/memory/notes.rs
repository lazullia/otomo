//! 調べものメモ（`--memory-notes DIR`、既定オフ）。task-runner が `notes_dir` に置く `{日付} {件名}.md` を、話に出たら返事に入れる。
//!
//! 聞いた文に手がかり（`ASK_CUES`「調べてもらった」「頼んだ」など、`NAME_CUES`「Claude」「ジェミニ」など）があるときだけ見る。
//! 手がかりなしでも件名の語で当てると、普段の話のたびに前の調べものが入ってしまうため。
//! - 件名と頼んだことを `recall` と同じ語の組で照らし、`recall::MIN_SCORE` 以上の一番のメモを入れる
//! - 当たりが無くても頼みの手がかり（`ASK_CUES`）があれば、`LATEST_DAYS` 日以内の一番新しいメモを入れる
//!   （「この前調べてもらったやつ何だっけ」）。名前だけ（「Claude便利だよね」）では入れない
//!
//! 頼みの文（「Claudeに〇〇調べて」）と様子の問い（「頼んだやつ終わった？」）は、返事の前に `task_ask` が引き取るので、ここには来ない。
//! メモはオーナーが Obsidian で書き換え・消してよい。置き場の一覧（名前・大きさ・時刻）が変わったら、次の見回りで読み直す。

use super::*;

/// 入れる中身の上限（字）。答えの全文は長いので、ふだんの記憶（`MEMORY_CHARS`）より広く取る
pub const NOTES_CHARS: usize = 300;
/// 頼みの手がかりだけで一番新しいメモを入れるのは、この日数以内のものだけ
pub const LATEST_DAYS: i64 = 14;
/// 読むメモの数（新しいほうから）
pub const MAX_NOTES: usize = 200;
/// 前に頼んだことを指す言い方
pub const ASK_CUES: &[&str] = &[
    "調べてもらった",
    "調べてくれた",
    "調べてもらってた",
    "調べたやつ",
    "調べた件",
    "頼んだ",
    "頼んでた",
    "お願いした",
    "教えてもらった",
];
/// 頼む先の名前（task_ask の `TARGETS` と同じ呼び方）
pub const NAME_CUES: &[&str] = &["claude", "クロード", "gemini", "ジェミニ", "agy"];

/// メモ 1 件
#[derive(Debug, Clone, PartialEq)]
pub struct Note {
    pub date: String,
    pub title: String,
    /// 頼んだ先（「Claude」「Gemini」。分からなければ空）
    pub who: String,
    pub request: String,
    pub answer: String,
    cand: recall::Candidate,
}

/// ファイルの名前と中身から読む（`{YYYY-MM-DD} {件名}.md`・`… (2).md`）。形が違えば None
pub fn parse_note(file: &str, text: &str) -> Option<Note> {
    let stem = file.strip_suffix(".md")?;
    let date = stem.get(..10)?.to_string();
    day_number(&date)?;
    let mut title = stem.get(10..)?.trim().to_string();
    if let Some(i) = title.rfind(" (") {
        if title.ends_with(')') && title[i + 2..title.len() - 1].chars().all(|c| c.is_ascii_digit()) {
            title.truncate(i);
        }
    }
    let (mut who, mut request) = (String::new(), String::new());
    let mut answer = Vec::new();
    let mut in_answer = false;
    for l in text.lines() {
        let t = l.trim();
        if in_answer {
            answer.push(t);
            continue;
        }
        if let Some(h) = t.strip_prefix("# ") {
            if title.is_empty() {
                title = h.trim().to_string();
            }
        } else if t.starts_with("## ") {
            in_answer = true;
        } else if let Some(v) = t.strip_prefix("- 頼んだ先:") {
            who = v.trim().to_string();
        } else if let Some(v) = t.strip_prefix("- 頼んだこと:") {
            request = v.trim().to_string();
        }
    }
    let answer = plain(&answer.join("\n"));
    if title.is_empty() && request.is_empty() {
        return None;
    }
    let who = if who == "?" { String::new() } else { who };
    let cand = recall::Candidate::new(String::new(), format!("{title} {request}"), 0);
    Some(Note {
        date,
        title,
        who,
        request,
        answer,
        cand,
    })
}

/// Markdown の印（見出し・箇条・強調・コード・引用・リンク）を外して 1 続きの文にする。コードの塊は中身ごと外す
/// （声で話す返事の材料なので、コードは使えない）
pub fn plain(md: &str) -> String {
    let mut out: Vec<String> = Vec::new();
    let mut code = false;
    for l in md.lines() {
        let t = l.trim();
        if t.starts_with("```") {
            code = !code;
            continue;
        }
        if code || t.is_empty() || t.starts_with('|') {
            continue;
        }
        let t = t.trim_start_matches(['#', '>', ' ']);
        let t = t
            .strip_prefix("- ")
            .or_else(|| t.strip_prefix("* "))
            .unwrap_or(t);
        let t = strip_numbered(t);
        let s: String = t.replace("**", "").replace('`', "");
        let s = unlink_md(&s);
        if !s.trim().is_empty() {
            out.push(s.trim().to_string());
        }
    }
    sanitize(&out.join(" "))
}

fn strip_numbered(t: &str) -> &str {
    let digits = t.chars().take_while(|c| c.is_ascii_digit()).count();
    if digits > 0 {
        if let Some(r) = t[digits..].strip_prefix(". ") {
            return r;
        }
    }
    t
}

/// `[文](url)` → `文`
fn unlink_md(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(i) = rest.find('[') {
        let after = &rest[i + 1..];
        match after.find("](") {
            Some(j) => match after[j + 2..].find(')') {
                Some(k) => {
                    out.push_str(&rest[..i]);
                    out.push_str(&after[..j]);
                    rest = &after[j + 2 + k + 1..];
                }
                None => break,
            },
            None => break,
        }
    }
    out.push_str(rest);
    out
}

/// 置き場のメモ（新しい順）
#[derive(Debug, Clone)]
pub struct Notes {
    dir: PathBuf,
    stamp: u64,
    list: Vec<Note>,
}

impl Notes {
    /// 置き場がまだ無くてもよい（task-runner が最初のメモを書くときに作る）
    pub fn open(dir: &Path) -> Self {
        let mut n = Self {
            dir: dir.to_path_buf(),
            stamp: 0,
            list: Vec::new(),
        };
        n.refresh();
        n
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn len(&self) -> usize {
        self.list.len()
    }

    pub fn is_empty(&self) -> bool {
        self.list.is_empty()
    }

    fn listing(&self) -> Vec<(String, u64, u64)> {
        let Ok(rd) = fs::read_dir(&self.dir) else {
            return Vec::new();
        };
        let mut v: Vec<(String, u64, u64)> = rd
            .flatten()
            .filter_map(|e| {
                let name = e.file_name().into_string().ok()?;
                if !name.ends_with(".md") {
                    return None;
                }
                let m = e.metadata().ok()?;
                if !m.is_file() {
                    return None;
                }
                let t = m
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                    .map(|d| d.as_nanos() as u64)
                    .unwrap_or(0);
                Some((name, m.len(), t))
            })
            .collect();
        v.sort();
        v
    }

    /// 一覧が変わっていれば読み直す（変わったら true）
    pub fn refresh(&mut self) -> bool {
        use std::hash::{Hash, Hasher};
        let ls = self.listing();
        let mut h = std::collections::hash_map::DefaultHasher::new();
        ls.hash(&mut h);
        let st = h.finish();
        if st == self.stamp && self.stamp != 0 {
            return false;
        }
        self.stamp = st;
        let mut list: Vec<Note> = ls
            .iter()
            .rev()
            .filter_map(|(name, _, _)| {
                let text = fs::read_to_string(self.dir.join(name)).ok()?;
                parse_note(name, &text)
            })
            .take(MAX_NOTES)
            .collect();
        list.sort_by(|a, b| b.date.cmp(&a.date));
        self.list = list;
        true
    }

    /// 入れるメモ（無ければ None）。`today` は今日の通し日
    pub fn pick(&self, heard: &str, today: i64) -> Option<&Note> {
        let h = crate::wake::normalize(heard);
        let has = |ws: &[&str]| ws.iter().any(|w| h.contains(&crate::wake::normalize(w)));
        let ask = has(ASK_CUES);
        if !ask && !has(NAME_CUES) {
            return None;
        }
        let pool: Vec<recall::Candidate> = self.list.iter().map(|n| n.cand.clone()).collect();
        let q = recall::terms(heard);
        let best = recall::score_all(&q, &pool)
            .into_iter()
            .filter(|s| s.score >= recall::MIN_SCORE)
            .max_by_key(|s| s.score)
            .and_then(|s| pool.iter().position(|c| std::ptr::eq(c, s.cand)));
        if let Some(i) = best {
            return self.list.get(i);
        }
        if !ask {
            return None;
        }
        self.list
            .first()
            .filter(|n| day_number(&n.date).is_some_and(|d| today - d <= LATEST_DAYS))
    }

    /// 返事の頼みに入れる塊
    pub fn block_for(&self, heard: &str, today: i64) -> Option<String> {
        let n = self.pick(heard, today)?;
        let ago = match day_number(&n.date).map(|d| today - d) {
            Some(0) => "今日".to_string(),
            Some(d) if d > 0 => ago_label(d),
            _ => n.date.clone(),
        };
        let who = if n.who.is_empty() {
            String::new()
        } else {
            format!("{}に", n.who)
        };
        let label = format!("{ago}、{who}調べてもらった「{}」の答え", sanitize(&n.title));
        let text = if n.answer.is_empty() {
            &n.request
        } else {
            &n.answer
        };
        compose_pieces(&[(label.as_str(), text.as_str())], "", None, NOTES_CHARS)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOTE: &str = "# 加湿器の選び方\n\n- 日時: 2026-11-20 21:05\n- 頼んだ先: Claude\n- 頼んだこと: 加湿器の選び方を調べて\n\n## 答え\n\n## まとめ\n\n- **気化式**は電気代が安い\n- スチーム式は[衛生的](https://example.com)\n\n```\ncode\n```\n\n| 表 | x |\n";

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("dc-notes-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    fn day(d: &str) -> i64 {
        day_number(d).unwrap()
    }

    #[test]
    fn a_note_is_read_from_its_name_and_body() {
        let n = parse_note("2026-11-20 加湿器の選び方 (2).md", NOTE).unwrap();
        assert_eq!((n.date.as_str(), n.title.as_str()), ("2026-11-20", "加湿器の選び方"));
        assert_eq!((n.who.as_str(), n.request.as_str()), ("Claude", "加湿器の選び方を調べて"));
        assert_eq!(n.answer, "まとめ 気化式は電気代が安い スチーム式は衛生的");
        assert!(parse_note("メモ.md", NOTE).is_none(), "日付の無い名前は読まない");
        assert!(parse_note("2026-11-20 x.txt", NOTE).is_none());
    }

    #[test]
    fn notes_come_in_only_with_a_cue() {
        let d = tmp("cue");
        fs::write(d.join("2026-11-20 加湿器の選び方.md"), NOTE).unwrap();
        fs::write(
            d.join("2026-11-22 京都の紅葉.md"),
            "# 京都の紅葉\n\n- 頼んだ先: Gemini\n- 頼んだこと: 京都の紅葉の見ごろ\n\n## 答え\n\n見ごろは11月下旬。\n",
        )
        .unwrap();
        let n = Notes::open(&d);
        assert_eq!(n.len(), 2);
        let t = day("2026-11-24");
        assert!(n.block_for("加湿器ほしいな", t).is_none(), "手がかりが無ければ入れない");
        let b = n.block_for("この前調べてもらった加湿器のやつ何だっけ", t).unwrap();
        assert!(b.contains("4日前、Claudeに調べてもらった「加湿器の選び方」の答え: まとめ 気化式は"), "{b}");
        let b = n.block_for("クロードに聞いた加湿器ってどれがいいんだっけ", t).unwrap();
        assert!(b.contains("加湿器の選び方"), "名前と件名の語で当たる: {b}");
        let b = n.block_for("前に頼んだやつ何だっけ", t).unwrap();
        assert!(b.contains("おととい、Geminiに調べてもらった「京都の紅葉」"), "当たりが無ければ一番新しい: {b}");
        assert!(n.block_for("Claude便利だよね", t).is_none(), "名前だけでは一番新しいものを入れない");
        assert!(
            n.block_for("前に頼んだやつ何だっけ", day("2026-12-20")).is_none(),
            "古いものは当たりが無ければ入れない"
        );
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn notes_are_reread_when_the_folder_changes() {
        let d = tmp("refresh").join("調べもの");
        let mut n = Notes::open(&d);
        assert!(n.is_empty(), "置き場がまだ無くてもよい");
        fs::create_dir_all(&d).unwrap();
        fs::write(d.join("2026-11-20 加湿器の選び方.md"), NOTE).unwrap();
        assert!(n.refresh());
        assert_eq!(n.len(), 1);
        assert!(!n.refresh(), "変わっていなければ読まない");
        fs::remove_file(d.join("2026-11-20 加湿器の選び方.md")).unwrap();
        assert!(n.refresh());
        assert!(n.is_empty());
        let _ = fs::remove_dir_all(d.parent().unwrap());
    }
}
