//! r113: 台本・題材のファイルを、ブラウザから置き場（`--story-dir`、既定 `$DC_TRIAL/stories`）へ置く。
//! オーナーの話（2026-11-12）「台本を置く場所を Windows 側から置ける場所にしたい」、選んだもの「iPad 用の頁に台本を置く欄を足す」。
//!
//! - `--web-view` の待ち受けに `/stories?k=合言葉` の頁を足す（合言葉が要るのは今までの頁と同じ）
//! - 置けるのは `*.md`・`*.txt` だけ。名前に `/`・`\`・制御文字は使えない。頭が `.` の名前も置けない（おやすみモードが読まない名前のため）
//! - 中身は UTF-8 だけ（頭の BOM は外す。Windows のメモ帳が付けることがある）。大きさは `MAX_BYTES` まで
//! - 同じ名前があれば、頁で確かめてから置き換える。書くときは `.名前.tmp` に 0600 で書いてから名前を替える
//! - 記録には大きさと置き換えたかどうかだけを書く（名前・中身は書かない）
//! - r159: `--script-read` のときは、一覧のそれぞれに「読む」、読んでいる間は名前・段落の進み・「一時停止」「止める」を出す
//! - 一覧のそれぞれに「消す」（頁で確かめてから `POST /stories/delete?name=…`）。消せるのは一覧に出るもの（置ける名前の
//!   ふつうのファイル）だけ。読んでいる最中の台本を消しても、読み上げは始めに読んだ中身で最後まで続く。記録には名前を書かない

use std::path::Path;

/// 1 つのファイルの大きさの上限（バイト）
pub const MAX_BYTES: usize = 256 * 1024;
/// 名前の字数の上限
pub const MAX_NAME_CHARS: usize = 80;

#[derive(Debug, PartialEq, Eq)]
pub enum PutErr {
    /// 名前が使えない（理由）
    BadName(&'static str),
    /// 大きすぎる
    TooBig,
    /// UTF-8 ではない
    NotUtf8,
    /// 中身が空
    Empty,
    /// 同じ名前がある（置き換えるなら replace）
    Exists,
    /// 消すものが無い
    Missing,
    /// 書けない
    Io(String),
}

impl PutErr {
    /// 頁に出す説明
    pub fn message(&self) -> String {
        match self {
            PutErr::BadName(why) => format!("この名前は使えません（{why}）"),
            PutErr::TooBig => format!("大きすぎます（{} KB まで）", MAX_BYTES / 1024),
            PutErr::NotUtf8 => "文字コードが UTF-8 ではありません。メモ帳なら「名前を付けて保存」で UTF-8 を選んでください".into(),
            PutErr::Empty => "中身が空です".into(),
            PutErr::Exists => "同じ名前のファイルがあります".into(),
            PutErr::Missing => "そのファイルはありません".into(),
            PutErr::Io(e) => format!("保存できませんでした（{e}）"),
        }
    }
    /// HTTP の返事の番号
    pub fn status(&self) -> &'static str {
        match self {
            PutErr::Exists => "409 Conflict",
            PutErr::Missing => "404 Not Found",
            PutErr::TooBig => "413 Payload Too Large",
            PutErr::Io(_) => "500 Internal Server Error",
            _ => "400 Bad Request",
        }
    }
}

/// 置ける名前か。使えるなら前後の空白を落とした名前
pub fn check_name(name: &str) -> Result<String, PutErr> {
    let n = name.trim();
    if n.is_empty() {
        return Err(PutErr::BadName("空"));
    }
    if n.chars().count() > MAX_NAME_CHARS {
        return Err(PutErr::BadName("長すぎる"));
    }
    if n.contains(['/', '\\']) || n.chars().any(|c| c.is_control()) {
        return Err(PutErr::BadName("/ や \\ などは使えない"));
    }
    if n.starts_with('.') {
        return Err(PutErr::BadName("頭に . は使えない"));
    }
    let lower = n.to_ascii_lowercase();
    let stem = lower
        .strip_suffix(".md")
        .or_else(|| lower.strip_suffix(".txt"))
        .ok_or(PutErr::BadName(".md か .txt だけ"))?;
    if stem.trim().is_empty() {
        return Err(PutErr::BadName("拡張子だけ"));
    }
    Ok(n.to_string())
}

