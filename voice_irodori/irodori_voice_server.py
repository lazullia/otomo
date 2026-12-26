"""desk-companion r10・r11: Irodori-TTS を常駐させ、標準入力の 1 行 1 件の頼みに声を返す小さな仲立ち。

- 頼み（標準入力、1 行の JSON）: {"text": "...", "caption": "...", "seed": 0, "num_steps": null, "est_duration": false}
  r18: "num_steps"（整数。null はモデルの既定 4）と "est_duration"（true なら長さの予測を飛ばし、字から見積もった秒数
  `ref_audio.est_seconds` で作る。短い区切りだけ。長い区切りは予測を使う）を頼みごとに選べる。companion は返事の最初の
  区切りと、話し始めのときの温め（"うん。"・num_steps 1。声は捨てる）に使う（README §1）。
- r165（既定オフ。手元の比べ用）: IRODORI_SPEED_PATCH（speed_patch.py のパス）で、読み込んだ後のモデルに summerAIO の
  speed_patch を当てる。組は IRODORI_SPEED_RECIPE（B が既定: fold_codec・rope・fuse・DiT bf16・codec bf16。
  Irodori-TTS-v4.1-Small-LUNA の組。A: snake・fold_codec・rope・fuse・DiT bf16。SUN の組）。IRODORI_CODEC_DTYPE（fp32 か bf16。空なら組のまま）で
  codec の精度だけ上書きする（既定オフ。B の codec を fp32 に戻すときに使う）。IRODORI_DEFAULT_NUM_STEPS（整数）で、
  頼みの num_steps が null のときの段数を替える（空ならモデルの既定。MF は 4。温めの num_steps 1 など、頼みにあるときはそのまま）。
  ODE を fp32 に保つ src の手当て（cpu_bf16_ode_fp32.patch）は、irodori_tts の写しにだけ当て、PYTHONPATH をその写しに向ける
  （常駐の irodori/src には当てない）。手順は eval/irodori-luna/README.md。
- 返事（標準出力、2 進）: b"IRDA" + u32le 標本化周波数 + u32le 標本数 + i16le の標本。失敗は 標本数 0。
- 準備ができたら b"IRDR" を 1 度だけ出す。記録は標準誤差へ。
- 声はメモリの中だけ（ファイルに書かない）。caption で声の様子を指定する。
- r15（オーナー 2026-11-03 20:49「自己参照を標準にしてください」）: 既定で自己参照を使う（下の IRODORI_SELF_REF）。
  IRODORI_SELF_REF=0 で r14 までの「参照なし（--no-ref と同じ）」。companion（旧 r5）は IRODORI_REF_MODE と IRODORI_CAPTION を子に渡す。
- Irodori-TTS（https://github.com/Aratako/Irodori-TTS 、MIT）の InferenceRuntime をそのまま呼ぶ。
  その仕組みどおり、SilentCipher が使えれば透かしが入る（ここでは切らない。オーナー 2026-11-03 17:38 回答: 入っていてよい）。
- r14（聴き比べ用。既定は今までどおり）: 環境変数 IRODORI_SEED（整数、または none で毎回ちがう seed）と
  IRODORI_SELF_REF（r15 から既定は 1。立ち上げのときに caption だけ・seed 0 で決まった 2 文を作り、その声をメモリの中で
  符号化して参照にする。第三者の声は使わない。ファイルに書かない）。どちらも voice_variance.py の測定と同じ形。
  自己参照を作る caption は IRODORI_CAPTION（companion が頼みと同じ caption を渡す。r14 の仲立ちはこれが空のまま
  caption なしで作っていた。r15 で直した）。
- r15（聴き比べ用。既定は今までどおり）: 環境変数 IRODORI_REF_WAV（参照の声のファイル。読むだけ）と
  IRODORI_REF_CUT（使う区間の秒「始め,終わり」、例 "0,5"）。立ち上げのときにメモリの中で潜在にして参照にする
  （切った声も潜在もファイルに書かない）。IRODORI_REF_CAPTION=none で caption を外す（参照の声だけで話す）。
  IRODORI_SELF_REF と一緒には使えない（IRODORI_REF_WAV を優先）。
- r16（オーナー 2026-11-03 21:55「自己参照よりはサンプルに寄せる方向性で、実際に使う時にも使えるように進めてほしい」）:
  既定はサンプルの声を参照にする（IRODORI_REF_MODE=sample）。参照のファイルは IRODORI_REF_FILES（改行で区切った
  「パス[@始め,終わり]」）か、IRODORI_REF_DIR の置き場（refs.txt があればその並び、無ければ音のファイルを名前の順）。
  読み込み・つなぎ・間を詰める・長さの決まりは ref_audio.build_reference（mp3 もメモリの中で読む）。無い・空・壊れている
  ファイルは 1 行の記録を出して飛ばし、使える合計が 5 秒未満なら「reference fallback: …」を 1 行出して自己参照に戻す（落とさない）。
  IRODORI_REF_MODE=self で自己参照、none で参照なし。IRODORI_REF_TRIM=0 で間を詰めない、IRODORI_SHORT_CAP=0 で短い文の長さの
  上限を外す、IRODORI_REF_MAX_SECONDS で合計の上限（既定 40 秒）。IRODORI_SPK_CHECK=1 で返事のたびに参照との話者の近さを記録に出す。
- r11: 親の処理が居なくなったら（親の番号が変わったら）自分で終わる見張りを置く。標準入力が閉じたら終わる。
  返事を書けない（パイプが切れた）ときも終わる。記録に今のメモリ（psutil があれば常駐の大きさ）と通し番号を出す。
"""
from __future__ import annotations

