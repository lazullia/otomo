//! 置き場（`DIR/stm`・`ext`・`summary`・`week`・`month`。フォルダ 0700・ファイル 0600）。

use super::*;

#[derive(Debug, Clone, PartialEq)]
pub struct Summary {
    pub date: String,
    pub text: String,
    pub turns: usize,
    pub ext: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct DayInfo {
    pub date: String,
    pub turns: usize,
    pub summary_chars: Option<usize>,
    pub ext_events: u64,
}

/// 置き場（`DIR`）。開くときに権限を確かめ、緩ければ Err（記憶を使わない）
#[derive(Debug)]
pub struct Store {
    pub(super) dir: PathBuf,
    /// テスト用。次の耐久書き込みの読み戻しを失敗させる
    pub(super) fail_verify: AtomicBool,
    /// 版を残すモードがオンのとき true（要約の書き込みを `versions::write_verified` へ通す）
    keep_versions: bool,
}

#[cfg(unix)]
pub(super) fn mode_of(p: &Path) -> Option<u32> {
    use std::os::unix::fs::PermissionsExt;
    fs::metadata(p).ok().map(|m| m.permissions().mode() & 0o777)
}
#[cfg(not(unix))]
pub(super) fn mode_of(_p: &Path) -> Option<u32> {
    Some(0o700)
}

#[cfg(unix)]
pub(super) fn make_private_dir(p: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    if p.exists() {
        return Ok(());
    }
    fs::DirBuilder::new().recursive(true).mode(0o700).create(p)
}
#[cfg(not(unix))]
pub(super) fn make_private_dir(p: &Path) -> std::io::Result<()> {
    fs::create_dir_all(p)
}

pub(super) fn open_private(p: &Path, append: bool) -> std::io::Result<fs::File> {
    let mut o = fs::OpenOptions::new();
    o.create(true);
    if append {
        o.append(true);
    } else {
        o.write(true).truncate(true);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600);
    }
    o.open(p)
}

