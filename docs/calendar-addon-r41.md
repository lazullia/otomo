# r41: カレンダー連携のアドオン `cal-bridge`（既定オフ）

HA アドオン（`docs/ha-addon-r36.md`）と同じ形の別のアドオン。本体（companion）は**変えていない**。既存の `--ext-events` にそのまま渡す。
設定の `enabled: true` のときだけ動く。予定（ICS）を読み、「予定の N 分前に一言」を 1 行 JSON で本体の Unix ソケットへ渡す。

## 案の要約（くわしくは r41 の案のメモ）
| 案 | 状態 |
|---|---|
| 予定の N 分前に一言（`pre_event`） | **試作した**（この crate） |
| 予定の時間帯（`context`、value busy / free） | 送る側だけ試作（`in_meeting`、既定オフ）。今の本体は busy・free を「値が分からない」として捨てる（無害）。静かにするには本体の変更が要る（未実装） |
| 朝の一言に今日の予定数・最初の時刻 | 未実装（ha-bridge の朝の一言との合わせ方を決めてから） |
| 終日・誕生日・持ち物・予定なしの日 | 未実装（終日は既定で話さない） |

取得の方式: 推奨は「秘密 URL の ICS を `curl` で取る」、次点は「HA のカレンダー（`calendar.*`）を ha-bridge で読む」。
CalDAV・Google の API（OAuth）・macOS のカレンダー（許可画面）は使わない。

## 分担
- cal-bridge: いつ・何を（何分前・1 回だけ・grace・続けての予定・同じ時刻のまとめ）
- 本体（`--ext-*`）: 話す決まり（夜間の無音・1 時間の上限・TTL・会話中・暗い間の間引き）。カレンダーのイベントも全部ここを通る

## 本体へ渡す 1 行
`{"source":"cal","kind":"pre_event","entity":"calendar.ics","value":"10分","ts":…,"prompt":"…","fallback":"あと10分で予定の時間だよ。","priority":"normal"}`
- value には単位を文字で付ける（「10分」）。r41 の測定で、単位の無い数（おかえりの 180）を LLM が「3分」「180秒」と取り違えたため
- 予定名は `include_title: true` のときだけ prompt・fallback に入れる（40 字まで、1 行に整える）。cal-bridge の記録（標準エラー）には出さない

## 設定の鍵（JSON。知らない鍵はエラー。URL・トークン・パスワードの鍵もエラー）
| 鍵 | 既定 | 意味 |
|---|---|---|
| `enabled` | false | false なら何もしないで終わる |
| `socket` | （必須） | 本体の `--ext-events` のソケット |
| `source.ics_file` / `source.url_env` / `source.url_file` | （どれか 1 つ） | ローカルの .ics、URL の入った環境変数の名前（例 `CAL_ICS_URL`）、URL の入ったファイル（repo の外、0600 でなければ警告） |
| `reload_s` | 300 | 読み直しの間隔（秒、10 以上）。失敗が続くと最大 8 倍まで伸ばす。読めない間は前の予定のまま |
| `utc_offset_min` | 540 | floating・TZID の時刻のずれ（固定。夏時間なし） |
| `tzids` | ["Asia/Tokyo","Japan"] | 固定のずれとして読む TZID。ほかの TZID の予定は警告して飛ばす |
| `curl` | "curl" | URL のとき呼ぶ curl |
| `clock.speed` / `clock.start_unix` | 1 / 実時刻 | 確かめ用の時計（ha-bridge と同じ） |
| `pre_event.enabled` | true | 予定の前の一言（全体の `enabled` が true のとき） |
| `pre_event.lead_min` / `lead_min_list` | 10 / — | 何分前（並びなら複数回。1〜1440） |
| `pre_event.grace_s` | 90 | 話す時刻からこの秒数までに限って話す（起動した時にすでに過ぎた予定は話さない） |
| `pre_event.include_title` | false | 予定名を LLM に渡す |
| `pre_event.min_gap_min` | 5 | 前の予定の終わりからこの分以内に始まる予定（続けての予定・重なり）は話さない。0 で切る |
| `pre_event.priority` | normal | low / normal / high（high は暗い間の thin でも通る） |
| `pre_event.prompt` / `prompt_title` / `fallback` / `fallback_title` | 既定の文 | `{min}`（何分）・`{title}`（予定名）を置き換える。fallback には `{min}` が要る |
| `in_meeting.enabled` / `entity` | false / calendar.busy | 予定の時間帯を context で送る（話さない） |
| `agenda.file` / `include_title`（r103） | 無し / true | 今日の予定を `file` に書き出す（0600。1 行目 `date: YYYY-MM-DD`、続けて `- HH:MM〜HH:MM 予定名`・`- 終日 予定名`、12 件まで）。本体の `--morning-agenda FILE` が朝の一言のときだけ読む。`include_title: false` なら予定名の代わりに「予定」。`agenda.enabled: false` で切る |

例: `examples/calendar/cal-bridge.example.json`（ファイル）、`cal-bridge.url.example.json`（URL）、`cal-bridge.sample-check.json` と `sample.ics`（架空の予定だけ）。

## 使い方
```
cal-bridge --check-config examples/calendar/cal-bridge.example.json   # ネットワークなし。URL・予定名は出さない
cal-bridge --config examples/calendar/cal-bridge.sample-check.json --stdout --run-for 2400   # 架空の予定で 1 回出るのを見る
cal-bridge --config examples/calendar/cal-bridge.sample-check.json --dry-run --hours 8   # r56: 送らずに、渡すはずの種類と時刻・数だけ（予定名・URL は出さない）
companion live … --ext-events /path/ext.sock & cal-bridge --config my-cal.json             # 本番（enabled: true にして）
CAL_ICS_URL='…' cal-bridge --config my-cal-url.json   # 秘密 URL（引数・記録に出さない。curl へは標準入力で渡す）
```

## ICS の読み取り（最小限）
- VEVENT の DTSTART・DTEND・SUMMARY・UID・STATUS:CANCELLED（除く）・EXDATE・RECURRENCE-ID（その回を差し替える）。VALARM などの中は読まない
- 時刻: UTC（Z）、floating、TZID（`tzids` に入っている名前だけ）。終日（VALUE=DATE）は既定で話さない（設定で変える余地を残す）
- RRULE: FREQ=DAILY / WEEKLY（BYDAY）、INTERVAL・COUNT・UNTIL・WKST だけ。ほかは警告して 1 回目だけ
- 継続行（RFC 5545 の折り返し）と TEXT のエスケープ（\n \, \; \\）
- 読めない予定は警告（UID の頭 8 字だけ。予定名は出さない）して飛ばし、ほかは止めない

## 制限・未確認
- 実際のカレンダー（Google・iCloud・Outlook）の ICS では確かめていない。curl での取得も実 URL では未確認（偽の curl でテストした）
- 夏時間・`tzids` にない TZID・RRULE の MONTHLY / YEARLY・BYDAY の番号つき（1MO）・BYSETPOS は対応していない
- 参加の辞退（PARTSTAT）は見ていない。ICS に出ないカレンダーもある（推測）
- 本体の `--log-text` の発話の記録には、include_title のとき予定名が入りうる
- 予定の時間帯で静かにするのは本体の変更が要る（未実装。オーナーの判断待ち）
