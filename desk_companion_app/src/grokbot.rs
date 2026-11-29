//! r109: Grok Bot のまとめ（`--grokbot-digest`、既定オフ）。
//!
//! Grok Bot（別の場所で動く AI アシスタント）が、置き場のフォルダ（既定 `$DC_TRIAL/grokbot-inbox/`）に
//! `grokbot-YYYY-MM-DD*.jsonl`（1 行 1 件）か `grokbot-YYYY-MM-DD*.json`（配列か `{"items": [...]}`）を置く。
//! 本体はそれを自分で読み（bridge は使わない。`--morning-agenda` と同じ形）、
//!
//! - 朝の一言（ha-bridge の `morning`）: `importance: high` の話題だけを、題名で `MORNING_MAX` 件まで。
//!   LLM の言い方の後ろに決めた一文で足す（置き場の文を LLM の頼みに入れない）
//! - ラジオの一言（r55 `--radio-briefing`）: まだ話していない残り（normal と、朝の上限からあふれた high）の要約を
//!   `RADIO_MAX` 件まで（1 件 `RADIO_ITEM_CHARS` 字まで）。それより多ければ「ほかにN件」とだけ言う
//!
//! - 1 件は 1 度だけ話す（話した印は状態ファイルに、話題の指紋だけで持つ。0600）。朝の一言・ラジオの一言を
//!   M・割り込みで止めても、話し始めに印を付けたものは言い直さない
//! - 置き場から読む文は信用しない: 制御文字・URL を落とし（`inbox::clean`）、長さを絞る。url は読み上げない
//! - 使える日付は今日と昨日（地域の日付）。それより古い・未来の話題は話さない。ファイル名の日付が未来のファイルは読まない
//! - 話し終えた（全部に印が付いた）ファイルは `processed/` へ、1 件も読めないファイルは `rejected/` へ移す（どちらも 0700）
//! - 記憶には種類（「まとめの話題」）と件数だけ（run.rs が `count_event("grokbot")`）。記録の本文は `--log-text` のときだけ
//! - 時刻は呼ぶ側が渡す（UNIX 秒）。確かめ用の時計がそのまま効く
use std::collections::HashSet;
use std::io::Read;
use std::path::{Path, PathBuf};

/// 一度に見るファイルの数（名前の順）
pub const MAX_FILES: usize = 16;
/// 1 ファイルの大きさの上限（これより大きいものは読まずに rejected へ）
pub const MAX_FILE_BYTES: u64 = 256 * 1024;
/// 1 行の長さの上限（バイト）
pub const MAX_LINE: usize = 4096;
/// 1 ファイルから読む件数の上限
pub const MAX_ITEMS_PER_FILE: usize = 50;
/// 読んだときに残す字数（題名・要約・出どころ）
pub const TITLE_CHARS: usize = 40;
pub const SUMMARY_CHARS: usize = 200;
pub const SOURCE_CHARS: usize = 16;
/// 朝の一言に添える件数・1 件の題名の字数・添える文全体の字数
pub const MORNING_MAX: usize = 3;
pub const MORNING_TITLE_CHARS: usize = 24;
pub const MORNING_MAX_CHARS: usize = 100;
/// ラジオで読む件数と 1 件の字数
pub const RADIO_MAX: usize = 4;
pub const RADIO_ITEM_CHARS: usize = 80;
/// 今日から何日前までの話題を使うか（1 = 昨日まで）
pub const KEEP_DAYS: i64 = 1;
/// 話した印を残す日数（これより古い印は消す）
pub const USED_KEEP_DAYS: i64 = 4;
/// 書き換えてからこの秒数のうちのファイルは読まない（書き込みの途中を避ける。rename の約束の念のため）
pub const SETTLE_S: u64 = 5;
pub const PROCESSED: &str = "processed";
pub const REJECTED: &str = "rejected";
/// 朝の一言・ラジオの頭の言い方（声で読みやすいようカタカナ）
pub const MORNING_HEAD: &str = "グロックボットから気になる話題。";
/// r127: ラジオは朝の一言のすぐ後に続ける（今日まだ話していなければ）
pub const MORNING_RADIO_LATER: &str = "ほかの話題は、このあとのラジオでね。";
pub const RADIO_HEAD: &str = "グロックボットのまとめ。";

/// 1 件の話題（読んで絞ったあと）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    /// 指紋（日付・出どころ・題名・要約から。話した印に使う）
    pub id: String,
    pub date: String,
    pub day: i64,
    pub source: String,
    pub title: String,
    pub summary: String,
    pub high: bool,
    /// url があった（読み上げない。数えるだけ）
    pub has_url: bool,
}

fn fnv(s: &str) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in s.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{h:016x}")
}

/// URL らしい所（http://・https://・www. から空白か ASCII でない字まで）を落とす
fn strip_urls(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    loop {
        let lower = rest.to_ascii_lowercase();
        let at = ["http://", "https://", "www."]
            .iter()
            .filter_map(|p| lower.find(p))
            .min();
        let Some(i) = at else {
            out.push_str(rest);
            return out;
        };
        out.push_str(&rest[..i]);
        out.push(' ');
        let tail = &rest[i..];
        let end = tail
            .char_indices()
            .find(|(_, c)| !c.is_ascii_graphic())
            .map(|(j, _)| j)
            .unwrap_or(tail.len());
        rest = &tail[end..];
    }
}

/// 置き場から読んだ文を絞る（URL・制御文字・読めない字を落とし、`n` 字まで）
pub fn clean_text(s: &str, n: usize) -> String {
    crate::inbox::clean(&strip_urls(s), n)
}

fn str_field<'a>(v: &'a serde_json::Value, k: &str) -> Option<&'a str> {
    v.get(k).and_then(|x| x.as_str())
}

