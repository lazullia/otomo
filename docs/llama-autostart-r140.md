# r140: llama-server をログインで立ち上げる（入れ方・外し方）

この PR はファイルをリポジトリに足すだけ。Mac には入れていない。`launchctl` は作業者は一度も呼んでいない。下のコマンドはオーナーが自分で打つ。

ファイル（どれも `prototype/autostart/`）:

- `llama-server.sh`: 今オーナーが手で動かしている引数と同じで llama-server を立てる。バイナリとモデルは環境変数 `DC_LLAMA_BIN`・`DC_LLAMA_MODEL` で渡す（リポジトリにはパスを書かない）。同じポートで既に答えていたら何もせず 0 で終わる。
- `local.llama-server.plist`: LaunchAgent のテンプレート。`/Users/example` を直してから使う。
- `wait-llm.sh`: `/health` が 200 になるまで待つ（上限つき）。`run-all.sh` は `DC_WAIT_LLM=1` のときだけ companion の前にこれを呼ぶ。

## 1. 環境変数

| 名前 | 既定 | 中身 |
|---|---|---|
| `DC_LLAMA_BIN` | なし（必須） | 例 `$HOME/cpm/llama/llama-b11818/llama-server` |
| `DC_LLAMA_MODEL` | なし（必須） | 例 `$HOME/models/gemma-4-26b-a4b-it-qat-q4_0.gguf` |
| `DC_LLAMA_PORT` | `8081` | companion の既定の宛先と同じ。変えたら companion に `--llm-http 127.0.0.1:<port>` |
| `DC_LLAMA_EXTRA_ARGS` | 空 | 後ろに足す引数。同じ引数が 2 度あれば後ろが効く（llama.cpp）。`--host` は受け付けない |
| `DC_TRIAL` | `$HOME/desk-companion` | ログは `$DC_TRIAL/logs/llama-server-MMDD.log`（立ち上げた日） |
| `DC_LLAMA_LOG_DIR` | なし | 付ければログの置き場はここ |
| `DC_WAIT_LLM` | `0` | `run-all.sh` 用。`1` で companion の前に待つ |
| `DC_WAIT_LLM_SECS` | `300` | 待ちの上限の秒 |
| `DC_WAIT_LLM_URL` | `http://127.0.0.1:${DC_LLAMA_PORT:-8081}/health` | 待つ宛先 |

決まった引数: `--alias gemma-4-26b-a4b-it-qat-q4_0 --host 127.0.0.1 --port 8081 -c 32768 -np 2 --kv-unified -ngl 99 --jinja --reasoning off --temp 0.7 --top-p 0.95 --top-k 100 --min-p 0 --repeat-penalty 1.03`（2026-11-21 にオーナーの Mac で動いていたもの。`--alias` は companion の既定のモデル名と同じ）。`--host` は 127.0.0.1 固定。0.0.0.0 にすると LAN からモデルを使われる（鍵は付けていない）。

## 2. 手で試す（launchd を使わない）

いま手で動かしている llama-server が答えている間は、このスクリプトは「もう答えている」と書いて 0 で終わるだけ（二重にならない）。

```sh
DC_LLAMA_BIN=$HOME/cpm/llama/llama-b11818/llama-server \
DC_LLAMA_MODEL=$HOME/models/gemma-4-26b-a4b-it-qat-q4_0.gguf \
  /bin/zsh ~/desk-companion/repo/prototype/autostart/llama-server.sh
tail -n 5 ~/desk-companion/logs/llama-server-$(date +%m%d).log
~/desk-companion/repo/prototype/autostart/wait-llm.sh 300 && echo ready
```

## 3. 入れ方（オーナーの手で）

1. テンプレートを写し、`/Users/example` を自分のパスに直す（launchd は `$HOME` を展開しない）。
   ```sh
   cp ~/desk-companion/repo/prototype/autostart/local.llama-server.plist ~/Library/LaunchAgents/
   # エディタで /Users/example を直す
   plutil -lint ~/Library/LaunchAgents/local.llama-server.plist
   ```
