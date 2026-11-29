#!/usr/bin/env python3
"""r38 統合: 模擬 HA ＋ ha-bridge（時計 600 倍、01:50 JST から）＋ ダミーの受け側。朝の一言の時間帯（04:00-11:00）と起床の判定（離席 120 分）。

使い方: python3 test_morning_r38.py <ha-bridge のパス> [作業フォルダ]
期待（順に）: seat（02:00）→ return（03:50、105分(1時間45分)、時間帯の外）→ return（04:15、15分、離席は起床でない）→ morning（06:30、離席 130 分。室温・CO2 添え）
→ co2 → return（06:50、15分、1 日 1 回）。夜間の無音の判定は本体（単体テスト・Mac の通し）。
"""
import json, os, socket, subprocess, sys, tempfile, threading, time

HERE = os.path.dirname(os.path.abspath(__file__))
DUMMY = "dummy-mock-token-r38-not-real"


def main():
    bridge = sys.argv[1]
    work = sys.argv[2] if len(sys.argv) > 2 else tempfile.mkdtemp(prefix="r38-")
    os.makedirs(work, exist_ok=True)
    sock = os.path.join(work, "ext-r38.sock")
    cfg = json.load(open(os.path.join(HERE, "bridge-test-r38.json"), encoding="utf-8"))
    cfg["socket"] = sock
    conf = os.path.join(work, "bridge-test-r38.json")
    with open(conf, "w", encoding="utf-8") as f:
        json.dump(cfg, f, ensure_ascii=False)
    if os.path.exists(sock):
        os.remove(sock)
    srv = socket.socket(socket.AF_UNIX)
    got = []

    def recv():
        while True:
            c, _ = srv.accept()
            for line in c.makefile("r", encoding="utf-8"):
                got.append((time.time(), json.loads(line)))

    env = dict(os.environ, MOCK_HA_TOKEN=DUMMY)
    mock = subprocess.Popen([sys.executable, os.path.join(HERE, "mock_ha.py"), "--port", "18123", "--script", os.path.join(HERE, "script-r38.json")],
                            env=env, stderr=subprocess.PIPE, text=True)
    time.sleep(0.5)
    benv = {k: v for k, v in os.environ.items() if k != "HA_TOKEN"}
    benv["HA_TOKEN"] = DUMMY
    br = subprocess.Popen([bridge, "--config", conf], env=benv, stderr=subprocess.PIPE, text=True)
    # 受け側（本体の代わり）は ha-bridge の初期化より後に開く: 初期状態の暗さ（context）を、つながったときに渡し直すか
    time.sleep(0.3)
    srv.bind(sock)
    srv.listen(2)
    threading.Thread(target=recv, daemon=True).start()
    mock.wait(timeout=90)
    time.sleep(0.5)
    br.terminate()
    blog = br.stderr.read()
    mlog = mock.stderr.read()
    fires = [(g["kind"], g["value"]) for _, g in got]
    print("出たもの:", fires)
    want = [("seat", "on"), ("return", "105分(1時間45分)"), ("return", "15分"), ("morning", "室温17.5度、二酸化炭素800ppm"), ("co2", "1050"), ("return", "15分")]
    ok = True
    if fires != want:
        print("NG: 期待", want)
        ok = False
    by = {g["kind"]: g for _, g in got}
    checks = {
        "04:15 の短い離席は起床とみなさない": "起床とみなさない" in blog,
        "朝の決めた言い方に値を添えた": by.get("morning", {}).get("fallback", "") == "おはよう、今日もよろしくね。今は室温17.5度、二酸化炭素800ppmだよ。",
        "朝の一言は 1 回だけ": sum(1 for k, _ in fires if k == "morning") == 1,
        "トークンが記録に無い": DUMMY not in blog and DUMMY not in mlog,
    }
    for k, v in checks.items():
        print(("OK " if v else "NG ") + k)
        ok &= v
    for p in (sock, conf):
        if os.path.exists(p):
            os.remove(p)
    print("結果:", "OK" if ok else "NG")
    if not ok:
        print("--- ha-bridge ---\n" + blog + "\n--- mock ---\n" + mlog)
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main())
