//! r97: おやすみモードを話す部分（頼む・始める・止める）。声を始める・LLM の返事を受ける部分は run の中

use super::*;

/// 台本の話し方（頭に付ける絵文字・声の指示・音の大きさ）。おやすみモードが無ければ `None`
pub(super) type StoryLook = Option<(String, Option<String>, f32)>;

/// おやすみモードの声の指示を声の作り手に渡す
pub(super) fn story_style(voice: &mut dyn VoiceSource, look: &StoryLook) {
    if let Some((_, cap, _)) = look {
        voice.set_style(cap.as_deref());
    }
}

/// 話している途中で止めた（黙らせた・割り込み）。おやすみモードの声だったら、声の指示を戻してお話をやめる
pub(super) fn story_stop(
    story_now: &mut bool,
    voice: &mut dyn VoiceSource,
    live: Option<&mut LiveCfg>,
    why: &str,
    log: &mut Logger,
) {
    if std::mem::take(story_now) {
        voice.set_style(None);
        if let Some(st) = live.and_then(|l| l.story.as_mut()) {
            log.line(st.stop(why));
        }
    }
}

/// 今おやすみモードで話すことがあるか（`busy` の間は頼まない）
pub(super) fn story_want(
    live: Option<&mut LiveCfg>,
    busy: bool,
    now: u64,
) -> Option<crate::story::Act> {
    let (day, min, month) = crate::story::local_now();
    live?.story.as_mut()?.want(now, day, min, busy, month)
}

/// 話すことを始める。決めた一言か、LLM に頼めなかったときの決めた続きなら、その文を返す。
/// LLM に頼めたら `None`（返事を待つ）
pub(super) fn story_start(
    act: crate::story::Act,
    live: Option<&mut LiveCfg>,
    llm: Option<&ReplyWorker>,
    now: u64,
    log: &mut Logger,
) -> Option<String> {
    match act {
        crate::story::Act::Say { text, listen } => {
            log.line(format!(
                "--- おやすみモード（r97）: 決めた一言 {} ---",
                log.said(&text)
            ));
            if let (true, Some(l)) = (listen, live) {
                l.wake.button(now, false);
            }
            Some(text)
        }
        crate::story::Act::Ask {
            user,
            fallback,
            last,
        } => {
            log.line(format!(
                "--- おやすみモード（r97）: お話の{}を頼む ---",
                if last { "結び" } else { "続き" }
            ));
            let asked = llm.is_some_and(|l| {
                l.submit_story(
                    crate::story::SYSTEM,
                    &user,
                    &fallback,
                    crate::story::SEG_MAX_CHARS,
                )
            });
            (!asked).then_some(fallback)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::story::Act;

    #[test]
    fn say_gives_its_text_and_ask_without_llm_gives_the_fallback() {
        let mut log = Logger::new(None, Instant::now());
        let say = Act::Say {
            text: "おやすみ".into(),
            listen: true,
        };
        assert_eq!(
            story_start(say, None, None, 0, &mut log).as_deref(),
            Some("おやすみ")
        );
        let ask = Act::Ask {
            user: "続き".into(),
            fallback: "またあした".into(),
            last: true,
        };
        assert_eq!(
            story_start(ask, None, None, 0, &mut log).as_deref(),
            Some("またあした")
        );
    }
}
