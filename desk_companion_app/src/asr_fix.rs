//! r161: 聞き取った文を、もう動いている手元の LLM で瞬間的に直す（`--asr-fix`、既定オフ）。
//!
//! - Haas の聞き取りが終わった 1 文だけを、短い決まった指示で LLM に渡し、聞き間違いらしい語だけ直させる。
//!   Haas そのものと、呼びかけだけの聞き直し（`KeywordRetry`）には手を入れない。
//! - 待つのは `--asr-fix-ms`（既定 [`DEFAULT_MS`]）まで。時間切れ・誤り・空・断り・直しすぎは、もとの文のまま進む。
//! - 頼みは別の糸で送り、本体の輪は止めない（[`AsrFix::poll`] で毎回のぞく）。
//! - 記録には文を書かない（`--log-text` でも）。applied・reason・ms・字数・距離だけ。

use std::sync::mpsc::{channel, Receiver};
use std::sync::Arc;
use std::time::Duration;

/// 既定の待ち時間（ms）。r161 の測りで、温まった頼みの中央が約 150 ms、p90 が 300 ms 前後だったので、
/// 「瞬間」と感じる上限の 350 ms にした（時間切れなら、もとの文で進む）
pub const DEFAULT_MS: u64 = 350;

/// これより長い文（揃えた字）は直さない。出す字が増えるほど遅く、直しすぎの害も大きい
pub const MAX_CHARS: usize = 40;

/// 知っている名前（指示に入れる。呼びかけの書き方は `wake::DEFAULT_PHRASES`）
pub const VOCAB: &[&str] = &["ルナ", "コハク"];

/// 直さないときの印（出す字を 1 つにして速くする）
pub const SAME: &str = "=";

/// 記録の札
pub const LABEL: &str = "聞き取りの直し（r161）";

/// 直しの書き方の矢印（「誤り→正しい語」。直した文を丸ごと出させるより出す字が少なく速い。言い換えも起きにくい）
pub const ARROW: char = '→';

/// 決まった指示。会話をさせない・足させない。直す所が無ければ「=」だけ、直すなら 1 か所を「誤り→正しい語」で
pub fn system_prompt() -> String {
    format!(
        "あなたは音声認識の校正器。会話はしない。質問にも答えない。\n\
         入力は、機械が聞き取った日本語の話し言葉 1 文。ほとんどは正しい。\
         日本語として明らかに崩れていて、音の近い語に替えれば自然になる所だけを直す。\
         意味が通る文・少し変わった言い方・知らない語・英字は直さない。迷ったら直さない。\
         語を足さない・削らない・言い換えない・説明しない。かな・漢字・数字の書き方や句読点は直さない。\n\
         直す所が無ければ「{SAME}」だけを出す。直すときは 1 か所だけ「入力の中の誤り{ARROW}正しい語」の形で出す。\n\
         知っている名前: {}。呼びかけの「{}」はどれも正しい。",
        VOCAB.join("、"),
        crate::wake::DEFAULT_PHRASES.replace('|', "・"),
    )
}

/// 例（試しの文 `eval/asr/items.py` とは別の文にしてある）。直さない例を多めに
pub fn examples() -> Vec<(&'static str, &'static str)> {
    vec![
        ("お風呂わいたかな", SAME),
        ("ルナ、音楽かけて", SAME),
        ("さっきの話わ忘れて", "話わ→話は"),
        ("駅まで何分かかる?", SAME),
        ("ちょっとググってみて", SAME),
        ("電車の時間を調べで", "調べで→調べて"),
        ("瑠奈、おはよう", SAME),
        ("プリンタのトナーが切れそう", SAME),
        ("コーヒー入れてくるね", SAME),
        ("ルナ、冷蔵庫に牛乳あったけ", "あったけ→あったっけ"),
        ("なんか眠いかも", SAME),
    ]
}

/// 「誤り→正しい語」を、もとの文の最初の 1 か所に当てる。誤りの語が文に無い・矢印が 2 つ以上なら None
pub fn apply_arrow(orig: &str, t: &str) -> Option<String> {
    let (from, to) = t.split_once(ARROW)?;
    let (from, to) = (from.trim(), to.trim());
    if from.is_empty() || to.contains(ARROW) || !orig.contains(from) {
        return None;
    }
    Some(orig.replacen(from, to, 1))
}

const INPUT_HEAD: &str = "聞き取り: ";

