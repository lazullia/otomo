//! 起動のときの用意: 返事を考える部分・声の作り手・聞き取り・記憶を立てる。
use std::path::PathBuf;

use desk_companion_app::calib::{calibrate, CAL_TEXTS, R11_CAL};
use desk_companion_app::llm::{HttpReplier, ReplyWorker};
use desk_companion_app::rec::RecWorker;
use desk_companion_app::run::Logger;
use desk_companion_app::voice::{
    FakeVoice, Fallback, IrodoriOptions, IrodoriVoice, SentenceSplit, VoiceSource,
};
use desk_companion_app::wav16::parse_wav16;
use desk_companion_proto::audio::{ScriptedRecognizer, SpeechRecognizer};
use desk_companion_proto::vowel::VowelConfig;

use crate::args::LlmOpt;
use crate::{usage, DEFAULT_HTTP_ADDR, DEFAULT_HTTP_MODEL};

/// r161: 聞き取った文の直し役を立てる（`--asr-fix` のときだけ。`--no-llm` なら立てず、もとの文のまま）。
/// スロットが会話の `--llm-slot` と同じなら使い方の誤りで止める
pub fn make_asr_fix(o: &LlmOpt, log: &mut Logger) -> Option<desk_companion_app::asr_fix::AsrFix> {
    use desk_companion_app::asr_fix::{http_ask, AsrFix, AsrFixCfg, MAX_CHARS};
    if !o.asr_fix {
        return None;
    }
    if o.no_llm {
        log.line("聞き取りの直し（r161）: --no-llm なので直さない（聞き取った文のまま）".into());
        return None;
    }
    let slot = o.asr_fix_slot().unwrap_or_else(|e| {
        eprintln!("{e}");
        usage()
    });
    let addr = o
        .http
        .clone()
        .unwrap_or_else(|| DEFAULT_HTTP_ADDR.to_string());
    log.line(format!(
        "聞き取りの直し（r161）: 聞き取った文（呼びかけだけ・{MAX_CHARS} 字より長い文を除く）を {addr} のスロット {} で直す。{} ms 待って来なければ、もとの文で進む。直しすぎ（揃えた字の距離 2 字・長さの違い 1 字まで。21 字からは距離 3 字）は受けない。文は記録に書かない",
        slot.map_or("（llama-server が選ぶ）".to_string(), |n| n.to_string()),
        o.asr_fix_ms
    ));
    Some(AsrFix::new(
        AsrFixCfg {
            ms: o.asr_fix_ms,
            slot,
            model: o
                .model
                .clone()
                .unwrap_or_else(|| DEFAULT_HTTP_MODEL.to_string()),
        },
        http_ask(addr),
    ))
}

