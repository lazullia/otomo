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
    "メモした",
    "メモしといた",
    "メモに残した",
];
/// 頼む先の名前（task_ask の `TARGETS` と同じ呼び方）
pub const NAME_CUES: &[&str] = &["claude", "クロード", "gemini", "ジェミニ", "agy"];
/// 声でメモ保存を頼む言い方
const SAVE_CUES: &[&str] = &[
    "メモしといて",
    "メモしておいて",
    "メモにしておいて",
    "メモに残して",
    "メモ残して",
    "メモに保存して",
    "メモ保存して",
    "メモ取って",
    "メモとって",
    "メモして",
    "書き留めて",
    "ノートに保存して",
    "ノートに残して",
];
const SAVE_DONE_AFTER: &[&str] = &["た", "ある", "くれ", "もらっ", "ない", "っけ"];
const SAVE_TRIM_HEAD: &[&str] = &[
    "ねえ",
    "ちょっと",
    "さっきの",
    "いまの",
    "今の",
    "それ",
    "これ",
    "あれ",
    "その",
    "この",
];
const SAVE_TRIM_TAIL: &[&str] = &["のこと", "の話", "ってやつ", "の件", "を", "は", "って"];
const MAX_TITLE_CHARS: usize = 24;

/// 聞いた文が「直前の調べものや会話をメモに保存して」という依頼かを判定する。
pub fn is_save_request(heard: &str) -> bool {
    let h = crate::wake::normalize(heard);
    if h.is_empty() {
        return false;
    }
    SAVE_CUES.iter().any(|cue| {
        let nc = crate::wake::normalize(cue);
        h.find(&nc).is_some_and(|p| {
            let after = &h[p + nc.len()..];
            !SAVE_DONE_AFTER.iter().any(|d| after.starts_with(d))
        })
    })
}

/// 声のメモ保存依頼に具体的な話題名が添えられていれば取り出す（例: 「補助金のことメモしといて」→「補助金」）。
pub fn extract_save_subject(heard: &str) -> Option<String> {
    let t: String = heard
        .chars()
        .filter(|c| !matches!(c, '。' | '！' | '？' | '!' | '?' | ' ' | '　'))
        .collect();
    let (pos, _) = SAVE_CUES
        .iter()
        .filter_map(|c| t.find(c).map(|p| (p, *c)))
        .min_by_key(|(p, c)| (*p, std::cmp::Reverse(c.len())))?;
    let mut s = t[..pos].trim_matches(|c| c == '、' || c == ',').to_string();
    loop {
        let before = s.clone();
        for h in SAVE_TRIM_HEAD {
            if let Some(r) = s.strip_prefix(h) {
                s = r.trim_start_matches('、').to_string();
            }
        }
        for tl in SAVE_TRIM_TAIL {
            if let Some(r) = s.strip_suffix(tl) {
                s = r.to_string();
            }
        }
        if s == before {
            break;
        }
    }
    let cleaned = sanitize_filename_title(&s);
    (cleaned.chars().count() >= 2).then_some(cleaned)
}

