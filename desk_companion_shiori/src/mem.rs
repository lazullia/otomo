//! メモリの空きを見る（試験・夜間処理の前に呼ぶ）。会話の本文は扱わない。

use std::process::Command;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TopicSpan {
    pub start: usize,
    pub end: usize,
    pub n_sentences: usize,
    pub piece_breaks: usize,
}

/// `vm_stat` / `memory_pressure` から読んだページ数。
/// 空きは pages free + inactive + purgeable + speculative（すぐ返せそうな分）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemStats {
    pub page_size: u64,
    pub pages_total: Option<u64>,
    pub pages_free: u64,
    pub pages_inactive: u64,
    pub pages_purgeable: u64,
    pub pages_speculative: u64,
}

impl MemStats {
    pub fn available_pages(&self) -> u64 {
        self.pages_free
            .saturating_add(self.pages_inactive)
            .saturating_add(self.pages_purgeable)
            .saturating_add(self.pages_speculative)
    }

    pub fn available_mb(&self) -> u64 {
        if self.page_size == 0 {
            return 0;
        }
        self.available_pages().saturating_mul(self.page_size) / (1024 * 1024)
    }

    /// 総ページに対する空きの割合（切り下げ、0–100）。総ページが無いときは None。
    pub fn available_pct(&self) -> Option<u32> {
        let total = self.pages_total?;
        if total == 0 {
            return None;
        }
        let p = (self.available_pages() as u128 * 100 / total as u128) as u32;
        Some(p.min(100))
    }
}

fn parse_u64_prefix(s: &str) -> Option<u64> {
    let n: String = s.trim().chars().take_while(|c| c.is_ascii_digit()).collect();
    if n.is_empty() {
        None
    } else {
        n.parse().ok()
    }
}

fn pages_after_label(line: &str, label: &str) -> Option<u64> {
    parse_u64_prefix(line.split(label).nth(1)?)
}

/// `vm_stat` と `memory_pressure` のどちらでも読む。
/// 総ページは「The system has … (N pages …)」があればそこから。無ければ `total_pages`。
pub fn parse_mem_stats(s: &str, total_pages: Option<u64>) -> Option<MemStats> {
    let mut page_size: Option<u64> = None;
    let mut pages_total = total_pages;
    let mut pages_free: Option<u64> = None;
    let mut pages_inactive = 0u64;
    let mut pages_purgeable = 0u64;
    let mut pages_speculative = 0u64;
    let mut saw_any = false;

    for line in s.lines() {
        let line = line.trim();
        if let Some(rest) = line.split("page size of ").nth(1) {
            if let Some(v) = parse_u64_prefix(rest) {
                page_size = Some(v);
            }
        }
        if let Some(rest) = line.split("The system has ").nth(1) {
            if let Some(paren) = rest.split('(').nth(1) {
                if let Some(v) = parse_u64_prefix(paren) {
                    pages_total = Some(v);
                }
            }
        }
        if let Some(v) = pages_after_label(line, "Pages free:") {
            pages_free = Some(v);
            saw_any = true;
        }
        if let Some(v) = pages_after_label(line, "Pages inactive:") {
            pages_inactive = v;
            saw_any = true;
        }
        if let Some(v) = pages_after_label(line, "Pages purgeable:") {
            pages_purgeable = v;
            saw_any = true;
        }
        if let Some(v) = pages_after_label(line, "Pages speculative:") {
            pages_speculative = v;
            saw_any = true;
        }
    }

    if !saw_any {
        return None;
    }
    Some(MemStats {
        page_size: page_size.unwrap_or(16384),
        pages_total,
        pages_free: pages_free.unwrap_or(0),
        pages_inactive,
        pages_purgeable,
        pages_speculative,
    })
}

fn macos_total_pages(page_size: u64) -> Option<u64> {
    if page_size == 0 {
        return None;
    }
    let o = Command::new("sysctl").args(["-n", "hw.memsize"]).output().ok()?;
    if !o.status.success() && o.stdout.is_empty() {
        return None;
    }
    let bytes: u64 = String::from_utf8_lossy(&o.stdout).trim().parse().ok()?;
    Some(bytes / page_size)
}

