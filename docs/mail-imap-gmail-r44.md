# r44: mail-bridge の IMAP を Gmail で使う場合（docs だけ・実際の Gmail では未確認）

`docs/mail-imap-r43.md` の IMAP の取り口を Gmail（オーナーの回答: サービスは Gmail、フォルダは INBOX だけ）で使うときの補足。コードは変えていない（例の設定 `examples/mail/imap-gmail.example.json` を足しただけ）。
**実際の Gmail・Google アカウントには一度もアクセスしていない。** 下の「事実」は Google の公開ページ（ログイン不要）で 2026-11-05 に読んだ内容の要約。仕様は変わりうるので、使う前に出典を読み直すこと。

> 判定は目安です。見逃しも誤検知もあります。黙っていても安全とは限りません。

## 出典（確認日 2026-11-05）
- [A] Google アカウント ヘルプ「アプリ パスワードでログインする」 https://support.google.com/accounts/answer/185833?hl=ja
- [B] Gmail ヘルプ「Gmail を他のメール クライアントに追加する」 https://support.google.com/mail/answer/7126229?hl=ja
- [C] Google for Developers「IMAP, POP, and SMTP for Gmail」 https://developers.google.com/workspace/gmail/imap/imap-smtp （ページの更新日 2026-11-03）
- [D] Google for Developers「IMAP Extensions」 https://developers.google.com/workspace/gmail/imap/imap-extensions （ページの更新日 2026-09-15）
- [E] Google Workspace ヘルプ「Gmail bandwidth limits」 https://support.google.com/a/answer/1071518 （検索結果の要約で読んだ。ページの直接の取得は時間切れ）
- [F] Gmail ヘルプ「Gmail 用に IMAP メール クライアントの設定を選択する」 https://support.google.com/mail/answer/78892?hl=ja

## 1. 接続の情報（事実 [C]）
- 受信の IMAP は `imap.gmail.com`、ポート `993`、最初から SSL/TLS（implicit TLS）。mail-bridge の `imaps://` 固定・既定の 993 と合う
- 設定の例: `examples/mail/imap-gmail.example.json`（`enabled: false`）。`username` には Gmail のアドレスを書く（例は架空の `you@example.com`）。`password_file` はリポジトリの外の 0600 のファイル（例は架空のパス）。`mailbox` は `INBOX`、ほかは既定（120 秒ごと、1 通 256 KiB まで、1 回 20 通まで）
- `--check-config` は `enabled: false` のままでも値の形を確かめる（箱で、架空の値と 0600 のダミーのパスワードのファイルで確かめた。ホスト名・アドレス・パスは出ない）

## 2. アプリ パスワード（事実 [A][B]、推測・未確認は印をつけた）
- 事実 [A]: アプリ パスワードは 16 桁のパスコード。**2 段階認証プロセスを有効にしたアカウントでしか使えない**（作れない）
- 事実 [A]: Google はアプリ パスワードを「推奨しない。ほとんどの場合は不要」としており、「Google でログイン」（OAuth）を勧めている。mail-bridge は OAuth を使わない決定なので、アプリ パスワードを使う（オーナーの決定）
- 事実 [A]: 作る・消す場所は Google アカウントの「アプリ パスワード」のページ（[A] からたどる。画面の名前や場所は変わりうる）
- 事実 [A]: 2 段階認証を設定してもアプリ パスワードを追加できない原因として、2 段階認証がセキュリティ キーだけ、職場・学校などの組織のアカウント、高度な保護機能、が挙げられている
- 事実 [A]: Google アカウントのパスワードを変えるとアプリ パスワードは取り消される（作り直す）。使わなくなったら [A] のページから消せる
- 事実 [B]: Gmail は、Google のユーザー名と（ふつうの）パスワードを渡す第三者のアプリ・機器に対応しなくなった（いわゆる「安全性の低いアプリ」の許可は使えない）。2 段階認証を使っていればアプリ パスワードでログインできる、とある
- **未確認**: 表示される 16 文字が 4 文字ずつ空白で区切られて見えるか、入力で空白が要るか。公開ページ [A] には書かれていなかった。**推測**: 空白は表示のためで、パスワードのファイルには空白なしの 16 文字を書けばよい（一般に知られている扱い）。mail-bridge はファイルの中身をそのまま（末尾の改行 1 つだけ除いて）使うので、空白も入れたまま渡る。認証が失敗（`auth_failed`）したら、まず空白を除いて試す
- 注意: **アプリ パスワードはチャット・リポジトリ・設定ファイル・コマンドラインに書かない**（パスワードのファイルだけに書く。メール全体に効く鍵）