/// ファイル名として安全な短い件名へ整形する。
pub fn sanitize_filename_title(raw: &str) -> String {
    let mut out = String::new();
    for ch in raw.trim().chars() {
        if ch.is_control()
            || matches!(
                ch,
                '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' | '\n' | '\r'
            )
        {
            continue;
        }
        out.push(ch);
        if out.chars().count() >= MAX_TITLE_CHARS {
            break;
        }
    }
    out.trim_matches(|c: char| c.is_whitespace() || c == '.' || c == '、' || c == '。')
        .to_string()
}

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

    /// 声の依頼で調べもの結果や会話の要点を `{YYYY-MM-DD} {件名}.md` として保存し、一覧を読み直す。
    /// 戻り値は保存した件名。
    pub fn save_note(
        &mut self,
        date: &str,
        hhmm: &str,
        title_hint: &str,
        who: &str,
        request: &str,
        answer: &str,
    ) -> Result<String, String> {
        if day_number(date).is_none() {
            return Err("日付の形が正しくない".into());
        }
        let body_text = answer.trim();
        let req_text = request.trim();
        if body_text.is_empty() && req_text.is_empty() {
            return Err("保存する中身が空".into());
        }
        let mut title = sanitize_filename_title(title_hint);
        if title.is_empty() {
            title = sanitize_filename_title(req_text);
        }
        if title.is_empty() {
            title = "会話メモ".to_string();
        }
        fs::create_dir_all(&self.dir)
            .map_err(|e| format!("メモの置き場を作れない: {e}"))?;

        let mut path = self.dir.join(format!("{date} {title}.md"));
        let mut suffix = 2u32;
        while path.exists() && suffix < 100 {
            path = self.dir.join(format!("{date} {title} ({suffix}).md"));
            suffix += 1;
        }

        let who_clean = sanitize(who);
        let req_clean = sanitize(req_text);
        let mut md = format!("# {title}\n\n- 日時: {date} {hhmm}\n");
        if !who_clean.is_empty() {
            md.push_str(&format!("- 頼んだ先: {who_clean}\n"));
        }
        if !req_clean.is_empty() {
            md.push_str(&format!("- 頼んだこと: {req_clean}\n"));
        }
        md.push_str("\n## 答え\n\n");
        md.push_str(if body_text.is_empty() {
            req_text
        } else {
            body_text
        });
        md.push('\n');

        let tmp = self
            .dir
            .join(format!(".note-{}.tmp", std::process::id()));
        let mut opts = fs::OpenOptions::new();
        opts.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut f = opts
            .open(&tmp)
            .map_err(|e| format!("メモの一時ファイルを開けない: {e}"))?;
        f.write_all(md.as_bytes())
            .and_then(|_| f.sync_all())
            .map_err(|e| format!("メモを書けない: {e}"))?;
        drop(f);
        fs::rename(&tmp, &path).map_err(|e| format!("メモを配置できない: {e}"))?;
        self.refresh();
        Ok(title)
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

    #[test]
    fn voice_save_request_and_round_trip() {
        for q in [
            "それメモしといて",
            "今の話メモしておいて",
            "新規就農の補助金のことメモに残して",
            "さっきの答え書き留めて",
        ] {
            assert!(is_save_request(q), "should match save request: {q}");
        }
        for q in [
            "前にメモしたやつ何だっけ",
            "メモ帳どこだっけ",
            "補助金調べて",
            "おはよう",
        ] {
            assert!(!is_save_request(q), "should NOT match save request: {q}");
        }
        assert_eq!(
            extract_save_subject("さっきの新規就農の補助金のことメモに残して").as_deref(),
            Some("新規就農の補助金")
        );
        assert_eq!(extract_save_subject("それメモしといて"), None);

        let d = tmp("save");
        let mut n = Notes::open(&d);
        let t1 = n
            .save_note(
                "2026-12-02",
                "21:10",
                "新規就農/補助金?",
                "調べもの",
                "新規就農の補助金はいくら？",
                "就農準備資金は年間150万円。\n出典: maff.go.jp",
            )
            .unwrap();
        assert_eq!(t1, "新規就農補助金");
        assert_eq!(n.len(), 1);
        // 同じ件名でも (2).md で上書きせず保存できる
        let t2 = n
            .save_note(
                "2026-12-02",
                "21:15",
                "新規就農補助金",
                "会話メモ",
                "販路の計画",
                "直売所とネット販売を並行する",
            )
            .unwrap();
        assert_eq!(t2, "新規就農補助金");
        assert_eq!(n.len(), 2);

        let block = n
            .block_for("さっきメモした新規就農補助金って何だっけ", day("2026-12-02"))
            .unwrap();
        assert!(block.contains("新規就農補助金"), "{block}");
        let _ = fs::remove_dir_all(&d);
    }
}