fn macos_mem_stats_from(cmds: &[&str]) -> Option<MemStats> {
    for cmd in cmds {
        let Ok(o) = Command::new(cmd).output() else {
            continue;
        };
        if o.stdout.is_empty() {
            continue;
        }
        let s = String::from_utf8_lossy(&o.stdout);
        if let Some(mut st) = parse_mem_stats(&s, None) {
            if st.pages_total.is_none() {
                st.pages_total = macos_total_pages(st.page_size);
            }
            return Some(st);
        }
    }
    None
}

/// 今の空き（`vm_stat`。失敗したら `memory_pressure`）。
pub fn macos_mem_stats() -> Option<MemStats> {
    macos_mem_stats_from(&["vm_stat", "memory_pressure"])
}

/// 空き割合（0–100）。取れなければ None。
pub fn macos_free_pct() -> Option<u32> {
    macos_mem_stats()?.available_pct()
}

/// おおまかな空き（MB）。取れなければ None。
pub fn macos_free_mb() -> Option<u64> {
    Some(macos_mem_stats()?.available_mb())
}

/// `min_pct` 未満なら載せない。`min_mb` が 0 より大きいときだけ、空き MB でも見る。
pub fn stats_are_tight(stats: &MemStats, min_pct: u32, min_mb: u64) -> bool {
    if stats.available_pct().is_some_and(|p| p < min_pct) {
        return true;
    }
    if min_mb > 0 && stats.available_mb() < min_mb {
        return true;
    }
    false
}