/// llama-server（OpenAI 互換）への頼みの本文。`slot` があれば `id_slot`（会話のスロットとは別）と `cache_prompt`
pub fn body(model: &str, text: &str, slot: Option<u32>) -> String {
    let mut msgs = vec![serde_json::json!({"role": "system", "content": system_prompt()})];
    for (a, b) in examples() {
        msgs.push(serde_json::json!({"role": "user", "content": format!("{INPUT_HEAD}{a}")}));
        msgs.push(serde_json::json!({"role": "assistant", "content": b}));
    }
    msgs.push(serde_json::json!({"role": "user", "content": format!("{INPUT_HEAD}{text}")}));
    let mut b = serde_json::json!({
        "model": model,
        "messages": msgs,
        // 直した 1 文が入る分だけ（日本語はおよそ 1 字 1 トークン）
        "max_tokens": text.chars().count() + 8,
        "temperature": 0.0,
        "stream": false,
    });
    if let Some(n) = slot {
        b["id_slot"] = serde_json::json!(n);
        b["cache_prompt"] = serde_json::json!(true);
    }
    b.to_string()
}

/// 直さずに通す理由（頼みを送らない）。None なら送る
pub fn skip_reason(text: &str, wake: Option<&crate::wake::WakeCfg>) -> Option<&'static str> {
    let n = crate::wake::normalize(text);
    if n.is_empty() {
        return Some("empty");
    }
    if n.chars().count() > MAX_CHARS {
        return Some("long");
    }
    // 呼びかけだけ（ルナ・その書き方）は KeywordRetry と呼びかけの照合に任せる
    let cfg = wake.cloned().unwrap_or_default();
    let wake_only = cfg.phrases.iter().any(|p| crate::wake::normalize(p) == n)
        || matches!(crate::wake::match_wake(&cfg, text), crate::wake::Match::Wake { ref rest, .. } if rest.is_empty());
    wake_only.then_some("wake")
}

/// 字の編集距離（Levenshtein。挿入・削除・置き換えが 1）
pub fn edit_distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut d: Vec<usize> = (0..=b.len()).collect();
    for (i, x) in a.chars().enumerate() {
        let mut prev = d[0];
        d[0] = i + 1;
        for (j, y) in b.iter().enumerate() {
            let cur = d[j + 1];
            d[j + 1] = (d[j + 1] + 1)
                .min(d[j] + 1)
                .min(prev + usize::from(x != *y));
            prev = cur;
        }
    }
    d[b.len()]
}

/// 許す距離（揃えた字で数える。カタカナとひらがな・句読点・空白の違いは数えない）。
/// 1 字の語の取り違え（「肩」→「傘」）と、助詞・語尾の 2 字ほどの直しまで。それより大きいのは言い換え・作り話とみなす。
/// 20 字までは 2、それより長ければ 3（長い文は直さない `MAX_CHARS` = 40 字）
pub fn max_distance(chars: usize) -> usize {
    if chars <= 20 {
        2
    } else {
        3
    }
}

/// 許す長さの違い（揃えた字）。足す・削るを嫌うので 1 字まで
pub fn max_len_change(_chars: usize) -> usize {
    1
}

/// 直しを受けるかの結果
#[derive(Debug, Clone, PartialEq)]
pub struct Verdict {
    /// 使う文（受けたら直した文、そうでなければもとの文）
    pub text: String,
    pub applied: bool,
    /// ok（直した）・same（直す所なし）・reject（直しすぎ・外国の字・呼びかけが変わる）・empty・error・timeout・skip
    pub reason: &'static str,
    /// 揃えた字の距離（返事があったときだけ）
    pub dist: Option<usize>,
    /// 揃えた字の数（もと, 直した）
    pub chars: (usize, usize),
}

impl Verdict {
    fn keep(orig: &str, reason: &'static str, dist: Option<usize>, fixed_chars: usize) -> Self {
        let n = crate::wake::normalize(orig).chars().count();
        Self {
            text: orig.to_string(),
            applied: false,
            reason,
            dist,
            chars: (n, fixed_chars),
        }
    }
}

/// 呼びかけの見え方（頭に呼びかけがあるか・呼びかけだけか・終わりに呼びかけがあるか）。直しで変わったら受けない
fn wake_shape(cfg: &crate::wake::WakeCfg, t: &str) -> (bool, bool, bool) {
    let (head, only) = match crate::wake::match_wake(cfg, t) {
        crate::wake::Match::Wake { rest, .. } => (true, rest.is_empty()),
        crate::wake::Match::No => (false, false),
    };
    let tail = crate::wake::match_tail(cfg, t).is_some();
    (head, only, tail)
}

