"""desk-companion r15: 参照の声（オーナーが渡したサンプル）をメモリに読み、Irodori の潜在にする小さな助け。

- ファイルは読むだけ。切った声・符号化した潜在はメモリの中だけ（ディスクに書かない）。
- 読み方: torchaudio.load → だめなら ffmpeg（あれば。標準出力のパイプで受ける）→ だめなら soundfile。
- 切り方: 「始め,終わり」の秒（例 "0,5"）。終わりを空にすると最後まで（例 "12.5,"）。
- 符号化は Irodori の参照の読み込み（_encode_reference_wavs）と同じ: チャンネルの平均で 1ch、48 kHz に直し、
  ラウドネス -16 dB にそろえる（ensure_max あり）。モデルが使う長さの上限はチェックポイントの ref_max_seconds（v4.1-Small-MF は 120 秒）。
"""
from __future__ import annotations

import shutil
import subprocess

import numpy as np
import torch


def load_audio(path: str) -> tuple[torch.Tensor, int]:
    """(チャンネル, 標本) の float32 と標本化周波数を返す。"""
    try:
        import torchaudio

        return torchaudio.load(path)
    except Exception:  # noqa: BLE001
        pass
    ff = shutil.which("ffmpeg")
    if ff:
        sr = 44100
        raw = subprocess.run(
            [ff, "-v", "error", "-i", path, "-f", "f32le", "-ac", "2", "-ar", str(sr), "pipe:1"],
            check=True, capture_output=True,
        ).stdout
        a = np.frombuffer(raw, dtype=np.float32).reshape(-1, 2).T.copy()
        return torch.from_numpy(a), sr
    import soundfile as sf

    data, sr = sf.read(path, dtype="float32", always_2d=True)
    return torch.from_numpy(data.T.copy()), int(sr)


def cut(wav: torch.Tensor, sr: int, spec: str | None) -> torch.Tensor:
    if not spec:
        return wav
    a, _, b = spec.partition(",")
    s = int(float(a or 0) * sr)
    e = int(float(b) * sr) if b.strip() else wav.shape[1]
    return wav[:, s:e]


def encode(runtime, wav: torch.Tensor, sr: int) -> torch.Tensor:
    """Irodori の参照の潜在 (T, D) をメモリの中で作る。"""
    lat = runtime.codec.encode_waveform(wav.unsqueeze(0), sample_rate=int(sr), normalize_db=-16.0, ensure_max=True).cpu()
    return lat[0]


def install_mem_loader(mem: dict) -> None:
    """「mem:」で始まる参照の名前を、この処理のメモリの中の潜在として返すように torch.load を差し替える。"""
    orig = torch.load

    def mem_load(path, *a, **k):
        if isinstance(path, str) and path.startswith("mem:"):
            return mem[path]
        return orig(path, *a, **k)

    torch.load = mem_load


# ---------------------------------------------------------------------------
# r16: サンプルの声を既定の参照にするための読み込み（オーナー 2026-11-03 21:55「自己参照よりはサンプルに寄せる方向性で、
# 実際に使う時にも使えるように進めてほしい」）。ファイルは読むだけ。つないだ声・潜在はメモリの中だけ。
# 決まり（r15 の測定にもとづく。README §20.2）:
#  - 合計（間を詰めた後）が MIN_SECONDS（5 秒）未満なら使わない（自己参照へ戻す）。r15: 5 秒の参照は類似度 0.49〜0.69 で、
#    11 秒以上（0.68〜0.77）より弱く、ばらつきも大きかった
#  - 声の部分（有声の目安）が MIN_VOICED（3 秒）未満なら警告だけ出す（使う）。r15: 声の部分が約 1.3 秒の区間（長いサンプルの
#    先頭 5 秒、有声の割合 0.26）が最も弱かった（0.49）
#  - 合計が MAX_SECONDS（既定 40 秒）を超えたら、並びの順に足して 40 秒で切る（モデル自体の上限は 120 秒）
# ---------------------------------------------------------------------------
import os  # noqa: E402

AUDIO_EXT = (".mp3", ".wav", ".flac", ".m4a", ".ogg", ".aac", ".aif", ".aiff")
MIN_SECONDS = 5.0
MIN_VOICED = 3.0
MAX_SECONDS = 40.0
SR = 48000


class RefError(Exception):
    pass


def to_mono48(wav: torch.Tensor, sr: int) -> np.ndarray:
    """(チャンネル, 標本) → 48 kHz・1ch の float32（チャンネルの平均。Irodori の符号化と同じ）。"""
    x = wav.float().mean(0, keepdim=True)
    if sr != SR:
        import torchaudio.functional as AF

        x = AF.resample(x, int(sr), SR)
    return x[0].numpy().astype(np.float32)


