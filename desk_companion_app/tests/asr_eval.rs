//! r162: `companion asr-eval`（オーナーが手で動かす読み上げの録音と採点）。
//! 本物のマイクは開かない: 端末でない標準入力では録らないこと・`--score-only` が合成の WAV と manifest だけで採点することを見る。
//! 置き場は一時の場所だけ（`$T` には書かない。`DC_TRIAL` も一時の場所に向ける）
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use desk_companion_app::asr_eval::{
    append_entry, new_session_dir, write_private, Entry, Status, MANIFEST, RATE, REPORT_JSONL,
    REPORT_TXT,
};
use desk_companion_app::wav16::encode_wav16;
use desk_companion_proto::audio::AudioBuffer;

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("dc-asr-eval-it-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn companion(trial: &Path) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_companion"));
    c.env("DC_TRIAL", trial)
        .env_remove("T")
        .stdin(Stdio::null())
        .arg("asr-eval");
    c
}

fn entry(i: usize, wav: Option<&str>, r: &str) -> Entry {
    Entry {
        index: i,
        wav: wav.map(String::from),
        reference: r.into(),
        status: if wav.is_some() {
            Status::Kept
        } else {
            Status::Skipped
        },
        redone: 0,
        capped: false,
        freeform: false,
        ms: 500,
    }
}

#[test]
fn non_tty_never_records_or_creates_dirs() {
    let d = tmp("notty");
    let out = d.join("out");
    let o = companion(&d).arg("--out").arg(&out).output().unwrap();
    let so = String::from_utf8_lossy(&o.stdout);
    assert_eq!(o.status.code(), Some(2), "{so}");
    assert!(so.contains("マイクは開かない"), "{so}");
    assert!(!so.contains("マイク: "), "マイクを開いた: {so}");
    assert!(!out.exists(), "置き場を作った");
    // --out が無くても、既定の置き場（DC_TRIAL の下）を作らない
    let o = companion(&d).output().unwrap();
    assert_eq!(o.status.code(), Some(2));
    assert!(!d.join("asr-eval").exists());
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn score_only_uses_fixtures_and_writes_private_report() {
    let d = tmp("score");
    let dir = new_session_dir(&d.join("asr-eval"), "2026-11-16-2100").unwrap();
    let wav = encode_wav16(&AudioBuffer::new(
        RATE,
        (0..8000)
            .map(|i| ((i as f32 * 0.05).sin() * 4000.0) as i16)
            .collect(),
    ));
    for (i, r) in [
        (1, "ルナ、明日の天気おしえて"),
        (3, "14時から打ち合わせが入ってるよね"),
    ] {
        let name = format!("{i:02}.wav");
        write_private(&dir.join(&name), &wav).unwrap();
        append_entry(&dir, &entry(i, Some(&name), r)).unwrap();
    }
    append_entry(&dir, &entry(2, None, "ちょっと待って")).unwrap();
    // 決めた文を順に返す偽物（--scripted。Haas は読まない）
    let o = companion(&d)
        .arg("--score-only")
        .arg(&dir)
        .args([
            "--scripted",
            "るな明日の天気教えて|十四時から打ち合わせが入ってるよね",
        ])
        .output()
        .unwrap();
    let so = String::from_utf8_lossy(&o.stdout);
    assert!(
        o.status.success(),
        "{so}{}",
        String::from_utf8_lossy(&o.stderr)
    );
    assert!(
        so.contains("マイクは開かない") && !so.contains("マイク: "),
        "{so}"
    );
    assert!(
        so.contains("[ 1] 字の誤り 素 18.2%（2/11）・揃え 18.2%（2/11）"),
        "{so}"
    );
    // 「14時」→「十四時」: 揃える前は数の誤り、揃えたあとは誤りなし
    assert!(
        so.contains("[ 3] 字の誤り 素 11.8%（2/17）・揃え 0.0%（0/17）"),
        "{so}"
    );
    assert!(so.contains("（揃える前: 数「14→十四」）"), "{so}");
    assert!(!so.contains("     誤り: 数「14→十四」"), "{so}");
    assert!(
        so.contains("まとめ: 残した 2（採点 2）・飛ばした 1・時間切れ 0・聞き取れない 0"),
        "{so}"
    );
    assert!(
        so.contains("字の誤り（CER・揃える前（素））: 全体 14.3%（4/28 字）"),
        "{so}"
    );
    assert!(
        so.contains("字の誤り（CER・数字などを揃えたあと）: 全体 7.1%（2/28 字）"),
        "{so}"
    );
    assert!(
        so.contains("誤りの種類（揃えたあと・かたまりの数）: 名前 0・数 0・終わり方 1"),
        "{so}"
    );
    assert!(
        so.contains("（揃える前の誤りの種類: 名前 0・数 1・終わり方 1"),
        "{so}"
    );
    let txt = std::fs::read_to_string(dir.join(REPORT_TXT)).unwrap();
    assert!(txt.contains("[ 1] 字の誤り 素 18.2%"));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let m = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(m(&d.join("asr-eval")), 0o700);
        assert_eq!(m(&dir), 0o700);
        for f in [REPORT_TXT, REPORT_JSONL, MANIFEST, "01.wav", "03.wav"] {
            assert_eq!(m(&dir.join(f)), 0o600, "{f}");
        }
    }
    // 書いたのは置き場の中の結果だけ（DC_TRIAL の下にほかのものを作らない）
    let mut names: Vec<String> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    assert_eq!(
        names,
        ["01.wav", "03.wav", MANIFEST, REPORT_JSONL, REPORT_TXT]
    );
    let top: Vec<String> = std::fs::read_dir(&d)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(top, ["asr-eval"]);
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn score_only_needs_haas_and_a_manifest() {
    let d = tmp("needs");
    let o = companion(&d).arg("--score-only").arg(&d).output().unwrap();
    assert_eq!(o.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&o.stdout).contains("--haas LIBSPEECH GGUF が要る"));
    let o = companion(&d)
        .arg("--score-only")
        .arg(&d)
        .args(["--scripted", "a"])
        .output()
        .unwrap();
    assert_eq!(o.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&o.stdout).contains("manifest.jsonl を読めない"));
    let _ = std::fs::remove_dir_all(&d);
}

