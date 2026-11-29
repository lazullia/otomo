# ble-meter（SwitchBot の CO2 センサーを Mac の Bluetooth で読んで HA に書く）

HA の SwitchBot クラウド連携は、Meter Pro CO2 の気温・湿度・電池を 0 にする（2026-11-22。アプリには出ている）。HA は Mac の Docker の中なので Bluetooth を使えない。そこで Mac の上の小さな常駐 `ble-meter`（Swift、追加のライブラリなし）が、センサーの電波（BLE の広告）を聞き、HA の REST（`POST /api/states/<entity>`）でセンサーとして書く。つながない・センサーに書き込まない。

| HA の entity（`entity_prefix` が `sensor.desk_meter` のとき） | 中身 |
|---|---|
| `sensor.desk_meter_temperature` | 気温（℃、0.1 刻み） |
| `sensor.desk_meter_humidity` | 湿度（%） |
| `sensor.desk_meter_carbon_dioxide` | CO2（ppm） |
| `sensor.desk_meter_battery` | 電池（%） |

- 読み方は HA の公式 SwitchBot 連携（pyswitchbot の `adv_parsers/meter.py`）と同じ。今は形式 `5`（Meter Pro CO2）だけ読む
- 書くのは、初めて見たとき・前に書いてから `every_s`（既定 300 秒）・値が変わって `change_s`（既定 60 秒）あいたとき
- REST で作った entity は HA の再起動で消え、次に書くまで（`every_s` まで）無い。ha-bridge は値が来たときに初期化する
- `lost_s`（既定 1800 秒）見えなければ記録に 1 行。HA の値は古いまま残るが、ha-bridge は 6 時間より古い値を使わない（`rules::STALE_S`）
- トークンは `token_file` から読み、記録にも引数にも出さない。記録は値と HA の答え（ok / HTTP の数）だけ

## 用意

1. `zsh scripts/ble-meter-app.sh` で `$T/mic-app/BleMeter.app` を作る（`--self-test` を通してから。companion と同じ自分用の証明書で署名するので、作り直しても Bluetooth の許可は残る）
2. `open -W -n $T/mic-app/BleMeter.app --stdout /tmp/s.txt --args --scan 15` で mac を調べる。初めては Bluetooth の許可を聞かれる（システム設定 → プライバシーとセキュリティ → Bluetooth）
3. `$T/config/ble-meter.json`（例は `desk_companion_blemeter/ble-meter.example.json`、0600）を書き、`--check-config` で確かめる。`open` で立てるとき道は絶対パスで
4. run-all.sh は、設定が `enabled: true` なら `blemeter` を `open -W` で立てる（記録は `$T/logs/ble-meter-MMDD.log`）
5. ha-bridge の `temp_entity`・`co2_entity` と、気温・湿度・CO2 のルールの `entity` を `sensor.desk_meter_*` に替える

## 鍵

| 鍵 | 既定 | 中身 |
|---|---|---|
| `enabled` | false | true で動く |
| `mac` | 要る | センサーの mac（広告の中の値。`--scan` で出る） |
| `ha_url` | `http://127.0.0.1:8123` | HA |
| `token_file` | 要る | HA の長期トークンのファイル（/ で始まる道） |
| `entity_prefix` | `sensor.desk_meter` | entity の頭（小文字・数字・_） |
| `name` | 机の温湿度計 | HA の表示名の頭 |
| `every_s` / `change_s` / `lost_s` | 300 / 60 / 1800 | 秒（10〜86400） |

知らない鍵はエラー、`_` で始まる鍵は読まない。