def frame_db(x: np.ndarray, sr: int, win: float = 0.02) -> np.ndarray:
    n = int(sr * win)
    m = len(x) // n
    if m == 0:
        return np.zeros(0)
    f = x[: m * n].reshape(m, n).astype(np.float64)
    return 20 * np.log10(np.sqrt((f**2).mean(1)) + 1e-9)


def compress_silence(x: np.ndarray, sr: int, floor_db: float = 35.0, max_gap: float = 0.30, keep: float = 0.10) -> np.ndarray:
    """前後の無音を keep 秒まで、中の間（最大から floor_db より小さい音が max_gap 秒より長く続く所）を 2×keep 秒に詰める。"""
    db = frame_db(x, sr)
    if len(db) == 0:
        return x
    n = int(sr * 0.02)
    loud = db > db.max() - floor_db
    idx = np.where(loud)[0]
    if len(idx) == 0:
        return x
    k = int(round(keep / 0.02))
    out = []
    start = max(0, idx[0] - k)
    i = idx[0]
    prev = idx[0]
    for j in idx[1:]:
        if (j - prev - 1) * 0.02 > max_gap:
            out.append(x[start * n : (prev + 1 + k) * n])
            start = j - k
        prev = j
    out.append(x[start * n : min(len(x), (prev + 1 + k) * n)])
    del i
    return np.concatenate(out)


def voiced_seconds(x: np.ndarray, sr: int, floor_db: float = 35.0, thr: float = 0.5) -> float:
    """声の部分（有声）の秒数の目安: 16 kHz・40 ms の窓で、音があり（最大から floor_db 以内）、2〜13 ms の周期の
    正規化した自己相関が thr を超える窓の数 × 送り 20 ms。pYIN より粗いが、立ち上げの時間を増やさないため（README §20.2）。"""
    from scipy.signal import resample_poly

    y = resample_poly(x.astype(np.float64), 1, 3) if sr == SR else x.astype(np.float64)
    w, h = 640, 320
    m = (len(y) - w) // h
    if m <= 0:
        return 0.0
    fr = np.stack([y[i * h : i * h + w] for i in range(m)])
    fr = fr - fr.mean(1, keepdims=True)
    e = (fr**2).mean(1)
    db = 10 * np.log10(e + 1e-12)
    spec = np.fft.rfft(fr, 2 * w)
    ac = np.fft.irfft(np.abs(spec) ** 2)[:, :w]
    ac = ac / (ac[:, :1] + 1e-12)
    peak = ac[:, 32:208].max(1)  # 2〜13 ms（77〜500 Hz）
    v = (db > db.max() - floor_db) & (peak > thr)
    return float(v.sum()) * h / 16000.0


def list_refs(dir_path: str) -> list[tuple[str, str | None]]:
    """置き場の中の参照の並び。refs.txt があればその行（「ファイル名 [始め,終わり]」、# は注記）、無ければ音のファイルを名前の順。"""
    lst = os.path.join(dir_path, "refs.txt")
    if os.path.isfile(lst):
        out = []
        with open(lst, encoding="utf-8") as f:
            lines = f.read().splitlines()
        for line in lines:
            line = line.split("#", 1)[0].strip()
            if not line:
                continue
            parts = line.split()
            p = parts[0] if os.path.isabs(parts[0]) else os.path.join(dir_path, parts[0])
            out.append((p, parts[1] if len(parts) > 1 else None))
        return out
    if not os.path.isdir(dir_path):
        return []
    return [(os.path.join(dir_path, f), None) for f in sorted(os.listdir(dir_path)) if f.lower().endswith(AUDIO_EXT) and not f.startswith(".")]


def parse_specs(specs: list[str]) -> list[tuple[str, str | None]]:
    """「パス」か「パス@始め,終わり」の並び。"""
    out = []
    for s in specs:
        s = s.strip()
        if not s:
            continue
        p, _, c = s.partition("@")
        out.append((p, c or None))
    return out