/// 常駐（live）・run-all.sh からは動かない: 呼ぶのは `companion asr-eval` の腕だけ
#[test]
fn live_and_autostart_never_start_it() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let main = std::fs::read_to_string(root.join("src/bin/companion/main.rs")).unwrap();
    assert_eq!(main.matches("asr_eval::asr_eval(").count(), 1);
    let arm = main.find("\"asr-eval\" => {").expect("asr-eval の腕");
    let call = main.find("asr_eval::asr_eval(").unwrap();
    assert!(
        call > arm && call - arm < 400,
        "asr-eval の腕の外から呼んでいる"
    );
    // live の本体は asr_eval を使わない
    for e in std::fs::read_dir(root.join("src/run")).unwrap() {
        let p = e.unwrap().path();
        let t = std::fs::read_to_string(&p).unwrap();
        assert!(
            !t.contains("asr_eval") && !t.contains("asr-eval"),
            "{}",
            p.display()
        );
    }
    let run_all = std::fs::read_to_string(root.join("../autostart/run-all.sh")).unwrap();
    assert!(!run_all.contains("asr-eval") && !run_all.contains("asr_eval"));
    // 測る用の聞き直しの形（どの文も寄せる・強さを変える）は asr-eval だけ。live の用意（make_rec）は強さ 1.0 の聞き直しのまま
    for f in [
        "--asr-keywords-all",
        "--asr-keywords-alpha",
        "--asr-no-keywords",
        "--score-out",
        "--score-from-jsonl",
        "--prompts",
        "asr_eval_prompts",
        "ft-train-300",
    ] {
        assert!(!run_all.contains(f), "{f}");
    }
    // r164: 台本のファイルも asr-eval の腕に渡すだけ。live の本体は見ない
    assert_eq!(
        main.matches("asr_prompts").count(),
        2,
        "asr-eval の腕に渡すだけ"
    );
    for e in std::fs::read_dir(root.join("src/run")).unwrap() {
        let p = e.unwrap().path();
        let t = std::fs::read_to_string(&p).unwrap();
        assert!(
            !t.contains("--prompts") && !t.contains("asr_prompts"),
            "{}",
            p.display()
        );
    }
    assert_eq!(main.matches("asr_kw").count(), 2, "asr-eval の腕に渡すだけ");
    let setup = std::fs::read_to_string(root.join("src/bin/companion/setup.rs")).unwrap();
    assert!(setup.contains("keyword_retry(words, cfg, HAAS_KEYWORDS_ALPHA, note)"));
    assert!(setup.contains("pub const HAAS_KEYWORDS_ALPHA: f32 = 1.0;"));
    assert!(!setup.contains("AlwaysKeywords") && !setup.contains("transcribe_f32_kw"));
    // live の呼びかけの腕に入っていない
    assert!(main.contains("\"live\" | \"voice\" | \"chat\" | \"echo-check\" => {}"));
}