/// 1 件を読む（JSON のオブジェクト）。必須は date（YYYY-MM-DD）と title。
pub fn parse_item(v: &serde_json::Value) -> Result<Item, &'static str> {
    if !v.is_object() {
        return Err("オブジェクトでない");
    }
    let date = str_field(v, "date").unwrap_or("").trim().to_string();
    let day = crate::memory::day_number(&date).ok_or("date が YYYY-MM-DD でない")?;
    let title = clean_text(str_field(v, "title").unwrap_or(""), TITLE_CHARS);
    let title = title.trim_end_matches(['。', '.']).trim().to_string();
    if title.chars().count() < 2 {
        return Err("title が無い（使える字が無い）");
    }
    let source = clean_text(str_field(v, "source").unwrap_or(""), SOURCE_CHARS);
    let summary = clean_text(str_field(v, "summary").unwrap_or(""), SUMMARY_CHARS);
    let high = match str_field(v, "importance").map(str::trim) {
        Some("high") => true,
        None | Some("normal") | Some("") => false,
        Some(_) => return Err("importance が high・normal のどちらでもない"),
    };
    let has_url = str_field(v, "url").is_some_and(|u| !u.trim().is_empty());
    let id = fnv(&format!("{date}\u{1f}{source}\u{1f}{title}\u{1f}{summary}"));
    Ok(Item {
        id,
        date,
        day,
        source,
        title,
        summary,
        high,
        has_url,
    })
}

/// ファイルの中身を読む。`.jsonl` は 1 行 1 件、`.json` は配列か `{"items": [...]}`。
/// 戻り値は（読めた話題, 読めなかった行・要素の数）。中身全体が読めなければ Err
pub fn parse_text(jsonl: bool, text: &str) -> Result<(Vec<Item>, usize), &'static str> {
    let mut items = Vec::new();
    let mut bad = 0;
    let mut push = |r: Result<Item, &'static str>, items: &mut Vec<Item>| match r {
        Ok(it) if items.len() < MAX_ITEMS_PER_FILE => items.push(it),
        Ok(_) => bad += 1,
        Err(_) => bad += 1,
    };
    if jsonl {
        for l in text.lines() {
            let l = l.trim();
            if l.is_empty() {
                continue;
            }
            if l.len() > MAX_LINE {
                push(Err("1 行が長すぎる"), &mut items);
                continue;
            }
            match serde_json::from_str::<serde_json::Value>(l) {
                Ok(v) => push(parse_item(&v), &mut items),
                Err(_) => push(Err("JSON として読めない"), &mut items),
            }
        }
    } else {
        let v: serde_json::Value = serde_json::from_str(text).map_err(|_| "JSON として読めない")?;
        let arr = match &v {
            serde_json::Value::Array(a) => a,
            serde_json::Value::Object(o) => match o.get("items") {
                Some(serde_json::Value::Array(a)) => a,
                _ => return Err("配列でも items の配列でもない"),
            },
            _ => return Err("配列でも items の配列でもない"),
        };
        for e in arr {
            push(parse_item(e), &mut items);
        }
    }
    Ok((items, bad))
}

/// 置き場のファイル名の決まり（`grokbot-YYYY-MM-DD*.jsonl` / `.json`）。合えば（日付の番号, jsonl か）
pub fn file_date(name: &str) -> Option<(i64, bool)> {
    let rest = name.strip_prefix("grokbot-")?;
    let jsonl = if name.ends_with(".jsonl") {
        true
    } else if name.ends_with(".json") {
        false
    } else {
        return None;
    };
    let d = crate::memory::day_number(rest.get(..10)?)?;
    Some((d, jsonl))
}

/// 話した印（状態ファイル）。中身は日付と指紋だけで、題名・要約・url は書かない
#[derive(Debug, Clone, Default, PartialEq)]
struct State {
    /// 朝の一言に添えた（添えるか見た）日
    morning: Option<String>,
    /// (印を付けた日, 指紋)
    used: Vec<(String, String)>,
}

impl State {
    fn parse(body: &str) -> Self {
        let mut s = Self::default();
        for l in body.lines() {
            let f: Vec<&str> = l.split('\t').collect();
            match f.as_slice() {
                ["morning", d] if crate::memory::day_number(d).is_some() => {
                    s.morning = Some(d.to_string())
                }
                ["used", d, id]
                    if crate::memory::day_number(d).is_some()
                        && id.len() == 16
                        && id.chars().all(|c| c.is_ascii_hexdigit()) =>
                {
                    s.used.push((d.to_string(), id.to_string()))
                }
                _ => {}
            }
        }
        s
    }
    fn body(&self) -> String {
        let mut s = String::new();
        if let Some(d) = &self.morning {
            s.push_str(&format!("morning\t{d}\n"));
        }
        for (d, id) in &self.used {
            s.push_str(&format!("used\t{d}\t{id}\n"));
        }
        s
    }
    fn is_used(&self, id: &str) -> bool {
        self.used.iter().any(|(_, u)| u == id)
    }
}

#[derive(Debug, Clone)]
pub struct DigestCfg {
    pub dir: PathBuf,
    /// 状態ファイル（None ならメモリの中だけ。起動し直すと同じ話題をもう 1 度話しうる）
    pub state_file: Option<PathBuf>,
    pub settle_s: u64,
}

impl DigestCfg {
    pub fn new(dir: PathBuf, state_file: Option<PathBuf>) -> Self {
        Self {
            dir,
            state_file,
            settle_s: SETTLE_S,
        }
    }
}

/// 1 ファイルを見た結果
#[derive(Debug, Clone)]
struct Seen {
    path: PathBuf,
    /// 今日・昨日の話題の指紋（話し終えたかを見る）
    ids: Vec<String>,
}

/// 置き場を見た結果（数え）
#[derive(Debug, Clone, Default)]
pub struct Scan {
    /// まだ話していない、今日・昨日の話題（ファイル名の順・ファイルの中の順。同じ指紋は 1 つ）
    pub items: Vec<Item>,
    seen: Vec<Seen>,
    pub files: usize,
    pub bad_lines: usize,
    pub rejected: usize,
    pub stale: usize,
    pub future: usize,
    pub waiting: usize,
}

