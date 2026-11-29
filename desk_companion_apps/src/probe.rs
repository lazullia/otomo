use crate::engine::{Front, Sample};
use std::process::{Command, Stdio};

pub fn kv_value(out: &str) -> Option<String> {
    let line = out.lines().find(|l| l.contains("\"="))?;
    let (_, v) = line.split_once("\"=")?;
    let v = v.trim();
    let v = v.strip_prefix('"')?.strip_suffix('"')?;
    (!v.is_empty()).then(|| v.to_string())
}

pub fn asn_of(out: &str) -> Option<String> {
    let t = out.trim();
    (t.starts_with("ASN:") && t.len() < 64).then(|| t.to_string())
}

pub fn idle_of(out: &str) -> Option<f64> {
    let line = out.lines().find(|l| l.contains("\"HIDIdleTime\""))?;
    let (_, v) = line.split_once('=')?;
    let ns: f64 = v.trim().parse().ok()?;
    (ns.is_finite() && ns >= 0.0).then_some(ns / 1e9)
}

fn run(cmd: &str, args: &[&str]) -> Option<String> {
    let o = Command::new(cmd)
        .args(args)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    o.status
        .success()
        .then(|| String::from_utf8_lossy(&o.stdout).into_owned())
}

pub fn front() -> Option<Front> {
    let asn = asn_of(&run("/usr/bin/lsappinfo", &["front"])?)?;
    let bundle = kv_value(&run("/usr/bin/lsappinfo", &["info", "-only", "bundleid", &asn])?)
        .unwrap_or_default();
    let name = run("/usr/bin/lsappinfo", &["info", "-only", "name", &asn])
        .and_then(|o| kv_value(&o))
        .unwrap_or_default();
    (!bundle.is_empty() || !name.is_empty()).then_some(Front {
        bundle,
        name,
        watch: false,
    })
}

pub fn idle_s() -> f64 {
    run("/usr/sbin/ioreg", &["-c", "IOHIDSystem", "-d", "4", "-k", "HIDIdleTime"])
        .and_then(|o| idle_of(&o))
        .unwrap_or(0.0)
}

pub fn sample() -> Sample {
    Sample {
        front: front(),
        idle_s: idle_s(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_lsappinfo_lines() {
        assert_eq!(
            kv_value("\"CFBundleIdentifier\"=\"com.apple.dt.Xcode\"\n").as_deref(),
            Some("com.apple.dt.Xcode")
        );
        assert_eq!(kv_value("\"LSDisplayName\"=\"Xcode\"").as_deref(), Some("Xcode"));
        assert_eq!(kv_value("\"LSDisplayName\"=[ NULL ]"), None);
        assert_eq!(kv_value(""), None);
        assert_eq!(asn_of("ASN:0x0-0x1d01d:\n").as_deref(), Some("ASN:0x0-0x1d01d:"));
        assert_eq!(asn_of("[ NULL ]"), None);
    }

    #[test]
    fn reads_ioreg_idle() {
        let out = "  | |   \"HIDIdleTime\" = 125000000000\n  | |   \"Other\" = 1\n";
        assert_eq!(idle_of(out), Some(125.0));
        assert_eq!(idle_of("nothing"), None);
    }
}
