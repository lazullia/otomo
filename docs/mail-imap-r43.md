# r43: mail-bridge の IMAP の取り口（既定オフ・実サーバー未確認）

r42 の `mail-bridge`（`docs/mail-addon-r42.md`）に、2 つめの取り口として IMAP を足した。判定（mime・認証・HTML・ルール）と知らせ（`Bridge`）は r42 のものをそのまま使う。取り口は「新着の生のメール（バイト列）と新着の鍵」を返すだけ。
**確かめたのは偽の curl（`desk_companion_mail/tests/fake_curl.sh`、ネットワークに出ない）でだけ。実際の IMAP サーバーには一度もつないでいない。**

> **2026-11-11 追記（実際の Gmail で確かめた）**: curl の自前の命令（`request =`）では、FETCH の返事のうち `* n FETCH (… {len}` の見出しの行だけが出て、続くメールの中身（literal）は捨てられた（20 通とも中身なし、出力は合わせて 1590 バイト）。curl のふつうの取り方（URL の `;UID=`）は `SELECT` と PEEK なしの `BODY[]` を送るので既読になり、使えない。
> そこで既定の取り口を **python の imaplib**（`src/imap_helper.py`。`/usr/bin/python3 -I -c` で呼ぶ）にした。`select(readonly=True)`（EXAMINE）と `BODY.PEEK` だけで、送るコマンドは下の許可のリストと同じ（python の側でも同じ形だけを受け付ける）。接続先・ユーザー名・パスワード・コマンドは標準入力の JSON で渡し、argv は `-I -c <helper>` だけ、標準エラーは捨てる。返事は curl のときと同じ形で標準出力に書き、終わりのコードも curl の番号（67 認証・28 時間切れ・6/7 つながらない・35/60 TLS・8 そのほか）に寄せた。TLS は python の既定（証明書とホスト名を確かめる）。下の curl の節は `"transport": "curl"`（偽の curl での確かめ用）のときの話。
> 実際の Gmail で `--dry-run`: 20 通とも中身まで取れた（判定 notify 2・none 18・suspicious 0）。

> 判定は目安です。見逃しも誤検知もあります。黙っていても安全とは限りません。

## オーナーの決めたこと（r43）
- 取り口は IMAP。アプリ パスワードを 0600 のファイルに置き、`curl` で `imaps://` に接続する。資格情報は標準入力で渡す。既読にしない（EXAMINE と BODY.PEEK だけ）
- 怪しさの既定（7 点・強い信号 2 種類、認証が pass で危ない添付だけなら知らせない、priority normal）は r42 のまま

Gmail で使うときの補足（接続の情報・アプリ パスワード・Gmail の違い）は `docs/mail-imap-gmail-r44.md`。

## 設定（`source`。既定は `{"type":"local"}` = r42 のフォルダ）
例: `examples/mail/imap.example.json`（`enabled: false`、架空のホスト）。

| 鍵 | 既定 | 意味・決まり |
|---|---|---|
| `type` | — | `"imap"` |
| `url_host` | （必須） | ホスト名だけ（英数字・`.`・`-`）。スキームは書かない（`imaps://` に固定。`imap://` などを書くと拒否） |
| `port` | 993 | 1〜65535 |
| `mailbox` | INBOX | 英数字と `._-/` だけ（日本語のフォルダ名は未対応） |
| `username` | （必須） | `:` と制御文字は不可 |
| `password_file` | （必須） | 1 行のファイル。**リポジトリの外に置く。0600 必須**（グループ・他人に権限があると起動と `--check-config` を拒否）。末尾の改行 1 つは除く。空・途中の改行・制御文字は拒否 |
| `poll_interval_secs` | 120 | 30〜86400 |
| `fetch_max_bytes` | 262144 | 1 通で取るバイト数の上限（1024〜10 MiB）。`BODY.PEEK[]<0.N>` で先頭だけを取る。超えたメールはヘッダと本文の先頭だけで判定する（続きは取らない） |
| `max_per_poll` | 20 | 1 回の見回りで取る新着の数（1〜200）。残りは次の回 |
| `transport` | "python" | 取り口（2026-11-11）。`"curl"` は FETCH の中身が取れないので、偽の curl での確かめ用 |
| `python_path` | "/usr/bin/python3" | 呼ぶ python（`transport: "python"` のとき） |
| `curl_path` | "curl" | 呼ぶ curl（`transport: "curl"` のとき） |
| `connect_timeout` / `max_time` | 15 / 60 | 秒。curl の `connect-timeout` / `max-time` |
| `tls_verify` | true | `false` は**拒否**（証明書を確かめない接続は非推奨）。`--insecure` は使わない |
| `auth_fail_limit` | 5 | 認証の失敗がこの回数続いたら見回りを止める（1〜50） |
| `state_file` | なし（メモリだけ） | r106: 最後に見た UID を書くファイル。**リポジトリの外に置く**。0600 で作る（フォルダが無ければ 0700 で作る）。コマンドラインの `--state-file F` があればそちらが優先。下の「状態ファイル」 |

