//! OS の声（AVSpeechSynthesizer。Mac だけ）。write(_:toBufferCallback:) でメモリの中の音にする（ファイルに書かない）。
//! Irodori が使えないときの代わりの声（`voice::Fallback`）。

use block2::RcBlock;
use desk_companion_proto::audio::AudioBuffer;
use objc2::rc::Retained;
use objc2_avf_audio::{
    AVAudioBuffer, AVAudioCommonFormat, AVAudioPCMBuffer, AVSpeechSynthesisVoice,
    AVSpeechSynthesizer, AVSpeechUtterance,
};
use objc2_foundation::NSString;
use std::ptr::NonNull;
use std::sync::{Arc, Mutex};

#[derive(Debug, Clone)]
pub struct VoiceInfo {
    pub identifier: String,
    pub name: String,
    pub language: String,
    pub quality: isize,
}

pub fn quality_label(q: isize) -> &'static str {
    match q {
        1 => "標準",
        2 => "高品質",
        3 => "プレミアム",
        _ => "不明",
    }
}

fn info(v: &AVSpeechSynthesisVoice) -> VoiceInfo {
    unsafe {
        VoiceInfo {
            identifier: v.identifier().to_string(),
            name: v.name().to_string(),
            language: v.language().to_string(),
            quality: v.quality().0,
        }
    }
}

/// 言語が `prefix` で始まる声の一覧と、声の総数。
pub fn voices(prefix: &str) -> (Vec<VoiceInfo>, usize) {
    let all = unsafe { AVSpeechSynthesisVoice::speechVoices() };
    let total = all.count();
    let v = all
        .iter()
        .map(|x| info(&x))
        .filter(|i| i.language.starts_with(prefix))
        .collect();
    (v, total)
}

/// voiceWithLanguage("ja-JP") が返す声。
pub fn voice_for_language(lang: &str) -> Option<VoiceInfo> {
    unsafe { AVSpeechSynthesisVoice::voiceWithLanguage(Some(&NSString::from_str(lang))) }
        .map(|v| info(&v))
}

#[derive(Debug, Default)]
pub struct SynthState {
    pub samples: Vec<i16>,
    pub sample_rate: u32,
    pub buffers: usize,
    pub format: String,
    pub done: bool,
}

/// 進行中の合成。`state` を見て終わりを待つ（run loop を回しながら）。
pub struct Synthesis {
    _synth: Retained<AVSpeechSynthesizer>,
    _block: RcBlock<dyn Fn(NonNull<AVAudioBuffer>)>,
    pub state: Arc<Mutex<SynthState>>,
}

impl Synthesis {
    pub fn is_done(&self) -> bool {
        self.state.lock().unwrap().done
    }

    /// 終わった音をメモリの中の AudioBuffer として取り出す（中身は空にする）。
    pub fn take(&self) -> AudioBuffer {
        let mut s = self.state.lock().unwrap();
        AudioBuffer::new(s.sample_rate.max(1), std::mem::take(&mut s.samples))
    }
}

fn append_pcm(st: &mut SynthState, pcm: &AVAudioPCMBuffer) {
    unsafe {
        let n = pcm.frameLength() as usize;
        let fmt = pcm.format();
        st.sample_rate = fmt.sampleRate() as u32;
        let cf = fmt.commonFormat();
        if st.format.is_empty() {
            st.format = format!("{:?} {} Hz {} ch", cf, fmt.sampleRate(), fmt.channelCount());
        }
        if n == 0 {
            st.done = true;
            return;
        }
        st.buffers += 1;
        if cf == AVAudioCommonFormat::PCMFormatFloat32 {
            let ch = pcm.floatChannelData();
            if !ch.is_null() {
                let p = (*ch).as_ptr();
                let s = std::slice::from_raw_parts(p, n);
                st.samples
                    .extend(s.iter().map(|x| (x.clamp(-1.0, 1.0) * 32767.0) as i16));
            }
        } else if cf == AVAudioCommonFormat::PCMFormatInt16 {
            let ch = pcm.int16ChannelData();
            if !ch.is_null() {
                let p = (*ch).as_ptr();
                st.samples
                    .extend_from_slice(std::slice::from_raw_parts(p, n));
            }
        }
    }
}

/// `text` を `voice_id`（無ければ ja-JP の既定）の声で、メモリの中の音にし始める。
pub fn synthesize(text: &str, voice_id: Option<&str>) -> Result<Synthesis, String> {
    unsafe {
        let voice = match voice_id {
            Some(id) => AVSpeechSynthesisVoice::voiceWithIdentifier(&NSString::from_str(id)),
            None => AVSpeechSynthesisVoice::voiceWithLanguage(Some(&NSString::from_str("ja-JP"))),
        }
        .ok_or_else(|| "日本語の声が見つからない".to_string())?;
        let utt = AVSpeechUtterance::speechUtteranceWithString(&NSString::from_str(text));
        utt.setVoice(Some(&voice));
        let state = Arc::new(Mutex::new(SynthState::default()));
        let st2 = state.clone();
        let block = RcBlock::new(move |buf: NonNull<AVAudioBuffer>| {
            let b: &AVAudioBuffer = buf.as_ref();
            let mut st = st2.lock().unwrap();
            match b.downcast_ref::<AVAudioPCMBuffer>() {
                Some(pcm) => append_pcm(&mut st, pcm),
                None => st.done = true,
            }
        });
        let synth = AVSpeechSynthesizer::new();
        synth.writeUtterance_toBufferCallback(&utt, RcBlock::as_ptr(&block));
        Ok(Synthesis {
            _synth: synth,
            _block: block,
            state,
        })
    }
}

/// 主スレッドの run loop を少し回す（OS からの知らせ（声の届いた分）を受け取るため）。
pub fn pump(ms: u64) {
    let until = objc2_foundation::NSDate::dateWithTimeIntervalSinceNow(ms as f64 / 1000.0);
    objc2_foundation::NSRunLoop::currentRunLoop().runUntilDate(&until);
}