impl Store {
    pub const SUBDIRS: [&'static str; 3] = ["stm", "summary", "ext"];

    pub fn open(dir: &Path) -> Result<Self, String> {
        Self::open_in(dir, false)
    }

    /// `rollup` のときだけ `summary/week` と `summary/month` を作る
    pub fn open_in(dir: &Path, rollup: bool) -> Result<Self, String> {
        let s = Self {
            dir: dir.to_path_buf(),
            fail_verify: AtomicBool::new(false),
            keep_versions: false,
        };
        make_private_dir(dir).map_err(|e| format!("置き場を作れない: {e}"))?;
        // 先に頭のフォルダを確かめる（緩ければ中に何も作らない）
        match mode_of(dir) {
            Some(m) if m & 0o077 == 0 => {}
            Some(m) => {
                return Err(format!(
                    "フォルダの権限が緩い（{m:o}。0700 にしてください）"
                ))
            }
            None => return Err("フォルダを読めない".into()),
        }
        for d in Self::SUBDIRS {
            make_private_dir(&dir.join(d)).map_err(|e| format!("置き場を作れない: {e}"))?;
        }
        if rollup {
            for d in ["summary/week", "summary/month"] {
                make_private_dir(&dir.join(d)).map_err(|e| format!("置き場を作れない: {e}"))?;
            }
        }
        s.check()?;
        Ok(s)
    }

    #[cfg(test)]
    pub fn fail_next_verify(&self) {
        self.fail_verify.store(true, Ordering::SeqCst);
    }

    /// フォルダが 0700、ファイルが 0600 より緩くないか（グループ・ほかの人に何かの権限があれば Err）
    pub fn check(&self) -> Result<(), String> {
        let mut dirs = vec![self.dir.clone()];
        dirs.extend(Self::SUBDIRS.iter().map(|d| self.dir.join(d)));
        dirs.extend(
            ["summary/week", "summary/month"]
                .into_iter()
                .map(|d| self.dir.join(d))
                .filter(|d| d.exists()),
        );
        for d in &dirs {
            match mode_of(d) {
                Some(m) if m & 0o077 == 0 => {}
                Some(m) => {
                    return Err(format!(
                        "フォルダの権限が緩い（{m:o}。0700 にしてください）"
                    ))
                }
                None => return Err("フォルダを読めない".into()),
            }
            for e in fs::read_dir(d)
                .map_err(|e| format!("フォルダを読めない: {e}"))?
                .flatten()
            {
                let p = e.path();
                if p.is_file() {
                    if let Some(m) = mode_of(&p).filter(|m| m & 0o077 != 0) {
                        return Err(format!(
                            "ファイルの権限が緩い（{m:o}。0600 にしてください）"
                        ));
                    }
                }
            }
        }
        Ok(())
    }

    pub(super) fn path(&self, sub: &str, date: &str, ext: &str) -> PathBuf {
        self.dir.join(sub).join(format!("{date}.{ext}"))
    }

    /// r166: スレッドへ渡すため、同じ置き場を指すハンドルを作る（検証用の失敗印は引き継がない）
    pub fn clone_handle(&self) -> Self {
        Self {
            dir: self.dir.clone(),
            fail_verify: AtomicBool::new(false),
            keep_versions: self.keep_versions,
        }
    }

    pub(super) fn set_keep_versions(&mut self, on: bool) {
        self.keep_versions = on;
    }

    pub fn topics_path(&self, date: &str) -> PathBuf {
        self.path("topics", date, "json")
    }

    pub fn has_topics(&self, date: &str) -> bool {
        self.topics_path(date).is_file()
    }

    /// 話題ごとのまとめを書く（0600。親フォルダは 0700。本文は呼び手が決める）
    pub fn save_topics(&self, date: &str, body: &str) -> Result<(), String> {
        self.write_durable(&self.topics_path(date), body)
    }

    pub fn read_topics(&self, date: &str) -> Result<String, String> {
        fs::read_to_string(self.topics_path(date)).map_err(|e| format!("読めない: {e}"))
    }

    pub(super) fn write_atomic(&self, p: &Path, body: &str) -> Result<(), String> {
        let tmp = p.with_extension("tmp");
        let mut f = open_private(&tmp, false).map_err(|e| format!("書けない: {e}"))?;
        f.write_all(body.as_bytes())
            .map_err(|e| format!("書けない: {e}"))?;
        drop(f);
        fs::rename(&tmp, p).map_err(|e| format!("書けない: {e}"))
    }

    /// 一時ファイルへ書き、fsync し、既存があれば退避してから rename し、ディレクトリも fsync し、
    /// 読み戻して一致したら退避を消して成功。失敗したら元の中身に戻す（無かったときだけ消す）
    pub(super) fn write_durable(&self, p: &Path, body: &str) -> Result<(), String> {
        if self.keep_versions {
            return versions::write_verified(p, body.as_bytes(), None).map_err(|e| e.to_string());
        }
        let parent = p.parent().ok_or_else(|| "書けない".to_string())?;
        make_private_dir(parent).map_err(|e| format!("書けない: {e}"))?;
        let tmp = p.with_extension("json.tmp");
        let _ = fs::remove_file(&tmp);
        let write_tmp = (|| -> std::io::Result<()> {
            let mut f = open_private(&tmp, false)?;
            f.write_all(body.as_bytes())?;
            f.sync_all()
        })();
        if let Err(e) = write_tmp {
            let _ = fs::remove_file(&tmp);
            return Err(format!("書けない: {e}"));
        }
        // 既存のファイルがあれば同じフォルダの別名へ本人だけの権限（0600）で退避する
        let bak = p.with_extension("json.bak");
        let has_bak = match fs::read(p) {
            Ok(old) => {
                let _ = fs::remove_file(&bak);
                let write_bak = (|| -> std::io::Result<()> {
                    let mut f = open_private(&bak, false)?;
                    f.write_all(&old)?;
                    f.sync_all()
                })();
                if let Err(e) = write_bak {
                    let _ = fs::remove_file(&bak);
                    let _ = fs::remove_file(&tmp);
                    return Err(format!("書けない: {e}"));
                }
                true
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
            Err(e) => {
                let _ = fs::remove_file(&tmp);
                return Err(format!("書けない: {e}"));
            }
        };
        if let Err(e) = fs::rename(&tmp, p) {
            let _ = fs::remove_file(&tmp);
            if has_bak {
                let _ = fs::remove_file(&bak);
            }
            return Err(format!("書けない: {e}"));
        }
        let rollback = || {
            if has_bak {
                let _ = fs::rename(&bak, p);
            } else {
                let _ = fs::remove_file(p);
            }
            let _ = fs::File::open(parent).and_then(|d| d.sync_all());
        };
        if let Err(e) = fs::File::open(parent).and_then(|d| d.sync_all()) {
            rollback();
            return Err(format!("書けない: {e}"));
        }
        let got = match fs::read_to_string(p) {
            Ok(s) => s,
            Err(e) => {
                rollback();
                return Err(format!("読めない: {e}"));
            }
        };
        let force_bad = self.fail_verify.swap(false, Ordering::SeqCst);
        if force_bad || got != body {
            rollback();
            return Err("読み戻せない".into());
        }
        if has_bak {
            let _ = fs::remove_file(&bak);
        }
        Ok(())
    }

    /// 返事をしたターンを 1 行足す
    pub fn append_turn(&self, date: &str, heard: &str, reply: &str) -> Result<(), String> {
        let line =
            serde_json::json!({"ts": unix_now(), "heard": heard, "reply": reply}).to_string();
        let mut f = open_private(&self.path("stm", date, "jsonl"), true)
            .map_err(|e| format!("書けない: {e}"))?;
        writeln!(f, "{line}").map_err(|e| format!("書けない: {e}"))
    }

    pub fn read_turns(&self, date: &str) -> Result<Vec<(String, String)>, String> {
        let p = self.path("stm", date, "jsonl");
        let body = match fs::read_to_string(&p) {
            Ok(b) => b,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(format!("読めない: {e}")),
        };
        let mut out = Vec::new();
        for l in body.lines().filter(|l| !l.trim().is_empty()) {
            // 壊れた行は飛ばす（追記の途中で止まった行など）
            if let Ok(v) = serde_json::from_str::<serde_json::Value>(l) {
                if let (Some(h), Some(r)) = (v["heard"].as_str(), v["reply"].as_str()) {
                    out.push((h.to_string(), r.to_string()));
                }
            }
        }
        Ok(out)
    }

    pub fn read_ext(&self, date: &str) -> BTreeMap<String, u64> {
        fs::read_to_string(self.path("ext", date, "json"))
            .ok()
            .and_then(|b| serde_json::from_str::<BTreeMap<String, u64>>(&b).ok())
            .unwrap_or_default()
    }

    /// 外のイベント・知らせを 1 回数える（種類の呼び名だけ）
    pub fn count_ext(&self, date: &str, source: &str) -> Result<(), String> {
        let mut m = self.read_ext(date);
        *m.entry(ext_label(source).to_string()).or_default() += 1;
        let body = serde_json::to_string(&m).map_err(|e| e.to_string())?;
        self.write_atomic(&self.path("ext", date, "json"), &body)
    }

    pub(super) fn dates_in(&self, sub: &str, ext: &str) -> Vec<String> {
        let mut v: Vec<String> = fs::read_dir(self.dir.join(sub))
            .map(|r| {
                r.flatten()
                    .filter_map(|e| {
                        let n = e.file_name().to_string_lossy().to_string();
                        n.strip_suffix(&format!(".{ext}"))
                            .filter(|d| day_number(d).is_some())
                            .map(String::from)
                    })
                    .collect()
            })
            .unwrap_or_default();
        v.sort();
        v
    }

    /// 要約を待っている日（今日より前の会話か数え上げがある日）
    pub fn pending_days(&self, today: &str) -> Vec<String> {
        let mut v = self.dates_in("stm", "jsonl");
        v.extend(self.dates_in("ext", "json"));
        v.sort();
        v.dedup();
        v.retain(|d| d.as_str() < today);
        v
    }

    pub fn summary_body(s: &Summary) -> String {
        serde_json::json!({
            "date": s.date,
            "text": s.text,
            "chars": s.text.chars().count(),
            "turns": s.turns,
            "ext": s.ext,
            "made_at": unix_now(),
        })
        .to_string()
    }

    pub fn save_summary(&self, s: &Summary) -> Result<(), String> {
        let body = Self::summary_body(s);
        let p = self.path("summary", &s.date, "json");
        if self.keep_versions {
            versions::write_verified(&p, body.as_bytes(), None).map_err(|e| e.to_string())
        } else {
            self.write_atomic(&p, &body)
        }
    }

    /// 要約を読む。壊れていれば `.broken` に名前を変えて Err（消さない）
    pub fn read_summary(&self, date: &str) -> Result<Option<Summary>, String> {
        let p = self.path("summary", date, "json");
        let body = match fs::read_to_string(&p) {
            Ok(b) => b,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(format!("読めない: {e}")),
        };
        let v: Option<Summary> = serde_json::from_str::<serde_json::Value>(&body)
            .ok()
            .and_then(|v| {
                Some(Summary {
                    date: v["date"].as_str()?.to_string(),
                    text: v["text"].as_str()?.to_string(),
                    turns: v["turns"].as_u64().unwrap_or(0) as usize,
                    ext: v["ext"].as_str().map(String::from),
                })
            });
        match v {
            Some(s) => Ok(Some(s)),
            None => {
                let _ = fs::rename(&p, p.with_extension("json.broken"));
                Err(format!(
                    "要約のファイルが壊れている（{date}.json を .broken にした）"
                ))
            }
        }
    }

    /// 今日より前で、`SUMMARY_LOOKBACK_DAYS` 日以内の一番新しい要約。壊れたものは知らせて飛ばす
    pub fn latest_summary(&self, today: &str, warn: &mut Vec<String>) -> Option<Summary> {
        let t = day_number(today)?;
        for d in self.dates_in("summary", "json").iter().rev() {
            let n = day_number(d)?;
            if n >= t || t - n > SUMMARY_LOOKBACK_DAYS {
                continue;
            }
            match self.read_summary(d) {
                Ok(Some(s)) => return Some(s),
                Ok(None) => {}
                Err(e) => warn.push(e),
            }
        }
        None
    }

    /// その日の会話と数え上げを消す（要約の後・期限切れ・forget）。消した会話の件数と数え上げの回数
    pub fn remove_day_raw(&self, date: &str) -> (usize, u64) {
        let turns = self.read_turns(date).map(|v| v.len()).unwrap_or(0);
        let ext: u64 = self.read_ext(date).values().sum();
        let _ = fs::remove_file(self.path("stm", date, "jsonl"));
        let _ = fs::remove_file(self.path("ext", date, "json"));
        (turns, ext)
    }

    pub fn remove_summary(&self, date: &str) -> usize {
        let mut n = 0;
        for e in ["json", "json.broken"] {
            if fs::remove_file(self.path("summary", date, e)).is_ok() {
                n += 1;
            }
        }
        n
    }

    pub(super) fn period_path(&self, kind: &str, id: &str) -> PathBuf {
        self.dir
            .join("summary")
            .join(kind)
            .join(format!("{id}.json"))
    }

    pub(super) fn period_ids(&self, kind: &str) -> Vec<String> {
        let mut v: Vec<String> = fs::read_dir(self.dir.join("summary").join(kind))
            .map(|r| {
                r.flatten()
                    .filter_map(|e| {
                        let n = e.file_name().to_string_lossy().to_string();
                        let id = n.strip_suffix(".json")?.to_string();
                        let ok = match kind {
                            "week" => parse_week(&id).is_some(),
                            "month" => parse_month(&id).is_some(),
                            _ => false,
                        };
                        ok.then_some(id)
                    })
                    .collect()
            })
            .unwrap_or_default();
        v.sort();
        v
    }

    pub fn week_ids(&self) -> Vec<String> {
        self.period_ids("week")
    }

    pub fn month_ids(&self) -> Vec<String> {
        self.period_ids("month")
    }

    pub(super) fn read_period(&self, kind: &str, id: &str) -> Result<Option<String>, String> {
        let p = self.period_path(kind, id);
        let body = match fs::read_to_string(&p) {
            Ok(b) => b,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(format!("読めない: {e}")),
        };
        let text = serde_json::from_str::<serde_json::Value>(&body)
            .ok()
            .and_then(|v| {
                let got = v["id"].as_str()?;
                if got != id {
                    return None;
                }
                v["text"].as_str().map(str::to_string)
            });
        match text {
            Some(t) => Ok(Some(t)),
            None => {
                let _ = fs::rename(&p, p.with_extension("json.broken"));
                Err(format!(
                    "要約のファイルが壊れている（{kind}/{id} を .broken にした）"
                ))
            }
        }
    }

    pub fn read_week(&self, id: &str) -> Result<Option<String>, String> {
        self.read_period("week", id)
    }

    pub fn read_month(&self, id: &str) -> Result<Option<String>, String> {
        self.read_period("month", id)
    }

    pub(super) fn period_body(_kind: &str, id: &str, text: &str, sources: usize) -> String {
        serde_json::json!({
            "id": id,
            "text": text,
            "chars": text.chars().count(),
            "sources": sources,
        })
        .to_string()
    }

    pub(super) fn save_period(
        &self,
        kind: &str,
        id: &str,
        text: &str,
        sources: usize,
    ) -> Result<(), String> {
        let body = Self::period_body(kind, id, text, sources);
        self.write_durable(&self.period_path(kind, id), &body)
    }

    pub fn save_week(&self, id: &str, text: &str, sources: usize) -> Result<(), String> {
        self.save_period("week", id, text, sources)
    }

    pub fn save_month(&self, id: &str, text: &str, sources: usize) -> Result<(), String> {
        self.save_period("month", id, text, sources)
    }

    pub fn summaries_in_week(&self, week: &str) -> Vec<String> {
        self.dates_in("summary", "json")
            .into_iter()
            .filter(|d| iso_week(d).as_deref() == Some(week))
            .collect()
    }

    pub fn remove_week(&self, id: &str) -> usize {
        ["json", "json.broken", "json.tmp", "json.bak"]
            .iter()
            .filter(|e| fs::remove_file(self.period_path("week", id).with_extension(e)).is_ok())
            .count()
    }

    pub fn remove_month(&self, id: &str) -> usize {
        ["json", "json.broken", "json.tmp", "json.bak"]
            .iter()
            .filter(|e| fs::remove_file(self.period_path("month", id).with_extension(e)).is_ok())
            .count()
    }

    /// 週ファイルが読めたときだけ、その週の日次を消す。消した件数
    pub fn take_week_sources(&self, id: &str) -> usize {
        if self.read_week(id).ok().flatten().is_none() {
            return 0;
        }
        self.summaries_in_week(id)
            .iter()
            .map(|d| self.remove_summary(d))
            .sum()
    }

    pub fn period_list(&self, kind: &str) -> Vec<(String, usize)> {
        self.period_ids(kind)
            .into_iter()
            .map(|id| {
                let chars = self
                    .read_period(kind, &id)
                    .ok()
                    .flatten()
                    .map(|t| t.chars().count())
                    .unwrap_or(0);
                (id, chars)
            })
            .collect()
    }

    /// 今日の会話の最後の N 件を消す。消した件数
    pub fn drop_last_turns(&self, date: &str, n: usize) -> Result<usize, String> {
        let p = self.path("stm", date, "jsonl");
        let body = match fs::read_to_string(&p) {
            Ok(b) => b,
            Err(_) => return Ok(0),
        };
        let lines: Vec<&str> = body.lines().filter(|l| !l.trim().is_empty()).collect();
        let k = n.min(lines.len());
        let keep = &lines[..lines.len() - k];
        if keep.is_empty() {
            let _ = fs::remove_file(&p);
        } else {
            self.write_atomic(&p, &(keep.join("\n") + "\n"))?;
        }
        Ok(k)
    }

    pub fn drop_turn(&self, date: &str, index: usize) -> Result<bool, String> {
        let p = self.path("stm", date, "jsonl");
        let body = match fs::read_to_string(&p) {
            Ok(b) => b,
            Err(_) => return Ok(false),
        };
        let mut n = 0;
        let mut hit = false;
        let mut keep = Vec::new();
        for l in body.lines().filter(|l| !l.trim().is_empty()) {
            let turn = serde_json::from_str::<serde_json::Value>(l)
                .ok()
                .is_some_and(|v| v["heard"].is_string() && v["reply"].is_string());
            if turn {
                if n == index {
                    hit = true;
                    n += 1;
                    continue;
                }
                n += 1;
            }
            keep.push(l);
        }
        if !hit {
            return Ok(false);
        }
        if keep.is_empty() {
            let _ = fs::remove_file(&p);
        } else {
            self.write_atomic(&p, &(keep.join("\n") + "\n"))?;
        }
        Ok(true)
    }

    pub fn list(&self) -> Vec<DayInfo> {
        let mut dates = self.dates_in("stm", "jsonl");
        dates.extend(self.dates_in("ext", "json"));
        dates.extend(self.dates_in("summary", "json"));
        dates.sort();
        dates.dedup();
        dates
            .into_iter()
            .map(|d| DayInfo {
                turns: self.read_turns(&d).map(|v| v.len()).unwrap_or(0),
                summary_chars: self
                    .read_summary(&d)
                    .ok()
                    .flatten()
                    .map(|s| s.text.chars().count()),
                ext_events: self.read_ext(&d).values().sum(),
                date: d,
            })
            .collect()
    }

    /// 監査の 1 行（時刻・操作・件数だけ。本文は書かない）
    pub fn audit(&self, op: &str, counts: &str) {
        if let Ok(mut f) = open_private(&self.dir.join("audit.log"), true) {
            let _ = writeln!(f, "{}\t{op}\t{counts}", unix_now());
        }
    }

    /// 動いている印を書き直す
    pub fn beat(&self, now: i64) {
        let _ = self.write_atomic(&self.dir.join("running"), &now.to_string());
    }

    pub fn clear_running(&self) {
        let _ = fs::remove_file(self.dir.join("running"));
    }

    /// 本体が動いているか（印が `RUNNING_STALE_S` 秒以内に書かれた）
    pub fn running(&self, now: i64) -> bool {
        fs::read_to_string(self.dir.join("running"))
            .ok()
            .and_then(|s| s.trim().parse::<i64>().ok())
            .is_some_and(|t| now - t <= RUNNING_STALE_S)
    }

    /// 全部消す（stm・summary・ext の中身と動いている印。audit.log は残す）。消したファイルの数
    pub fn wipe(&self) -> usize {
        let mut n = 0;
        for d in Self::SUBDIRS {
            if let Ok(r) = fs::read_dir(self.dir.join(d)) {
                for e in r.flatten() {
                    if e.path().is_file() && fs::remove_file(e.path()).is_ok() {
                        n += 1;
                    }
                }
            }
        }
        for d in ["summary/week", "summary/month", super::reflect::SIG_DIR] {
            if let Ok(r) = fs::read_dir(self.dir.join(d)) {
                for e in r.flatten() {
                    if e.path().is_file() && fs::remove_file(e.path()).is_ok() {
                        n += 1;
                    }
                }
            }
        }
        n
    }
}
