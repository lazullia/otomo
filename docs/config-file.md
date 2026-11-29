# companion の設定ファイル（r138、`--config FILE`）

`companion live`（voice・chat・mic-check などの引数も同じ）の引数を、1 つのファイルにまとめて書ける。
**`--config` を付けない限り何も読まない**（既定のふるまいは変わらない。`$DC_TRIAL` の中を勝手に探すこともしない）。
`companion memory …` は別の引数の読み方なので、`--config` は使えない。

例: `examples/companion.toml`

```sh
companion live --config /path/to/companion.toml --turns 3
scripts/app-run.sh live --config /path/to/companion.toml   # app-run.sh の既定の引数（--haas・--window など）はそのまま付く
```

## 書き方

TOML の「平らな」形だけを使う（表・複数行の文字列・日時は使えない）。

```toml
# 注釈は # から後ろ
barge-in = true              # 値を取らない引数（--barge-in）は true / false
llm-history = 40             # 数（1_000 のように _ で区切ってもよい）
ext-quiet = "22:00-07:00"    # 文字列は "…"（\" \\ \n \uXXXX が使える）か '…'（そのまま）
haas = ["/path/libspeech.dylib", "/path/model.gguf"]   # --haas は 2 つの並び
ref = ["/path/a.wav", "/path/b.wav"]                    # --ref・--mic-wav は並び（1 つなら文字列でもよい）
```

- key は引数の名前から頭の `--` を外したもの（`--llm-keep-warm 240` → `llm-keep-warm = 240`）。一対一で、別名は無い。
- `false` は「書かないのと同じ」（既定のまま）。止める引数が別にあるもの（`--no-pomodoro` など）は `no-pomodoro = true` と書く。
  `pomodoro = false` のように書くと、「書かないのと同じ（止めるときは no-pomodoro = true）」と記録に 1 行出る。
- 1 つのファイルに同じ key を 2 回書くと誤り。
- パスはそのまま使う（`~`・`$T`・相対のパスを広げない）。`scripts/app-run.sh`（`open` で .app を立ち上げる）から使うときは、`--config` のパスもファイルの中のパスも絶対のパスで書く。
- 長い指示の文（`--llm-system`）も 1 行の文字列なら書けるが、複数行は書けない（今までどおり引数で渡す）。

## 引数との関係（どちらが勝つか）

- ファイルの分を起動の引数の前に並べてから、今までと同じ読み方で読む。
- **起動の引数で書いた名前は、ファイルの分を使わない**（値の引数も、`--ref` のように重ねる引数も、引数の方だけ）。
- 対になる引数（`--pomodoro` と `--no-pomodoro`、`--no-backchannel` と `--listen-backchannel` など）は、今までどおり後から書いた方が勝つ。
  ファイルの分は前に並ぶので、引数で書いた方が勝つ。
- `--config` は 1 つだけ。ファイルの中に `config = …` と書いても読まない（1 行知らせる）。

## 知らせと誤り

起動の記録（`--log` と標準出力）の頭に、日本語 1 行ずつ:

- 「設定ファイルを読んだ: PATH（使った N 個。引数でも書いた M 個は引数の方を使う）」
- 「設定ファイル: 3 行目の xxx は知らない名前なので飛ばした」（止まらない）
- 値の中身は記録に書かない（名前と行と数だけ）。

次のときは 1 行出して止まる（使い方の誤りと同じ終わりの番号 64）。`--config` を付けたときにだけ起こる:

- ファイルを読めない
- 書き方の誤り（「N 行目: …」。表 `[…]`、`key = value` でない、閉じていない文字列、複数行の文字列 など）
- 型の違い（`barge-in = 1` のように true / false でない、`llm-history = true`、`haas` が 2 つでない など）
- 値の中身の誤り（`--upper abc` など）は今までの引数と同じく使い方を出して止まる

## 秘密は書かない

このファイルには合言葉・トークン・パスワードを書かない。秘密を引数の値でじかに受ける引数は無く、
`--web-view-token` は「合言葉のファイルのパス」か `off` を書く（`web-view-token = "/path/web-view-token"`）。
ファイルは秘密の入らないものとして、ほかの設定と同じように扱える（ただし、パスや予定のファイルの置き場は書かれる）。

## 非推奨の引数（r138）

受け付けるが、今は何も変えない古い引数。パースは今までどおり通り（常駐の `autostart/run-all.sh` はそのまま動く）、
付けると起動の記録に日本語 1 行を 1 度だけ出す（2 回付けても 1 行）。ファイルに書いても同じ。

| 引数 | 今 | 止めるとき |
|---|---|---|
| `--listen-backchannel` | r135 から聞いている間のあいづちは既定オン | `--no-backchannel` |
| `--ask-mailcal` | r112 から予定・メールの問いは既定オン | `--no-ask-mailcal` |

`--melt-retry`・`--pomodoro`・`--mic-reopen` も既定オンだが、`--no-…` と対になる「後から書いた方が勝つ」明示のオンとして
使い方に書いてある（設定ファイルの `no-… = true` を引数で戻すのにも使える）ので、非推奨にはしていない。
