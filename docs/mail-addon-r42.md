# r42: メール連携のアドオン `mail-bridge`（既定オフ）

HA アドオン（`docs/ha-addon-r36.md`）・カレンダー（`docs/calendar-addon-r41.md`）と同じ形の別のアドオン。本体（companion）は**変えていない**。既存の `--ext-events` にそのまま渡す。
設定の `enabled: true` のときだけ動く。この試作が読むのは**ローカルの .eml と Maildir だけ**（実メールボックス・IMAP・OAuth・ネットワークには出ない）。

> **大事**: 怪しいメールの判定は目安です。見逃しも誤検知もあります。黙っていても安全とは限りません。開く前の最後の確認は人がしてください。

## できること（オーナーの方針どおり）
| 知らせ | いつ | 話す内容 |
|---|---|---|
| `mail_new` | 設定した送り主（アドレスかドメイン）・ラベル（`X-Gmail-Labels`、任意で `Importance`/`X-Priority`）・キーワードに一致した新着 | 「〇〇さんからメールが来たよ」。送り主が設定に無い（ラベル・キーワードだけ一致）ときは「メールが来たよ（重要）」で名前も出さない |
| `mail_suspicious` | ルールの点数がしきい値以上、かつ強い信号が複数の種類 | 「怪しいメールが来てるよ、開かないでね」 |

- 件名・本文・URL・アドレス・キーワードそのものは、声・LLM・本体の記録（`--ext-log` / `--log-text`）・mail-bridge の記録の**どれにも出さない**。出してよいのは送り主の呼び名（設定）か整えた表示名だけ
- 1 通が通常と怪しいの両方に当たったら、怪しい知らせだけ（1 回）
- 怪しいと判断した送り主（アドレス）には、`sender_block_h`（既定 24 時間）のあいだ通常の「〇〇さんから」を出さない
- 怪しい知らせのしきい値に届かなくても、怪しさの点数が `notify.max_doubt_score`（既定 4）を超えるか、認証が失敗（`AUTH_DMARC_FAIL` / `AUTH_FAIL`）なら通常の知らせは出さない（なりすましに「〇〇さんから」と言わない）
- 怪しい知らせの上限: 1 日 `max_per_day`（既定 3）回、同じ送り主ドメインは `domain_window_min`（既定 360 分）に 1 回。通常の知らせ: 同じ送り主は 10 分あける、1 日 30 回。そのうえで本体の決まり（夜間の無音・1 時間の上限・TTL・会話中・暗い間の間引き）を全部通る

## 取得の方式の比べ
| 方式 | 手間 | 安全（資格情報の場所・範囲・読み取り専用） | 取れる情報 | 依存 | Gmail 前提 |
|---|---|---|---|---|---|
| **ローカルの .eml / Maildir / メールソフトの書き出し**（この試作） | 小（フォルダを指すだけ。取り込みは別の道具） | ◎ 資格情報なし。読むだけ | 全部（ヘッダ・Authentication-Results・HTML・添付名） | std だけ | なし |
| **IMAP（`curl imaps://` を子プロセス、EXAMINE で読み取り専用）** | 中（アプリ パスワードの用意・0600 のファイル） | ○ パスワードはリポジトリの外の 0600 のファイル、curl へは標準入力（`-K -`）で渡す。IMAP には「読み取り専用の資格情報」は無い（アカウント全体に効く）。EXAMINE / `BODY.PEEK` で既読にしない | 全部（`BODY.PEEK[HEADER]` と本文を取れる） | curl（Mac・箱とも imaps 対応を確認済み）。TLS は curl 任せ | なし（どの IMAP でも） |
| Gmail API | 大（Google Cloud のプロジェクト・OAuth 同意画面・トークンの更新） | ○ `gmail.readonly` で読み取りに限れる。ただしトークンの保管と更新が要る | 全部（`format=raw` / `metadata`） | HTTPS と JSON（curl で可）＋ OAuth の流れ | あり |
| HA の IMAP 連携 | 中（HA 側の設定） | △ パスワードは HA に置く。HA のトークンも要る | 件名・送り主・本文の一部が中心（Authentication-Results・リンクは設定しだい。センサーの属性の大きさに制限） | ha-bridge の延長 | なし |
| Gmail の atom フィード | 小 | × 今は認証の扱いが不安定（推測）。未読の件名・送り主・要約だけ | 少ない（認証結果・リンク・添付なし。怪しさの判定がほぼできない） | HTTPS | あり |
| 転送のルール＋ローカルで受ける | 大（受け手の SMTP・ドメイン・常時起動） | △ 受け口を外へ開ける必要がある（攻撃面が増える）。転送で SPF の結果が変わる | 全部（ただし転送の Received・ARC が混じる） | SMTP の受け手 | なし |

