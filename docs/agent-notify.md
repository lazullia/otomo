# agent-notify（Claude Code・Gemini の様子をルナに言ってもらう）

`agent-notify` は、Claude Code と Gemini（Antigravity の `agy`）の hooks から呼ばれる小さなコマンドです。確認待ちと長い作業の終わりを、本体の `--ext-events` ソケットへ知らせとして渡し、ルナが一言で伝えます。既定はオフです。

| 知らせ | いつ | ルナの一言（決めた言い方） | priority |
|---|---|---|---|
| `agent_wait` | Claude Code が許可・質問の答えを待っている（`Notification` の `permission_prompt`・`elicitation_dialog`）。頼んでから `wait_after_s` 秒より後だけ。同じ会話では `wait_every_s` 秒に 1 回まで | 「Claudeが確認を待ってるよ。」 | high（ポモドーロの作業中も言う） |
| `agent_done` | 頼んでから `long_s` 秒以上かかった回が終わった（`Stop`） | 「Claudeの作業、ひと区切りついたよ。」 | normal |
| `agent_error` | agy の回がエラーで止まった（`Stop` の `terminationReason` が `ERROR`） | 「Geminiの作業、エラーで止まったみたい。」 | normal |

- 頼んですぐの確認や、短いやり取りの終わりは言いません（画面の前にいるときにうるさくならないように）
- 本体に渡すのは頼む先の名前（Claude・Gemini）・種類・かかった分だけです。頼みの文・フォルダ名・会話の id は渡しません（Discord の通話で友達に聞こえてもよいように）
- `skip_dirs` の下で動いている会話は何もしません（task-runner の作業場所 `task-work` は、結果をもう inbox と Discord で知らせているので。自動の作業者の `agent-work` も）
- agy には確認待ちの hooks が無いので、agy は終わりとエラーだけです。取り消した回（`USER_CANCELED`）は言いません
- 本体では、ほかの外の知らせとは別に 1 時間 6 回まで数えます（`ext::AGENT_MAX_PER_HOUR`。家のセンサーなどの 3 回を使わない）。夜間の無音（`--ext-quiet`）・待ちの期限などはいつもどおり
- hooks を止めないように、何があっても 0 で終わります（設定が無い・本体が動いていない、も黙って終わる）

## 設定（`$T/config/agent-notify.json`）

例は `desk_companion_task/agent-notify.example.json` です。`_` で始まる鍵は説明として読みません。知らない鍵はエラーです。

| 鍵 | 既定 | 中身 |
|---|---|---|
| `enabled` | false | true で動く |
| `state_dir` | 要る | 会話ごとの時刻の印を置く場所（0700・0600。中身は UNIX 秒だけ） |
| `socket` | `/tmp/desk-companion-ext.sock` | 本体の `--ext-events` |
| `long_s` | 300 | これ以上かかった回だけ終わりを言う（30〜86400 秒） |
| `wait_after_s` | 60 | 頼んでからこれより後の確認待ちだけ言う（0〜3600 秒） |
| `wait_every_s` | 600 | 同じ会話の確認待ちを言う間隔（0〜86400 秒） |
| `skip_dirs` | なし | この下で動く会話は何もしない（/ で始まる道の配列） |
| `log_file` | なし | 記録（0600、追記。頼む先・できごと・結果だけ） |

`agent-notify --check-config $T/config/agent-notify.json` で読めるかを確かめます。

## hooks の書き方

B は `$T/app-target/release/agent-notify`、C は `$T/config/agent-notify.json` の絶対パスに置き換えます。

Claude Code（`~/.claude/settings.json` の `hooks`）:

```json
{
  "hooks": {
    "UserPromptSubmit": [{"hooks": [{"type": "command", "command": "B --from claude --config C", "timeout": 5}]}],
    "Stop": [{"hooks": [{"type": "command", "command": "B --from claude --config C", "timeout": 5}]}],
    "Notification": [{"matcher": "permission_prompt|elicitation_dialog", "hooks": [{"type": "command", "command": "B --from claude --config C", "timeout": 5}]}]
  }
}
```

agy（`~/.gemini/config/hooks.json`）:

```json
{
  "desk-companion": {
    "PreInvocation": [{"type": "command", "command": "B --from agy --config C", "timeout": 5}],
    "Stop": [{"type": "command", "command": "B --from agy --config C", "timeout": 5}]
  }
}
```

止めたいときは `enabled` を false にします（hooks はそのままでも何もしません）。
