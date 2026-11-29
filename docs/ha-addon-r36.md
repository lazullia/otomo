# HA 連携のアドオン（r36、2026-11-05）

Home Assistant（HA）のセンサーの変化を、相棒が自分から話すきっかけにする。**既定はオフ**で、`ha-bridge` を起動して本体に `--ext-events` を付けたときだけ動く。どちらも付けなければ、本体は今までとまったく同じに動く。

## 1. オーナーの決定（2026-11-05）
1. HA の実機は無い。最初は模擬サーバーで進め、後で Docker の HA に URL・トークン・エンティティ ID の設定だけで切り替えられる作りにする
2. 受け方は WebSocket。`ha-bridge` から外向きにつなぐので、Mac 側にポートは開けない
3. 座席センサーが on になったときは、前にその発話をしてから 30 分以上たったときだけ話す（`min_interval_s`）
4. 気温は下限だけで見る（例: 18℃ 未満）。言い直しを防ぐため、戻りの余裕（例: +1℃ で再武装）と冷却時間を持つ
5. 22:00〜07:00 は話さない。発話は 1 時間に 3 回まで
6. 会話中・発話中にイベントが来たら 20 秒だけ待ち、空いたら言う。期限が切れたものは捨てる

## 2. 構成
```
HA（模擬 / Docker）──WebSocket（ws://…/api/websocket、外向き）──> ha-bridge ──Unix ソケットに 1 行 JSON──> companion --ext-events
                                                                  （イベント側の抑制）                     （発話側の決まり → LLM → 声）
```
- **本体**（`desk_companion_app`、std のまま）: 足したのは汎用の入口 `--ext-events <ソケット>` とその決まりだけ。HA のことは知らない。1 行 JSON `{"source","kind","entity","value","ts","prompt","fallback","priority"}` を受ける（他のアドオンも同じ入口を使える）
- **`ha-bridge`**（新しい crate `desk_companion_ha`、別のバイナリ）: HA の WebSocket API（auth_required → auth → auth_ok / auth_invalid → get_states → subscribe_events state_changed）。今の値で初期化し、初期状態では話さない。自動でつなぎ直す（指数の待ち、1→60 秒）。ping / pong、断片化したフレーム、JSON でない文は捨てる
  - WebSocket は std だけで自前で書いた（クライアントのマスクあり）。**`Sec-WebSocket-Accept` の検証は省いた**（SHA-1 を書かないため。101 と `Upgrade: websocket` だけを見る）。`wss://`（TLS）は扱わない
  - 依存は `serde_json` だけ（本体がすでに同じ版を使っている。Cargo.lock に増える外の crate は無い）
- **抑制の分担**
  - イベント側（ha-bridge）: ちらつきの debounce、座席の `min_interval_s`、気温のヒステリシス（`below`・`rearm_margin`）と冷却（`cooldown_s`）
  - 発話側（本体）: 夜間の無音、1 時間の上限（実際に話した回数で数える）、待ち行列と TTL、会話中の扱い
- **発話**: 本体は、ルールの短い指示と値を、今の LLM（8081）に 1 文頼む（`llm::EXT_PROMPT`、15〜40 字）。失敗したとき、5 秒を超えたとき、10 字より短いとき（短い文は溶けやすい）は、ルールの決めた言い方にする。話した一言は、120 秒以内の次の話しかけの返事に「前の文」として添える（1 回だけ）。話しかけの途中・考え中・話している間は始めない（TTL まで待つ）。声を出している間はマイクを止める今の仕組みを通る

## 3. 本体のフラグ（すべて既定オフ。`--ext-` で始まり、今のフラグとは重ならない）
| フラグ | 既定 | 意味 |
|---|---|---|
| `--ext-events SOCK` | なし（オフ） | Unix ソケットで待ち受ける（0600。同じパスに普通のファイルがあれば消さずにエラー） |
| `--ext-quiet 22:00-07:00` | なし | この時間に話す順番が来たイベントは捨てる（`off` で無し） |
| `--ext-max-per-hour N` | 3 | 実際に話した回数で 1 時間に N 回まで。超えたら捨てる |
| `--ext-queue-ttl 秒` | 20 | 忙しい間に待つ上限。過ぎたら捨てる |
| `--ext-convo-hold 秒` | 30 | 最後のやり取りからこの秒数のうちは priority `low` を捨てる（`normal`・`high` は待つ） |