**推奨: IMAP（`curl imaps://`、EXAMINE・BODY.PEEK で読み取りだけ、アプリ パスワードは 0600 のファイル）**。次点: **ローカルの .eml / Maildir**（メールソフトや `fetchmail`/`mbsync` などの既存の道具に取り込ませ、mail-bridge はフォルダだけを読む。資格情報を一切持たない）。
- 理由: IMAP はどのメールでも使え、怪しさの判定に要るヘッダ（Authentication-Results・Reply-To・Return-Path）・HTML のリンク・添付名が全部取れ、curl があれば新しい crate も TLS の実装も要らない。Gmail API は範囲を `gmail.readonly` に絞れる点で安全だが、OAuth の流れとトークンの管理が試作には重い
- 取り口は差し替えられる形にした: 取り口（いまは `scan::Scanner`）は「新着の生のメール（バイト列）と新着の鍵」を返すだけ。判定（`rules`）・知らせ（`Bridge`）は取り口を知らない。**この試作で実装したのはローカルの .eml / Maildir だけ**。IMAP は未実装（下の「先の段取り」）

### curl の imaps の確認（事実。接続はしていない）
- Mac mini: `curl 8.7.1 (x86_64-apple-darwin26.0) libcurl/8.7.1 (SecureTransport) LibreSSL/3.3.6`。Protocols に `imap imaps` がある
- 箱（Linux）: `curl 8.14.1 … OpenSSL/3.5.7`。Protocols に `imap imaps` がある
- 渡し方の案（未実行）: `curl --config -` に `url = "imaps://imap.example.invalid/INBOX"`・`user = "…:…"` を**標準入力**で渡す（引数・環境変数・記録に出さない）。中身はリポジトリの外の 0600 のファイルから読み、mail-bridge は curl の終了コードだけを記録する（cal-bridge の `-K -` と同じ流儀）。`--netrc-file` も同じく 0600 のファイルで使える
- 未確認（推測）: SecureTransport 版の curl での IMAP の IDLE は使えない（curl は IDLE を持たない）ので、数十秒〜数分ごとに `UID SEARCH UNSEEN` / `UID FETCH n BODY.PEEK[]` を呼ぶ形になる

### Gmail について（公開情報からの知識。実際には試していない）
- 事実（公開の文書で知られていること）: Gmail の IMAP を使うには 2 段階認証を有効にしてアプリ パスワードを作る必要がある（通常のパスワードでの IMAP は使えない）。職場・学校のアカウントでは管理者がアプリ パスワードを止められる。Gmail API の `https://www.googleapis.com/auth/gmail.readonly` は読み取りだけの範囲だが、Google はこれを「制限付き」の範囲にしており、公開アプリでは審査が要る（自分だけのテスト用のアプリなら審査なしで使える）。Gmail の IMAP には同時接続数・帯域の上限がある
- 推測: アプリ パスワードはアカウント全体（メールの送信も含む）に効くので、漏れたときの害は Gmail API の readonly のトークンより大きい。テスト状態の OAuth アプリのリフレッシュ トークンは期限が短い（7 日程度）と言われており、常時動かすのには不向き
- Gmail のラベル: IMAP では `X-GM-LABELS`（Gmail の拡張）で取れる。この試作は書き出したメールの `X-Gmail-Labels` ヘッダ（Google のデータ書き出しの形）を読む

