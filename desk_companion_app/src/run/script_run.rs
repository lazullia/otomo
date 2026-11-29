//! r159: 台本の読み上げ（`--script-read`）を話す部分の小物。頼みの受け取り・区切りの順は `crate::script_read`

use super::*;

/// 読み上げの決めた一言（止める・待つ・続ける）を話す支度。文は決めた言い方だけ（台本の中身ではない）
pub(super) fn script_say(
    turn: &mut Turn,
    script_now: &mut bool,
    reply: &mut String,
    say: &str,
    now: u64,
) {
    *script_now = true;
    turn.felt = true;
    turn.feeling = Emotion::Calm;
    turn.timing.mark(Mark::Recognized, now);
    *reply = say.to_string();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::script_read::{Next, ScriptRead, STOP_TEXT};

    #[test]
    fn stop_reply_is_a_fixed_line_and_marks_the_turn_as_script() {
        let mut turn = Turn::default();
        let (mut now_flag, mut reply) = (false, String::new());
        script_say(&mut turn, &mut now_flag, &mut reply, STOP_TEXT, 5);
        assert!(now_flag && turn.felt);
        assert_eq!(reply, STOP_TEXT);
        assert_eq!(turn.timing.get(Mark::Recognized), Some(5));
    }

    /// 読み上げは静かな時間・黙らせる時刻を見ない（自分で選んで始めたもの）。読んでいる間は `active` で
    /// 自分から話すもの（知らせ・外のイベント・ラジオ・夜のふりかえり・おやすみモードの始まり）を後に回す
    #[test]
    fn reading_is_not_gated_by_quiet_and_holds_own_talk_until_done() {
        let d = std::env::temp_dir().join(format!("dc-script-run-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("a.txt"), "ひとつ。").unwrap();
        // 静かな時間の門（知らせの門・外のイベントの門）は、読み上げの入口（poll・want）に渡らない。
        // 静かな時間（0〜23 時）でも、そのまま読む
        let mut gate = crate::notice::NoticeGate::new(
            Some(crate::inbox::Quiet {
                start_h: 0,
                end_h: 23,
            }),
            0,
            None,
        );
        assert_eq!(gate.verdict(0), crate::notice::Verdict::Quiet);
        let mut s = ScriptRead::new(d.clone());
        s.remote().play("a.txt").unwrap();
        s.poll(0);
        assert!(s.active(), "読んでいる間は自分から話すものを後に回す");
        assert!(matches!(s.want(0, false), Some(Next::Seg { .. })));
        s.spoken(10);
        assert_eq!(
            s.want(20, false),
            Some(Next::Say(crate::script_read::END_TEXT))
        );
        s.spoken(30);
        assert!(!s.active(), "読み終えたら戻す");
        let _ = std::fs::remove_dir_all(&d);
    }
}
