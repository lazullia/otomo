//! Haas-ja-v1.0（Third Intelligence、Apache-2.0）を speech.cpp（MIT）の C の API で呼ぶ聞き取り。
//!
//! - libspeech（`libspeech.so` / `libspeech.dylib`）は実行のときに読み込む（組み立てに speech.cpp は要らない）
//! - 音声はメモリの中で渡す（ファイルに書かない）。16 bit の標本を -1〜1 の float にして `speech_request_set_audio`
//! - proto の `SpeechRecognizer` の継ぎ目に入るので、偽物（確かめ用）と差し替えられる
//! - 使う関数は speech.h（C API 4.x）にあるものだけ

use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::path::Path;
use std::time::Instant;

use desk_companion_proto::audio::{AudioBuffer, AudioError, SpeechRecognizer};
use libloading::{Library, Symbol};

type Status = c_int;
const SPEECH_OK: Status = 0;

#[derive(Debug, Clone)]
pub struct HaasError(pub String);

/// 1 つの token（文の切れ端）と、その始まり・終わり（秒）。
#[derive(Debug, Clone, PartialEq)]
pub struct Token {
    pub start: f64,
    pub end: f64,
    pub text: String,
}

/// 聞き取りの結果。
#[derive(Debug, Clone, PartialEq)]
pub struct Transcript {
    pub text: String,
    pub tokens: Vec<Token>,
    pub ms: u128,
}

pub struct HaasAsr {
    lib: Library,
    model: *mut c_void,
    timestamps_opt: Option<c_int>,
    /// r90: Haas の `keywords`（言葉に寄せて書かせる）の番号
    keywords_opt: Option<c_int>,
    /// r91: `keywords_alpha`（寄せる強さ）の番号
    alpha_opt: Option<c_int>,
    pub load_ms: u128,
    pub version: String,
    /// r90: 聞き直し（`--haas-keywords`）。無ければ 1 度だけ聞く
    pub retry: Option<KeywordRetry>,
}

/// r90: 短い文が呼びかけでなかったときだけ、同じ音を `keywords` を付けて聞き直す。聞き直した文が呼びかけなら
/// それを使い、違えば最初の文を使う（ふつうの文は書き換えない。`keywords` をいつも付けると「来るなら」が「来ルナら」になる）
pub struct KeywordRetry {
    /// 寄せる言葉（例「ルナ」）
    pub words: String,
    /// 聞き直すか（最初の文を見て決める。聞き取れなかった音は聞き直さない: 鼻歌が「ルナ」になる）
    pub should_retry: Box<dyn Fn(&str) -> bool + Send>,
    /// 呼びかけか（最初の文。呼びかけなら聞き直さない）
    pub is_wake: Box<dyn Fn(&str) -> bool + Send>,
    /// 聞き直した文を使うか（名前だけのときだけ。「なーなー」が「ルナグア」になって「グア」を用件にしないため）
    pub accept: Box<dyn Fn(&str) -> bool + Send>,
    /// r91: 寄せる強さ（`keywords_alpha`。Haas の既定は 2。読み上げの鼻歌は 1.0 以下なら寄らない）
    pub alpha: f32,
    /// r91: 聞き直した文を使ったとき、最初の文を置く（記録用。呼び手が取り出す）。
    /// 2026-11-11: 聞き直したが使わなかったときは、聞き直した文を置く
    pub note: std::sync::Arc<std::sync::Mutex<Option<RetryNote>>>,
}

/// 聞き直しの記録（呼び手が取り出す）
#[derive(Debug, Clone, PartialEq)]
pub enum RetryNote {
    /// 聞き直した文を使った。`first` は最初の文
    Used { first: String },
    /// 聞き直したが名前だけにならなかったので、最初の文を使った。`retried` は聞き直した文
    Unused { retried: String },
}

// model は 1 つのスレッドからだけ使う（RecWorker の中）。移すことだけを許す。
unsafe impl Send for HaasAsr {}