## 怪しいメールの判定（ルールだけ・ローカル・理由コードだけを出す）
点数は「当たった理由コードの重みの合計」。**怪しい = 点数 ≥ `threshold`（既定 7）かつ 強い信号の種類 ≥ `min_strong`（既定 2）**。強い信号 = 重みが `strong_weight`（既定 3）以上の理由コード。種類は identity（送り主）・auth（認証）・link（リンク）・attachment（添付）・wording（文面）・weak で数える（同じ種類は 1 つ）。重みは設定で 0〜10 に変えられる。

| 理由コード | 既定の重み | 何を見るか |
|---|---|---|
| FROM_NAME_DOMAIN | 3 | 表示名にドメイン・アドレスがあり、From の組織ドメインと違う |
| REPLY_TO_MISMATCH | 2 | Reply-To の組織ドメインが From と違う（メーリングリスト・問い合わせ窓口でもよくある） |
| RETURN_PATH_MISMATCH | 1 | Return-Path が違う（配信会社経由ではふつう） |
| AUTH_DMARC_FAIL | 3 | Authentication-Results の dmarc=fail |
| AUTH_FAIL | 2 | spf / dkim の fail・permerror（Received-SPF も見る） |
| AUTH_SOFTFAIL / AUTH_NONE | 1 / 1 | softfail、どれも pass でなく none・neutral。Authentication-Results が無いメールは数えない |
| LINK_TEXT_MISMATCH | 3 | リンクの表示文字のドメインと href のドメインの組織が違う（href が From の組織か `tracking_domains` なら数えない） |
| LINK_IP / LINK_AT | 3 / 3 | IP アドレスのリンク、URL の中の `@`（`https://本物@偽物/`） |
| LINK_PUNYCODE / LINK_NON_ASCII | 2 / 2 | `xn--`、ASCII でない文字のホスト（似た文字） |
| LINK_SHORTENER / LINK_HTTP | 1 / 1 | 短縮 URL（`shorteners`）、暗号化なしの http |
| URGENT / URGENT_MANY | 1 / 2 | 急がせる・脅す語（日本語・英語）が 1 つ / 2 つ以上。「重要」「お知らせ」は既定の語に入れていない |
| CREDENTIAL | 2 | パスワード・本人確認・カード番号などを求める語 |
| ATTACH_DANGEROUS / ATTACH_DOUBLE_EXT | 3 / 2 | 危ない拡張子（exe・scr・js・iso・html・docm など）、二重の拡張子（`.pdf.exe`） |
| GENERIC_GREETING / NO_TO | 1 / 1 | 宛名なし（「お客様各位」「Dear customer」）、To・Cc が無い（Bcc だけ） |

- `trusted_domains`（組織ドメイン）: dmarc=pass ならそのドメインは怪しい扱いにしない（正規の通知の誤検知よけ）
- `tracking_domains`: メルマガの計測リンクのドメイン（表示文字との食い違いを数えない）
- 語の一覧（`urgent_words`・`credential_words`・`generic_greetings`）・`dangerous_ext`・`shorteners` は設定で丸ごと差し替えられる
- 組織ドメインは「最後の 2 ラベル（`co.jp` などは 3 ラベル）」の近似。公開接尾辞リストは持っていない

