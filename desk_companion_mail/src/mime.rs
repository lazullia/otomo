//! r42: メール（RFC 5322 / MIME）の簡単な読み取り。std だけ。
//! 読めないところは捨てる（落ちない）。件名・本文は判定にだけ使い、外へは出さない。

/// 読み取った 1 通。`subject`・`text`・`html`・リンクは判定（キーワード・怪しさ）にだけ使う
#[derive(Debug, Default, Clone)]
pub struct Mail {
    /// ヘッダ（名前は小文字、値は折り返しを戻しただけ。RFC 2047 は未デコード）
    pub headers: Vec<(String, String)>,
    pub subject: String,
    pub text: String,
    pub html: String,
    pub attachments: Vec<String>,
}

impl Mail {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }
    pub fn all(&self, name: &str) -> Vec<&str> {
        self.headers
            .iter()
            .filter(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
            .collect()
    }
}

const MAX_DEPTH: usize = 8;
const MAX_PARTS: usize = 64;

/// 1 通を読む。ヘッダが 1 つも無い・From が無いものは Err（知らせない）
pub fn parse(raw: &[u8]) -> Result<Mail, String> {
    let s = String::from_utf8_lossy(raw).replace("\r\n", "\n");
    let (hs, body) = split_head(&s);
    let headers = parse_headers(hs);
    if headers.is_empty() {
        return Err("ヘッダが無い".into());
    }
    let mut m = Mail {
        headers,
        ..Default::default()
    };
    if m.header("from")
        .map(|f| f.trim().is_empty())
        .unwrap_or(true)
    {
        return Err("From が無い".into());
    }
    m.subject = decode_words(m.header("subject").unwrap_or(""));
    let h = m.headers.clone();
    let mut parts = 0usize;
    walk(&h, body, &mut m, 0, &mut parts);
    Ok(m)
}

fn split_head(s: &str) -> (&str, &str) {
    match s.find("\n\n") {
        Some(i) => (&s[..i], &s[i + 2..]),
        None => (s, ""),
    }
}

pub fn parse_headers(hs: &str) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    for line in hs.split('\n') {
        if line.starts_with(' ') || line.starts_with('\t') {
            if let Some(last) = out.last_mut() {
                last.1.push(' ');
                last.1.push_str(line.trim());
            }
            continue;
        }
        if let Some((k, v)) = line.split_once(':') {
            let k = k.trim();
            if !k.is_empty() && !k.contains(' ') {
                out.push((k.to_ascii_lowercase(), v.trim().to_string()));
            }
        }
    }
    out
}

/// `Content-Type: a/b; k=v; k2="v2"` → ("a/b", [(k, v)])
pub fn params(v: &str) -> (String, Vec<(String, String)>) {
    let mut it = split_semis(v).into_iter();
    let main = it.next().unwrap_or_default().trim().to_ascii_lowercase();
    let mut ps = Vec::new();
    for p in it {
        if let Some((k, v)) = p.split_once('=') {
            let v = v.trim().trim_matches('"').to_string();
            ps.push((k.trim().to_ascii_lowercase(), v));
        }
    }
    (main, ps)
}

fn split_semis(v: &str) -> Vec<String> {
    let (mut out, mut cur, mut q) = (Vec::new(), String::new(), false);
    for c in v.chars() {
        match c {
            '"' => {
                q = !q;
                cur.push(c)
            }
            ';' if !q => out.push(std::mem::take(&mut cur)),
            _ => cur.push(c),
        }
    }
    out.push(cur);
    out
}

fn param<'a>(ps: &'a [(String, String)], k: &str) -> Option<&'a str> {
    ps.iter().find(|(a, _)| a == k).map(|(_, v)| v.as_str())
}