impl Scan {
    /// 記録用の数え（本文なし）
    pub fn summary(&self) -> String {
        format!(
            "ファイル {}・まだの話題 {}（high {}）・読めない行 {}・読めないファイル {}・古い {}・未来 {}・書き込み直後 {}",
            self.files,
            self.items.len(),
            self.items.iter().filter(|i| i.high).count(),
            self.bad_lines,
            self.rejected,
            self.stale,
            self.future,
            self.waiting
        )
    }
}

/// 朝の一言に添えるもの
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Morning {
    /// 添える文（無ければ添えない）
    pub text: Option<String>,
    /// 添えた件数（記憶に数える）
    pub n: usize,
}

/// ラジオで読むもの
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RadioPart {
    /// 1 件ずつの文（`RADIO_ITEM_CHARS` 字まで）
    pub pieces: Vec<String>,
    /// 読まなかった（上限からあふれた）件数。「ほかにN件」とだけ言う
    pub more: usize,
}

pub struct Digest {
    pub cfg: DigestCfg,
    pub offset_s: i64,
    state: State,
    /// 置き場が無いことを記録したか（同じことを続けて書かない）
    missing_noted: bool,
}

fn mkdir_private(p: &Path) -> std::io::Result<()> {
    let mut b = std::fs::DirBuilder::new();
    b.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o700);
    b.create(p)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

/// `dir/sub/name` に移す（同じ名前があれば `.1`・`.2` … を付ける）
fn move_into(path: &Path, dir: &Path, sub: &str) -> std::io::Result<PathBuf> {
    let to_dir = dir.join(sub);
    mkdir_private(&to_dir)?;
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
    let mut to = to_dir.join(&name);
    let mut k = 1;
    while to.exists() {
        to = to_dir.join(format!("{name}.{k}"));
        k += 1;
    }
    std::fs::rename(path, &to)?;
    Ok(to)
}

fn cut(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        return s.to_string();
    }
    let mut t: String = s.chars().take(n.saturating_sub(1)).collect();
    t.push('…');
    t
}

fn ends_sentence(s: &str) -> bool {
    s.ends_with(['。', '！', '？', '…'])
}

/// ラジオの 1 件の文（出どころ・題名・要約。`RADIO_ITEM_CHARS` 字まで。長ければ要約を文の切れ目で切る）
pub fn radio_piece(it: &Item) -> String {
    let head = if it.source.is_empty() {
        format!("{}。", it.title)
    } else {
        format!("{}から。{}。", it.source, it.title)
    };
    let head = cut(&head, RADIO_ITEM_CHARS);
    let room = RADIO_ITEM_CHARS.saturating_sub(head.chars().count());
    let sum = it.summary.trim();
    if sum.is_empty() || room < 6 {
        return head;
    }
    let mut body = if sum.chars().count() <= room {
        sum.to_string()
    } else {
        // 収まる所までの最後の「。」で切る。無ければ字数で切る
        let fit: String = sum.chars().take(room).collect();
        match fit.rfind(['。', '！', '？']) {
            Some(i) if fit[..i].chars().count() >= 8 => {
                let c = fit[i..].chars().next().map(char::len_utf8).unwrap_or(0);
                fit[..i + c].to_string()
            }
            _ => cut(sum, room),
        }
    };
    if !ends_sentence(&body) {
        if body.chars().count() < room {
            body.push('。');
        } else {
            body = cut(&body, room);
        }
    }
    format!("{head}{body}")
}

/// 朝の一言に添える文（題名だけ。`MORNING_MAX_CHARS` 字まで）
pub fn morning_text(titles: &[&str], radio_later: bool) -> String {
    let mut s = MORNING_HEAD.to_string();
    for t in titles {
        s.push_str(&cut(t, MORNING_TITLE_CHARS));
        s.push('。');
    }
    if radio_later {
        s.push_str(MORNING_RADIO_LATER);
    }
    s
}

impl Digest {
    /// 状態ファイルを読んで始める（無い・壊れている行は飛ばす）
    pub fn new(cfg: DigestCfg, offset_s: i64) -> Self {
        let state = cfg
            .state_file
            .as_ref()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .map(|b| State::parse(&b))
            .unwrap_or_default();
        Self {
            cfg,
            offset_s,
            state,
            missing_noted: false,
        }
    }

    pub fn describe(&self) -> String {
        format!(
            "置き場 {}（grokbot-YYYY-MM-DD*.jsonl / .json。.tmp で書いてから名前を変える約束）。朝の一言に high を {MORNING_MAX} 件まで題名で、ラジオの一言に残りを {RADIO_MAX} 件まで（1 件 {RADIO_ITEM_CHARS} 字）。状態ファイル {}",
            self.cfg.dir.display(),
            self.cfg
                .state_file
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_else(|| "なし（メモリの中だけ）".into())
        )
    }

    fn today(&self, now: i64) -> (String, i64) {
        let d = crate::memory::date_of(now, self.offset_s);
        let n = crate::memory::day_number(&d).unwrap_or(0);
        (d, n)
    }

    fn save(&self) {
        let Some(p) = &self.cfg.state_file else {
            return;
        };
        if let Ok(mut f) = crate::run::open_private(p, false) {
            use std::io::Write;
            let _ = f.write_all(self.state.body().as_bytes());
        }
    }

