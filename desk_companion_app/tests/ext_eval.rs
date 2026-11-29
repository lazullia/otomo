//! r103: 知らせに天気予報・続きの話を添えたときの言い方を、本物の llama-server で見る（手で動かす。既定では動かない）。
//! `DC_EXT_EVAL=127.0.0.1:8081 DC_EXT_EVAL_SLOT=1 cargo test --release --test ext_eval -- --ignored --nocapture`
use desk_companion_app::ext::{with_extras, ExtEvent};
use desk_companion_app::llm::{HttpReplier, Replier, ReplyStyle};
use std::time::Duration;

#[test]
#[ignore]
fn ext_with_extras() {
    let Ok(addr) = std::env::var("DC_EXT_EVAL") else {
        return;
    };
    let model =
        std::env::var("DC_EXT_EVAL_MODEL").unwrap_or_else(|_| "gemma-4-26b-a4b-it-qat-q4_0".into());
    let mut r = HttpReplier::new(&addr, &model, ReplyStyle::default());
    r.slot = std::env::var("DC_EXT_EVAL_SLOT")
        .ok()
        .and_then(|s| s.parse().ok());
    let ev = |kind: &str, prompt: &str| {
        ExtEvent::parse(&format!(
            r#"{{"source":"ha","kind":"{kind}","entity":"x","value":"","prompt":"{prompt}","fallback":"おかえり","priority":"normal"}}"#
        ))
        .unwrap()
    };
    let wx = "東京地方 今日 晴れ 夕方から くもり、最高 18 度、降水確率 10%";
    let ag = "09:30〜10:00 歯医者、14:00〜15:00 転職の面接";
    let cases = [
        (
            ev(
                "morning",
                "朝、机に来た相手に短くおはようと挨拶してください。",
            ),
            Some(wx),
            None,
            Some("金曜の転職の面接"),
        ),
        (
            ev(
                "morning",
                "朝、机に来た相手に短くおはようと挨拶してください。",
            ),
            Some(wx),
            Some(ag),
            Some("猫と住める部屋探し"),
        ),
        (
            ev(
                "morning",
                "朝、机に来た相手に短くおはようと挨拶してください。",
            ),
            Some(wx),
            Some(ag),
            None,
        ),
        (
            ev(
                "morning",
                "朝、机に来た相手に短くおはようと挨拶してください。",
            ),
            Some(wx),
            None,
            None,
        ),
        (
            ev(
                "return",
                "帰ってきた相手に、おかえりと短く声をかけてください。",
            ),
            None,
            None,
            Some("猫と住める部屋探し"),
        ),
        (
            ev("seat", "机の前に座った相手に、短く声をかけてください。"),
            None,
            None,
            Some("照明の自動化の設定"),
        ),
    ];
    for (e, w, a, f) in cases {
        let rec = with_extras(&e.llm_record(), w, a, f);
        for _ in 0..2 {
            let out = r.ext(&rec, Duration::from_secs(30));
            println!(
                "{}\t{:?}\t{:?}\t{:?}\t{:?}",
                e.kind,
                w.is_some(),
                a.is_some(),
                f,
                out
            );
            std::thread::sleep(Duration::from_secs(3));
        }
    }
}