### 見本のメール（`examples/mail-samples`、全部架空）での結果（`--dry-run`、設定 all-rules）
| 見本 | 判定 | 理由コード |
|---|---|---|
| 01 友だち（呼び名） | notify（たろう） | - |
| 02 家族（表示名、RFC 2047） | notify（お母さん） | - |
| 03 重要ラベル（送り主は設定に無い） | notify（名前なし） | - |
| 04 キーワード | notify（名前なし） | - |
| 05 ふつうのメール | none | - |
| 06 メルマガ（計測リンク・【重要】） | none | RETURN_PATH_MISMATCH（minimal では LINK_TEXT_MISMATCH も。強い 1 種類なので none） |
| 07 正規のセキュリティ通知（認証 pass、急がせる語） | none | URGENT, CREDENTIAL（trusted_pass） |
| 08 フィッシング風（銀行を名乗る） | suspicious | 11 個（22 点、強い 3 種類） |
| 09 友だちのなりすまし（dmarc=fail） | suspicious（「たろうさんから」は出さない） | REPLY_TO, AUTH_DMARC_FAIL, LINK_TEXT, CREDENTIAL |
| 10 リンクの食い違いだけ | none | LINK_TEXT_MISMATCH（3 点、強い 1 種類） |
| 11 `.pdf.exe` の添付（dmarc=fail） | suspicious | AUTH_DMARC_FAIL, URGENT, ATTACH_DANGEROUS, ATTACH_DOUBLE_EXT |
| 12 日本語の件名（RFC 2047 の B と Q）・base64 の本文 | notify（はなこ） | - |
| 13 base64 と quoted-printable の multipart | none | - |
| 14 multipart/alternative（学校） | notify（学校の先生） | - |
| 15 壊れたメール | none（読めない。落ちない） | - |
| 16 punycode・短縮 URL・http・急がせる語 | none（7 点だが強い信号 0。strict では suspicious） | AUTH_NONE, LINK_PUNYCODE, LINK_HTTP, LINK_SHORTENER, URGENT_MANY |
| 17 `@` 入りの IP のリンク・Bcc だけ | suspicious | FROM_NAME_DOMAIN, LINK_IP, LINK_AT, NO_TO |

設定ごと（`examples/mail`）: minimal は notify 1・suspicious 4、all-rules は notify 6・suspicious 4、strict は suspicious 5（16 も）、lenient は suspicious 1（08 だけ。09 はなりすましの疑いで通常の知らせも出さない）。

### 合成メールでの見積もり（箱の中だけの作り物。リポジトリには入れていない）
正規風 100 通（個人・メルマガ・セキュリティ通知・請求書・メーリングリスト・古いサイト）とフィッシング風 100 通（信号をばらばらに 1〜多数）を 4 回（乱数の種 42・1・2・3）作って `--dry-run` した。

| 設定 | 正規風の誤検知 | フィッシング風の検出 |
|---|---|---|
| 既定（minimal / all-rules） | 0/400（0%） | 219/400（55%。回ごとに 44〜63%） |
| strict | 51/400（13%） | 359/400（90%） |
| lenient | 0/400（0%） | 67/400（17%） |

**限界（過大評価のおそれ）**: 合成メールはルールを書いた側が作ったので、ルールが拾う形に寄っている。実際のフィッシングは認証が通る（正規のドメインの乗っ取り・似たドメインを正しく設定）ことが多く、検出はこれより低いと考える。正規風も種類が少なく、誤検知は実メールではこれより多いと考える。実メールでの測定はしていない（実メールボックスに触れないため）。

### 見えないもの・できないこと（脅威の範囲）
- 添付の中身（マクロ・中の実行ファイル・暗号化 zip の中）は見ない。拡張子だけ
- リンク先のページの中身は見ない（ネットワークに出ない）。短縮 URL の行き先も見ない
- 乗っ取られた正規のアカウント・正規のドメインからのメール（認証は pass になる）はほぼ見逃す
- 画像だけのメール（文面が画像）は文面の語を拾えない
- 似たドメイン（`examp1e` のような ASCII の置き換え）は見ない。punycode と ASCII でない文字だけ
- 誤検知の例: 配信会社経由のメルマガ（リンクの食い違い・Return-Path）、IP のリンクを載せる機器の通知、「至急」「本人確認」を使う正規のセキュリティ通知、Reply-To が別のメーリングリスト。既定は「強い信号が 2 種類以上」なのでこれらは単独では知らせないが、重なれば知らせる
- 日本語の文字集合は UTF-8・US-ASCII だけ読む（ISO-2022-JP・Shift_JIS の件名・本文は文字化けとして扱い、語の判定が効かない。判定は落ちない）

