//! r42: フォルダ（.eml）と Maildir（new/・cur/）を見て、新着を見つける。
//! 新着の鍵は Message-ID のハッシュ（無ければファイル名＋更新時刻）。覚えるのはメモリだけ。
use std::collections::HashSet;
use std::path::{Path, PathBuf};

pub struct Scanner {
    pub dirs: Vec<String>,
    pub max_bytes: u64,
    seen: HashSet<u64>,
    pub started: bool,
}

pub struct Found {
    pub path: PathBuf,
    pub key: u64,
    pub raw: Vec<u8>,
}

/// 1 回の見回りの数
#[derive(Debug, Default, Clone, Copy)]
pub struct Counts {
    pub files: usize,
    pub new: usize,
    pub too_big: usize,
    pub unreadable: usize,
}

fn files_in(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let md = ["new", "cur"].map(|s| dir.join(s));
    let maildir = md.iter().any(|p| p.is_dir());
    let list: Vec<PathBuf> = if maildir {
        md.to_vec()
    } else {
        vec![dir.to_path_buf()]
    };
    for d in list {
        let Ok(rd) = std::fs::read_dir(&d) else {
            continue;
        };
        for e in rd.flatten() {
            let p = e.path();
            let name = e.file_name().to_string_lossy().to_string();
            if name.starts_with('.') || !p.is_file() {
                continue;
            }
            if maildir || p.extension().is_some_and(|x| x.eq_ignore_ascii_case("eml")) {
                out.push(p);
            }
        }
    }
    out.sort();
    out
}

pub fn key_of(raw: &[u8], path: &Path, mtime: u64) -> u64 {
    let head_end = raw
        .windows(2)
        .position(|w| w == b"\n\n")
        .unwrap_or(raw.len().min(65536));
    let head = String::from_utf8_lossy(&raw[..head_end]).replace("\r\n", "\n");
    let hs = crate::mime::parse_headers(&head);
    match hs
        .iter()
        .find(|(k, _)| k == "message-id")
        .map(|(_, v)| v.trim())
        .filter(|v| !v.is_empty())
    {
        Some(id) => crate::fnv(format!("id:{id}").as_bytes()),
        None => {
            // Maildir は cur/ へ移ると名前の「:2,」以降が変わるので、その前だけを使う
            let n = path
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default();
            let base = n.split(':').next().unwrap_or("");
            crate::fnv(format!("f:{base}:{mtime}").as_bytes())
        }
    }
}

impl Scanner {
    pub fn new(dirs: Vec<String>, max_bytes: u64) -> Self {
        Self {
            dirs,
            max_bytes,
            seen: HashSet::new(),
            started: false,
        }
    }

    /// 見回る。初回で `skip_existing` なら、あったものは既読にして返さない
    pub fn scan(&mut self, skip_existing: bool) -> (Vec<Found>, Counts) {
        let first = !self.started;
        self.started = true;
        let mut c = Counts::default();
        let mut out = Vec::new();
        for d in &self.dirs {
            for p in files_in(Path::new(d)) {
                c.files += 1;
                let Ok(meta) = std::fs::metadata(&p) else {
                    c.unreadable += 1;
                    continue;
                };
                if meta.len() > self.max_bytes {
                    c.too_big += 1;
                    continue;
                }
                let mtime = meta
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map(|d| d.as_secs())
                    .unwrap_or(0);
                let Ok(raw) = std::fs::read(&p) else {
                    c.unreadable += 1;
                    continue;
                };
                let key = key_of(&raw, &p, mtime);
                if !self.seen.insert(key) || (first && skip_existing) {
                    continue;
                }
                c.new += 1;
                out.push(Found { path: p, key, raw });
            }
        }
        (out, c)
    }
}
