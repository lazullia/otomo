//! 記憶の見回り（`tick`）と、要約・読み直し・見直しの仕事を始める／終える手順（版の層なしの書き込み）。
//! 版の層を使うときの書き込みは `commit.rs`。

use super::*;

impl Memory {
    /// 毎回の見回り。`idle` は返事を考えていない・話していない・聞いていないとき。要約の頼みは idle のときだけ始める
    pub fn tick(&mut self, idle: bool, notes: &mut Vec<String>) {
        self.tick_with(idle, !idle, notes);
    }

    /// r63: `tick` に、LLM の枠が要るか（`need_llm`。返事を考えている・話しながら続きを受け取っている）を分けて渡す形。
    /// 走っている要約の頼みは `need_llm` のときだけやめさせる（話しかけの途中・聞き取りの間に終わる要約は待つ）
    pub fn tick_with(&mut self, idle: bool, need_llm: bool, notes: &mut Vec<String>) {
        self.tick_at(unix_now(), idle, need_llm, notes);
    }

    pub(super) fn tick_at(
        &mut self,
        now: i64,
        idle: bool,
        need_llm: bool,
        notes: &mut Vec<String>,
    ) {
        if !self.enabled {
            return;
        }
        if !idle {
            self.last_busy = now;
        }
        if now - self.last_beat >= BEAT_S {
            self.last_beat = now;
            self.store.beat(now);
            let mut tried_lock_pass = false;
            if let Some(n) = self.notes.as_mut() {
                if n.refresh() {
                    notes.push(format!("記憶: 調べものメモ {} 件", n.len()));
                }
            }
            // r102: オーナーが保管庫を書き換えたら、頭の中はその場で読み直し、覚え書きは空いた時間に見直す
            if self.job.is_none() {
                if let Some((_, v)) = &self.dream {
                    let st = dream::notes_stamp(v);
                    if st != self.stamp {
                        self.stamp = st;
                        self.tidy_at = self.tidy_at.min(now);
                        notes.push(
                            "記憶: 保管庫の覚え書きが書き換えられた（空いた時間に見直す）".into(),
                        );
                        self.load_head(notes);
                    } else if v.impression_on()
                        && impression::stamp(&v.read(impression::IMPRESSION_FILE))
                            != self.impression_stamp
                    {
                        // 印象は見直しの材料にしないので、読み直すだけ
                        self.load_head(notes);
                    }
                }
            }
            if self.fixed_today.is_none() {
                let d = date_of(now, self.offset_s);
                if d != self.today {
                    self.today = d;
                    if let Some(t) = self.reflect.as_mut() {
                        t.reset();
                    }
                    self.refresh_temper(notes);
                    self.attempts.clear();
                    self.gave_up.clear();
                    if self.versions.is_some() {
                        self.pending_work = Some(PendingWork::DayChange);
                        if self.job.is_none() {
                            tried_lock_pass = true;
                            if self.lock_pass(None, now, notes) {
                                self.lock_retry_at = 0;
                            } else {
                                self.lock_retry_at = now + BEAT_S;
                            }
                        }
                        notes.push(format!("記憶: 日替わり（{}）", self.today));
                    } else {
                        self.expire(notes);
                        self.cleanup(now, notes);
                        self.reload(notes);
                        self.load_head(notes);
                        self.inject_pending = self.current.is_some();
                        self.job_due =
                            !self.store.pending_days(&self.today).is_empty() || self.rollup;
                        notes.push(format!("記憶: 日替わり（{}）", self.today));
                    }
                }
            }
            if self.versions.is_some()
                && !tried_lock_pass
                && self.job.is_none()
                && !self.recovery_impossible
                && (!self.recovered || self.pending_work.is_some())
            {
                if self.lock_pass(None, now, notes) {
                    self.lock_retry_at = 0;
                } else {
                    self.lock_retry_at = now + BEAT_S;
                }
            }
        }
        // r63: LLM の枠が要るときは、走っている要約の頼みをやめさせる。やめたあとの待ちの途中なら、待っていない間は頼み直しを先へ延ばす
        if need_llm && self.job.is_some() && !self.stop.swap(true, Ordering::SeqCst) {
            self.resume_at = now + self.resume_wait_s;
            notes.push("記憶: 返事に LLM が要るので要約の頼みをやめさせた（枠を空ける）".into());
        } else if !idle && self.resume_at > now {
            self.resume_at = now + self.resume_wait_s;
        }
        if let Some(g) = &mut self.guard {
            if self.job.is_some() {
                let gnow = g.now();
                if let Some(b) = g.stop_block(gnow) {
                    if !self.stop.swap(true, Ordering::SeqCst) {
                        self.resume_at = now + self.resume_wait_s;
                        notes.push(format!(
                            "記憶: {}のため要約の頼みをやめさせた（--memory-guard）",
                            b.label()
                        ));
                    }
                }
            }
        }
        // 頼みの結果
        if let Some((kind, rx)) = &self.job {
            match rx.try_recv() {
                Ok(Err(e)) if e == crate::llm_stream::STREAM_STOPPED => {
                    // やめたのは失敗に数えない。続けて待っている間が `resume_wait_s` たったら同じものを頼み直す
                    self.job = None;
                    if let Some(j) = self.job_thread.take() {
                        let _ = j.join();
                    }
                    self.abort_active_run(now, notes);
                    self.held_lock = None;
                    self.job_due = true;
                    notes.push(format!(
                        "記憶: 要約の頼みを途中でやめた。会話・元は残し、{} 秒続けて待っていたら頼み直す",
                        self.resume_wait_s
                    ));
                }
                Ok(res) => {
                    let kind = kind.clone();
                    self.job = None;
                    // 空の日（頼んでいない）でなければ、llama-server は要約の頼みを受けた
                    self.rewarm |= !matches!(kind, Kind::Daily { turns: 0, .. });
                    if let Some(j) = self.job_thread.take() {
                        let _ = j.join();
                    }
                    self.finish_kind(kind, res, now, notes);
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.job = None;
                    self.abort_active_run(now, notes);
                    self.held_lock = None;
                    self.job_due = false;
                    notes.push("記憶: 要約の頼みが途中で止まった。会話は残した".into());
                }
                Err(_) => {}
            }
            return;
        }
        let want_job = self.job_due && idle && now >= self.resume_at;
        let want_tidy = !self.job_due
            && idle
            && self.dream.is_some()
            && now >= self.tidy_at
            && now - self.last_busy >= TIDY_IDLE_S
            && now >= self.resume_at;
        if want_job || want_tidy {
            // 見張り（`--memory-guard`）は版の層のロックを取る前に確かめる（控えるときはロックを取らない）
            if let Some(g) = &mut self.guard {
                let gnow = g.now();
                let block = g.start_block(gnow);
                if let Some(line) = g.note_change(block) {
                    notes.push(line);
                }
                if block.is_some() {
                    return;
                }
            }
            if self.versions.is_some() {
                if now >= self.lock_retry_at {
                    if !self.lock_pass(Some(LockCaller::ChooseJob), now, notes) {
                        self.lock_retry_at = now + BEAT_S;
                    } else {
                        self.lock_retry_at = 0;
                    }
                }
            } else if want_job {
                self.start_job(now, notes);
            } else {
                self.start_tidy(now, notes);
            }
        }
    }