source の中でも、知らない鍵・`password`・`token` などの鍵はエラー（パスワードを設定に書けない）。

## curl の呼び方（事実: コードがこう呼ぶ。偽の curl で確かめた）
- argv は **`curl -q -K -` だけ**（`-q` で `~/.curlrc` を読まない）。ホスト名・ユーザー名・パスワード・コマンドは argv にも環境変数にも出ない（`ps` に出ない）
- 標準入力に curl の設定ファイルの形で渡す。1 回の curl で複数のコマンドを `next` で区切って送る（同じ接続を使い回す前提。下の「未確認」）

```
url = "imaps://<host>:993/"
user = "<username>:<password>"      # " と \ は \" と \\ に逃がす
request = "EXAMINE INBOX"
connect-timeout = 15
max-time = 60
silent
show-error
next
url = "imaps://<host>:993/"
user = "…"
request = "UID SEARCH UID 43:*"
…
```
- URL にはメールボックスを入れない（入れると curl が自分で SELECT を送るため）。メールボックスは `EXAMINE`（読み取り専用）で選ぶ
- curl の標準エラーは捨てる（ホスト名が入りうる）。終了コードだけを見る。標準出力（メールの中身）はメモリへ直接読む。**一時ファイルには書かない**

### 送る IMAP のコマンド（許可のリスト。これ以外は作れない）
| コマンド | 用途 |
|---|---|
| `EXAMINE <mailbox>` | 読み取り専用で選ぶ。`[UIDVALIDITY n]`・`[UIDNEXT n]` を読む |
| `UID SEARCH UID <n>:*` | 前回の最後の UID より後の UID の一覧（既読・未読に頼らない。`SEARCH UNSEEN` は使わない）。r106: 状態があるときだけ。起動時・`--dry-run` には使わない |
| `UID SEARCH UID <a>:<b>` | r106: 両端のある範囲。起動時（`notify_existing: true`）と `--dry-run` の「直近 `max_per_poll` 通」だけ |
| `UID FETCH <n> (UID BODY.PEEK[]<0.<N>>)` | 1 通の先頭 N バイト。`PEEK` なので既読（`\Seen`）にならない |

`SELECT`・`STORE`・`EXPUNGE`・`COPY`・`MOVE`・`DELETE`・PEEK なしの `BODY[]` などは、`imap::allowed` が通さない（作ろうとするとその場で止まる）。ユニットテストで拒否を、結合テストで偽の curl が受けたコマンドが全部許可のリストにあることを確かめた。

## 流れ（r106 で起動時を変えた）
r105 までは、初回・`--dry-run` に `UID SEARCH UID 1:*`（全件）を送っていた。大きい受信箱では応答が大きく、curl が終了コード 100 で落ちることがあった（記録は `protocol`）。r106 からは全件を検索しない。

1. 状態があれば（同じ起動の中の 2 回目から、または状態ファイルを読めたとき）: `EXAMINE` と `UID SEARCH UID <最後+1>:*`。IMAP の決まりで `n:*` は新着が無くても最大の 1 通を返すので、最後の UID 以下は捨てる。新着は古い方から `max_per_poll` 通まで、残りは次の回
2. 状態が無ければ（起動時・状態ファイルが無い・壊れている・読めない・別の口座のもの）: **`EXAMINE` だけ**を送り、`[UIDVALIDITY n]` と `[UIDNEXT n]` を読む。`UIDNEXT-1` を「最後に見た UID」にする（既読扱い。知らせない。記録の「起動時: N 通」の N は `* N EXISTS`）。過去のメールは流さない。全件の検索にも切り替えない
   - `notify_existing: true` のときだけ、直近 `max_per_poll` 通を判定する。`UID SEARCH UID <UIDNEXT-max_per_poll>:<UIDNEXT-1>` の両端のある範囲で探し、UID が飛び飛びで足りなければ幅を 4 倍・16 倍・64 倍と広げる（そこまで。それより古いものは見ない）
   - 応答に `UIDNEXT` が無いサーバーでは、失敗（理由コード `no_uidnext`、1001）として間隔を伸ばす。全件の検索には切り替えない（r105 は SEARCH の最大で補っていた）
