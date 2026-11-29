//! 版の層（`--memory-keep-versions`）を使うときの仕事の書き込み: 排他ロックと回復（`lock_pass`）、日次の掃除、
//! 読み直し・週と月の要約・見直しの結果の一括の置き換えと、途中で止めたときの後始末。

use super::*;

impl Memory {
    /// 版の層のロックを取る唯一の入り口:
    /// (1) 未回復なら回復 → (2) 保留の仕事があれば実行 → (3) 呼び手の仕事、の順に行う。
    /// ロックが取れない・回復できないときは何も書かず `false` を返す。
    /// `self.held_lock` を持っている間は `self.job.is_some()` であり、呼び出し側が `self.job.is_none()` を
    /// 保つため `lock_pass` は 2 重に呼ばれない
    pub(super) fn lock_pass(&mut self, caller: Option<LockCaller>, now: i64, notes: &mut Vec<String>) -> bool {
        let Some(versions) = self.versions.clone() else {
            return true;
        };
        if self.recovery_impossible {
            return false;
        }
        let lock = match versions.try_lock() {
            Ok(Some(lock)) => {
                #[cfg(test)]
                {
                    self.lock_acquires += 1;
                }
                lock
            }
            Ok(None) => {
                if !self.lock_failed_logged {
                    self.lock_failed_logged = true;
                    notes.push(
                        "記憶（版）: ほかが版を書いているため、後始末と整理を見送った（あとで取り直す）"
                            .into(),
                    );
                }
                return false;
            }
            Err(e) => {
                if !self.lock_failed_logged {
                    self.lock_failed_logged = true;
                    notes.push(format!(
                        "記憶（版）: ロックを取れないため、後始末と整理を見送った（{e}）"
                    ));
                }
                return false;
            }
        };

        // (1) 回復
        let mut ran_recovery = false;
        if !self.recovered {
            match versions.recover(self.vault_root.as_deref(), now, self.offset_s, notes) {
                Ok(versions::RecoverOutcome::Done) => {
                    self.recovered = true;
                    ran_recovery = true;
                    self.lock_failed_logged = false;
                    #[cfg(test)]
                    self.trace.push("recovery");
                }
                Ok(versions::RecoverOutcome::MissingVault) => {
                    self.recovery_impossible = true;
                    if !self.lock_failed_logged {
                        self.lock_failed_logged = true;
                        notes.push(
                            "記憶（版）: 保管庫の対象を含む未完了の回があるが保管庫の場所が無いため、この起動では後始末と整理を行わない"
                                .into(),
                        );
                    }
                    return false;
                }
                Err(e) => {
                    if !self.lock_failed_logged {
                        self.lock_failed_logged = true;
                        notes.push(format!("記憶（版）: 起動時の後始末に失敗した（{e}）"));
                    }
                    return false;
                }
            }
        } else {
            self.lock_failed_logged = false;
        }

        // (2) 保留の仕事
        if let Some(work) = self.pending_work.take() {
            self.expire(notes);
            self.cleanup(now, notes);
            self.reload(notes);
            if work == PendingWork::DayChange
                || (work == PendingWork::Startup && ran_recovery && self.dream.is_some())
            {
                self.load_head(notes);
            }
            self.inject_pending = self.current.is_some();
            self.job_due = !self.store.pending_days(&self.today).is_empty() || self.rollup;
        }

        // (3) 呼び手の仕事
        if let Some(LockCaller::ChooseJob) = caller {
            #[cfg(test)]
            self.trace.push("start");
            if self.job_due {
                self.start_job(now, notes);
            } else if self.dream.is_some()
                && now >= self.tidy_at
                && now - self.last_busy >= TIDY_IDLE_S
                && now >= self.resume_at
            {
                self.start_tidy(now, notes);
            }
        }

        // 整理の 1 回が始まったら手順 1〜7 の終わりまでロックを持ち続ける（始まらなければ手放す）
        if self.job.is_some() {
            self.held_lock = Some(lock);
        } else {
            drop(lock);
        }
        true
    }

