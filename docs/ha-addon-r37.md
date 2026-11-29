# r37: HA アドオンの追加ルール（r36 の続き）

r36（`docs/ha-addon-r36.md`）の上に 7 つのルールを足した。**どれも既定は無効**（設定の `enabled: true` のときだけ）。設定なし・
フラグなしなら r36 と同じふるまい。値はどれも**仮**（下の表）。トークンは r36 と同じく設定・記録に出さない。

## 分担（r36 と同じ）
- ha-bridge（`desk_companion_ha`）: イベント側の抑制（debounce・最小間隔・ヒステリシス・冷却・窓・離席の判定・1 日 1 回）
- 本体（`--ext-events`）: 発話側の方針。**新しい種類も全部ここを通る**: 夜間の無音（`--ext-quiet`）・1 時間の上限
  （`--ext-max-per-hour`、既定 3）・待ちの TTL（`--ext-queue-ttl`、既定 20 秒）・会話ホールド（`--ext-convo-hold`、low を捨てる）、
  r37 の暗い間の方針（`--ext-dark-policy`）
- 初期状態（get_states）・つなぎ直しの後の再取得では話さない。unavailable / unknown・読めない値は状態を変えない

## 仮値の一覧（設定の鍵と既定）
| ルール（type / 鍵） | 既定の有効 | しきい値 | 戻りの幅（ヒステリシス） | 窓 | 冷却・間隔 | priority |
|---|---|---|---|---|---|---|
| CO2（`co2`） | 無効 | `above` 1000 ppm（超えたら） | `rearm_margin` 100（900 未満で再待機） | — | `cooldown_s` 1800 | normal |
| 乾燥（`humidity_low`） | 無効 | `below` 30 %（未満で） | `rearm_margin` 5（35 以上で再待機） | — | `cooldown_s` 3600 | low |
| 気圧の急変（`pressure_change`） | 無効 | `delta` 4 hPa（上がり・下がり） | —（話したら履歴を今の値から数え直す） | `window_s` 10800（3 時間、メモリの中） | `cooldown_s` 10800 | normal |
| 座りっぱなし（seat の `sitting_long`） | 無効 | `after_s` 5400（90 分） | 離席の debounce `away_debounce_s` 120 | — | 再通知 `repeat_s` 5400 | normal |
| おかえり（seat の `return`） | 無効 | 離席 `after_s` 600（10 分）以上 | — | — | 座席の最小間隔は使わない | normal |
| 朝の一言（seat の `morning`） | 無効 | その日最初の「起床」の座席 on（r38: 離席 `min_away_s` 7200 秒以上。分からないときは `unknown_away_ok` true で許す） | — | `window` 04:00-11:00（r38。r37 は 07:00-11:00。`utc_offset_min` 540） | 1 日 1 回（任意で `state_file`） | normal |
| 暗さ（`dark`） | 無効 | 照明 off、または照度 `lux_below` 未満 | — | — | —（変わったときだけ渡す） | （話さない） |
| 座席（r36 `seat`） | 有効 | debounce 2.5 秒 | — | — | `min_interval_s` 1800 | 設定 |
| 気温の下がり（r36 `temp_low`） | 有効 | `below` 18 | `rearm_margin` 1.0 | — | `cooldown_s` 1800 | 設定 |

各ルールの `prompt`・`fallback`・`priority` は書かなければ既定（`config::defaults`）。決めた言い方は `{value}`（値）、気圧は `{dir}`（上がった・下がった）、
朝は `{extra}`（「今は室温 17.5 度、二酸化炭素 820ppm だよ。」。分からない値は添えない）を置き換える。LLM へは値の小数点を「点」で渡す（r36 と同じ）。

## 座席まわりの優先順位（1 回の「on」で話すのは 1 つまで）
| 順 | 条件 | 出すもの | 座席の最後の時刻 |
|---|---|---|---|
| 0 | `away_debounce_s`（120 秒）以内に戻った（座りっぱなしが有効なとき） | 何も出さない（座り続け） | 変えない |
| 1 | 朝の時間帯（04:00-11:00）で、その日まだ朝の一言を出しておらず、離席が 120 分以上（または分からない） | `morning`（室温・CO2 を添える。本体の夜間の無音の例外） | 更新 |
| 2 | 離れていた時間が `return.after_s`（10 分）以上 | `return`（おかえり。最小間隔 30 分は使わない） | 更新 |
| 3 | それ以外（離れた長さが分からない・10 分未満） | 従来の `seat`（前回から 30 分以上なら） | 更新 |
| — | 座ったまま `after_s`（90 分）、以後 `repeat_s` ごと | `sitting_long` | 変えない |
| — | 座席 off | 何も出さない（離席の時刻を覚えるだけ） | 変えない |

どれも本体の方針（夜間の無音・1 時間の上限・TTL・会話ホールド・暗さ）の対象。ただし r38 から**朝の一言だけは夜間の無音の例外**（下の節）。

## 朝の一言の夜間の無音の例外（r38、オーナーの回答 11/5）
- 本体 `--ext-quiet-exempt kind,...`（既定 `morning`）。夜間の無音（`--ext-quiet`）の時間でも、この kind だけは捨てない。`--ext-quiet-exempt ""` で例外なし（r37 と同じ）
- 免除は夜間の無音だけ。1 時間の上限（回数にも数える）・待ちの TTL・会話ホールド・暗い間の thin（1 時間 1 回）はそのまま
- 記録（`--ext-log`）には `"quiet_exempt": true` が付く（話した・その後で上限などで捨てた、のどちらも）
- 「朝」の見直し: 時間帯の既定を 04:00-11:00 に広げ（07:00 前に起きた日も入れる）、深夜の誤発話を避けるために
  **離席 `min_away_s`（仮 120 分）以上の後の最初の座席だけ**を起床とみなす。ha-bridge の起動直後など離席の長さが分からないときは
  `unknown_away_ok`（仮 true）で許す（起動し直した朝に一言が出ないより、出るほうを選んだ）。短い離席なら従来どおり おかえり / 座席（夜間なら本体が捨てる）
