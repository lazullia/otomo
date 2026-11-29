//! r96: 窓の絵をブラウザに流す待ち受けを始める

use super::*;

/// r104: iPad の頁で鳴らすときに、Mac の出口の終わりへ足す無音（ms。頁の遅れの分）
pub const WEB_AUDIO_TAIL_MS: u64 = 600;

/// r96: 待ち受けを始め、開く URL を記録とファイル（0600）に出す。合言葉は記録に書かない
pub(super) fn start_web(
    c: &WebCfg,
    stories: Option<PathBuf>,
    script: Option<crate::script_read::Remote>,
    memory: Option<crate::memory::page::Remote>,
    log: &mut Logger,
) -> Option<crate::web_view::WebView> {
    if c.addr.is_empty() {
        log.line("ブラウザに映す（r96）: --web-view ADDR:PORT が無いので動かさない".to_string());
        return None;
    }
    let trial = std::env::var("DC_TRIAL").unwrap_or_else(|_| ".".into());
    let tf = c
        .token_file
        .clone()
        .unwrap_or_else(|| PathBuf::from(&trial).join("web-view-token"));
    let has_stories = stories.is_some();
    let has_script = script.is_some();
    let has_memory = memory.is_some();
    match crate::web_view::WebView::start(&c.addr, c.fps, c.quality, &tf, stories, script, memory) {
        Ok((v, tok)) => {
            let host = lan_ip().unwrap_or_else(|| v.addr.ip().to_string());
            let url = if tok.is_empty() {
                format!("http://{host}:{}/", v.addr.port())
            } else {
                format!("http://{host}:{}/?k={tok}", v.addr.port())
            };
            let uf = PathBuf::from(&trial).join("web-view-url.txt");
            let mut o = std::fs::OpenOptions::new();
            o.write(true).create(true).truncate(true);
            #[cfg(unix)]
            std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
            let wrote = o
                .open(&uf)
                .and_then(|mut f| {
                    // r113: 2 行目に台本を置く頁（1 行目は今までどおり）
                    let mut body = format!("{url}\n");
                    if has_stories {
                        body.push_str(&format!(
                            "http://{host}:{}/stories{}\n",
                            v.addr.port(),
                            if tok.is_empty() {
                                String::new()
                            } else {
                                format!("?k={tok}")
                            }
                        ));
                    }
                    if has_memory {
                        body.push_str(&format!(
                            "http://{host}:{}/memory?k={tok}\n",
                            v.addr.port()
                        ));
                    }
                    std::io::Write::write_all(&mut f, body.as_bytes())
                })
                .is_ok();
            log.line(format!(
                "ブラウザに映す（r96）: {} で待ち受け、毎秒 {} 枚まで（見ている人がいるときだけ）。開く URL は {}{}（合言葉は {}）",
                v.addr,
                c.fps,
                uf.display(),
                if wrote { "" } else { "（書けなかった）" },
                if tok.is_empty() {
                    "無し。家の中の IP からだけ受ける".to_string()
                } else {
                    tf.display().to_string()
                }
            ));
            if has_stories {
                log.line(format!(
                    "台本を置く頁（r113）: {} の 2 行目（.md・.txt、UTF-8、{} KB まで。同じ名前は頁で確かめてから置き換える）",
                    uf.display(),
                    crate::story_drop::MAX_BYTES / 1024
                ));
            }
            if has_script {
                log.line(format!(
                    "台本の読み上げ（r159）: 同じ頁（{} の 2 行目）の「読む」で、その場で読み上げる（静かな時間でも読む。止める・一時停止は頁か声で）",
                    uf.display()
                ));
            }
            if has_memory {
                log.line(format!(
                    "記憶と日記の頁: {} の最後の行（/memory。覚えていることの一覧・忘れさせる・日記を読む）",
                    uf.display()
                ));
            }
            Some(v)
        }
        Err(e) => {
            log.line(format!("ブラウザに映せない（r96）: {e}"));
            None
        }
    }
}

/// この Mac の LAN の IP（外へは何も送らない。経路を決めるだけ）
pub(super) fn lan_ip() -> Option<String> {
    let s = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
    s.connect("192.0.2.1:9").ok()?;
    Some(s.local_addr().ok()?.ip().to_string())
}
