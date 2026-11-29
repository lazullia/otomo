# r51: 実接続と常駐起動の手順書

対象は、この文書を書いた時点の main にある、Gmail の IMAP、Google カレンダーの非公開 iCal、実マイク、llama-server、Haas、Irodori、必要なら ha-bridge です。秘密（パスワード、トークン、本当の URL）は書かない。ダミーだけを書く。

この手順書を作った作業者は Mac に入っていない。起動の成否は **未確認**。コマンドの形はリポジトリのコードと既存 docs から写した。

記憶の段階 1 はこの main に入っている（`docs/records/memory-design-r47.md`、`docs/records/history.md` §55）。接続と常駐の手順には含めない。操作はあの文書を見る。

ラベル: **事実**はコードか既存 docs。**未確認**はリポジトリから分からなかったもの。

`sudo`、システム設定の変更、`tccutil`、`caffeinate` は使わない。マイクの許可画面は、オーナーが自分で押す。

## 0. 置き場所（事実: `scripts/live.sh` と `scripts/env.sh`）

試しの場所は環境変数 `DC_TRIAL`。無ければ `$HOME/desk-companion`。以下 `$T` と書く。

リポジトリ内の起動スクリプト:

- `scripts/live.sh` … 本物のマイクで `companion live`。引数はそのまま渡る。記録は `$T/logs/live-<時刻>.log`
- `scripts/irodori-voice-mac.sh` … Irodori の仲立ち。`live.sh` が `--irodori` に渡す
- `scripts/env.sh` … `CARGO_HOME` と `PATH` を `$T` の中に向けるだけ
- `scripts/live-sim.sh` … WAV を流して終わる試し。常駐ではない
- `autostart/llama-server.sh` … llama-server の起動（今の引数。入れ方は `docs/llama-autostart-r140.md`）
- r56: `scripts/examples/bridges-dry-run.example.sh` … ブリッジの「送らない」確かめの順番の**例**（読み物。動かすと何もせず終了 1）

`live.sh` が参照するパス（リポジトリは中身を同梱していない。Mac に置いてあるかは **未確認**）:

- `$T/app-target/release/companion`
- `$T/haas/metal/libspeech.dylib`
- `$T/haas/Haas-616M-ja-v1.0-Q8_0.gguf`
- `$T/model2-runtime/DeepSeek/大肥鱼.model3.json` と `Animation/IDLE.motion3.json`
- `$T/cubism-core/.../libLive2DCubismCore.dylib`
- `$T/irodori/src/.venv/bin/python` とモデル（`irodori-voice-mac.sh`）

## 1. 権限

事実:

- mail-bridge の `password_file` は、ふつうのファイルで、グループと他者の権限が無いこと（`imap.rs` の `check_password_file`）。緩いと `--check-config` は終了 2。
- cal-bridge の URL ファイルは 0600 をすすめる。緩いと警告し、読みは続ける（`fetch.rs`）。
- ha-bridge の `token_file` は 0600 より広いと警告（`docs/ha-addon-r36.md`）。トークン自体は設定 JSON に書かない。
- 記憶のフォルダ 0700・ファイル 0600 は記憶の機能の話で、この起動順では作らない。

Mac での確認（オーナーが自分のパスで）:

```sh
chmod 700 /Users/example/secrets
chmod 600 /Users/example/secrets/gmail-app-password.pass
stat -f '%Lp %N' /Users/example/secrets/gmail-app-password.pass
```

`%Lp` が `600` ならグループと他者は読めない。パスはダミー。

## 2. 設定ファイル（中身の秘密は書かない）

リポジトリの例を、リポジトリの外へコピーしてから直す。

- メール: `examples/mail/imap-gmail.example.json` をコピー。`enabled` を true にするのは【ここでオーナー作業】のあと。`username` は自分のアドレス、`password_file` は上の 0600 ファイル。アプリ パスワードの文字列は JSON に書かない（`docs/mail-imap-gmail-r44.md`）。
- カレンダー: `examples/calendar/cal-bridge.url.example.json`。`source` は `url_env` か `url_file` のどちらか一つ。URL の文字列は JSON に書かない。
- HA: `desk_companion_ha/ha-bridge.example.json`。トークンは `HA_TOKEN` か `token_file`。くわしくは `docs/ha-addon-r36.md` と `docs/ha-rules-config.md`。