import json
import os
import re
import struct
import sys
import threading
import time

import torch

from irodori_tts.inference_runtime import (
    InferenceRuntime,
    RuntimeKey,
    SamplingRequest,
    download_hf_checkpoint,
)


def log(msg: str) -> None:
    print(f"[irodori-voice] {msg}", file=sys.stderr, flush=True)


def rss_mb() -> float:
    try:
        import resource

        r = resource.getrusage(resource.RUSAGE_SELF).ru_maxrss
        return r / (1024 * 1024) if sys.platform == "darwin" else r / 1024
    except Exception:
        return -1.0


def cur_rss_mb() -> float:
    try:
        import psutil

        return psutil.Process().memory_info().rss / 2**20
    except Exception:
        return -1.0


def watch_parent(interval: float = 1.0) -> None:
    """親が居なくなったら（親の番号が変わったら）すぐ終わる（子が残らないように）。"""
    first = os.getppid()

    def run() -> None:
        while True:
            time.sleep(interval)
            if os.getppid() != first:
                log(f"parent {first} is gone; exiting")
                os._exit(0)

    threading.Thread(target=run, name="watch-parent", daemon=True).start()


def gpu_mb() -> str:
    try:
        if torch.backends.mps.is_available():
            return f" mps_alloc={torch.mps.current_allocated_memory() / 2**20:.0f} MB mps_driver={torch.mps.driver_allocated_memory() / 2**20:.0f} MB"
    except Exception:
        pass
    return ""



class MpsTrim:
    """2026-11-11: MPS の取り置き（使っていないのに手放さないメモリ）を返す。
    一日動かすと、使っている 3.8 GB に対して取り置きが 14.7 GB まで増え（32 GB の Mac）、LLM の重みと
    声の作り手自身がメモリから外れて遅くなっていた（朝の一言の声の出始めまで 35 秒・知らせの言い方の時間切れ）。
    返事を書いた後、取り置きが「前に返した後に残った量」より IRODORI_MPS_TRIM_MB（既定 1024、0 でしない）多ければ
    empty_cache（立ち上げ直後の 2 GB ほどは返しても残るので、そこからの増えだけを見る）。"""

    def __init__(self) -> None:
        try:
            self.limit = float(os.environ.get("IRODORI_MPS_TRIM_MB", "1024"))
        except ValueError:
            self.limit = 1024.0
        self.on = self.limit > 0 and torch.backends.mps.is_available()
        self.count = 0
        self.floor = 0.0  # 前に返した後に残った取り置き（MB）

    def after_request(self) -> None:
        if not self.on:
            return
        try:
            slack = (torch.mps.driver_allocated_memory() - torch.mps.current_allocated_memory()) / 2**20
            if slack <= self.floor + self.limit:
                return
            torch.mps.empty_cache()
            self.floor = (torch.mps.driver_allocated_memory() - torch.mps.current_allocated_memory()) / 2**20
            self.count += 1
            if self.count <= 3 or self.count % 20 == 0:
                log(f"mps trim #{self.count}: slack {slack:.0f} MB -> {self.floor:.0f} MB{gpu_mb()}")
        except Exception as exc:  # noqa: BLE001
            self.on = False
            log(f"mps trim off ({exc!r})")


def ref_mode_from_env() -> str:
    """参照の形: sample（既定。サンプルの声）・self（自己参照）・none（参照なし）。
    companion は IRODORI_REF_MODE を渡す。無いときは r15 までの変数から決める（IRODORI_REF_WAV → sample、IRODORI_SELF_REF=0 → none、
    IRODORI_SELF_REF=1 → self、何も無ければ sample）。"""
    m = os.environ.get("IRODORI_REF_MODE", "").strip().lower()
    if m in ("sample", "self", "none"):
        return m
    if os.environ.get("IRODORI_REF_WAV", "").strip():
        return "sample"
    sr = os.environ.get("IRODORI_SELF_REF", "").strip()
    if sr == "0":
        return "none"
    if sr == "1":
        return "self"
    return "sample"


def ref_items_from_env() -> list:
    """参照のファイルの並び: IRODORI_REF_FILES（改行で区切った「パス[@始め,終わり]」）→ IRODORI_REF_WAV（＋IRODORI_REF_CUT）→
    IRODORI_REF_DIR の置き場（refs.txt か、音のファイルを名前の順）。"""
    import ref_audio

    files = [x for x in os.environ.get("IRODORI_REF_FILES", "").split("\n") if x.strip()]
    if files:
        return ref_audio.parse_specs(files)
    wav = os.environ.get("IRODORI_REF_WAV", "").strip()
    if wav:
        return [(wav, os.environ.get("IRODORI_REF_CUT") or None)]
    d = os.environ.get("IRODORI_REF_DIR", "").strip()
    return ref_audio.list_refs(d) if d else []


