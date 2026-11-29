//! 聞き取りの継ぎ目。proto の `SpeechRecognizer` を別のスレッドで動かし、窓の更新を止めない。
//! 作り方（factory）をスレッドの中で呼ぶので、読み込みの重いもの（Haas のモデル）もそのまま使える。

use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::Instant;

use desk_companion_proto::audio::{AudioBuffer, AudioError, SpeechRecognizer};

#[derive(Debug)]
pub enum RecEvent {
    /// 読み込みが終わった（かかった ms、または誤り）。
    Ready(Result<u128, String>),
    /// 聞き取りの結果と、かかった ms。
    Heard(Result<String, AudioError>, u128),
    /// r77: 下見（`submit_probe`）の結果。番号・聞き取り・かかった ms。本番の `Heard` とは混ざらない
    Probe(u64, Result<String, AudioError>, u128),
}

/// r118: 聞き取りへの頼み方
#[derive(Debug, Clone, Copy, PartialEq)]
enum Job {
    /// 本番（`Heard`）。`Some(turn)` なら、同じターンの区切りの文を頭につなぐ。`None` なら持っていた区切りの文を捨てる
    Final(Option<u64>),
    /// 下見（`Probe`）。番号と、つなぐターン（持っていた区切りの文は残す）
    Probe(u64, Option<u64>),
    /// 長い話しかけの区切り（ターンの番号）。知らせは出さず、文を持っておいて次の本番・下見の頭につなぐ
    Part(u64),
}

/// r118: 区切りの文をつなぐ（日本語なので間に何も入れない）。続きが聞き取れなかったときは前の文だけ
fn join_carry(carry: Option<&str>, res: Result<String, AudioError>) -> Result<String, AudioError> {
    match (carry.filter(|c| !c.trim().is_empty()), res) {
        (None, r) => r,
        (Some(c), Ok(t)) => Ok(format!("{c}{t}")),
        (Some(c), Err(_)) => Ok(c.to_string()),
    }
}

pub struct RecWorker {
    tx: Option<Sender<(AudioBuffer, Job)>>,
    join: Option<std::thread::JoinHandle<()>>,
    rx: Receiver<RecEvent>,
    pub name: String,
    /// r91: 名前に寄せた聞き直し（`--haas-keywords`）を使ったときの最初の文（記録用。取り出すと空になる）
    pub retry_note:
        Option<std::sync::Arc<std::sync::Mutex<Option<desk_companion_haas::RetryNote>>>>,
}

impl RecWorker {
    pub fn spawn<F>(name: &str, factory: F) -> Self
    where
        F: FnOnce() -> Result<Box<dyn SpeechRecognizer>, String> + Send + 'static,
    {
        let (tx, in_rx) = channel::<(AudioBuffer, Job)>();
        let (out_tx, rx) = channel::<RecEvent>();
        let join = std::thread::spawn(move || {
            let t0 = Instant::now();
            let mut r = match factory() {
                Ok(r) => {
                    let _ = out_tx.send(RecEvent::Ready(Ok(t0.elapsed().as_millis())));
                    r
                }
                Err(e) => {
                    let _ = out_tx.send(RecEvent::Ready(Err(e)));
                    return;
                }
            };
            // r118: 長い話しかけの区切りの文（ターンの番号, 文）。1 つのスレッドで順に聞くので、区切りは必ず本番より先に済む
            let mut carry: Option<(u64, String)> = None;
            while let Ok((mut buf, job)) = in_rx.recv() {
                let t = Instant::now();
                let res = r.recognize(&buf);
                buf.wipe();
                let ms = t.elapsed().as_millis();
                let same = |turn: Option<u64>, c: &Option<(u64, String)>| match (turn, c) {
                    (Some(t), Some((ct, s))) if *ct == t => Some(s.clone()),
                    _ => None,
                };
                let ev = match job {
                    Job::Part(turn) => {
                        let prev = same(Some(turn), &carry).unwrap_or_default();
                        let text = join_carry(Some(&prev), res).unwrap_or_default();
                        carry = Some((turn, text));
                        continue;
                    }
                    Job::Probe(seq, turn) => {
                        let c = same(turn, &carry);
                        RecEvent::Probe(seq, join_carry(c.as_deref(), res), ms)
                    }
                    Job::Final(turn) => {
                        let c = same(turn, &carry);
                        carry = None;
                        RecEvent::Heard(join_carry(c.as_deref(), res), ms)
                    }
                };
                if out_tx.send(ev).is_err() {
                    break;
                }
            }
        });
        Self {
            tx: Some(tx),
            join: Some(join),
            rx,
            name: name.to_string(),
            retry_note: None,
        }
    }