    /// 版の層オン時の cleanup。`lock_pass` (2) の中で呼ばれるためロックは既に保持済み（2 重取得しない）。
    /// `*.json.broken` ファイルには何もしない（版の対象は `summary:<d>` のみ）
    pub(super) fn cleanup_versions(
        &mut self,
        versions: &versions::Versions,
        today_n: i64,
        now: i64,
        notes: &mut Vec<String>,
    ) {
        let vault_root_owned = self.active_vault_root().map(Path::to_path_buf);
        for id in self.store.week_ids() {
            let Some(sun) = week_sunday(&id) else {
                continue;
            };
            if sun >= today_n {
                continue;
            }
            if self.store.read_week(&id).ok().flatten().is_none() {
                continue;
            }
            let leftover = self.store.summaries_in_week(&id);
            if leftover.is_empty() {
                continue;
            }
            let candidates: Vec<String> =
                leftover.iter().map(|d| apply::summary_target(d)).collect();
            let started = match apply::start_run(
                versions,
                vault_root_owned.as_deref(),
                "cleanup",
                None,
                &candidates,
                now,
                self.offset_s,
            ) {
                Ok(s) => s,
                Err(e) => {
                    notes.push(format!(
                        "記憶（版）: {id} に入った日次の掃除を始められない（{e}）。残した"
                    ));
                    continue;
                }
            };
            let planned: Vec<apply::Planned> = candidates
                .iter()
                .map(|t| apply::Planned {
                    target: t.clone(),
                    body: None,
                })
                .collect();
            let dropped_at = versions::format_at(now, self.offset_s);
            let validated = apply::validate_plan(
                &started.run,
                &self.today,
                &dropped_at,
                planned,
                &[],
                &|target| {
                    let path = versions
                        .target_path(target, vault_root_owned.as_deref())
                        .ok()?;
                    fs::read_to_string(&path).ok()
                },
            );
            notes.extend(validated.notes);
            let n = validated.planned.len();
            let mut counts = BTreeMap::new();
            counts.insert("removed".into(), n as u64);
            let plan = apply::CommitPlan {
                planned: validated.planned,
                archive_body: apply::archive_jsonl(&validated.archive),
                counts,
            };
            match apply::commit_run(
                versions,
                vault_root_owned.as_deref(),
                &started,
                plan,
                now,
                self.offset_s,
                notes,
            ) {
                apply::Outcome::Applied => {
                    if n > 0 {
                        self.store
                            .audit("rollup-week-cleanup", &format!("id={id} summaries={n}"));
                        notes.push(format!(
                            "記憶: {id} に入った日次が残っていたので消した（{n} 件）"
                        ));
                    }
                }
                apply::Outcome::Aborted(reason)
                | apply::Outcome::RolledBack(reason)
                | apply::Outcome::Failed(reason) => {
                    notes.push(format!(
                        "記憶（版）: {id} に入った日次の掃除を見送った（{reason}）。残した"
                    ));
                }
            }
        }
    }

    pub(super) fn active_vault_root(&self) -> Option<&Path> {
        self.dream
            .as_ref()
            .map(|(_, v)| v.root.as_path())
            .or(self.vault_root.as_deref())
    }

    pub(super) fn abort_started(&self, started: &apply::Started, now: i64, notes: &mut Vec<String>) {
        let Some(versions) = &self.versions else {
            return;
        };
        if let Err(e) = apply::abort_run(versions, &started.run, now, self.offset_s) {
            notes.push(format!(
                "記憶（版）: 整理（{}）の中止を記録できなかった（{e}）",
                started.kind
            ));
        }
    }

    pub(super) fn abort_active_run(&mut self, now: i64, notes: &mut Vec<String>) {
        if let Some(started) = self.run.take() {
            self.abort_started(&started, now, notes);
        }
    }

