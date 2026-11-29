//! 版の層を使った整理の一括置き換え（手順 1・3・4〜7）。
//!
//! - 手順 1: `start_run`（対象候補の開始時の印を控え、`started` を追記）
//! - 手順 3: `validate_plan`（純粋関数。空・字数・日本語・日付・archive と組の規則を確かめる）
//! - 手順 4〜7: `commit_run`（印の照合 → objects 保存 → `staged` 追記 → `expect` 付き書き込み → `applied` / 戻し `rolled_back`）
//!
//! `staged` 追記のあとに停止フラグは見ない（止めてよいのは `started` の間だけ）。

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use super::date;
use super::dream;
use super::text::{has_date_label, japanese_sentences};
use super::versions::{self, ArchiveItem, Change, Expect, RunLine, Versions};
use super::SUMMARY_CHARS;

/// 日記・週のノート本文（`body_of` 後）の字数上限
const VAULT_DOC_MAX_CHARS: usize = 2000;
/// 頭の中ファイル全体（前置き含む）の字数上限
const HEAD_FILE_MAX_CHARS: usize = dream::HEAD_CHARS + 200;
/// 覚え書きファイル全体（あなたのこと・続きの話）の上限（安全弁）
const NOTES_FILE_MAX_CHARS: usize = 32_000;

static RUN_ID_COUNTER: AtomicU64 = AtomicU64::new(0);

/// 保管庫の対象名（`vault:<rel>`）
pub(super) fn vault_target(rel: &str) -> String {
    format!("vault:{rel}")
}

/// 要約の対象名（`summary:<id>`。日・週・月の id に対応）
pub(super) fn summary_target(id: &str) -> String {
    format!("summary:{id}")
}

/// archive の対象名（`archive:<run>`）
pub(super) fn archive_target(run: &str) -> String {
    format!("archive:{run}")
}

/// 回の id（`YYYYMMDD-HHMM-xxxx`）を作る。`runs.jsonl` の既存の回や `archive/<run>.jsonl` と重ならない
pub(super) fn new_run_id(now_unix: i64, offset_s: i64, versions: &Versions) -> String {
    let local = now_unix + offset_s;
    let days = local.div_euclid(86_400);
    let sec = local.rem_euclid(86_400);
    let (y, m, d) = date::civil(days);
    let hh = sec / 3600;
    let mm = (sec % 3600) / 60;
    let prefix = format!("{y:04}{m:02}{d:02}-{hh:02}{mm:02}");

    let existing: BTreeSet<String> = versions::read_runs(&versions.runs_path())
        .unwrap_or_default()
        .into_iter()
        .filter_map(|line| line.run_id().map(String::from))
        .collect();
    let pid = std::process::id();
    loop {
        let seq = RUN_ID_COUNTER.fetch_add(1, Ordering::Relaxed);
        let seed = format!("{now_unix}:{pid}:{seq}");
        let hash = versions::sha256_hex(seed.as_bytes());
        let id = format!("{prefix}-{}", &hash[..4]);
        let arch_exists = versions.archive_dir().join(format!("{id}.jsonl")).exists();
        if !existing.contains(&id) && !arch_exists {
            return id;
        }
    }
}

/// 手順 1 で控えた開始時の状態
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Started {
    pub run: String,
    pub kind: String,
    /// 対象名 → 開始時の中身の sha256（ファイルが無いときは `None`）
    pub stamps: BTreeMap<String, Option<String>>,
}

/// 手順 1: 候補対象の今の中身の sha256 を控え、`runs.jsonl` に `started` を追記する。
/// 読めない対象がある、または `started` を追記できないときは何も足さずに `Err` を返す
pub(super) fn start_run(
    versions: &Versions,
    vault_root: Option<&Path>,
    kind: &str,
    of: Option<&str>,
    candidates: &[String],
    now_unix: i64,
    offset_s: i64,
) -> Result<Started, String> {
    if !matches!(
        kind,
        "dream" | "tidy" | "rollup-week" | "rollup-month" | "cleanup" | "revert" | "unpin"
    ) {
        return Err(format!("未知の整理の種類: {kind}"));
    }
    let mut stamps = BTreeMap::new();
    for target in candidates {
        let sha = read_target_sha(versions, vault_root, target)?;
        stamps.insert(target.clone(), sha);
    }
    let run = new_run_id(now_unix, offset_s, versions);
    stamps.entry(archive_target(&run)).or_insert(None);
    let line = RunLine::Started {
        run: run.clone(),
        kind: kind.to_string(),
        at: versions::format_at(now_unix, offset_s),
        of: of.map(String::from),
    };
    versions::append_durable(&versions.runs_path(), &line.to_json_line())?;
    Ok(Started {
        run,
        kind: kind.to_string(),
        stamps,
    })
}