/// 返事を考える部分を立てる。最初の 1 回は遅い（文の読み込み）ので、鳴らさずに 1 度聞いておく。
pub fn make_llm(o: &LlmOpt, log: &mut Logger) -> Option<ReplyWorker> {
    if o.no_llm {
        log.line("返事を考える: 固定の返事（--no-llm）".into());
        return None;
    }
    let style = o.style.clone();
    let addr = o.http.as_deref().unwrap_or(DEFAULT_HTTP_ADDR);
    let mut r = HttpReplier::new(
        addr,
        o.model.as_deref().unwrap_or(DEFAULT_HTTP_MODEL),
        style.clone(),
    );
    if let Some(n) = o.slot {
        log.line(format!(
            "返事の頼みは llama-server のスロット {n} に（--llm-slot、r100）"
        ));
        r.slot = Some(n);
    }
    if let Some(n) = o.ext_slot {
        log.line(format!(
            "イベントの言い方と温めの頼みは llama-server のスロット {n} に（--llm-ext-slot、r105。会話のスロットの使い回しを崩さない）"
        ));
        r.ext_slot = Some(n);
    }
    // r65: 中国語の言葉のトークンを作らせない（`--no-zh-ban` で付けない）
    if o.zh_ban {
        match desk_companion_app::llm::zh_ban_tokens(addr) {
            Ok(ids) => {
                log.line(format!(
                    "中国語の言葉を作らせない（logit_bias、r65）: {} トークン",
                    ids.len()
                ));
                r = r.with_ban(ids);
            }
            Err(e) => log.line(format!(
                "中国語の言葉を作らせない（r65）: トークンを聞けない（{e}）。付けずに続ける"
            )),
        }
    }
    log.line(format!(
        "返事を考える: {}、時間の上限 {:.1} 秒、長さの上限 {} 文字・{} トークン、温度 {}、指示の例 {} 組、文法の制限 {}",
        desk_companion_app::llm::Replier::name(&r),
        o.timeout.as_secs_f32(),
        style.max_chars,
        style.max_tokens,
        style.temperature,
        style.examples.len(),
        style.grammar.as_ref().map(|g| format!("あり（JIS の漢字・かなだけ・文を 1〜3 つ。{} 文字）", g.chars().count())).unwrap_or_else(|| "なし".into())
    ));
    log.line(format!("キャラクターの指示: 「{}」", style.system));
    if let Some((fm, m)) = style.stream {
        log.line(format!("返事を流れで受ける（--llm-stream）: 最初の区切り {fm} 字・区切り {m} 字が揃ったら先に声を作り始める（鳴らすのは全文が揃ってから）"));
    }
    if let Some(a) = &style.avoid_short {
        log.line(format!(
            "短い返事を避ける（r27）: 指示 {}・文法 {}・作り直し {}、{} 字より短い返事が対象",
            a.prompt, a.grammar, a.check, a.min_chars
        ));
    }
    let w = ReplyWorker::spawn(Box::new(r), style, o.timeout);
    if o.warm {
        w.submit("こんにちは。");
        match w.wait_reply(o.timeout + std::time::Duration::from_secs(2)) {
            Some(r) => log.line(format!(
                "返事を考える部分の準備（鳴らさずに 1 度聞く）: {} ms、{}{}{}",
                r.ms,
                if r.from_llm {
                    "LLM "
                } else {
                    "固定に戻した "
                },
                log.said(&r.text),
                r.note.map(|n| format!("（{n}）")).unwrap_or_default()
            )),
            None => log.line("返事を考える部分の準備: 返事が来ない".into()),
        }
    }
    Some(w)
}

/// 声の作り手を立てる。Irodori（使えないときは OS の声に替える）か、--irodori が無ければ OS の声（--fake で合成の偽物）。
/// 文は句点・読点で区切って前から作る（最初の声を早くするため）。
pub fn make_voice(
    fake: bool,
    irodori: Option<(&str, &str)>,
    fallback: bool,
    opts: IrodoriOptions,
    join: bool,
    log: &mut Logger,
) -> Box<dyn VoiceSource> {
    if let Some((launcher, caption)) = irodori {
        let split_min = opts.split_min_chars.max(1);
        let split_comma = opts.split_comma;
        let first_min = opts.first_split_min;
        let mut v = IrodoriVoice::spawn_with(launcher, caption, opts.clone()).unwrap_or_else(|e| {
            log.line(e);
            std::process::exit(2)
        });
        match v.wait_ready(std::time::Duration::from_secs(600)) {
            Ok(ms) => log.line(format!(
                "Irodori の準備（子の起動から読み込みの終わりまで）: {ms} ms"
            )),
            Err(e) if fallback => {
                log.line(format!("Irodori を用意できない: {e}（代わりの声で続ける）"))
            }
            Err(e) => {
                log.line(format!("Irodori を用意できない: {e}"));
                std::process::exit(2)
            }
        }
        let v: Box<dyn VoiceSource> = if fallback {
            Box::new(Fallback::new(
                Box::new(v),
                make_voice(fake, None, false, opts, false, log),
                48_000,
            ))
        } else {
            Box::new(v)
        };
        let mut s = SentenceSplit::new(v, split_min, split_comma);
        s.first_min_chars = first_min;
        s.join = join;
        return Box::new(s);
    }
    #[cfg(target_os = "macos")]
    if !fake {
        let mut s = SentenceSplit::new(desk_companion_app::voice::OsVoice::new(None), 4, true);
        s.join = join;
        return Box::new(s);
    }
    let _ = fake;
    let mut s = SentenceSplit::new(FakeVoice::new(150, 40, 100), 4, true);
    s.join = join;
    Box::new(s)
}