## 3. 確認の順

小さいものから。各段で不合格なら、次へ進まない。

### 3-1. llama-server

【ここでオーナー作業】いま使っている起動コマンドを、そのまま使う。立て直すなら `autostart/llama-server.sh`（オーナーの Mac で動いている引数と同じ。`docs/llama-autostart-r140.md`）。

事実（コード）: companion の既定のモデル名は `gemma-4-26b-a4b-it-qat-q4_0`（`--alias` と揃える。違えば `--llm-model`）。

合格: オーナーの環境で、返事用の口が開いていること。既定の接続先はコード上 `127.0.0.1:8081`（`docs/records/history.md` §17）。別ポートなら companion に `--llm-http` を付ける。

失敗したとき: companion を起動しても LLM に届かない。先にこの口を見る。この手順書は llama-server のログの場所を知らない（**未確認**）。

### 3-2. メールの設定だけ

```sh
mail-bridge --check-config /Users/example/config/mail.json
```

事実: 数だけを出す。パスワードの中身は出さない。ファイルが無い・権限が緩いと終了 2。ネットワークには出ない（IMAP の接続は `--config` で動かしたとき）。

合格: 終了 0。不合格なら stderr の「パスワードのファイル」の行。中身は表示されない。

### 3-3. メールを 1 回、本体へ送らずに判定

```sh
mail-bridge --config /Users/example/config/mail.json --dry-run
```

事実: 使い方の文は「ファイル名・匿名 ID・判定・理由コードだけ。送らない」。`--once` は 1 回で終わるオプションで、`--dry-run` とは別。

合格: 件名・本文・アドレスが標準出力に無いこと。失敗時は stderr の理由コード（auth_failed など。`docs/mail-imap-r43.md`）。

【ここでオーナー作業】アプリ パスワードを 0600 のファイルに書く作業は、この前に済ませておく。作業者はパスワードを受け取らない。

### 3-4. カレンダーの設定だけ

```sh
cal-bridge --check-config /Users/example/config/cal.json
```

事実: 使い方の文は「ネットワークなし。URL・予定名は出さない」。

合格: 終了 0。URL の文字列が出ていないこと。

### 3-4b. カレンダーを 1 回読んで、本体へ送らずに判定（r56）

```sh
cal-bridge --config /Users/example/config/cal.json --dry-run --hours 24
```

事実（r56 のコードとテスト）: ICS を 1 回取る（`url_env` / `url_file` なら curl を 1 回。URL は curl の標準入力で渡し、引数・出力に載せない）。この先 `--hours` 時間（既定 24、最大 336）を、本番と同じ判定でなぞり、`+HH:MM<TAB>kind<TAB>value` と数だけを標準出力に出す。予定名・UID・URL・prompt は出さない（`include_title: true` でも）。`enabled: false` でも動く。ソケットには触らない。取れなければ終了 3（理由は curl の終了コードだけ）。

合格: 終了 0。「予定: N 件」が 0 でないこと（空のカレンダーなら 0 でよい）。URL と予定名が出ていないこと。

`--once` は別。`enabled: true` のとき、1 回取り、今の時刻で 1 回だけ判定して本体へ渡して終わる（10 分前の窓の外なら何も渡さない）。取れなければ終了 3。companion が `--ext-events` で待ち受けているときだけ意味がある。

### 3-5. HA（使うときだけ）

```sh
ha-bridge --check-config /Users/example/config/ha.json
```

事実: 終了は正常 0、警告だけ 0、エラー 2。トークンは読まない（usage）。模擬での通しは `docs/ha-addon-r36.md`。

r56: つながない dry-run（**ネットワークの dry-run ではない**）:

