//! r42: HTML の `<a href>` と表示文字、プレーンテキストの URL を取り出す（std だけ、雑な読み取り）。
//! 取り出したものは怪しさの判定にだけ使い、外へは出さない。

#[derive(Debug, Clone, PartialEq)]
pub struct Link {
    pub href: String,
    /// 表示文字（タグを除いたもの。プレーンテキストの URL は空）
    pub text: String,
}

fn find_ci(hay: &str, needle: &str, from: usize) -> Option<usize> {
    let h = hay.as_bytes();
    let n = needle.as_bytes();
    if n.is_empty() || from >= h.len() {
        return None;
    }
    (from..=h.len().saturating_sub(n.len())).find(|&i| h[i..i + n.len()].eq_ignore_ascii_case(n))
}

pub fn strip_tags(s: &str) -> String {
    let mut out = String::new();
    let mut in_tag = false;
    for c in s.chars() {
        match c {
            '<' => in_tag = true,
            '>' if in_tag => in_tag = false,
            _ if !in_tag => out.push(c),
            _ => {}
        }
    }
    entities(&out)
}

pub fn entities(s: &str) -> String {
    s.replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&nbsp;", " ")
}

/// `<a ... href="..."> 表示 </a>` を順に取り出す（最大 200 本）
pub fn links(html: &str) -> Vec<Link> {
    let mut out = Vec::new();
    let mut pos = 0;
    while out.len() < 200 {
        let Some(a) = find_ci(html, "<a", pos) else {
            break;
        };
        let next = html.as_bytes().get(a + 2).copied().unwrap_or(b'>');
        if !(next == b' ' || next == b'\t' || next == b'\n') {
            pos = a + 2;
            continue;
        }
        let Some(gt) = html[a..].find('>').map(|g| a + g) else {
            break;
        };
        let tag = &html[a..gt];
        let href = attr(tag, "href").unwrap_or_default();
        let end = find_ci(html, "</a", gt).unwrap_or(html.len());
        let text = strip_tags(&html[gt + 1..end])
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        if !href.is_empty() {
            out.push(Link {
                href: entities(href.trim()),
                text,
            });
        }
        pos = end.max(gt + 1);
    }
    out
}

fn attr(tag: &str, name: &str) -> Option<String> {
    let mut from = 0;
    while let Some(i) = find_ci(tag, name, from) {
        let before = tag
            .as_bytes()
            .get(i.wrapping_sub(1))
            .copied()
            .unwrap_or(b' ');
        let rest = tag[i + name.len()..].trim_start();
        if before.is_ascii_whitespace() && rest.starts_with('=') {
            let v = rest[1..].trim_start();
            return Some(match v.chars().next() {
                Some(q @ ('"' | '\'')) => v[1..].split(q).next().unwrap_or("").to_string(),
                _ => v
                    .split(|c: char| c.is_whitespace() || c == '>')
                    .next()
                    .unwrap_or("")
                    .to_string(),
            });
        }
        from = i + name.len();
    }
    None
}

/// プレーンテキストの中の http(s):// を取り出す（表示文字は空）
pub fn text_urls(text: &str) -> Vec<Link> {
    let mut out = Vec::new();
    for w in text.split(|c: char| c.is_whitespace() || "<>\"'（）「」".contains(c)) {
        let lw = w.to_ascii_lowercase();
        if let Some(p) = lw.find("http://").or_else(|| lw.find("https://")) {
            out.push(Link {
                href: w[p..].to_string(),
                text: String::new(),
            });
            if out.len() >= 200 {
                break;
            }
        }
    }
    out
}

/// URL の部分: (scheme, userinfo があるか, host 小文字)
pub fn url_parts(u: &str) -> Option<(String, bool, String)> {
    let (scheme, rest) = u.split_once("://")?;
    let auth = rest.split(['/', '?', '#']).next().unwrap_or("");
    let (user, hostport) = match auth.rsplit_once('@') {
        Some((_, h)) => (true, h),
        None => (false, auth),
    };
    let host = if hostport.starts_with('[') {
        hostport
            .split(']')
            .next()
            .unwrap_or("")
            .trim_start_matches('[')
            .to_string()
    } else {
        hostport.split(':').next().unwrap_or("").to_string()
    };
    Some((scheme.to_ascii_lowercase(), user, host.to_lowercase()))
}

/// 表示文字に含まれるドメインらしいもの（`www.x.example`・`https://x.example/...` など）
pub fn domain_in_text(t: &str) -> Option<String> {
    let t = t.trim().to_lowercase();
    let t = t
        .strip_prefix("https://")
        .or_else(|| t.strip_prefix("http://"))
        .unwrap_or(&t);
    let first = t.split(['/', ' ', '?', '#']).next().unwrap_or("");
    let host = first.rsplit('@').next().unwrap_or(first);
    let labels: Vec<&str> = host.split('.').collect();
    let ok = labels.len() >= 2
        && labels
            .iter()
            .all(|l| !l.is_empty() && l.chars().all(|c| c.is_alphanumeric() || c == '-'))
        && labels
            .last()
            .is_some_and(|l| l.chars().all(|c| c.is_ascii_alphabetic()) && l.len() >= 2);
    ok.then(|| host.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn anchors_and_text() {
        let h = r#"<p>x</p><A class=b HREF="https://a.example/x?y=1&amp;z=2">Go <b>here</b></A><a name=q>n</a><abbr>no</abbr><a href='http://b.example'>www.c.example</a>"#;
        let l = links(h);
        assert_eq!(l.len(), 2);
        assert_eq!(l[0].href, "https://a.example/x?y=1&z=2");
        assert_eq!(l[0].text, "Go here");
        assert_eq!(l[1].text, "www.c.example");
        assert_eq!(domain_in_text(&l[1].text).as_deref(), Some("www.c.example"));
        assert_eq!(domain_in_text("ここをクリック"), None);
        assert_eq!(domain_in_text("v1.2"), None);
    }

    #[test]
    fn url_bits() {
        assert_eq!(
            url_parts("http://user@192.0.2.1:8080/p").unwrap(),
            ("http".into(), true, "192.0.2.1".into())
        );
        assert_eq!(
            url_parts("https://Xn--Abc.Example/").unwrap().2,
            "xn--abc.example"
        );
        assert!(url_parts("mailto:a@example.com").is_none());
        let t = text_urls("見て https://a.example/x と http://b.example");
        assert_eq!(t.len(), 2);
    }
}