/// `started` の回を中止する（`aborted` 行を追記）
pub(super) fn abort_run(
    versions: &Versions,
    run: &str,
    now_unix: i64,
    offset_s: i64,
) -> Result<(), String> {
    let line = RunLine::Aborted {
        run: run.to_string(),
        at: versions::format_at(now_unix, offset_s),
    };
    versions::append_durable(&versions.runs_path(), &line.to_json_line())
}

fn read_target_sha(
    versions: &Versions,
    vault_root: Option<&Path>,
    target: &str,
) -> Result<Option<String>, String> {
    let path = versions.target_path(target, vault_root)?;
    match fs::read(&path) {
        Ok(bytes) => Ok(Some(versions::sha256_hex(&bytes))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("対象を読めない（{target}: {e}）")),
    }
}

// ---------- 手順 3: 案の確かめ（純粋関数） ----------

/// 書き込み予定の 1 対象（`body: None` は削除）
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Planned {
    pub target: String,
    pub body: Option<String>,
}

/// 切り落とした項目のまとまり（`list` は `"facts"` か `"threads"`）
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Cut {
    pub list: &'static str,
    pub items: Vec<dream::Item>,
}

/// 手順 3 の結果（本文を含まない記録行つき）
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Validated {
    pub planned: Vec<Planned>,
    pub archive: Vec<ArchiveItem>,
    pub notes: Vec<String>,
}

/// 採用した archive 項目から `archive/<run>.jsonl` の本文を作る（空なら `None`）
pub(super) fn archive_jsonl(items: &[ArchiveItem]) -> Option<String> {
    if items.is_empty() {
        return None;
    }
    let mut out = items
        .iter()
        .map(ArchiveItem::to_json_line)
        .collect::<Vec<_>>()
        .join("\n");
    out.push('\n');
    Some(out)
}

/// 手順 3: 案と切り落とし項目を確かめ、通った対象・archive 項目・記録行（種類と件数のみ）を返す
pub(super) fn validate_plan(
    run_id: &str,
    run_date: &str,
    dropped_at: &str,
    planned: Vec<Planned>,
    cuts: &[Cut],
    current: &dyn Fn(&str) -> Option<String>,
) -> Validated {
    let mut facts_cuts: Vec<&dream::Item> = Vec::new();
    let mut threads_cuts: Vec<&dream::Item> = Vec::new();
    let mut unknown_cuts = 0usize;
    for cut in cuts {
        match cut.list {
            "facts" => facts_cuts.extend(cut.items.iter()),
            "threads" => threads_cuts.extend(cut.items.iter()),
            _ => unknown_cuts += cut.items.len(),
        }
    }

    let mut notes = Vec::new();
    if unknown_cuts > 0 {
        notes.push(format!(
            "記憶（版）: 確かめで未知の切り落とし項目 {unknown_cuts} 件を外した"
        ));
    }

    let mut pair_accepted: BTreeSet<String> = BTreeSet::new();
    let mut pair_rejected: BTreeSet<String> = BTreeSet::new();
    let mut accepted_archive: Vec<ArchiveItem> = Vec::new();

    for (list, rel, list_cuts) in [
        ("facts", dream::FACTS_FILE, &facts_cuts),
        ("threads", dream::THREADS_FILE, &threads_cuts),
    ] {
        if list_cuts.is_empty() {
            continue;
        }
        let target_name = vault_target(rel);
        let file_entry = planned.iter().find(|p| p.target == target_name);
        let file_ok =
            file_entry.is_some_and(|p| p.body.is_some() && validate_target(p, run_date, current));
        let cur_body = current(&target_name);
        let arch_ok = validate_archive_items(list_cuts, cur_body.as_deref(), run_id, dropped_at);
        if file_ok && arch_ok {
            pair_accepted.insert(target_name);
            for it in list_cuts {
                accepted_archive.push(ArchiveItem {
                    text: it.text.clone(),
                    date: it.date.clone(),
                    dropped_at: dropped_at.to_string(),
                    run: run_id.to_string(),
                    list: list.to_string(),
                });
            }
        } else {
            pair_rejected.insert(target_name);
            notes.push(format!(
                "記憶（版）: 確かめで切り落としの組（{list}、{} 件）を外した",
                list_cuts.len()
            ));
        }
    }

    let mut accepted_planned = Vec::with_capacity(planned.len());
    for p in planned {
        if pair_accepted.contains(&p.target) {
            accepted_planned.push(p);
        } else if pair_rejected.contains(&p.target) {
            continue;
        } else if validate_target(&p, run_date, current) {
            accepted_planned.push(p);
        } else {
            notes.push(format!(
                "記憶（版）: 確かめで対象を 1 件外した（種類: {}）",
                kind_label(&p.target)
            ));
        }
    }

    Validated {
        planned: accepted_planned,
        archive: accepted_archive,
        notes,
    }
}