```sh
ha-bridge --config /Users/example/config/ha.json --dry-run
ha-bridge --config /Users/example/config/ha.json --dry-run --replay ha_mock/script-bridge.json
```

事実（r56 のコードとテスト）: 設定を起動と同じ読み方で読み（起動が拒む設定は終了 2）、ルールの数・種類・見る entity の数を出す。HA にはつながない。トークン（`HA_TOKEN`・`token_file`）は読まない。本体へは送らない。`--replay` は模擬 HA の台本（`ha_mock/script-*.json` の形）を本番と同じルールに通し、`+秒<TAB>ルール名<TAB>kind<TAB>value` と数を出す。朝の一言の `state_file` は読みも書きもしない。url・prompt・fallback は出さない。

本物の HA の値での確かめは、この dry-run ではできない（台本は自分で書いた値）。本物の HA へは 3-8 で `--config` で動かしたとき初めてつながる。`--once` は ha-bridge には無い（流れを受け続ける作りで「1 回」の区切りが無いため）。

### 3-6. マイク

【ここでオーナー作業】Mac の画面のターミナルから。SSH では届く音がすべて 0 になる、と `scripts/live.sh` のコメントにある。

```sh
"$T/app-target/release/companion" mic-check --seconds 8
```

合格: 最大が 0 でないこと。0 ならマイクの許可が無い（同じコメント）。許可の画面はオーナーが自分で許可する。`tccutil` は使わない。

### 3-7. 声と ASR の有無

事実: `live.sh` は Haas の dylib と gguf、Irodori の venv を `$T` に期待する。それらが今の Mac にあるかは **未確認**。起動方法がリポジトリにあるのは `scripts/irodori-voice-mac.sh` だけ（companion が子プロセスとして呼ぶ）。

事実（r56 で確かめ直した）: Haas は**別のサーバーとして立てない**。companion が `--haas <libspeech.dylib> <gguf>` の 2 つのパスを受け、同じプロセスの中で dylib を読み込んで聞き取る。`live.sh` がこの 2 つに `$T/haas/metal/libspeech.dylib` と `$T/haas/Haas-616M-ja-v1.0-Q8_0.gguf` を渡している。だから Haas のための起動スクリプト・plist・ポートは要らない。先に立てておくのは llama-server だけ（Irodori は companion が子プロセスとして起こす）。

```sh
ls -l "$T/haas/metal/libspeech.dylib" "$T/haas/Haas-616M-ja-v1.0-Q8_0.gguf"
```

合格: `live.sh` が「ライブラリが無い」で終わらないこと。失敗時は出たパスを見る。

### 3-8. 常駐

【ここでオーナー作業】ここからマイクと、設定したメール・カレンダーへ実際につながる。

```sh
# 先にブリッジ。ソケットのパスは companion の --ext-events と揃える（r106: 例の設定はどれも /tmp/desk-companion-ext.sock。
# 設定の "socket" が $T/ext.sock などのままだと「ソケットにつながらない」になる）
# 設定・記録には個人の情報が入るので 0600 に（chmod 600 /Users/example/config/*.json）
mail-bridge --config /Users/example/config/mail.json --state-file /Users/example/state/mail-imap.state
cal-bridge --config /Users/example/config/cal.json
# 使うときだけ
# ha-bridge --config /Users/example/config/ha.json

DC_TRIAL="$T" ./scripts/live.sh --ext-events /tmp/desk-companion-ext.sock
```

`live.sh` は記録を `$T/logs/live-<時刻>.log` に書く（r106 から 0600 で作る。r105 までに作られたものは `chmod 600 $T/logs/live-*.log` を手で）。会話の文を残したくなければ `--log-text` を付けない（既定は字数だけ。`README` の `--log-text`）。

合格: 窓が開く。短い発話に返事がある。メールを 1 通、テスト用の自分宛で送ったとき、件名を話さない（呼び名か「メールが来たよ」）。カレンダーは予定の前の一言で、予定名は既定では出ない（`docs/calendar-addon-r41.md`）。

失敗したとき: そのプロセスの標準エラー。companion の log。ブリッジが「ソケットにつながらない」なら、companion がまだ `--ext-events` で待ち受けていない。

