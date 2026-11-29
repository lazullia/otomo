# r157: ticker-bridge に AI の利用枠の一言（`quota`、既定オフ）

r154 の `ticker-bridge`（[ticker-bridge-r154.md](ticker-bridge-r154.md)）に、Antigravity / Claude Code の利用枠の残りが少なくなったときの一言を足した。
株の判定・既定値・状態ファイルの株の部分は変えていない。`quota.enabled` が `false`（既定）なら枠は一切見ない。

## スナップショットの追加（`version` は 1 のまま）
Tech Ticker が、株のスナップショットに次の 2 つの鍵を任意で書く。無ければ今までどおり株だけを読む。

```json
{
  "version": 1,
  "written_at": 1763150000.0,
  "updated_at": 1763150000.0,
  "market_open": false,
  "session_day": "2026-11-13",
  "quotes": [],
  "quotas_updated_at": 1763150000.0,
  "quotas": [
    {"source": "agy", "pool": "gemini", "window": "week", "label": "Antigravity 通常 週", "remaining_pct": 90, "resets_at": 1763600000.0},
    {"source": "claude_code", "pool": "claude", "window": "5h", "label": "Claudeの5時間枠", "remaining_pct": 15}
  ]
}
```

- `source`: `"agy"` か `"claude_code"` だけ。ほかはその 1 件を飛ばす。
- `pool` / `window`: 英数字と `_` `-` の 16 文字まで（小文字にそろえる）。同一性は `source:pool:window`。
- `label`: 声で読む短い日本語（20 文字まで）。無い・長すぎる・制御文字や `/` `\` `:` `{` `}` `<` `>` `@` を含むときは識別子から作る（`claude_code:claude:5h` → 「Claudeの5時間枠」、`agy:gemini:week` → 「Antigravity geminiの週枠」）。
- `remaining_pct`: 0〜100 の有限の数（小数可、声と値は整数%に丸める）。範囲外・数でない・欠けはその 1 件を飛ばす。
- `resets_at`: 枠が戻る Unix 秒（任意）。
- 1 回に読むのは 32 件まで。同じ識別子の 2 件目は飛ばす。`quotas` が配列でない・`quotas_updated_at` が数でないときも株の読みは失敗させない（枠は無いものとする）。飛ばした件数だけを記録に出す。
- 知らない鍵は読まない。秘密・エラー文・コマンドの出力・パス・トークンは書かない前提で、仮に入っていても記録・イベントには出さない（識別子と丸めた残量と label だけを使う）。

## 判定
- 新しさ: `quotas_updated_at` があり、今から `quota.max_age_s`（既定 1800 秒）以内のときだけ見る。株の `written_at` / `updated_at` とは独立（株が古くても枠は見る、逆も同じ）。市場が開いているかは見ない。
- 残量が `quota.threshold_pct`（既定 30）**以下**になったら 1 回だけ `quota_low` を送る。同じ `source:pool:window` は再武装するまで繰り返さない。
- 再武装: 残量が `threshold_pct + rearm_margin`（既定 30 + 10 = 40）以上に戻った読み、または知らせたときの `resets_at` より後の `quotas_updated_at` の読み。再武装した読みでまだ少なければ、その場でもう 1 回送る。
- 夜間の無音（株と同じ `quiet`、既定 22:00-07:00）の間は送らない。
  - `quota.digest: true`（既定）: 少なくなった枠を識別子と整数%だけ覚え、無音の間の新しい読みで最新の残量に直す（戻った枠は外す）。明けた最初の確認で `quota_digest` を 1 回（残量の少ない順に最大 4 件、本体の 80 文字に収まらなければ残量の多い方から外す）。12 時間を超えたまとめは捨てる。
  - `quota.digest: false`: 覚えず・発火済みにもしないので、明けの新しい読みでまだ少なければ個別に `quota_low` を送る。
- 本体の `--ext-events` の決まり（無音・1 時間 3 回まで・会話中は待つか捨てる）はそのまま効く。本体に新しい抑制は足していない。

## イベントの形（1 行 JSON）
```json
{"source":"quota","kind":"quota_low","entity":"quota.claude_code.claude.5h","value":"Claudeの5時間枠 15%","ts":1763150000.0,"prompt":"相手が使っているAIの利用枠の残りが少なくなったことを、どの枠かと残りの割合だけ短く伝えてください。買い足しや契約のすすめはしないでください。","fallback":"Claudeの5時間枠が15%まで減ったよ。","priority":"normal"}
```
- `source` は `"quota"`（株は今どおり `"ticker"`）。本体の記憶で「枠」と数えるため。
- `quota_digest`: `entity` は `"quota.digest"`、`value` は「Antigravity argonの5時間枠 3%、Claudeの5時間枠 9%」、`fallback` 既定は「枠の残りが少ないのは、{say}よ。」（例: 「枠の残りが少ないのは、Antigravity argonの5時間枠が3%、Claudeの5時間枠が9%よ。」）。
- 置き換え: `{value}` は値そのもの、`{say}` は声の言い方（個別は「Claudeの5時間枠が15%まで減った」、まとめは「…が3%、…が9%」）。
- 本体（`desk_companion_app`）: `ext.rs` の `llm_record` に種類の名前（`quota_low` → 「AIの利用枠の残りの少なさ」、`quota_digest` → 「夜のあいだに少なくなったAIの利用枠の残り」）と、株と同じ読み替え（`15%` → `15パーセント`）。`memory/mod.rs` の `EXT_KINDS` に `"quota" => "枠"`、`run/prompt.rs` の `notice_label` に `quota`。ほかの知らせの言い方は変えていない。

## 設定（`quota` の入れ子。知らない鍵はエラー）
| 鍵 | 既定 | 意味 |
|---|---|---|
| `quota.enabled` | `false` | `false` なら枠は一切見ない（株だけの動きはビット単位で同じ） |
| `quota.threshold_pct` | `30` | 残量%がこれ以下なら少ない（0 より大きく 100 以下） |
| `quota.rearm_margin` | `10` | `threshold_pct + rearm_margin` 以上に戻ったら再武装（0 より大きい） |
| `quota.max_age_s` | `1800` | `quotas_updated_at` の鮮度上限（秒。株の `max_age_s` とは別） |
| `quota.digest` | `true` | 無音明けに `quota_digest` を 1 回送るか |
| `quota.priority` | `"normal"` | `low` / `normal` / `high`（株の `priority` とは別） |
| `quota.prompt` / `quota.fallback` | 既定文 / `"{say}よ。"` | `quota_low` の頼みと決めた言い方 |
| `quota.digest_prompt` / `quota.digest_fallback` | 既定文 / `"枠の残りが少ないのは、{say}よ。"` | `quota_digest` の頼みと決めた言い方 |

全体の `enabled` が `false` なら今どおり何もしないで終わる。

## 状態ファイル
株と混ざらない鍵を足す（どれも空なら鍵ごと書かないので、枠がオフの状態ファイルは r154 とバイト単位で同じ）。権限は今どおり 0600。
- `quota_fired`: `[{"id":"claude_code:claude:5h","resets_at":1763160000.0}]`（知らせた枠の識別子と戻る時刻）
- `quota_pending` / `quota_pending_ts`: `[{"id":"agy:gemini:week","pct":12}]`（夜間に少なくなった枠の識別子と整数%）
- label・残量の系列・秘密は持たない。まとめの label はそのときのスナップショット（無ければ識別子）から作る。

## 記録（標準エラー）
種類・識別子・件数だけ。例: 「渡した: quota_low (quota.claude_code.claude.5h、1 件)」「枠の読みを 2 件飛ばした（形が違う）」「枠を 1 件再武装した」「12 時間を過ぎたため保留中の枠のまとめを破棄した」。`--dry-run` は `quota.enabled` のときだけ「枠: N 件（飛ばした N 件）、fresh: …、保留: N 件」を足す。

## 有効にする手順（オーナーの手で）
1. **Tech Ticker 側**: 株のスナップショットに `quotas_updated_at` と `quotas`（上の形）を書き出すようにする（別担当）。
2. **ticker-bridge の設定**: `$T/config/ticker.json` に `"quota": {"enabled": true}` を足す（ほかの鍵は既定でよい。例は `desk_companion_ticker/ticker-bridge.example.json`）。
3. **確認**:
   ```zsh
   ticker-bridge --check-config $T/config/ticker.json   # 「AI の利用枠: オン（しきい値 30%、…）」
   ticker-bridge --config $T/config/ticker.json --dry-run
   ```
4. **反映**: ticker-bridge と companion（本体の種類の名前・読み替え・記憶の「枠」のため）を作り直し、常駐を立て直す。`autostart/run-all.sh` は変えていない。

## 実機で確かめていないこと
- Tech Ticker が実際に書く `quotas` の値（`pool` / `window` の名前、`resets_at` の有無、更新の間隔が 30 分以内か）。
- 本体の 1 時間 3 回の上限の中で、株と枠の知らせが重なったときの順。
- 声で読んだときの label（「Antigravity 通常 週」など）の聞こえ方。