    /// `commit_run` の直前に停止フラグを確かめる。
    /// 停止フラグが効くのは `started` の間だけで、`staged` 以降（`commit_run` の内側）は見ない
    pub(super) fn handle_stopped_before_commit(
        &mut self,
        started: Option<&apply::Started>,
        now: i64,
        notes: &mut Vec<String>,
    ) -> bool {
        if !self.stop.load(Ordering::SeqCst) {
            return false;
        }
        if let Some(s) = started {
            self.abort_started(s, now, notes);
        }
        self.job_due = true;
        notes.push(format!(
            "記憶: 要約の頼みを途中でやめた。会話・元は残し、{} 秒続けて待っていたら頼み直す",
            self.resume_wait_s
        ));
        true
    }

    pub(super) fn finish_daily_versions(
        &mut self,
        date: &str,
        turns: usize,
        ext: Option<String>,
        res: Result<String, String>,
        now: i64,
        notes: &mut Vec<String>,
    ) {
        let Some(versions) = self.versions.clone() else {
            return;
        };
        let started = self.run.take();
        let dreamt = self.dreamt.lock().unwrap_or_else(|e| e.into_inner()).take();
        let text = match res {
            Ok(t) => t,
            Err(e) => {
                if let Some(s) = started {
                    self.abort_started(&s, now, notes);
                }
                self.note_daily_failure(date, &e, notes);
                self.fail_key(date, false);
                return;
            }
        };
        if self.handle_stopped_before_commit(started.as_ref(), now, notes) {
            return;
        }
        let Some(started) = started else {
            notes.push("記憶（版）: 開始済みの回が無いため要約を保存できない。会話は残した".into());
            self.fail_key(date, false);
            return;
        };

        let text = clip(&sanitize(&text), SUMMARY_CHARS);
        let s = Summary {
            date: date.to_string(),
            text,
            turns,
            ext,
        };
        let mut planned = vec![apply::Planned {
            target: apply::summary_target(date),
            body: Some(Store::summary_body(&s)),
        }];
        let mut cuts = Vec::new();
        if let Some(d) = &dreamt {
            for (rel, body) in &d.staged {
                let target = apply::vault_target(rel);
                if !started.stamps.contains_key(&target) {
                    self.abort_started(&started, now, notes);
                    notes.push(format!(
                        "記憶（版）: 開始時の印が無い対象（{target}）があったため要約を保存できない。会話は残した"
                    ));
                    self.fail_key(date, false);
                    return;
                }
                planned.push(apply::Planned {
                    target,
                    body: Some(body.clone()),
                });
            }
            if !d.cut_facts.is_empty() {
                cuts.push(apply::Cut {
                    list: "facts",
                    items: d.cut_facts.clone(),
                });
            }
            if !d.cut_threads.is_empty() {
                cuts.push(apply::Cut {
                    list: "threads",
                    items: d.cut_threads.clone(),
                });
            }
        }

        let vault_root_owned = self.active_vault_root().map(Path::to_path_buf);
        let dropped_at = versions::format_at(now, self.offset_s);
        let validated = apply::validate_plan(
            &started.run,
            &self.today,
            &dropped_at,
            planned,
            &cuts,
            &|target| {
                let path = versions
                    .target_path(target, vault_root_owned.as_deref())
                    .ok()?;
                fs::read_to_string(&path).ok()
            },
        );
        notes.extend(validated.notes);
        if validated.planned.is_empty() {
            self.abort_started(&started, now, notes);
            notes.push(
                "記憶（版）: 確かめで対象がすべて外れたため要約を保存できない。会話は残した".into(),
            );
            self.fail_key(date, false);
            return;
        }
        let validated_targets: BTreeSet<String> =
            validated.planned.iter().map(|p| p.target.clone()).collect();

        let mut counts = BTreeMap::new();
        counts.insert("summary_chars".into(), s.text.chars().count() as u64);
        counts.insert("turns".into(), turns as u64);
        if let Some(d) = &dreamt {
            counts.insert("diary_chars".into(), d.diary_chars as u64);
            counts.insert("facts_added".into(), d.facts_added as u64);
            counts.insert("threads_added".into(), d.threads_added as u64);
            counts.insert("threads_closed".into(), d.threads_closed as u64);
            counts.insert("head_chars".into(), d.head_chars as u64);
        }
        if !validated.archive.is_empty() {
            counts.insert("archived".into(), validated.archive.len() as u64);
        }
        let plan = apply::CommitPlan {
            planned: validated.planned,
            archive_body: apply::archive_jsonl(&validated.archive),
            counts,
        };
        match apply::commit_run(
            &versions,
            vault_root_owned.as_deref(),
            &started,
            plan,
            now,
            self.offset_s,
            notes,
        ) {
            apply::Outcome::Applied => {
                let (t, e) = self.store.remove_day_raw(date);
                self.store.audit(
                    "summary",
                    &format!(
                        "date={date} turns={t} ext={e} chars={}",
                        s.text.chars().count()
                    ),
                );
                notes.push(format!(
                    "記憶: {date} の要約を作った（{} 字、会話 {t} 件・知らせ {e} 回は消した）",
                    s.text.chars().count()
                ));
                self.attempts.remove(date);
                self.failed_days.remove(date);
                if let Some((_, v)) = &self.dream {
                    self.stamp = dream::notes_stamp(v);
                    self.tidy_at = now + TIDY_EVERY_S;
                }
                if let Some(d) = dreamt {
                    notes.push(format!(
                        "記憶: {date} を読み直した（日記 {} 字、分かったこと +{}、続きの話 +{}・済んだ {}、頭の中 {} 字）",
                        d.diary_chars,
                        d.facts_added,
                        d.threads_added,
                        d.threads_closed,
                        d.head_chars
                    ));
                    if let Some(w) = d.week {
                        let wt = apply::vault_target(&format!("{}/{w}.md", dream::WEEK_DIR));
                        if validated_targets.contains(&wt) {
                            notes.push(format!("記憶: 週のふりかえり {w} を書いた（r103）"));
                        }
                    }
                    if let Some(b) = &d.impression {
                        let it = apply::vault_target(impression::IMPRESSION_FILE);
                        if validated_targets.contains(&it) {
                            notes.push(format!("記憶: {}", impression::note_of(b)));
                        }
                    }
                }
                self.after_ok(notes);
            }
            apply::Outcome::Aborted(_) => {
                // 案を作っている間に対象が変わった。失敗に数えず次の機会に作り直す
                self.job_due = true;
            }
            apply::Outcome::RolledBack(reason) | apply::Outcome::Failed(reason) => {
                notes.push(format!(
                    "記憶（版）: 要約を保存できない（{reason}）。会話は残した"
                ));
                self.fail_key(date, false);
            }
        }
    }