/// 置き場のファイル（おやすみモードが読むもの）の名前と大きさ。名前順
pub fn list(dir: &Path) -> Vec<(String, u64)> {
    let mut v: Vec<(String, u64)> = std::fs::read_dir(dir)
        .map(|rd| {
            rd.flatten()
                .filter_map(|e| {
                    let n = e.file_name().into_string().ok()?;
                    let ok = (n.ends_with(".md") || n.ends_with(".txt")) && !n.starts_with('.');
                    let m = e.metadata().ok().filter(|m| m.is_file())?;
                    ok.then_some((n, m.len()))
                })
                .collect()
        })
        .unwrap_or_default();
    v.sort();
    v
}

/// 置いた結果: (置いた名前, 置き換えたか)
pub fn put(dir: &Path, name: &str, body: &[u8], replace: bool) -> Result<(String, bool), PutErr> {
    let name = check_name(name)?;
    if body.len() > MAX_BYTES {
        return Err(PutErr::TooBig);
    }
    let body = body.strip_prefix(b"\xef\xbb\xbf").unwrap_or(body);
    let text = std::str::from_utf8(body).map_err(|_| PutErr::NotUtf8)?;
    if text.trim().is_empty() {
        return Err(PutErr::Empty);
    }
    let path = dir.join(&name);
    let existed = path.exists();
    if existed && !replace {
        return Err(PutErr::Exists);
    }
    let tmp = dir.join(format!(".{name}.tmp"));
    let write = || -> std::io::Result<()> {
        use std::io::Write;
        let mut f = crate::run::open_private(&tmp, false)?;
        f.write_all(text.as_bytes())?;
        f.sync_all()?;
        std::fs::rename(&tmp, &path)
    };
    write().map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        PutErr::Io(e.kind().to_string())
    })?;
    Ok((name, existed))
}

/// 置き場のファイルを消す。消した名前
pub fn remove(dir: &Path, name: &str) -> Result<String, PutErr> {
    let name = check_name(name)?;
    let path = dir.join(&name);
    // リンクはたどらない（一覧に出るふつうのファイルだけ）
    match std::fs::symlink_metadata(&path) {
        Ok(m) if m.is_file() => {}
        _ => return Err(PutErr::Missing),
    }
    std::fs::remove_file(&path).map_err(|e| PutErr::Io(e.kind().to_string()))?;
    Ok(name)
}

/// 一覧を JSON に（名前は JSON の文字列にする）
pub fn list_json(files: &[(String, u64)]) -> String {
    let esc = |s: &str| {
        let mut o = String::with_capacity(s.len() + 2);
        for c in s.chars() {
            match c {
                '"' => o.push_str("\\\""),
                '\\' => o.push_str("\\\\"),
                c if (c as u32) < 0x20 => o.push_str(&format!("\\u{:04x}", c as u32)),
                c => o.push(c),
            }
        }
        o
    };
    let items: Vec<String> = files
        .iter()
        .map(|(n, b)| format!("{{\"name\":\"{}\",\"bytes\":{b}}}", esc(n)))
        .collect();
    format!("{{\"files\":[{}]}}", items.join(","))
}