3. 新着があれば `EXAMINE` と `UID FETCH`（新着ごと）を 1 回の curl で。`* n FETCH (UID u BODY[]<0> {len}` の後の len バイトを、r42 の `.eml` と同じ判定へ渡す。取れなかった UID も進める
4. UIDVALIDITY が変わったら、覚えていた状態を捨て、今ある分を既読にし直す（知らせない）
5. `--dry-run` も状態は使わず（書かず）、2 の「直近 `max_per_poll` 通」と同じ範囲だけを取って判定する

### 状態ファイル（r106）
- 置き場: 設定の `source.state_file` か、`mail-bridge --state-file F`（こちらが優先）。どちらも無ければ r105 までと同じくメモリだけ（起動し直すと、その時点の `UIDNEXT` から。止まっていた間の新着は知らせない）
- 中身は 1 行: `desk-companion-mail-imap v1 key=<16 桁> uidvalidity=<n> last=<n>`。`key` はホスト・ポート・ユーザー名・メールボックスの FNV（値そのものは書かない）。ユーザー名やメールボックスを替えると別の口座とみなし、UIDNEXT から始める
- 書き方: 同じフォルダの `<名前>.tmp` に 0600 で書いてから置き換える（前のファイルの権限が緩くても、書き直すと 0600）。状態が変わったときだけ書く
- 無い（`Missing`）・読めない・形が違う・別の口座（`Broken`）なら UIDNEXT から始め、次に書き直す。起動の記録に 1 行だけ出す（「状態ファイルがまだ無い」「…壊れている…」「状態ファイルから続きを見る」）
- 書けない（フォルダの権限など）ときは見回りを続け、記録に「状態ファイルを書けない（n 回目）」を出す
- 状態ファイルを読めたときは、止まっていた間の新着も古い方から `max_per_poll` 通ずつ知らせる（長く止めていたなら、ファイルを消してから起動すると UIDNEXT から始まる）

## 失敗のとき
| 理由コード | curl の終了コード | 動き |
|---|---|---|
| `auth_failed` | 67 | 間隔を伸ばす。`auth_fail_limit` 回続いたら見回りを止め、記録に 1 回だけ書く（話さない）。プロセスは落ちない。設定を直して起動し直す |
| `timeout` | 28 | 間隔を伸ばす |
| `network` | 5・6・7 | 間隔を伸ばす |
| `tls` | 35・51・53・54・58・59・60・64・66・77・80・82・83・90・91 | 間隔を伸ばす（証明書の問題も。`tls_verify: false` にはできない） |
| `curl_missing` | -1（起動できない） | 間隔を伸ばす |
| `too_large` | 100 | r106: curl 8.6 以降の `CURLE_TOO_LARGE`（応答が大きすぎる）と読める（手元の curl の版での確かめはしていない）。r105 までは `protocol` と記録していた。間隔を伸ばす |
| `no_uidnext` | 1001（応答に UIDNEXT が無い） | r106: 間隔を伸ばす。全件の検索には切り替えない |
| `protocol` | ほか、または応答に UIDVALIDITY が無い（1000） | 間隔を伸ばす |

間隔は `poll_interval_secs × 2^連続の失敗数`、最大 15 分。成功で元に戻る。記録に出すのは理由コードと終了コードの数だけ（ホスト名・ユーザー名・メールの中身は出さない）。

