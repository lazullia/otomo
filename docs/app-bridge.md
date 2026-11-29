# 使っているアプリに気づく `app-bridge`（既定オフ）

常駐の Mac mini は普段の作業に使っていないので、ふだんは **discord-bridge の `activity`**（オーナーの Discord の「プレイ中」「視聴中」を読む。`docs/discord-bridge.md`）で同じ決まりを使う。下の `app-bridge` は、Mac そのものの前面のアプリを見るときのもの。

Mac の前面のアプリの名前と、続けて使った時間だけを見て、長く使っているときや夜中に使っているときに、本体の `--ext-events` の Unix ソケットへ 1 行 JSON を渡す。ルナが「Xcode、もう3時間目だよ。」「夜中にまだ動画見てるの？」のように声をかける。

- **画面は読まない**。窓の題名・中身・URL も読まない。読むのは前面のアプリのバンドル ID と表示名（`/usr/bin/lsappinfo`）と、最後の操作からの秒（`/usr/sbin/ioreg` の `HIDIdleTime`）だけ。
- **macOS の許可は要らない見込み**（画面収録・アクセシビリティ・オートメーションのどれも使わない）。`lsappinfo`・`ioreg` は Mac の標準のコマンド。ログインしている画面のセッションの中で動かす（launchd の `run-all.sh` から立てる形）。SSH の下で `lsappinfo front` が読めるかは Mac で未確認。
- 数えるのは一覧（`apps`）にあるアプリだけ。一覧にないアプリは数えず、名前も送らない（`others: true` のときだけ表示名で数える）。
- 時間はメモリの中だけで数え、ファイルに書かない。記録（標準エラー）には種類とバンドル ID だけを出す。

## 声をかけるとき

| kind | いつ | 決めた言い方（LLM が使えないとき） |
|---|---|---|
| `app_long` | 同じアプリを続けて `long_after_min`（既定 120 分）使ったら。そのあと `repeat_min`（既定 60 分）ごと、続けて `max_per_streak`（既定 3）回まで | 「Xcode、もう3時間目だよ。目くらい休めたら？」ほか 3 つを順に |
| `app_late` | `late`（既定 `00:30-04:30`）の間に、同じアプリを `late_after_min`（既定 20 分）続けて使ったら。一晩に 1 回 | 「夜中にまだ動画見てるの？明日つらくなっても知らないよ。」（`watch: false` のアプリは「やってるの？」） |

- 「続けて」の切れ目: 操作が `idle_reset_min`（既定 10 分）なければ切れる（`watch: true` の動画などは操作が無くても切れない）。ほかのアプリに `switch_grace_min`（既定 5 分）より長く移ったら切れる。画面のロック中（loginwindow）は数えない。Mac が眠っていた間は数えない。
- 優先度は既定 `low`。本体の決まりに乗る: 会話中（`--ext-convo-hold`）は捨てる、1 時間 3 回まで（`--ext-max-per-hour`。ほかの知らせと合わせて数える）、夜間の無音（`--ext-quiet`）の間は捨てる。
- **夜中の一言は夜間の無音とぶつかる**。常駐は `--ext-quiet 23:00-07:00` なので、そのままでは `app_late` は話さない。夜中も言わせるときは本体に `--ext-quiet-exempt morning,app_late` を付ける（例外は無音だけで、1 時間の上限・会話中の扱いはそのまま）。

## イベントの形

```json
{"source":"apps","kind":"app_long","entity":"app.com.apple.dt.Xcode","value":"Xcode 2時間0分（3時間目）","ts":1763182800.0,"prompt":"相手が同じアプリを長く続けて使っていることを、アプリ名と何時間目かだけ短く伝え、休憩を軽くすすめてください。","fallback":"Xcode、もう3時間目だよ。目くらい休めたら？","priority":"low"}
```

本体では `ext.rs` の `llm_record` が「パソコンの様子の知らせ」として LLM に渡し、記憶では「アプリ」と数え（`memory/mod.rs` の `EXT_KINDS`）、前のやり取りには「使っているアプリの知らせ」として残す（`run/prompt.rs`）。

## 動かす

```zsh
cp desk_companion_apps/app-bridge.example.json $T/config/apps.json   # enabled を true に
$T/app-target/release/app-bridge --check-config $T/config/apps.json
$T/app-target/release/app-bridge --config $T/config/apps.json --dry-run   # 前面のアプリと操作なしの秒を 1 回出す
$T/app-target/release/app-bridge --config $T/config/apps.json --stdout --run-for 120
```

常駐に入れるときは `run-all.sh` にほかのアドオンと同じ形で足す。

```zsh
apps() {
  $T/app-target/release/app-bridge --config $T/config/apps.json >> $T/logs/app-bridge-$(date +%m%d).log 2>&1
}
```

## 設定の鍵（JSON。知らない鍵はエラー）

| 鍵 | 既定 | 意味 |
|---|---|---|
| `enabled` | `false` | `false` なら何もしないで終わる |
| `socket` | `"/tmp/desk-companion-ext.sock"` | 本体の `--ext-events` |
| `poll_s` | `30` | 見る間隔（5〜600 秒） |
| `apps` | Xcode・VS Code・ターミナル（2 つ）・動画（QuickTime・IINA・VLC・TV） | `{"bundle","name","say","watch"}` の配列。`bundle` か `name` で合わせる。`say` は呼び名。`watch: true` は見るもの |
| `others` | `false` | 一覧にないアプリも表示名で数える |
| `long_after_min`・`repeat_min`・`max_per_streak` | `120`・`60`・`3` | 長く使ったときの一言 |
| `idle_reset_min`・`switch_grace_min` | `10`・`5` | 続けての切れ目 |
| `late`・`late_after_min` | `"00:30-04:30"`・`20` | 夜中の一言（`null` か `"off"` で外す） |
| `utc_offset_min` | `540` | 時差（分） |
| `priority` | `"low"` | `low` / `normal` / `high` |
| `long_prompt`・`long_fallbacks`・`late_prompt`・`late_fallback` | 上の文 | 頼みと決めた言い方。`long_fallbacks` は `{say}` と `{n}`（何時間目）、`late_fallback` は `{say}` と `{verb}`（見てる / やってる）を入れる |
| `clock` | なし | 確かめ用の時計 `{"start": UNIX 秒, "speed": 倍}` |