fn validate_target(p: &Planned, run_date: &str, current: &dyn Fn(&str) -> Option<String>) -> bool {
    let Some(body) = p.body.as_deref() else {
        // 削除対象はそのまま通す
        return true;
    };
    if body.trim().is_empty() {
        return false;
    }
    let facts_t = vault_target(dream::FACTS_FILE);
    let threads_t = vault_target(dream::THREADS_FILE);
    let head_t = vault_target(dream::HEAD_FILE);

    if p.target == facts_t || p.target == threads_t {
        if body.chars().count() > NOTES_FILE_MAX_CHARS {
            return false;
        }
        let cur = current(&p.target);
        return validate_notes(body, run_date, cur.as_deref());
    }
    if p.target == head_t {
        if body.chars().count() > HEAD_FILE_MAX_CHARS {
            return false;
        }
        let text = dream::head_text_of(body);
        return !text.trim().is_empty() && japanese_sentences(&text).1 == 0;
    }
    if p.target.starts_with("vault:") {
        let text = dream::body_of(body);
        return !text.trim().is_empty()
            && text.chars().count() <= VAULT_DOC_MAX_CHARS
            && japanese_sentences(&text).1 == 0;
    }
    if p.target.starts_with("summary:")
        || p.target.starts_with("week:")
        || p.target.starts_with("month:")
    {
        return validate_summary_json(&p.target, body);
    }
    if p.target == "pins" {
        return versions::Pins::from_json(body).is_ok();
    }
    false
}

fn validate_notes(body: &str, run_date: &str, current_body: Option<&str>) -> bool {
    let planned_items = dream::parse_items(body);
    if planned_items.is_empty() {
        return japanese_sentences(&dream::body_of(body)).1 == 0;
    }
    let cur_items = current_body.map(dream::parse_items).unwrap_or_default();
    let cur_pairs: BTreeSet<(&str, &str)> = cur_items
        .iter()
        .map(|i| (i.text.as_str(), i.date.as_str()))
        .collect();
    let cur_dates: BTreeSet<&str> = cur_items
        .iter()
        .filter(|i| !i.date.is_empty())
        .map(|i| i.date.as_str())
        .collect();
    let run_day = valid_ymd(run_date);

    for it in &planned_items {
        if japanese_sentences(&it.text).1 > 0 {
            return false;
        }
        // 元のファイルに同じ (text, date) がある項目は、日付を確かめずに通す
        if cur_pairs.contains(&(it.text.as_str(), it.date.as_str())) {
            continue;
        }
        // この回が作った項目: 日付が空か、元のどれかの項目と同じ日付なら通す
        if it.date.is_empty() || cur_dates.contains(it.date.as_str()) {
            continue;
        }
        // それ以外は正しい YYYY-MM-DD で回の日付より後でないこと
        match (valid_ymd(&it.date), run_day) {
            (Some(d), Some(rd)) if d <= rd => {}
            _ => return false,
        }
    }
    true
}

