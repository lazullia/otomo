"""Irodori-TTS の声の末尾に残る「言葉にならない言葉」（ハルシネーション・バブリング・崩れ尾）を検出・切除する。

すべてメモリ上の NumPy 配列だけで処理する（ファイルに書かない・音声本文をログに出さない）。

2 段階のクリーンアップを提供する:
1. clean_tail(audio, rate, text): 追加遅延 ~2–5 ms・追加メモリ 0 MB の波形・音響フィルタ。
   - ポーズ後ハルシネーション（無音の谷の後ろに孤立して湧く短い音塊・弱く非明瞭な音塊）を切除
   - 無音ギャップなしで尾を引く非有声・崩れ尾（小声のうめき・息漏れ・ノイズ）を切除
   - 切除境界はエネルギー極小点を選び、ハーフコサイン（Hann）フェードアウトで自然につなぐ
   - 誤カット防止のため、テキストのモーラ数から算出した最小発話時間より手前は絶対に切らない
2. asr_trim_tail(audio, rate, text, tokens, ...): Haas（speech.cpp）のトークン時刻を使った精密末尾カット。
   - 元文の読みと認識トークン列をアラインし、元文を言い終えた直後の余計な発話（例「あっぷ」「しゅっ」）や、
     最終トークンの後ろに残る「ASR にも言葉として認識されない音（言葉にならないうめき・ノイズ）」を
     エネルギー谷で外科切除する。
"""
from __future__ import annotations

import math
import re
from typing import Callable

import numpy as np

_SMALL_KANA = set("ゃゅょぁぃぅぇぉゎャュョァィゥェォヮ")
_PAUSE_PUNCT = re.compile(r"[…‥―—]")


def est_morae(text: str) -> int:
    """日本語文のモーラ数の目安（ref_audio.est_morae と同じ式）。"""
    n = 0
    for c in text:
        o = ord(c)
        if c in _SMALL_KANA:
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


def _to_f32(audio) -> np.ndarray:
    if hasattr(audio, "detach"):
        audio = audio.detach().float().cpu().numpy()
    return np.asarray(audio, dtype=np.float32).reshape(-1)


def _cosine_fade_out(x: np.ndarray, rate: int, fade_ms: float) -> np.ndarray:
    """末尾にハーフコサイン（Hann 半周期）のフェードアウトを掛けてコピーを返す。"""
    y = x.copy()
    k = min(len(y), max(1, int(round(rate * fade_ms / 1000.0))))
    if k <= 1:
        if len(y) > 0:
            y[-1] = 0.0
        return y
    # 1.0 -> 0.0 へなめらかに減衰（最後が 0.0）
    t = np.linspace(0.0, math.pi, k, dtype=np.float32)
    env = 0.5 * (1.0 + np.cos(t))
    y[-k:] *= env
    return y