    pub(super) fn start_job(&mut self, now: i64, notes: &mut Vec<String>) {
        let Some(kind) = self.next_kind() else {
            self.job_due = false;
            return;
        };
        match kind {
            Kind::Daily { date, .. } => self.start_daily(date, now, notes),
            Kind::Week { id, sources } => self.start_rollup(true, id, sources, now, notes),
            Kind::Month { id, sources } => self.start_rollup(false, id, sources, now, notes),
            Kind::Tidy => self.start_tidy(now, notes),
        }
    }

    pub(super) fn next_kind(&self) -> Option<Kind> {
        if let Some(date) = self
            .store
            .pending_days(&self.today)
            .into_iter()
            .find(|d| !self.gave_up.contains(d))
        {
            return Some(Kind::Daily {
                date,
                turns: 0,
                ext: None,
            });
        }
        if !self.rollup {
            return None;
        }
        if let Some(k) = self.next_week() {
            return Some(k);
        }
        self.next_month()
    }

    pub(super) fn next_week(&self) -> Option<Kind> {
        let today_n = day_number(&self.today)?;
        let mut ids: Vec<String> = self
            .store
            .dates_in("summary", "json")
            .into_iter()
            .filter_map(|d| iso_week(&d))
            .collect();
        ids.sort();
        ids.dedup();
        for id in ids {
            if self.gave_up.contains(&id) {
                continue;
            }
            let sun = week_sunday(&id)?;
            if sun >= today_n {
                continue;
            }
            if self
                .store
                .pending_days(&self.today)
                .iter()
                .any(|d| iso_week(d).as_deref() == Some(id.as_str()))
            {
                continue;
            }
            if let Some(month) = week_month(&id) {
                if self.store.read_month(&month).ok().flatten().is_some() {
                    continue;
                }
            }
            if self.store.read_week(&id).ok().flatten().is_some() {
                continue;
            }
            let sources = self.store.summaries_in_week(&id);
            if sources.is_empty() {
                continue;
            }
            return Some(Kind::Week { id, sources });
        }
        None
    }

