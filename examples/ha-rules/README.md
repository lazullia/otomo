# ha-bridge の用途別サンプル

値は仮です。トークンはファイルに書きません。環境変数 `HA_TOKEN` か、リポジトリの外のファイル（`token_file`、権限 0600）を使います。中身の例は置きません。

起動の前に、つながずに確かめます。

```
ha-bridge --check-config <ファイル>
```

終了コードは、正常 0、警告だけ 0、エラー 2 です。くわしい鍵の表は `docs/ha-rules-config.md`。

本体の `--ext-*` は ha-bridge の JSON には書きません。下のコマンドは、ソケットのパスを JSON の `socket` と揃えてあります。

## (a) minimal.json

座席とおかえりだけ。

```
./scripts/live.sh --ext-events /tmp/desk-companion-ext.sock
HA_TOKEN=... ha-bridge --config examples/ha-rules/minimal.json
```

`--ext-quiet` などは付けない（本体の既定: 夜間の無音なし、1 時間 3 回、TTL 20 秒、会話ホールド 30 秒、暗い間は off、朝の例外は morning）。

## (b) all-rules.json

座席・おかえり・朝・座りっぱなし・寒さ・CO2・乾燥・気圧・暗さを全部有効。しきい値は仮。

```
./scripts/live.sh --ext-events /tmp/desk-companion-ext.sock \
  --ext-max-per-hour 3 --ext-queue-ttl 20 --ext-convo-hold 30
HA_TOKEN=... ha-bridge --config examples/ha-rules/all-rules.json
```

暗さの間引きと夜間の無音は、このサンプルでは付けていません（本体の既定のまま）。付けるなら night-friendly のフラグを足します。

## (c) night-friendly.json

朝の一言と暗さの通知だけを ha-bridge で有効にする。夜間に黙る・暗い間は間引く・朝だけ例外、は本体のフラグです。

```
./scripts/live.sh --ext-events /tmp/desk-companion-ext.sock \
  --ext-quiet 22:00-07:00 \
  --ext-quiet-exempt morning \
  --ext-dark-policy thin \
  --ext-max-per-hour 3 --ext-queue-ttl 20 --ext-convo-hold 30
HA_TOKEN=... ha-bridge --config examples/ha-rules/night-friendly.json
```

`--ext-quiet-exempt ""` にすると朝の例外はありません（r37 と同じく、朝の一言も夜間の無音で捨てます）。

## (d) test-clock.json

`clock.speed` 600（実 1 秒 = 10 分）と `start_unix`（2026-11-05 05:30 JST）。結合テストや、実 HA で待ち時間を縮めて試すとき用です。本番の実時間では `clock` を書きません。

ha-bridge の時計と、本体の `--sim-clock` / `--sim-speed` は別です。夜間の無音を本体側で試すときは本体の時計も合わせます。

```
./scripts/live.sh --ext-events /tmp/desk-companion-ext.sock --sim-clock 05:30 --sim-speed 600
HA_TOKEN=... ha-bridge --config examples/ha-rules/test-clock.json
```

模擬 HA のときは `HA_TOKEN` に、模擬サーバーへ渡したダミーと同じ文字列を入れます（リポジトリには書きません）。

## (e) room-air.json（r152）

SwitchBot 温湿度計（`sensor.co2sensa_wen_shi_du_ji_0c_temperature` / `sensor.co2sensa_wen_shi_du_ji_0c_humidity`）で部屋の寒さ（`temp_low` 18℃ 未満）・暑さ（`temp_high` 28℃ 超）・乾燥（`humidity_low` 35% 未満）だけを鳴らす構成です。

```
./scripts/live.sh --ext-events /tmp/desk-companion-ext.sock
HA_TOKEN=... ha-bridge --config examples/ha-rules/room-air.json
```

本番の設定（`$T/ha/ha-bridge.json`）には、反映のときに手で足します。

## 座りっぱなしの休憩うながし例（r153、メモ）

1 時間ごとの座りっぱなしで一度立って伸びをうながしたいときの `seat` ルール内の `sitting_long` 設定例です（実運用の設定は手で書き換えてください）。

```json
"sitting_long": {
  "enabled": true,
  "after_s": 3600,
  "repeat_s": 3600,
  "away_debounce_s": 120,
  "prompt": "長く座り続けている相手に、一度立って伸びをするよう短く休憩をすすめてください。",
  "fallback": "{value}分座りっぱなしだよ、少し立って伸びをしよう。"
}
```
