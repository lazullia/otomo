//! チャットで覚える「居ていいチャンネル」。オーナーがチャットに「ここにいて」と書くと、オーナーが今いる
//! ボイスチャンネルを覚え、`shared_channel_ids` と同じく、ほかの人がいても居座る。「ここは出ていいよ」で忘れる。
//! 覚えたチャンネルは設定の隣のファイル（[`file_for`]。1 行に 1 つの ID）に置き、立て直しても残る。
//! 決まった言い方だけを受ける（ふだんのチャットの文で取り違えないため）。受けた文は companion へ渡さない。
use std::path::{Path, PathBuf};

/// チャットの決まった言い方
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cmd {
    /// 今いるボイスチャンネルを、居ていいチャンネルに足す
    Stay,
    /// 今いるボイスチャンネルを、覚えたものから外す
    Go,
}

const STAY: &[&str] = &[
    "ここにいて",
    "ここにいていい",
    "ここにいていいよ",
    "ここに居て",
    "ここに居ていい",
    "ここに居ていいよ",
    "ここにいてもいい",
    "ここにいてもいいよ",
    "ここに残って",
    "ここに残っていい",
    "ここに残っていいよ",
];
const GO: &[&str] = &[
    "ここは出て",
    "ここは出ていい",
    "ここは出ていいよ",
    "ここにいなくていい",
    "ここにいなくていいよ",
    "ここに居なくていい",
    "ここに居なくていいよ",
    "ここは出てね",
];

/// 決まった言い方か。頭の呼びかけ（「ルナ」）・区切り・終わりの記号と「ね」は見ない。それ以外は全体が一致したときだけ
pub fn parse(text: &str) -> Option<Cmd> {
    let mut s: String = text.chars().filter(|c| !c.is_whitespace()).collect();
    for head in ["ルナ", "るな"] {
        if let Some(r) = s.strip_prefix(head) {
            s = r.to_string();
        }
    }
    let s = s.trim_matches(|c: char| "、。,.!！?？〜ー~".contains(c));
    let bare = s.strip_suffix('ね').unwrap_or(s);
    let is = |list: &[&str]| list.contains(&s) || list.contains(&bare);
    if is(STAY) {
        Some(Cmd::Stay)
    } else if is(GO) {
        Some(Cmd::Go)
    } else {
        None
    }
}

/// 設定ファイル（`…/discord-bridge.json`）の隣の、覚えたチャンネルの置き場（`…/discord-bridge-shared.txt`）
pub fn file_for(config: &Path) -> PathBuf {
    let stem = config.file_stem().and_then(|s| s.to_str()).unwrap_or("discord-bridge");
    config.with_file_name(format!("{stem}-shared.txt"))
}

/// 覚えたチャンネル
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Learned {
    pub ids: Vec<u64>,
}

impl Learned {
    /// 読む。無ければ空。数でない行（`#` の注など）は飛ばす
    pub fn load(path: &Path) -> Learned {
        let src = std::fs::read_to_string(path).unwrap_or_default();
        let mut ids = Vec::new();
        for l in src.lines() {
            if let Ok(id) = l.trim().parse::<u64>() {
                if !ids.contains(&id) {
                    ids.push(id);
                }
            }
        }
        Learned { ids }
    }

    /// 書く（同じ場所の一時ファイルに書いてから置き換える。途中で落ちても前のものが残る）
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        let mut s = String::from("# discord-bridge がチャットの「ここにいて」で覚えたボイスチャンネル（1 行に 1 つ）\n");
        for id in &self.ids {
            s.push_str(&format!("{id}\n"));
        }
        let tmp = path.with_extension("txt.tmp");
        std::fs::write(&tmp, s)?;
        std::fs::rename(&tmp, path)
    }

    /// 足す。もうあれば false
    pub fn add(&mut self, id: u64) -> bool {
        if self.ids.contains(&id) {
            return false;
        }
        self.ids.push(id);
        true
    }

    /// 外す。無ければ false
    pub fn remove(&mut self, id: u64) -> bool {
        let n = self.ids.len();
        self.ids.retain(|&x| x != id);
        self.ids.len() != n
    }
}

/// 居座ってよいチャンネル（設定の `shared_channel_ids` と覚えたもの）
pub fn merged(cfg: &[u64], learned: &Learned) -> Vec<u64> {
    let mut v = cfg.to_vec();
    for &id in &learned.ids {
        if !v.contains(&id) {
            v.push(id);
        }
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_fixed_phrases_are_commands() {
        for t in ["ここにいて", "ルナ、ここにいていいよ", "ここにいていいよ！", "ここにいてね", "ここに残っていいよ。", " ここに居て "] {
            assert_eq!(parse(t), Some(Cmd::Stay), "{t}");
        }
        for t in ["ここは出ていいよ", "ルナ ここにいなくていいよ", "ここは出てね", "ここは出て！"] {
            assert_eq!(parse(t), Some(Cmd::Go), "{t}");
        }
        for t in ["ここにいてくれてありがとう", "今日はここにいていいか迷った", "出ていいよ", "いて", "ここにいてほしいって言われた", ""] {
            assert_eq!(parse(t), None, "{t}");
        }
    }

    #[test]
    fn the_file_sits_next_to_the_config_and_survives_a_round_trip() {
        assert_eq!(file_for(Path::new("/T/config/discord-bridge.json")), PathBuf::from("/T/config/discord-bridge-shared.txt"));
        let d = std::env::temp_dir().join(format!("dc-stay-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let p = d.join("discord-bridge-shared.txt");
        assert_eq!(Learned::load(&p), Learned::default(), "無ければ空");
        let mut l = Learned::default();
        assert!(l.add(12));
        assert!(!l.add(12), "同じものは足さない");
        assert!(l.add(34));
        l.save(&p).unwrap();
        assert_eq!(Learned::load(&p).ids, vec![12, 34]);
        std::fs::write(&p, "# 注\n12\nごみ\n12\n56\n").unwrap();
        assert_eq!(Learned::load(&p).ids, vec![12, 56], "注・数でない行・重なりは飛ばす");
        assert!(l.remove(12));
        assert!(!l.remove(99));
        assert_eq!(l.ids, vec![34]);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn merged_keeps_config_first_without_repeats() {
        let l = Learned { ids: vec![2, 3] };
        assert_eq!(merged(&[1, 2], &l), vec![1, 2, 3]);
        assert_eq!(merged(&[], &Learned::default()), Vec::<u64>::new());
    }
}
