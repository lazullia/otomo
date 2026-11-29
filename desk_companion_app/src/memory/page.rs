use super::*;
use std::collections::VecDeque;
use std::sync::{Condvar, Mutex};

pub const ASK_WAIT: Duration = Duration::from_secs(5);
pub const QUEUE_MAX: usize = 8;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    Turn { date: String, index: usize, mark: String },
    Day(String),
    Week(String),
    Month(String),
    Fact { index: usize, mark: String },
    Thread { index: usize, mark: String },
    Head,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ask {
    List,
    Diary(String),
    Forget(Target),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reply {
    pub status: &'static str,
    pub json: bool,
    pub body: String,
}

impl Reply {
    fn ok(v: serde_json::Value) -> Self {
        Self {
            status: "200 OK",
            json: true,
            body: v.to_string(),
        }
    }

    fn text(status: &'static str, body: &str) -> Self {
        Self {
            status,
            json: false,
            body: body.to_string(),
        }
    }
}

pub const BUSY: &str = "いまは記憶を整理しているので、少し待ってからもう一度";
pub const STALE: &str = "一覧が古くなっています。読み直してからもう一度";
pub const NO_VAULT: &str = "日記と覚え書きはオフです（--memory-dream）";
pub const SLOW: &str = "本体が手を離せないので、少し待ってからもう一度";

#[derive(Default)]
struct Shared {
    next: u64,
    asks: VecDeque<(u64, Ask)>,
    waiting: BTreeSet<u64>,
    done: BTreeMap<u64, Reply>,
}

#[derive(Clone, Default)]
pub struct Remote {
    shared: Arc<(Mutex<Shared>, Condvar)>,
}

impl Remote {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn ask(&self, a: Ask) -> Reply {
        self.ask_within(a, ASK_WAIT)
    }

    pub fn ask_within(&self, a: Ask, wait: Duration) -> Reply {
        let (lock, cv) = &*self.shared;
        let mut g = lock.lock().unwrap_or_else(|e| e.into_inner());
        if g.asks.len() >= QUEUE_MAX {
            return Reply::text("503 Service Unavailable", SLOW);
        }
        g.next += 1;
        let id = g.next;
        g.asks.push_back((id, a));
        g.waiting.insert(id);
        let (mut g, _) = cv
            .wait_timeout_while(g, wait, |s| !s.done.contains_key(&id))
            .unwrap_or_else(|e| e.into_inner());
        g.waiting.remove(&id);
        g.asks.retain(|(n, _)| *n != id);
        g.done
            .remove(&id)
            .unwrap_or_else(|| Reply::text("503 Service Unavailable", SLOW))
    }

    pub fn take(&self) -> Vec<(u64, Ask)> {
        let (lock, _) = &*self.shared;
        lock.lock()
            .unwrap_or_else(|e| e.into_inner())
            .asks
            .drain(..)
            .collect()
    }

    pub fn answer(&self, id: u64, r: Reply) {
        let (lock, cv) = &*self.shared;
        let mut g = lock.lock().unwrap_or_else(|e| e.into_inner());
        if g.waiting.contains(&id) {
            g.done.insert(id, r);
            cv.notify_all();
        }
    }
}

pub fn mark(s: &str) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in s.as_bytes() {
        h ^= *b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{h:016x}")
}

fn front_end(lines: &[&str]) -> usize {
    if lines.first().is_some_and(|l| l.trim() == "---") {
        if let Some(end) = lines.iter().skip(1).position(|l| l.trim() == "---") {
            return end + 2;
        }
    }
    0
}

pub fn drop_item(md: &str, index: usize, want: &str) -> Option<(String, dream::Item)> {
    let lines: Vec<&str> = md.lines().collect();
    let mut n = 0;
    for (i, l) in lines.iter().enumerate().skip(front_end(&lines)) {
        let Some(it) = dream::parse_items(l).into_iter().next() else {
            continue;
        };
        if n == index {
            if mark(&it.text) != want {
                return None;
            }
            let mut out = lines.clone();
            out.remove(i);
            let mut s = out.join("\n");
            if md.ends_with('\n') {
                s.push('\n');
            }
            return Some((s, it));
        }
        n += 1;
    }
    None
}

pub fn diary_view(md: &str) -> String {
    let lines: Vec<&str> = md.lines().collect();
    lines[front_end(&lines)..]
        .iter()
        .map(|l| l.trim())
        .filter(|l| !(l.starts_with("[[") && l.ends_with("]]") && l.contains("]]・[[")))
        .map(dream::unlink)
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_string()
}

pub fn diary_dates(v: &dream::Vault) -> Vec<String> {
    let mut d: Vec<String> = v
        .list_md(dream::DIARY_DIR)
        .iter()
        .filter_map(|f| f.strip_suffix(".md"))
        .filter(|d| d.len() == 10 && day_number(d).is_some())
        .map(str::to_string)
        .collect();
    d.reverse();
    d
}

impl Memory {
    pub fn page(&mut self, ask: &Ask, notes: &mut Vec<String>) -> (Reply, Option<(String, String)>) {
        if !self.enabled {
            return (Reply::text("503 Service Unavailable", "記憶はいま使えません"), None);
        }
        match ask {
            Ask::List => (Reply::ok(self.page_list(notes)), None),
            Ask::Diary(date) => (self.page_diary(date), None),
            Ask::Forget(t) => {
                if self.job.is_some() {
                    return (Reply::text("503 Service Unavailable", BUSY), None);
                }
                self.page_forget(t, notes)
            }
        }
    }

    fn page_list(&mut self, notes: &mut Vec<String>) -> serde_json::Value {
        use serde_json::json;
        let mut turns = Vec::new();
        for d in self.store.dates_in("stm", "jsonl").iter().rev() {
            for (i, (h, r)) in self.store.read_turns(d).unwrap_or_default().iter().enumerate() {
                turns.push(json!({"date": d, "i": i, "h": mark(&format!("{h}\n{r}")), "heard": h, "reply": r}));
            }
        }
        let mut days = Vec::new();
        for d in self.store.dates_in("summary", "json").iter().rev() {
            match self.store.read_summary(d) {
                Ok(Some(s)) => days.push(json!({"date": d, "text": s.text})),
                Ok(None) => {}
                Err(e) => notes.push(format!("記憶: {e}")),
            }
        }
        let mut period = |kind: &str| {
            let mut v = Vec::new();
            for id in self.store.period_ids(kind).iter().rev() {
                match self.store.read_period(kind, id) {
                    Ok(Some(t)) => v.push(json!({"id": id, "text": t})),
                    Ok(None) => {}
                    Err(e) => notes.push(format!("記憶: {e}")),
                }
            }
            v
        };
        let weeks = period("week");
        let months = period("month");
        let mut out = json!({
            "today": self.today,
            "busy": self.job.is_some(),
            "dream": self.dream.is_some(),
            "turns": turns,
            "days": days,
            "weeks": weeks,
            "months": months,
        });
        if let Some((_, v)) = &self.dream {
            let items = |md: &str| -> Vec<serde_json::Value> {
                dream::parse_items(md)
                    .iter()
                    .enumerate()
                    .map(|(i, it)| json!({"i": i, "h": mark(&it.text), "text": it.text, "date": it.date, "done": it.done}))
                    .collect()
            };
            out["facts"] = json!(items(&v.read(dream::FACTS_FILE)));
            out["threads"] = json!(items(&v.read(dream::THREADS_FILE)));
            out["head"] = json!(dream::head_text_of(&v.read(dream::HEAD_FILE)).trim());
            out["diaries"] = json!(diary_dates(v));
        }
        out
    }

    fn page_diary(&self, date: &str) -> Reply {
        let Some((_, v)) = &self.dream else {
            return Reply::text("404 Not Found", NO_VAULT);
        };
        if date.len() != 10 || day_number(date).is_none() {
            return Reply::text("400 Bad Request", "日付は YYYY-MM-DD で");
        }
        if !v.has_diary(date) {
            return Reply::text("404 Not Found", "その日の日記はありません");
        }
        let md = v.read(&format!("{}/{date}.md", dream::DIARY_DIR));
        Reply::ok(serde_json::json!({"date": date, "text": diary_view(&md)}))
    }

    fn page_forget(&mut self, t: &Target, notes: &mut Vec<String>) -> (Reply, Option<(String, String)>) {
        let done = |what: &str| Reply::text("200 OK", what);
        let stale = || (Reply::text("409 Conflict", STALE), None);
        match t {
            Target::Turn { date, index, mark: want } => {
                let turns = self.store.read_turns(date).unwrap_or_default();
                let Some((h, r)) = turns.get(*index).cloned() else {
                    return stale();
                };
                if &mark(&format!("{h}\n{r}")) != want {
                    return stale();
                }
                match self.store.drop_turn(date, *index) {
                    Ok(true) => {
                        self.store.audit("forget-page", &format!("date={date} turns=1"));
                        notes.push(format!("記憶: 頁から {date} の会話を 1 件消した"));
                        (done("ok"), (date == &self.today).then_some((h, r)))
                    }
                    Ok(false) => stale(),
                    Err(e) => (Reply::text("500 Internal Server Error", &e), None),
                }
            }
            Target::Day(date) => {
                if self.store.remove_summary(date) == 0 {
                    return stale();
                }
                self.store.audit("forget-page", &format!("date={date} summaries=1"));
                notes.push(format!("記憶: 頁から {date} の要約を消した"));
                self.reload(notes);
                (done("ok"), None)
            }
            Target::Week(id) | Target::Month(id) => {
                let (kind, n) = if matches!(t, Target::Week(_)) {
                    ("week", self.store.remove_week(id))
                } else {
                    ("month", self.store.remove_month(id))
                };
                if n == 0 {
                    return stale();
                }
                self.store.audit("forget-page", &format!("{kind}={id} summaries=1"));
                notes.push(format!("記憶: 頁から {id} の要約を消した"));
                self.reload(notes);
                (done("ok"), None)
            }
            Target::Fact { index, mark: want } | Target::Thread { index, mark: want } => {
                let Some((_, v)) = &self.dream else {
                    return (Reply::text("404 Not Found", NO_VAULT), None);
                };
                let (file, kind) = if matches!(t, Target::Fact { .. }) {
                    (dream::FACTS_FILE, "facts")
                } else {
                    (dream::THREADS_FILE, "threads")
                };
                let Some((md, _)) = drop_item(&v.read(file), *index, want) else {
                    return stale();
                };
                if let Err(e) = v.write(file, &md) {
                    return (Reply::text("500 Internal Server Error", &e), None);
                }
                self.store.audit("forget-page", &format!("{kind}=1"));
                notes.push(format!("記憶: 頁から {file} の 1 行を消した"));
                (done("ok"), None)
            }
            Target::Head => {
                let Some((_, v)) = &self.dream else {
                    return (Reply::text("404 Not Found", NO_VAULT), None);
                };
                if let Err(e) = v.write(dream::HEAD_FILE, &dream::head_md(&self.today, "")) {
                    return (Reply::text("500 Internal Server Error", &e), None);
                }
                self.store.audit("forget-page", "head=1");
                notes.push("記憶: 頁から頭の中を空にした".into());
                self.load_head(notes);
                (done("ok"), None)
            }
        }
    }
}

pub fn parse_target(kind: &str, q: &dyn Fn(&str) -> Option<String>) -> Option<Target> {
    let index = || q("i")?.parse::<usize>().ok();
    let m = || q("h").filter(|h| h.len() == 16);
    let date = || q("date").filter(|d| d.len() == 10 && day_number(d).is_some());
    Some(match kind {
        "turn" => Target::Turn {
            date: date()?,
            index: index()?,
            mark: m()?,
        },
        "day" => Target::Day(date()?),
        "week" => Target::Week(q("id").filter(|id| parse_week(id).is_some())?),
        "month" => Target::Month(q("id").filter(|id| parse_month(id).is_some())?),
        "fact" => Target::Fact {
            index: index()?,
            mark: m()?,
        },
        "thread" => Target::Thread {
            index: index()?,
            mark: m()?,
        },
        "head" => Target::Head,
        _ => return None,
    })
}

pub const PAGE: &str = r###"<!doctype html><html lang="ja"><head><meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1"><title>ルナの記憶と日記</title>
<style>:root{color-scheme:light dark}body{font:17px/1.7 sans-serif;max-width:720px;margin:24px auto;padding:0 16px}
h1{font-size:21px}h2{font-size:18px;margin-top:28px;border-bottom:1px solid #8884}.s{color:#888;font-size:14px}
ul{list-style:none;padding:0}li{display:flex;gap:12px;align-items:flex-start;padding:8px 0;border-bottom:1px solid #8882}
li .t{flex:1;word-break:break-all;white-space:pre-wrap}li.done .t{color:#888;text-decoration:line-through}
button{font-size:15px;min-height:40px;padding:6px 14px;border-radius:10px;border:1px solid #8886;background:none;color:inherit}
button.x{border-color:#c338;color:#c33}nav{display:flex;gap:8px;flex-wrap:wrap}nav button.on{background:#36c;color:#fff;border-color:#36c}
#msg div{margin:4px 0}.ng{color:#c33}.ok{color:#383}#diary{white-space:pre-wrap;border:1px solid #8884;border-radius:12px;padding:14px;margin-top:12px;display:none}
#dl{display:flex;flex-wrap:wrap;gap:8px}</style></head>
<body><h1>ルナの記憶と日記</h1>
<nav><button id="tm" class="on">覚えていること</button><button id="td">日記</button><button id="rl">読み直す</button></nav>
<div id="msg"></div><div id="busy" class="s"></div>
<section id="mem"></section>
<section id="dia" style="display:none"><p class="s">日付を押すと、その日の日記を読めます。</p><div id="dl"></div><div id="diary"></div></section>
<script>
const k=new URLSearchParams(location.search).get("k")||"";const q="k="+encodeURIComponent(k);
const $=(i)=>document.getElementById(i);
const msg=(t,ok)=>{const d=document.createElement("div");d.className=ok?"ok":"ng";d.textContent=t;$("msg").prepend(d)};
const el=(tag,cls,txt)=>{const e=document.createElement(tag);if(cls)e.className=cls;if(txt!==undefined)e.textContent=txt;return e};
let J=null;
const forget=async(kind,args,label)=>{if(!confirm("「"+label.slice(0,40)+"」を忘れさせますか？（元に戻せません）"))return;
try{const r=await fetch("memory/forget?"+q+"&kind="+kind+args,{method:"POST",cache:"no-store"});const t=await r.text();msg(r.ok?"忘れさせました":"できませんでした（"+t+"）",r.ok)}catch(e){msg("送れませんでした",false)}load()};
const sec=(title,note,rows)=>{const s=el("div");s.append(el("h2","",title));if(note)s.append(el("p","s",note));const ul=el("ul");
if(!rows.length)ul.append(el("li","s","まだありません"));for(const r of rows){const li=el("li",r.done?"done":"");li.append(el("span","t",r.text));if(r.forget){const b=el("button","x","忘れて");b.onclick=r.forget;li.append(b)}ul.append(li)}s.append(ul);return s};
const enc=encodeURIComponent;
const draw=()=>{const m=$("mem");m.textContent="";const j=J;$("busy").textContent=j.busy?"いま記憶を整理しています。忘れさせるのは終わってから。":"";
m.append(sec("今日までの会話","ルナがまだ要約していない会話です。",j.turns.map(t=>({text:t.date+"\n「"+t.heard+"」\n→ "+t.reply,forget:()=>forget("turn","&date="+t.date+"&i="+t.i+"&h="+t.h,t.heard)}))));
if(j.dream){m.append(sec("あなたのこと","会話から覚えたこと。",j.facts.map(f=>({text:f.text+(f.date?"（"+f.date+"）":""),forget:()=>forget("fact","&i="+f.i+"&h="+f.h,f.text)}))));
m.append(sec("続きの話","あとで様子を聞きたい話。",j.threads.map(f=>({text:f.text+(f.date?"（"+f.date+"）":""),done:f.done,forget:()=>forget("thread","&i="+f.i+"&h="+f.h,f.text)}))));
m.append(sec("頭の中","今日の返事のときに思い出しておくメモ。夜の読み直しで書き直されます。",j.head?[{text:j.head,forget:()=>forget("head","","頭の中")}]:[]))}
m.append(sec("日ごとの要約","",j.days.map(d=>({text:d.date+"\n"+d.text,forget:()=>forget("day","&date="+d.date,d.date+" の要約")}))));
if(j.weeks.length)m.append(sec("週の要約","",j.weeks.map(d=>({text:d.id+"\n"+d.text,forget:()=>forget("week","&id="+enc(d.id),d.id+" の要約")}))));
if(j.months.length)m.append(sec("月の要約","",j.months.map(d=>({text:d.id+"\n"+d.text,forget:()=>forget("month","&id="+enc(d.id),d.id+" の要約")}))));
const dl=$("dl");dl.textContent="";if(!j.dream){dl.append(el("p","s","日記はオフです（--memory-dream）"));return}
if(!j.diaries.length)dl.append(el("p","s","まだ日記はありません"));for(const d of j.diaries){const b=el("button","",d);b.onclick=()=>diary(d);dl.append(b)}};
const diary=async(d)=>{const v=$("diary");v.style.display="block";v.textContent="読み込み中…";try{const r=await fetch("memory/diary?"+q+"&date="+d,{cache:"no-store"});
if(!r.ok){v.textContent=await r.text();return}const j=await r.json();v.textContent="";for(const l of j.text.split("\n").filter(x=>x.trim())){if(l.startsWith("#")){v.append(el(l.startsWith("##")?"h3":"h2","",l.replace(/^#+\s*/,"")))}else v.append(el("div","",l))}}catch(e){v.textContent="読めませんでした"}};
const load=async()=>{try{const r=await fetch("memory/list?"+q,{cache:"no-store"});if(!r.ok){msg("一覧を読めませんでした（"+await r.text()+"）",false);return}J=await r.json();draw()}catch(e){msg("一覧を読めませんでした",false)}};
const tab=(d)=>{$("mem").style.display=d?"none":"";$("dia").style.display=d?"":"none";$("tm").className=d?"":"on";$("td").className=d?"on":""};
$("tm").onclick=()=>tab(false);$("td").onclick=()=>tab(true);$("rl").onclick=load;
if(location.hash==="#diary")tab(true);load();
</script></body></html>"###;

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("dc-page-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        d
    }

    fn mem(tag: &str, dream_on: bool) -> (Memory, PathBuf) {
        let d = tmp(tag);
        let mut notes = Vec::new();
        let mut m = Memory::open(&d.join("mem"), None, 0, Some("2026-11-28".into()), true, &mut notes).unwrap();
        if dream_on {
            let v = dream::Vault::open(&d.join("vault")).unwrap();
            v.write(
                dream::FACTS_FILE,
                "# あなたのこと\n\n> 説明\n\n- 猫のミケを飼っている（[[2026-11-20]]）\n- 辛いものが苦手（[[2026-11-21]]）\n",
            )
            .unwrap();
            v.write(dream::THREADS_FILE, "# 続きの話\n\n- [ ] 歯医者の予約（[[2026-11-25]]）\n- [x] 引っ越しの片付け\n").unwrap();
            v.write(dream::HEAD_FILE, &dream::head_md("2026-11-28", "相手は猫のミケと暮らしている。")).unwrap();
            v.write(
                &format!("{}/2026-11-27.md", dream::DIARY_DIR),
                &dream::diary_md(
                    "2026-11-27",
                    &dream::Extract {
                        diary: "雨の中を歩いて帰ってきたって。".into(),
                        summary: "雨の話。".into(),
                        facts: vec!["傘を持ち歩く".into()],
                        ..Default::default()
                    },
                    3,
                ),
            )
            .unwrap();
            let ask: dream::Asker = Arc::new(|_: &str, _: &str, _: usize, _: &AtomicBool| Err("使わない".to_string()));
            m.set_dream(ask, v, &mut notes);
        }
        (m, d)
    }

    fn list(m: &mut Memory) -> serde_json::Value {
        let (r, _) = m.page(&Ask::List, &mut Vec::new());
        assert_eq!(r.status, "200 OK");
        serde_json::from_str(&r.body).unwrap()
    }

    #[test]
    fn lists_and_forgets_turns_and_summaries() {
        let (mut m, d) = mem("turns", false);
        let mut notes = Vec::new();
        m.record_turn("ケーキを買ったよ", "いいね", &mut notes);
        m.record_turn("明日は雨かな", "傘を持っていけ", &mut notes);
        m.record_turn("おやすみ", "おやすみ", &mut notes);
        m.store.save_summary(&Summary { date: "2026-11-26".into(), text: "本屋に行ったって。".into(), turns: 2, ext: None }).unwrap();
        m.store.save_week("2026-W47", "週の話。", 3).unwrap();
        let j = list(&mut m);
        assert_eq!(j["turns"].as_array().unwrap().len(), 3);
        assert_eq!(j["days"][0]["text"], "本屋に行ったって。");
        assert_eq!(j["weeks"][0]["id"], "2026-W47");
        assert_eq!(j["dream"], false);
        assert!(j.get("facts").is_none());
        let t = &j["turns"][1];
        assert_eq!(t["heard"], "明日は雨かな");
        let h = t["h"].as_str().unwrap().to_string();
        let wrong = Target::Turn { date: "2026-11-28".into(), index: 0, mark: h.clone() };
        let (r, f) = m.page(&Ask::Forget(wrong), &mut notes);
        assert_eq!((r.status, f), ("409 Conflict", None), "印が合わなければ消さない");
        let (r, f) = m.page(&Ask::Forget(Target::Turn { date: "2026-11-28".into(), index: 1, mark: h }), &mut notes);
        assert_eq!(r.status, "200 OK");
        assert_eq!(f, Some(("明日は雨かな".into(), "傘を持っていけ".into())));
        let left: Vec<String> = m.store.read_turns("2026-11-28").unwrap().into_iter().map(|t| t.0).collect();
        assert_eq!(left, ["ケーキを買ったよ", "おやすみ"]);
        assert!(notes.iter().all(|n| !n.contains("明日は雨")), "記録に中身を書かない: {notes:?}");
        let (r, _) = m.page(&Ask::Forget(Target::Day("2026-11-26".into())), &mut notes);
        assert_eq!(r.status, "200 OK");
        assert!(m.store.read_summary("2026-11-26").unwrap().is_none());
        let (r, _) = m.page(&Ask::Forget(Target::Day("2026-11-26".into())), &mut notes);
        assert_eq!(r.status, "409 Conflict");
        let (r, _) = m.page(&Ask::Forget(Target::Week("2026-W47".into())), &mut notes);
        assert_eq!(r.status, "200 OK");
        assert!(m.store.read_week("2026-W47").unwrap().is_none());
        let (r, _) = m.page(&Ask::Forget(Target::Fact { index: 0, mark: "0".repeat(16) }), &mut notes);
        assert_eq!(r.status, "404 Not Found", "保管庫が無ければ断る");
        let (r, _) = m.page(&Ask::Diary("2026-11-27".into()), &mut notes);
        assert_eq!(r.status, "404 Not Found");
        let audit = fs::read_to_string(d.join("mem/audit.log")).unwrap();
        assert!(audit.contains("forget-page") && !audit.contains("雨"), "{audit}");
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn forgets_vault_lines_and_reads_diaries() {
        let (mut m, d) = mem("vault", true);
        let mut notes = Vec::new();
        let j = list(&mut m);
        assert_eq!(j["facts"].as_array().unwrap().len(), 2);
        assert_eq!(j["facts"][1]["text"], "辛いものが苦手");
        assert_eq!(j["threads"][1]["done"], true);
        assert_eq!(j["head"], "相手は猫のミケと暮らしている。");
        assert_eq!(j["diaries"], serde_json::json!(["2026-11-27"]));
        let h = j["facts"][1]["h"].as_str().unwrap().to_string();
        let (r, _) = m.page(&Ask::Forget(Target::Fact { index: 1, mark: h }), &mut notes);
        assert_eq!(r.status, "200 OK");
        let (_, v) = m.dream.as_ref().unwrap();
        let facts = v.read(dream::FACTS_FILE);
        assert!(facts.contains("猫のミケ") && !facts.contains("辛いもの") && facts.contains("> 説明"), "{facts}");
        let h = j["threads"][0]["h"].as_str().unwrap().to_string();
        let (r, _) = m.page(&Ask::Forget(Target::Thread { index: 0, mark: h }), &mut notes);
        assert_eq!(r.status, "200 OK");
        let (_, v) = m.dream.as_ref().unwrap();
        assert_eq!(dream::parse_items(&v.read(dream::THREADS_FILE)).len(), 1);
        m.take_head();
        let (r, _) = m.page(&Ask::Forget(Target::Head), &mut notes);
        assert_eq!(r.status, "200 OK");
        assert_eq!(m.take_head(), Some(None), "頭の中を空にしたら返事の作り手にも渡る");
        let (r, _) = m.page(&Ask::Diary("2026-11-27".into()), &mut notes);
        let j: serde_json::Value = serde_json::from_str(&r.body).unwrap();
        let text = j["text"].as_str().unwrap();
        assert!(text.starts_with("# 2026-11-27") && text.contains("雨の中を歩いて") && text.contains("- 傘を持ち歩く"), "{text}");
        assert!(!text.contains("tags:") && !text.contains("[["), "{text}");
        assert_eq!(m.page(&Ask::Diary("2026-11-26".into()), &mut notes).0.status, "404 Not Found");
        assert_eq!(m.page(&Ask::Diary("../x".into()), &mut notes).0.status, "400 Bad Request");
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn drop_item_skips_front_matter_and_checks_the_mark() {
        let md = "---\ntags: [a]\n- 前置きの行\n---\n# 見出し\n- 一つめ\n- 二つめ（[[2026-11-01]]）\n";
        assert!(drop_item(md, 1, &mark("一つめ")).is_none());
        let (out, it) = drop_item(md, 1, &mark("二つめ")).unwrap();
        assert_eq!(it.date, "2026-11-01");
        assert_eq!(out, "---\ntags: [a]\n- 前置きの行\n---\n# 見出し\n- 一つめ\n");
        assert!(drop_item(md, 2, &mark("x")).is_none());
    }

    #[test]
    fn targets_are_parsed_strictly() {
        let q = |pairs: &'static [(&'static str, &'static str)]| {
            move |k: &str| pairs.iter().find(|(a, _)| *a == k).map(|(_, v)| v.to_string())
        };
        let h = "0123456789abcdef";
        assert_eq!(
            parse_target("turn", &q(&[("date", "2026-11-28"), ("i", "2"), ("h", "0123456789abcdef")])),
            Some(Target::Turn { date: "2026-11-28".into(), index: 2, mark: h.into() })
        );
        assert_eq!(parse_target("turn", &q(&[("date", "../x"), ("i", "2"), ("h", "0123456789abcdef")])), None);
        assert_eq!(parse_target("fact", &q(&[("i", "x"), ("h", "0123456789abcdef")])), None);
        assert_eq!(parse_target("week", &q(&[("id", "2026-W47")])), Some(Target::Week("2026-W47".into())));
        assert_eq!(parse_target("month", &q(&[("id", "2026-W47")])), None);
        assert_eq!(parse_target("head", &q(&[])), Some(Target::Head));
        assert_eq!(parse_target("wipe", &q(&[])), None);
    }

    #[test]
    fn remote_times_out_and_drops_late_answers() {
        let r = Remote::new();
        let out = r.ask_within(Ask::List, Duration::from_millis(20));
        assert_eq!(out.status, "503 Service Unavailable");
        assert!(r.take().is_empty(), "待ちきれなかった頼みは残さない");
        r.answer(1, Reply::text("200 OK", "late"));
        let r2 = r.clone();
        let h = std::thread::spawn(move || r2.ask(Ask::Diary("2026-11-27".into())));
        let mut got = Vec::new();
        for _ in 0..200 {
            got = r.take();
            if !got.is_empty() {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].1, Ask::Diary("2026-11-27".into()));
        r.answer(got[0].0, Reply::text("200 OK", "ok"));
        assert_eq!(h.join().unwrap().body, "ok");
    }

    #[test]
    fn diary_voice_reads_the_latest_diary_in_lunas_words() {
        let (mut m, d) = mem("voice", true);
        let mut notes = Vec::new();
        assert_eq!(m.diary_say("日記読んで"), None, "既定オフ");
        m.set_diary_voice(true, &mut notes);
        let (say, note) = m.diary_say("日記読んで").unwrap();
        assert_eq!(say, "昨日の日記？しかたないな、読んであげる。雨の中を歩いて帰ってきたって。");
        assert!(!note.contains("雨"), "{note}");
        assert_eq!(m.diary_say("昨日の日記を読んでくれる？").unwrap().0, say);
        assert_eq!(m.diary_say("おとといの日記読んで").unwrap().0, super::diary::missing("おととい"));
        assert_eq!(m.diary_say("今日は日記を書いた"), None);
        let (mut off, d2) = mem("voice-off", false);
        off.set_diary_voice(true, &mut notes);
        assert!(notes.iter().any(|n| n.contains("--memory-dream があるときだけ")));
        assert_eq!(off.diary_say("日記読んで"), None);
        let _ = fs::remove_dir_all(&d);
        let _ = fs::remove_dir_all(&d2);
    }
}
