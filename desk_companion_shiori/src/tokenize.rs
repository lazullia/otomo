//! NFKC → MeCab（unidic-lite）→ WordPiece。公式 tokenizer と同じ語彙（32768）・最大 256。
//! タグ器はスレッド安全ではないので、Tokenizer は Send / Sync にしない。

use std::collections::HashMap;
use std::path::Path;

pub type EncodedPair = (Vec<u32>, Vec<u32>, Vec<u32>);
#[cfg(shiori_mecab)]
use unicode_normalization::UnicodeNormalization;

pub const CLS_ID: u32 = 2;
pub const SEP_ID: u32 = 3;
pub const UNK_ID: u32 = 1;
pub const PAD_ID: u32 = 0;
pub const MAX_LEN: usize = 256;
const UNK_TOKEN: &str = "[UNK]";

pub struct Tokenizer {
    vocab: HashMap<String, u32>,
    #[allow(dead_code)]
    tokens: Vec<String>,
    #[cfg(shiori_mecab)]
    mecab: *mut Mecab,
    #[cfg(shiori_mecab)]
    _opt: std::ffi::CString,
}

#[cfg(shiori_mecab)]
#[repr(C)]
struct Mecab {
    _private: [u8; 0],
}

#[cfg(shiori_mecab)]
extern "C" {
    fn mecab_new2(arg: *const libc::c_char) -> *mut Mecab;
    fn mecab_destroy(mecab: *mut Mecab);
    fn mecab_strerror(mecab: *mut Mecab) -> *const libc::c_char;
    fn mecab_sparse_tostr(mecab: *mut Mecab, input: *const libc::c_char) -> *const libc::c_char;
}

impl Tokenizer {
    pub fn from_paths(vocab_file: &Path, dic_dir: &Path) -> Result<Self, String> {
        let text = std::fs::read_to_string(vocab_file)
            .map_err(|e| format!("語彙を読めない（{}）: {e}", vocab_file.display()))?;
        let tokens: Vec<String> = text.lines().map(|s| s.to_string()).collect();
        if tokens.len() != 32768 {
            return Err(format!("語彙は 32768 行のはずが {} 行", tokens.len()));
        }
        let mut vocab = HashMap::with_capacity(tokens.len());
        for (i, t) in tokens.iter().enumerate() {
            vocab.entry(t.clone()).or_insert(i as u32);
        }
        Self::with_vocab(vocab, tokens, dic_dir)
    }

    #[cfg(not(shiori_mecab))]
    fn with_vocab(
        _vocab: HashMap<String, u32>,
        _tokens: Vec<String>,
        _dic_dir: &Path,
    ) -> Result<Self, String> {
        Err(
            "MeCab が無い（prototype/scripts/vendor-mecab.sh でソースから入れてください）"
                .into(),
        )
    }

    #[cfg(shiori_mecab)]
    fn with_vocab(
        vocab: HashMap<String, u32>,
        tokens: Vec<String>,
        dic_dir: &Path,
    ) -> Result<Self, String> {
        use std::ffi::{CStr, CString};
        if !dic_dir.join("sys.dic").is_file() {
            return Err(format!("unidic が無い（{}）", dic_dir.display()));
        }
        let mecabrc = dic_dir.join("mecabrc");
        let opt = format!("-d {} -r {}", dic_dir.display(), mecabrc.display());
        let c_opt = CString::new(opt.clone()).map_err(|_| "MeCab の設定に NUL がある".to_string())?;
        let mecab = unsafe { mecab_new2(c_opt.as_ptr()) };
        if mecab.is_null() {
            let err = unsafe { mecab_strerror(std::ptr::null_mut()) };
            let msg = if err.is_null() {
                "不明".into()
            } else {
                unsafe { CStr::from_ptr(err) }.to_string_lossy().into_owned()
            };
            return Err(format!("mecab_new2 に失敗した: {msg}"));
        }
        Ok(Self {
            vocab,
            tokens,
            mecab,
            _opt: c_opt,
        })
    }

