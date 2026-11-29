#!/usr/bin/env python3
"""r36 統合: 模擬 HA ＋ ha-bridge ＋ ダミーの受け側（本体の --ext-events の代わりの Unix ソケット）。標準ライブラリだけ。

使い方: python3 test_integration.py <ha-bridge のパス> [作業フォルダ（ソケットと設定の写しを置く。既定は一時フォルダ）]
期待: 座席（ちらつきは黙る）→ 気温 17.5 → 気温 17.8（18.5 で再武装した後）→ つなぎ直し → 座席（6 秒の間を過ぎた）の 4 件。
初期状態・30 分（短縮 6 秒）未満の再オン・同じ下がり・unavailable/unknown・JSON でない文・つなぎ直しの初期化では出さない。
"""
import json, os, socket, subprocess, sys, tempfile, threading, time

HERE = os.path.dirname(os.path.abspath(__file__))
DUMMY = "dummy-mock-token-not-real"


def main():
    bridge = sys.argv[1]
    work = sys.argv[2] if len(sys.argv) > 2 else tempfile.mkdtemp(prefix="r36-")
    os.makedirs(work, exist_ok=True)
    global SOCK
    SOCK = os.path.join(work, "ext-test.sock")
    cfg = json.load(open(os.path.join(HERE, "bridge-test.json"), encoding="utf-8"))
    cfg["socket"] = SOCK
    conf = os.path.join(work, "bridge-test.json")
    with open(conf, "w", encoding="utf-8") as f:
        json.dump(cfg, f, ensure_ascii=False)
    if os.path.exists(SOCK):
        os.remove(SOCK)
    srv = socket.socket(socket.AF_UNIX)
    srv.bind(SOCK)
    srv.listen(2)
    got = []

    def recv():
        while True:
            c, _ = srv.accept()
            f = c.makefile("r", encoding="utf-8")
            for line in f:
                got.append((time.time(), json.loads(line)))

    threading.Thread(target=recv, daemon=True).start()
    env = dict(os.environ, MOCK_HA_TOKEN=DUMMY)
    mock = subprocess.Popen([sys.executable, os.path.join(HERE, "mock_ha.py"), "--port", "18123", "--script", os.path.join(HERE, "script-bridge.json")],
                            env=env, stderr=subprocess.PIPE, text=True)
    time.sleep(0.5)
    t0 = time.time()
    benv = {k: v for k, v in os.environ.items() if k != "HA_TOKEN"}
    benv["HA_TOKEN"] = DUMMY
    br = subprocess.Popen([bridge, "--config", conf], env=benv, stderr=subprocess.PIPE, text=True)
    mock.wait(timeout=60)
    time.sleep(0.5)
    br.terminate()
    blog = br.stderr.read()
    mlog = mock.stderr.read()
    fires = [(round(t - t0, 1), g["kind"], g["value"]) for t, g in got]
    print("出たもの:", fires)
    ok = True
    want = [("seat", "on"), ("temp_low", "17.5"), ("temp_low", "17.8"), ("seat", "on")]
    if [(k, v) for _, k, v in fires] != want:
        print("NG: 期待", want)
        ok = False
    checks = {
        "つなぎ直した": mlog.count("auth_ok（") >= 2,
        "JSON でない文を捨てた": "JSON でない" in blog,
        "30 分（短縮）未満で黙った": "秒未満）なので黙る" in blog,
        "同じ下がりで黙った": "同じ下がり" in blog,
        "unavailable/unknown で変えない": "unavailable/unknown" in blog,
        "ちらつきを捨てた": "ちらつき" in blog,
        "トークンが記録に無い": DUMMY not in blog and DUMMY not in mlog,
        "必要な項目がそろう": all(set(g) >= {"source", "kind", "entity", "value", "ts", "prompt", "fallback", "priority"} for _, g in got),
    }
    for k, v in checks.items():
        print(("OK " if v else "NG ") + k)
        ok &= v
    # トークンが違う → auth_invalid で止まる（つなぎ直さない）
    if os.path.exists(SOCK):
        os.remove(SOCK)
    mock = subprocess.Popen([sys.executable, os.path.join(HERE, "mock_ha.py"), "--port", "18123", "--script", os.path.join(HERE, "script-bridge.json")],
                            env=env, stderr=subprocess.PIPE, text=True)
    time.sleep(0.5)
    benv["HA_TOKEN"] = "wrong-dummy"
    br = subprocess.run([bridge, "--config", conf], env=benv, stderr=subprocess.PIPE, text=True, timeout=20)
    mock.kill()
    v = br.returncode == 3 and "auth_invalid" in br.stderr and "wrong-dummy" not in br.stderr
    print(("OK " if v else "NG ") + f"違うトークンは auth_invalid で止まる（終了コード {br.returncode}）")
    ok &= v
    for p in (SOCK, conf):
        if os.path.exists(p):
            os.remove(p)
    print("結果:", "OK" if ok else "NG")
    if not ok:
        print("--- ha-bridge ---\n" + blog + "\n--- mock ---\n" + mlog)
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main())