    pub(super) fn next_month(&self) -> Option<Kind> {
        let mut months: Vec<String> = self
            .store
            .week_ids()
            .iter()
            .filter_map(|w| week_month(w))
            .collect();
        months.sort();
        months.dedup();
        for id in months {
            if self.gave_up.contains(&id) || self.store.read_month(&id).ok().flatten().is_some() {
                continue;
            }
            let sun = month_last_sunday(&id)?;
            let today_n = day_number(&self.today)?;
            if today_n <= sun || self.month_blocked(&id) {
                continue;
            }
            let sources: Vec<String> = self
                .store
                .week_ids()
                .into_iter()
                .filter(|w| week_month(w).as_deref() == Some(id.as_str()))
                .collect();
            if sources.is_empty() {
                continue;
            }
            return Some(Kind::Month { id, sources });
        }
        None
    }

    pub(super) fn month_blocked(&self, month: &str) -> bool {
        let mut dates = self.store.dates_in("summary", "json");
        dates.extend(self.store.pending_days(&self.today));
        dates
            .into_iter()
            .any(|d| iso_week(&d).and_then(|w| week_month(&w)).as_deref() == Some(month))
    }

    pub(super) fn start_daily(&mut self, date: String, now: i64, notes: &mut Vec<String>) {
        let turns = match self.store.read_turns(&date) {
            Ok(t) => t,
            Err(e) => {
                self.job_due = false;
                notes.push(format!("記憶: {date} の会話を読めない（{e}）"));
                return;
            }
        };
        if !turns.is_empty() && self.dream.is_none() && self.summarizer.is_none() {
            self.job_due = false;
            notes.push("記憶: 要約を頼む先が無い（--no-llm）。会話は残した".into());
            return;
        }
        if let Some(versions) = self.versions.clone() {
            let mut candidates = vec![apply::summary_target(&date)];
            if self.dream.is_some() {
                candidates.push(apply::vault_target(dream::FACTS_FILE));
                candidates.push(apply::vault_target(dream::THREADS_FILE));
                candidates.push(apply::vault_target(dream::HEAD_FILE));
                candidates.push(apply::vault_target(&format!(
                    "{}/{date}.md",
                    dream::DIARY_DIR
                )));
                if let Some(week_rel) = dream::week_note_file(&date) {
                    candidates.push(apply::vault_target(&week_rel));
                }
                if self.dream.as_ref().is_some_and(|(_, v)| v.impression_on()) {
                    candidates.push(apply::vault_target(impression::IMPRESSION_FILE));
                }
            }
            match apply::start_run(
                &versions,
                self.active_vault_root(),
                "dream",
                None,
                &candidates,
                now,
                self.offset_s,
            ) {
                Ok(started) => self.run = Some(started),
                Err(e) => {
                    notes.push(format!("記憶（版）: 整理を始められない（{e}）"));
                    self.resume_at = now + RESUME_WAIT_S * 3;
                    return;
                }
            }
        }
        let ext = ext_sentence(&self.store.read_ext(&date));
        let (tx, rx) = channel();
        if turns.is_empty() {
            if self.versions.is_some() {
                self.stop.store(false, Ordering::SeqCst);
            }
            let _ = tx.send(Ok(String::new()));
        } else if let Some((ask, vault)) = self.dream.clone() {
            // r102: 読み直して保管庫に書き、要約（今までの日次の要約として残す）を返す
            let vault = if self.versions.is_some() {
                let _ = self.dreamt.lock().unwrap_or_else(|e| e.into_inner()).take();
                vault.staging()
            } else {
                vault
            };
            self.stop.store(false, Ordering::SeqCst);
            let stop = self.stop.clone();
            let out = self.dreamt.clone();
            let d = date.clone();
            let t = turns.clone();
            let sig = self
                .reflect
                .as_ref()
                .and_then(|_| dream::week_note_id(&date))
                .and_then(|w| reflect::week_section(&self.store, &w));
            self.job_thread = Some(std::thread::spawn(move || {
                let r = dream::dream(&ask, &vault, &d, &t, sig.as_deref(), &stop).map(|x| {
                    let s = x.summary.clone();
                    *out.lock().unwrap() = Some(x);
                    s
                });
                let _ = tx.send(r);
            }));
            notes.push(format!(
                "記憶: {date} の会話を読み直し始めた（会話 {} 件。待っている間だけ）",
                turns.len()
            ));
        } else if !self.spawn(SUMMARY_PROMPT, summary_input(&turns), tx) {
            self.abort_active_run(now, notes);
            self.job_due = false;
            notes.push("記憶: 要約を頼む先が無い（--no-llm）。会話は残した".into());
            return;
        } else {
            notes.push(format!(
                "記憶: {date} の要約を頼んだ（会話 {} 件。待っている間だけ）",
                turns.len()
            ));
        }
        self.job = Some((
            Kind::Daily {
                date,
                turns: turns.len(),
                ext,
            },
            rx,
        ));
    }

