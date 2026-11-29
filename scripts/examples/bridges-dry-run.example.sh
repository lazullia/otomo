#!/bin/sh
# r56: ブリッジの「送らない」確かめの例。読み物。このままでは何もしない（最後の行で止まる）。
# 本体（companion）へは何も送らない。sudo / launchctl / tccutil / caffeinate は呼ばない。秘密は引数にも出力にも載せない。
#
# 順番は小さいものから。どれも標準出力は数・種類・時刻（または匿名 ID・理由コード）だけ。
#
# 1) ネットワークなし（scripts/live-stack-check.sh と同じ）
#    mail-bridge --check-config /Users/example/config/mail.json
#    cal-bridge  --check-config /Users/example/config/cal.json
#    ha-bridge   --check-config /Users/example/config/ha.json
#
# 2) 1 回取りに行って判定だけ（送らない）
#    mail-bridge --config /Users/example/config/mail.json --dry-run
#    #   IMAP なら 1 回つなぐ。件名・本文・アドレスは出さない
#    cal-bridge  --config /Users/example/config/cal.json --dry-run --hours 24
#    #   ICS を 1 回取る（url_env / url_file なら curl で 1 回）。この先 24 時間に渡すはずの
#    #   「+HH:MM  kind  value」と数だけ。URL・予定名は出さない。enabled: false でも動く。取れなければ終了 3
#
# 3) HA はつながない dry-run（トークンを読まない。HA_TOKEN が無くてよい）
#    ha-bridge --config /Users/example/config/ha.json --dry-run
#    #   ルールの数・種類・見る entity の数
#    ha-bridge --config /Users/example/config/ha.json --dry-run --replay ha_mock/script-bridge.json
#    #   模擬 HA の台本を、本番と同じルールに通して「+秒  ルール  kind  value」を出す。
#    #   本物の HA の値で試すのではない（台本は自分で書く。形は ha_mock/script-*.json）
#
# 4) 本体へ 1 回だけ渡す（companion が --ext-events で待ち受けているとき。ここからは実際に話しうる）
#    mail-bridge --config /Users/example/config/mail.json --once
#    cal-bridge  --config /Users/example/config/cal.json --once
#    #   cal は今の時刻で 1 回だけ判定する。10 分前の窓（grace 90 秒）の外なら何も渡さずに終わる
echo "これは例です。docs/live-runbook-r51.md の 3 章を見て、オーナーが自分のパスで 1 つずつ動かしてください。" >&2
exit 1