/// 最初の 1 回だけ遅い（初回の読み込み）ため、鳴らさずに 1 度作っておく。そのとき合わせ用の文を区切らずに丸ごと作り、
/// 声の主に合わせる母音の設定を作る（声はメモリの中だけで、すぐ 0 にして捨てる）。
pub fn warm_up(v: &mut dyn VoiceSource, log: &mut Logger, limit_s: u64) -> VowelConfig {
    let cal = calibrate(v, &CAL_TEXTS[..R11_CAL], limit_s);
    log.line(format!(
        "声の作り手の準備（鳴らさずに合わせ用の文を丸ごと作る）: {} ms（{} Hz、声のある窓 {}）",
        cal.ms, cal.rate, cal.frames
    ));
    let cfg = cal.config_r11();
    log.line(format!(
        "母音の合わせ: 倍率 {:?}、母音ごとの基準 {}、揃える窓 {}、距離の上限 {}",
        cal.scale,
        match (&cfg.refs, &cal.refs) {
            (Some(r), _) => format!("{r:?}"),
            (None, Some(_)) => "使わない".into(),
            (None, None) => "作れない（倍率だけ）".into(),
        },
        cfg.smooth,
        cfg.max_distance
    ));
    cfg
}

/// r23: 起動のときに、話し始めの温め（「うん」・1 step。声は捨てる）を `n` 回先に流しておく（既定 0）。
/// r21 の測定で、起動直後の 1〜2 回目の温めが 7〜56 秒かかる回があったための試し。1 回ごとに最大 `limit_s` 秒待つ
pub fn warm_start(v: &mut dyn VoiceSource, log: &mut Logger, n: u32, limit_s: u64) {
    for i in 0..n {
        let t0 = std::time::Instant::now();
        v.warm();
        loop {
            let _ = v.poll();
            if v.status().is_some_and(|s| s.contains("待機")) {
                break;
            }
            if t0.elapsed().as_secs() >= limit_s {
                log.line(format!(
                    "起動のときの温め {}: {limit_s} 秒で待つのをやめた",
                    i + 1
                ));
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        log.line(format!(
            "起動のときの温め {}: {} ms",
            i + 1,
            t0.elapsed().as_millis()
        ));
    }
}

/// WAV を読む（PCM 16bit だけ。メモリの中だけ）。読めなければ終わる。
pub fn read_wav(
    p: &std::path::Path,
    log: &mut Logger,
) -> (String, desk_companion_proto::audio::AudioBuffer) {
    let bytes = std::fs::read(p).unwrap_or_else(|e| {
        log.line(format!("WAV を読めない {}: {e}", p.display()));
        std::process::exit(2)
    });
    let audio = parse_wav16(&bytes).unwrap_or_else(|| {
        log.line("PCM 16bit の WAV だけ".into());
        std::process::exit(2)
    });
    let name = p
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default();
    (name, audio)
}

/// 聞き取りを用意する。用意できなければ終わる。
/// r91: 聞き直しで寄せる強さ（Haas の既定 2。読み上げの声で、1.0 なら「瑠那」「ルノア」は「ルナ」に寄り、鼻歌は寄らない）
pub const HAAS_KEYWORDS_ALPHA: f32 = 1.0;

/// r90/r91: 聞き直し（短い文が呼びかけでなければ `words` に寄せて聞き直し、名前だけになったときだけ使う）。
/// live（[`make_rec`]）は強さ [`HAAS_KEYWORDS_ALPHA`]。r162 の asr-eval は強さを変えて測るときにも同じものを使う
pub fn keyword_retry(
    words: String,
    cfg: desk_companion_app::wake::WakeCfg,
    alpha: f32,
    note: std::sync::Arc<std::sync::Mutex<Option<desk_companion_haas::RetryNote>>>,
) -> desk_companion_haas::KeywordRetry {
    desk_companion_haas::KeywordRetry {
        words,
        should_retry: Box::new(desk_companion_app::wake::worth_retry),
        is_wake: {
            let cfg = cfg.clone();
            Box::new(move |t| {
                !matches!(
                    desk_companion_app::wake::match_wake(&cfg, t),
                    desk_companion_app::wake::Match::No
                )
            })
        },
        alpha,
        note,
        accept: Box::new(move |t| {
            matches!(
                desk_companion_app::wake::match_wake(&cfg, t),
                desk_companion_app::wake::Match::Wake { ref rest, .. } if rest.is_empty()
            )
        }),
    }
}

pub fn make_rec(
    haas: Option<(PathBuf, PathBuf)>,
    scripted: Option<String>,
    keywords: Option<(String, desk_companion_app::wake::WakeCfg)>,
    haas_device: Option<String>,
    log: &mut Logger,
) -> RecWorker {
    // r91: 聞き直しを使ったときの最初の文（記録用）
    let note = std::sync::Arc::new(std::sync::Mutex::new(
        None::<desk_companion_haas::RetryNote>,
    ));
    let note_rec = keywords.as_ref().map(|_| note.clone());
    if let (Some(k), true) = (&keywords, haas.is_some()) {
        log.line(format!(
            "聞き直し（--haas-keywords、r90）: {} 字までの短い文（かな・漢字だけで、母音・「ん」だけではないもの）が呼びかけでなかったら、「{}」に寄せて（強さ {}）聞き直し、名前だけになったときだけそれを使う。聞き取れなかった音は聞き直さない",
            desk_companion_app::wake::RETRY_MAX_CHARS, k.0, HAAS_KEYWORDS_ALPHA
        ));
    }
    let mut rec = if let Some((lib, model)) = haas {
        let name = format!(
            "Haas-ja-v1.0（speech.cpp、{}）",
            model
                .file_name()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_default()
        );
        let haas_device_load = haas_device.clone();
        RecWorker::spawn(&name, move || {
            desk_companion_haas::HaasAsr::load(&lib, &model, haas_device_load.as_deref())
                .map(|mut h| {
                    if let Some((words, cfg)) = keywords {
                        h.retry = Some(keyword_retry(words, cfg, HAAS_KEYWORDS_ALPHA, note));
                    }
                    Box::new(h) as Box<dyn SpeechRecognizer>
                })
                .map_err(|e| e.0)
        })
    } else if let Some(t) = scripted.clone().filter(|t| t.contains('|')) {
        // r59: `|` で区切ると、音が入るたびに順に返す（最後のあとは最初に戻る。確かめ用）
        RecWorker::spawn("決めた文を順に返す偽物", move || {
            Ok(Box::new(ScriptedSeq {
                texts: t.split('|').map(String::from).collect(),
                next: 0,
            }) as Box<dyn SpeechRecognizer>)
        })
    } else if let Some(t) = scripted {
        RecWorker::spawn("決めた文を返す偽物", move || {
            Ok(Box::new(ScriptedRecognizer { reply: t }) as Box<dyn SpeechRecognizer>)
        })
    } else {
        usage()
    };
    rec.retry_note = note_rec;
    match rec.wait_ready() {
        Ok(ms) => {
            let dev = haas_device.as_deref().unwrap_or("auto");
            let rss = process_rss_mb();
            log.line(format!("聞き取りの用意: {ms} ms（{}、装置 {dev}）", rec.name));
            if let Some(mb) = rss {
                log.line(format!("本体の RSS: {mb} MB（聞き取りの用意のあと）"));
            }
        }
        Err(e) => {
            log.line(format!("聞き取りを用意できない: {e}"));
            std::process::exit(2);
        }
    }
    rec
}

fn process_rss_mb() -> Option<u64> {
    let out = std::process::Command::new("ps")
        .args(["-p", &std::process::id().to_string(), "-o", "rss="])
        .output()
        .ok()?;
    let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let kb: u64 = s.split_whitespace().next()?.parse().ok()?;
    Some(kb / 1024)
}

/// r59: 決めた文を順に返す偽物（`--scripted "a|b|c"`）。無音なら聞き取れないとする（`ScriptedRecognizer` と同じ）
struct ScriptedSeq {
    texts: Vec<String>,
    next: usize,
}

impl SpeechRecognizer for ScriptedSeq {
    fn recognize(
        &mut self,
        buf: &desk_companion_proto::audio::AudioBuffer,
    ) -> Result<String, desk_companion_proto::audio::AudioError> {
        if !buf.samples().iter().any(|&s| s != 0) {
            return Err(desk_companion_proto::audio::AudioError::NotRecognized);
        }
        let t = self.texts[self.next % self.texts.len()].clone();
        self.next += 1;
        Ok(t)
    }
}

/// 記憶のフラグ（`--memory-*`）
pub struct MemoryOpt<'a> {
    pub dir: Option<&'a std::path::Path>,
    pub daily: bool,
    pub rollup: bool,
    pub recall: bool,
    pub forget_voice: bool,
    pub diary_voice: bool,
    /// 会話がうまくいったかの印（`--memory-reflect`）
    pub reflect: bool,
    pub today: Option<String>,
    pub max_chars: Option<usize>,
    /// r102: dreaming の保管庫（`--memory-dream VAULT`）
    pub dream: Option<&'a std::path::Path>,
    /// task-runner の調べものメモの置き場（`--memory-notes DIR`）
    pub notes: Option<&'a std::path::Path>,
    /// `--memory-impression`（既定オフ。`--memory-dream` があるときだけ）
    pub impression: bool,
    /// `--memory-guard`（既定オフ）と避ける時間・余裕・作業印ファイル
    pub guard: bool,
    /// `--memory-keep-versions`（既定オフ）。整理の書き込みを版の層つきの一括置き換えにする
    pub keep_versions: bool,
    pub avoid: &'a [desk_companion_app::ext::QuietSpan],
    pub avoid_margin_min: u32,
    pub busy_file: Option<&'a std::path::Path>,
    pub busy_stale_min: u32,
    /// `--memory-guard` が参照する shiori / `--ext-quiet` の設定
    pub shiori_night: bool,
    pub shiori_window: Option<desk_companion_app::ext::QuietSpan>,
    pub ext_quiet: Option<desk_companion_app::ext::QuietSpan>,
    pub min_free_pct: u32,
    pub min_free_mb: u64,
}

/// r48: `--memory-dir` と `--memory-daily` が両方あるときだけ記憶を開く。開けなければ記憶なしで続ける
pub fn open_memory(
    m: MemoryOpt<'_>,
    o: &LlmOpt,
    log: &mut Logger,
) -> Option<desk_companion_app::memory::Memory> {
    use desk_companion_app::memory;
    let MemoryOpt {
        dir,
        daily,
        rollup,
        recall,
        forget_voice,
        diary_voice,
        reflect,
        today,
        max_chars,
        dream,
        notes: notes_dir,
        impression,
        guard,
        keep_versions,
        avoid,
        avoid_margin_min,
        busy_file,
        busy_stale_min,
        shiori_night,
        shiori_window,
        ext_quiet,
        min_free_pct,
        min_free_mb,
    } = m;
    let guard_sub = !avoid.is_empty()
        || avoid_margin_min != memory::guard::DEFAULT_MARGIN_MIN
        || busy_file.is_some()
        || busy_stale_min != memory::guard::DEFAULT_BUSY_STALE_MIN;
    if guard_sub && !guard {
        log.line(
            "記憶: --memory-avoid / --memory-avoid-margin-min / --memory-busy-file / --memory-busy-stale-min は --memory-guard が付いているときだけ働く（無視して続ける）"
                .into(),
        );
    }
    if guard && !(dir.is_some() && daily) {
        log.line(
            "記憶: --memory-guard は --memory-dir と --memory-daily がそろったときだけ働く。記憶なしで続ける"
                .into(),
        );
    }
    if keep_versions && !(dir.is_some() && daily) {
        log.line(
            "記憶: --memory-keep-versions は --memory-dir と --memory-daily がそろったときだけ働く。記憶なしで続ける"
                .into(),
        );
    }
    if dream.is_some() && !(dir.is_some() && daily) {
        log.line(
            "記憶: --memory-dream は --memory-dir と --memory-daily がそろったときだけ働く。記憶なしで続ける"
                .into(),
        );
    }
    if rollup && !(dir.is_some() && daily) {
        log.line(
            "記憶: --memory-rollup は --memory-dir と --memory-daily がそろったときだけ働く。記憶なしで続ける"
                .into(),
        );
    }
    if recall && !(dir.is_some() && daily) {
        log.line(
            "記憶: --memory-recall は --memory-dir と --memory-daily がそろったときだけ働く。記憶なしで続ける"
                .into(),
        );
    }
    if forget_voice && !(dir.is_some() && daily) {
        log.line(
            "記憶: --memory-forget-voice は --memory-dir と --memory-daily がそろったときだけ働く。記憶なしで続ける"
                .into(),
        );
    }
    if reflect && !(dir.is_some() && daily) {
        log.line(
            "記憶: --memory-reflect は --memory-dir と --memory-daily がそろったときだけ働く。記憶なしで続ける"
                .into(),
        );
    }
    match (dir, daily) {
        (None, false) => return None,
        (Some(_), false) | (None, true) => {
            log.line(
                "記憶: --memory-dir と --memory-daily は両方そろったときだけ働く。記憶なしで続ける"
                    .into(),
            );
            return None;
        }
        _ => {}
    }
    let summarizer = (!o.no_llm).then(|| {
        memory::http_summarizer(
            o.http.as_deref().unwrap_or(DEFAULT_HTTP_ADDR),
            o.model.as_deref().unwrap_or(DEFAULT_HTTP_MODEL),
        )
    });
    let mut notes = Vec::new();
    let off = desk_companion_app::notice::local_offset_s().unwrap_or(0);
    let guard_obj = if guard {
        let mut spans = if avoid.is_empty() {
            vec![memory::guard::default_avoid_span()]
        } else {
            avoid.to_vec()
        };
        if shiori_night {
            if let Some(w) = shiori_window.or(ext_quiet) {
                if !spans.contains(&w) {
                    spans.push(w);
                }
            }
        }
        let cfg = memory::guard::GuardCfg {
            avoid: spans,
            margin_min: Some(avoid_margin_min),
            busy_file: busy_file.map(PathBuf::from),
            busy_stale_min: Some(busy_stale_min),
            min_free_pct,
            min_free_mb,
        };
        Some(memory::guard::Guard::new(cfg, off))
    } else {
        None
    };
    let opened = if keep_versions {
        // 版の層（既定オフ）。保管庫の場所は、起動時の後始末で `vault:*` を戻すために渡す
        memory::Memory::open_with_versions(
            dir?,
            summarizer,
            off,
            today,
            rollup,
            guard_obj,
            dream.map(PathBuf::from),
            &mut notes,
        )
    } else {
        memory::Memory::open_with_guard(dir?, summarizer, off, today, rollup, guard_obj, &mut notes)
    };
    match opened {
        Ok(mut m) => {
            if let Some(n) = max_chars {
                m.set_max_chars(n, &mut notes);
                notes.push(format!("記憶: 上限を {n} 字にした（--memory-max-chars。KV の実測用。段階 1 の既定は {} 字）", memory::MEMORY_CHARS));
            }
            if recall {
                m.set_recall(true, &mut notes);
            }
            if forget_voice {
                m.set_voice_forget(true, &mut notes);
            }
            if reflect {
                m.set_reflect(true, &mut notes);
            }
            if let Some(h) = o.style.mood.clone() {
                m.set_temper(h, &mut notes);
            }
            if let Some(d) = notes_dir {
                m.set_notes(d, &mut notes);
            }
            if impression && dream.is_none() {
                notes.push("記憶: --memory-impression は --memory-dream があるときだけ働く。印象は書かない".into());
            }
            // r102: dreaming。保管庫を開けなければ、今までどおりの要約で続ける
            if let Some(v) = dream {
                match (memory::dream::Vault::open(v), o.no_llm) {
                    (Ok(vault), false) => {
                        if impression {
                            notes.push(format!(
                                "記憶（--memory-impression）: 読み直しの終わりに {} へ雰囲気（最近 {} 件の日記から）と話題の目次を書く。雰囲気と話題の名前を {} 字まで頭の中と並べて返事の system に入れ、話題の名前が聞こえたらその日の日記を {} 件まで入れる",
                                memory::impression::IMPRESSION_FILE,
                                memory::impression::MOOD_DIARIES,
                                memory::impression::HEAD_EXTRA_CHARS,
                                memory::impression::RECALL_DIARIES
                            ));
                        }
                        m.set_dream(
                            memory::dream::http_asker(
                                o.http.as_deref().unwrap_or(DEFAULT_HTTP_ADDR),
                                o.model.as_deref().unwrap_or(DEFAULT_HTTP_MODEL),
                            ),
                            vault.with_impression(impression),
                            &mut notes,
                        )
                    }
                    (Ok(_), true) => notes.push("記憶: --no-llm なので dreaming はしない".into()),
                    (Err(e), _) => notes.push(format!(
                        "記憶: 保管庫を使わない（{e}）。今までどおりの要約で続ける"
                    )),
                }
            }
            m.set_diary_voice(diary_voice, &mut notes);
            notes.into_iter().for_each(|n| log.line(n));
            Some(m)
        }
        Err(e) => {
            notes.into_iter().for_each(|n| log.line(n));
            log.line(format!("記憶: 使わない（{e}）。記憶なしで続ける"));
            None
        }
    }
}