    /// 置き場を見る。`dry` なら何も移さない（`companion digest-check`）。
    /// 読めないファイルは rejected へ、話し終えた・話すものの無いファイルは processed へ移す
    pub fn scan(&mut self, now: i64, dry: bool, notes: &mut Vec<String>) -> Scan {
        let mut sc = Scan::default();
        let dir = self.cfg.dir.clone();
        let rd = match std::fs::read_dir(&dir) {
            Ok(r) => {
                self.missing_noted = false;
                r
            }
            Err(e) => {
                if !self.missing_noted {
                    notes.push(format!(
                        "Grok Bot のまとめ（r109）: 置き場を読めない（{}、{e}）",
                        dir.display()
                    ));
                    self.missing_noted = true;
                }
                return sc;
            }
        };
        let (_, today) = self.today(now);
        let mut names: Vec<(String, PathBuf, i64, bool)> = rd
            .flatten()
            .filter_map(|e| {
                let name = e.file_name().to_string_lossy().to_string();
                let (d, jsonl) = file_date(&name)?;
                Some((name, e.path(), d, jsonl))
            })
            .collect();
        names.sort();
        let mut seen_ids: HashSet<String> = HashSet::new();
        for (name, path, fday, jsonl) in names.into_iter().take(MAX_FILES) {
            // 普通のファイルだけ（リンク・フォルダは見ない）
            let Ok(md) = std::fs::symlink_metadata(&path) else {
                continue;
            };
            if !md.file_type().is_file() {
                continue;
            }
            if fday > today {
                // ファイル名の日付が未来: まだ読まない（その日になったら読む）
                sc.future += 1;
                continue;
            }
            if self.cfg.settle_s > 0 {
                let young = md
                    .modified()
                    .ok()
                    .and_then(|m| std::time::SystemTime::now().duration_since(m).ok())
                    .is_none_or(|a| a.as_secs() < self.cfg.settle_s);
                if young {
                    sc.waiting += 1;
                    continue;
                }
            }
            sc.files += 1;
            let read = if md.len() > MAX_FILE_BYTES {
                Err("大きすぎる")
            } else {
                let mut buf = Vec::new();
                match std::fs::File::open(&path)
                    .and_then(|f| f.take(MAX_FILE_BYTES + 1).read_to_end(&mut buf))
                {
                    Ok(_) => String::from_utf8(buf)
                        .map_err(|_| "UTF-8 でない")
                        .and_then(|t| parse_text(jsonl, &t)),
                    Err(_) => Err("開けない"),
                }
            };
            let (items, bad) = match read {
                Ok((items, bad)) if !items.is_empty() => (items, bad),
                Ok((_, bad)) => {
                    sc.bad_lines += bad;
                    self.reject(&path, &name, "読める話題が 1 件も無い", dry, &mut sc, notes);
                    continue;
                }
                Err(why) => {
                    self.reject(&path, &name, why, dry, &mut sc, notes);
                    continue;
                }
            };
            if bad > 0 {
                notes.push(format!(
                    "Grok Bot のまとめ: {name} の読めない行 {bad} を飛ばした"
                ));
            }
            sc.bad_lines += bad;
            let mut ids = Vec::new();
            for it in items {
                if it.day > today {
                    sc.future += 1;
                } else if it.day < today - KEEP_DAYS {
                    sc.stale += 1;
                } else {
                    ids.push(it.id.clone());
                    if !self.state.is_used(&it.id) && seen_ids.insert(it.id.clone()) {
                        sc.items.push(it);
                    }
                }
            }
            sc.seen.push(Seen { path, ids });
        }
        if !dry {
            self.finish(&sc, notes);
        }
        sc
    }

    fn reject(
        &self,
        path: &Path,
        name: &str,
        why: &str,
        dry: bool,
        sc: &mut Scan,
        notes: &mut Vec<String>,
    ) {
        sc.rejected += 1;
        if dry {
            notes.push(format!("Grok Bot のまとめ: {name} を読めない（{why}）"));
            return;
        }
        match move_into(path, &self.cfg.dir, REJECTED) {
            Ok(_) => notes.push(format!(
                "Grok Bot のまとめ: {name} を読めない（{why}）ので {REJECTED}/ へ移した"
            )),
            Err(e) => notes.push(format!(
                "Grok Bot のまとめ: {name} を読めない（{why}）。{REJECTED}/ へ移せない（{e}）"
            )),
        }
    }

    /// 今日・昨日の話題すべてに印が付いた（または話すものが無い）ファイルを processed へ
    fn finish(&self, sc: &Scan, notes: &mut Vec<String>) {
        for s in &sc.seen {
            if s.ids.iter().all(|id| self.state.is_used(id)) {
                let name = s
                    .path
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_default();
                match move_into(&s.path, &self.cfg.dir, PROCESSED) {
                    Ok(_) => notes.push(format!(
                        "Grok Bot のまとめ: {name} を話し終えたので {PROCESSED}/ へ移した"
                    )),
                    Err(e) => notes.push(format!(
                        "Grok Bot のまとめ: {name} を {PROCESSED}/ へ移せない（{e}）"
                    )),
                }
            }
        }
    }

    fn mark(&mut self, today: &str, ids: impl IntoIterator<Item = String>) {
        for id in ids {
            if !self.state.is_used(&id) {
                self.state.used.push((today.to_string(), id));
            }
        }
    }

    fn prune(&mut self, today_n: i64) {
        self.state.used.retain(|(d, _)| {
            crate::memory::day_number(d).is_some_and(|n| n >= today_n - USED_KEEP_DAYS)
        });
    }

    /// 朝の一言に添える high の題名を選ぶ（選ぶだけ）
    fn plan_morning(items: &[Item]) -> Vec<&Item> {
        let mut pick: Vec<&Item> = items.iter().filter(|i| i.high).take(MORNING_MAX).collect();
        while pick.len() > 1 {
            let titles: Vec<&str> = pick.iter().map(|i| i.title.as_str()).collect();
            if morning_text(&titles, true).chars().count() <= MORNING_MAX_CHARS {
                break;
            }
            pick.pop();
        }
        pick
    }