/// r162 の追い: `--score-out` は結果を別の置き場に書き、録った置き場には何も足さない。3 つめの数（名前の読み）も出る
#[test]
fn score_out_keeps_session_dir_and_reports_alias_cer() {
    let d = tmp("scoreout");
    let dir = new_session_dir(&d.join("asr-eval"), "2026-11-16-2200").unwrap();
    let wav = encode_wav16(&AudioBuffer::new(
        RATE,
        (0..8000)
            .map(|i| ((i as f32 * 0.05).sin() * 4000.0) as i16)
            .collect(),
    ));
    for (i, r) in [(1, "Claudeの依頼キャンセル"), (2, "Geminiに調べてもらって")] {
        let name = format!("{i:02}.wav");
        write_private(&dir.join(&name), &wav).unwrap();
        append_entry(&dir, &entry(i, Some(&name), r)).unwrap();
    }
    let out = d.join("measure/cfg");
    let o = companion(&d)
        .arg("--score-only")
        .arg(&dir)
        .args([
            "--scripted",
            "クロードの依頼キャンセル|ゼミに調べてもらって",
            "--asr-keywords-all",
            "--haas-keywords",
            "ルナ|クロード",
            "--score-out",
        ])
        .arg(&out)
        .output()
        .unwrap();
    let so = String::from_utf8_lossy(&o.stdout);
    assert!(o.status.success(), "{so}");
    assert!(so.contains("「ルナ|クロード」"), "{so}");
    // クロード は Claude の読み: 読みを揃えたあとは誤りなし。ゼミ は ジェミニ でないので誤りのまま
    assert!(
        so.contains("[ 1] 字の誤り 素 42.9%（6/14）・揃え 42.9%（6/14）・読みも 0.0%（0/11）"),
        "{so}"
    );
    assert!(so.contains("（読みも揃えたあと: 誤り無し）"), "{so}");
    assert!(so.contains("[ 2] 字の誤り 素"), "{so}");
    assert!(
        so.contains("[ 2] 字の誤り 素 42.9%（6/14）・揃え 42.9%（6/14）・読みも 25.0%（3/12）"),
        "{so}"
    );
    assert!(
        so.contains("字の誤り（CER・名前の読みも揃えたあと）"),
        "{so}"
    );
    let mut names: Vec<String> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    assert_eq!(
        names,
        ["01.wav", "02.wav", MANIFEST],
        "録った置き場に結果を書いた"
    );
    let mut got: Vec<String> = std::fs::read_dir(&out)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    got.sort();
    assert_eq!(got, ["config.txt", REPORT_JSONL, REPORT_TXT]);
    let j = std::fs::read_to_string(out.join(REPORT_JSONL)).unwrap();
    assert!(j.contains("\"cer_alias\":0.0"), "{j}");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let m = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(m(&out), 0o700);
        for f in ["config.txt", REPORT_TXT, REPORT_JSONL] {
            assert_eq!(m(&out.join(f)), 0o600, "{f}");
        }
    }
    let _ = std::fs::remove_dir_all(&d);
}

