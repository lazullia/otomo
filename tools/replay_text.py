# r101: 常駐の記録（--wake-log-text・--log-text の文）を、今の決まり（companion text-check）に通し直して、判定がどう変わるかを数える。
# 記録はこの Mac の中だけで読み、結果も OUT の中だけ（オーナーの会話の文。リポジトリに入れない）。
# 使い方: DC_TRIAL=… python3 -I tools/replay_text.py OUT $DC_TRIAL/logs/app-live-*.out
import os, re, sys, json, subprocess, collections
T = os.environ["DC_TRIAL"]
OUT = sys.argv[1]; LOGS = sys.argv[2:]
KINDS = [
    ("discard", r"呼びかけでない話しかけを捨てた.*?文「(.*?)」"),
    ("window", r"呼びかけ: 窓の中.*?文「(.*?)」"),
    ("wake_only", r"呼びかけだけ。.*?文「(.*?)」"),
    ("wake", r"呼びかけ: 呼びかけと用件.*?文「(.*?)」"),
    ("tail", r"呼びかけ（文の終わり）と用件.*?文「(.*?)」"),
    ("fragment", r"切れ端.*?文「(.*?)」"),
]
ev = []
for f in LOGS:
    for line in open(f, encoding="utf-8", errors="replace"):
        m0 = re.match(r"\s*(\d+)ms ", line)
        for k, pat in KINDS:
            m = re.search(pat, line)
            if m:
                ev.append(dict(file=os.path.basename(f), ms=int(m0.group(1)) if m0 else -1, kind=k, text=m.group(1),
                               retry="聞き直し" in line))
                break
texts = [e["text"].replace("\t", " ") for e in ev]
out = subprocess.run([f"{T}/app-target/release/companion", "text-check"], input="\n".join(texts) + "\n",
                     capture_output=True, text=True).stdout
res = [l.split("\t") for l in out.splitlines() if l.count("\t") == 4]
assert len(res) == len(ev), (len(res), len(ev))
for e, r in zip(ev, res):
    e.update(head=r[1], tail=r[2], frag=r[3] == "true", ending=r[4])
os.makedirs(OUT, exist_ok=True)
with open(f"{OUT}/replay.jsonl", "w") as f:
    for e in ev: f.write(json.dumps(e, ensure_ascii=False) + "\n")

c = collections.Counter(e["kind"] for e in ev)
print("記録の文:", dict(c))
d = [e for e in ev if e["kind"] == "discard"]
lens = collections.Counter(min(len(e["text"]), 9) for e in d)
print("捨てた文の字数（9 は 9 字以上）:", dict(sorted(lens.items())))
print("捨てた文のうち、今なら文の終わりの呼びかけで受ける:", sum(e["tail"] != "-" for e in d))
print("捨てた文のうち、今なら頭の呼びかけで受ける（書き方を足した分など）:", sum(e["head"] != "-" for e in d))
w = [e for e in ev if e["kind"] == "window"]
print("窓の中で受けた文のうち、今なら切れ端として持っておく:", sum(e["frag"] for e in w), "/", len(w))
print("受けた文の話し終えの見立て:", dict(collections.Counter(e["ending"] for e in ev if e["kind"] != "discard")))