    /// r102: 空いた時間の見直しを始める
    pub(super) fn start_tidy(&mut self, now: i64, notes: &mut Vec<String>) {
        let Some((ask, vault)) = self.dream.clone() else {
            return;
        };
        let vault = if let Some(versions) = self.versions.clone() {
            let candidates = vec![
                apply::vault_target(dream::FACTS_FILE),
                apply::vault_target(dream::THREADS_FILE),
                apply::vault_target(dream::HEAD_FILE),
            ];
            match apply::start_run(
                &versions,
                self.active_vault_root(),
                "tidy",
                None,
                &candidates,
                now,
                self.offset_s,
            ) {
                Ok(started) => self.run = Some(started),
                Err(e) => {
                    notes.push(format!("記憶（版）: 整理を始められない（{e}）"));
                    self.resume_at = now + RESUME_WAIT_S * 3;
                    return;
                }
            }
            let _ = self.tidied.lock().unwrap_or_else(|e| e.into_inner()).take();
            vault.staging()
        } else {
            vault
        };
        let (tx, rx) = channel();
        self.stop.store(false, Ordering::SeqCst);
        let stop = self.stop.clone();
        let out = self.tidied.clone();
        let today = self.today.clone();
        self.job_thread = Some(std::thread::spawn(move || {
            let r = dream::tidy(&ask, &vault, &today, &stop).map(|x| {
                *out.lock().unwrap() = Some(x);
                String::new()
            });
            let _ = tx.send(r);
        }));
        notes.push("記憶: 空いた時間なので、保管庫の覚え書きを見直し始めた".into());
        self.job = Some((Kind::Tidy, rx));
    }

