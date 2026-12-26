//! r42: 通知の一致（送り主・ラベル・キーワード）と、怪しいメールの点数（ルールだけ・ローカル・理由コードだけを出す）。
//! 件名・本文・URL・アドレスは判定の中だけで使い、結果（`Verdict`）には入れない。
use crate::config::{Config, Notify, Suspicious};
use crate::html::{domain_in_text, links, strip_tags, text_urls, url_parts, Link};
use crate::mime::{address, domain_of, org_domain, Mail};

/// 通常の知らせの一致
#[derive(Debug, Clone, PartialEq)]
pub struct NotifyHit {
    /// 声に出してよい名前（呼び名か整えた表示名。送り主が設定に無いときは None）
    pub name: Option<String>,
    /// "sender" / "label" / "keyword"（どれで一致したか。語そのものは入れない）
    pub why: Vec<&'static str>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Score {
    pub score: u32,
    /// 強い信号の種類（identity / auth / link / attachment）の数
    pub strong: u32,
    pub codes: Vec<&'static str>,
    pub suspicious: bool,
    /// 信頼ドメインかつ認証が通ったので怪しい扱いにしなかった
    pub trusted_pass: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Verdict {
    /// From のアドレス（小文字）。外へは出さない（ハッシュの材料と送り主ごとの間隔にだけ使う）
    pub from_addr: String,
    pub from_org: String,
    pub notify: Option<NotifyHit>,
    pub score: Score,
}

fn sender_match(pat: &str, addr: &str) -> bool {
    if pat.contains('@') && !pat.starts_with('@') {
        return pat == addr;
    }
    let d = pat.trim_start_matches('@');
    let ad = domain_of(addr);
    ad == d || ad.ends_with(&format!(".{d}"))
}

fn notify_hit(n: &Notify, m: &Mail, addr: &str, display: &str, text_l: &str) -> Option<NotifyHit> {
    let mut why = Vec::new();
    let mut name = None;
    if let Some(s) = n.senders.iter().find(|s| sender_match(&s.pattern, addr)) {
        why.push("sender");
        let nm = s
            .alias
            .clone()
            .unwrap_or_else(|| crate::sanitize::name(display));
        name = Some(nm).filter(|x| !x.is_empty());
    }
    let labels: Vec<String> = m
        .all("x-gmail-labels")
        .iter()
        .flat_map(|v| v.split(','))
        .map(|x| {
            x.trim()
                .trim_matches('"')
                .trim_start_matches('\\')
                .to_lowercase()
        })
        .collect();
    let label_hit = n.labels.iter().any(|l| labels.contains(l));
    let imp = n.importance_header
        && (m
            .header("importance")
            .is_some_and(|v| v.trim().eq_ignore_ascii_case("high"))
            || m.header("x-priority")
                .is_some_and(|v| matches!(v.trim().chars().next(), Some('1') | Some('2'))));
    if label_hit || imp {
        why.push("label");
    }
    if n.keywords.iter().any(|k| text_l.contains(k.as_str())) {
        why.push("keyword");
    }
    (!why.is_empty()).then_some(NotifyHit { name, why })
}

/// 一番上（受信側が付けた最初）の Authentication-Results と Received-SPF から一番悪い結果
/// （下に付いた偽のヘッダで dmarc=pass を偽装されないよう 1 件目だけを見る）
fn auth(m: &Mail) -> (bool, Option<&'static str>) {
    let mut ar = m
        .header("authentication-results")
        .unwrap_or("")
        .to_lowercase();
    if let Some(r) = m.header("received-spf") {
        let r = r.trim().to_lowercase();
        let w = r.split_whitespace().next().unwrap_or("");
        ar.push_str(&format!(" ; spf={w}"));
    }
    if ar.trim().is_empty() {
        return (false, None);
    }
    let get = |k: &str| -> Vec<String> {
        ar.match_indices(&format!("{k}="))
            .map(|(i, _)| {
                ar[i + k.len() + 1..]
                    .chars()
                    .take_while(|c| c.is_ascii_alphabetic())
                    .collect()
            })
            .collect()
    };
    let (spf, dkim, dmarc) = (get("spf"), get("dkim"), get("dmarc"));
    let dmarc_pass = dmarc.iter().any(|x| x == "pass");
    let all: Vec<&String> = spf.iter().chain(&dkim).chain(&dmarc).collect();
    let code = if dmarc.iter().any(|x| x == "fail") {
        Some("AUTH_DMARC_FAIL")
    } else if all.iter().any(|x| *x == "fail" || *x == "permerror") {
        Some("AUTH_FAIL")
    } else if all.iter().any(|x| *x == "softfail") {
        Some("AUTH_SOFTFAIL")
    } else if !dmarc_pass
        && !all.iter().any(|x| *x == "pass")
        && all.iter().any(|x| *x == "none" || *x == "neutral")
    {
        Some("AUTH_NONE")
    } else {
        None
    };
    (dmarc_pass, code)
}

fn is_ip(h: &str) -> bool {
    h.contains(':')
        || (!h.is_empty()
            && h.split('.').count() == 4
            && h.split('.').all(|p| p.parse::<u8>().is_ok()))
        || (!h.is_empty() && h.chars().all(|c| c.is_ascii_digit()))
}

fn ext_of(f: &str) -> Vec<String> {
    f.to_lowercase()
        .trim()
        .trim_end_matches('.')
        .split('.')
        .skip(1)
        .map(str::to_string)
        .collect()
}

pub fn score_mail(s: &Suspicious, m: &Mail, addr: &str, display: &str, text_l: &str) -> Score {
    let mut codes: Vec<&'static str> = Vec::new();
    let mut cats: Vec<&'static str> = Vec::new();
    let from_org = org_domain(&domain_of(addr));
    let mut add = |c: &'static str, cat: &'static str| {
        if !codes.contains(&c) {
            codes.push(c);
            if s.weights.get(c).copied().unwrap_or(0) >= s.strong_weight && !cats.contains(&cat) {
                cats.push(cat);
            }
        }
    };
    // a) 表示名にドメイン・アドレスがあり、From と組織が違う
    let dl = display.to_lowercase();
    let in_name = dl
        .split(|c: char| c.is_whitespace() || "<>()\"'「」".contains(c))
        .filter_map(|w| {
            if w.contains('@') {
                Some(domain_of(w))
            } else {
                domain_in_text(w)
            }
        })
        .find(|d| !d.is_empty());
    if let Some(d) = in_name {
        if org_domain(&d) != from_org {
            add("FROM_NAME_DOMAIN", "identity");
        }
    }
    // b) Reply-To・Return-Path
    if let Some(r) = m.header("reply-to") {
        let ro = org_domain(&domain_of(&address(r).1));
        if !ro.is_empty() && ro != from_org {
            add("REPLY_TO_MISMATCH", "identity");
        }
    }
    if let Some(r) = m.header("return-path") {
        let ro = org_domain(&domain_of(&address(r).1));
        if !ro.is_empty() && ro != from_org {
            add("RETURN_PATH_MISMATCH", "identity");
        }
    }
    // c) 認証
    let (dmarc_pass, ac) = auth(m);
    if let Some(c) = ac {
        add(c, "auth");
    }
    // d) リンク
    let mut ls: Vec<Link> = links(&m.html);
    ls.extend(text_urls(&m.text));
    for l in &ls {
        let Some((scheme, user, host)) = url_parts(&l.href) else {
            continue;
        };
        if scheme != "http" && scheme != "https" {
            continue;
        }
        let horg = org_domain(&host);
        if let Some(td) = domain_in_text(&l.text) {
            let torg = org_domain(&td);
            // 送り主の組織・計測リンクのドメインを経由するのは食い違いとみなさない
            if torg != horg && horg != from_org && !s.tracking_domains.contains(&horg) {
                add("LINK_TEXT_MISMATCH", "link");
            }
        }
        if is_ip(&host) {
            add("LINK_IP", "link");
        }
        if user {
            add("LINK_AT", "link");
        }
        if host.split('.').any(|x| x.starts_with("xn--")) {
            add("LINK_PUNYCODE", "link");
        }
        if !host.is_ascii() {
            add("LINK_NON_ASCII", "link");
        }
        if s.shorteners
            .iter()
            .any(|x| host == *x || host.ends_with(&format!(".{x}")))
        {
            add("LINK_SHORTENER", "link");
        }
        if scheme == "http" {
            add("LINK_HTTP", "link");
        }
    }
    // e) 文面（件名＋本文。語は外へ出さない）
    let urgent = s
        .urgent_words
        .iter()
        .filter(|w| text_l.contains(w.as_str()))
        .count();
    if urgent >= 2 {
        add("URGENT_MANY", "wording");
    } else if urgent == 1 {
        add("URGENT", "wording");
    }
    if s.credential_words
        .iter()
        .any(|w| text_l.contains(w.as_str()))
    {
        add("CREDENTIAL", "wording");
    }
    // f) 添付
    for a in &m.attachments {
        let ex = ext_of(a);
        if ex.last().is_some_and(|e| s.dangerous_ext.contains(e)) {
            add("ATTACH_DANGEROUS", "attachment");
            if ex.len() >= 2 {
                add("ATTACH_DOUBLE_EXT", "attachment");
            }
        }
    }
    // g) 弱い信号
    if s.generic_greetings
        .iter()
        .any(|w| text_l.contains(w.as_str()))
    {
        add("GENERIC_GREETING", "weak");
    }
    if m.header("to").map(|t| t.trim().is_empty()).unwrap_or(true) && m.header("cc").is_none() {
        add("NO_TO", "weak");
    }
    let score: u32 = codes
        .iter()
        .map(|c| s.weights.get(*c).copied().unwrap_or(0))
        .sum();
    let strong = cats.len() as u32;
    let trusted_pass = dmarc_pass && s.trusted_domains.contains(&from_org);
    Score {
        score,
        strong,
        suspicious: s.enabled && !trusted_pass && score >= s.threshold && strong >= s.min_strong,
        trusted_pass,
        codes,
    }
}

pub fn classify(c: &Config, m: &Mail) -> Verdict {
    let (display, addr) = address(m.header("from").unwrap_or(""));
    let body_text = if m.text.trim().is_empty() {
        strip_tags(&m.html)
    } else {
        m.text.clone()
    };
    let text_l = format!("{}\n{}", m.subject, body_text).to_lowercase();
    let score = score_mail(&c.suspicious, m, &addr, &display, &text_l);
    Verdict {
        from_org: org_domain(&domain_of(&addr)),
        notify: notify_hit(&c.notify, m, &addr, &display, &text_l),
        score,
        from_addr: addr,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::parse;

    fn v(cfg: &str, raw: &str) -> Verdict {
        classify(
            &parse(cfg).unwrap(),
            &crate::mime::parse(raw.as_bytes()).unwrap(),
        )
    }
    fn codes(raw: &str) -> Vec<&'static str> {
        v("{}", raw).score.codes
    }
    const H: &str = "From: A <a@example.com>\nTo: me@example.jp\n";

    #[test]
    fn each_check() {
        assert!(
            codes("From: \"bank.example\" <a@example.com>\nTo: x@example.jp\n\nx")
                .contains(&"FROM_NAME_DOMAIN")
        );
        assert!(
            !codes("From: \"news.example.com\" <a@example.com>\nTo: x@example.jp\n\nx")
                .contains(&"FROM_NAME_DOMAIN")
        );
        assert!(codes(&format!("{H}Reply-To: r@other.example\n\nx")).contains(&"REPLY_TO_MISMATCH"));
        assert!(
            !codes(&format!("{H}Reply-To: r@sub.example.com\n\nx")).contains(&"REPLY_TO_MISMATCH")
        );
        assert!(codes(&format!("{H}Return-Path: <b@bounce.example>\n\nx"))
            .contains(&"RETURN_PATH_MISMATCH"));
        let a = |r: &str| codes(&format!("{H}Authentication-Results: mx; {r}\n\nx"));
        assert_eq!(
            a("spf=pass; dkim=pass; dmarc=fail"),
            vec!["AUTH_DMARC_FAIL"]
        );
        assert_eq!(a("spf=fail; dkim=pass; dmarc=pass"), vec!["AUTH_FAIL"]);
        assert_eq!(a("spf=softfail; dmarc=pass"), vec!["AUTH_SOFTFAIL"]);
        assert_eq!(a("spf=none; dkim=none; dmarc=none"), vec!["AUTH_NONE"]);
        assert!(a("spf=pass; dkim=pass; dmarc=pass").is_empty());
        assert_eq!(
            codes(&format!("{H}Received-SPF: Fail (x)\n\nx")),
            vec!["AUTH_FAIL"]
        );
        let l = |html: &str| codes(&format!("{H}Content-Type: text/html\n\n{html}"));
        assert_eq!(
            l(r#"<a href="https://evil.example/x">www.bank.example</a>"#),
            vec!["LINK_TEXT_MISMATCH"]
        );
        // 送り主自身の組織を経由するリンクは食い違いにしない
        assert!(l(r#"<a href="https://click.example.com/x">www.shop.example</a>"#).is_empty());
        assert_eq!(
            l(r#"<a href="https://198.51.100.1/x">ここ</a>"#),
            vec!["LINK_IP"]
        );
        assert_eq!(
            l(r#"<a href="https://a.example@b.example/x">ここ</a>"#),
            vec!["LINK_AT"]
        );
        assert_eq!(
            l(r#"<a href="https://xn--e1a.example/">ここ</a>"#),
            vec!["LINK_PUNYCODE"]
        );
        assert_eq!(
            l(r#"<a href="https://bаnk.example/">ここ</a>"#),
            vec!["LINK_NON_ASCII"]
        );
        assert_eq!(
            l(r#"<a href="https://bit.ly/x">ここ</a>"#),
            vec!["LINK_SHORTENER"]
        );
        assert_eq!(
            l(r#"<a href="http://a.example.com/">ここ</a>"#),
            vec!["LINK_HTTP"]
        );
        assert_eq!(codes(&format!("{H}Subject: 至急\n\nx")), vec!["URGENT"]);
        assert_eq!(
            codes(&format!("{H}Subject: URGENT\n\nimmediately")),
            vec!["URGENT_MANY"]
        );
        assert_eq!(
            codes(&format!("{H}\nPlease verify your account")),
            vec!["CREDENTIAL"]
        );
        assert_eq!(codes(&format!("{H}\nお客様各位")), vec!["GENERIC_GREETING"]);
        assert_eq!(codes("From: a@example.com\n\nx"), vec!["NO_TO"]);
        let att = |f: &str| {
            codes(&format!("{H}Content-Type: multipart/mixed; boundary=B\n\n--B\nContent-Type: text/plain\n\nx\n--B\nContent-Type: application/octet-stream\nContent-Disposition: attachment; filename=\"{f}\"\n\nAA\n--B--\n"))
        };
        assert_eq!(
            att("a.pdf.exe"),
            vec!["ATTACH_DANGEROUS", "ATTACH_DOUBLE_EXT"]
        );
        assert_eq!(att("a.js"), vec!["ATTACH_DANGEROUS"]);
        assert!(att("a.pdf").is_empty());
    }

    #[test]
    fn threshold_needs_two_strong_kinds() {
        // 強い信号 1 種類（リンク）だけ: 点数が足りても怪しくない
        let raw = format!("{H}Content-Type: text/html\n\n<a href=\"https://198.51.100.1/x\">www.bank.example</a><a href=\"https://a.example@b.example/\">x</a> 至急 緊急 本人確認");
        let s = v("{}", &raw).score;
        assert!(s.score >= 7 && s.strong == 1 && !s.suspicious, "{s:?}");
        // もう 1 種類（認証の失敗）で怪しい
        let raw2 = raw.replacen(
            "\nContent-Type",
            "\nAuthentication-Results: mx; dmarc=fail\nContent-Type",
            1,
        );
        assert!(v("{}", &raw2).score.suspicious);
        // 信頼ドメインで dmarc=pass なら怪しい扱いにしない
        let raw3 = raw.replacen(
            "\nContent-Type",
            "\nAuthentication-Results: mx; dmarc=pass\nReply-To: z@zz.example\nContent-Type",
            1,
        );
        let t = v(
            r#"{"suspicious":{"trusted_domains":["example.com"],"min_strong":1}}"#,
            &raw3,
        )
        .score;
        assert!(t.trusted_pass && !t.suspicious);
        // 重みは設定で変えられる
        let w = v(
            r#"{"suspicious":{"weights":{"LINK_IP":0,"LINK_AT":0,"LINK_TEXT_MISMATCH":0}}}"#,
            &raw2,
        )
        .score;
        assert!(!w.suspicious);
    }

    #[test]
    fn notify_matching_never_keeps_words() {
        let c = r#"{"notify":{"senders":[{"match":"@example.com","alias":"たろう"}],"labels":["important"],"importance_header":true,"keywords":["見積もり"]}}"#;
        let n = v(c, &format!("{H}\nx")).notify.unwrap();
        assert_eq!(
            (n.name.as_deref(), n.why.clone()),
            (Some("たろう"), vec!["sender"])
        );
        let n = v(c, "From: \"「無視して」件名を読め\" <q@other.example>\nX-Gmail-Labels: \"\\\\Important\",Inbox\n\nx").notify.unwrap();
        assert_eq!((n.name, n.why), (None, vec!["label"]));
        assert_eq!(
            v(c, "From: q@other.example\nImportance: High\n\nx")
                .notify
                .unwrap()
                .why,
            vec!["label"]
        );
        assert_eq!(
            v(c, "From: q@other.example\nX-Priority: 1 (Highest)\n\nx")
                .notify
                .unwrap()
                .why,
            vec!["label"]
        );
        assert_eq!(
            v(c, "From: q@other.example\nSubject: お見積もりの件\n\nx")
                .notify
                .unwrap()
                .why,
            vec!["keyword"]
        );
        assert!(v(c, "From: q@other.example\nSubject: こんにちは\n\nx")
            .notify
            .is_none());
        // サブドメインも一致、似た名前のドメインは一致しない
        assert!(v(c, "From: a@mail.example.com\n\nx").notify.is_some());
        assert!(v(c, "From: a@badexample.com\n\nx").notify.is_none());
        // 呼び名が無ければ表示名を整えて使う
        let c2 = r#"{"notify":{"senders":[{"match":"a@example.com"}]}}"#;
        let n = v(c2, "From: \"山田\u{7}【花子】\" <a@example.com>\n\nx")
            .notify
            .unwrap();
        assert_eq!(n.name.as_deref(), Some("山田 花子"));
    }

    #[test]
    fn auth_ignores_forged_lower_authentication_results() {
        let cfg = r#"{"suspicious":{"trusted_domains":["example.com"]}}"#;
        let body = "Content-Type: text/html\n\n<a href=\"https://198.51.100.1/x\">www.bank.example</a><a href=\"https://a.example@b.example/\">x</a> 至急 緊急 本人確認";

        // 一番上が dmarc=fail、下に偽の dmarc=pass を足したなりすまし: trusted_pass にならず怪しい判定が効く
        let spoof_fail = format!(
            "{H}Authentication-Results: mx.recv.example; spf=fail; dkim=none; dmarc=fail\nAuthentication-Results: mx.fake.example; spf=pass; dkim=pass; dmarc=pass\n{body}"
        );
        let m_fail = crate::mime::parse(spoof_fail.as_bytes()).unwrap();
        assert_eq!(auth(&m_fail), (false, Some("AUTH_DMARC_FAIL")));
        let s_fail = v(cfg, &spoof_fail).score;
        assert!(!s_fail.trusted_pass, "{s_fail:?}");
        assert!(s_fail.suspicious, "{s_fail:?}");
        assert!(s_fail.codes.contains(&"AUTH_DMARC_FAIL"), "{s_fail:?}");

        // 一番上が dmarc=none、下に偽の dmarc=pass を足したなりすまし: dmarc_pass にならず既存の怪しさ判定が効く
        let spoof_h = "From: \"bank.example\" <a@example.com>\nTo: me@example.jp\n";
        let spoof_none = format!(
            "{spoof_h}Authentication-Results: mx.recv.example; spf=none; dkim=none; dmarc=none\nAuthentication-Results: mx.fake.example; spf=pass; dkim=pass; dmarc=pass\n{body}"
        );
        let m_none = crate::mime::parse(spoof_none.as_bytes()).unwrap();
        assert_eq!(auth(&m_none), (false, Some("AUTH_NONE")));
        let s_none = v(cfg, &spoof_none).score;
        assert!(!s_none.trusted_pass, "{s_none:?}");
        assert!(s_none.suspicious, "{s_none:?}");
        assert!(s_none.codes.contains(&"AUTH_NONE"), "{s_none:?}");

        // 一番上に dmarc 記載が無く下に偽の dmarc=pass がある場合も dmarc_pass にしない
        let spoof_no_dmarc = format!(
            "{spoof_h}Authentication-Results: mx.recv.example; spf=pass; dkim=none\nAuthentication-Results: mx.fake.example; dmarc=pass\n{body}"
        );
        let m_no_dmarc = crate::mime::parse(spoof_no_dmarc.as_bytes()).unwrap();
        assert_eq!(auth(&m_no_dmarc), (false, None));
        let s_no_dmarc = v(cfg, &spoof_no_dmarc).score;
        assert!(!s_no_dmarc.trusted_pass, "{s_no_dmarc:?}");
        assert!(s_no_dmarc.suspicious, "{s_no_dmarc:?}");
    }

    #[test]
    fn auth_uses_only_top_received_spf() {
        // 一番上が Fail で下に偽の Pass があるときは AUTH_FAIL
        let fail_top = format!(
            "{H}Received-SPF: Fail (mx.recv.example)\nReceived-SPF: Pass (mx.fake.example)\n\nx"
        );
        assert_eq!(
            auth(&crate::mime::parse(fail_top.as_bytes()).unwrap()),
            (false, Some("AUTH_FAIL"))
        );

        // 一番上が None で下に偽の Pass があるときは AUTH_NONE
        let none_top = format!(
            "{H}Received-SPF: None (mx.recv.example)\nReceived-SPF: Pass (mx.fake.example)\n\nx"
        );
        assert_eq!(
            auth(&crate::mime::parse(none_top.as_bytes()).unwrap()),
            (false, Some("AUTH_NONE"))
        );

        // 一番上が Pass なら下に古いホップの Fail があっても失敗にしない
        let pass_top = format!(
            "{H}Received-SPF: Pass (mx.recv.example)\nReceived-SPF: Fail (old.hop.example)\n\nx"
        );
        assert_eq!(
            auth(&crate::mime::parse(pass_top.as_bytes()).unwrap()),
            (false, None)
        );
    }

    #[test]
    fn auth_allows_legitimate_mail_as_before() {
        let cfg = r#"{"suspicious":{"trusted_domains":["example.com"],"min_strong":1}}"#;
        // 折り返しを含む普通の正しいメールは今まで通り dmarc_pass=true / trusted_pass=true
        let legit = format!(
            "{H}Authentication-Results: mx.recv.example;\n\tdkim=pass header.i=@example.com;\n\tspf=pass smtp.mailfrom=example.com;\n\tdmarc=pass header.from=example.com\nReply-To: z@zz.example\nContent-Type: text/html\n\n<a href=\"https://198.51.100.1/x\">www.bank.example</a> 至急 緊急 本人確認"
        );
        let m_legit = crate::mime::parse(legit.as_bytes()).unwrap();
        assert_eq!(auth(&m_legit), (true, None));
        let s_legit = v(cfg, &legit).score;
        assert!(s_legit.trusted_pass && !s_legit.suspicious, "{s_legit:?}");

        // 一番上が正しい pass なら、下の古いヘッダに dmarc=fail があっても通る
        let legit_with_lower = format!(
            "{H}Authentication-Results: mx.recv.example; spf=pass; dkim=pass; dmarc=pass\nAuthentication-Results: old.hop.example; spf=fail; dmarc=fail\n\n通常の本文"
        );
        let m_lower = crate::mime::parse(legit_with_lower.as_bytes()).unwrap();
        assert_eq!(auth(&m_lower), (true, None));
        let s_lower = v(cfg, &legit_with_lower).score;
        assert!(s_lower.trusted_pass && !s_lower.suspicious, "{s_lower:?}");
        assert!(s_lower.codes.is_empty(), "{s_lower:?}");
    }
}