    /// ラジオで読む順（high を先に、あとはファイルの順）
    fn plan_radio(items: &[Item]) -> Vec<&Item> {
        let mut v: Vec<&Item> = items.iter().filter(|i| i.high).collect();
        v.extend(items.iter().filter(|i| !i.high));
        v
    }

    /// 朝の一言（話すと決めたとき）に添える文。今日もう見ていれば添えない（1 日 1 回）。
    /// 選んだ話題には、声の前に話した印を付ける（捨てた・止めた朝の一言でも言い直さない）。
    /// `radio_later`: 今日のラジオの一言がまだ（「ほかの話題は、このあとのラジオでね」を言うか）
    pub fn take_morning(
        &mut self,
        now: i64,
        radio_later: bool,
        notes: &mut Vec<String>,
    ) -> Morning {
        let (today, today_n) = self.today(now);
        if self.state.morning.as_deref() == Some(today.as_str()) {
            notes.push("Grok Bot のまとめ: 朝の一言には今日もう添えた（添えない）".into());
            return Morning::default();
        }
        let sc = self.scan(now, false, notes);
        let pick: Vec<Item> = Self::plan_morning(&sc.items).into_iter().cloned().collect();
        self.state.morning = Some(today.clone());
        let rest = sc.items.len() - pick.len();
        notes.push(format!(
            "Grok Bot のまとめ: 朝の一言に high {} 件を添える（{}）",
            pick.len(),
            sc.summary()
        ));
        if pick.is_empty() {
            self.prune(today_n);
            self.save();
            return Morning::default();
        }
        self.mark(&today, pick.iter().map(|i| i.id.clone()));
        self.prune(today_n);
        self.save();
        self.finish(&sc, notes);
        let titles: Vec<&str> = pick.iter().map(|i| i.title.as_str()).collect();
        Morning {
            text: Some(morning_text(&titles, radio_later && rest > 0)),
            n: pick.len(),
        }
    }

    /// ラジオの一言（話すと決めたとき）で読む残り。読んだもの・あふれたものに印を付ける（次の日に持ち越さない）
    pub fn take_radio(&mut self, now: i64, notes: &mut Vec<String>) -> RadioPart {
        let (today, today_n) = self.today(now);
        let sc = self.scan(now, false, notes);
        let order = Self::plan_radio(&sc.items);
        let pieces: Vec<String> = order
            .iter()
            .take(RADIO_MAX)
            .map(|i| radio_piece(i))
            .collect();
        let more = order.len().saturating_sub(RADIO_MAX);
        notes.push(format!(
            "Grok Bot のまとめ: ラジオで {} 件を読む・ほか {more} 件は数だけ（{}）",
            pieces.len(),
            sc.summary()
        ));
        let ids: Vec<String> = order.iter().map(|i| i.id.clone()).collect();
        self.mark(&today, ids);
        self.prune(today_n);
        self.save();
        self.finish(&sc, notes);
        RadioPart { pieces, more }
    }

