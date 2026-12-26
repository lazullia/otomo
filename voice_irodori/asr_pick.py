"""desk-companion r101: 同じ文をいくつかの seed で作り、Haas（speech.cpp の C API）で聞き取り直して、文にいちばん近い声を選ぶ。

- 使うのは、頼みに "asr_pick": K（2 以上）が付いたときだけ（companion は、おやすみモードの台本を読むときだけ付ける）。
- Haas は IRODORI_ASR_LIB（libspeech）と IRODORI_ASR_MODEL（GGUF）があるときだけ、最初に要るときに読み込む。無ければ選ばない。
- 声も聞き取った文もメモリの中だけ。記録には字の違いの数だけを出す（文は出さない）。
- 違いは、macOS の CFStringTokenizer の読み（ローマ字）で数える（漢字とかなの書き方の違いは数えない）。読みにできないときは、
  記号・空白・長音を除き、カタカナをひらがなにそろえた字で数える。
"""
from __future__ import annotations

import ctypes
import os
import re
import unicodedata

_OK = 0


def norm(s: str) -> str:
    s = unicodedata.normalize("NFKC", s).lower()
    s = re.sub(r"[\s、。，．,.!?！？「」『』ー〜～・…‥\"'()（）]", "", s)
    s = "".join(c for c in s if not (0x1F000 <= ord(c) <= 0x1FFFF))  # 話し方の絵文字
    return "".join(chr(ord(c) - 0x60) if "ァ" <= c <= "ヶ" else c for c in s)


def distance(a: str, b: str) -> int:
    d = list(range(len(b) + 1))
    for i, x in enumerate(a, 1):
        p, d[0] = d[0], i
        for j, y in enumerate(b, 1):
            p, d[j] = d[j], min(d[j] + 1, d[j - 1] + 1, p + (x != y))
    return d[-1]


class _Yomi:
    """macOS の CFStringTokenizer で、漢字かな交じりの文を読み（ローマ字）にする。使えなければ None を返す。"""

    def __init__(self):
        cf = ctypes.CDLL("/System/Library/Frameworks/CoreFoundation.framework/CoreFoundation")
        vp, ix = ctypes.c_void_p, ctypes.c_long

        class Range(ctypes.Structure):
            _fields_ = [("location", ix), ("length", ix)]

        self.Range = Range
        cf.CFStringCreateWithCString.argtypes = [vp, ctypes.c_char_p, ctypes.c_uint32]
        cf.CFStringCreateWithCString.restype = vp
        cf.CFStringGetLength.argtypes = [vp]
        cf.CFStringGetLength.restype = ix
        cf.CFLocaleCreate.argtypes = [vp, vp]
        cf.CFLocaleCreate.restype = vp
        cf.CFStringTokenizerCreate.argtypes = [vp, vp, Range, ctypes.c_ulong, vp]
        cf.CFStringTokenizerCreate.restype = vp
        cf.CFStringTokenizerAdvanceToNextToken.argtypes = [vp]
        cf.CFStringTokenizerAdvanceToNextToken.restype = ctypes.c_ulong
        cf.CFStringTokenizerCopyCurrentTokenAttribute.argtypes = [vp, ctypes.c_ulong]
        cf.CFStringTokenizerCopyCurrentTokenAttribute.restype = vp
        cf.CFStringTokenizerGetCurrentTokenRange.argtypes = [vp]
        cf.CFStringTokenizerGetCurrentTokenRange.restype = Range
        cf.CFStringGetCString.argtypes = [vp, ctypes.c_char_p, ix, ctypes.c_uint32]
        cf.CFStringGetCString.restype = ctypes.c_bool
        cf.CFStringCreateWithSubstring.argtypes = [vp, vp, Range]
        cf.CFStringCreateWithSubstring.restype = vp
        cf.CFRelease.argtypes = [vp]
        self.cf = cf
        ja = cf.CFStringCreateWithCString(None, b"ja_JP", 0x08000100)
        self.locale = cf.CFLocaleCreate(None, ja)
        cf.CFRelease(ja)

    def _str(self, ref) -> str:
        buf = ctypes.create_string_buffer(4096)
        return buf.value.decode("utf-8", "replace") if self.cf.CFStringGetCString(ref, buf, 4096, 0x08000100) else ""

    def __call__(self, text: str) -> str:
        cf = self.cf
        s = cf.CFStringCreateWithCString(None, text.encode("utf-8"), 0x08000100)
        if not s:
            return ""
        try:
            tok = cf.CFStringTokenizerCreate(None, s, self.Range(0, cf.CFStringGetLength(s)), 0, self.locale)
            out = []
            try:
                while cf.CFStringTokenizerAdvanceToNextToken(tok) != 0:
                    r = cf.CFStringTokenizerCopyCurrentTokenAttribute(tok, 1 << 16)  # LatinTranscription
                    if r:
                        out.append(self._str(r))
                        cf.CFRelease(r)
                    else:
                        sub = cf.CFStringCreateWithSubstring(None, s, cf.CFStringTokenizerGetCurrentTokenRange(tok))
                        out.append(self._str(sub))
                        cf.CFRelease(sub)
            finally:
                cf.CFRelease(tok)
        finally:
            cf.CFRelease(s)
        return "".join(c for c in "".join(out).lower() if c.isalpha())