/// 既定: 空き（free+inactive+purgeable+speculative）が 10% 未満なら載せない。
/// `min_mb` が 0 なら MB では見ない。
pub fn memory_is_tight(min_pct: u32, min_mb: u64) -> bool {
    match macos_mem_stats() {
        Some(st) => stats_are_tight(&st, min_pct, min_mb),
        None => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const VM_STAT: &str = "\
Mach Virtual Memory Statistics: (page size of 16384 bytes)
Pages free:                                     9259.
Pages active:                                 158396.
Pages inactive:                               174401.
Pages speculative:                              2918.
Pages throttled:                                   0.
Pages wired down:                            1270097.
Pages purgeable:                                   4.
";

    const PRESSURE: &str = "\
The system has 34359738368 (2097152 pages with a page size of 16384).

Stats:
Pages free: 9259
Pages purgeable: 4
Pages purged: 33920863

Page Q counts:
Pages active: 158396
Pages inactive: 174401
Pages speculative: 2918
Pages wired down: 1270097

System-wide memory free percentage: 15%
";

    // free+inactive+purgeable+speculative = 9259+174401+4+2918 = 186582 pages
    // 186582 * 16384 / 1024 / 1024 = 2915 MB
    // 186582 / 2097152 * 100 = 8% (floor)

    #[test]
    fn parse_vm_stat_available_not_just_pages_free() {
        let st = parse_mem_stats(VM_STAT, Some(2_097_152)).unwrap();
        assert_eq!(st.page_size, 16384);
        assert_eq!(st.pages_free, 9259);
        assert_eq!(st.pages_inactive, 174401);
        assert_eq!(st.pages_purgeable, 4);
        assert_eq!(st.pages_speculative, 2918);
        assert_eq!(st.available_pages(), 186_582);
        assert_eq!(st.available_mb(), 2915);
        assert_eq!(st.available_pct(), Some(8));
        // 古い「Pages free だけ」なら 144 MB / 0%
        assert_eq!(st.pages_free * st.page_size / (1024 * 1024), 144);
    }

    #[test]
    fn parse_memory_pressure_includes_total() {
        let st = parse_mem_stats(PRESSURE, None).unwrap();
        assert_eq!(st.pages_total, Some(2_097_152));
        assert_eq!(st.page_size, 16384);
        assert_eq!(st.available_pages(), 186_582);
        assert_eq!(st.available_mb(), 2915);
        assert_eq!(st.available_pct(), Some(8));
    }

    #[test]
    fn ten_percent_decides_when_min_mb_is_zero() {
        let st = parse_mem_stats(PRESSURE, None).unwrap();
        assert!(stats_are_tight(&st, 10, 0), "8% < 10%");
        assert!(stats_are_tight(&st, 20, 0));
        assert!(!stats_are_tight(&st, 8, 0), "8% は 8 未満ではない");
        // 1500 MB は新しい測り方では超えている。0 なら MB では見ない
        assert!(st.available_mb() > 1500);
        assert!(stats_are_tight(&st, 10, 1500), "割合が先に足りない");
        assert!(!stats_are_tight(&st, 8, 0));
        assert!(!stats_are_tight(&st, 8, 1500), "8% 以上かつ 2915>=1500");
        // min_mb を付けたときだけ MB でも見る
        let mut low_mb = st.clone();
        low_mb.pages_inactive = 0;
        low_mb.pages_purgeable = 0;
        low_mb.pages_speculative = 0;
        // pages free 9259 → 144 MB、0%
        assert_eq!(low_mb.available_mb(), 144);
        assert!(stats_are_tight(&low_mb, 10, 0));
        // 割合は足りるが MB 不足
        let mut high_pct = st.clone();
        high_pct.pages_free = 200_000;
        high_pct.pages_inactive = 100_000;
        // 300000 pages = 4687 MB, 14%
        assert_eq!(high_pct.available_pct(), Some(14));
        assert!(!stats_are_tight(&high_pct, 10, 0));
        assert!(stats_are_tight(&high_pct, 10, 5000), "MB 敷居を付けたときだけ");
    }

    #[test]
    fn missing_optional_fields_default_to_zero() {
        let s = "page size of 16384\nPages free: 1000.\n";
        let st = parse_mem_stats(s, Some(10_000)).unwrap();
        assert_eq!(st.pages_inactive, 0);
        assert_eq!(st.pages_purgeable, 0);
        assert_eq!(st.pages_speculative, 0);
        assert_eq!(st.available_pages(), 1000);
        assert_eq!(st.available_pct(), Some(10));
        assert!(!stats_are_tight(&st, 10, 0));
        assert!(stats_are_tight(&st, 11, 0));
    }

    #[test]
    fn garbage_is_none() {
        assert!(parse_mem_stats("hello", None).is_none());
    }

    #[test]
    fn free_helpers_do_not_panic() {
        let _ = macos_free_pct();
        let _ = macos_free_mb();
        let _ = macos_mem_stats();
        let _ = memory_is_tight(0, 0);
        let _ = memory_is_tight(10, 0);
    }

    #[test]
    fn macos_mem_stats_falls_back_when_first_cmd_cannot_spawn() {
        use std::os::unix::fs::PermissionsExt;

        let d = std::env::temp_dir().join(format!("shiori-mem-fallback-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();

        let pressure_out = d.join("pressure.txt");
        std::fs::write(&pressure_out, PRESSURE).unwrap();

        let fake_pressure = d.join("fake-memory-pressure");
        std::fs::write(
            &fake_pressure,
            format!("#!/bin/sh\ncat {}\n", pressure_out.display()),
        )
        .unwrap();
        std::fs::set_permissions(&fake_pressure, std::fs::Permissions::from_mode(0o755)).unwrap();

        let empty_cmd = d.join("empty-cmd");
        std::fs::write(&empty_cmd, "#!/bin/sh\nexit 1\n").unwrap();
        std::fs::set_permissions(&empty_cmd, std::fs::Permissions::from_mode(0o755)).unwrap();

        let missing1 = d.join("no-such-vm-stat").display().to_string();
        let missing2 = d.join("no-such-memory-pressure").display().to_string();
        let fake_pressure_s = fake_pressure.display().to_string();
        let empty_cmd_s = empty_cmd.display().to_string();

        // 1 つ目が起動できなくても 2 つ目を試して値を取る
        let st = macos_mem_stats_from(&[&missing1, &fake_pressure_s]).unwrap();
        assert_eq!(st.pages_total, Some(2_097_152));
        assert_eq!(st.pages_free, 9259);
        assert_eq!(st.available_mb(), 2915);
        assert_eq!(st.available_pct(), Some(8));

        // 1 つ目が空出力でも 2 つ目にフォールバックする
        let st = macos_mem_stats_from(&[&empty_cmd_s, &fake_pressure_s]).unwrap();
        assert_eq!(st.available_pct(), Some(8));

        // どちらも起動できないときは None
        assert!(macos_mem_stats_from(&[&missing1, &missing2]).is_none());

        let _ = std::fs::remove_dir_all(&d);
    }
}
