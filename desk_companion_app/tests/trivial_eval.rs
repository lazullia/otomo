//! r45: 短すぎる聞き取りの判定を、聞き取り結果の文字列の表に当てて数える（測定用。既定では走らない）。
//! `DC_TRIVIAL_EVAL=表.tsv cargo test -p desk_companion_app --test trivial_eval -- --ignored --nocapture`
//! 表は 1 行 1 本で「グループ<TAB>文字列」。結果は「グループ<TAB>やり方<TAB>捨てた数<TAB>全体」。

use desk_companion_app::trivial::{is_trivial, Mode};
use std::collections::BTreeMap;

#[test]
#[ignore]
fn eval_table() {
    let Ok(p) = std::env::var("DC_TRIVIAL_EVAL") else {
        return;
    };
    let body = std::fs::read_to_string(p).expect("表を読めない");
    let mut n: BTreeMap<(String, &str), (usize, usize)> = BTreeMap::new();
    for line in body.lines() {
        let Some((g, t)) = line.split_once('\t') else {
            continue;
        };
        for m in [Mode::Fillers, Mode::Noise, Mode::Short] {
            let e = n.entry((g.to_string(), m.name())).or_default();
            e.1 += 1;
            if is_trivial(t, m) {
                e.0 += 1;
                println!("DROP\t{g}\t{}\t{t}", m.name());
            }
        }
    }
    for ((g, m), (d, a)) in n {
        println!("SUM\t{g}\t{m}\t{d}\t{a}");
    }
}

/// r46: 合成した信号（メモリの中だけ）を VAD（`Endpointer`、既定の設定）に通し、渡る発話の声の長さ・強さと、
/// 併用の既定しきい値での判定を出す。聞き取り（Haas）は回さない。話し声ではなく、雑音と正弦波の代わりの信号。
#[test]
#[ignore]
fn acoustic_synthetic() {
    use desk_companion_app::listen::{EndpointConfig, EndpointEvent, Endpointer};
    use desk_companion_app::trivial::Acoustic;
    const R: u32 = 16_000;
    let mut seed = 12345u64;
    let mut rnd = move || {
        seed = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        ((seed >> 33) as f64 / (1u64 << 31) as f64) * 2.0 - 1.0
    };
    let amp = |db: f64| 32768.0 * 10f64.powf(db / 20.0);
    let mut white = |ms: u64, db: f64| -> Vec<f64> {
        let a = amp(db) * 3f64.sqrt(); // 一様乱数の RMS は 1/√3
        (0..R as u64 * ms / 1000).map(|_| rnd() * a).collect()
    };
    let tone = |ms: u64, db: f64| -> Vec<f64> {
        let a = amp(db) * 2f64.sqrt();
        let n = R as u64 * ms / 1000;
        (0..n)
            .map(|i| {
                let t = i as f64 / R as f64;
                let env = (std::f64::consts::PI * i as f64 / n as f64).sin().powf(0.3);
                // 120 Hz の基本と倍音（声の代わり）
                env * a
                    * 0.8
                    * ((2.0 * std::f64::consts::PI * 120.0 * t).sin() * 0.7
                        + (2.0 * std::f64::consts::PI * 240.0 * t).sin() * 0.5
                        + (2.0 * std::f64::consts::PI * 360.0 * t).sin() * 0.3)
            })
            .collect()
    };
    let ac = Acoustic::default();
    let mut cases: Vec<(&str, Vec<f64>)> = Vec::new();
    for db in [-60.0, -40.0, -35.0] {
        cases.push((
            Box::leak(format!("定常の雑音 {db} dBFS 6 s").into_boxed_str()),
            white(6000, db),
        ));
    }
    for (ms, db) in [
        (60, -25.0),
        (200, -30.0),
        (350, -40.0),
        (500, -40.0),
        (500, -30.0),
        (1000, -45.0),
    ] {
        let mut v = white(1500, -55.0);
        let b = white(ms, db);
        v.extend(b);
        v.extend(white(1500, -55.0));
        cases.push((
            Box::leak(format!("床 -55 に雑音の塊 {ms} ms {db} dBFS").into_boxed_str()),
            v,
        ));
    }
    for (ms, db) in [
        (250, -23.0),
        (400, -23.0),
        (600, -23.0),
        (400, -38.0),
        (600, -38.0),
        (400, -50.0),
    ] {
        let mut v = white(1500, -55.0);
        let t = tone(ms, db);
        let n = white(ms, -55.0);
        v.extend(t.iter().zip(n).map(|(a, b)| a + b));
        v.extend(white(1500, -55.0));
        cases.push((
            Box::leak(format!("床 -55 に声の代わり {ms} ms {db} dBFS").into_boxed_str()),
            v,
        ));
    }
    for (name, sig) in cases {
        let s: Vec<i16> = sig
            .iter()
            .map(|x| x.clamp(-32768.0, 32767.0) as i16)
            .collect();
        let mut ep = Endpointer::new(R, EndpointConfig::default());
        let mut out = Vec::new();
        for c in s.chunks(320) {
            for e in ep.push(c) {
                match e {
                    EndpointEvent::Utterance {
                        voiced_ms,
                        voiced_db,
                        mut audio,
                        ..
                    } => {
                        audio.wipe();
                        let w = if ac.weak(voiced_ms, voiced_db) {
                            "捨てる"
                        } else {
                            "残す"
                        };
                        out.push(format!(
                            "渡る 声 {voiced_ms} ms {voiced_db:.1} dBFS →「うん」なら{w}"
                        ));
                    }
                    EndpointEvent::Dropped { voiced_ms } => {
                        out.push(format!("VAD で捨てる（声 {voiced_ms} ms）"))
                    }
                    EndpointEvent::Started | EndpointEvent::Breath { .. } => {}
                    EndpointEvent::Pause { mut audio, .. }
                    | EndpointEvent::Part { mut audio, .. } => audio.wipe(),
                }
            }
        }
        if out.is_empty() {
            out.push("話し始めにならない".into());
        }
        println!("ACOUSTIC\t{name}\t{}", out.join(" / "));
    }
}