def build_reference(items: list[tuple[str, str | None]], *, max_seconds: float = MAX_SECONDS, min_seconds: float = MIN_SECONDS,
                    min_voiced: float = MIN_VOICED, trim: bool = True, log=print):
    """参照の声を読んでつなぐ。返り値 (48 kHz・1ch の声 or None, 報告の dict)。None のとき報告の "reason" に戻す理由。
    読めないファイル（無い・空・壊れている）は 1 行の記録を出して飛ばす。"""
    rep = {"files": [], "skipped": [], "seconds": 0.0, "raw_seconds": 0.0, "voiced_s": 0.0, "trim": trim, "cut_at_max": False}
    if not items:
        rep["reason"] = "参照のファイルが無い"
        return None, rep
    pieces = []
    total = 0.0
    gap = np.zeros(int(SR * 0.2), dtype=np.float32)
    for path, spec in items:
        if not os.path.isfile(path):
            rep["skipped"].append((path, "無い"))
            log(f"reference skip: {os.path.basename(path)}: not found")
            continue
        if os.path.getsize(path) == 0:
            rep["skipped"].append((path, "空"))
            log(f"reference skip: {os.path.basename(path)}: empty file")
            continue
        try:
            w, sr = load_audio(path)
            if w.numel() == 0:
                raise RefError("no samples")
            w = cut(w, sr, spec)
            x = to_mono48(w, sr)
            if not np.isfinite(x).all():
                raise RefError("not finite")
        except Exception as exc:  # noqa: BLE001
            rep["skipped"].append((path, f"読めない: {type(exc).__name__}"))
            log(f"reference skip: {os.path.basename(path)}: cannot decode ({type(exc).__name__})")
            continue
        rep["raw_seconds"] += len(x) / SR
        if trim:
            x = compress_silence(x, SR)
        if pieces:
            total += len(gap) / SR  # 片と片の間（0.2 秒）も合計に入れる
        if total + len(x) / SR > max_seconds:
            x = x[: max(0, int((max_seconds - total) * SR))]
            rep["cut_at_max"] = True
        if len(x) == 0:
            break
        if pieces:
            pieces.append(gap)
        pieces.append(x)
        total += len(x) / SR
        rep["files"].append((os.path.basename(path), spec, round(len(x) / SR, 2)))
        if rep["cut_at_max"]:
            break
    if not pieces:
        rep["reason"] = "読める参照のファイルが無い"
        return None, rep
    y = np.concatenate(pieces)
    rep["seconds"] = round(len(y) / SR, 2)
    rep["voiced_s"] = round(voiced_seconds(y, SR), 2)
    if rep["seconds"] < min_seconds:
        rep["reason"] = f"短すぎる（{rep['seconds']:.1f} 秒 < {min_seconds:.0f} 秒）"
        return None, rep
    if rep["voiced_s"] < min_voiced:
        log(f"reference warning: few voiced parts ({rep['voiced_s']:.1f} s < {min_voiced:.0f} s); using it anyway")
        rep["warning"] = "声の部分が少ない"
    return y, rep


# 文の長さ（モーラ数）の目安と、短い文の長さの上限（r16 の間延びの手当て。README §20.4）
_SMALL = set("ゃゅょぁぃぅぇぉゎャュョァィゥェォヮ")


def est_morae(text: str) -> int:
    n = 0
    for c in text:
        o = ord(c)
        if c in _SMALL:
            continue
        if 0x3041 <= o <= 0x30FF or c == "ー":
            n += 1
        elif 0x4E00 <= o <= 0x9FFF or c == "々":
            n += 2
        elif c.isdigit():
            n += 2
        elif c.isalpha():
            n += 1
    return n


def short_cap_seconds(text: str, per_mora: float = 0.20, base: float = 0.6, max_morae: int = 12) -> float | None:
    """短い文（目安のモーラ数が max_morae 以下）だけ、作る長さの上限（秒）を返す。長い文は None（上限なし）。"""
    m = est_morae(text)
    if m == 0 or m > max_morae:
        return None
    return base + per_mora * m


def _pause_bonus_seconds(text: str) -> float:
    """文の途中の区切り記号（読点・文中句点・三点リーダー）による自然な間の余裕（秒）。"""
    import re

    t = text.strip()
    if not t:
        return 0.0
    commas = t.count("、") + t.count(",")
    # 末尾の終止記号は除き、文中の文区切り（「。」「！」「？」）だけ数える
    inner = t.rstrip("。！？!?…‥ ")
    inner_ends = sum(1 for c in inner if c in "。！？!?")
    ellipses = len(re.findall(r"[…‥]+", t))
    return 0.18 * commas + 0.30 * inner_ends + 0.35 * ellipses


def long_cap_seconds(text: str, per_mora: float = 0.20, base: float = 0.6) -> float | None:
    """13 モーラ以上の会話文にも妥当な生成長の上限（秒）を返す。
    Irodori LUNA の Duration Predictor が 15〜20 モーラ帯で 5.5〜6 秒と過大予測し、
    余った 1.5〜2.5 秒のキャンバスにハルシネーション（「さんたぬあ」等）が出るのを防ぐ。
    12 モーラ以下は short_cap_seconds と同じ値。"""
    m = est_morae(text)
    if m == 0:
        return None
    if m <= 12:
        return base + per_mora * m
    return round(base + per_mora * m + _pause_bonus_seconds(text), 3)


def est_seconds(text: str, per_mora: float = 0.20, base: float = 0.6, max_morae: int = 12) -> float | None:
    """r18: 長さの予測（モデル）を飛ばすときの秒数。短い区切り（目安のモーラ数が max_morae 以下）だけ、短い文の上限
    （`short_cap_seconds`）と同じ式で決める。Mac の測定（2026-11-04）では、短い区切りの長さは予測を使っても
    この上限で決まっていた（10 文すべて同じ長さ）。長い区切りは None（予測を使う）。"""
    return short_cap_seconds(text, per_mora=per_mora, base=base, max_morae=max_morae)