## プライバシー（r42 と同じ。テストで確かめた）
- 偽のサーバーのメールは r42 の見本（件名・本文・URL・アドレスに canary）。ホスト名は `canary-host.example.invalid`、ユーザー名は `canary-user`、パスワードは `canary-pass"q\uo:te x`（引用符・バックスラッシュ・コロン・空白入り）
- 偽の curl が記録した argv は `-q`・`-K`・`-` だけ（canary・ホスト名・パスワード・`INBOX`・`imaps` は 0 件）
- mail-bridge の標準出力・標準エラー・`--check-config`・`--dry-run`・エラー・ソケットへ送った JSON に、canary・`@`・`://`・`example.`・`.invalid`・`inbox`・`pass` は 0 件
- 標準入力の設定の中ではパスワードが正しく逃がされていること（`user = "canary-user:canary-pass\"q\\uo:te x"`）を確かめた
- `--check-config` は curl を呼ばない。ホスト名などは「set」、パスワードのファイルはあることと権限だけを出す

## 確かめたこと・確かめていないこと
**偽の curl で確かめた（事実）**: r106: 起動時・`--dry-run`・状態ファイルの無い/壊れた/別の口座のときに `UID SEARCH UID 1:*` を送らない、UIDNEXT を基準にする、UIDNEXT が無ければ失敗にする、状態ファイルを 0600 で書き起動し直しても続きから（止まっている間の新着を 1 回だけ）、壊れていれば過去を流さない、`--state-file` が効く。r43: 初回は既存を知らせない、新着 1 通を 1 回だけ、UID が進む、UIDVALIDITY が変わると状態を捨てる、`max_per_poll` で分ける、`fetch_max_bytes` で切ったメールもヘッダから判定できる、時間切れ・ネットワーク・認証の失敗で間隔が伸びる（最大 15 分）、認証の失敗が続くと止まりそれ以降 curl を呼ばない、おかしな応答（数でない UID・長すぎる literal・壊れたバイト）で落ちない、`--dry-run`・`--once`・`--check-config` が IMAP で動く、なりすましの友だちには怪しい知らせだけ。

**実サーバーで未確認（推測を含む）**:
- 本物の curl が、メールボックスの無い URL への `request = "EXAMINE …"` の後、`next` の次の URL で同じ接続を使い回し、選んだ状態のまま `UID SEARCH`・`UID FETCH` を送るか（curl の接続の使い回しの仕組みからそう動くと推測。使い回されないと SEARCH が「選んでいない」エラーになる）
- 本物の curl が、自分で作ったコマンド（`-X` / `request`）の応答の untagged 行（`* OK [UIDVALIDITY …]`・`* SEARCH …`・FETCH の literal）を、偽の curl と同じ形で標準出力に出すか。特に FETCH の literal の扱い
- サーバーごとの違い: `UIDNEXT` を返さないサーバー（SEARCH の最大で補う作り）、`n:*` の扱い、文字化けしたフォルダ名、接続数・回数の上限
- メールサービスの名前は未確認。Gmail のラベル（`X-GM-LABELS`）などサービス固有のものは使っていない（任意の拡張としてあとで足せる）

## オーナーの手順（設定のあと。実行していない）
1. アプリ パスワードを作る（作り方はメールのサービスによる。サービス名は未確認）
2. リポジトリの外にパスワードのファイルを作る: `umask 077; printf '%s\n' '<アプリ パスワード>' > ~/.config/desk-companion/mail-imap.pass; chmod 600 …`（シェルの履歴に残したくなければエディタで作る）
3. `examples/mail/imap.example.json` を写して `url_host`・`username`・`password_file` を書く（`enabled: false` のまま）
4. `mail-bridge --check-config my-imap.json` で「host: set」「権限 OK」を見る
5. `mail-bridge --config my-imap.json --dry-run`: 新しい方から最大 20 通（`max_per_poll`。r106 から UIDNEXT の手前の範囲だけを検索）を判定し、`imap-uid-N`・匿名 ID・判定・理由コードだけを出す。既読にならないことをメールのソフトで確かめる
6. うまくいかなければ、記録の理由コード（上の表）で切り分ける: `auth_failed`（ユーザー名・アプリ パスワード・IMAP が有効か）、`network`（ホスト名・ポート・ファイアウォール）、`tls`（証明書。検証は切らない）、`timeout`、`protocol`（上の「未確認」のどれか。偽の curl と本物の違い）
7. 確かめたら `enabled: true` と `socket`（本体の `--ext-events` と同じ。例は `/tmp/desk-companion-ext.sock`）と `state_file`（リポジトリの外）を書き、本体（`--ext-events`）を起動してから `mail-bridge --config my-imap.json`。設定ファイルも `chmod 600`
