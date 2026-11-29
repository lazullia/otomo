"""r22b: 声の「溶け」（崩れ・ぼやけ）の見分けの試し（Mac で、Irodori の venv の python で）。
  python voice_irodori/melt_probe.py <prototype の場所> <書き出す CSV>   （環境変数 PROBE=2 で短い文だけ・seed 0〜7・長さの予測を飛ばす）
Irodori の仲立ちを 1 つ立て、条件を振って同じ文を作らせ、
届いた声をメモリの中で測って数値だけを CSV に書く（声は保存しない）。
指標: 秒/モーラ、4 kHz より上のエネルギーの割合、無音の区間の割合、
短時間エネルギーの揺れ（隣り合う 20 ms の dB 差の標準偏差）、参照との話者の近さ（ECAPA。仲立ちの記録から）。"""
import json, os, struct, subprocess, sys, time, csv, itertools, re
import numpy as np

T = os.environ.get("DC_TRIAL", os.path.expanduser("~/desk-companion-proto-trial"))
SRC = sys.argv[1]
OUT = sys.argv[2]
sys.path.insert(0, f"{SRC}/voice_irodori")
import ref_audio  # noqa: E402

SHORT = ["いいね、", "うん、わかった。", "そうだね。", "何食べたい？", "ほんとに、", "晴れみたいだね、", "おつかれさま。", "いい天気だね。"]
LONG = ["水分補給をこまめにしてね。", "お茶でも飲みながらゆっくりしよう。", "明日は晴れみたいだから、散歩に行こうか。", "私も一緒に休憩しようかな。"]
if os.environ.get("PROBE") == "2":  # r22b: 短い文の長さの式の比べ（長さの予測は飛ばす＝companion の最初の区切りと同じ）
    LONG = []
    SEEDS = list(range(8))
    STEPS = [None]
    ESTS = [True]
else:
    SEEDS = [0, 1, 2, 3]
    STEPS = [None, 8]
    ESTS = [False, True]
CAPTION = os.environ.get("IRODORI_CAPTION", "落ち着いた若い女性の声で、やさしく話している。")
os.environ.setdefault("IRODORI_CAPTION", CAPTION)

env = dict(os.environ, DC_TRIAL=T, IRODORI_SPK_CHECK="1", IRODORI_CAPTION=CAPTION)
p = subprocess.Popen(["/bin/sh", f"{SRC}/scripts/irodori-voice-mac.sh"], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                     stderr=open(OUT + ".err", "w"), env=env)
assert p.stdout.read(4) == b"IRDR"


def ask(req):
    p.stdin.write((json.dumps(req, ensure_ascii=False) + "\n").encode())
    p.stdin.flush()
    assert p.stdout.read(4) == b"IRDA"
    rate, n = struct.unpack("<II", p.stdout.read(8))
    x = np.frombuffer(p.stdout.read(2 * n), dtype=np.int16).astype(np.float32) / 32768.0 if n else np.zeros(0, np.float32)
    return rate, x


def metrics(x, rate):
    if len(x) < rate // 10:
        return None
    f = int(rate * 0.02)
    frames = x[: len(x) // f * f].reshape(-1, f)
    db = 10 * np.log10(np.mean(frames ** 2, axis=1) + 1e-10)
    voiced = db > db.max() - 35
    win = np.hanning(f)
    spec = np.abs(np.fft.rfft(frames * win, axis=1)) ** 2 + 1e-12
    freqs = np.fft.rfftfreq(f, 1 / rate)
    hf = spec[:, freqs > 4000].sum(axis=1) / spec.sum(axis=1)
    d = np.diff(db[voiced]) if voiced.sum() > 2 else np.zeros(1)
    return dict(hf=float(np.median(hf[voiced])), silent=float(1 - voiced.mean()),
                ejit=float(np.std(d)))


ask({"text": "あ、い、う、え、お。", "caption": CAPTION, "seed": 0})  # 温め（測らない）
rows = []
ROUNDS = int(os.environ.get("ROUNDS", "1"))
for r in range(ROUNDS):
    for text, seed, steps, est in itertools.product(SHORT + LONG, SEEDS, STEPS, ESTS):
        if est and text in LONG:
            continue  # 長い文は長さの予測を飛ばさない（companion と同じ）
        req = {"text": text, "caption": CAPTION, "seed": seed, "est_duration": est}
        if steps:
            req["num_steps"] = steps
        t0 = time.perf_counter()
        rate, x = ask(req)
        ms = (time.perf_counter() - t0) * 1000
        m = metrics(x, rate) or {}
        mor = max(ref_audio.est_morae(text), 1)
        rows.append(dict(round=r, kind="short" if text in SHORT else "long", chars=len(text), morae=mor, seed=seed,
                         steps=steps or 4, est=int(est), secs=round(len(x) / max(rate, 1), 3), s_per_mora=round(len(x) / max(rate, 1) / mor, 3),
                         gen_ms=round(ms), **{k: round(v, 4) for k, v in m.items()}, text_id=(SHORT + LONG).index(text)))
p.stdin.close()
p.wait(timeout=60)
# 話者の近さ（仲立ちの記録の順に並ぶ。温めの 1 件目を除く）
cos = [float(c) for c in re.findall(r"speaker cos to reference ([\d.-]+)", open(OUT + ".err").read())][1:]
for row, c in zip(rows, cos):
    row["spk_cos"] = c
with open(OUT, "w", newline="") as fh:
    w = csv.DictWriter(fh, fieldnames=list(rows[0].keys()) + (["spk_cos"] if "spk_cos" not in rows[0] else []))
    w.writeheader()
    w.writerows(rows)
print("rows", len(rows), "cos", len(cos))