_yomi = None
_yomi_failed = False


def yomi(text: str) -> str | None:
    global _yomi, _yomi_failed
    if _yomi is None and not _yomi_failed:
        try:
            _yomi = _Yomi()
        except Exception:  # noqa: BLE001
            _yomi_failed = True
    return _yomi(norm(text)) if _yomi is not None else None


def key_for(text: str) -> str:
    """比べるための正規化文字列。macOS の読み（ローマ字）が使えれば読み、無ければ norm。"""
    y = yomi(text)
    return y if y is not None else norm(text)


def score(text: str, heard: str) -> int:
    """文と聞き取った文の違いの数（小さいほど文に近い）。macOS では読み（ローマ字）で比べるので、漢字とかなの書き方の
    違いは数えない。読みにできなければ、そろえた字で比べる。"""
    a, b = yomi(heard), yomi(text)
    if a is not None and b is not None:
        return distance(a, b)
    return distance(norm(heard), norm(text))


class Haas:
    """speech.cpp の C API を ctypes で呼ぶ、いちばん小さい聞き取り（keywords・時刻なし）。"""

    def __init__(self, lib_path: str, model_path: str):
        lib = ctypes.CDLL(lib_path)
        vp = ctypes.c_void_p
        lib.speech_load_params_new.argtypes = [ctypes.POINTER(vp)]
        lib.speech_load_params_free.argtypes = [vp]
        lib.speech_model_load.argtypes = [ctypes.c_char_p, vp, ctypes.POINTER(vp)]
        lib.speech_request_new.argtypes = [vp, ctypes.POINTER(vp)]
        lib.speech_request_free.argtypes = [vp]
        lib.speech_request_set_audio.argtypes = [vp, ctypes.POINTER(ctypes.c_float), ctypes.c_size_t, ctypes.c_int]
        lib.speech_transcribe.argtypes = [vp]
        lib.speech_request_result.argtypes = [vp]
        lib.speech_request_result.restype = vp
        lib.speech_result_text.argtypes = [vp]
        lib.speech_result_text.restype = ctypes.c_char_p
        lib.speech_last_error.restype = ctypes.c_char_p
        lib.speech_model_free.argtypes = [vp]
        # トークン時刻 API（あれば有効化。無ければ transcribe_tokens は空のトークン列を返す）
        self._ts_opt = None
        try:
            lib.speech_option_from_name.argtypes = [ctypes.c_char_p, ctypes.POINTER(ctypes.c_int)]
            lib.speech_option_from_name.restype = ctypes.c_int
            lib.speech_request_set_bool.argtypes = [vp, ctypes.c_int, ctypes.c_int]
            lib.speech_request_set_bool.restype = ctypes.c_int
            lib.speech_result_token_count.argtypes = [vp]
            lib.speech_result_token_count.restype = ctypes.c_size_t
            lib.speech_result_token.argtypes = [
                vp,
                ctypes.c_size_t,
                ctypes.POINTER(ctypes.c_double),
                ctypes.POINTER(ctypes.c_double),
                ctypes.POINTER(ctypes.c_char_p),
            ]
            lib.speech_result_token.restype = ctypes.c_int
            opt = ctypes.c_int()
            if lib.speech_option_from_name(b"timestamps", ctypes.byref(opt)) == _OK:
                self._ts_opt = int(opt.value)
        except AttributeError:
            self._ts_opt = None
        self.lib = lib
        params = vp()
        if lib.speech_load_params_new(ctypes.byref(params)) != _OK:
            raise RuntimeError(f"load params: {self._err()}")
        model = vp()
        st = lib.speech_model_load(model_path.encode(), params, ctypes.byref(model))
        lib.speech_load_params_free(params)
        if st != _OK or not model.value:
            raise RuntimeError(f"model load ({st}): {self._err()}")
        self.model = model

    def _err(self) -> str:
        e = self.lib.speech_last_error()
        return e.decode("utf-8", "replace") if e else ""

    def _run_request(self, samples, rate: int, *, timestamps: bool) -> tuple[str, list[tuple[float, float, str]]]:
        """samples は -1〜1 の float の並び（1ch）。16 kHz に間引いてから渡す。
        timestamps=True かつ speech.cpp が対応していれば (start_s, end_s, token_text) も返す（前置き 0.3 秒を差し引き済み）。"""
        import numpy as np

        x = np.asarray(samples, dtype=np.float32).reshape(-1)
        orig_dur = len(x) / max(float(rate), 1.0)
        if rate > 16000 and rate % 16000 == 0:
            k = rate // 16000
            x = x[: len(x) // k * k].reshape(-1, k).mean(axis=1)
            rate = 16000
        pad_s = 0.3
        pad = np.zeros(int(round(rate * pad_s)), dtype=np.float32)  # 常駐のマイクの前置きと同じく、前後に 0.3 秒の間
        x = np.ascontiguousarray(np.concatenate([pad, x, pad]), dtype=np.float32)
        buf = x.ctypes.data_as(ctypes.POINTER(ctypes.c_float))
        req = ctypes.c_void_p()
        if self.lib.speech_request_new(self.model, ctypes.byref(req)) != _OK:
            raise RuntimeError(f"request: {self._err()}")
        try:
            if self.lib.speech_request_set_audio(req, buf, len(x), rate) != _OK:
                raise RuntimeError(f"audio: {self._err()}")
            if timestamps and self._ts_opt is not None:
                if self.lib.speech_request_set_bool(req, self._ts_opt, 1) != _OK:
                    raise RuntimeError(f"timestamps: {self._err()}")
            if self.lib.speech_transcribe(req) != _OK:
                raise RuntimeError(f"transcribe: {self._err()}")
            r = self.lib.speech_request_result(req)
            t = self.lib.speech_result_text(r) if r else None
            text = t.decode("utf-8", "replace") if t else ""
            tokens: list[tuple[float, float, str]] = []
            if timestamps and self._ts_opt is not None and r:
                cnt = int(self.lib.speech_result_token_count(r))
                for idx in range(cnt):
                    s, e, p = ctypes.c_double(0.0), ctypes.c_double(0.0), ctypes.c_char_p()
                    if self.lib.speech_result_token(r, idx, ctypes.byref(s), ctypes.byref(e), ctypes.byref(p)) == _OK and p.value:
                        s_adj = max(0.0, min(orig_dur, float(s.value) - pad_s))
                        e_adj = max(s_adj, min(orig_dur, float(e.value) - pad_s))
                        tokens.append((s_adj, e_adj, p.value.decode("utf-8", "replace")))
            return text, tokens
        finally:
            self.lib.speech_request_free(req)

    def transcribe(self, samples, rate: int) -> str:
        """samples は -1〜1 の float の並び（1ch）。16 kHz に間引いてから渡す。"""
        text, _ = self._run_request(samples, rate, timestamps=False)
        return text

    def transcribe_tokens(self, samples, rate: int) -> tuple[str, list[tuple[float, float, str]]]:
        """書き起こし文とトークンごとの時刻 [(start_s, end_s, text), ...] を返す。"""
        return self._run_request(samples, rate, timestamps=True)

    def close(self):
        if getattr(self, "model", None) is not None and self.model.value:
            self.lib.speech_model_free(self.model)
            self.model = None


_haas: Haas | None = None
_failed = False


def get(log) -> Haas | None:
    """IRODORI_ASR_LIB・IRODORI_ASR_MODEL があれば 1 度だけ読み込む。読めなければ以後は選ばない。"""
    global _haas, _failed
    if _haas is not None or _failed:
        return _haas
    lib, model = os.environ.get("IRODORI_ASR_LIB"), os.environ.get("IRODORI_ASR_MODEL")
    if not lib or not model:
        _failed = True
        log("asr pick off: IRODORI_ASR_LIB / IRODORI_ASR_MODEL が無い")
        return None
    try:
        _haas = Haas(lib, model)
        log("asr pick: Haas loaded")
    except Exception as exc:  # noqa: BLE001
        _failed = True
        log(f"asr pick off: {exc!r}")
    return _haas


def choose(gen, text: str, seeds, rate_of, samples_of, haas: Haas):
    """seeds の順に作り、字の違いがいちばん少ない声を返す。違いが 0 になったらそこでやめる。
    戻り値: (選んだ gen の結果, 選んだ seed, 違いの数, 最初の違いの数, 作った数)"""
    best = None
    first = None
    tries = 0
    for sd in seeds:
        r = gen(sd)
        tries += 1
        s = score(text, haas.transcribe(samples_of(r), rate_of(r)))
        if first is None:
            first = s
        if best is None or s < best[2]:
            best = (r, sd, s)
        if s == 0:
            break
    return best[0], best[1], best[2], first, tries


class Prepared:
    """r101: 前もって作った声の置き場。(声の様子, 文) ごとに、聞き取りの違いがいちばん少ない声を 1 つ持つ。
    合わせて max_bytes を超えたら、古く入れたものから捨てる。
    r105: dir があれば、1 つずつファイル（0600、置き場は 0700）にも書き、立ち上げのときに読み直す。tag（声の作り方の
    指紋）が違うファイルは、今の声と合わないので消す。試した seed も取っておき、同じ seed では作り直さない。"""

    MAGIC = b"IRPV"

    def __init__(self, max_bytes: int = 400 * 1024 * 1024, dir: str | None = None, tag: str = "", log=None):
        self.max_bytes = max_bytes
        self.items: dict = {}  # key -> [pcm(bytes, int16), rate, diff, tries, seeds(set)]
        self.dir = dir or None
        self.tag = tag
        self.log = log or (lambda m: None)
        if self.dir:
            self._load()

    def get(self, caption, text):
        return self.items.get((caption or "", text))

    def done(self, caption, text) -> bool:
        it = self.get(caption, text)
        return it is not None and it[2] == 0

    def tried(self, caption, text, seed) -> bool:
        it = self.get(caption, text)
        return it is not None and seed is not None and int(seed) in it[4]

    def offer(self, caption, text, pcm: bytes, rate: int, diff: int, seed=None) -> bool:
        """取っておく。前より良ければ置き換えて True"""
        key = (caption or "", text)
        it = self.items.get(key)
        kept = True
        if it is not None:
            it[3] += 1
            if seed is not None:
                it[4].add(int(seed))
            if diff >= it[2]:
                kept = False
            else:
                it[0], it[1], it[2] = pcm, rate, diff
        else:
            self.items[key] = [pcm, rate, diff, 1, {int(seed)} if seed is not None else set()]
        self._save(key)
        while sum(len(v[0]) for v in self.items.values()) > self.max_bytes and len(self.items) > 1:
            old = next(iter(self.items))
            self.items.pop(old)
            self._unlink(old)
        return kept

    # r105: ファイルの置き場
    def _path(self, key):
        import hashlib

        h = hashlib.sha256((self.tag + "\0" + key[0] + "\0" + key[1]).encode()).hexdigest()[:32]
        return os.path.join(self.dir, h + ".pv")

    def _save(self, key):
        if not self.dir:
            return
        import json
        import struct

        it = self.items[key]
        head = json.dumps(
            {"tag": self.tag, "caption": key[0], "text": key[1], "rate": it[1], "diff": it[2], "tries": it[3], "seeds": sorted(it[4])},
            ensure_ascii=False,
        ).encode()
        path = self._path(key)
        tmp = path + ".tmp"
        try:
            fd = os.open(tmp, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600)
            with os.fdopen(fd, "wb") as f:
                f.write(self.MAGIC + struct.pack("<I", len(head)) + head + it[0])
            os.replace(tmp, path)
        except OSError as exc:
            self.log(f"prepared: cannot write ({type(exc).__name__})")

    def _unlink(self, key):
        if self.dir:
            try:
                os.unlink(self._path(key))
            except OSError:
                pass

    def _load(self):
        import json
        import struct

        try:
            os.makedirs(self.dir, mode=0o700, exist_ok=True)
            names = [n for n in os.listdir(self.dir) if n.endswith(".pv") or n.endswith(".pv.tmp")]
        except OSError as exc:
            self.log(f"prepared: cannot open the folder ({type(exc).__name__}); memory only")
            self.dir = None
            return
        files = []
        for n in names:
            p = os.path.join(self.dir, n)
            if n.endswith(".tmp"):
                try:
                    os.unlink(p)
                except OSError:
                    pass
                continue
            try:
                files.append((os.path.getmtime(p), p))
            except OSError:
                pass
        loaded = dropped = 0
        for _, p in sorted(files):
            try:
                with open(p, "rb") as f:
                    b = f.read()
                if b[:4] != self.MAGIC:
                    raise ValueError("magic")
                (n,) = struct.unpack("<I", b[4:8])
                h = json.loads(b[8 : 8 + n].decode())
                pcm = b[8 + n :]
                if h.get("tag") != self.tag or len(pcm) % 2:
                    raise ValueError("tag")
                key = (h["caption"], h["text"])
                if self._path(key) != p:
                    raise ValueError("name")
                self.items[key] = [pcm, int(h["rate"]), int(h["diff"]), int(h["tries"]), set(int(x) for x in h.get("seeds", []))]
                loaded += 1
            except (OSError, ValueError, KeyError, TypeError):
                dropped += 1
                try:
                    os.unlink(p)
                except OSError:
                    pass
        while sum(len(v[0]) for v in self.items.values()) > self.max_bytes and len(self.items) > 1:
            old = next(iter(self.items))
            self.items.pop(old)
            self._unlink(old)
            dropped += 1
        self.log(
            f"prepared: {loaded} voice(s) read back from the folder ({sum(len(v[0]) for v in self.items.values()) / 1e6:.0f} MB), "
            f"{dropped} dropped (other voice settings or broken)"
        )