fn last_error(lib: &Library) -> String {
    unsafe {
        let f: Result<Symbol<unsafe extern "C" fn() -> *const c_char>, _> =
            lib.get(b"speech_last_error\0");
        match f {
            Ok(f) => {
                let p = f();
                if p.is_null() {
                    String::new()
                } else {
                    CStr::from_ptr(p).to_string_lossy().into_owned()
                }
            }
            Err(_) => String::new(),
        }
    }
}

impl HaasAsr {
    /// `lib_path` は libspeech の場所、`model_path` は GGUF。`device` は "cpu"・"gpu"・"auto" など（None で既定）。
    pub fn load(
        lib_path: &Path,
        model_path: &Path,
        device: Option<&str>,
    ) -> Result<Self, HaasError> {
        let t0 = Instant::now();
        let lib = unsafe { Library::new(lib_path) }
            .map_err(|e| HaasError(format!("libspeech を読めない: {e}")))?;
        let model_c = CString::new(model_path.to_string_lossy().as_bytes())
            .map_err(|_| HaasError("パスに NUL".into()))?;
        let mut model: *mut c_void = std::ptr::null_mut();
        let version;
        let timestamps_opt;
        let keywords_opt;
        let alpha_opt;
        unsafe {
            let ver: Symbol<unsafe extern "C" fn() -> *const c_char> =
                sym(&lib, b"speech_version\0")?;
            version = CStr::from_ptr(ver()).to_string_lossy().into_owned();
            let pnew: Symbol<unsafe extern "C" fn(*mut *mut c_void) -> Status> =
                sym(&lib, b"speech_load_params_new\0")?;
            let pfree: Symbol<unsafe extern "C" fn(*mut c_void)> =
                sym(&lib, b"speech_load_params_free\0")?;
            let pdev: Symbol<unsafe extern "C" fn(*mut c_void, *const c_char) -> Status> =
                sym(&lib, b"speech_load_params_set_device\0")?;
            let load: Symbol<
                unsafe extern "C" fn(*const c_char, *const c_void, *mut *mut c_void) -> Status,
            > = sym(&lib, b"speech_model_load\0")?;
            let mut params: *mut c_void = std::ptr::null_mut();
            if pnew(&mut params) != SPEECH_OK {
                return Err(HaasError(format!(
                    "読み込みの設定を作れない: {}",
                    last_error(&lib)
                )));
            }
            if let Some(d) = device {
                let dc = CString::new(d).map_err(|_| HaasError("device に NUL".into()))?;
                if pdev(params, dc.as_ptr()) != SPEECH_OK {
                    pfree(params);
                    return Err(HaasError(format!(
                        "device を選べない: {}",
                        last_error(&lib)
                    )));
                }
            }
            let st = load(model_c.as_ptr(), params, &mut model);
            pfree(params);
            if st != SPEECH_OK || model.is_null() {
                return Err(HaasError(format!(
                    "モデルを読めない（{st}）: {}",
                    last_error(&lib)
                )));
            }
            let from_name: Symbol<unsafe extern "C" fn(*const c_char, *mut c_int) -> Status> =
                sym(&lib, b"speech_option_from_name\0")?;
            let mut opt: c_int = 0;
            timestamps_opt =
                (from_name(c"timestamps".as_ptr(), &mut opt) == SPEECH_OK).then_some(opt);
            let mut kw: c_int = 0;
            keywords_opt = (from_name(c"keywords".as_ptr(), &mut kw) == SPEECH_OK).then_some(kw);
            let mut al: c_int = 0;
            alpha_opt = (from_name(c"keywords_alpha".as_ptr(), &mut al) == SPEECH_OK).then_some(al);
        }
        Ok(Self {
            lib,
            model,
            timestamps_opt,
            keywords_opt,
            alpha_opt,
            load_ms: t0.elapsed().as_millis(),
            version,
            retry: None,
        })
    }

