# task-cal（作業の状態を Google カレンダーに出す）

`task-cal` は、task-runner の作業 1 件ごとに Google カレンダーの予定を 1 件置き、状態が変わるたびに書き直す常駐です。既定はオフです。

| 状態 | 件名 | 色 | 時刻 |
|---|---|---|---|
| 待ち・保留 | 【待ち】・【保留】＋札の件名 | 紫 | 頼んだ時刻から |
| 実行中 | 【実行中】… | 黄 | 始めから今まで（`running_refresh_s` ごとに伸ばす） |
| 完了・失敗・中止・見送り | 【完了】・【失敗】・【中止】・【見送り】… | 緑・赤・灰・灰 | 始めから終わりまで |

- 数秒で終わる作業もカレンダーで見えるように、予定は最短 15 分にしています。本当にかかった時間は予定の説明に書きます。
- 予定は「空き時間」として置きます（オーナーの予定の空きを埋めません）。
- カレンダーに出るのは、札の件名（頼みの文の先頭 24 字まで）・頼む先（Claude・Gemini）・状態・時刻だけです。頼みの全文と答えは出しません（答えは今までどおり inbox と Discord）。
- 読むのは札の置き場（`queue_dir`）と task-runner の記録だけで、task-runner と札には触りません。task-cal が止まっていた間に動いた作業は、次に立ち上げたときに task-runner の記録から時刻を補って書きます。
- 書けなかったときは 30 秒から 10 分まで間を倍にしながらやり直します。

## 用意（オーナーが一度だけ）

認証には Google Cloud の**サービスアカウント**を使います。AI 専用のアカウントのようなもので、電話番号もパスワードも要らず、オーナーが共有したカレンダーにしか書けません。オーナーの Google アカウントのパスワードやトークンは task-cal に渡しません。

1. [Google Cloud Console](https://console.cloud.google.com/) でプロジェクトを作り（既にあれば流用）、「API とサービス」→「ライブラリ」で **Google Calendar API** を有効にする
2. 「IAM と管理」→「サービスアカウント」でサービスアカウントを作る（ロールは付けなくてよい）。できたら「鍵」→「鍵を追加」→「JSON」で鍵をダウンロードする
3. 鍵を Mac の `$T/secrets/task-cal-sa.json` に置き、`chmod 600` にする（リポジトリには入れない）
4. Google カレンダーで、作業用のカレンダーを新しく作る（例「ルナの作業」）。そのカレンダーの「設定と共有」→「特定のユーザーまたはグループと共有する」に、サービスアカウントのメールアドレス（鍵の `client_email`。`task-cal --check-config` でも出る）を **「予定の変更」** で足す
5. 同じ設定画面の「カレンダーの統合」にある **カレンダー ID** を設定の `calendar_id` に書く

## 設定（`$T/config/task-cal.json`）

例は `desk_companion_task/task-cal.example.json` です。`_` で始まる鍵は説明として読みません。知らない鍵はエラーです。

| 鍵 | 既定 | 中身 |
|---|---|---|
| `enabled` | false | true で動く |
| `queue_dir` | 要る | task-runner の札の置き場（task-runner の設定と同じ） |
| `state_dir` | 要る | task-cal だけの置き場（0700）。`queue_dir` と別にする |
| `key_file` | 要る | サービスアカウントの鍵（JSON） |
| `calendar_id` | 要る | 書くカレンダーの ID |
| `log_file` | なし | 記録（0600。札の id・状態・HTTP の番号だけ） |
| `runner_log` | なし | task-runner の記録（止まっていた間の時刻を補う） |
| `poll_s` | 5 | 置き場を見る間隔（1〜60 秒） |
| `running_refresh_s` | 300 | 実行中の予定の終わりを伸ばす間隔（60〜3600 秒） |
| `curl_bin`・`openssl_bin` | `/usr/bin/curl`・`/usr/bin/openssl` | 通信と署名に使う |

## 動かす

```
B=$T/app-target/release/task-cal
$B --check-config $T/config/task-cal.json   # 設定と鍵を読み、共有先のアドレスを出す（書かない）
$B --config $T/config/task-cal.json --once  # 1 回だけ見て書く
```

`autostart/run-all.sh` は、`$T/config/task-cal.json` があり、`enabled` が true で鍵も読めるときだけ `keep taskcal` で立てます。止めたいときは `enabled` を false にして run-all を立て直すか、プロセスを止めます。

## 困ったとき

- `トークンを取れない（HTTP 400）`: 鍵が消された・違うプロジェクトの鍵、または Mac の時計がずれている
- `書けない（HTTP 403 / 404）`: カレンダーをサービスアカウントに「予定の変更」で共有していない、または `calendar_id` が違う
- 予定を手で消しても、その作業の状態が次に変わると書き直されます