## 本体へ渡す 1 行
- 通常: `{"source":"mail","kind":"mail_new","entity":"mail-<匿名ID>","value":"たろう","prompt":"メールが届いたことを、値の呼び名だけを使って一言で知らせてください。件名や中身は分からないので言わないこと。","fallback":"たろうさんからメールが来たよ。","priority":"normal"}`
- 送り主が設定に無い（ラベル・キーワード）: value は空、fallback「メールが来たよ（重要）。」
- 怪しい: `{"source":"mail","kind":"mail_suspicious","entity":"mail-s-<匿名ID>","value":"怪しいメール","prompt":"怪しいかもしれないメールが届いたので、開かないように一言でやさしく注意してください。中身は分からないので言わないこと。","fallback":"怪しいメールが来てるよ、開かないでね。","priority":"normal"}`
- 匿名 ID は起動ごとの塩とアドレス（怪しいは組織ドメイン）の FNV-1a の上位 32 ビット（暗号用ではない。起動をまたいでつながらない）
- priority は既定 normal（本体の確認: high は暗い間の thin を通り抜ける。怪しいメールを暗い部屋で知らせる必要は薄いと考えた。設定で high にできる）

### 決めた文だけを話せるか（本体の確認。事実）
本体は LLM があるとき**外のイベントは必ず LLM に渡す**（`run.rs`: `submit_ext` が受けたら LLM、LLM が無いか受けないときだけ fallback をそのまま話す）。prompt が空でも「短く知らせてください。」に置き換えて LLM に渡す。LLM の返事が 10 字未満・時間切れ（5 秒）・失敗なら fallback。なので「決めた文だけ」は今の本体ではできない（LLM なしの起動を除く）。
- そこで怪しい知らせは**メールの中身を一切含まない固定の頼み**と fallback にした。本体の返事は日本語の文法の制限（かな・漢字など）で縛られるので、LLM がラテン文字の URL・アドレスを出すことはできない（`keep_japanese` も通る）
- 本体の小さな変更の案（未実装・本体は変えていない）: 1 行の JSON に `"llm": false`（または `"fixed": true`）を足し、そのときは LLM を呼ばずに fallback を話す。怪しい知らせ・安全に関わる知らせの言い方を毎回同じにできる。ほかに `llm_record` の種類の名前に `mail_new`→「メールの新着」、`mail_suspicious`→「怪しいメールの新着」を足す（今は「家のセンサーの知らせ、種類 そのほか」で渡る）

## 設定の鍵（JSON。知らない鍵はエラー。password・token・secret・oauth・imap・server・url・user・credential を含む鍵もエラー）
| 鍵 | 既定 | 意味 |
|---|---|---|
| `enabled` | false | false なら何もしないで終わる（`--check-config`・`--dry-run` は動く） |
| `socket` / `dirs` | （enabled なら必須） | 本体の `--ext-events` のソケット / .eml のフォルダか Maildir（`new/`・`cur/` があれば Maildir） |
| `scan_s` | 30 | 見回りの間隔（秒、1 以上） |
| `notify_existing` | false | 起動時にあったメールも知らせる（既定は既読扱い。覚えるのはメモリだけなので、起動し直すとその時点のメールは既読扱い） |
| `max_bytes` | 10 MiB | これより大きいメールは読まない |
| `notify.senders[]` | [] | `{"match":"a@example.com" か "@example.com" か "example.com", "alias":"呼び名"}`（ドメインはサブドメインも含む） |
| `notify.labels` / `importance_header` / `keywords` | [] / false / [] | ラベル（`X-Gmail-Labels`）/ `Importance: high`・`X-Priority: 1,2` / 件名・本文の語（小文字で比べる） |
| `notify.min_interval_min` / `max_per_day` / `priority` / `max_doubt_score` | 10 / 30 / normal / 4 | 上の「できること」 |
| `suspicious.enabled` / `threshold` / `min_strong` / `strong_weight` | true / 7 / 2 / 3 | 判定 |
| `suspicious.max_per_day` / `domain_window_min` / `sender_block_h` / `priority` | 3 / 360 / 24 / normal | 怪しい知らせの上限・送り主の通常の知らせの停止 |
| `suspicious.weights` | 表のとおり | 理由コードごとの重み（0〜10） |
| `suspicious.trusted_domains` / `tracking_domains` / `shorteners` / `urgent_words` / `credential_words` / `generic_greetings` / `dangerous_ext` | 上の説明 | 正規の通知・メルマガ・「重要」を使う会社への許容 |