fn walk(h: &[(String, String)], body: &str, m: &mut Mail, depth: usize, parts: &mut usize) {
    *parts += 1;
    if depth > MAX_DEPTH || *parts > MAX_PARTS {
        return;
    }
    let get = |n: &str| h.iter().find(|(k, _)| k == n).map(|(_, v)| v.as_str());
    let (ctype, cps) = params(get("content-type").unwrap_or("text/plain"));
    let (disp, dps) = params(get("content-disposition").unwrap_or(""));
    let fname = param(&dps, "filename")
        .map(decode_words)
        .or_else(|| param(&dps, "filename*").map(rfc2231))
        .or_else(|| param(&cps, "name").map(decode_words))
        .or_else(|| param(&cps, "name*").map(rfc2231));
    if ctype.starts_with("multipart/") {
        let Some(b) = param(&cps, "boundary") else {
            return;
        };
        let delim = format!("--{b}");
        let mut chunks = body.split(delim.as_str());
        chunks.next(); // 前置き
        for c in chunks {
            if c.starts_with("--") {
                break;
            }
            let c = c.strip_prefix('\n').unwrap_or(c);
            let (ph, pb) = split_head(c);
            let ph = if c.starts_with('\n') { "" } else { ph };
            walk(&parse_headers(ph), pb, m, depth + 1, parts);
        }
        return;
    }
    if let Some(f) = fname {
        if disp == "attachment" || !ctype.starts_with("text/") {
            m.attachments.push(f);
            return;
        }
    }
    if disp == "attachment" {
        m.attachments.push(String::new());
        return;
    }
    let enc = get("content-transfer-encoding")
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    let bytes = match enc.as_str() {
        "base64" => base64(body),
        "quoted-printable" => qp(body, false),
        _ => body.as_bytes().to_vec(),
    };
    let text = String::from_utf8_lossy(&bytes).into_owned();
    if ctype == "text/html" {
        m.html.push_str(&text);
    } else if ctype == "text/plain" || ctype.is_empty() {
        m.text.push_str(&text);
    }
}

pub fn base64(s: &str) -> Vec<u8> {
    let mut out = Vec::new();
    let (mut buf, mut n) = (0u32, 0u32);
    for c in s.bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            _ => continue,
        };
        buf = (buf << 6) | u32::from(v);
        n += 6;
        if n >= 8 {
            n -= 8;
            out.push((buf >> n) as u8);
            buf &= (1 << n) - 1;
        }
    }
    out
}

/// quoted-printable。`q` は RFC 2047 の Q（`_` は空白）
pub fn qp(s: &str, q: bool) -> Vec<u8> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'=' if i + 1 < b.len() && b[i + 1] == b'\n' => i += 2,
            b'=' if i + 2 < b.len() => {
                match hex2(b[i + 1], b[i + 2]) {
                    Some(v) => out.push(v),
                    None => out.extend_from_slice(&b[i..i + 3]),
                }
                i += 3;
            }
            b'_' if q => {
                out.push(b' ');
                i += 1
            }
            c => {
                out.push(c);
                i += 1
            }
        }
    }
    out
}

/// RFC 2047 の `=?UTF-8?B?...?=` / `=?UTF-8?Q?...?=`。UTF-8・US-ASCII 以外の文字集合は読めない印にする
pub fn decode_words(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    let mut prev_word = false;
    while let Some(st) = rest.find("=?") {
        let gap = &rest[..st];
        let after = &rest[st + 2..];
        let parsed = (|| {
            let (cs, a) = after.split_once('?')?;
            let (enc, a) = a.split_once('?')?;
            let end = a.find("?=")?;
            Some((cs, enc, &a[..end], &a[end + 2..]))
        })();
        let Some((cs, enc, data, tail)) = parsed else {
            break;
        };
        if !(prev_word && gap.trim().is_empty()) {
            out.push_str(gap);
        }
        let bytes = match enc.to_ascii_lowercase().as_str() {
            "b" => base64(data),
            "q" => qp(data, true),
            _ => data.as_bytes().to_vec(),
        };
        let cs = cs.to_ascii_lowercase();
        let cs = cs.split('*').next().unwrap_or("");
        if cs == "utf-8" || cs == "us-ascii" || cs == "utf8" {
            out.push_str(&String::from_utf8_lossy(&bytes));
        } else {
            out.push('\u{FFFD}');
        }
        prev_word = true;
        rest = tail;
    }
    out.push_str(rest);
    out
}

fn hex2(a: u8, b: u8) -> Option<u8> {
    let h = |c: u8| (c as char).to_digit(16);
    Some((h(a)? * 16 + h(b)?) as u8)
}