    pub(super) fn finish_period_versions(
        &mut self,
        week: bool,
        id: &str,
        sources: &[String],
        res: Result<String, String>,
        now: i64,
        notes: &mut Vec<String>,
    ) {
        let Some(versions) = self.versions.clone() else {
            return;
        };
        let started = self.run.take();
        let text = match res {
            Ok(t) => t,
            Err(e) => {
                if let Some(s) = started {
                    self.abort_started(&s, now, notes);
                }
                notes.push(format!("記憶: {id} を縮められない（{e}）。元は残した"));
                self.fail_key(id, true);
                return;
            }
        };
        if self.handle_stopped_before_commit(started.as_ref(), now, notes) {
            return;
        }
        let Some(started) = started else {
            notes.push(format!(
                "記憶（版）: 開始済みの回が無いため {id} を縮められない。元は残した"
            ));
            self.fail_key(id, true);
            return;
        };
        if has_date_label(&text) {
            // r68: 日付の付いた行を書いたのは、入力の続き（記録に無い日）を作ったしるし。保存せず元を残す
            self.abort_started(&started, now, notes);
            notes.push(format!(
                "記憶: {id} の要約に日付の行があった（記録に無い日を作ったかもしれない）。元は残した"
            ));
            self.fail_key(id, true);
            return;
        }
        // r68: 週・月の文の「今週」「今日」は、読む日から見るとどこか分からないので「その週」「その日」に
        let text = clip(&rebase_summary(&sanitize(&text), None), SUMMARY_CHARS);
        if text.is_empty() {
            self.abort_started(&started, now, notes);
            notes.push(format!("記憶: {id} の要約が空だった。元は残した"));
            self.gave_up.insert(id.to_string());
            self.job_due = true;
            return;
        }

        let period_kind = if week { "week" } else { "month" };
        let period_target = apply::summary_target(id);
        let mut planned = vec![apply::Planned {
            target: period_target.clone(),
            body: Some(Store::period_body(period_kind, id, &text, sources.len())),
        }];
        let removed_count = if week {
            let mut n = 0usize;
            for d in sources {
                let t = apply::summary_target(d);
                if started.stamps.get(&t).is_some_and(Option::is_some) {
                    n += 1;
                }
                planned.push(apply::Planned {
                    target: t,
                    body: None,
                });
            }
            n
        } else {
            0
        };

        let vault_root_owned = self.active_vault_root().map(Path::to_path_buf);
        let dropped_at = versions::format_at(now, self.offset_s);
        let validated = apply::validate_plan(
            &started.run,
            &self.today,
            &dropped_at,
            planned,
            &[],
            &|target| {
                let path = versions
                    .target_path(target, vault_root_owned.as_deref())
                    .ok()?;
                fs::read_to_string(&path).ok()
            },
        );
        notes.extend(validated.notes);
        if validated.planned.is_empty()
            || !validated.planned.iter().any(|p| p.target == period_target)
        {
            self.abort_started(&started, now, notes);
            notes.push(format!(
                "記憶（版）: 確かめで {id} の要約が外れたため保存できない。元は残した"
            ));
            self.fail_key(id, true);
            return;
        }

        let chars = text.chars().count();
        let mut counts = BTreeMap::new();
        counts.insert("sources".into(), sources.len() as u64);
        counts.insert("chars".into(), chars as u64);
        if week {
            counts.insert("removed".into(), removed_count as u64);
        }
        let plan = apply::CommitPlan {
            planned: validated.planned,
            archive_body: apply::archive_jsonl(&validated.archive),
            counts,
        };
        // ロックは start_rollup の入り口からここまで 1 回だけ持ち続けている（2 重取得しない）
        match apply::commit_run(
            &versions,
            vault_root_owned.as_deref(),
            &started,
            plan,
            now,
            self.offset_s,
            notes,
        ) {
            apply::Outcome::Applied => {
                self.store.audit(
                    if week { "rollup-week" } else { "rollup-month" },
                    &format!(
                        "id={id} sources={} removed={removed_count} chars={chars}",
                        sources.len()
                    ),
                );
                notes.push(if week {
                    format!("記憶: {id} を縮めた（{chars} 字、元 {removed_count} 件は消した）")
                } else {
                    format!(
                        "記憶: {id} を縮めた（{chars} 字、元の週 {} 件は残した）",
                        sources.len()
                    )
                });
                self.attempts.remove(id);
                self.failed_days.remove(id);
                self.after_ok(notes);
            }
            apply::Outcome::Aborted(_) => {
                // 案を作っている間に対象が変わった。失敗に数えず次の機会に作り直す
                self.job_due = true;
            }
            apply::Outcome::RolledBack(reason) | apply::Outcome::Failed(reason) => {
                notes.push(format!(
                    "記憶（版）: {id} を縮められない（{reason}）。元は残した"
                ));
                self.fail_key(id, true);
            }
        }
    }

