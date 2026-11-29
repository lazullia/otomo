#!/usr/bin/env python3
"""r37 統合: 模擬 HA ＋ ha-bridge（時計 600 倍）＋ ダミーの受け側。7 つのルールを台本 script-r37.json で通す。標準ライブラリだけ。

使い方: python3 test_rules_r37.py <ha-bridge のパス> [作業フォルダ]
期待（順に）: context bright（初期状態。話さない知らせ）→ co2 1050 → co2 1005 → humidity_low 29 → pressure_change 下降4.5ヘクトパスカル
→ seat → context dark → context bright → morning（室温・CO2 添え）→ sitting_long 90分(1時間30分) → return 15分 → context bright（つなぎ直しの初期化）。
受け側は ha-bridge の後に開く（初期状態の context を渡し直すか）。ヒステリシスの中の再超え・冷却・unavailable・短い離席・5 分の離席・つなぎ直しでは話さない。表示スクリプトも確かめる。
"""
import json, os, socket, subprocess, sys, tempfile, threading, time

HERE = os.path.dirname(os.path.abspath(__file__))
DUMMY = "dummy-mock-token-r37-not-real"


def viewer_check(work):
    p = os.path.join(work, "ext-sample.jsonl")
    rows = [
        {"t": 1, "time": "2026-11-05T09:00:00", "source": "ha", "kind": "co2", "entity": "sensor.room_co2", "result": "spoken", "reason": "llm", "chars": 18},
        {"t": 2, "time": "2026-11-05T09:01:00", "source": "ha", "kind": "humidity_low", "entity": "sensor.room_humidity", "result": "dropped", "reason": "dark", "chars": 0},
        {"t": 3, "time": "2026-11-05T09:02:00", "source": "ha", "kind": "return", "entity": "binary_sensor.desk_seat", "result": "spoken", "reason": "llm-fallback", "chars": 12, "text": "おかえり、戻ってきたね。"},
    ]
    with open(p, "w", encoding="utf-8") as f:
        for r in rows:
            f.write(json.dumps(r, ensure_ascii=False) + "\n")
        f.write("{broken\n")
    os.chmod(p, 0o644)
    r = subprocess.run([sys.executable, os.path.join(HERE, "..", "tools", "ext_log_view.py"), p, "-n", "2"], capture_output=True, text=True)
    os.remove(p)
    o = r.stdout
    return (r.returncode == 0 and "全 3 件（読めない行 1）" in o and "直近 2 件" in o and "co2 " not in o.split("種類別")[0]
            and "おかえり、戻ってきたね。" in o and "dropped dark" in o.replace("  ", " ").replace("  ", " ") and "0600" in r.stderr)


def main():
    bridge = sys.argv[1]
    work = sys.argv[2] if len(sys.argv) > 2 else tempfile.mkdtemp(prefix="r37-")
    os.makedirs(work, exist_ok=True)
    sock = os.path.join(work, "ext-r37.sock")
    cfg = json.load(open(os.path.join(HERE, "bridge-test-r37.json"), encoding="utf-8"))
    cfg["socket"] = sock
    conf = os.path.join(work, "bridge-test-r37.json")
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
    mock = subprocess.Popen([sys.executable, os.path.join(HERE, "mock_ha.py"), "--port", "18123", "--script", os.path.join(HERE, "script-r37.json")],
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
    want = [("context", "bright"), ("co2", "1050"), ("co2", "1005"), ("humidity_low", "29"), ("pressure_change", "下降4.5ヘクトパスカル"),
            ("seat", "on"), ("context", "dark"), ("context", "bright"), ("morning", "室温19度、二酸化炭素1005ppm"),
            ("sitting_long", "90分(1時間30分)"), ("return", "15分"), ("context", "bright")]
    ok = True
    if fires != want:
        print("NG: 期待", want)
        ok = False
    by = {g["kind"]: g for _, g in got}
    checks = {
        "ヒステリシスの中の再超えで黙った": "同じ超えの続き" in blog,
        "冷却の中で黙った": "冷却時間の中" in blog,
        "unavailable で変えない": "unavailable/unknown" in blog,
        "短い離席は座り続け": "短い離席" in blog,
        "5 分の離席は従来の座席の判定で黙った": "秒未満）なので黙る" in blog,
        "つなぎ直した（初期化で話さない）": mlog.count("auth_ok（") >= 2,
        "朝の決めた言い方に値を添えた": by.get("morning", {}).get("fallback", "") == "おはよう、今日もよろしくね。今は室温19度、二酸化炭素1005ppmだよ。",
        "気圧の決めた言い方": by.get("pressure_change", {}).get("fallback", "") == "気圧が4.5ヘクトパスカル下がったよ、体調に気をつけてね。",
        "気圧の頼みは数字と単位を一言に入れる": "何ヘクトパスカル上がったか下がったかを、数字で一言に入れて" in by.get("pressure_change", {}).get("prompt", ""),
        "座りっぱなしの決めた言い方は分の数のまま": by.get("sitting_long", {}).get("fallback", "") == "90分座りっぱなしだよ、少し立って休もう。",
        "優先度（乾燥は low・朝は normal）": by.get("humidity_low", {}).get("priority") == "low" and by.get("morning", {}).get("priority") == "normal",
        "確かめ用の時計を記録": "600 倍" in blog,
        "受け側が後から開いても初期状態の暗さを渡し直した": "本体のソケットにつながらない" in blog and fires[:1] == [("context", "bright")],
        "トークンが記録に無い": DUMMY not in blog and DUMMY not in mlog,
        "必要な項目がそろう": all(set(g) >= {"source", "kind", "entity", "value", "ts", "prompt", "fallback", "priority"} for _, g in got),
        "表示スクリプト（直近 N 件・種類別・理由別・権限の注意）": viewer_check(work),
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