/// LLM の出力を受けるか決める。`raw` は LLM の返した文（`Err` は誤り・時間切れ）
pub fn judge(orig: &str, raw: Result<&str, &str>, wake: Option<&crate::wake::WakeCfg>) -> Verdict {
    let raw = match raw {
        Ok(r) => r,
        Err(why) => {
            return Verdict::keep(
                orig,
                if why == "timeout" { "timeout" } else { "error" },
                None,
                0,
            )
        }
    };
    // 頭の札・かぎかっこ・前後の空白を外す。1 行目だけ見る（2 行目以降があれば説明とみなして受けない）
    let t = raw.trim();
    let t = t.strip_prefix(INPUT_HEAD.trim_end()).unwrap_or(t).trim();
    let t = t
        .strip_prefix('「')
        .and_then(|x| x.strip_suffix('」'))
        .unwrap_or(t)
        .trim();
    if t.is_empty() {
        return Verdict::keep(orig, "empty", None, 0);
    }
    let n = crate::wake::normalize(orig).chars().count();
    if t == SAME || t == orig {
        return Verdict::keep(orig, "same", Some(0), n);
    }
    // 「誤り→正しい語」なら当てる（当てられなければ作り話とみなす）。矢印が無ければ直した文として見る
    let fixed = if t.contains(ARROW) {
        match apply_arrow(orig, t) {
            Some(f) => f,
            None => return Verdict::keep(orig, "reject", None, 0),
        }
    } else {
        t.to_string()
    };
    let t = fixed.as_str();
    let (a, b) = (crate::wake::normalize(orig), crate::wake::normalize(t));
    let (na, nb) = (a.chars().count(), b.chars().count());
    let dist = edit_distance(&a, &b);
    // 揃えて同じ（句読点・カタカナとひらがなだけの違い）なら、もとの文のまま
    if dist == 0 {
        return Verdict::keep(orig, "same", Some(0), n);
    }
    let multi_line = t.contains('\n');
    let foreign = t.chars().any(crate::llm::is_foreign_char) || crate::llm::has_zh_word(t);
    let cfg = wake.cloned().unwrap_or_default();
    let too_far = dist > max_distance(na) || na.abs_diff(nb) > max_len_change(na);
    if b.is_empty()
        || multi_line
        || foreign
        || too_far
        || wake_shape(&cfg, orig) != wake_shape(&cfg, t)
    {
        return Verdict::keep(orig, "reject", Some(dist), nb);
    }
    Verdict {
        text: t.to_string(),
        applied: true,
        reason: "ok",
        dist: Some(dist),
        chars: (na, nb),
    }
}

/// 記録の 1 行（文は入れない）
pub fn log_line(v: &Verdict, ms: u64) -> String {
    format!(
        "{LABEL}: applied={} reason={} ms={ms} dist={} chars={}→{}",
        u8::from(v.applied),
        v.reason,
        v.dist.map_or("-".to_string(), |d| d.to_string()),
        v.chars.0,
        v.chars.1
    )
}

/// LLM への頼み（本文, 待つ時間）→ 出力の文。テストでは偽物を入れる
pub type Ask = Arc<dyn Fn(&str, Duration) -> Result<String, String> + Send + Sync>;

/// llama-server へ送る本物の頼み（`llm::http_post`。`timeout` で切る）
pub fn http_ask(addr: String) -> Ask {
    Arc::new(move |body: &str, timeout: Duration| {
        let (code, b) = crate::llm::http_post(&addr, "/v1/chat/completions", body, timeout)
            .map_err(|e| {
                if e.contains("時間切れ") {
                    "timeout".to_string()
                } else {
                    e
                }
            })?;
        if code != 200 {
            return Err(format!("HTTP {code}"));
        }
        let v: serde_json::Value = serde_json::from_str(&b).map_err(|e| e.to_string())?;
        v["choices"][0]["message"]["content"]
            .as_str()
            .map(str::to_string)
            .ok_or_else(|| "返事の文が無い".to_string())
    })
}

/// 設定（`--asr-fix`・`--asr-fix-ms`・`--asr-fix-slot`）
#[derive(Debug, Clone, PartialEq)]
pub struct AsrFixCfg {
    pub ms: u64,
    /// 頼むスロット（会話の `--llm-slot` とは別。無ければ llama-server が選ぶ）
    pub slot: Option<u32>,
    pub model: String,
}

struct Pending {
    orig: String,
    rx: Receiver<Result<String, String>>,
    since: u64,
    tag: u128,
}

/// 本体の輪から使う直し役（頼みは 1 つずつ）
pub struct AsrFix {
    pub cfg: AsrFixCfg,
    ask: Ask,
    pending: Option<Pending>,
}