    pub fn submit(&self, buf: AudioBuffer) -> bool {
        self.send(buf, Job::Final(None))
    }

    /// r118: 本番の聞き取り。`joined` が `Some(turn)` なら、そのターンで前に渡した区切り（`submit_part`）の文を頭につなぐ
    pub fn submit_joined(&self, buf: AudioBuffer, joined: Option<u64>) -> bool {
        self.send(buf, Job::Final(joined))
    }

    /// r77: 下見の聞き取り（話している途中の間で、そこまでの発話を聞く）。結果は `RecEvent::Probe(seq, …)`
    pub fn submit_probe(&self, buf: AudioBuffer, seq: u64) -> bool {
        self.send(buf, Job::Probe(seq, None))
    }

    /// r118: 下見の聞き取り。`joined` が `Some(turn)` なら、そのターンの区切りの文を頭につなぐ
    pub fn submit_probe_joined(&self, buf: AudioBuffer, seq: u64, joined: Option<u64>) -> bool {
        self.send(buf, Job::Probe(seq, joined))
    }

    /// r118: 長い話しかけの区切り。聞き取った文は知らせずに持っておき、同じターンの本番・下見の頭につなぐ
    pub fn submit_part(&self, buf: AudioBuffer, turn: u64) -> bool {
        self.send(buf, Job::Part(turn))
    }

    fn send(&self, buf: AudioBuffer, job: Job) -> bool {
        self.tx
            .as_ref()
            .map(|t| t.send((buf, job)).is_ok())
            .unwrap_or(false)
    }

    /// r91: 聞き直しを使ったときの最初の文を取り出す
    pub fn take_retry_note(&self) -> Option<desk_companion_haas::RetryNote> {
        self.retry_note
            .as_ref()
            .and_then(|n| n.lock().ok().and_then(|mut g| g.take()))
    }

    pub fn try_event(&self) -> Option<RecEvent> {
        self.rx.try_recv().ok()
    }

    /// 読み込みの終わりを待つ。
    pub fn wait_ready(&self) -> Result<u128, String> {
        match self.rx.recv() {
            Ok(RecEvent::Ready(r)) => r,
            Ok(other) => Err(format!("思わぬ知らせ: {other:?}")),
            Err(_) => Err("聞き取りのスレッドが止まった".into()),
        }
    }
}