## 3. Gmail 側の IMAP の設定（事実 [B]）
- 事実 [B]: 個人の Google アカウントでは 2025 年 1 月から「IMAP を有効にする / 無効にする」の選択は無くなり、IMAP は常に有効。設定は要らない
- 未確認: Google Workspace（組織の管理する）アカウントでは、管理者の設定で IMAP やアプリ パスワードが使えないことがある（[A] に組織のアカウントではアプリ パスワードを追加できない場合がある、とある。IMAP の扱いは確かめていない）

## 4. Gmail の IMAP の違いと mail-bridge への影響
| 点 | 事実（出典） | mail-bridge への影響（推測・未確認を区別） |
|---|---|---|
| ラベルとフォルダ | 事実 [D]: Gmail は IMAP ではラベルをフォルダとして扱う。システムのラベルは `[Gmail]/…`（Important・Spam・All Mail など） | INBOX は「受信トレイ」のラベルの付いたメールの見え方。**推測**: UID は IMAP の決まり（RFC 3501）どおりフォルダごとに別で、INBOX の UID は INBOX の中だけで意味がある。アーカイブすると INBOX から消える（その UID は欠番になるだけで、mail-bridge は「最後の UID より大きい UID」だけを見るので問題ない） |
| INBOX に戻したメール | — | **未確認**: アーカイブしたメールを INBOX に戻したとき、新しい（大きい）UID が付くか。付くなら mail-bridge は新着として 1 回知らせる（古いメールでも）。付かないなら知らせない |
| UIDVALIDITY | — | **推測**: ふつうは変わらないが、変わることはある。mail-bridge は変わったら状態を捨て、今ある分を既読にし直す（その間の新着は知らせない） |
| 既読にしない | 事実（RFC 3501）: `BODY.PEEK[]` は `\Seen` を付けない。`EXAMINE` は読み取り専用で選ぶ | **実機未確認**: Gmail で PEEK の取得が既読にならないこと（想定は「ならない」）。オーナーの確認手順 5 で見る |
| 重要マーク | 事実 [D]: ラベルは `FETCH` の `X-GM-LABELS` で取れる（Gmail の拡張。`CAPABILITY` に `X-GM-EXT-1`）。重要は `[Gmail]/Important`（`\Important`） | 事実（コード）: mail-bridge は汎用の IMAP だけで、`X-GM-LABELS` は取らない（許可のリストに無い）。設定の `notify.labels` は書き出したメールの `X-Gmail-Labels` ヘッダを見る作りで、**推測**: IMAP で取ったメールにはこのヘッダが無いので Gmail では効かない。代わりに送り主のルール・`importance_header`（`Importance`・`X-Priority`）・キーワードを使う（例の設定は `importance_header: true`） |
| X-GM-LABELS に対応するなら | 事実 [D]: `X-GM-LABELS` は STORE でラベルの追加にも使える（書き込み） | 今回は実装しない。やるなら別の PR で、許可のリストに `UID FETCH n (UID X-GM-LABELS BODY.PEEK[]<0.N>)` の形だけを足す（STORE は足さない）。応答の読み取り（UTF-7 の名前）も要る |
| Authentication-Results | — | **未確認（公開ページでは確かめていない）**: Gmail は受け取るときに `Authentication-Results: mx.google.com; spf=… dkim=… dmarc=…` を付けることが一般に知られており、mail-bridge の AUTH_* の判定が効く見込み。実メールでは確かめていない |
| 迷惑メール | 事実 [D]: 迷惑メールは `[Gmail]/Spam`。事実 [F]: Gmail はクライアントに届く前に迷惑メール・マルウェアを振り分ける | INBOX だけを見るので、Gmail が迷惑メールに分けたものは mail-bridge には来ない。mail-bridge の怪しい知らせは「Gmail をすり抜けて INBOX に来たもの」への二重目の目安になる（Gmail の振り分けの代わりにはならない） |
| 帯域・接続 | 事実 [E]: IMAP のダウンロードは 1 日 2500 MB（Workspace のヘルプ。個人のアカウントの数字は確かめていない）。事実 [B]: 同時に 15 個までのクライアント。事実 [C]: IMAP のセッションは最長約 24 時間 | **推測**: mail-bridge は 120 秒ごとに curl を 1 回（新着があれば 2 回）呼び、毎回つなぎ直す（接続を持ち続けない）。見回りは数 KB、取るのは 1 通 256 KiB まで・1 回 20 通までなので、2500 MB に届くのは 1 日に約 1 万通の新着から。既定の 120 秒は余裕があると考える。**未確認**: 1 日約 720 回のログインが Google の不審なログインの扱いになるか |
| フォルダ名 | 事実（RFC 3501）: `INBOX` は大文字・小文字を区別しない特別な名前。事実 [D] の例でも `INBOX` | 画面の「受信トレイ」は IMAP では `INBOX`（mail-bridge の `mailbox` は既定の `INBOX` のままでよい）。日本語のフォルダ名は mail-bridge が未対応（INBOX だけなので影響なし） |