class SpkCheck:
    """IRODORI_SPK_CHECK=1 のとき、作った声と参照の声の話者の近さ（ECAPA のコサイン。r15 と同じ指標）を記録に出す。
    SpeechBrain が無ければ何もしない。声はメモリの中だけ。"""

    def __init__(self, ref_wave):
        import numpy as np
        from scipy.signal import resample_poly
        from speechbrain.inference.speaker import EncoderClassifier

        self.np, self.rp = np, resample_poly
        self.enc = EncoderClassifier.from_hparams(
            source="speechbrain/spkrec-ecapa-voxceleb",
            savedir=os.environ.get("IRODORI_SPK_DIR", os.path.join(os.environ.get("HF_HOME", "."), "spk-ecapa")),
            run_opts={"device": "cpu"},
        )
        self.ref = self.emb(ref_wave, 48000)
        log("speaker check on (ECAPA, cos to the reference after each answer)")

    def emb(self, x, sr):
        y = self.rp(self.np.asarray(x, dtype=self.np.float64), 1, sr // 16000).astype(self.np.float32)
        with torch.no_grad():
            e = self.enc.encode_batch(torch.from_numpy(y).unsqueeze(0)).reshape(-1)
        return e / e.norm()

    def cos(self, x, sr):
        return float(self.emb(x, sr) @ self.ref)


def said(text: str) -> str:
    """r25: 記録に出す文。IRODORI_LOG_TEXT=1（companion の --log-text）のときだけ文、そうでなければ字数だけ。"""
    if os.environ.get("IRODORI_LOG_TEXT") == "1":
        return f"text={text!r}"
    return f"chars={len(text)}"


def duration_args(text: str, short_cap: bool, est: bool, long_cap: bool = False) -> dict:
    """長さの指定。est なら字から見積もった秒数（長さの予測を飛ばす）。そうでなければ上限だけ（r16・末尾対策の long_cap）。"""
    import ref_audio

    pad = float(os.environ.get("IRODORI_SHORT_PAD_MS", "0") or 0) / 1000.0  # r25: companion の --short-pad
    if est and (sec := ref_audio.est_seconds(text)):
        return {"seconds": sec + pad}
    if long_cap:
        cap = ref_audio.long_cap_seconds(text)
    elif short_cap:
        cap = ref_audio.short_cap_seconds(text)
    else:
        cap = None
    scale = float(os.environ.get("IRODORI_DURATION_SCALE", "1") or 1)  # r25: companion の --duration-scale（予測の長さに掛ける）
    d = {"max_seconds": cap + pad} if cap else {}
    if scale != 1.0:
        d["duration_scale"] = scale
    return d


def end_bang(text: str) -> str:
    """夜間 B: 文の終わり（後ろの空白を除く）が「。」か「、」なら「！」にする。それ以外はそのまま。"""
    t = text.rstrip()
    if t and t[-1] in "。、":
        return t[:-1] + "！"
    return text


_SENT_GAP_SPLIT_RE = re.compile(r"[^。？！?!]+[。？！?!]+[」』）\)\"']*")


def split_sentences_for_gap(text: str) -> list[str]:
    """#65: 文の途中に「。」「？」「！」がある文を文ごとに分ける。1文だけのときは元の文のまま [text] を返す。"""
    s = text.strip()
    if not s:
        return []
    parts: list[str] = []
    pos = 0
    for m in _SENT_GAP_SPLIT_RE.finditer(s):
        seg = m.group(0).strip()
        if seg:
            parts.append(seg)
        pos = m.end()
    rem = s[pos:].strip()
    if rem:
        if parts and all(ch in "」』）)\"'。？！?!、…・ " for ch in rem):
            parts[-1] += rem
        else:
            parts.append(rem)
    return parts if len(parts) > 1 else [s]


def concat_with_gap(chunks: list, rate: int, gap_ms: int):
    """#65: 文ごとの波形を gap_ms の無音を挟んでつなぐ。1本だけのときはそのまま返す（オフ時とビット単位で同一）。"""
    if len(chunks) <= 1 or gap_ms <= 0:
        return chunks[0] if chunks else torch.zeros(0, dtype=torch.float32)
    gap_n = int(round(int(rate) * int(gap_ms) / 1000.0))
    if gap_n <= 0:
        return torch.cat(chunks, dim=0)
    out = []
    silence = torch.zeros(gap_n, dtype=chunks[0].dtype)
    for i, c in enumerate(chunks):
        if i > 0:
            out.append(silence)
        out.append(c)
    return torch.cat(out, dim=0)


def tail_cut(audio, rate: int, thr_db: float = -30.0) -> bool:
    """r33: 最後の 10ms の大きさ（dBFS）が thr_db を超えていれば「切れ」（声の途中で止まった）とみる。"""
    k = max(1, int(rate) // 100)
    x = [float(v) for v in audio[-k:]]
    if not x:
        return False
    r = (sum(v * v for v in x) / len(x)) ** 0.5
    return r > 0 and 20.0 * __import__("math").log10(r) > thr_db


def default_num_steps_from_env() -> int | None:
    """r165: IRODORI_DEFAULT_NUM_STEPS（整数）。頼みの num_steps が null のときだけ使う（既定は空 = モデルの既定。MF は 4、RF は 40）。
    温め（num_steps 1）など、頼みに num_steps があるときはそのまま。"""
    v = os.environ.get("IRODORI_DEFAULT_NUM_STEPS", "").strip()
    if not v:
        return None
    n = int(v)
    if n <= 0:
        raise ValueError(f"IRODORI_DEFAULT_NUM_STEPS must be > 0, got {v!r}")
    return n


def req_num_steps(req: dict, default_steps: int | None) -> int | None:
    """r165: 頼みの num_steps。null（無い）ときだけ IRODORI_DEFAULT_NUM_STEPS に替える"""
    n = req.get("num_steps")
    return default_steps if n is None else n


# r165: speed_patch.py の組（summerAIO の synthesize.py の RECIPES と同じ）。svd・int8 は使わない。
# B は Irodori-TTS-v4.1-Small-LUNA（MeanFlow、段数はモデルの既定 4）、A は Irodori-TTS-v4.1-Small-SUN（RF、24 段で使う）
SPEED_RECIPES = {
    "A": dict(snake=True, fold_codec=True, rope=True, fuse=True, model_dtype="bf16"),
    "B": dict(fold_codec=True, rope=True, fuse=True, model_dtype="bf16", codec_dtype="bf16"),
}


def codec_dtype_from_env() -> str | None:
    """r165: IRODORI_CODEC_DTYPE（fp32 か bf16）。空なら組のまま（B は bf16、A は speed_patch の既定 fp32）。"""
    v = os.environ.get("IRODORI_CODEC_DTYPE", "").strip().lower()
    if not v:
        return None
    if v not in ("fp32", "bf16"):
        raise ValueError(f"IRODORI_CODEC_DTYPE must be fp32 or bf16, got {v!r}")
    return v


def speed_recipe_from_env() -> tuple[str, dict]:
    """r165: IRODORI_SPEED_RECIPE（A か B。空なら B）。IRODORI_CODEC_DTYPE があれば codec_dtype だけ上書き（空なら組のまま）。"""
    name = os.environ.get("IRODORI_SPEED_RECIPE", "").strip().upper() or "B"
    if name not in SPEED_RECIPES:
        raise ValueError(f"IRODORI_SPEED_RECIPE must be one of {sorted(SPEED_RECIPES)}, got {name!r}")
    opts = dict(SPEED_RECIPES[name])
    dtype = codec_dtype_from_env()
    if dtype is not None:
        opts["codec_dtype"] = dtype
    return name, opts


def apply_speed_patch(runtime, path: str, opts: dict) -> dict:
    """r165: IRODORI_SPEED_PATCH（speed_patch.py のパス）を読み、読み込んだ後の runtime に組を当てる（メモリの中だけ）。
    置き場を sys.path に足さない（同じ置き場の別のファイルを読まない）。ODE を fp32 に保つには、irodori_tts の写しに
    cpu_bf16_ode_fp32.patch を当て、PYTHONPATH をその写しに向ける（常駐の irodori_tts には当てない）。"""
    import importlib.util

    if not os.path.isfile(path):
        raise FileNotFoundError(f"IRODORI_SPEED_PATCH not found: {path!r}")
    spec = importlib.util.spec_from_file_location("irodori_speed_patch", path)
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    info = mod.apply(runtime, **opts) or {}
    import irodori_tts.meanflow as mf
    import irodori_tts.rf as rf

    marks = []
    for m in (rf, mf):
        with open(m.__file__, encoding="utf-8") as f:
            marks.append("team_speed" in f.read())
    info["ode_fp32"] = all(marks)
    return info


def tail_clean_mode_from_env() -> str:
    """末尾の「言葉にならない言葉」対策のモード: off（既定）・wave（波形のみ）・asr（怪しい時だけ Haas 時刻カット）・asr-always（毎回 Haas 時刻カット）。"""
    v = os.environ.get("IRODORI_TAIL_CLEAN", "").strip().lower()
    if v in ("", "0", "off"):
        return "off"
    if v in ("wave", "asr", "asr-always"):
        return v
    raise ValueError(f"IRODORI_TAIL_CLEAN must be off, wave, asr, or asr-always, got {v!r}")


def voice_tag(ckpt, mode, drop_caption, seed_override) -> str:
    """r105: 前もって作った声の指紋。モデル・参照の声（ファイルの名前・大きさ・時刻）・声に渡す文の変え方が同じときだけ同じになる"""
    import hashlib

    refs = []
    if mode == "sample":
        for it in ref_items_from_env():
            path = it[0] if isinstance(it, (list, tuple)) else it
            # 置き場所を移して（リンク越しに）読んでも同じ指紋になるよう、本当の置き場所で数える（2026-11-11）
            real = os.path.realpath(path)
            it = [real, *it[1:]] if isinstance(it, (list, tuple)) else real
            try:
                st = os.stat(path)
                refs.append([it, st.st_size, int(st.st_mtime)])
            except OSError:
                refs.append([it])
    keys = ("IRODORI_REF_MAX_SECONDS", "IRODORI_REF_TRIM", "IRODORI_SHORT_CAP", "IRODORI_END_BANG", "IRODORI_MELT_PUNCT",
            "IRODORI_MELT_MAXCHARS", "IRODORI_DURATION_SCALE", "IRODORI_SHORT_PAD_MS")
    parts = [ckpt, mode, drop_caption, seed_override, refs, [os.environ.get(k, "") for k in keys]]
    # r165: speed_patch・段数を替えたときだけ指紋に足す（空なら今までと同じ指紋。取っておいた声はそのまま使える）
    extra = {k: os.environ.get(k, "").strip() for k in ("IRODORI_SPEED_PATCH", "IRODORI_DEFAULT_NUM_STEPS")}
    tc = os.environ.get("IRODORI_TAIL_CLEAN", "").strip().lower()
    tr = os.environ.get("IRODORI_TAIL_RETRY", "").strip()
    re_path = os.environ.get("IRODORI_REF_EMBED", "").strip()
    if any(extra.values()) or tc not in ("", "0", "off") or tr == "1" or re_path:
        if extra["IRODORI_SPEED_PATCH"]:
            extra["IRODORI_SPEED_RECIPE"] = speed_recipe_from_env()[0]
            dtype = codec_dtype_from_env()
            if dtype is not None:
                extra["IRODORI_CODEC_DTYPE"] = dtype
        if tc not in ("", "0", "off"):
            extra["IRODORI_TAIL_CLEAN"] = tc
        if tr == "1":
            extra["IRODORI_TAIL_RETRY"] = "1"
        if re_path:
            real_re = os.path.realpath(re_path)
            try:
                st = os.stat(re_path)
                extra["IRODORI_REF_EMBED"] = [real_re, st.st_size, int(st.st_mtime)]
            except OSError:
                extra["IRODORI_REF_EMBED"] = real_re
        parts.append(extra)
    src = json.dumps(parts, ensure_ascii=False, default=str)
    return hashlib.sha256(src.encode()).hexdigest()[:16]


def main() -> int:
    bang_on_cut = os.environ.get("IRODORI_END_BANG_ON_CUT", "0").strip() == "1"
    end_bang_on = os.environ.get("IRODORI_END_BANG", "0").strip() == "1"
    tail_clean_mode = tail_clean_mode_from_env()
    tail_retry_on = os.environ.get("IRODORI_TAIL_RETRY", "0").strip() == "1"
    ckpt = os.environ.get("IRODORI_CHECKPOINT", "Aratako/Irodori-TTS-v4.1-Small-MF")
    device = os.environ.get("IRODORI_DEVICE", "cpu")
    codec_device = os.environ.get("IRODORI_CODEC_DEVICE", device)
    default_caption = os.environ.get("IRODORI_CAPTION", "")
    threads = os.environ.get("IRODORI_THREADS")
    if threads:
        torch.set_num_threads(int(threads))
    # 標準出力は返事の 2 進だけに使う。読み込み中などに他から出る文字は標準誤差へ回す。
    out = os.fdopen(os.dup(1), "wb")
    os.dup2(2, 1)
    sys.stdout = sys.stderr
    watch_parent()
    t0 = time.perf_counter()
    # r26: 手元の .safetensors のパスならそのまま使う（試作の比べ用。既定は Hugging Face の名前）
    path = ckpt if ckpt.endswith(".safetensors") and os.path.isfile(ckpt) else download_hf_checkpoint(ckpt)
    runtime = InferenceRuntime.from_key(
        RuntimeKey(checkpoint=path, model_device=device, codec_device=codec_device)
    )
    log(
        f"loaded {ckpt} device={device} codec={codec_device} in {(time.perf_counter() - t0) * 1000:.0f} ms "
        f"watermark={runtime.watermarker.ready} rss={cur_rss_mb():.0f} MB maxrss={rss_mb():.0f} MB{gpu_mb()} pid={os.getpid()}"
    )
    # r165: 既定はどちらも空（今までどおり: speed_patch なし・モデルの既定の num_steps）
    default_steps = default_num_steps_from_env()
    speed = os.environ.get("IRODORI_SPEED_PATCH", "").strip()
    if speed:
        t_sp = time.perf_counter()
        recipe, opts = speed_recipe_from_env()
        info = apply_speed_patch(runtime, speed, opts)
        log(
            f"speed patch recipe {recipe} {opts} {info} in {(time.perf_counter() - t_sp) * 1000:.0f} ms "
            f"rss={cur_rss_mb():.0f} MB{gpu_mb()}"
        )
    if default_steps is not None:
        log(f"default num_steps={default_steps} (num_steps in a request, e.g. the 1-step warm ping, is kept)")
    seed_env = os.environ.get("IRODORI_SEED", "").strip().lower()
    seed_override = None if seed_env in ("", "0") else ("none" if seed_env == "none" else int(seed_env))
    ref = None
    ref_embed_path = os.environ.get("IRODORI_REF_EMBED", "").strip() or None
    if ref_embed_path and not os.path.isfile(ref_embed_path):
        log(f"ref embed not found: {ref_embed_path!r}; falling back to normal reference mode")
        ref_embed_path = None
    sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
    import ref_audio

    mem: dict[str, torch.Tensor] = {}
    ref_audio.install_mem_loader(mem)
    drop_caption = os.environ.get("IRODORI_REF_CAPTION", "").strip().lower() == "none"
    mode = ref_mode_from_env()
    ref_wave = None  # 話者の近さの確かめ（IRODORI_SPK_CHECK=1）に使う参照の声（メモリの中だけ）
    short_cap = False
    if ref_embed_path is not None:
        short_cap = os.environ.get("IRODORI_SHORT_CAP", "1").strip() != "0"
        log(f"speaker inversion embed ready: {os.path.basename(ref_embed_path)} short_cap={short_cap}" + (" caption off" if drop_caption else ""))
        # 話者近さチェック（IRODORI_SPK_CHECK=1）用に参照波形があれば読む（生成自体は ref_embed を使う）
        if os.environ.get("IRODORI_SPK_CHECK") == "1":
            try:
                y, _ = ref_audio.build_reference(
                    ref_items_from_env(),
                    max_seconds=float(os.environ.get("IRODORI_REF_MAX_SECONDS", ref_audio.MAX_SECONDS)),
                    trim=os.environ.get("IRODORI_REF_TRIM", "1").strip() != "0",
                    log=log,
                )
                ref_wave = y
            except Exception:  # noqa: BLE001
                ref_wave = None
    elif mode == "sample":
        t_ref = time.perf_counter()
        items = ref_items_from_env()
        try:
            y, rep = ref_audio.build_reference(
                items,
                max_seconds=float(os.environ.get("IRODORI_REF_MAX_SECONDS", ref_audio.MAX_SECONDS)),
                trim=os.environ.get("IRODORI_REF_TRIM", "1").strip() != "0",
                log=log,
            )
        except Exception as exc:  # noqa: BLE001  読み込みのどんな失敗でも落とさず自己参照へ戻す
            y, rep = None, {"reason": f"読み込みの失敗 {type(exc).__name__}"}
        if y is None:
            log(f"reference fallback: {rep.get('reason')} -> self reference (dir={os.environ.get('IRODORI_REF_DIR', '')!r}, files={len(items)})")
            mode = "self"
        else:
            mem["mem:ref"] = ref_audio.encode(runtime, torch.from_numpy(y).unsqueeze(0), ref_audio.SR)
            ref = "mem:ref"
            ref_wave = y if os.environ.get("IRODORI_SPK_CHECK") == "1" else None
            short_cap = os.environ.get("IRODORI_SHORT_CAP", "1").strip() != "0"
            log(
                f"reference ready ({rep['seconds']:.2f} s from {len(rep['files'])} file(s) {[f[0] for f in rep['files']]}, raw {rep['raw_seconds']:.2f} s, "
                f"voiced {rep['voiced_s']:.1f} s, trim={rep['trim']}, cut_at_max={rep['cut_at_max']} -> {mem['mem:ref'].shape[0]} latent steps, in memory) "
                f"in {(time.perf_counter() - t_ref) * 1000:.0f} ms short_cap={short_cap}" + (" caption off" if drop_caption else "")
            )
            del y
    if ref_embed_path is None and mode == "self":
        t_self = time.perf_counter()
        parts = []
        sr = 48000
        for t in ("今日はいい天気なので、少し散歩に行こうかな。", "無理をしないで、温かい飲み物でも飲みながら、今夜はゆっくり休んでね。"):
            r = runtime.synthesize(
                SamplingRequest(text=t, caption=default_caption or None, no_ref=True, seed=0, num_steps=default_steps), log_fn=None
            )
            parts.append(r.audio.detach().float().reshape(1, -1).cpu())
            sr = r.sample_rate
        wav = torch.cat(parts, dim=1)
        lat = runtime.codec.encode_waveform(wav.unsqueeze(0), sample_rate=int(sr), normalize_db=-16.0, ensure_max=True).cpu()
        mem["mem:self"] = lat[0]
        ref = "mem:self"
        secs = wav.shape[1] / sr
        if os.environ.get("IRODORI_SPK_CHECK") == "1":
            ref_wave = wav[0].numpy()
        del parts, wav
        log(
            f"self reference ready ({lat.shape[1]} latent steps, {secs:.2f} s, from caption-only seed-0 voice, "
            f"caption={(default_caption or None)!r}, in memory) in {(time.perf_counter() - t_self) * 1000:.0f} ms"
        )
    elif ref_embed_path is None and mode == "none":
        log("reference off (IRODORI_REF_MODE=none): no reference, caption only")
    spk = None
    if os.environ.get("IRODORI_SPK_CHECK") == "1" and ref_wave is not None:
        try:
            spk = SpkCheck(ref_wave)
        except Exception as exc:  # noqa: BLE001
            log(f"speaker check unavailable: {type(exc).__name__}")
    if seed_override is not None:
        log(f"seed override: {seed_override}")
    try:
        out.write(b"IRDR")
        out.flush()
    except (BrokenPipeError, OSError) as exc:
        log(f"cannot answer ({exc!r}); exiting")
        return 1
    import melt_pick  # r26
    import asr_pick  # r101
    import tail_clean

    # r105: 前もって作った声の置き場（IRODORI_PREPARED_DIR があればファイルにも）。声の作り方が変わったら合わないので、指紋を付ける
    prepared = asr_pick.Prepared(dir=os.environ.get("IRODORI_PREPARED_DIR", "").strip() or None, tag=voice_tag(ckpt, mode, drop_caption, seed_override), log=log)

    melt_k = int(os.environ.get("IRODORI_MELT_PICK", "1") or 1)
    melt_retry = os.environ.get("IRODORI_MELT_RETRY") == "1"
    melt_max = int(os.environ.get("IRODORI_MELT_MAXCHARS", "12") or 12)
    melt_punct = os.environ.get("IRODORI_MELT_PUNCT") == "1"
    melt_thr = float(os.environ.get("IRODORI_MELT_THR", "0.324") or 0.324)
    if (melt_k > 1 or melt_retry) and spk is None:
        log("melt pick off: speaker check unavailable (IRODORI_SPK_CHECK=1 と参照の声が要る)")
    long_cap_env = os.environ.get("IRODORI_LONG_CAP", "").strip()
    long_cap = (long_cap_env == "1") or (long_cap_env != "0" and tail_clean_mode != "off")
    try:
        sent_gap_ms = max(0, int(os.environ.get("IRODORI_SENT_GAP_MS", "0") or 0))
    except ValueError:
        sent_gap_ms = 0
    if tail_clean_mode != "off" or tail_retry_on or long_cap:
        log(f"tail clean: mode={tail_clean_mode} retry={tail_retry_on} long_cap={long_cap}")
    if sent_gap_ms > 0:
        log(f"sent gap: {sent_gap_ms} ms (splits multi-sentence inputs at 。/？/！)")

    def apply_tail_clean(audio_t, rate: int, orig_text: str, *, haas_override=None):
        """末尾の「言葉にならない言葉」を波形（＋設定に応じて Haas トークン時刻）で切除する。"""
        if tail_clean_mode == "off":
            return audio_t, {"trimmed": False, "trimmed_ms": 0, "still_cut": tail_cut(audio_t, rate), "suspect": False}, None
        cleaned, cinfo = tail_clean.clean_tail(audio_t.numpy(), rate, orig_text)
        ainfo = None
        want_asr = tail_clean_mode == "asr-always" or (tail_clean_mode == "asr" and cinfo["suspect"])
        if want_asr:
            h = haas_override if haas_override is not None else asr_pick.get(log)
            if h is not None:
                try:
                    _, toks = h.transcribe_tokens(cleaned, rate)
                    cleaned, ainfo = tail_clean.asr_trim_tail(
                        cleaned, rate, orig_text, toks, key_fn=asr_pick.key_for
                    )
                except Exception as exc:  # noqa: BLE001
                    log(f"tail clean asr failed: {exc!r}")
        cinfo["still_cut"] = tail_clean.tail_is_cut(cleaned, rate)
        return torch.from_numpy(cleaned), cinfo, ainfo

    count = 0
    trim = MpsTrim()
    for line in sys.stdin:
        line = line.strip()
        if not line:
            continue
        try:
            req = json.loads(line)
            text = str(req["text"])
            caption = req.get("caption", default_caption) or None
            if drop_caption and (ref is not None or ref_embed_path is not None):
                caption = None
            t1 = time.perf_counter()
            seed = None if seed_override == "none" else (seed_override if seed_override is not None else req.get("seed", 0))

            tts_text = melt_pick.swap_punct(text, melt_max) if melt_punct and req.get("num_steps") != 1 else text
            # 夜間 B: 声に渡す文だけ、終わりの「。」「、」を「！」に（--end-bang。既定オフ。画面と記録の文はそのまま）
            if end_bang_on and req.get("num_steps") != 1:
                tts_text = end_bang(tts_text)

            def gen(sd, text=tts_text, caption=caption):
                r = runtime.synthesize(
                    SamplingRequest(
                        text=text,
                        caption=caption,
                        no_ref=(ref is None and ref_embed_path is None),
                        ref_latent=None if ref_embed_path is not None else ref,
                        ref_embed=ref_embed_path,
                        seed=sd,
                        num_steps=req_num_steps(req, default_steps),
                        **duration_args(text, short_cap, bool(req.get("est_duration")), long_cap=long_cap),
                    ),
                    log_fn=None,
                )
                return r, r.audio.detach().float().reshape(-1).clamp(-1.0, 1.0)

            ping = req.get("num_steps") == 1
            picked = None
            cur_seed = seed
            sent_parts = split_sentences_for_gap(text) if (sent_gap_ms > 0 and not ping and not req.get("prerender")) else [text]
            use_sent_gap = len(sent_parts) > 1
            # r101: 前もって作る頼み（空いた時間）。1 つの seed で作り、聞き取りの違いを数えて、良ければ取っておく。返事は 0 標本
            if req.get("prerender"):
                haas = asr_pick.get(log)
                if haas is None or prepared.done(caption, text) or prepared.tried(caption, text, seed):
                    out.write(b"IRDA" + struct.pack("<II", 48000, 0))
                    out.flush()
                    continue
                res, audio = gen(seed)
                if tail_clean_mode != "off":
                    audio, _, _ = apply_tail_clean(audio, int(res.sample_rate), text, haas_override=haas)
                d = asr_pick.score(text, haas.transcribe(audio.numpy(), res.sample_rate))
                pcm = (audio * 32767.0).round().to(torch.int16).numpy().tobytes()
                kept = prepared.offer(caption, text, pcm, int(res.sample_rate), d, seed)
                it = prepared.get(caption, text)
                log(
                    f"prepare: seed {seed}, diff {d}, {'kept' if kept else 'not better'} (best {it[2]} of {it[3]}), "
                    f"{len(prepared.items)} kept, {sum(len(v[0]) for v in prepared.items.values()) / 1e6:.0f} MB, "
                    f"in {(time.perf_counter() - t1) * 1000:.0f} ms {said(text)}"
                )
                del pcm
                out.write(b"IRDA" + struct.pack("<II", 48000, 0))
                out.flush()
                continue
            # r101: 前もって作った声があれば、それを返す（おやすみモードの声の様子と文が同じときだけ当たる）
            it = prepared.get(caption, text)
            if it is not None:
                count += 1
                log(f"#{count} prepared voice: {len(it[0]) // 2 / it[1]:.2f} s, diff {it[2]} (best of {it[3]}) {said(text)}")
                out.write(b"IRDA" + struct.pack("<II", it[1], len(it[0]) // 2) + it[0])
                out.flush()
                continue
            asr_k = int(req.get("asr_pick") or 0)
            haas = asr_pick.get(log) if asr_k > 1 and not ping else None
            if haas is not None:
                # r101: おやすみモードの台本。seed を変えて作り、聞き取り直して文にいちばん近い声を使う（字の違いの数だけ記録）
                base = int(seed or 0)
                (res, audio), chosen, sc, first, tries = asr_pick.choose(
                    gen, text, [base + i for i in range(asr_k)],
                    lambda c: c[0].sample_rate, lambda c: c[1].numpy(), haas,
                )
                cur_seed = chosen
                log(f"asr pick: tries {tries}, chosen seed +{chosen - base}, diff {sc} (first {first}) in {(time.perf_counter() - t1) * 1000:.0f} ms {said(text)}")
            elif spk is not None and (melt_k > 1 or melt_retry) and melt_pick.applies(len(text), melt_max, ping):
                seeds = melt_pick.seeds_for(int(seed or 0), melt_k, melt_retry)
                (res, audio), sc, chosen, tries, first = melt_pick.choose(
                    gen, lambda c: spk.cos(c[1].numpy(), c[0].sample_rate), seeds, melt_retry, melt_thr
                )
                picked = sc
                cur_seed = chosen
                log(f"melt pick: tries {tries}, chosen seed +{chosen - int(seed or 0)}, cos {sc:.3f} (first {first:.3f}) in {(time.perf_counter() - t1) * 1000:.0f} ms {said(text)}")
            elif use_sent_gap:
                # #65: IRODORI_SENT_GAP_MS > 0 のとき、文ごとに分けて生成＋末尾掃除して無音 gap を挟む
                part_audios = []
                res = None
                for part_txt in sent_parts:
                    p_tts = melt_pick.swap_punct(part_txt, melt_max) if melt_punct else part_txt
                    if end_bang_on:
                        p_tts = end_bang(p_tts)
                    p_res, p_audio = gen(seed, text=p_tts)
                    if tail_clean_mode != "off":
                        p_audio, _, _ = apply_tail_clean(p_audio, int(p_res.sample_rate), part_txt)
                    part_audios.append(p_audio)
                    res = p_res
                audio = concat_with_gap(part_audios, int(res.sample_rate), sent_gap_ms)
                log(f"sent gap: {len(sent_parts)} parts + {sent_gap_ms} ms silence {said(text)}")
            else:
                res, audio = gen(seed)
            # 末尾の「言葉にならない言葉」クリーンアップ（波形＋設定に応じて Haas トークン時刻）
            cinfo = {"trimmed": False, "trimmed_ms": 0, "still_cut": False, "suspect": False}
            ainfo = None
            if not ping and not use_sent_gap and (tail_clean_mode != "off" or tail_retry_on):
                t_tc = time.perf_counter()
                audio, cinfo, ainfo = apply_tail_clean(audio, int(res.sample_rate), text)
                if cinfo["trimmed"] or (ainfo and ainfo["trimmed"]):
                    picked = None
                    log(
                        f"tail clean: wave=-{cinfo['trimmed_ms']}ms(isl={cinfo.get('islands_dropped', 0)},"
                        f"mur={int(bool(cinfo.get('murmur_trimmed')))}) "
                        f"asr=-{(ainfo or {}).get('cut_ms', 0)}ms({(ainfo or {}).get('reason', 'none')}) "
                        f"still_cut={cinfo['still_cut']} in {(time.perf_counter() - t_tc) * 1000:.0f} ms {said(text)}"
                    )
            # 語尾が急断したまま／ASR で語尾欠けのときは、語調を変えずに別 seed で 1 度だけ作り直して良い方を選ぶ
            if (
                tail_retry_on
                and not ping
                and (cinfo["still_cut"] or (ainfo is not None and ainfo.get("truncated_speech")))
            ):
                t_tr = time.perf_counter()
                alt_seed = None if cur_seed is None else int(cur_seed) + melt_pick.SEED_STEP
                res2, audio2 = gen(alt_seed)
                audio2, cinfo2, ainfo2 = apply_tail_clean(audio2, int(res2.sample_rate), text)
                b1 = tail_clean.badness(cinfo, ainfo, audio, int(res.sample_rate))
                b2 = tail_clean.badness(cinfo2, ainfo2, audio2, int(res2.sample_rate))
                took_new = b2 < b1
                if took_new:
                    res, audio, cinfo, ainfo = res2, audio2, cinfo2, ainfo2
                    cur_seed = alt_seed
                    picked = None
                log(
                    f"tail retry: {'kept retry' if took_new else 'kept first'} "
                    f"badness {b1} -> {b2} in {(time.perf_counter() - t_tr) * 1000:.0f} ms {said(text)}"
                )
            # r33: 切れたときだけ、その区切りを終わりを「！」にして同じ seed で 1 度作り直す（--end-bang-on-cut。既定オフ）
            if (
                bang_on_cut
                and not end_bang_on
                and not ping
                and tts_text.rstrip()[-1:] in ("。", "、")
                and tail_cut(audio, res.sample_rate)
            ):
                t2 = time.perf_counter()
                res, audio = gen(cur_seed, text=end_bang(tts_text))
                if tail_clean_mode != "off":
                    audio, _, _ = apply_tail_clean(audio, int(res.sample_rate), text)
                picked = None
                log(
                    f"bang on cut: remade in {(time.perf_counter() - t2) * 1000:.0f} ms, "
                    f"still cut {tail_cut(audio, res.sample_rate)} {said(text)}"
                )
            pcm = (audio * 32767.0).round().to(torch.int16).numpy().tobytes()
            n = len(pcm) // 2
            dt = (time.perf_counter() - t1) * 1000
            secs = n / res.sample_rate
            count += 1
            log(
                f"#{count} made {secs:.2f} s of voice in {dt:.0f} ms (RTF {dt / 1000 / max(secs, 1e-6):.2f}) "
                f"rate={res.sample_rate} rss={cur_rss_mb():.0f} MB maxrss={rss_mb():.0f} MB{gpu_mb()} {said(text)} "
                + "stages=" + ",".join(f"{k}:{v * 1000:.0f}" for k, v in res.stage_timings)
            )
            out.write(b"IRDA" + struct.pack("<II", int(res.sample_rate), n) + pcm)
            del pcm
            if spk is not None and not ping:  # 返事を書いた後に測る（応答の時間に入れない）。温め(ping)は測らない。記録は数値だけ
                try:
                    out.flush()
                    cs = picked if picked is not None else spk.cos(audio.numpy(), res.sample_rate)
                    log(f"#{count} speaker cos to reference {cs:.3f} {said(text)}")
                except Exception as exc:  # noqa: BLE001
                    log(f"speaker check failed: {exc!r}")
        except BrokenPipeError as exc:
            log(f"cannot answer ({exc!r}); exiting")
            return 1
        except Exception as exc:  # noqa: BLE001
            log(f"failed: {exc!r}")
            try:
                out.write(b"IRDA" + struct.pack("<II", 0, 0))
            except (BrokenPipeError, OSError):
                return 1
        try:
            out.flush()
        except (BrokenPipeError, OSError) as exc:
            log(f"cannot answer ({exc!r}); exiting")
            return 1
        trim.after_request()  # 返事を渡した後（返事の時間に入れない）
    log(f"stdin closed after {count} requests; exiting rss={cur_rss_mb():.0f} MB")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