2. 手で動かしている llama-server を先に止める（止めなくてもぶつからないが、そのときは launchd 側は 0 で終わって何も見張らない。手のものが落ちても立て直さない）。
3. 読み込む（`RunAtLoad` なのですぐ立つ）:
   ```sh
   launchctl bootstrap gui/$(id -u) ~/Library/LaunchAgents/local.llama-server.plist
   launchctl print gui/$(id -u)/local.llama-server | head -n 30
   ```
4. companion を LLM の用意のあとに話し始めさせたいときは、常駐の `run-all.sh` に `DC_WAIT_LLM=1` を渡す（`local.desk-companion.plist` の `EnvironmentVariables` に足す、など）。`run-all.sh` の新しい中身は `$T/autostart/` へ写し直す。

## 4. 外し方

```sh
launchctl bootout gui/$(id -u)/local.llama-server   # TERM が llama-server に届いて止まる（exec しているので）
rm ~/Library/LaunchAgents/local.llama-server.plist   # 次のログインでも立てないなら
```

立て直しだけ: `launchctl kickstart -k gui/$(id -u)/local.llama-server`。

## 5. 決めたことと理由

- `KeepAlive` は `SuccessfulExit=false`: 落ちた（0 以外・シグナル）ときだけ立て直す。二重起動よけで 0 で終わったときと、`bootout` で止めたときは立て直さない。
- `ThrottleInterval` 30 秒: モデル（数 GB）を読み直すので、すぐ落ちるときに連打しない。`DC_LLAMA_BIN` の付け忘れでも 30 秒おきに 64 で終わり続けるので、ログ（`llama-server.launchd.log` と `llama-server-MMDD.log`）を見る。
- `ProcessType` は `Interactive`: `Background` だと launchd が CPU・ディスクの読み書きの優先度を下げる。llama-server の遅れは返事の遅れとしてそのまま聞こえ、モデルの読み込みも遅くなる。
- 立ち上げの順番: launchd には「これの後に」というキーが無い。companion は下の 6 のとおり LLM が遅れても落ちないので、順番は `wait-llm.sh`（opt-in）で寄せるだけにした。

## 6. companion は LLM の遅い立ち上がりに耐えるか（コードを読んだ結果）

- 落ちない: 返事の頼みは毎回つなぎ直す（`llm::http_post` / `llm_stream::post_stream_until`、`Connection: close`）。つなげない・503・時間切れは `Err` になり、返事は固定の返事に戻る（`ReplyWorker`、「…。固定の返事に戻した」）。LLM が後から立てば、その次の話しかけからは LLM の返事になる。
- 起動の準備（`--no-warm` でなければ）: 「こんにちは。」を 1 度だけ頼む（`setup::make_llm`、上限 `--llm-timeout`＋2 秒、既定 17 秒）。間に合わなければ「返事が来ない」か「固定に戻した」と書いて続ける。温めは後の `--llm-keep-warm` の頼みでも起きる。
- 失うもの: 中国語の言葉を禁じるトークン（r65、既定オン）は起動のときに 1 度だけ `/tokenize` に聞く（上限 3 秒）。LLM の読み込み中だと「トークンを聞けない。付けずに続ける」となり、**その起動のあいだずっと禁止が付かない**（聞き直さない）。`wait-llm.sh` を入れる一番の理由はこれ。
- 記憶の要約（`--memory-daily`・`--memory-rollup`）: 待っている間に頼む。失敗しても会話は残し、rollup ならもう 1 回、そうでなければ次の起動・日替わりで頼み直す（`memory/mod.rs`）。ただし 1 回分の試しは使ってしまう。
- 外のイベントの言い方（メール・予定など）: 5 秒まで待ち、駄目なら決めた言い方（`ext_reply`）。

## 7. 実機で未確認

- launchd から立てたとき、`-ngl 99`（Metal）でログイン直後に GPU を使えるか、読み込みに何秒かかるか（`wait-llm.sh` の既定 300 秒で足りるか）。
- `ProcessType Interactive` と `Background` で返事の遅れが実際にどれだけ違うか（理由は Apple の文書の説明から。測っていない）。
- 二重起動よけは HTTP で答えるかだけを見る。ポートを別のものが使っていても「もう答えている」とみなす。