    pub(super) fn start_rollup(
        &mut self,
        week: bool,
        id: String,
        sources: Vec<String>,
        now: i64,
        notes: &mut Vec<String>,
    ) {
        let rows = if week {
            self.rows_from_dailies(&sources)
        } else {
            self.rows_from_weeks(&sources)
        };
        let included: Vec<String> = rows.iter().map(|(k, _)| k.clone()).collect();
        if included.is_empty() {
            self.gave_up.insert(id);
            self.job_due = true;
            return;
        }
        if self.summarizer.is_none() {
            self.job_due = false;
            notes.push("記憶: 要約を頼む先が無い（--no-llm）。元は残した".into());
            return;
        }
        if let Some(versions) = self.versions.clone() {
            let mut candidates = vec![apply::summary_target(&id)];
            if week {
                candidates.extend(included.iter().map(|d| apply::summary_target(d)));
            }
            let run_kind = if week { "rollup-week" } else { "rollup-month" };
            match apply::start_run(
                &versions,
                self.active_vault_root(),
                run_kind,
                None,
                &candidates,
                now,
                self.offset_s,
            ) {
                Ok(started) => self.run = Some(started),
                Err(e) => {
                    notes.push(format!("記憶（版）: 整理を始められない（{e}）"));
                    self.resume_at = now + RESUME_WAIT_S * 3;
                    return;
                }
            }
        }
        let input = rollup_input(&rows);
        let (tx, rx) = channel();
        if !self.spawn(ROLLUP_PROMPT, input, tx) {
            self.abort_active_run(now, notes);
            self.job_due = false;
            notes.push("記憶: 要約を頼む先が無い（--no-llm）。元は残した".into());
            return;
        }
        let n = included.len();
        notes.push(format!(
            "記憶: {id} を縮めるよう頼んだ（元 {n} 件。待っている間だけ）"
        ));
        let kind = if week {
            Kind::Week {
                id,
                sources: included,
            }
        } else {
            Kind::Month {
                id,
                sources: included,
            }
        };
        self.job = Some((kind, rx));
    }

    pub(super) fn rows_from_dailies(&self, dates: &[String]) -> Vec<(String, String)> {
        let mut dates = dates.to_vec();
        dates.sort();
        let mut rows = Vec::new();
        for d in dates {
            if let Ok(Some(s)) = self.store.read_summary(&d) {
                let mut text = rebase_summary(&s.text, None);
                if let Some(e) = s.ext {
                    if !e.is_empty() {
                        text.push(' ');
                        text.push_str(&e);
                    }
                }
                rows.push((d, text));
            }
        }
        rows
    }

    pub(super) fn rows_from_weeks(&self, ids: &[String]) -> Vec<(String, String)> {
        let mut ids = ids.to_vec();
        ids.sort();
        let mut rows = Vec::new();
        for id in ids {
            if let Ok(Some(t)) = self.store.read_week(&id) {
                rows.push((id, t));
            }
        }
        rows
    }

    pub(super) fn spawn(
        &mut self,
        prompt: &str,
        input: String,
        tx: std::sync::mpsc::Sender<Result<String, String>>,
    ) -> bool {
        let Some(f) = self.summarizer.clone() else {
            return false;
        };
        let prompt = prompt.to_string();
        self.stop.store(false, Ordering::SeqCst);
        let stop = self.stop.clone();
        self.job_thread = Some(std::thread::spawn(move || {
            let _ = tx.send(f(&prompt, &input, &stop));
        }));
        true
    }