    pub(super) fn finish_tidy_versions(
        &mut self,
        res: Result<String, String>,
        now: i64,
        notes: &mut Vec<String>,
    ) {
        let Some(versions) = self.versions.clone() else {
            return;
        };
        let started = self.run.take();
        let tidied = self.tidied.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Err(e) = res {
            if let Some(s) = started {
                self.abort_started(&s, now, notes);
            }
            notes.push(format!(
                "記憶: 覚え書きを見直せなかった（{e}）。1 時間あとにまた試す"
            ));
            self.tidy_at = now + 3600;
            if let Some((_, v)) = &self.dream {
                self.stamp = dream::notes_stamp(v);
            }
            self.load_head(notes);
            return;
        }
        if self.handle_stopped_before_commit(started.as_ref(), now, notes) {
            return;
        }
        let Some(started) = started else {
            notes.push(
                "記憶（版）: 開始済みの回が無いため覚え書きを保存できない。1 時間あとにまた試す"
                    .into(),
            );
            self.tidy_at = now + 3600;
            return;
        };

        let mut planned = Vec::new();
        let mut cuts = Vec::new();
        if let Some(t) = &tidied {
            for (rel, body) in &t.staged {
                let target = apply::vault_target(rel);
                if !started.stamps.contains_key(&target) {
                    self.abort_started(&started, now, notes);
                    notes.push(format!(
                        "記憶（版）: 開始時の印が無い対象（{target}）があったため覚え書きを保存できない。1 時間あとにまた試す"
                    ));
                    self.tidy_at = now + 3600;
                    return;
                }
                planned.push(apply::Planned {
                    target,
                    body: Some(body.clone()),
                });
            }
            if !t.cut_threads.is_empty() {
                cuts.push(apply::Cut {
                    list: "threads",
                    items: t.cut_threads.clone(),
                });
            }
        }
        let had_planned = !planned.is_empty();
        let vault_root_owned = self.active_vault_root().map(Path::to_path_buf);
        let dropped_at = versions::format_at(now, self.offset_s);
        let validated = apply::validate_plan(
            &started.run,
            &self.today,
            &dropped_at,
            planned,
            &cuts,
            &|target| {
                let path = versions
                    .target_path(target, vault_root_owned.as_deref())
                    .ok()?;
                fs::read_to_string(&path).ok()
            },
        );
        notes.extend(validated.notes);
        if had_planned && validated.planned.is_empty() {
            self.abort_started(&started, now, notes);
            notes.push(
                "記憶（版）: 確かめで対象がすべて外れたため覚え書きを保存できない。1 時間あとにまた試す"
                    .into(),
            );
            self.tidy_at = now + 3600;
            if let Some((_, v)) = &self.dream {
                self.stamp = dream::notes_stamp(v);
            }
            self.load_head(notes);
            return;
        }

        let mut counts = BTreeMap::new();
        if let Some(t) = &tidied {
            counts.insert("facts_before".into(), t.facts_before as u64);
            counts.insert("facts_after".into(), t.facts_after as u64);
            counts.insert("threads_dropped".into(), t.threads_dropped as u64);
            counts.insert("head_chars".into(), t.head_chars as u64);
        }
        if !validated.archive.is_empty() {
            counts.insert("archived".into(), validated.archive.len() as u64);
        }
        let plan = apply::CommitPlan {
            planned: validated.planned,
            archive_body: apply::archive_jsonl(&validated.archive),
            counts,
        };
        match apply::commit_run(
            &versions,
            vault_root_owned.as_deref(),
            &started,
            plan,
            now,
            self.offset_s,
            notes,
        ) {
            apply::Outcome::Applied => {
                if let Some(t) = tidied {
                    notes.push(format!(
                        "記憶: 覚え書きを見直した（あなたのこと {} → {} 件、続きの話を {} 件外した、頭の中 {} 字）",
                        t.facts_before, t.facts_after, t.threads_dropped, t.head_chars
                    ));
                }
                self.tidy_at = now + TIDY_EVERY_S;
                if let Some((_, v)) = &self.dream {
                    self.stamp = dream::notes_stamp(v);
                }
                self.load_head(notes);
            }
            apply::Outcome::Aborted(_) => {
                // 案を作っている間に対象が変わった。失敗に数えず次の機会に作り直す
                self.tidy_at = self.tidy_at.min(now);
                if let Some((_, v)) = &self.dream {
                    self.stamp = dream::notes_stamp(v);
                }
                self.load_head(notes);
            }
            apply::Outcome::RolledBack(reason) | apply::Outcome::Failed(reason) => {
                notes.push(format!(
                    "記憶（版）: 覚え書きを保存できない（{reason}）。1 時間あとにまた試す"
                ));
                self.tidy_at = now + 3600;
                if let Some((_, v)) = &self.dream {
                    self.stamp = dream::notes_stamp(v);
                }
                self.load_head(notes);
            }
        }
    }
}