- 「今日の朝は済み」は ha-bridge が本体のソケットに書けた時点で付く。本体が上限・TTL・暗い間などで捨てても取り消さない（ha-bridge には分からない）。
  ソケットに書けなかったときだけ取り消す（r38）

| 場面（実際に確かめた） | ふるまい |
|---|---|
| 04:00 以降、120 分以上の離席の後に座る（夜間の無音の中） | 朝の一言を話す（`quiet_exempt`） |
| 02:00・03:50 の座席 | 時間帯の外なので 座席 / おかえり → 夜間の無音で捨てる |
| 04:15、離席 15 分 | 起床とみなさない（おかえり → 夜間なら捨てる） |
| 前日から座り続けて 04:00 を過ぎる | 座席 on の出来事が無いので出ない |
| 1 日 1 回の日付 | `utc_offset_min` の地域の日付（JST の 0 時で替わる） |
| HA につなぎ直した直後 | 初期化（get_states）では話さない。座席が off のまま初期化されたら、その時刻を離席の始まりとする（短く見積もる） |
| 夜間の CO2・乾燥・気圧・座りっぱなし・おかえり・寒さ | 夜間の無音で捨てる（免除は morning だけ） |
| 夜間かつ暗い（thin） | 朝の一言は通る。暗い間の 1 時間 1 回の制限は効く |

## 暗い間の方針（`--ext-dark-policy off|thin`、既定 off）
- ha-bridge は照明・照度を kind `context`（value `dark` / `bright`）で渡す（初期状態でも渡す。話す知らせではない）。本体は entity ごとに覚え、どれかが暗ければ「暗い」
- `off`（既定）: 暗さを見ない（r36 と同じ）
- `thin`（間引き）: 暗い間は `return`・`morning`・priority `high`（r36 の気温の下がりなど）だけを通し、それも 1 時間に 1 回まで（`--ext-max-per-hour` と小さいほう）。
  ほかの種類（co2・humidity_low・pressure_change・sitting_long・seat）は捨てる（記録の理由 `dark`）
- 「抑止（全部止める）」でなく「間引き」にした理由: 暗い部屋に帰ってきたときの「おかえり」と朝の一言は、暗いときこそ意味がある。
  寒さ（high）は安全側で通す。一方で、寝ている・休んでいる可能性があるので回数は 1 時間 1 回に絞る
- ドア（開閉センサー）は使っていない（帰宅の挨拶はもともと暗くても通すので、補助は要らないと判断）

## 発話の記録（`--ext-log FILE`、既定オフ）と表示
- 1 行 1 件の JSON: `t`（UNIX 秒）・`time`（地域の時刻）・`source`・`kind`・`entity`・`result`（spoken / dropped）・`reason`・`chars`
  - reason: 捨てた `quiet` / `cap` / `ttl` / `dark` / `hold` / `present`（席で話していた） / `overflow`、話した `llm`（LLM の文）/ `llm-fallback`（決めた言い方）
  - 本文 `text` は `--log-text` のときだけ（既定は字数だけ）。トークンは本体が持たないので出ない
- ファイルは 0600 で作る（リポジトリの外に置く）。表示: `python3 tools/ext_log_view.py FILE [-n 20]`（直近 N 件、種類別・理由別の件数。0600 でなければ注意）

## 確かめ用の時計（ha-bridge）
- 設定の `"clock": {"speed": 600, "start_unix": …}` で 600 倍（実 1 秒 = 10 分）。90 分・3 時間を実時間で待たずに確かめる（`ha_mock/test_rules_r37.py`）。既定は実時間

## Docker の HA での entity の例（実行はしない）
`ha-bridge.example.json` の entity を自分の HA の entity_id に替え、使うルールだけ `"enabled": true` にする。例:
```json
{"name": "co2", "type": "co2", "enabled": true, "entity": "sensor.living_co2"},
{"name": "dry", "type": "humidity_low", "enabled": true, "entity": "sensor.living_humidity"},
{"name": "pressure", "type": "pressure_change", "enabled": true, "entity": "sensor.living_pressure"},
{"name": "light", "type": "dark", "enabled": true, "entity": "sensor.living_illuminance", "lux_below": 30}
```
座席のルールに `"return": {"enabled": true}`・`"morning": {"enabled": true, "window": "04:00-11:00", "min_away_s": 7200, "temp_entity": "sensor.living_temperature", "co2_entity": "sensor.living_co2", "state_file": "/Users/you/.config/desk-companion/morning-state"}`・`"sitting_long": {"enabled": true}` を足す。
HA の起動・トークンの作り方は `docs/ha-addon-r36.md`。本体は例えば
`--ext-events /tmp/desk-companion-ext.sock --ext-quiet 22:00-07:00 --ext-quiet-exempt morning --ext-dark-policy thin --ext-log ~/desk-companion-ext.jsonl`。

## 未確認
実 HA・Docker の HA・実センサー（CO2・湿度・気圧・照度）の癖や更新の間隔、耳での聞こえ方（「ppm」「ヘクトパスカル」の読み）。