pub const PAGE: &str = r#"<!doctype html><html lang="ja"><head><meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1"><title>台本を置く</title>
<style>:root{color-scheme:light dark}body{font:16px/1.6 sans-serif;max-width:640px;margin:24px auto;padding:0 16px}
#drop{border:2px dashed #8888;border-radius:12px;padding:32px 16px;text-align:center}#drop.on{background:#8882}
li{margin:2px 0}.s{color:#888;font-size:13px}#msg div{margin:4px 0}.ng{color:#c33}.ok{color:#383}
li.p{display:flex;align-items:center;gap:12px;margin:10px 0;font-size:20px}li.p span.n{flex:1;word-break:break-all}
button.b{font-size:20px;min-height:52px;min-width:96px;padding:10px 18px;border:0;border-radius:12px;background:#36c;color:#fff}
button.g{background:#888}button.x{font-size:15px;min-height:40px;padding:6px 12px;border:1px solid #c338;border-radius:10px;background:none;color:#c33}li.p button.x{font-size:17px;min-height:52px}#now{display:none;border:2px solid #36c;border-radius:14px;padding:16px;margin:16px 0;font-size:22px}
#now .t{font-size:26px;font-weight:bold;word-break:break-all}#now .r{margin:8px 0 14px}#now div.c{display:flex;gap:14px;flex-wrap:wrap}</style></head>
<body><h1 style="font-size:20px">台本を置く・読む</h1>
<p class="s">.md か .txt（UTF-8）。1 つのファイルが 1 つの題材・台本になります。名前に「台本」があるか、長いもの（800 字より長い）は、そのまま読み上げます。</p>
<div id="drop">ここにファイルを落とす<br>または <input type="file" id="f" accept=".md,.txt,text/plain,text/markdown" multiple></div>
<div id="now"><div id="nt" class="t"></div><div id="nr" class="r"></div><div class="c"><button class="b" id="pz">一時停止</button><button class="b g" id="st">止める</button></div></div>
<div id="msg"></div><h2 style="font-size:17px">置いてあるもの</h2><ul id="list"><li class="s">読み込み中…</li></ul>
<script>
const k=new URLSearchParams(location.search).get("k")||"";const q="k="+encodeURIComponent(k);
const msg=(t,ok)=>{const d=document.createElement("div");d.className=ok?"ok":"ng";d.textContent=t;document.getElementById("msg").prepend(d)};
const load=async()=>{const ul=document.getElementById("list");try{const r=await fetch("stories/list?"+q,{cache:"no-store"});const j=await r.json();ul.textContent="";
if(!j.files.length){ul.innerHTML='<li class="s">まだありません</li>';return}
for(const f of j.files){const li=document.createElement("li");const s=document.createElement("span");s.className="s";s.textContent=" ("+Math.max(1,Math.round(f.bytes/1024))+" KB)";
const x=document.createElement("button");x.className="x";x.textContent="消す";x.onclick=()=>del(f.name);
if(play){li.className="p";const n=document.createElement("span");n.className="n";n.textContent=f.name;n.append(s);const b=document.createElement("button");b.className="b";b.textContent="読む";b.onclick=()=>ctl("play","&name="+encodeURIComponent(f.name));li.append(n,b,x)}
else{li.textContent=f.name+" ";li.append(s," ",x)}ul.append(li)}}
catch(e){ul.innerHTML='<li class="ng">一覧を読めませんでした</li>'}};
// r159: --script-read のときだけ「読む」（様子が 404 ならオフ）。様子は名前と段落の数だけ
let play=false,st={state:"idle"};
const ctl=async(c,x)=>{try{const r=await fetch("stories/"+c+"?"+q+(x||""),{method:"POST",cache:"no-store"});if(!r.ok)msg("できませんでした（"+await r.text()+"）",false);else show(await r.json())}catch(e){msg("送れませんでした",false)}};
const show=(j)=>{const was=st.state;st=j;const nw=document.getElementById("now"),on=j.state==="playing"||j.state==="paused"||j.state==="starting";
nw.style.display=(on||j.last||j.error)&&play?"block":"none";document.getElementById("nt").textContent=j.name||"";
document.getElementById("nr").textContent=j.error?("読めませんでした: "+j.error):j.state==="starting"?"読み始めます…":j.state==="paused"?("一時停止中 "+j.index+" / "+j.total+" 段落"):on?("読んでいます "+j.index+" / "+j.total+" 段落"):j.last==="end"?"読み終えました":"止めました";
const pz=document.getElementById("pz");pz.style.display=on?"":"none";document.getElementById("st").style.display=on?"":"none";pz.textContent=j.state==="paused"?"再開":"一時停止"};
document.getElementById("pz").onclick=()=>ctl(st.state==="paused"?"resume":"pause");document.getElementById("st").onclick=()=>ctl("stop");
const poll=async()=>{try{const r=await fetch("stories/status?"+q,{cache:"no-store"});if(r.status===404){play=false;return}if(r.ok){const first=!play;play=true;show(await r.json());if(first)load()}}catch(e){}setTimeout(poll,1000)};
const send=async(file,replace)=>{const r=await fetch("stories/put?"+q+"&name="+encodeURIComponent(file.name)+(replace?"&replace=1":""),{method:"POST",body:file});
const t=await r.text();if(r.status===409&&!replace){if(confirm("「"+file.name+"」はもうあります。置き換えますか？"))return send(file,true);msg("「"+file.name+"」は置き換えませんでした",false);return}
msg((r.ok?"置きました: ":"置けませんでした: ")+file.name+(r.ok?"":"（"+t+"）"),r.ok)};
const del=async(name)=>{if(!confirm("「"+name+"」を消しますか？（元に戻せません）"))return;try{const r=await fetch("stories/delete?"+q+"&name="+encodeURIComponent(name),{method:"POST",cache:"no-store"});
msg(r.ok?"消しました: "+name:"消せませんでした: "+name+"（"+await r.text()+"）",r.ok)}catch(e){msg("送れませんでした: "+name,false)}load()};
const many=async(fs)=>{for(const f of fs){try{await send(f,false)}catch(e){msg("送れませんでした: "+f.name,false)}}load()};
document.getElementById("f").onchange=e=>{many([...e.target.files]);e.target.value=""};
const d=document.getElementById("drop");d.ondragover=e=>{e.preventDefault();d.classList.add("on")};d.ondragleave=()=>d.classList.remove("on");
d.ondrop=e=>{e.preventDefault();d.classList.remove("on");many([...e.dataTransfer.files])};load();poll();
</script></body></html>"#;

#[cfg(test)]
mod tests {
    use super::*;

    fn tmpdir(tag: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("dc-drop-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn names_are_checked() {
        assert_eq!(check_name(" 03_森の話.md ").unwrap(), "03_森の話.md");
        assert!(check_name("a.TXT").is_ok());
        for bad in [
            "", "a.doc", "../x.md", "a/b.md", "a\\b.md", ".x.md", ".md", "a\n.md",
        ] {
            assert!(check_name(bad).is_err(), "{bad:?}");
        }
        assert!(check_name(&format!("{}.md", "あ".repeat(80))).is_err());
    }

    #[test]
    fn put_writes_0600_and_asks_before_replacing() {
        let d = tmpdir("put");
        assert_eq!(
            put(&d, "a.md", "一つめ。".as_bytes(), false),
            Ok(("a.md".into(), false))
        );
        assert_eq!(
            put(&d, "a.md", "二つめ。".as_bytes(), false),
            Err(PutErr::Exists)
        );
        assert_eq!(std::fs::read_to_string(d.join("a.md")).unwrap(), "一つめ。");
        assert_eq!(
            put(&d, "a.md", "二つめ。".as_bytes(), true),
            Ok(("a.md".into(), true))
        );
        assert_eq!(std::fs::read_to_string(d.join("a.md")).unwrap(), "二つめ。");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let m = std::fs::metadata(d.join("a.md"))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(m & 0o777, 0o600);
        }
        // BOM は外す
        put(&d, "b.txt", b"\xef\xbb\xbf\xe3\x81\x82", false).unwrap();
        assert_eq!(std::fs::read(d.join("b.txt")).unwrap(), "あ".as_bytes());
        // Shift_JIS（「あ」）・空・大きすぎ
        assert_eq!(put(&d, "c.md", b"\x82\xa0", false), Err(PutErr::NotUtf8));
        assert_eq!(put(&d, "c.md", b" \n", false), Err(PutErr::Empty));
        assert_eq!(
            put(&d, "c.md", &vec![b'a'; MAX_BYTES + 1], false),
            Err(PutErr::TooBig)
        );
        assert!(!d.join("c.md").exists());
        // 一覧は読むものだけ（作りかけ・ほかの拡張子は出さない）
        std::fs::write(d.join(".x.md.tmp"), "x").unwrap();
        std::fs::write(d.join("z.json"), "{}").unwrap();
        let l = list(&d);
        assert_eq!(
            l.iter().map(|x| x.0.as_str()).collect::<Vec<_>>(),
            ["a.md", "b.txt"]
        );
        assert_eq!(
            list_json(&[("「\"」.md".into(), 3)]),
            r#"{"files":[{"name":"「\"」.md","bytes":3}]}"#
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn remove_deletes_only_listed_files() {
        let d = tmpdir("rm");
        put(&d, "a.md", "一つめ。".as_bytes(), false).unwrap();
        std::fs::write(d.join("z.json"), "{}").unwrap();
        std::fs::create_dir(d.join("sub.md")).unwrap();
        assert_eq!(remove(&d, " a.md "), Ok("a.md".into()));
        assert!(!d.join("a.md").exists());
        assert_eq!(remove(&d, "a.md"), Err(PutErr::Missing));
        assert_eq!(remove(&d, "sub.md"), Err(PutErr::Missing), "フォルダは消さない");
        assert!(d.join("sub.md").is_dir());
        for bad in ["z.json", "../a.md", ".x.md"] {
            assert!(matches!(remove(&d, bad), Err(PutErr::BadName(_))), "{bad:?}");
        }
        assert!(d.join("z.json").exists());
        #[cfg(unix)]
        {
            let out = tmpdir("rm-out");
            std::fs::write(out.join("t.md"), "外").unwrap();
            std::os::unix::fs::symlink(out.join("t.md"), d.join("l.md")).unwrap();
            assert_eq!(remove(&d, "l.md"), Err(PutErr::Missing), "リンクはたどらない");
            assert!(out.join("t.md").exists());
            let _ = std::fs::remove_dir_all(&out);
        }
        let _ = std::fs::remove_dir_all(&d);
    }
}