    /// 標本（-1〜1、モノラル）を聞き取る。`timestamps` で token ごとの時刻も取る。
    pub fn transcribe_f32(
        &mut self,
        samples: &[f32],
        sample_rate: u32,
        timestamps: bool,
    ) -> Result<Transcript, HaasError> {
        self.transcribe_f32_kw(samples, sample_rate, timestamps, None)
    }

    /// r90: `keywords`（寄せる言葉）を付けて聞く形
    pub fn transcribe_f32_kw(
        &mut self,
        samples: &[f32],
        sample_rate: u32,
        timestamps: bool,
        keywords: Option<(&str, f32)>,
    ) -> Result<Transcript, HaasError> {
        if samples.is_empty() {
            return Err(HaasError("音声が空".into()));
        }
        let t0 = Instant::now();
        let lib = &self.lib;
        unsafe {
            let rnew: Symbol<unsafe extern "C" fn(*mut c_void, *mut *mut c_void) -> Status> =
                sym(lib, b"speech_request_new\0")?;
            let rfree: Symbol<unsafe extern "C" fn(*mut c_void)> =
                sym(lib, b"speech_request_free\0")?;
            let set_audio: Symbol<
                unsafe extern "C" fn(*mut c_void, *const f32, usize, c_int) -> Status,
            > = sym(lib, b"speech_request_set_audio\0")?;
            let set_bool: Symbol<unsafe extern "C" fn(*mut c_void, c_int, c_int) -> Status> =
                sym(lib, b"speech_request_set_bool\0")?;
            let set_float: Symbol<unsafe extern "C" fn(*mut c_void, c_int, f64) -> Status> =
                sym(lib, b"speech_request_set_float\0")?;
            let set_string: Symbol<
                unsafe extern "C" fn(*mut c_void, c_int, *const c_char) -> Status,
            > = sym(lib, b"speech_request_set_string\0")?;
            let run: Symbol<unsafe extern "C" fn(*mut c_void) -> Status> =
                sym(lib, b"speech_transcribe\0")?;
            let result: Symbol<unsafe extern "C" fn(*const c_void) -> *const c_void> =
                sym(lib, b"speech_request_result\0")?;
            let rtext: Symbol<unsafe extern "C" fn(*const c_void) -> *const c_char> =
                sym(lib, b"speech_result_text\0")?;
            let tcount: Symbol<unsafe extern "C" fn(*const c_void) -> usize> =
                sym(lib, b"speech_result_token_count\0")?;
            let token: Symbol<
                unsafe extern "C" fn(
                    *const c_void,
                    usize,
                    *mut f64,
                    *mut f64,
                    *mut *const c_char,
                ) -> Status,
            > = sym(lib, b"speech_result_token\0")?;
            let mut req: *mut c_void = std::ptr::null_mut();
            if rnew(self.model, &mut req) != SPEECH_OK {
                return Err(HaasError(format!("要求を作れない: {}", last_error(lib))));
            }
            let out = (|| {
                if set_audio(req, samples.as_ptr(), samples.len(), sample_rate as c_int)
                    != SPEECH_OK
                {
                    return Err(HaasError(format!("音声を渡せない: {}", last_error(lib))));
                }
                if let (true, Some(o)) = (timestamps, self.timestamps_opt) {
                    if set_bool(req, o, 1) != SPEECH_OK {
                        return Err(HaasError(format!(
                            "timestamps を付けられない: {}",
                            last_error(lib)
                        )));
                    }
                }
                if let (Some((k, alpha)), Some(o)) = (keywords, self.keywords_opt) {
                    let kc = CString::new(k).map_err(|_| HaasError("keywords に NUL".into()))?;
                    if set_string(req, o, kc.as_ptr()) != SPEECH_OK {
                        return Err(HaasError(format!(
                            "keywords を付けられない: {}",
                            last_error(lib)
                        )));
                    }
                    if let Some(a) = self.alpha_opt {
                        if set_float(req, a, alpha as f64) != SPEECH_OK {
                            return Err(HaasError(format!(
                                "keywords_alpha を付けられない: {}",
                                last_error(lib)
                            )));
                        }
                    }
                }
                let st = run(req);
                if st != SPEECH_OK {
                    return Err(HaasError(format!(
                        "聞き取りに失敗（{st}）: {}",
                        last_error(lib)
                    )));
                }
                let res = result(req);
                let tp = rtext(res);
                let text = if tp.is_null() {
                    String::new()
                } else {
                    CStr::from_ptr(tp).to_string_lossy().into_owned()
                };
                let mut tokens = Vec::new();
                for i in 0..tcount(res) {
                    let (mut s, mut e, mut p): (f64, f64, *const c_char) =
                        (0.0, 0.0, std::ptr::null());
                    if token(res, i, &mut s, &mut e, &mut p) == SPEECH_OK && !p.is_null() {
                        tokens.push(Token {
                            start: s,
                            end: e,
                            text: CStr::from_ptr(p).to_string_lossy().into_owned(),
                        });
                    }
                }
                Ok(Transcript {
                    text,
                    tokens,
                    ms: t0.elapsed().as_millis(),
                })
            })();
            rfree(req);
            out
        }
    }

