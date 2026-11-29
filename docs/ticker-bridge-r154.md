# r154: 株の値動き連携アドオン `ticker-bridge`（既定オフ）

`ha-bridge` / `cal-bridge` / `mail-bridge` と同じ形の別アドオン。
Tech Ticker アプリが書き出すスナップショット JSON（秘密情報なし）を監視し、大きく動いた銘柄を本体の `--ext-events` Unix ソケットへ 1 行 JSON で渡す。

## できること
- `market_open == true` かつスナップショットが `max_age_s`（既定 900 秒）以内のときだけ判定する。
- `|change_pct| >= threshold_pct`（既定 3.0%）になった銘柄を、同じ `session_day` につき 1 回だけ通知する（上げ・下げとも）。
- **夜間の無音（既定 `22:00-07:00` JST）**:
  - 米国市場の通常取引時間（~23:30-06:00 JST）は本体の `--ext-quiet 22:00-07:00` の内側に入るため、夜間は本体へ送らず、動いた銘柄と最新の騰落率をブリッジ側で覚えておく。
  - 無音が明けた最初の確認時に `digest: true` なら、`stock_digest` を 1 件だけ送る（値動きの大きい順に最大 4 銘柄、例: `NVDA +4.1%、TSLA -3.5%`）。
  - 12 時間を超えた未送信のまとめは破棄する。
- 無音時間帯の外で動いた場合は即座に `stock_move` を送る（例: `NVDA +3.8%`）。
- 記録（標準エラー）には件数・銘柄名・種別のみを出し、株価や騰落率は出さない。

## イベントの形（1 行 JSON）
```json
{"source":"ticker","kind":"stock_move","entity":"ticker.NVDA","value":"NVDA +3.8%","ts":1763150000.0,"prompt":"相手が見ている株の銘柄が大きく動いたことを、銘柄名と上げ下げの幅だけ短く伝えてください。売買のすすめはしないでください。","fallback":"NVDAが3.8%上がったよ。大きく動いてるね。","priority":"normal"}
```
- `stock_digest`: `entity` は `"ticker.digest"`、`fallback` 既定は `"昨夜の株は、{say}よ。"`（例: 「昨夜の株は、NVDAが4.1%上がって、TSLAが3.5%下がったよ。」）。
- 本体（`desk_companion_app`）側では `ext.rs`（`llm_record` でのラベル付けと `+`/`-`/`%`/`.` の読み替え）・`memory/mod.rs`（`EXT_KINDS` に `"ticker" => "株"`）・`run/prompt.rs`（`notice_label`）に対応を追加している。

## 有効にする手順
1. **Tech Ticker 側**: `config.json` に `"snapshotFile"` を設定し、スナップショット JSON の書き出し先を指定する。
2. **ticker-bridge の設定を用意**: `desk_companion_ticker/ticker-bridge.example.json` を `$T/config/ticker.json` にコピーし、`"enabled": true` と `"snapshot_file"`（手順 1 のパス）を設定する（必要なら `"state_file"` も設定、権限 `0600` で保存される）。
3. **確認**:
   ```zsh
   ticker-bridge --check-config $T/config/ticker.json
   ticker-bridge --config $T/config/ticker.json --dry-run
   ticker-bridge --config $T/config/ticker.json --once --stdout
   ```
4. **常駐**: 公式の `autostart/run-all.sh` は `keep ticker &` で `$T/config/ticker.json` の ticker-bridge を立て、落ちたら立て直す。

## 設定の鍵（JSON。知らない鍵はエラー）
| 鍵 | 既定 | 意味 |
|---|---|---|
| `enabled` | `false` | `false` なら何もしないで終わる |
| `snapshot_file` | （必須） | Tech Ticker が書くスナップショット JSON のパス |
| `socket` | `"/tmp/desk-companion-ext.sock"` | 本体の `--ext-events` ソケット |
| `poll_s` | `60` | 確認間隔（秒、1 以上） |
| `threshold_pct` | `3.0` | 発火する `|change_pct|` のしきい値（%） |
| `max_age_s` | `900` | `written_at` / `updated_at` の鮮度上限（秒） |
| `symbols` | `null` | 対象銘柄の配列（`null` なら全銘柄） |
| `quiet` | `"22:00-07:00"` | ブリッジ側の無音時間帯（`null` または `"off"` で無効） |
| `utc_offset_min` | `540` | 地域時刻の時差（分。540 = JST） |
| `state_file` | `null` | 発火済み・保留まとめを保存するファイル（0600） |
| `digest` | `true` | 無音明けに `stock_digest` を送るか |
| `priority` | `"normal"` | `low` / `normal` / `high` |
| `prompt` / `fallback` | 既定文 | `stock_move` の頼みと決めた言い方（`{value}`＝`NVDA +3.8%`、`{say}`＝`NVDAが3.8%上がった` を置換） |
| `digest_prompt` / `digest_fallback` | 既定文 | `stock_digest` の頼みと決めた言い方（`{value}`・`{say}` を置換） |
| `clock` | 実時刻 | `{"speed": ..., "start_unix": ...}`（確かめ用） |

## r157 の追加: AI の利用枠の一言（`quota`、既定オフ）
スナップショットに任意の `quotas` / `quotas_updated_at` があり、`quota.enabled: true` のときだけ、Antigravity / Claude Code の利用枠の残りが `quota.threshold_pct`（既定 30%）以下になったら `quota_low`（`source: "quota"`）を 1 回送る。夜間はまとめて明けに `quota_digest`。株の判定・既定は変えていない。くわしくは [ticker-quota-r157.md](ticker-quota-r157.md)。