def _frame_features(x: np.ndarray, rate: int) -> dict | None:
    """10 ms 送り・20 ms 窓で RMS(dBFS)・ピッチ周期性・高周波比（>4kHz）を一括計算する。"""
    hop = max(1, int(rate // 100))
    win = hop * 2
    n = len(x)
    if n < win or (n - win) // hop + 1 < 5:
        return None
    m = (n - win) // hop + 1
    # ストライドビューで (m, win) フレーム行列を作成
    stride = x.strides[0]
    frames = np.lib.stride_tricks.as_strided(x, shape=(m, win), strides=(hop * stride, stride))
    f64 = frames.astype(np.float64)
    rms = np.sqrt(np.mean(f64 * f64, axis=1) + 1e-18)
    db = 20.0 * np.log10(rms + 1e-9)

    max_db = float(db.max())
    if max_db < -50.0:
        return None
    loud = db > max_db - 35.0
    speech_db = float(np.percentile(db[loud], 70)) if np.any(loud) else max_db

    # 高周波比（>4 kHz）
    hann = np.hanning(win)
    spec = np.abs(np.fft.rfft(f64 * hann, axis=1)) ** 2 + 1e-18
    freqs = np.fft.rfftfreq(win, d=1.0 / rate)
    hf_mask = freqs > 4000.0
    hf_ratio = spec[:, hf_mask].sum(axis=1) / spec.sum(axis=1) if np.any(hf_mask) else np.zeros(m)

    # ピッチ周期性（77〜500 Hz、16 kHz 相当に間引いた正規化自己相関ピーク）
    decim = max(1, int(round(rate / 16000.0)))
    sub = f64[:, ::decim]
    sub = sub - sub.mean(axis=1, keepdims=True)
    sw = sub.shape[1]
    eff_sr = rate / decim
    lag_lo = max(1, int(eff_sr / 500.0))
    lag_hi = min(sw - 1, int(eff_sr / 77.0))
    if lag_hi > lag_lo:
        ac_spec = np.fft.rfft(sub, n=2 * sw, axis=1)
        ac = np.fft.irfft(np.abs(ac_spec) ** 2, n=2 * sw, axis=1)[:, :sw]
        ac0 = ac[:, :1] + 1e-12
        norm_ac = ac / ac0
        periodicity = norm_ac[:, lag_lo : lag_hi + 1].max(axis=1)
    else:
        periodicity = np.zeros(m)

    return {
        "hop": hop,
        "win": win,
        "m": m,
        "db": db,
        "speech_db": speech_db,
        "max_db": max_db,
        "periodicity": periodicity,
        "hf_ratio": hf_ratio,
    }


def _find_islands(active: np.ndarray, bridge_frames: int = 3) -> list[tuple[int, int]]:
    """bool 配列から連続有音区間 [start, end) の並びを作る。bridge_frames 以下の短い谷はつなぐ。"""
    m = len(active)
    if m == 0 or not np.any(active):
        return []
    raw: list[tuple[int, int]] = []
    i = 0
    while i < m:
        if not active[i]:
            i += 1
            continue
        j = i + 1
        while j < m and active[j]:
            j += 1
        raw.append((i, j))
        i = j
    merged = [raw[0]]
    for s, e in raw[1:]:
        ps, pe = merged[-1]
        if s - pe <= bridge_frames:
            merged[-1] = (ps, e)
        else:
            merged.append((s, e))
    return merged


def _pick_valley_sample(db: np.ndarray, hop: int, lo_f: int, hi_f: int, total_len: int) -> int:
    """フレーム区間 [lo_f, hi_f] で RMS(dB) が最小のフレーム位置（標本番号）を返す。"""
    lo_f = max(0, min(lo_f, len(db) - 1))
    hi_f = max(lo_f, min(hi_f, len(db) - 1))
    rel = int(np.argmin(db[lo_f : hi_f + 1]))
    f_idx = lo_f + rel
    return min(total_len, (f_idx + 1) * hop)


def tail_is_cut(audio, rate: int, thr_db: float = -30.0) -> bool:
    """最後の 10 ms の RMS が thr_db を超えていれば True（急断）。"""
    x = _to_f32(audio)
    k = max(1, int(rate) // 100)
    seg = x[-k:]
    if len(seg) == 0:
        return False
    r = float(np.sqrt(np.mean(seg.astype(np.float64) ** 2)))
    return r > 0.0 and 20.0 * math.log10(r) > thr_db


def last_10ms_db(audio, rate: int) -> float:
    x = _to_f32(audio)
    k = max(1, int(rate) // 100)
    seg = x[-k:]
    if len(seg) == 0:
        return -120.0
    r = float(np.sqrt(np.mean(seg.astype(np.float64) ** 2)))
    return 20.0 * math.log10(r + 1e-9)


def _pause_bonus_s(text: str) -> float:
    t = text.strip()
    if not t:
        return 0.0
    commas = t.count("、") + t.count(",")
    inner = t.rstrip("。！？!?…‥ ")
    inner_ends = sum(1 for c in inner if c in "。！？!?")
    ellipses = len(re.findall(r"[…‥]+", t))
    return 0.18 * commas + 0.30 * inner_ends + 0.35 * ellipses


def _has_late_pause_punct(text: str) -> bool:
    """文の後半に「…」「‥」「―」など長い溜めを誘う記号があるか。"""
    t = text.strip()
    if not t:
        return False
    tail = t[len(t) // 3 :]
    return bool(_PAUSE_PUNCT.search(tail))


def clean_tail(
    audio,
    rate: int,
    text: str,
    *,
    min_gap_ms: int = 200,
    pause_punct_gap_ms: int = 380,
    fade_ms: float = 25.0,
    murmur_fade_ms: float = 35.0,
    keep_tail_silence_ms: int = 160,
) -> tuple[np.ndarray, dict]:
    """波形・音響特徴だけで末尾の「言葉にならない言葉」を検出・切除する。

    戻り値: (cleaned_float32_1d, info_dict)
      info_dict の主な鍵:
        - trimmed: bool（何か切除したか）
        - trimmed_ms: int（削った合計ミリ秒）
        - islands_dropped: int（ポーズ後の孤立ゴミを落とした数）
        - murmur_trimmed: bool（無音なしで続く非有声・崩れ尾を削ったか）
        - still_cut: bool（処理後も最後 10 ms が -30 dBFS 超か）
        - suspect: bool（ASR 精密カットやリトライを検討すべき怪しさがあるか）
        - voiced_s: float（処理後の有音スパン秒）
    """
    x = _to_f32(audio)
    orig_len = len(x)
    info = {
        "trimmed": False,
        "trimmed_ms": 0,
        "islands_dropped": 0,
        "murmur_trimmed": False,
        "still_cut": tail_is_cut(x, rate),
        "suspect": False,
        "voiced_s": 0.0,
    }
    if orig_len == 0 or rate <= 0:
        return x, info

    feat = _frame_features(x, rate)
    if feat is None:
        return x, info

    hop = feat["hop"]
    m = feat["m"]
    db = feat["db"]
    speech_db = feat["speech_db"]
    periodicity = feat["periodicity"]
    hf_ratio = feat["hf_ratio"]

    morae = max(1, est_morae(text))
    p_bonus = _pause_bonus_s(text)
    # 誤カット防止ガード: テキストを早口で読んでも最低限必要な発話時間
    min_body_s = max(0.25, 0.065 * morae)
    # 本体だけで十分言い終えているとみなせる目安（長めハルシネーション塊の判定用）
    full_body_s = max(0.85, 0.14 * morae + 0.25)
    overlong_span_s = max(1.5, 0.19 * morae + 0.45 + p_bonus)
    eff_min_gap_ms = pause_punct_gap_ms if _has_late_pause_punct(text) else min_gap_ms
    eff_overlong_gap_ms = 320 if _has_late_pause_punct(text) else 150

    # --- 段階 1: ポーズ後の孤立した末尾ハルシネーション（Trailing Island）の切除 ---
    valley_db = max(speech_db - 26.0, -48.0)
    active = db > valley_db
    islands = _find_islands(active, bridge_frames=3)

    if not islands:
        return x, info

    first_s = islands[0][0]
    islands_dropped = 0
    cut_sample: int | None = None

    while len(islands) >= 2:
        prev_s, prev_e = islands[-2]
        last_s, last_e = islands[-1]
        gap_ms = (last_s - prev_e) * 10
        body_s = (prev_e - first_s) * 0.01
        if body_s < min_body_s:
            break

        island_ms = (last_e - last_s) * 10
        isl_db = db[last_s:last_e]
        isl_per = periodicity[last_s:last_e]
        isl_peak = float(isl_db.max())
        isl_med = float(np.median(isl_db))
        isl_voiced_ratio = float(np.mean(isl_per > 0.45))
        isl_p75_per = float(np.percentile(isl_per, 75))
        touches_end = last_e >= m - 4 and tail_is_cut(x[: min(len(x), (last_e + 1) * hop)], rate)
        span_with_last_s = (last_e - first_s) * 0.01

        is_weak_nonvoiced = (
            gap_ms >= 150
            and isl_med < speech_db - 12.0
            and isl_p75_per < 0.42
        )
        is_trailing_fragment = (
            gap_ms >= eff_min_gap_ms
            and island_ms <= 750
            and (
                isl_peak < speech_db - 5.0
                or isl_voiced_ratio < 0.55
                or touches_end
                or (island_ms <= 450 and span_with_last_s > max(0.9, 0.13 * morae + 0.35))
            )
        )
        # しっかり有声で 800〜1800ms に及ぶバブリング塊（「さんたぬあ…」等）:
        # 手前だけで既に全文を言い切れる長さがあり、後ろの塊を足すとモーラ比で異常に過長になる場合だけ切除
        is_overlong_babble = (
            gap_ms >= eff_overlong_gap_ms
            and island_ms <= 1800
            and body_s >= full_body_s
            and span_with_last_s > overlong_span_s
        )
        if not (is_weak_nonvoiced or is_trailing_fragment or is_overlong_babble):
            break

        islands.pop()
        islands_dropped += 1
        # 直前の島の終わりから最大 80 ms 以内の谷（ただし消した島の手前まで）で切る
        hi_f = min(last_s - 1, prev_e + 8)
        lo_f = min(hi_f, prev_e + 1)
        cut_sample = _pick_valley_sample(db, hop, lo_f, hi_f, len(x))

    y = x
    if cut_sample is not None and cut_sample < len(y):
        y = _cosine_fade_out(y[:cut_sample], rate, fade_ms)

    # --- 段階 2: 無音ギャップなしでダラダラ続く非有声・崩れ尾の切除 ---
    murmur_trimmed = False
    feat2 = _frame_features(y, rate)
    if feat2 is not None:
        hop2 = feat2["hop"]
        db2 = feat2["db"]
        sp2 = feat2["speech_db"]
        per2 = feat2["periodicity"]
        hf2 = feat2["hf_ratio"]
        silent_thr = max(sp2 - 35.0, -52.0)
        nz = np.where(db2 > silent_thr)[0]
        if len(nz) > 0:
            f0, f_end = int(nz[0]), int(nz[-1]) + 1
            # 末尾から「弱くてピッチが崩れている／高周波ノイズ寄り」の連続区間を遡る
            j = f_end - 1
            while j >= f0:
                weak = db2[j] < sp2 - 13.0
                garbled = (per2[j] < 0.35) or (hf2[j] > 0.48)
                if weak and garbled:
                    j -= 1
                else:
                    break
            clean_end = j + 1
            murmur_ms = (f_end - clean_end) * 10
            clean_body_s = (clean_end - f0) * 0.01
            if murmur_ms >= 200 and clean_body_s >= min_body_s:
                # 正常な語尾子音・息の余韻を守るため 90 ms 残してフェードアウト
                keep_f = min(f_end - 1, clean_end + 9)
                cut2 = min(len(y), (keep_f + 1) * hop2)
                if cut2 < len(y) - int(rate * 0.04):
                    y = _cosine_fade_out(y[:cut2], rate, murmur_fade_ms)
                    murmur_trimmed = True

    # --- 段階 3: 切除後の末尾の余分な無音を程よく詰める ---
    if islands_dropped > 0 or murmur_trimmed:
        feat3 = _frame_features(y, rate)
        if feat3 is not None:
            db3 = feat3["db"]
            sp3 = feat3["speech_db"]
            nz3 = np.where(db3 > max(sp3 - 35.0, -52.0))[0]
            if len(nz3) > 0:
                end_samp = min(len(y), (int(nz3[-1]) + 1) * feat3["hop"] + int(rate * keep_tail_silence_ms / 1000.0))
                if end_samp < len(y):
                    y = _cosine_fade_out(y[:end_samp], rate, 12.0)

    # 統計と「怪しさ」判定（ASR 精密カット・リトライのトリガー）
    feat_fin = _frame_features(y, rate)
    voiced_s = 0.0
    if feat_fin is not None:
        nzf = np.where(feat_fin["db"] > max(feat_fin["speech_db"] - 30.0, -48.0))[0]
        if len(nzf) > 0:
            voiced_s = (int(nzf[-1]) - int(nzf[0]) + 1) * 0.01

    trimmed_ms = int(round((orig_len - len(y)) * 1000.0 / rate))
    still_cut = tail_is_cut(y, rate)
    overlong = voiced_s > max(1.8, 0.21 * morae + 0.55 + p_bonus)
    suspect = still_cut or overlong or (trimmed_ms >= 150)

    info.update(
        {
            "trimmed": trimmed_ms > 0,
            "trimmed_ms": trimmed_ms,
            "islands_dropped": islands_dropped,
            "murmur_trimmed": murmur_trimmed,
            "still_cut": still_cut,
            "suspect": suspect,
            "voiced_s": round(voiced_s, 3),
        }
    )
    return y, info


def _levenshtein(a: str, b: str) -> int:
    d = list(range(len(b) + 1))
    for i, x in enumerate(a, 1):
        p, d[0] = d[0], i
        for j, y in enumerate(b, 1):
            p, d[j] = d[j], min(d[j] + 1, d[j - 1] + 1, p + (x != y))
    return d[-1]


def asr_trim_tail(
    audio,
    rate: int,
    target_text: str,
    tokens: list[tuple[float, float, str]],
    *,
    key_fn: Callable[[str], str],
    fade_ms: float = 30.0,
) -> tuple[np.ndarray, dict]:
    """Haas のトークン時刻 [(start_s, end_s, text), ...] を使って末尾の余剰発話・非音声を外科切除する。

    - ケース 1 (extra_tokens): 元文を読み終えた後ろに余計なトークン（「あっぷ」「しゅっ」「もっと、す」等）が付いている
    - ケース 2 (non_speech_tail): 最終トークンの終了後（+220 ms 以降）に、ASR が文字にできなかった音が残っている
    - 誤カット防止: 認識結果が元文と大きく食い違う／途中欠けしている場合は絶対に切らず truncated_speech を立てる。
    """
    x = _to_f32(audio)
    dur_s = len(x) / max(rate, 1)
    ref = key_fn(target_text)
    info = {
        "trimmed": False,
        "reason": "none",
        "cut_ms": 0,
        "diff_all": -1,
        "diff_best": -1,
        "truncated_speech": False,
        "still_cut": tail_is_cut(x, rate),
    }
    if not ref or not tokens or len(x) == 0 or rate <= 0:
        return x, info

    # 読みが空でないトークンだけを残す（句読点・空白トークンを除く）
    valid: list[tuple[float, float, str]] = []
    for s, e, t in tokens:
        k = key_fn(t)
        if k:
            valid.append((max(0.0, float(s)), max(0.0, float(e)), k))
    if not valid:
        return x, info

    # 各プレフィックスと元文の距離を計算
    prefs: list[str] = []
    acc = ""
    for _, _, k in valid:
        acc += k
        prefs.append(acc)

    dists = [_levenshtein(ref, p) for p in prefs]
    diff_all = dists[-1]
    best_d = min(dists)
    # 最小距離を最初に達成したトークンが「元文を言い終えた瞬間」
    best_i = dists.index(best_d)
    best_pref = prefs[best_i]

    info["diff_all"] = diff_all
    info["diff_best"] = best_d

    # 安全ガード: 認識が元文より短すぎる or 大きく外れているならカットしない
    if len(prefs[-1]) < len(ref) * 0.70 and tail_is_cut(x, rate):
        info["truncated_speech"] = True
    if len(best_pref) < max(1, int(len(ref) * 0.65)):
        return x, info
    if best_d > max(3, int(len(ref) * 0.35)):
        return x, info

    feat = _frame_features(x, rate)
    if feat is None:
        return x, info
    hop = feat["hop"]
    db = feat["db"]
    speech_db = feat["speech_db"]

    end_s = valid[best_i][1]
    cut_sample: int | None = None
    reason = "none"

    if best_i < len(valid) - 1 and diff_all > best_d:
        # ケース 1: 元文の後ろに余計な認識トークンが付いている
        next_start_s = valid[best_i + 1][0]
        lo_s = end_s
        hi_s = min(dur_s, max(lo_s, next_start_s + 0.01), lo_s + 0.25)
        if hi_s <= lo_s + 0.025:
            # 隙間なく直結している場合は語尾直後 + 50 ms で切る（次のゴミより手前）
            cut_s = min(dur_s, max(lo_s, min(next_start_s, lo_s + 0.05)))
            cut_sample = int(round(cut_s * rate))
        else:
            lo_f = int(round((lo_s + 0.02) * 100))
            hi_f = int(round(hi_s * 100))
            cut_sample = _pick_valley_sample(db, hop, lo_f, hi_f, len(x))
        reason = "extra_tokens"
    else:
        # ケース 2: 最後のトークン終了後に ASR が文字にしなかった音（言葉にならないうめき・ノイズ）が残っている
        check_from_f = int(round((end_s + 0.22) * 100))
        if check_from_f < len(db):
            active_thr = max(speech_db - 26.0, -44.0)
            if np.any(db[check_from_f:] > active_thr):
                lo_f = int(round((end_s + 0.06) * 100))
                hi_f = int(round(min(dur_s, end_s + 0.28) * 100))
                cand = _pick_valley_sample(db, hop, lo_f, hi_f, len(x))
                if cand < len(x) - int(rate * 0.06):
                    cut_sample = cand
                    reason = "non_speech_tail"

    if cut_sample is None or cut_sample >= len(x) - int(rate * 0.03):
        return x, info
    # 誤カットの最終安全弁: 最低限の本体時間（0.05 * morae）は残す
    min_keep = int(round(max(0.20, 0.05 * max(1, est_morae(target_text))) * rate))
    if cut_sample < min_keep:
        return x, info

    y = _cosine_fade_out(x[:cut_sample], rate, fade_ms)
    cut_ms = int(round((len(x) - len(y)) * 1000.0 / rate))
    info.update(
        {
            "trimmed": cut_ms > 0,
            "reason": reason,
            "cut_ms": cut_ms,
            "still_cut": tail_is_cut(y, rate),
        }
    )
    return y, info


def badness(clean_info: dict, asr_info: dict | None, audio, rate: int) -> tuple:
    """スマートリトライ時に 2 つの候補を比べるための悪さスコア（小さいほど良い）。"""
    still_cut = int(bool(clean_info.get("still_cut")))
    trunc = int(bool(asr_info and asr_info.get("truncated_speech")))
    asr_diff = asr_info["diff_best"] if (asr_info and asr_info.get("diff_best", -1) >= 0) else 0
    end_db = round(last_10ms_db(audio, rate), 1)
    # 1. 急断なし優先 2. 語尾欠けなし優先 3. ASR 誤差小優先 4. 末尾が静かな方優先
    return (still_cut, trunc, asr_diff, end_db)
