#!/usr/bin/env python3
"""r37: 本体の `--ext-log`（JSONL）を見る。標準ライブラリだけ。読むだけで、ファイルは変えない。

使い方: python3 tools/ext_log_view.py FILE [-n 20]
  直近 N 件（時刻・結果・理由・種類・字数、--log-text で書いた本文があれば本文）と、種類別・理由別の件数を出す。
  ログはリポジトリの外に置き、権限 0600 のまま扱う（0600 でなければ注意を出す）。
"""
import argparse, collections, json, os, stat, sys


def main(argv=None):
    ap = argparse.ArgumentParser(description="--ext-log の表示（直近 N 件と件数）")
    ap.add_argument("file")
    ap.add_argument("-n", type=int, default=20, help="直近の件数（既定 20）")
    a = ap.parse_args(argv)
    try:
        mode = stat.S_IMODE(os.stat(a.file).st_mode)
    except OSError as e:
        print(f"読めない: {e.strerror}", file=sys.stderr)
        return 2
    if mode & 0o077:
        print(f"注意: 権限が {oct(mode)}（0600 にしてください）", file=sys.stderr)
    rows, bad = [], 0
    with open(a.file, encoding="utf-8", errors="replace") as f:
        for line in f:
            line = line.strip()
            if not line:
                continue
            try:
                rows.append(json.loads(line))
            except ValueError:
                bad += 1
    print(f"全 {len(rows)} 件（読めない行 {bad}）。直近 {min(a.n, len(rows))} 件:")
    for r in rows[-a.n:] if a.n > 0 else []:
        body = f"「{r['text']}」" if "text" in r else ""
        print(f"  {r.get('time', '?')}  {r.get('result', '?'):7}  {r.get('reason', ''):12}  "
              f"{r.get('kind', '?'):15}  {r.get('chars', 0):>3} 字 {body}".rstrip())
    by_kind = collections.Counter((r.get("kind", "?"), r.get("result", "?")) for r in rows)
    by_reason = collections.Counter((r.get("result", "?"), r.get("reason", "")) for r in rows)
    print("種類別:")
    for k in sorted({k for k, _ in by_kind}):
        print(f"  {k:15} 話した {by_kind[(k, 'spoken')]:>3}  捨てた {by_kind[(k, 'dropped')]:>3}")
    print("理由別:")
    for (res, why), n in sorted(by_reason.items()):
        print(f"  {res:7} {why:12} {n:>3}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