    pub(super) fn finish_kind(
        &mut self,
        kind: Kind,
        res: Result<String, String>,
        now: i64,
        notes: &mut Vec<String>,
    ) {
        // r68: 要約の頼みには文法も logit_bias も無いので、中国語の文が返ることがある（月に縮めたとき 9 回に 1 回、全部中国語）。
        // その文は残さない。全部落ちたら頼みの失敗と同じに扱い、元を残してやり直す
        let res = res.and_then(|t| {
            let (kept, dropped) = japanese_sentences(&t);
            if dropped == 0 {
                Ok(t)
            } else if kept.trim().is_empty() {
                Err("要約が日本語でなかった".into())
            } else {
                notes.push(format!("記憶: 要約から日本語でない文を {dropped} つ落とした"));
                Ok(kept)
            }
        });
        if self.versions.is_some() {
            match kind {
                Kind::Daily { date, turns, ext } => {
                    self.finish_daily_versions(&date, turns, ext, res, now, notes)
                }
                Kind::Week { id, sources } => {
                    self.finish_period_versions(true, &id, &sources, res, now, notes)
                }
                Kind::Month { id, sources } => {
                    self.finish_period_versions(false, &id, &sources, res, now, notes)
                }
                Kind::Tidy => self.finish_tidy_versions(res, now, notes),
            }
            // どの経路で終わっても、実行中の回と版の層の排他ロックをここで手放す
            self.run = None;
            self.held_lock = None;
            return;
        }
        match kind {
            Kind::Daily { date, turns, ext } => self.finish_daily(&date, turns, ext, res, notes),
            Kind::Week { id, sources } => self.finish_period(true, &id, &sources, res, notes),
            Kind::Month { id, sources } => self.finish_period(false, &id, &sources, res, notes),
            Kind::Tidy => {
                let now = unix_now();
                match res {
                    Ok(_) => {
                        if let Some(t) = self.tidied.lock().unwrap().take() {
                            notes.push(format!(
                                "記憶: 覚え書きを見直した（あなたのこと {} → {} 件、続きの話を {} 件外した、頭の中 {} 字）",
                                t.facts_before, t.facts_after, t.threads_dropped, t.head_chars
                            ));
                        }
                        self.tidy_at = now + TIDY_EVERY_S;
                    }
                    Err(e) => {
                        notes.push(format!(
                            "記憶: 覚え書きを見直せなかった（{e}）。1 時間あとにまた試す"
                        ));
                        self.tidy_at = now + 3600;
                    }
                }
                if let Some((_, v)) = &self.dream {
                    self.stamp = dream::notes_stamp(v);
                }
                self.load_head(notes);
            }
        }
    }

    pub(super) fn note_daily_failure(&self, date: &str, err: &str, notes: &mut Vec<String>) {
        if self.rollup {
            let n = self.attempts.get(date).copied().unwrap_or(0);
            if n >= 1 {
                notes.push(format!(
                    "記憶: 要約の頼みが失敗した（{err}）。{date} の再試行も失敗した。会話は最大 {STM_KEEP_DAYS} 日残す"
                ));
            } else {
                notes.push(format!(
                    "記憶: 要約の頼みが失敗した（{err}）。{date} は待ちのあいだにもう 1 回だけ頼む。会話は残す"
                ));
            }
        } else {
            notes.push(format!(
                "記憶: 要約の頼みが失敗した（{err}）。会話は残し、次の起動・日替わりでもう一度（{STM_KEEP_DAYS} 日を超えたら消す）"
            ));
        }
    }