/// RFC 2231 の `UTF-8''%E3%81...`
fn rfc2231(v: &str) -> String {
    let data = v.splitn(3, '\'').nth(2).unwrap_or(v);
    let mut out = Vec::new();
    let b = data.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Some(x) = hex2(b[i + 1], b[i + 2]) {
                out.push(x);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// From などの 1 つの宛先 → (表示名, アドレス小文字)
pub fn address(v: &str) -> (String, String) {
    let v = v.trim();
    if let (Some(a), Some(b)) = (v.rfind('<'), v.rfind('>')) {
        if a < b {
            let name = decode_words(v[..a].trim())
                .trim()
                .trim_matches('"')
                .trim()
                .to_string();
            return (name, v[a + 1..b].trim().to_ascii_lowercase());
        }
    }
    // `addr (名前)` の古い形
    if let Some(p) = v.find('(') {
        let name = v[p + 1..].trim_end_matches(')').to_string();
        return (decode_words(&name), v[..p].trim().to_ascii_lowercase());
    }
    (
        String::new(),
        v.trim_matches(|c| c == '<' || c == '>')
            .to_ascii_lowercase(),
    )
}

pub fn domain_of(addr: &str) -> String {
    addr.rsplit_once('@')
        .map(|(_, d)| d.trim().trim_end_matches('.').to_ascii_lowercase())
        .unwrap_or_default()
}

/// 組織のドメイン（雑な近似。公開接尾辞リストは持たない）: 最後の 2 ラベル。
/// 2 文字の国コードの下に co/ne/or/ac/go/com/net/org/gr/ed/lg があれば 3 ラベル
pub fn org_domain(d: &str) -> String {
    let labels: Vec<&str> = d.split('.').filter(|l| !l.is_empty()).collect();
    let n = labels.len();
    if n <= 2 {
        return labels.join(".");
    }
    let sl = [
        "co", "ne", "or", "ac", "go", "com", "net", "org", "gr", "ed", "lg",
    ];
    let k = if labels[n - 1].len() == 2 && sl.contains(&labels[n - 2]) {
        3
    } else {
        2
    };
    labels[n - k..].join(".")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rfc2047_b_q_and_adjacent() {
        assert_eq!(decode_words("=?UTF-8?B?44GC44GE?="), "あい");
        assert_eq!(decode_words("=?utf-8?Q?a_b=E3=81=82?="), "a bあ");
        assert_eq!(
            decode_words("=?UTF-8?B?44GC?= =?UTF-8?B?44GE?= x"),
            "あい x"
        );
        assert_eq!(decode_words("plain"), "plain");
        assert_eq!(decode_words("=?ISO-2022-JP?B?GyRC?="), "\u{FFFD}");
        assert_eq!(decode_words("=?broken"), "=?broken");
    }

    #[test]
    fn address_forms() {
        assert_eq!(
            address("\"Taro\" <Taro@Example.COM>"),
            ("Taro".into(), "taro@example.com".into())
        );
        assert_eq!(address("a@example.org").1, "a@example.org");
        assert_eq!(address("=?UTF-8?B?44GC?= <x@example.jp>").0, "あ");
        assert_eq!(domain_of("a@Mail.Example.JP"), "mail.example.jp");
        assert_eq!(org_domain("mail.example.co.jp"), "example.co.jp");
        assert_eq!(org_domain("news.mail.example.com"), "example.com");
    }

    #[test]
    fn multipart_qp_base64_attachment() {
        let raw = "From: a@example.com\nSubject: =?UTF-8?B?44GC?=\nContent-Type: multipart/mixed; boundary=\"XX\"\n\n--XX\nContent-Type: multipart/alternative; boundary=YY\n\n--YY\nContent-Type: text/plain; charset=utf-8\nContent-Transfer-Encoding: quoted-printable\n\n=E3=81=84a=\nb\n--YY\nContent-Type: text/html\nContent-Transfer-Encoding: base64\n\nPGEgaHJlZj0iaHR0cDovL3guZXhhbXBsZSI+eDwvYT4=\n--YY--\n--XX\nContent-Type: application/octet-stream; name=\"r.pdf.exe\"\nContent-Disposition: attachment; filename=\"r.pdf.exe\"\n\nAAAA\n--XX--\n";
        let m = parse(raw.as_bytes()).unwrap();
        assert_eq!(m.subject, "あ");
        assert!(m.text.contains("いab"));
        assert!(m.html.contains("http://x.example"));
        assert_eq!(m.attachments, vec!["r.pdf.exe".to_string()]);
    }

    #[test]
    fn crlf_is_same_as_lf() {
        let lf = "From: a@example.com\nSubject: x\n y\n\nbody";
        let a = parse(lf.as_bytes()).unwrap();
        let b = parse(lf.replace('\n', "\r\n").as_bytes()).unwrap();
        assert_eq!((a.subject.as_str(), a.text.as_str()), ("x y", "body"));
        assert_eq!((b.subject, b.text), (a.subject, a.text));
    }

    #[test]
    fn broken_is_err_not_panic() {
        assert!(parse(b"").is_err());
        assert!(parse(b"no header here").is_err());
        assert!(parse(b"Subject: x\n\nbody").is_err());
        let _ = parse(b"From: a@example.com\nContent-Type: multipart/mixed\n\n--\n");
        let _ = parse(
            "From: a@example.com\nContent-Transfer-Encoding: quoted-printable\n\n=E\u{3042}="
                .as_bytes(),
        );
        let _ = parse(&[0xff, 0xfe, b':', b'\n']);
    }
}