    /// 確かめ用（`companion digest-check`）: 置き場を読むだけで、移さない・印を付けない。
    /// 戻り値は（数え, 朝の一言に添える文, ラジオで読む文）
    pub fn preview(
        &mut self,
        now: i64,
        notes: &mut Vec<String>,
    ) -> (Scan, Option<String>, RadioPart) {
        let sc = self.scan(now, true, notes);
        let (today, _) = self.today(now);
        let morning_done = self.state.morning.as_deref() == Some(today.as_str());
        let pick = if morning_done {
            Vec::new()
        } else {
            Self::plan_morning(&sc.items)
        };
        let titles: Vec<&str> = pick.iter().map(|i| i.title.as_str()).collect();
        let morning =
            (!titles.is_empty()).then(|| morning_text(&titles, sc.items.len() > pick.len()));
        let picked: HashSet<&str> = pick.iter().map(|i| i.id.as_str()).collect();
        let rest: Vec<Item> = sc
            .items
            .iter()
            .filter(|i| !picked.contains(i.id.as_str()))
            .cloned()
            .collect();
        let order = Self::plan_radio(&rest);
        let radio = RadioPart {
            pieces: order
                .iter()
                .take(RADIO_MAX)
                .map(|i| radio_piece(i))
                .collect(),
            more: order.len().saturating_sub(RADIO_MAX),
        };
        (sc, morning, radio)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const OFF: i64 = 9 * 3600;
    /// 2026-11-11 00:00 JST
    const DAY0: i64 = 1_794_322_800;

    fn at(h: i64) -> i64 {
        DAY0 + h * 3600
    }

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("dc-grok-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("inbox")).unwrap();
        d
    }

    fn digest(d: &Path) -> Digest {
        let mut c = DigestCfg::new(d.join("inbox"), Some(d.join("state.tsv")));
        c.settle_s = 0;
        Digest::new(c, OFF)
    }

    fn line(date: &str, title: &str, summary: &str, imp: &str) -> String {
        serde_json::json!({
            "date": date, "source": "Reddit", "title": title,
            "summary": summary, "importance": imp, "url": "https://example.com/x"
        })
        .to_string()
    }

    fn put(d: &Path, name: &str, lines: &[String]) {
        std::fs::write(d.join("inbox").join(name), lines.join("\n") + "\n").unwrap();
    }

    fn sample(d: &Path) {
        put(
            d,
            "grokbot-2026-11-11.jsonl",
            &[
                line(
                    "2026-11-11",
                    "新しいモデルが出た",
                    "評判は上々。速さが目立つ。",
                    "high",
                ),
                line("2026-11-11", "料金の改定", "来月から安くなる。", "high"),
                line("2026-11-11", "小さな修正", "細かい直し。", "normal"),
                line(
                    "2026-11-11",
                    "まとめスレの話",
                    "いろいろな声があった。",
                    "normal",
                ),
            ],
        );
    }

    #[test]
    fn day0_is_2026_11_11() {
        assert_eq!(crate::memory::date_of(DAY0, OFF), "2026-11-11");
        assert_eq!(crate::memory::date_of(DAY0 - 1, OFF), "2026-11-10");
    }

    #[test]
    fn reads_schema_and_formats() {
        let it = parse_item(
            &serde_json::from_str(&line("2026-11-11", "題名。", "要約", "high")).unwrap(),
        )
        .unwrap();
        assert_eq!(
            (
                it.date.as_str(),
                it.source.as_str(),
                it.title.as_str(),
                it.summary.as_str()
            ),
            ("2026-11-11", "Reddit", "題名", "要約")
        );
        assert!(it.high && it.has_url);
        // importance・source・summary・url は無くてよい
        let it = parse_item(&serde_json::json!({"date": "2026-11-11", "title": "だけ"})).unwrap();
        assert!(!it.high && !it.has_url && it.source.is_empty());
        for bad in [
            serde_json::json!({"title": "日付なし"}),
            serde_json::json!({"date": "2026/11/11", "title": "形が違う"}),
            serde_json::json!({"date": "2026-11-11"}),
            serde_json::json!({"date": "2026-11-11", "title": "x", "importance": "urgent"}),
            serde_json::json!(["配列"]),
        ] {
            assert!(parse_item(&bad).is_err(), "{bad}");
        }
        // .json は配列か {"items": [...]}
        let arr = format!("[{}]", line("2026-11-11", "配列の話", "", "normal"));
        assert_eq!(parse_text(false, &arr).unwrap().0.len(), 1);
        let obj = format!(
            "{{\"items\": [{}]}}",
            line("2026-11-11", "items の話", "", "normal")
        );
        assert_eq!(parse_text(false, &obj).unwrap().0.len(), 1);
        assert!(parse_text(false, "{\"x\": 1}").is_err());
        // ファイル名の決まり
        assert!(file_date("grokbot-2026-11-11.jsonl").is_some_and(|(_, j)| j));
        assert!(file_date("grokbot-2026-11-11-reddit.json").is_some_and(|(_, j)| !j));
        for n in [
            "grokbot-2026-11-11.jsonl.tmp",
            ".grokbot-2026-11-11.jsonl",
            "other-2026-11-11.jsonl",
            "grokbot-20261111.jsonl",
            "grokbot-2026-11-11.txt",
        ] {
            assert!(file_date(n).is_none(), "{n}");
        }
    }

    #[test]
    fn sanitizes_control_chars_urls_and_length() {
        let v = serde_json::json!({
            "date": "2026-11-11",
            "source": "Red\u{7}dit\u{1b}[31m",
            "title": format!("題\u{0}名 https://evil.example/a?b=c {}", "長".repeat(100)),
            "summary": "要約\r\nwww.example.com/x を見て\u{202e}ね",
            "importance": "normal",
        });
        let it = parse_item(&v).unwrap();
        for s in [&it.source, &it.title, &it.summary] {
            assert!(!s.chars().any(|c| c.is_control()), "{s:?}");
            assert!(!s.contains("http") && !s.contains("example"), "{s:?}");
            assert!(!s.contains('\u{202e}'), "{s:?}");
        }
        assert!(it.title.chars().count() <= TITLE_CHARS);
        assert!(it.source.chars().count() <= SOURCE_CHARS);
        let long = Item {
            summary: "あ".repeat(300),
            ..it.clone()
        };
        assert!(radio_piece(&long).chars().count() <= RADIO_ITEM_CHARS);
        assert!(morning_text(&[&"い".repeat(40)], true).chars().count() <= MORNING_MAX_CHARS);
        // 1 行の長さ
        let big = line("2026-11-11", &"x".repeat(MAX_LINE), "", "high");
        let (items, bad) = parse_text(true, &big).unwrap();
        assert_eq!((items.len(), bad), (0, 1));
    }

    #[test]
    fn radio_piece_cuts_at_sentence() {
        let it = Item {
            id: String::new(),
            date: "2026-11-11".into(),
            day: 0,
            source: "Reddit".into(),
            title: "新しいモデル".into(),
            summary: format!("一つ目の文はここまでです。{}", "二つ目".repeat(30)),
            high: false,
            has_url: false,
        };
        assert_eq!(
            radio_piece(&it),
            "Redditから。新しいモデル。一つ目の文はここまでです。"
        );
        let short = Item {
            summary: "短い".into(),
            source: String::new(),
            ..it
        };
        assert_eq!(radio_piece(&short), "新しいモデル。短い。");
    }

    #[test]
    fn missing_dir_does_nothing_and_does_not_create() {
        let d = std::env::temp_dir().join(format!("dc-grok-{}-none", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let mut c = DigestCfg::new(d.join("inbox"), None);
        c.settle_s = 0;
        let mut g = Digest::new(c, OFF);
        let mut notes = Vec::new();
        assert_eq!(g.take_morning(at(7), true, &mut notes), Morning::default());
        assert_eq!(g.take_radio(at(8), &mut notes), RadioPart::default());
        assert!(!d.exists(), "置き場を作らない");
        assert_eq!(
            notes
                .iter()
                .filter(|n| n.contains("置き場を読めない"))
                .count(),
            1
        );
    }

    #[test]
    fn morning_high_only_capped_then_radio_gets_rest() {
        let d = tmp("split");
        put(
            &d,
            "grokbot-2026-11-11.jsonl",
            &[
                line("2026-11-11", "一番目", "要約1。", "high"),
                line("2026-11-11", "ふつう1", "要約n1。", "normal"),
                line("2026-11-11", "二番目", "要約2。", "high"),
                line("2026-11-11", "三番目", "要約3。", "high"),
                line("2026-11-11", "四番目", "要約4。", "high"),
                line("2026-11-11", "ふつう2", "要約n2。", "normal"),
            ],
        );
        let mut g = digest(&d);
        let mut notes = Vec::new();
        let m = g.take_morning(at(7), true, &mut notes);
        assert_eq!(m.n, MORNING_MAX);
        let t = m.text.unwrap();
        assert_eq!(
            t,
            "グロックボットから気になる話題。一番目。二番目。三番目。ほかの話題は、このあとのラジオでね。"
        );
        assert!(
            !t.contains("要約") && !t.contains("ふつう"),
            "朝は high の題名だけ"
        );
        let r = g.take_radio(at(8), &mut notes);
        // あふれた high が先、そのあと normal
        assert_eq!(
            r.pieces,
            vec![
                "Redditから。四番目。要約4。".to_string(),
                "Redditから。ふつう1。要約n1。".to_string(),
                "Redditから。ふつう2。要約n2。".to_string(),
            ]
        );
        assert_eq!(r.more, 0);
        assert!(r.pieces.iter().all(|p| !p.contains("一番目")));
        // 全部話したのでファイルは processed へ
        assert!(d.join("inbox/processed/grokbot-2026-11-11.jsonl").is_file());
        assert!(!d.join("inbox/grokbot-2026-11-11.jsonl").exists());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn radio_caps_items_and_counts_the_rest() {
        let d = tmp("cap");
        let lines: Vec<String> = (0..7)
            .map(|i| line("2026-11-11", &format!("話題{i}"), "中身。", "normal"))
            .collect();
        put(&d, "grokbot-2026-11-11.jsonl", &lines);
        let mut g = digest(&d);
        let r = g.take_radio(at(8), &mut Vec::new());
        assert_eq!((r.pieces.len(), r.more), (RADIO_MAX, 3));
        // あふれたものも次の日に持ち越さない
        let r = g.take_radio(at(24 + 8), &mut Vec::new());
        assert_eq!(r, RadioPart::default());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn radio_first_then_morning_does_not_repeat() {
        let d = tmp("radiofirst");
        sample(&d);
        let mut g = digest(&d);
        let r = g.take_radio(at(6), &mut Vec::new());
        assert_eq!(r.pieces.len(), 4, "朝より先のラジオは high も読む");
        let m = g.take_morning(at(7), true, &mut Vec::new());
        assert_eq!(m, Morning::default(), "同じ話題を言い直さない");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn morning_once_and_stopped_morning_is_not_repeated() {
        let d = tmp("once");
        sample(&d);
        let mut g = digest(&d);
        let m = g.take_morning(at(7), false, &mut Vec::new());
        assert_eq!(m.n, 2);
        assert!(!m.text.as_deref().unwrap().contains("ラジオ"));
        // 朝の一言を止めた・捨てた（印は話し始めに付いている）→ 2 回目は添えない
        assert_eq!(
            g.take_morning(at(8), true, &mut Vec::new()),
            Morning::default()
        );
        // 起動し直しても（状態ファイルから）添えない・ラジオでも同じ話題を読まない
        let mut g2 = digest(&d);
        assert_eq!(
            g2.take_morning(at(9), true, &mut Vec::new()),
            Morning::default()
        );
        let r = g2.take_radio(at(9), &mut Vec::new());
        assert_eq!(r.pieces.len(), 2);
        assert!(r
            .pieces
            .iter()
            .all(|p| !p.contains("新しいモデル") && !p.contains("料金")));
        // 次の日の朝はまた添えられる（新しい話題があれば）
        put(
            &d,
            "grokbot-2026-11-12.jsonl",
            &[line("2026-11-12", "次の日の話", "x", "high")],
        );
        let m = g2.take_morning(at(24 + 7), true, &mut Vec::new());
        assert_eq!(m.n, 1);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn broken_lines_and_files_are_skipped() {
        let d = tmp("broken");
        put(
            &d,
            "grokbot-2026-11-11-a.jsonl",
            &[
                "{ これは JSON でない".to_string(),
                line("2026-11-11", "ひみつの見出し", "中身。", "high"),
                "[1,2]".to_string(),
                serde_json::json!({"date": "x", "title": "日付が変"}).to_string(),
            ],
        );
        std::fs::write(d.join("inbox/grokbot-2026-11-11-b.json"), "{ 壊れた").unwrap();
        std::fs::write(d.join("inbox/grokbot-2026-11-11-c.jsonl"), "x\ny\n").unwrap();
        std::fs::write(
            d.join("inbox/grokbot-2026-11-11-d.jsonl"),
            [0xff, 0xfe, b'\n'],
        )
        .unwrap();
        std::fs::write(d.join("inbox/grokbot-2026-11-11-e.jsonl.tmp"), "書き込み中").unwrap();
        std::fs::write(d.join("inbox/memo.txt"), "関係ない").unwrap();
        let mut g = digest(&d);
        let mut notes = Vec::new();
        let sc = g.scan(at(7), false, &mut notes);
        assert_eq!(sc.items.len(), 1);
        assert_eq!((sc.bad_lines, sc.rejected), (5, 3));
        for n in ["b.json", "c.jsonl", "d.jsonl"] {
            assert!(
                d.join(format!("inbox/rejected/grokbot-2026-11-11-{n}"))
                    .is_file(),
                "{n}"
            );
        }
        assert!(
            d.join("inbox/grokbot-2026-11-11-e.jsonl.tmp").is_file(),
            ".tmp は触らない"
        );
        assert!(d.join("inbox/memo.txt").is_file());
        assert!(
            d.join("inbox/grokbot-2026-11-11-a.jsonl").is_file(),
            "まだ話していない"
        );
        // 記録に本文を出さない
        assert!(
            notes.iter().all(|n| !n.contains("ひみつの見出し")
                && !n.contains("中身")
                && !n.contains("壊れた")),
            "{notes:?}"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let m = std::fs::metadata(d.join("inbox/rejected"))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(m & 0o777, 0o700);
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn dates_old_future_and_yesterday() {
        let d = tmp("dates");
        put(
            &d,
            "grokbot-2026-11-10.jsonl",
            &[
                line("2026-11-10", "昨日の話", "x", "normal"),
                line("2026-11-08", "古い話", "x", "high"),
                line("2026-11-12", "未来の話", "x", "high"),
            ],
        );
        put(
            &d,
            "grokbot-2026-11-12.jsonl",
            &[line("2026-11-12", "明日のファイル", "x", "high")],
        );
        put(
            &d,
            "grokbot-2026-11-01.jsonl",
            &[line("2026-11-01", "ずっと前", "x", "high")],
        );
        let mut g = digest(&d);
        let mut notes = Vec::new();
        let sc = g.scan(at(7), false, &mut notes);
        assert_eq!(
            sc.items
                .iter()
                .map(|i| i.title.as_str())
                .collect::<Vec<_>>(),
            vec!["昨日の話"]
        );
        assert_eq!((sc.stale, sc.future), (2, 2));
        // 話すものの無いファイルは processed へ、名前の日付が未来のファイルは触らない
        assert!(d.join("inbox/processed/grokbot-2026-11-01.jsonl").is_file());
        assert!(d.join("inbox/grokbot-2026-11-12.jsonl").is_file());
        let m = g.take_morning(at(7), true, &mut notes);
        assert_eq!(m, Morning::default(), "古い・未来の high は朝に添えない");
        // 次の日になれば明日のファイルを読む（11-10 のファイルにあった 11-12 付けの話題も、その日になれば使える）
        let m = g.take_morning(at(24 + 7), true, &mut notes);
        assert_eq!(m.n, 2);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn processed_is_idempotent() {
        let d = tmp("idem");
        sample(&d);
        let mut g = digest(&d);
        g.take_morning(at(7), true, &mut Vec::new());
        g.take_radio(at(8), &mut Vec::new());
        assert!(d.join("inbox/processed/grokbot-2026-11-11.jsonl").is_file());
        // 同じファイルをもう一度置いても（同じ話題）話さず、名前をずらして processed へ
        sample(&d);
        let r = g.take_radio(at(9), &mut Vec::new());
        assert_eq!(r, RadioPart::default());
        assert!(d
            .join("inbox/processed/grokbot-2026-11-11.jsonl.1")
            .is_file());
        let r = g.take_radio(at(10), &mut Vec::new());
        assert_eq!(r, RadioPart::default());
        let n = std::fs::read_dir(d.join("inbox/processed"))
            .unwrap()
            .count();
        assert_eq!(n, 2);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn writing_file_is_not_read_until_settled() {
        let d = tmp("settle");
        sample(&d);
        let mut c = DigestCfg::new(d.join("inbox"), None);
        c.settle_s = 3600;
        let mut g = Digest::new(c, OFF);
        let sc = g.scan(at(7), false, &mut Vec::new());
        assert_eq!((sc.items.len(), sc.waiting), (0, 1));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    #[cfg(unix)]
    fn state_file_is_0600_and_has_no_text() {
        use std::os::unix::fs::PermissionsExt;
        let d = tmp("state");
        sample(&d);
        std::fs::write(d.join("state.tsv"), "garbage\n").unwrap();
        std::fs::set_permissions(d.join("state.tsv"), std::fs::Permissions::from_mode(0o644))
            .unwrap();
        let mut g = digest(&d);
        g.take_morning(at(7), true, &mut Vec::new());
        g.take_radio(at(8), &mut Vec::new());
        let p = d.join("state.tsv");
        let mode = std::fs::metadata(&p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        let body = std::fs::read_to_string(&p).unwrap();
        for text in [
            "新しいモデル",
            "料金",
            "Reddit",
            "example",
            "評判",
            "garbage",
        ] {
            assert!(!body.contains(text), "{body}");
        }
        assert!(body.starts_with("morning\t2026-11-11\n"), "{body}");
        assert_eq!(
            body.lines()
                .filter(|l| l.starts_with("used\t2026-11-11\t"))
                .count(),
            4
        );
        // 古い印は消す
        g.take_radio(at(24 * (USED_KEEP_DAYS + 1) + 8), &mut Vec::new());
        let body = std::fs::read_to_string(&p).unwrap();
        assert!(!body.contains("used"), "{body}");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn memory_gets_kind_and_count_only() {
        // run.rs と同じく、話した件数だけ「grokbot」を数える
        let d = tmp("mem");
        sample(&d);
        let s = crate::memory::Store::open(&d.join("mem")).unwrap();
        let mut g = digest(&d);
        let m = g.take_morning(at(7), true, &mut Vec::new());
        let r = g.take_radio(at(8), &mut Vec::new());
        for _ in 0..(m.n + r.pieces.len()) {
            s.count_ext("2026-11-11", "grokbot").unwrap();
        }
        let ext = s.read_ext("2026-11-11");
        assert_eq!(ext.len(), 1);
        assert_eq!(ext.get("まとめの話題").copied(), Some(4));
        let body = std::fs::read_to_string(d.join("mem/ext/2026-11-11.json")).unwrap();
        for text in ["新しいモデル", "料金", "Reddit", "評判", "example"] {
            assert!(!body.contains(text), "{body}");
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn preview_moves_nothing() {
        let d = tmp("preview");
        sample(&d);
        std::fs::write(d.join("inbox/grokbot-2026-11-11-x.jsonl"), "壊れ\n").unwrap();
        let mut g = digest(&d);
        let (sc, m, r) = g.preview(at(7), &mut Vec::new());
        assert_eq!((sc.items.len(), sc.rejected), (4, 1));
        assert!(m.unwrap().contains("新しいモデル"));
        assert_eq!(r.pieces.len(), 2);
        assert!(d.join("inbox/grokbot-2026-11-11-x.jsonl").is_file());
        assert!(!d.join("inbox/rejected").exists() && !d.join("state.tsv").exists());
        let _ = std::fs::remove_dir_all(&d);
    }
}