## 5. 実接続の確認の手順（オーナーが行う。ここでは実行していない）
`docs/mail-imap-r43.md` の「オーナーの手順」と同じ流れ。Gmail で違うところだけ:
1. Google アカウントで 2 段階認証を有効にし、[A] からアプリ パスワードを作る（名前は「desk-companion」など）
2. リポジトリの外に 0600 のファイルを作り、空白なしで 1 行で書く（r43 の手順 2。チャット・リポジトリには書かない）
3. `examples/mail/imap-gmail.example.json` を写して `username`（Gmail のアドレス）と `password_file` を書く（`enabled: false` のまま）
4. `mail-bridge --check-config my-gmail.json`（「host: set」「権限 OK」。接続はしない）
5. `mail-bridge --config my-gmail.json --dry-run`（新しい方から 20 通。`--once` は起動時のメールを既読扱いにするので、まず `--dry-run`）。そのあと Gmail の画面で、未読だったメールが未読のままかを見る
6. 切り分け（理由コードは r43 の表）:
   - `auth_failed`: アドレスの綴り、アプリ パスワードの空白・打ち間違い、2 段階認証、Google アカウントのパスワードを変えていないか（変えたら作り直し）、組織のアカウントか。5 回続くと止まるので、直してから起動し直す
   - `network` / `timeout`: ネットワーク・ファイアウォール（993 番）
   - `tls`: 証明書（検証は切れない）
   - `protocol`: r43 の「未確認」（curl が接続を使い回すか・応答の出し方）。記録を共有するときは理由コードと終了コードだけ
7. 確かめたら `enabled: true` と `socket` を書き、本体を起動してから `mail-bridge --config my-gmail.json`

## 6. 未確認の一覧（実際の Gmail でしか確かめられない）
- アプリ パスワードの空白の扱い
- PEEK の取得で既読にならないこと
- 本物の curl が `next` で接続を使い回し、EXAMINE の状態のまま SEARCH・FETCH を送れるか（r43 からの未確認）。自前のコマンドの応答（UIDVALIDITY・UIDNEXT・SEARCH・FETCH の literal）が標準出力に出る形
- Gmail が `UIDNEXT` を返すか（r106: 返さなければ起動時に `no_uidnext` で間隔を伸ばし続ける。全件の検索には切り替えない）
- INBOX に戻したメールの UID
- Gmail の付ける `Authentication-Results` の形
- 120 秒ごとのログインが問題にならないか
- 個人のアカウントの帯域の上限の数字

Google の仕様（アプリ パスワードの扱い、IMAP の有効・無効、帯域の上限）は変わりうる（[A][B][E]、2026-11-05 に確認）。