    pub(super) fn finish_daily(
        &mut self,
        date: &str,
        turns: usize,
        ext: Option<String>,
        res: Result<String, String>,
        notes: &mut Vec<String>,
    ) {
        match res {
            Ok(text) => {
                let text = clip(&sanitize(&text), SUMMARY_CHARS);
                let s = Summary {
                    date: date.to_string(),
                    text,
                    turns,
                    ext,
                };
                match self.store.save_summary(&s) {
                    Ok(()) => {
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
                            self.tidy_at = unix_now() + TIDY_EVERY_S;
                        }
                        if let Some(d) = self.dreamt.lock().unwrap().take() {
                            notes.push(format!(
                                "記憶: {date} を読み直した（日記 {} 字、分かったこと +{}、続きの話 +{}・済んだ {}、頭の中 {} 字）",
                                d.diary_chars, d.facts_added, d.threads_added, d.threads_closed, d.head_chars
                            ));
                            if let Some(w) = d.week {
                                notes.push(format!("記憶: 週のふりかえり {w} を書いた（r103）"));
                            }
                            if let Some(b) = &d.impression {
                                notes.push(format!("記憶: {}", impression::note_of(b)));
                            }
                        }
                        self.after_ok(notes);
                    }
                    Err(e) => {
                        notes.push(format!("記憶: 要約を保存できない（{e}）。会話は残した"));
                        self.fail_key(date, false);
                    }
                }
            }
            Err(e) => {
                self.note_daily_failure(date, &e, notes);
                self.fail_key(date, false);
            }
        }
    }

    pub(super) fn finish_period(
        &mut self,
        week: bool,
        id: &str,
        sources: &[String],
        res: Result<String, String>,
        notes: &mut Vec<String>,
    ) {
        let saved = match res {
            Ok(text) if has_date_label(&text) => {
                // r68: 日付の付いた行を書いたのは、入力の続き（記録に無い日）を作ったしるし。保存せず元を残す
                notes.push(format!(
                    "記憶: {id} の要約に日付の行があった（記録に無い日を作ったかもしれない）。元は残した"
                ));
                self.fail_key(id, true);
                return;
            }
            Ok(text) => {
                // r68: 週・月の文の「今週」「今日」は、読む日から見るとどこか分からないので「その週」「その日」に
                let text = clip(&rebase_summary(&sanitize(&text), None), SUMMARY_CHARS);
                if text.is_empty() {
                    notes.push(format!("記憶: {id} の要約が空だった。元は残した"));
                    self.gave_up.insert(id.to_string());
                    self.job_due = true;
                    return;
                }
                let saved: Result<(), String> = if week {
                    self.store.save_week(id, &text, sources.len())
                } else {
                    self.store.save_month(id, &text, sources.len())
                };
                if let Ok(()) = saved {
                    // r69: 月にまとめても週は消さない（120 字の月には 25 日分のうち 5 日分ほどしか残らないため）
                    let n: usize = if week {
                        sources.iter().map(|d| self.store.remove_summary(d)).sum()
                    } else {
                        0
                    };
                    let chars = text.chars().count();
                    self.store.audit(
                        if week { "rollup-week" } else { "rollup-month" },
                        &format!("id={id} sources={} removed={n} chars={chars}", sources.len()),
                    );
                    notes.push(if week {
                        format!("記憶: {id} を縮めた（{chars} 字、元 {n} 件は消した）")
                    } else {
                        format!(
                            "記憶: {id} を縮めた（{chars} 字、元の週 {} 件は残した）",
                            sources.len()
                        )
                    });
                    self.attempts.remove(id);
                    self.failed_days.remove(id);
                    self.after_ok(notes);
                    return;
                }
                saved
            }
            Err(e) => Err(e),
        };
        if let Err(e) = saved {
            notes.push(format!("記憶: {id} を縮められない（{e}）。元は残した"));
            self.fail_key(id, true);
        }
    }

    pub(super) fn after_ok(&mut self, notes: &mut Vec<String>) {
        self.reload(notes);
        self.load_head(notes);
        self.inject_pending = self.current.is_some();
        self.job_due = !self.store.pending_days(&self.today).is_empty() || self.rollup;
    }

    /// 失敗。段階 1 はその機会を止める。段階 2 は同じ id をもう 1 回だけ試し、それでもだめなら飛ばす
    pub(super) fn fail_key(&mut self, key: &str, always_continue: bool) {
        self.failed_days.insert(key.to_string());
        if !self.rollup && !always_continue {
            self.job_due = false;
            return;
        }
        let n = {
            let e = self.attempts.entry(key.to_string()).or_insert(0);
            *e += 1;
            *e
        };
        if n < 2 {
            self.job_due = true;
        } else {
            self.gave_up.insert(key.to_string());
            self.job_due = true;
        }
    }
}