/// r162 の追い 3: `--score-from-jsonl` は別に動かした聞き取り（whisper.cpp など）の文で同じ採点をする。
/// Haas は要らず WAV も読まない。--score-out が無ければ断る（録った置き場の score.txt を上書きしない）
#[test]
fn score_from_jsonl_scores_external_hyps_without_touching_session() {
    let d = tmp("hyps");
    let dir = new_session_dir(&d.join("asr-eval"), "2026-11-16-2300").unwrap();
    // WAV は置かない（読まないので無くてよい）
    for (i, r) in [
        (1, "Claudeの依頼キャンセル"),
        (2, "ルナ、おはよう"),
        (3, "うん"),
    ] {
        append_entry(&dir, &entry(i, Some(&format!("{i:02}.wav")), r)).unwrap();
    }
    let hyps = d.join("hyps.jsonl");
    std::fs::write(
        &hyps,
        "{\"id\":\"1\",\"hyp\":\"クロードの依頼キャンセル\",\"ms\":310.4}\n\
         {\"id\":2,\"hyp\":\" ルナ、おはよう。\",\"ms\":200}\n\
         {\"id\":3,\"hyp\":\"\",\"ms\":90}\n",
    )
    .unwrap();
    // --score-out が無いと断る（何も書かない）
    let o = companion(&d)
        .arg("--score-only")
        .arg(&dir)
        .arg("--score-from-jsonl")
        .arg(&hyps)
        .output()
        .unwrap();
    assert_eq!(o.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&o.stdout).contains("--score-out DIR が要る"));
    // --score-only が無いと断る（録らない）
    let o = companion(&d)
        .arg("--score-from-jsonl")
        .arg(&hyps)
        .output()
        .unwrap();
    assert_eq!(o.status.code(), Some(2));
    let out = d.join("measure/whisper");
    let o = companion(&d)
        .arg("--score-only")
        .arg(&dir)
        .arg("--score-from-jsonl")
        .arg(&hyps)
        .arg("--score-out")
        .arg(&out)
        .output()
        .unwrap();
    let so = String::from_utf8_lossy(&o.stdout);
    assert!(o.status.success(), "{so}");
    assert!(so.contains("聞き取りはしない"), "{so}");
    assert!(!so.contains("Haas"), "Haas を読み込んだ: {so}");
    assert!(
        so.contains("[ 1] 字の誤り 素 42.9%（6/14）・揃え 42.9%（6/14）・読みも 0.0%（0/11）"),
        "{so}"
    );
    let j = std::fs::read_to_string(out.join(REPORT_JSONL)).unwrap();
    let rows: Vec<serde_json::Value> = j
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[0]["ms"], 310);
    assert_eq!(rows[1]["cer_norm"], 0.0, "{j}");
    assert_eq!(rows[2]["status"], "not_recognized", "{j}");
    let cfg = std::fs::read_to_string(out.join("config.txt")).unwrap();
    assert!(cfg.contains("hyps.jsonl"), "{cfg}");
    let names: Vec<String> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names, [MANIFEST], "録った置き場に書いた");
    let _ = std::fs::remove_dir_all(&d);
}

/// r164: `--prompts FILE` が無い・空・`--freeform` といっしょ・`--score-only` といっしょのときは、
/// 置き場を作らず・マイクを開かず終わる。あっても端末でなければ今までどおり録らない
#[test]
fn prompts_errors_never_open_mic_or_create_dirs() {
    let d = tmp("prompts");
    let out = d.join("out");
    let run = |args: &[&std::ffi::OsStr]| {
        let o = companion(&d)
            .arg("--out")
            .arg(&out)
            .args(args)
            .output()
            .unwrap();
        let so = String::from_utf8_lossy(&o.stdout).into_owned();
        assert_eq!(o.status.code(), Some(2), "{so}");
        assert!(!so.contains("マイク: "), "マイクを開いた: {so}");
        assert!(!out.exists(), "置き場を作った: {so}");
        assert!(!d.join("asr-eval").exists());
        so
    };
    let missing = d.join("none.txt");
    let so = run(&["--prompts".as_ref(), missing.as_os_str()]);
    assert!(
        so.contains("を読めない") && so.contains("マイクは開かない"),
        "{so}"
    );
    let empty = d.join("empty.txt");
    std::fs::write(&empty, "# 注だけ\n\n").unwrap();
    let so = run(&["--prompts".as_ref(), empty.as_os_str()]);
    assert!(so.contains("文が無い"), "{so}");
    let ok = d.join("ok.txt");
    std::fs::write(&ok, "ポモドーロを25分で始めて\n").unwrap();
    let so = run(&["--prompts".as_ref(), ok.as_os_str(), "--freeform".as_ref()]);
    assert!(so.contains("いっしょに使えない"), "{so}");
    let so = run(&[
        "--prompts".as_ref(),
        ok.as_os_str(),
        "--score-only".as_ref(),
        d.as_os_str(),
    ]);
    assert!(so.contains("--prompts は録るときだけ"), "{so}");
    // 読めるファイルでも、端末でなければ録らない
    let so = run(&["--prompts".as_ref(), ok.as_os_str()]);
    assert!(
        so.contains("端末") && so.contains("マイクは開かない"),
        "{so}"
    );
    let _ = std::fs::remove_dir_all(&d);
}