    pub fn word_tokenize(&self, text: &str) -> Result<Vec<String>, String> {
        #[cfg(not(shiori_mecab))]
        {
            let _ = text;
            Err("MeCab が無い".into())
        }
        #[cfg(shiori_mecab)]
        {
            use std::ffi::{CStr, CString};
            let nfkc: String = text.nfkc().collect();
            let c_in = CString::new(nfkc.as_bytes())
                .map_err(|_| "入力に NUL がある".to_string())?;
            let raw = unsafe { mecab_sparse_tostr(self.mecab, c_in.as_ptr()) };
            if raw.is_null() {
                let err = unsafe { mecab_strerror(self.mecab) };
                let msg = if err.is_null() {
                    "失敗".into()
                } else {
                    unsafe { CStr::from_ptr(err) }.to_string_lossy().into_owned()
                };
                return Err(format!("mecab_sparse_tostr: {msg}"));
            }
            let out = unsafe { CStr::from_ptr(raw) }.to_string_lossy();
            let mut words = Vec::new();
            for line in out.lines() {
                if line.is_empty() || line == "EOS" {
                    continue;
                }
                let surface = line.split('\t').next().unwrap_or(line);
                if !surface.is_empty() {
                    words.push(surface.to_string());
                }
            }
            Ok(words)
        }
    }

    pub fn wordpiece(&self, word: &str) -> Vec<String> {
        let pieces_src = word.trim();
        if pieces_src.is_empty() {
            return Vec::new();
        }
        let mut output = Vec::new();
        for token in pieces_src.split_whitespace() {
            let chars: Vec<char> = token.chars().collect();
            if chars.len() > 100 {
                output.push(UNK_TOKEN.to_string());
                continue;
            }
            let mut is_bad = false;
            let mut start = 0usize;
            let mut sub_tokens: Vec<String> = Vec::new();
            while start < chars.len() {
                let mut end = chars.len();
                let mut cur: Option<String> = None;
                while start < end {
                    let mut substr: String = chars[start..end].iter().collect();
                    if start > 0 {
                        substr = format!("##{substr}");
                    }
                    if self.vocab.contains_key(&substr) {
                        cur = Some(substr);
                        break;
                    }
                    end -= 1;
                }
                match cur {
                    None => {
                        is_bad = true;
                        break;
                    }
                    Some(s) => {
                        sub_tokens.push(s);
                        start = end;
                    }
                }
            }
            if is_bad {
                output.push(UNK_TOKEN.to_string());
            } else {
                output.extend(sub_tokens);
            }
        }
        output
    }

    pub fn tokenize(&self, text: &str) -> Result<Vec<String>, String> {
        let words = self.word_tokenize(text)?;
        let mut out = Vec::new();
        for w in words {
            out.extend(self.wordpiece(&w));
        }
        Ok(out)
    }

    pub fn encode(&self, text: &str) -> Result<Vec<u32>, String> {
        let toks = self.tokenize(text)?;
        Ok(toks
            .iter()
            .map(|t| self.vocab.get(t).copied().unwrap_or(UNK_ID))
            .collect())
    }

    /// [CLS] left の末尾 [SEP] right の頭 [SEP]。最大 256。
    pub fn encode_pair(&self, left: &str, right: &str) -> Result<EncodedPair, String> {
        let half = (MAX_LEN - 3) / 2;
        let mut li = if left.is_empty() {
            Vec::new()
        } else {
            self.encode(left)?
        };
        if li.len() > half {
            li = li[li.len() - half..].to_vec();
        }
        let mut ri = if right.is_empty() {
            Vec::new()
        } else {
            self.encode(right)?
        };
        let right_budget = MAX_LEN - 3 - li.len();
        if ri.len() > right_budget {
            ri.truncate(right_budget);
        }
        let mut ids = Vec::with_capacity(li.len() + ri.len() + 3);
        ids.push(CLS_ID);
        ids.extend_from_slice(&li);
        ids.push(SEP_ID);
        ids.extend_from_slice(&ri);
        ids.push(SEP_ID);
        let mut tt = vec![0u32; li.len() + 2];
        tt.extend(std::iter::repeat_n(1u32, ri.len() + 1));
        let am = vec![1u32; ids.len()];
        Ok((ids, tt, am))
    }
}

#[cfg(shiori_mecab)]
impl Drop for Tokenizer {
    fn drop(&mut self) {
        if !self.mecab.is_null() {
            unsafe { mecab_destroy(self.mecab) };
            self.mecab = std::ptr::null_mut();
        }
    }
}