fn validate_archive_items(
    items: &[&dream::Item],
    current_body: Option<&str>,
    run_id: &str,
    dropped_at: &str,
) -> bool {
    if run_id.trim().is_empty() || dropped_at.trim().is_empty() {
        return false;
    }
    let Some(cur_md) = current_body else {
        return false;
    };
    let cur_items = dream::parse_items(cur_md);
    let cur_pairs: BTreeSet<(&str, &str)> = cur_items
        .iter()
        .map(|i| (i.text.as_str(), i.date.as_str()))
        .collect();
    for it in items {
        if it.text.trim().is_empty() || japanese_sentences(&it.text).1 > 0 {
            return false;
        }
        if !cur_pairs.contains(&(it.text.as_str(), it.date.as_str())) {
            return false;
        }
    }
    true
}

fn validate_summary_json(target: &str, body: &str) -> bool {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(body) else {
        return false;
    };
    let Some(text) = v.get("text").and_then(|t| t.as_str()) else {
        return false;
    };
    let period = is_period_summary(target);
    if text.trim().is_empty() {
        if period {
            return false;
        }
        let has_ext = v
            .get("ext")
            .and_then(|e| e.as_str())
            .is_some_and(|e| !e.trim().is_empty());
        if !has_ext {
            return false;
        }
    }
    if text.chars().count() > SUMMARY_CHARS {
        return false;
    }
    if japanese_sentences(text).1 > 0 {
        return false;
    }
    if let Some(ext) = v.get("ext").and_then(|e| e.as_str()) {
        if japanese_sentences(ext).1 > 0 {
            return false;
        }
    }
    if period && has_date_label(text) {
        return false;
    }
    true
}

fn is_period_summary(target: &str) -> bool {
    if target.starts_with("week:") || target.starts_with("month:") {
        return true;
    }
    if let Some(id) = target.strip_prefix("summary:") {
        return date::parse_week(id).is_some() || date::parse_month(id).is_some();
    }
    false
}

/// 正しい YYYY-MM-DD か確かめ、1970-01-01 からの日数を返す（実在しない日付は None）
fn valid_ymd(s: &str) -> Option<i64> {
    let b = s.as_bytes();
    if b.len() != 10
        || b[4] != b'-'
        || b[7] != b'-'
        || !b[0..4].iter().all(u8::is_ascii_digit)
        || !b[5..7].iter().all(u8::is_ascii_digit)
        || !b[8..10].iter().all(u8::is_ascii_digit)
    {
        return None;
    }
    let n = date::day_number(s)?;
    let (y, m, d) = date::civil(n);
    (format!("{y:04}-{m:02}-{d:02}") == s).then_some(n)
}

fn kind_label(target: &str) -> &'static str {
    if target == vault_target(dream::FACTS_FILE) || target == vault_target(dream::THREADS_FILE) {
        "覚え書き"
    } else if target == vault_target(dream::HEAD_FILE) {
        "頭の中"
    } else if target.starts_with(&format!("vault:{}/", dream::DIARY_DIR)) {
        "日記"
    } else if target.starts_with(&format!("vault:{}/", dream::WEEK_DIR)) {
        "週のノート"
    } else if is_period_summary(target) {
        "週・月の要約"
    } else if target.starts_with("summary:") {
        "要約"
    } else if target == "pins" {
        "pins"
    } else {
        "対象"
    }
}

// ---------- 手順 4〜7: 印の照合・版取り・置き換え・終わり ----------

/// `commit_run` に渡す書き込み内容と件数
#[derive(Debug, Clone, Default)]
pub(super) struct CommitPlan {
    pub planned: Vec<Planned>,
    pub archive_body: Option<String>,
    pub counts: BTreeMap<String, u64>,
}

/// 手順 4〜7 の結果
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Outcome {
    Applied,
    Aborted(String),
    RolledBack(String),
    /// 状態の行すら追記できなかった（`runs.jsonl` は途中の状態のまま残り、次の回復で片付く）
    Failed(String),
}