確かめ用には今の `--sim-clock HH:MM` と `--sim-speed` がそのまま効く（夜間の無音を昼に試せる）。

## 4. ha-bridge の設定（JSON）
例は `desk_companion_ha/ha-bridge.example.json`。**トークンは設定ファイルに書かない**（`token` を含む鍵があればエラーにする）。トークンは環境変数 `HA_TOKEN` か、リポジトリの外のファイル（`token_file`。権限が 0600 より広ければ警告）。トークンは記録・エラーに出さない。

形式に JSON を選んだ理由: 本体がすでに使っている `serde_json` だけで読め（新しい crate を増やさない）、ルールの並びのような入れ子を、自作の小さな形式より間違いなく書けるため。知らない鍵は誤記の見落としを防ぐためにエラーにする。

| 鍵 | 例 | 意味 |
|---|---|---|
| `url` | `ws://127.0.0.1:8123/api/websocket` | HA の WebSocket |
| `socket` | `/tmp/desk-companion-ext.sock` | 本体の `--ext-events` と同じパス |
| `token_file` | （任意）`~/.config/desk-companion/ha-token` | リポジトリの外。chmod 600 |
| `backoff_min_s` / `backoff_max_s` | 1 / 60 | つなぎ直しの待ち（倍々） |
| `ping_s` | 30 | ping の間隔。3 倍の間なにも届かなければつなぎ直す |
| `rules[].type` | `seat` / `temp_low` | |
| 座席 | `debounce_s` 2.5、`min_interval_s` 1800 | on が続いたら 1 回。前に出してから 30 分未満なら黙る。unavailable / unknown は状態を変えない |
| 気温 | `below` 18.0、`rearm_margin` 1.0、`cooldown_s` 1800 | 18.0 未満で 1 回。19.0 以上に戻ったら再武装。冷却の間は黙る |
| `prompt` / `fallback` / `priority` | | LLM への短い指示、決めた言い方（`{value}` を値に）、`high` / `normal` / `low` |

## 5. 動かし方（模擬 HA）
```
export T=$HOME/desk-companion
# 1) 模擬 HA（標準ライブラリだけ。ダミーのトークンで待つ）
MOCK_HA_TOKEN=dummy python3 ha_mock/mock_ha.py --port 8123 --script ha_mock/script-bridge.json
# 2) 本体（いつもの live.sh に足す）
./scripts/live.sh --ext-events /tmp/desk-companion-ext.sock --ext-quiet 22:00-07:00
# 3) ha-bridge（url を ws://127.0.0.1:8123/api/websocket にした設定の写しで）
#    r106: 写しはリポジトリの外に、自分だけが読める形で（家のセンサー名・規則が入る）
(umask 077; cp desk_companion_ha/ha-bridge.example.json ~/ha-bridge.json); chmod 600 ~/ha-bridge.json
HA_TOKEN=dummy target/release/ha-bridge --config ~/ha-bridge.json
```
統合の確かめ: `python3 ha_mock/test_integration.py target/debug/ha-bridge`（模擬 HA ＋ ha-bridge ＋ ダミーの受け側。時間は短縮）。

## 6. Docker の HA に切り替える（未検証）
**実機・実 HA・Docker の HA ではまだ確かめていない。** 替えるのは設定の 3 つだけ:
1. `url` を Docker の HA に（例 `ws://127.0.0.1:8123/api/websocket`）
2. トークン: HA の「プロフィール → セキュリティ → 長期アクセストークン」で作り、`HA_TOKEN` に入れるか、リポジトリの外のファイルに置いて chmod 600 にして `token_file` に書く
3. `rules[].entity` を、実際のエンティティ ID に（例 `binary_sensor.desk_seat`、`sensor.room_temperature`）

`docker compose` の例（**この作業では実行もイメージの取得もしていない**）:
```yaml
services:
  homeassistant:
    image: ghcr.io/home-assistant/home-assistant:stable
    volumes:
      - ./ha-config:/config
    ports:
      - "127.0.0.1:8123:8123"
    restart: unless-stopped
```
試しのセンサーが無いときは、HA の「設定 → デバイスとサービス → ヘルパー」で切り替え（input_boolean）・数値（input_number）を作り、`entity` をその ID にすれば、画面から状態を変えて試せる（`input_boolean` の state も "on"/"off"、`input_number` は "17.5" のような文字列）。