## 4. 止め方

- companion: 窓を閉じるか Esc（`live.sh` の先頭コメント）。
- mail-bridge / cal-bridge / ha-bridge: その端末で Ctrl-C。バックグラウンドにした場合は、自分で控えた PID に `kill`（`sudo` は要らない。他のユーザーのプロセスは触らない）。
- llama-server: 【ここでオーナー作業】オーナーが立てたもの。この手順書は止め方を指定しない（過去の作業者は止めていない。`docs/records/history.md` r13）。

緊急時も同じ。`caffeinate` やシステム設定は変えない。

## 5. ログに本文が無いことの確認

- companion に `--log-text` を付けない。
- mail-bridge の `--dry-run` の出力に、件名・本文・アドレスが無い。
- cal-bridge の `--check-config` と `--dry-run` の出力に URL と予定名が無い。
- ha-bridge の `--dry-run` の出力にトークン・url が無い（トークンは読まない）。
- 記憶をこの手順でオンにしていないので、記憶の audit は作られない。

## 6. 起動スクリプト案（Mac の設定は変えない）

`scripts/live-stack-check.sh` は、設定の検査だけをする。`sudo`、`launchctl`、`tccutil`、`caffeinate` は呼ばない。秘密の中身は読まない（各ブリッジの `--check-config` に渡すだけ）。

実行してよいのは検査まで。実接続の起動は 3-8 の【ここでオーナー作業】。

変更前にオーナーの許可が要る、とここに書く。この PR はファイルをリポジトリに足すだけで、Mac へはインストールしない。

## 7. launchd の plist 案（読み物。load しない）

判断点: 常駐を launchd にするか、端末で `live.sh` のままにするか。load はオーナーの許可のあと、オーナー自身が行う。この作業では `launchctl load` をしない。

パスはダミー。WorkingDirectory はリポジトリの prototype。ログは `$T/logs`。KeepAlive は落ちたときだけ。ThrottleInterval は 30 秒（推測: 認証失敗で連打しないため。mail-bridge 自身も間隔を伸ばす）。

起動順の案: llama-server（`autostart/llama-server.sh` と `autostart/local.llama-server.plist`。`docs/llama-autostart-r140.md`）のあと、mail-bridge、cal-bridge、最後に companion。依存を launchd の `Depends` では書いていない（macOS の launchd にそのキーは無く、順番は別の仕組みが要る。**未確認**: どのキーで順番を固定できるか。案では別ラベルにして、companion 側はソケットが無くても後からつなぐ実装に頼る）。

停止: `launchctl bootout gui/$UID /Users/example/Library/LaunchAgents/example.desk-companion.mail.plist` をオーナーが実行する。この文書は実行しない。

```xml
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key>
  <string>example.desk-companion.mail</string>
  <key>WorkingDirectory</key>
  <string>/Users/example/desk-companion/repo/prototype</string>
  <key>ProgramArguments</key>
  <array>
    <string>/Users/example/desk-companion/app-target/release/mail-bridge</string>
    <string>--config</string>
    <string>/Users/example/secrets/mail.json</string>
  </array>
  <key>KeepAlive</key>
  <true/>
  <key>ThrottleInterval</key>
  <integer>30</integer>
  <key>StandardOutPath</key>
  <string>/Users/example/desk-companion/logs/mail-bridge.out.log</string>
  <key>StandardErrorPath</key>
  <string>/Users/example/desk-companion/logs/mail-bridge.err.log</string>
</dict>
</plist>
```

cal-bridge と companion も同じ形でラベルを分ける。companion の引数は `scripts/live.sh` が渡しているものと揃える。llama-server の plist は作らない（起動引数がリポジトリに無い）。

r140 追記: llama-server の起動の引数は 2026-11-13 にオーナーの Mac から写し、`autostart/llama-server.sh` と LaunchAgent のテンプレート `autostart/local.llama-server.plist` にした（パスは環境変数とダミー）。入れ方・外し方は `docs/llama-autostart-r140.md`。