struct StagedItem {
    target: String,
    path: PathBuf,
    before_bytes: Option<Vec<u8>>,
    before_sha: Option<String>,
    after_bytes: Option<Vec<u8>>,
}

/// 手順 4〜7 をまとめて行う。
/// 停止フラグは受け取らない（止めてよいのは `started` の間だけで、`commit_run` 呼び出し前に呼び手が確かめる）
pub(super) fn commit_run(
    versions: &Versions,
    vault_root: Option<&Path>,
    started: &Started,
    plan: CommitPlan,
    now_unix: i64,
    offset_s: i64,
    notes: &mut Vec<String>,
) -> Outcome {
    commit_run_inner(
        versions,
        vault_root,
        started,
        plan,
        now_unix,
        offset_s,
        notes,
        #[cfg(test)]
        None,
    )
}

#[cfg(test)]
type BeforeStep6<'a> = &'a mut dyn FnMut(&str, &Path);

#[cfg_attr(test, allow(clippy::too_many_arguments))]
fn commit_run_inner(
    versions: &Versions,
    vault_root: Option<&Path>,
    started: &Started,
    plan: CommitPlan,
    now_unix: i64,
    offset_s: i64,
    notes: &mut Vec<String>,
    #[cfg(test)] mut before_step6: Option<BeforeStep6<'_>>,
) -> Outcome {
    let at = versions::format_at(now_unix, offset_s);
    let runs_path = versions.runs_path();
    let arch_target = archive_target(&started.run);

    let mut all_planned = plan.planned;
    if let Some(body) = plan.archive_body {
        all_planned.push(Planned {
            target: arch_target.clone(),
            body: Some(body),
        });
    }

    let mut seen: BTreeSet<&str> = BTreeSet::new();
    for item in &all_planned {
        if !seen.insert(item.target.as_str()) {
            return abort_with(versions, &started.run, &at, "同じ対象が重複している", notes);
        }
    }

    // 手順 4・5 前半: すべての対象の今の中身を読み、開始時の印と照合する（objects はまだ書かない）
    let mut staged_items = Vec::with_capacity(all_planned.len());
    for item in all_planned {
        let stamped = match started.stamps.get(&item.target) {
            Some(opt) => opt.as_deref(),
            None if item.target == arch_target => None,
            None => {
                return abort_with(
                    versions,
                    &started.run,
                    &at,
                    format!("開始時の印が無い対象がある（{}）", item.target),
                    notes,
                );
            }
        };
        let path = match versions.target_path(&item.target, vault_root) {
            Ok(p) => p,
            Err(e) => return abort_with(versions, &started.run, &at, e, notes),
        };
        let cur_bytes = match fs::read(&path) {
            Ok(b) => Some(b),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => {
                return abort_with(
                    versions,
                    &started.run,
                    &at,
                    format!("対象を読めない（{}: {e}）", item.target),
                    notes,
                );
            }
        };
        let cur_sha = cur_bytes.as_deref().map(versions::sha256_hex);
        if cur_sha.as_deref() != stamped {
            return abort_with(
                versions,
                &started.run,
                &at,
                format!("整理のあいだに対象が書き換えられた（{}）", item.target),
                notes,
            );
        }
        let after_bytes = item.body.map(String::into_bytes);
        let after_sha = after_bytes.as_deref().map(versions::sha256_hex);
        // before と after が同じ対象は changes に入れず書かない
        if cur_sha == after_sha {
            continue;
        }
        staged_items.push(StagedItem {
            target: item.target,
            path,
            before_bytes: cur_bytes,
            before_sha: cur_sha,
            after_bytes,
        });
    }

    // 変わる対象が無ければ staged は書かず、そのまま applied を足す
    if staged_items.is_empty() {
        let applied = RunLine::Applied {
            run: started.run.clone(),
            at,
            counts: plan.counts,
        };
        return match versions::append_durable(&runs_path, &applied.to_json_line()) {
            Ok(()) => Outcome::Applied,
            Err(e) => {
                notes.push(format!("記憶（版）: 完了を記録できなかった（{e}）"));
                Outcome::Failed(format!("完了を記録できない: {e}"))
            }
        };
    }

    // 手順 5 後半: before / after を objects に保存し、staged を追記する
    let mut changes = Vec::with_capacity(staged_items.len());
    for item in &staged_items {
        let before = match &item.before_bytes {
            Some(bytes) => match versions.put_object(bytes) {
                Ok(sha) => Some(sha),
                Err(e) => {
                    return abort_with(
                        versions,
                        &started.run,
                        &at,
                        format!("前の版を保存できない（{}: {e}）", item.target),
                        notes,
                    );
                }
            },
            None => None,
        };
        let after = match &item.after_bytes {
            Some(bytes) => match versions.put_object(bytes) {
                Ok(sha) => Some(sha),
                Err(e) => {
                    return abort_with(
                        versions,
                        &started.run,
                        &at,
                        format!("次の版を保存できない（{}: {e}）", item.target),
                        notes,
                    );
                }
            },
            None => None,
        };
        changes.push(Change {
            target: item.target.clone(),
            before,
            after,
        });
    }

    let staged_line = RunLine::Staged {
        run: started.run.clone(),
        at: at.clone(),
        changes: changes.clone(),
    };
    if let Err(e) = versions::append_durable(&runs_path, &staged_line.to_json_line()) {
        notes.push(format!("記憶（版）: staged を記録できなかった（{e}）"));
        return Outcome::Failed(format!("staged を記録できない: {e}"));
    }

    // 手順 6: ここから先は停止フラグを見ずに最後まで書くか、失敗時に手順 7 で戻す
    for item in &staged_items {
        #[cfg(test)]
        if let Some(hook) = before_step6.as_deref_mut() {
            hook(&item.target, &item.path);
        }
        let expect = match &item.before_sha {
            Some(sha) => Expect::Sha(sha.clone()),
            None => Expect::Absent,
        };
        let res = match &item.after_bytes {
            Some(body) => versions::write_verified(&item.path, body, Some(expect)),
            None => versions::remove_verified(&item.path, Some(expect)),
        };
        if let Err(err) = res {
            let reason = format!("{}: {err}", item.target);
            // 失敗した対象の今の中身は可能な限り版に残す（上書きはしない）
            if let Ok(cur_bytes) = fs::read(&item.path) {
                let _ = versions.put_object(&cur_bytes);
            }
            return match versions.rollback_staged(&started.run, &changes, vault_root, &at, notes) {
                Ok(RunLine::Applied { .. }) => Outcome::Applied,
                Ok(_) => {
                    notes.push(format!(
                        "記憶（版）: 書き込みに失敗したため戻した（{reason}）"
                    ));
                    Outcome::RolledBack(reason)
                }
                Err(re) => {
                    notes.push(format!("記憶（版）: 戻しに失敗した（{re}）"));
                    Outcome::Failed(format!("戻しに失敗: {re}"))
                }
            };
        }
    }

    // 手順 7: すべて書けたら applied を追記する
    let applied = RunLine::Applied {
        run: started.run.clone(),
        at,
        counts: plan.counts,
    };
    match versions::append_durable(&runs_path, &applied.to_json_line()) {
        Ok(()) => Outcome::Applied,
        Err(e) => {
            notes.push(format!("記憶（版）: 完了を記録できなかった（{e}）"));
            Outcome::Failed(format!("完了を記録できない: {e}"))
        }
    }
}

fn abort_with(
    versions: &Versions,
    run: &str,
    at: &str,
    reason: impl Into<String>,
    notes: &mut Vec<String>,
) -> Outcome {
    let reason = reason.into();
    let line = RunLine::Aborted {
        run: run.to_string(),
        at: at.to_string(),
    };
    if let Err(e) = versions::append_durable(&versions.runs_path(), &line.to_json_line()) {
        notes.push(format!("記憶（版）: 中止を記録できなかった（{e}）"));
        return Outcome::Failed(format!("中止を記録できない: {e}"));
    }
    notes.push(format!("記憶（版）: 整理を中止した（{reason}）"));
    Outcome::Aborted(reason)
}

#[cfg(test)]
#[path = "apply_tests.rs"]
mod apply_tests;