/// r6: 終わるときに聞き取りの部品をそのスレッドの中で捨ててから戻る（speech.cpp の Metal は、
/// モデルを残したまま終わると止まる、と speech.h にある）。
impl Drop for RecWorker {
    fn drop(&mut self) {
        self.tx.take();
        while self.rx.try_recv().is_ok() {}
        if let Some(j) = self.join.take() {
            let _ = j.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use desk_companion_proto::audio::ScriptedRecognizer;

    #[test]
    fn worker_answers_in_background() {
        let w = RecWorker::spawn("偽物", || {
            Ok(Box::new(ScriptedRecognizer {
                reply: "こんにちは".into(),
            }) as Box<dyn SpeechRecognizer>)
        });
        assert!(w.wait_ready().is_ok());
        assert!(w.submit(AudioBuffer::new(16_000, vec![1, 2, 3])));
        let ev = loop {
            if let Some(e) = w.try_event() {
                break e;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        };
        match ev {
            RecEvent::Heard(Ok(t), _) => assert_eq!(t, "こんにちは"),
            other => panic!("{other:?}"),
        }
        w.submit(AudioBuffer::new(16_000, vec![0; 10]));
        let ev = loop {
            if let Some(e) = w.try_event() {
                break e;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        };
        assert!(matches!(
            ev,
            RecEvent::Heard(Err(AudioError::NotRecognized), _)
        ));
    }

    /// r118: 偽の聞き取り。決めた文を順に返し（空なら聞き取れなかった）、1 回ごとに `delay` 待つ
    struct Seq {
        texts: std::collections::VecDeque<&'static str>,
        delay: std::time::Duration,
    }
    impl SpeechRecognizer for Seq {
        fn recognize(&mut self, _: &AudioBuffer) -> Result<String, AudioError> {
            std::thread::sleep(self.delay);
            match self.texts.pop_front() {
                Some("") | None => Err(AudioError::NotRecognized),
                Some(t) => Ok(t.to_string()),
            }
        }
    }

    fn seq_worker(texts: &[&'static str], delay_ms: u64) -> RecWorker {
        let texts = texts.iter().copied().collect();
        let w = RecWorker::spawn("偽物", move || {
            Ok(Box::new(Seq {
                texts,
                delay: std::time::Duration::from_millis(delay_ms),
            }) as Box<dyn SpeechRecognizer>)
        });
        assert!(w.wait_ready().is_ok());
        w
    }

    fn next(w: &RecWorker) -> RecEvent {
        let t = Instant::now();
        loop {
            if let Some(e) = w.try_event() {
                return e;
            }
            assert!(t.elapsed().as_secs() < 5, "知らせが来ない");
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }

    fn buf() -> AudioBuffer {
        AudioBuffer::new(16_000, vec![100; 160])
    }

    /// r118: 区切りの文は知らせずに持ち、同じターンの本番の頭につなぐ。下見にもつなぐ。本番のあとは持たない
    #[test]
    fn parts_are_joined_into_the_final() {
        let w = seq_worker(
            &["前半の話、", "まんなか", "の話、", "おわり。", "次の話"],
            0,
        );
        w.submit_part(buf(), 7);
        w.submit_part(buf(), 7);
        w.submit_probe_joined(buf(), 3, Some(7));
        match next(&w) {
            RecEvent::Probe(3, Ok(t), _) => assert_eq!(t, "前半の話、まんなかの話、"),
            other => panic!("{other:?}"),
        }
        w.submit_joined(buf(), Some(7));
        match next(&w) {
            RecEvent::Heard(Ok(t), _) => assert_eq!(t, "前半の話、まんなかおわり。"),
            other => panic!("{other:?}"),
        }
        assert!(w.try_event().is_none(), "区切りの知らせは出さない");
        // 本番のあとは区切りの文を持たない
        w.submit_joined(buf(), Some(7));
        match next(&w) {
            RecEvent::Heard(Ok(t), _) => assert_eq!(t, "次の話"),
            other => panic!("{other:?}"),
        }
    }

    /// r118: 別のターンの区切り（途中で捨てたターン）はつながない。ふつうの本番は持っていた文を捨てる
    #[test]
    fn stale_parts_are_not_joined() {
        let w = seq_worker(
            &["捨てたターン", "新しい話", "区切り", "ふつうの話", "あと"],
            0,
        );
        w.submit_part(buf(), 1);
        w.submit_joined(buf(), Some(2));
        match next(&w) {
            RecEvent::Heard(Ok(t), _) => assert_eq!(t, "新しい話"),
            other => panic!("{other:?}"),
        }
        w.submit_part(buf(), 3);
        w.submit(buf());
        match next(&w) {
            RecEvent::Heard(Ok(t), _) => assert_eq!(t, "ふつうの話"),
            other => panic!("{other:?}"),
        }
        w.submit_joined(buf(), Some(3));
        match next(&w) {
            RecEvent::Heard(Ok(t), _) => assert_eq!(t, "あと"),
            other => panic!("{other:?}"),
        }
    }

    /// r118: 最後の区切りが聞き取れなかった（黙っていた所だけ）ときは、前の区切りの文で答える。全部だめなら今まで通り
    #[test]
    fn unrecognized_tail_keeps_the_carry() {
        let w = seq_worker(&["前半の話。", "", "", ""], 0);
        w.submit_part(buf(), 1);
        w.submit_joined(buf(), Some(1));
        match next(&w) {
            RecEvent::Heard(Ok(t), _) => assert_eq!(t, "前半の話。"),
            other => panic!("{other:?}"),
        }
        w.submit_part(buf(), 2);
        w.submit_joined(buf(), Some(2));
        assert!(matches!(
            next(&w),
            RecEvent::Heard(Err(AudioError::NotRecognized), _)
        ));
    }

    /// r118: 区切りは話している間に聞き終えるので、話し終えてから待つのは最後の区切りの分だけ（遅れが区切りの数で増えない）
    #[test]
    fn parts_do_not_add_to_the_wait_after_speech_end() {
        let w = seq_worker(&["一", "二", "三"], 120);
        w.submit_part(buf(), 1);
        w.submit_part(buf(), 1);
        // 話し続けている間（本物では 15 秒）に区切りの聞き取りが済む
        std::thread::sleep(std::time::Duration::from_millis(600));
        let t = Instant::now();
        w.submit_joined(buf(), Some(1));
        match next(&w) {
            RecEvent::Heard(Ok(s), ms) => {
                assert_eq!(s, "一二三");
                assert!(ms < 300, "{ms}");
            }
            other => panic!("{other:?}"),
        }
        let waited = t.elapsed().as_millis();
        assert!(waited < 330, "{waited}");
    }

    /// r118: マイクの区切り分け（Endpointer）と聞き取りを live と同じにつなぐと、40 秒の話しかけが 1 つの文になる
    #[test]
    fn endpointer_and_worker_make_one_turn() {
        use crate::listen::{EndpointConfig, EndpointEvent, Endpointer};
        const R: u32 = 16_000;
        let tone: Vec<i16> = (0..R as u64 * 40)
            .map(|i| {
                ((i as f32 * 2.0 * std::f32::consts::PI * 220.0 / R as f32).sin() * 8000.0) as i16
            })
            .collect();
        let quiet: Vec<i16> = (0..R).map(|i| if i % 2 == 0 { 30 } else { -30 }).collect();
        for (long_ms, want) in [
            (45_000, vec!["一つ目、二つ目、三つ目。"]),
            (0, vec!["一つ目、", "二つ目、"]),
        ] {
            let w = seq_worker(&["一つ目、", "二つ目、", "三つ目。"], 0);
            let mut ep = Endpointer::new(
                R,
                EndpointConfig {
                    long_ms,
                    ..Default::default()
                },
            );
            let mut heard = Vec::new();
            for c in quiet
                .iter()
                .chain(&tone)
                .chain(&quiet)
                .copied()
                .collect::<Vec<_>>()
                .chunks(320)
            {
                for e in ep.push(c) {
                    match e {
                        EndpointEvent::Part { audio, turn, .. } => {
                            w.submit_part(audio, turn);
                        }
                        EndpointEvent::Utterance { audio, joined, .. } => {
                            w.submit_joined(audio, joined.map(|j| j.turn));
                            match next(&w) {
                                RecEvent::Heard(Ok(t), _) => heard.push(t),
                                other => panic!("{other:?}"),
                            }
                        }
                        _ => {}
                    }
                }
            }
            // オフでは 15 秒ごとに別の話になる（live では 1 つ目で止めて、残りは捨てる）
            let want: Vec<String> = want.iter().map(|s| s.to_string()).collect();
            assert_eq!(heard[..want.len()], want[..], "{long_ms}");
            if long_ms > 0 {
                assert_eq!(heard.len(), 1);
            }
        }
    }

    #[test]
    fn factory_error_is_reported() {
        let w = RecWorker::spawn("壊れ", || Err("モデルが無い".to_string()));
        assert_eq!(w.wait_ready(), Err("モデルが無い".to_string()));
    }
}