例（`examples/mail/`）: `minimal.json`（送り主 1 人）、`all-rules.json`（見本に合わせた全部入り）、`strict.json`（見逃しを減らす。誤検知が増える）、`lenient.json`（誤検知をさらに減らす）。全部 `enabled: false`。

## 使い方
```
mail-bridge --check-config examples/mail/all-rules.json          # 数だけ（アドレス・呼び名・語・パスは出さない）
mail-bridge --config examples/mail/all-rules.json --dry-run      # 見本を 1 通ずつ判定。ファイル名・匿名 ID・判定・理由コードだけ
mail-bridge --config my-mail.json --once                         # 1 回だけ見回る（起動時のメールは既読扱いなので、notify_existing: true と合わせる）
companion live … --ext-events /path/ext.sock & mail-bridge --config my-mail.json   # 本番（enabled: true にして）
```

## プライバシーの作り
- 件名・本文・URL・アドレス・キーワードは判定の関数の中だけで使い、判定の結果（`Verdict`）に残さない。出すのは匿名 ID・判定・理由コード・点数・数
- 表示名・呼び名は整える（制御文字・括弧・引用符・記号を消す、アドレス・URL・ドメインらしいものは名前にしない、12 字まで）。プロンプト注入の文を表示名に入れられても、括弧・句読点が消えた短い名前にしかならない（本体もさらに 40 字に切る）
- 設定の中身（アドレス・呼び名・語・フォルダのパス）は `--check-config` にも記録にも出さない（数だけ）
- テスト: 見本の件名・本文・URL・アドレス・添付の中身に `CANARY-…` / `canaryaddr` / `canary-url` を入れ、mail-bridge の標準出力・標準エラー・ソケットに渡した行に 0 件であることを確かめる（`tests/bridge.rs`）。Mac の本体の通しでは本体の記録（`--ext-log`・`--log-text`・`--log`）も grep した（`docs/records/mac-check-history.md` 2am）

## 先の段取り（実行していない）
1. IMAP の取り口: `fetch` を差し替えられる形にし、`curl --config -`（標準入力）で `imaps://…/INBOX;UID=n` を `BODY.PEEK` で取る。資格情報はリポジトリの外の 0600 のファイル（cal-bridge の `url_file` と同じ確かめ方）。既読にしないこと・EXAMINE だけを使うことを模擬の IMAP サーバー（ローカル）で確かめてから
2. Gmail: アプリ パスワードで上の IMAP。Gmail API はオーナーが OAuth を使ってよいと決めたら（`gmail.readonly`、テスト状態のアプリ）
3. 本体: `"llm": false` の固定の文、`mail_*` の種類の名前（上の案）
4. 誤検知の調整: オーナーの実メールでの `--dry-run`（オーナーの手元で。結果は理由コードの数だけを共有）

## オーナーに決めてほしいこと（仮の値で進めた）
- 取得の方式: IMAP（アプリ パスワード）でよいか、資格情報を一切持たない Maildir（取り込みは別の道具）にするか（仮: 試作は Maildir。推奨は IMAP）
- 怪しさのしきい値: 既定の「7 点・強い 2 種類」（誤検知ほぼなし、見逃し多め）でよいか（仮: そのまま）
- `.exe` などの危ない添付だけ（認証は pass）でも知らせるか（仮: 知らせない。strict にすると知らせる）
- 怪しい知らせの priority を high（暗い部屋でも話す）にするか（仮: normal）

## r43 の追記
IMAP の取り口を足した（`source: {"type":"imap", …}`、既定オフ、偽の curl でだけ確認、実サーバー未確認）。`docs/mail-imap-r43.md`。