    pub fn transcribe(
        &mut self,
        buf: &AudioBuffer,
        timestamps: bool,
    ) -> Result<Transcript, HaasError> {
        let f: Vec<f32> = buf.samples().iter().map(|&s| s as f32 / 32768.0).collect();
        self.transcribe_f32(&f, buf.sample_rate(), timestamps)
    }
}

unsafe fn sym<'a, T>(lib: &'a Library, name: &[u8]) -> Result<Symbol<'a, T>, HaasError> {
    unsafe { lib.get(name) }.map_err(|e| {
        HaasError(format!(
            "{} が無い: {e}",
            String::from_utf8_lossy(&name[..name.len() - 1])
        ))
    })
}

impl Drop for HaasAsr {
    fn drop(&mut self) {
        unsafe {
            if let Ok(f) = self
                .lib
                .get::<unsafe extern "C" fn(*mut c_void)>(b"speech_model_free\0")
            {
                f(self.model);
            }
        }
    }
}

impl SpeechRecognizer for HaasAsr {
    fn recognize(&mut self, buf: &AudioBuffer) -> Result<String, AudioError> {
        // 前の聞き取り（下見など）の記録を残さない
        if let Some(r) = &self.retry {
            if let Ok(mut n) = r.note.lock() {
                *n = None;
            }
        }
        let first = match self.transcribe(buf, false) {
            Ok(t) if !t.text.trim().is_empty() => Some(t.text),
            _ => None,
        };
        // r90: 短い文が呼びかけでなければ、寄せる言葉を付けて聞き直す
        let again = match (&self.retry, &first) {
            (Some(r), Some(t)) if !(r.is_wake)(t) && (r.should_retry)(t) => {
                Some((r.words.clone(), r.alpha))
            }
            _ => None,
        };
        if let Some((w, alpha)) = again {
            let f: Vec<f32> = buf.samples().iter().map(|&s| s as f32 / 32768.0).collect();
            if let Ok(t) = self.transcribe_f32_kw(&f, buf.sample_rate(), false, Some((&w, alpha))) {
                if let Some(r) = &self.retry {
                    let used = (r.accept)(&t.text);
                    if let Ok(mut n) = r.note.lock() {
                        *n = Some(if used {
                            RetryNote::Used {
                                first: first.clone().unwrap_or_default(),
                            }
                        } else {
                            RetryNote::Unused {
                                retried: t.text.clone(),
                            }
                        });
                    }
                    if used {
                        return Ok(t.text);
                    }
                }
            }
        }
        first.ok_or(AudioError::NotRecognized)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_library_is_an_error() {
        let e = HaasAsr::load(
            Path::new("/nonexistent/libspeech.so"),
            Path::new("/nonexistent/m.gguf"),
            None,
        );
        assert!(e.is_err());
    }
}