impl AsrFix {
    pub fn new(cfg: AsrFixCfg, ask: Ask) -> Self {
        Self {
            cfg,
            ask,
            pending: None,
        }
    }

    pub fn busy(&self) -> bool {
        self.pending.is_some()
    }

    /// 頼み始める。送らないとき（呼びかけだけ・長い・空）は理由を返す。`tag` は呼び手が後で受け取る印（聞き取りの ms など）
    pub fn start(
        &mut self,
        text: &str,
        wake: Option<&crate::wake::WakeCfg>,
        tag: u128,
        now: u64,
    ) -> Result<(), &'static str> {
        if let Some(r) = skip_reason(text, wake) {
            return Err(r);
        }
        let (tx, rx) = channel();
        let ask = self.ask.clone();
        let b = body(&self.cfg.model, text, self.cfg.slot);
        let budget = Duration::from_millis(self.cfg.ms);
        std::thread::spawn(move || {
            let _ = tx.send(ask(&b, budget));
        });
        self.pending = Some(Pending {
            orig: text.to_string(),
            rx,
            since: now,
            tag,
        });
        Ok(())
    }

    /// 届いたか・時間切れかを見る。決まったら (結果, 印, 記録の行)。待ちの上限を超えたら、もとの文で返す（届いた返事は捨てる）
    pub fn poll(
        &mut self,
        now: u64,
        wake: Option<&crate::wake::WakeCfg>,
    ) -> Option<(Verdict, u128, String)> {
        let p = self.pending.as_ref()?;
        let ms = now.saturating_sub(p.since);
        let got = match p.rx.try_recv() {
            Ok(r) => Some(r),
            Err(std::sync::mpsc::TryRecvError::Disconnected) => Some(Err("error".into())),
            Err(std::sync::mpsc::TryRecvError::Empty) if ms >= self.cfg.ms => {
                Some(Err("timeout".into()))
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => None,
        }?;
        let p = self.pending.take()?;
        let v = match &got {
            // 上限を過ぎて届いた返事も使わない（待たせた分は戻らないので、「瞬間」の決まりを守る）
            Ok(_) if ms > self.cfg.ms => judge(&p.orig, Err("timeout"), wake),
            Ok(r) => judge(&p.orig, Ok(r), wake),
            Err(e) => judge(&p.orig, Err(e), wake),
        };
        let line = log_line(&v, ms);
        Some((v, p.tag, line))
    }

    /// 待ちの上限まで止まって待つ（測り・確かめ用。本体の輪は使わない）
    pub fn fix_blocking(
        &mut self,
        text: &str,
        wake: Option<&crate::wake::WakeCfg>,
    ) -> (Verdict, u64) {
        let t0 = std::time::Instant::now();
        let now = || t0.elapsed().as_millis() as u64;
        if let Err(r) = self.start(text, wake, 0, 0) {
            return (Verdict::keep(text, r, None, 0), 0);
        }
        loop {
            if let Some((v, _, _)) = self.poll(now(), wake) {
                return (v, now());
            }
            std::thread::sleep(Duration::from_millis(1));
        }
    }
}