/// r164: 学習用の台本ファイル（録る文だけ。音は入れない）。約 300 の重ならない文、ルナは控えめ、
/// 名前とふだんの頼みが入り、書き方は採点の揃えと同じ（数字は算用数字・14:00 の形を使わない・℃ でなく度・おしえて）
#[test]
fn ft_train_300_prompt_file() {
    use desk_companion_app::asr_eval::{num_norm, parse_prompts, SCRIPT};
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let text = std::fs::read_to_string(root.join("asr_eval_prompts/ft-train-300.txt")).unwrap();
    let raw: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .collect();
    let lines = parse_prompts(&text);
    assert_eq!(lines.len(), raw.len(), "同じ文が 2 度ある");
    assert!((280..=320).contains(&lines.len()), "{}", lines.len());
    let n = lines.len();
    let count = |w: &str| lines.iter().filter(|l| l.contains(w)).count();
    // ルナは 15% まで。呼びかけだけ・「ルナ、」で始まるのは少し
    assert!(count("ルナ") * 100 <= n * 15, "ルナ {}/{n}", count("ルナ"));
    assert!(count("ルナ") >= 10, "ルナが少なすぎる");
    assert!(lines.iter().filter(|l| l.as_str() == "ルナ").count() <= 1);
    assert!(lines.iter().filter(|l| l.starts_with("ルナ、")).count() <= 6);
    for (w, min) in [
        ("コハク", 10),
        ("ポモドーロ", 10),
        ("Gemini", 10),
        ("Claude", 10),
        ("iPhone", 2),
        ("Mac", 2),
        ("CO2", 2),
        ("二酸化炭素", 2),
        ("ホームアシスタント", 2),
        ("アップル", 2),
        ("日経平均", 2),
        ("東京", 1),
        ("横浜", 1),
        ("大阪", 1),
        ("渋谷", 1),
        ("天気", 5),
        ("換気", 3),
        ("予定", 5),
        ("タイマー", 3),
        ("株", 3),
        ("おしえて", 5),
        ("してくれる", 3),
        ("かな", 5),
        ("だよね", 3),
        ("ちょっと", 5),
    ] {
        assert!(
            count(w) >= min,
            "「{w}」が {} 文（{min} 以上ほしい）",
            count(w)
        );
    }
    // 名前は呼びかけだけでなく文の途中にも
    for w in ["コハク", "ポモドーロ", "Gemini", "Claude"] {
        assert!(
            lines
                .iter()
                .filter(|l| l.contains(w) && !l.starts_with(w))
                .count()
                >= 3,
            "{w}"
        );
    }
    for l in &lines {
        let c = l.chars().count();
        assert!(c <= 36, "長すぎる: {l}");
        // 書き方: 時刻の 14:00 形・℃・全角数字・教えて は使わない
        assert!(
            !l.contains(':') && !l.contains('：'),
            "時刻は 14時 の形で: {l}"
        );
        assert!(!l.contains('℃') && !l.contains("パーセント"), "{l}");
        assert!(!l.chars().any(|ch| ('０'..='９').contains(&ch)), "{l}");
        assert!(!l.contains("教えて"), "おしえて で: {l}");
        // 漢数字で書いた数は無い（揃えで変わらない）。「一緒」「二酸化炭素」などは揃えでも残る
        assert_eq!(num_norm(l), *l, "漢数字の数がある: {l}");
        // 個人の情報らしいもの（電話番号・メール）は無い
        assert!(!l.contains('@'), "{l}");
        assert!(
            l.chars().filter(|ch| ch.is_ascii_digit()).count() <= 5,
            "数字が長い: {l}"
        );
    }
    assert!(lines.iter().filter(|l| l.chars().count() <= 28).count() * 100 >= n * 90);
    // 学習用の文に、取っておいた試す台本（SCRIPT）をそのまま入れない
    for s in SCRIPT {
        assert!(!lines.iter().any(|l| l == s), "試す台本と同じ: {s}");
    }
}