/// 本体の輪の聞き取りの受け口（`run/mod.rs` の `Phase::Recognizing`）。`fx` が None（`--asr-fix` なし・`--no-llm`）なら
/// `next()` の結果をそのまま返す（r160 までとバイト単位で同じ）。直すときは頼んで None を返し、次からの回で
/// 届いた・時間切れの結果を、直した（またはもとの）文の `Heard` として返す。`eligible` は呼び手の決まり
/// （常駐の回か・呼びかけで答える文か・読み上げ中でないか）。戻り値の 2 つ目は記録の行（文は入れない）
pub fn step(
    fx: Option<&mut AsrFix>,
    next: impl FnOnce() -> Option<crate::rec::RecEvent>,
    eligible: impl FnOnce(&str) -> bool,
    wake: Option<&crate::wake::WakeCfg>,
    now: u64,
) -> (Option<crate::rec::RecEvent>, Option<String>) {
    use crate::rec::RecEvent;
    let Some(fx) = fx else {
        return (next(), None);
    };
    if fx.busy() {
        return match fx.poll(now, wake) {
            Some((v, ms, line)) => (Some(RecEvent::Heard(Ok(v.text), ms)), Some(line)),
            None => (None, None),
        };
    }
    match next() {
        Some(RecEvent::Heard(Ok(t), ms)) if eligible(&t) => match fx.start(&t, wake, ms, now) {
            Ok(()) => (None, None),
            Err(r) => {
                let line = log_line(&Verdict::keep(&t, r, None, 0), 0);
                (Some(RecEvent::Heard(Ok(t), ms)), Some(line))
            }
        },
        ev => (ev, None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixer(
        ms: u64,
        f: impl Fn(&str, Duration) -> Result<String, String> + Send + Sync + 'static,
    ) -> AsrFix {
        AsrFix::new(
            AsrFixCfg {
                ms,
                slot: Some(1),
                model: "m".into(),
            },
            Arc::new(f),
        )
    }

    fn reply(s: &'static str) -> impl Fn(&str, Duration) -> Result<String, String> + Send + Sync {
        move |_: &str, _: Duration| Ok(s.to_string())
    }

    #[test]
    fn levenshtein() {
        assert_eq!(edit_distance("", ""), 0);
        assert_eq!(edit_distance("abc", ""), 3);
        assert_eq!(edit_distance("", "ab"), 2);
        assert_eq!(edit_distance("kitten", "sitting"), 3);
        assert_eq!(edit_distance("肩いるかな", "傘いるかな"), 1);
        assert_eq!(edit_distance("あいう", "あいう"), 0);
    }

    #[test]
    fn thresholds_are_conservative() {
        assert_eq!(max_distance(4), 2);
        assert_eq!(max_distance(20), 2);
        assert_eq!(max_distance(21), 3);
        assert_eq!(max_len_change(4), 1);
        assert_eq!(max_len_change(40), 1);
        // 言い換え（3 字）は 17 字の文でも受けない
        let v = judge(
            "マックのbluetoothで拾えないの?",
            Ok("拾えない→繋がらない"),
            None,
        );
        assert_eq!((v.applied, v.reason, v.dist), (false, "reject", Some(3)));
        // 2 字の直しは受ける
        let v = judge("15分のタイマーかけては", Ok("かけては→かけて"), None);
        assert_eq!((v.text.as_str(), v.applied), ("15分のタイマーかけて", true));
    }

    #[test]
    fn small_repairs_pass() {
        // 1 字の語の取り違え
        let v = judge("肩いるかな?", Ok("傘いるかな?"), None);
        assert!(v.applied, "{v:?}");
        assert_eq!(
            (v.text.as_str(), v.reason, v.dist),
            ("傘いるかな?", "ok", Some(1))
        );
        // 句読点・カタカナとひらがなだけの違いは距離 0（直しとしては数えない）
        let v = judge(
            "今日は仕事が大変だった",
            Ok("今日は、仕事が大変だった。"),
            None,
        );
        assert_eq!((v.applied, v.reason, v.dist), (false, "same", Some(0)));
        // 「=」・同じ文はそのまま
        for r in [SAME, "今日は寒い", " 「今日は寒い」 \n"] {
            let v = judge("今日は寒い", Ok(r), None);
            assert_eq!(
                (v.text.as_str(), v.applied, v.reason),
                ("今日は寒い", false, "same")
            );
        }
        // 頭の札が付いて返ってきても外す
        let v = judge("光るなら教えて", Ok("聞き取り: 来るなら教えて"), None);
        assert_eq!((v.text.as_str(), v.applied), ("来るなら教えて", true));
    }

    #[test]
    fn luna_vocab_repair_inside_a_sentence_passes() {
        // 「ルナ」の書き方の直し（呼びかけの形が変わらない）
        let v = judge("ねえルナちょっと聞へ", Ok("聞へ→聞いて"), None);
        assert_eq!(
            (v.text.as_str(), v.applied),
            ("ねえルナちょっと聞いて", true)
        );
        // 知っている名前（コハク）の 1 字の直し
        let v = judge("コハグと遊んだよ", Ok("コハグ→コハク"), None);
        assert_eq!(
            (v.text.as_str(), v.applied, v.dist),
            ("コハクと遊んだよ", true, Some(1))
        );
        // 誤りの語が文に無い矢印は作り話
        let v = judge("傘いるかな", Ok("肩→傘"), None);
        assert_eq!(
            (v.text.as_str(), v.applied, v.reason),
            ("傘いるかな", false, "reject")
        );
        let v = judge("瑠奈ちゃん今何時", Ok("ルナちゃん今何時"), None);
        assert!(v.applied && v.reason == "ok", "{v:?}");
    }

    #[test]
    fn invented_or_large_edits_are_rejected() {
        let o = "テイルスケールを入れた方がいいかな";
        // 語の言い換え（4 字）
        let v = judge(o, Ok("テールカラーを入れた方がいいかな"), None);
        assert_eq!((v.text.as_str(), v.applied, v.reason), (o, false, "reject"));
        // 足した説明
        let v = judge("今日は寒い", Ok("今日は寒いですね。暖かくしてね"), None);
        assert_eq!((v.applied, v.reason), (false, "reject"));
        // 会話の返事・断り
        let v = judge(
            "明日の天気教えて",
            Ok("申し訳ありませんが、天気は分かりません"),
            None,
        );
        assert_eq!((v.applied, v.reason), (false, "reject"));
        // 2 行
        let v = judge("傘いるかな", Ok("傘いるかな\n（直していません）"), None);
        assert_eq!(v.reason, "reject");
        // 中国の字
        let v = judge("傘いるかな", Ok("伞いるかな"), None);
        assert_eq!((v.applied, v.reason), (false, "reject"));
        // 呼びかけが消える・現れる
        let v = judge("流奈今何時", Ok("コハク今何時"), None);
        assert_eq!((v.applied, v.reason), (false, "reject"));
        let v = judge("春ならいいね", Ok("ルナならいいね"), None);
        assert_eq!((v.applied, v.reason), (false, "reject"));
        // 長さの違いが大きい
        let v = judge("あしたの予定", Ok("あしたの予定は"), None);
        assert!(v.applied, "1 字は許す {v:?}");
        let v = judge("あしたの予定", Ok("あしたの予定はある"), None);
        assert_eq!(v.reason, "reject");
    }

    #[test]
    fn wake_only_and_long_and_empty_are_skipped() {
        for t in ["ルナ", "るな。", "瑠那", "流奈!", "ねえルナ", "ルナちゃん"] {
            assert_eq!(skip_reason(t, None), Some("wake"), "{t}");
        }
        assert_eq!(skip_reason("、。", None), Some("empty"));
        assert_eq!(skip_reason(&"あ".repeat(MAX_CHARS + 1), None), Some("long"));
        assert_eq!(skip_reason("ルナ、今何時", None), None);
        assert_eq!(skip_reason("傘いるかな", None), None);
        // 送らないので、頼みは呼ばれない
        let called = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let c2 = called.clone();
        let mut f = fixer(300, move |_, _| {
            c2.store(true, std::sync::atomic::Ordering::SeqCst);
            Ok("ルナ".into())
        });
        let (v, _) = f.fix_blocking("るな", None);
        assert_eq!(
            (v.text.as_str(), v.applied, v.reason),
            ("るな", false, "wake")
        );
        std::thread::sleep(Duration::from_millis(20));
        assert!(!called.load(std::sync::atomic::Ordering::SeqCst));
    }

    #[test]
    fn timeout_error_and_empty_keep_the_original() {
        // 返事が上限より遅い（偽物は 1 秒寝る）→ 上限で、もとの文
        let mut f = fixer(40, |_, _| {
            std::thread::sleep(Duration::from_millis(1000));
            Ok("傘いるかな".into())
        });
        let t0 = std::time::Instant::now();
        let (v, ms) = f.fix_blocking("肩いるかな", None);
        assert_eq!(
            (v.text.as_str(), v.applied, v.reason),
            ("肩いるかな", false, "timeout")
        );
        assert!(
            ms >= 40 && t0.elapsed() < Duration::from_millis(500),
            "{ms}"
        );
        // 誤り
        let mut f = fixer(300, |_, _| Err("つなげない".into()));
        let (v, _) = f.fix_blocking("肩いるかな", None);
        assert_eq!((v.text.as_str(), v.reason), ("肩いるかな", "error"));
        // 頼みの側の時間切れ
        let mut f = fixer(300, |_, _| Err("timeout".into()));
        assert_eq!(f.fix_blocking("肩いるかな", None).0.reason, "timeout");
        // 空
        let mut f = fixer(300, reply("  "));
        let (v, _) = f.fix_blocking("肩いるかな", None);
        assert_eq!((v.text.as_str(), v.reason), ("肩いるかな", "empty"));
        // 糸が落ちた
        let mut f = fixer(300, |_, _| panic!("落ちた"));
        let (v, _) = f.fix_blocking("肩いるかな", None);
        assert_eq!((v.text.as_str(), v.reason), ("肩いるかな", "error"));
    }

    #[test]
    fn poll_waits_without_blocking_and_returns_the_tag() {
        let mut f = fixer(300, |_, _| {
            std::thread::sleep(Duration::from_millis(30));
            Ok("傘いるかな".into())
        });
        f.start("肩いるかな", None, 77, 1_000).unwrap();
        assert!(f.busy());
        assert!(f.poll(1_000, None).is_none(), "まだ届いていない");
        // 並列テスト実行下のスレッド遅延に耐えるよう、届くまで少し待つ（仮想時刻は 1_100 のまま）
        let (v, tag, line) = {
            let mut got = None;
            for _ in 0..200 {
                std::thread::sleep(Duration::from_millis(10));
                if let Some(res) = f.poll(1_100, None) {
                    got = Some(res);
                    break;
                }
            }
            got.unwrap()
        };
        assert_eq!((v.text.as_str(), v.applied, tag), ("傘いるかな", true, 77));
        assert!(!f.busy());
        assert!(line.starts_with(LABEL) && line.contains("applied=1 reason=ok ms=100 dist=1"));
        // 上限を過ぎてから届いた返事は使わない
        let mut f = fixer(50, reply("傘いるかな"));
        f.start("肩いるかな", None, 0, 0).unwrap();
        std::thread::sleep(Duration::from_millis(30));
        let (v, _, _) = f.poll(60, None).unwrap();
        assert_eq!((v.text.as_str(), v.reason), ("肩いるかな", "timeout"));
    }

    #[test]
    fn log_lines_never_contain_the_sentence() {
        let cases: [(&str, Result<&str, &str>); 5] = [
            ("肩いるかな", Ok("傘いるかな")),
            ("肩いるかな", Ok(SAME)),
            ("明日の天気教えて", Ok("申し訳ありませんが")),
            ("肩いるかな", Err("timeout")),
            ("肩いるかな", Err("つなげない")),
        ];
        for (o, r) in cases {
            let v = judge(o, r, None);
            let line = log_line(&v, 123);
            for s in [o, "傘いるかな", "申し訳", "いるかな", "天気"] {
                assert!(!line.contains(s), "{line}");
            }
        }
    }

    #[test]
    fn body_uses_its_own_slot_and_a_short_budget_of_tokens() {
        let v: serde_json::Value = serde_json::from_str(&body("m", "肩いるかな", Some(1))).unwrap();
        assert_eq!(v["id_slot"], 1);
        assert_eq!(v["cache_prompt"], true);
        assert_eq!(v["max_tokens"], 5 + 8);
        assert_eq!(v["temperature"], 0.0);
        let m = v["messages"].as_array().unwrap();
        assert_eq!(m.last().unwrap()["content"], "聞き取り: 肩いるかな");
        assert!(m[0]["content"].as_str().unwrap().contains("コハク"));
        assert!(m[0]["content"].as_str().unwrap().contains("ルナ"));
        let v: serde_json::Value = serde_json::from_str(&body("m", "x", None)).unwrap();
        assert!(v.get("id_slot").is_none());
    }

    fn heard(e: &Option<crate::rec::RecEvent>) -> Option<(String, u128)> {
        match e {
            Some(crate::rec::RecEvent::Heard(Ok(t), ms)) => Some((t.clone(), *ms)),
            _ => None,
        }
    }

    #[test]
    fn step_off_passes_the_event_through_byte_identical() {
        // 直し役が無い（既定・--no-llm）: 決まりも呼ばず、同じ文・同じ ms をそのまま返す。記録の行も無い
        for t in ["肩いるかな?", "ルナ", "", " 「x」\n", "明日の天気教えて。"] {
            let (ev, line) = step(
                None,
                || Some(crate::rec::RecEvent::Heard(Ok(t.to_string()), 42)),
                |_| panic!("オフなら決まりを見ない"),
                None,
                0,
            );
            assert_eq!(heard(&ev), Some((t.to_string(), 42)));
            assert_eq!(heard(&ev).unwrap().0.as_bytes(), t.as_bytes());
            assert!(line.is_none());
        }
        let (ev, _) = step(None, || None, |_| true, None, 0);
        assert!(ev.is_none());
    }

    #[test]
    fn step_on_asks_then_hands_over_the_fixed_text() {
        let mut f = fixer(300, reply("肩→傘"));
        // 決まりに合わない文（呼びかけの外など）は送らず、そのまま
        let (ev, line) = step(
            Some(&mut f),
            || Some(crate::rec::RecEvent::Heard(Ok("肩いるかな".into()), 9)),
            |_| false,
            None,
            0,
        );
        assert_eq!(heard(&ev), Some(("肩いるかな".into(), 9)));
        assert!(line.is_none() && !f.busy());
        // 頼んだら、その回は何も返さない
        let (ev, _) = step(
            Some(&mut f),
            || Some(crate::rec::RecEvent::Heard(Ok("肩いるかな".into()), 9)),
            |_| true,
            None,
            1_000,
        );
        assert!(ev.is_none() && f.busy());
        // 待っている間は、聞き取りの次の結果を取りに行かない
        std::thread::sleep(Duration::from_millis(30));
        let (ev, line) = step(
            Some(&mut f),
            || panic!("待っている間は取らない"),
            |_| true,
            None,
            1_030,
        );
        assert_eq!(heard(&ev), Some(("傘いるかな".into(), 9)));
        let line = line.unwrap();
        assert!(
            line.contains("applied=1 reason=ok ms=30") && !line.contains("いるかな"),
            "{line}"
        );
        // 呼びかけだけは送らない（記録の行だけ）
        let (ev, line) = step(
            Some(&mut f),
            || Some(crate::rec::RecEvent::Heard(Ok("ルナ".into()), 5)),
            |_| true,
            None,
            2_000,
        );
        assert_eq!(heard(&ev), Some(("ルナ".into(), 5)));
        assert!(line.unwrap().contains("applied=0 reason=wake"));
        // 誤りの聞き取りはそのまま
        let (ev, _) = step(
            Some(&mut f),
            || {
                Some(crate::rec::RecEvent::Heard(
                    Err(desk_companion_proto::audio::AudioError::NotRecognized),
                    5,
                ))
            },
            |_| true,
            None,
            3_000,
        );
        assert!(matches!(ev, Some(crate::rec::RecEvent::Heard(Err(_), 5))));
    }

    /// 測り（r161）: 動いている llama-server に、ファイルの文を 1 つずつ送る。ネットにはつながない（127.0.0.1 だけ）。
    /// `DC_ASR_FIX_IN`（1 行 1 文）・`DC_ASR_FIX_OUT`（JSONL）・`DC_ASR_FIX_ADDR`（既定 127.0.0.1:8081）・
    /// `DC_ASR_FIX_SLOT`（既定 1）・`DC_ASR_FIX_MS`（既定 DEFAULT_MS）・`DC_ASR_FIX_COLD`（あれば毎回スロットを別の頭で上書きしてから送る）
    #[test]
    #[ignore]
    fn live_measure() {
        use std::io::Write;
        let inp = std::env::var("DC_ASR_FIX_IN").expect("DC_ASR_FIX_IN");
        let out = std::env::var("DC_ASR_FIX_OUT").expect("DC_ASR_FIX_OUT");
        let addr = std::env::var("DC_ASR_FIX_ADDR").unwrap_or("127.0.0.1:8081".into());
        let slot: u32 = std::env::var("DC_ASR_FIX_SLOT").map_or(1, |s| s.parse().unwrap());
        let ms: u64 = std::env::var("DC_ASR_FIX_MS").map_or(DEFAULT_MS, |s| s.parse().unwrap());
        let cold = std::env::var("DC_ASR_FIX_COLD").is_ok();
        let raw_ask = http_ask(addr);
        let mut w = std::fs::File::create(out).unwrap();
        for line in std::fs::read_to_string(inp).unwrap().lines() {
            // 上限なしの生の出力と時間（判定の調べ用。10 秒まで）
            let skip = skip_reason(line, None);
            if cold && skip.is_none() {
                // 冷えた頭の測り: 同じスロットを別の頭（温めの頼みに似せた短い文）で上書きしてから送る
                let d = serde_json::json!({"messages": [{"role": "system", "content": "短く答える。"},
                    {"role": "user", "content": "こんにちは。"}], "max_tokens": 1, "id_slot": slot, "cache_prompt": true});
                let _ = raw_ask(&d.to_string(), Duration::from_secs(10));
            }
            let t0 = std::time::Instant::now();
            let raw = match skip {
                Some(_) => Err("skip".to_string()),
                None => raw_ask(&body("m", line, Some(slot)), Duration::from_secs(10)),
            };
            let raw_ms = t0.elapsed().as_millis() as u64;
            let v = match (&raw, skip) {
                (_, Some(r)) => Verdict::keep(line, r, None, 0),
                _ if raw_ms > ms => judge(line, Err("timeout"), None),
                (Ok(r), None) => judge(line, Ok(r), None),
                (Err(e), None) => judge(line, Err(e), None),
            };
            let free = match (&raw, skip) {
                (Ok(r), None) => judge(line, Ok(r), None),
                _ => v.clone(),
            };
            let j = serde_json::json!({
                "free_text": free.text, "free_applied": free.applied,
                "orig": line, "raw": raw.as_ref().ok(), "raw_ms": raw_ms, "skip": skip,
                "text": v.text, "applied": v.applied, "reason": v.reason, "dist": v.dist,
            });
            writeln!(w, "{j}").unwrap();
        }
    }
}
