# Discord で相棒と話す `discord-bridge`

オーナーが Discord のボイスチャンネルにひとりで入ると、bot も入ってくる（決めたチャンネルなら、ほかの人がいても入って居座る）。オーナーの声を companion へ渡し、相棒の返事を通話で流す。出先からスマホの Discord で、家の相棒と話すためのもの。既定はオフ。

## 今できること

- **入る・出る**: オーナーがボイスチャンネルにいて、ほかに誰もいない（bot も数える）ときだけ入る。オーナーが出たら出る。誰か来ても出る。ほかのチャンネルへ移ったらついて行く（`channel_ids` を書けば、その中だけ）
- **居座るチャンネル**: `shared_channel_ids` のチャンネルだけは、ほかの人がいても入り、誰か来ても出ない（オーナーが出たら出る）。ほかの人がいる間は、家と同じく呼びかけ（「ルナ」）が要る。オーナーがほかの人に話した言葉にまで答えないため。相棒の声は通話の全員に聞こえるので、いっしょにいる人に bot がいることを伝えておく
- **チャットで居座らせる**（`chat_channel_id` があるとき）: チャットに「ここにいて」（「ここにいていいよ」「ルナ、ここに残って」なども）と書くと、オーナーが今いるボイスチャンネルを覚えて、`shared_channel_ids` と同じく居座る。「ここは出ていいよ」「ここにいなくていいよ」で忘れる（設定に書いたチャンネルは設定から消す）。決まった言い方だけを受け、その文は companion へ渡さない。覚えたものは設定の隣の `discord-bridge-shared.txt`（1 行に 1 つの ID）に置き、立て直しても残る。ほかの人がいるので入らない・出たときは、そのチャンネルにつき 1 回だけ（立て直すまで）チャットにこの言い方を書いて知らせる
- **聞く**: どのチャンネルでも、オーナーの声だけを 16 kHz モノラルで解き、20 ms ずつ companion へ送る。黙っている間は 0 の並びを送る（companion の話し終えの見張りが時間を数えられるように）。ほかの人の音は使わない
- **話す**: companion から届いた声を、届いた順に通話で流す。割り込まれたら（`Stop`）、まだ流していない分を捨てる
- **チャット**（`chat_channel_id`）: そのテキストチャンネルにオーナーが書いた文を companion へ渡し、相棒の返事を同じチャンネルに書く。通話の外でも使える。読むのはオーナーの書き込みだけ（ほかの人・bot の文は読まない）。返事を待つ間は「入力中」を出す。長い返事は 1900 字ずつに分ける。返事のメンション（@everyone など）は効かせない。companion につながっていなければ、その旨を書く。オーナーだけが見られるチャンネルにする（返事に記憶・予定・メールの話が出るため）
- **作業の報告**（`report_dir`）: task-runner（`report_dir` を同じ場所に）が置いた報告を 3 秒ごとに拾い、全文を `report_channel_id` に、件名と結末（できた・うまくいかなかった・止めた など）だけを `report_brief_channel_id` に書いて、報告を消す。全文には task-runner が伏せ字（メール・鍵・番号）をかけてある。件名だけの方には答えの中身を出さないので、ほかの人も見るチャンネルにしてよい。件名は頼んだときの件名（声の頼みから作った短い名前）なので、そこに人に見せたくない言葉を入れて頼んだときは、そのまま出る。書けなかった報告も消す（同じ報告を何度も書かないため。声の inbox には残る）。どちらのチャンネルも片方だけでよい。報告に `"private": true` があれば（companion の夜のお薬の知らせ）、全文の方にだけ書き、件名だけの方には書かない。結末の言葉には `waiting`（返事待ち）もある
- **プレイ中・視聴中に一言**（`activity`）: オーナーの Discord の表示（「プレイ中」「視聴中」「配信中」「競技中」）の名前だけを読み、同じものを 2 時間続けると「Elden Ring、もう3時間目だよ。目くらい休めたら？」、夜中（既定 00:30-04:30）に 20 分続けると一晩 1 回「夜中にまだ YouTube 見てるの？」と、本体の `--ext-events` に渡す（source `apps`、kind `app_long`・`app_late`）。決まりは `app-bridge` と同じもの（`desk_companion_apps`、`docs/app-bridge.md`）。「再生中」（Spotify など）とカスタムの一言は数えない。Discord の状態が「退席中」なら操作なしとみなして切る（視聴中は切らない）。オフライン・非表示なら数えない。数えた時間はメモリの中だけ。Discord に出ないもの（表示を切ったアプリ、ブラウザの中の動画など）は分からない
- **E2EE**: Discord の通話の E2EE（DAVE。2026-03 から必須）は songbird 0.6.1 が扱う
- **`--echo`**: companion につながず、話した声を話し終えたあと（0.8 秒黙ったら）そのまま返す。bot の作り方・権限・E2EE が通るかを、companion なしで確かめるため

## companion の側（`--discord-audio`）

companion に `--discord-audio /tmp/desk-companion-discord.sock`（設定ファイルなら `discord-audio = "..."`）を付けると、そのソケットで bridge を待つ。bridge の `socket` と同じパスにする。

bridge が通話に入った（`Join`）から出る（`Leave`、または bridge が切れる）までの間だけ:

- **聞く**: マイクの音は捨て、届いたオーナーの声をマイクの周波数に揃えて、話し始め/話し終えの見張りに渡す。そのあとの聞き取り・呼びかけ・割り込みは家のときと同じ
- **話す**: 音の出口は機器に無音を書き、同じ声を bridge へ送る。出口のコールバックで送るので、声は実際の時間の速さで届き、再生の位置・口の動き・割り込みの決まりは家と同じに進む。鳴らし終えたら `End`、途中で止めたら（割り込み）`Stop`
- **呼びかけ**: オーナーとふたりきりの間は、呼びかけ（「ルナ」）なしで答える（窓が開いているときと同じ扱い。呼びかけを付けて話せば外して渡す）。bridge から `Company(true)`（ほかの人もいる）が届いている間と、通話から出たあとは、家と同じく呼びかけが要る
- 窓（Live2D）は家の画面でそのまま動く

チャット（`ChatIn`）は通話の外でも受ける。待っている間（話しかけの途中・割り込みの残り・おやすみモードの間は待つ）に 1 件ずつ取り出し、聞き取った文と同じ道で返事を決める（前のやり取り・記憶・作業の頼み・「今のは忘れて」も同じ）。その回は:

- 呼びかけなしで答える。短すぎる文を捨てる決まり・切れ端を持っておく決まり・聞き取りの直しは使わない（書いた文なので）
- 声は作らない（`ChatMute`）。つなぎの言葉も入れない。家のスピーカーも通話も鳴らない。決まった返事の文を `ChatOut` で返す
- 家の聞き取りの窓は開けない（出先で書いたあとに、家のマイクが呼びかけなしで聞かないように）。作業の頼みの聞き返しの答えも、次のチャットで受ける

companion の記録には `[discord-audio]` の行で、つないだ・入った・出た・切れた・ほかの人もいる／ふたりきりになった・チャットの文が届いたが出る（標準エラー）。チャットの回は `--- Discord のチャット（N 字）---` と「返事を返した（N 字）」。文の中身は `--log-text` のときだけ（聞き取った文と同じ）。bridge の記録はいつも字数だけ。

注意: 話し始めの見張りの値（`--listen-*`）は家のマイクで決めたもの。Discord の声（相手の端末で雑音を消し、黙っている間は 0）で合うかは、まだ測っていない。

声はメモリの中だけで扱い、ファイルには書かない。記録（標準エラー）に出すのは、入った・出た・つながったなどの出来事だけ。声もトークンも出さない。

## 作り方

本体のワークスペースの外にある（serenity・songbird・tokio が重く、libopus を作るのに cmake が要るので、普段の `cargo test --workspace` に持ち込まない）。

```sh
cd prototype/desk_companion_discord
. ../scripts/env.sh
cargo build --release      # discord-bridge ができる。cmake が要る（無ければ `pip install cmake` などで入れる）
cargo test --release
```

cmake 4 で libopus の CMakeLists が古いと言われたら `CMAKE_POLICY_VERSION_MINIMUM=3.5` を付ける。

## オーナーの準備

1. [Discord Developer Portal](https://discord.com/developers/applications) でアプリを作り、Bot のトークンを発行する。特権のある Intent は、チャット（`chat_channel_id`）を使うときだけ **Message Content** を入れる（入れずに `chat_channel_id` を書くと、Discord につなぐときに断られ、通話も使えない）。`activity` を使うときは **Presence** も入れる（入れずに `activity` を有効にすると、つなぐときに断られる）。Server Members は要らない
2. OAuth2 の URL Generator で scope `bot`、権限は **Connect** と **Speak**（チャットも使うなら **View Channel**・**Send Messages**・**Read Message History** も）にして、自分だけのサーバーに招待する
3. Discord の開発者モードを入れ、サーバー ID と自分のユーザー ID をコピーする
4. トークンを 1 行だけのファイルに置き、`chmod 600` にする。ほかの人が読めるファイルだと bridge は立ち上がらない
5. `discord-bridge.example.json` を写し、`enabled`・`token_file`・`guild_id`・`owner_user_id` を埋める

## 確かめ方

```sh
discord-bridge --check-config 設定.json          # 設定の読み（トークンは読まない）
discord-bridge --config 設定.json --echo         # 1. companion なしで: ボイスチャンネルにひとりで入り、話して、声が返るか
discord-bridge --config 設定.json                # 2. companion（--discord-audio 付き）とつないで話す
```

1 の合格: 入ると「通話に入った」と出て bot が来る。話して黙ると、同じ声が返ってくる。誰かが入ると「ほかの人が来たので通話から出た」と出て bot が出る。`shared_channel_ids` のチャンネルでは、誰かが入っても bot は残り、返ってくるのはオーナーの声だけ。

2 を常駐のビルドに触らずに試すときは、新しい companion を別の場所に作り、`scripts/live.sh` に `DC_COMPANION_BIN` で渡す。常駐の companion も同じマイクで聞くので、試す間は常駐を止める。

```sh
$T/autostart/run-all.sh stop                                  # 常駐を止める（ha-bridge などもいっしょに止まる）
DC_COMPANION_BIN=<新しいビルド>/release/companion scripts/live.sh --discord-audio /tmp/desk-companion-discord.sock --early-end --barge-in
discord-bridge --config 設定.json                             # 別のターミナルで
launchctl kickstart gui/$(id -u)/local.desk-companion         # 終わったら常駐を戻す
```

`live.sh` は画面のターミナル.app から動かす（マイクの許可のため）。常駐の声・頼みの文・記憶などの引数は付かないので、声や話し方はいつもと違ってよい。

2 の合格: companion の記録に `[discord-audio] 通話に入った` が出る。話しかけると、相棒の返事が Discord から聞こえ、家のスピーカーからは鳴らない。返事の途中で話すと止まる（`--barge-in` のとき）。通話から出ると、家のマイクとスピーカーに戻る。

## 設定

| 鍵 | 既定 | 中身 |
|---|---|---|
| `enabled` | `false` | `true` で動く |
| `token_file` | なし（必須） | bot のトークンのファイル（0600） |
| `guild_id` | なし（必須） | サーバー ID |
| `owner_user_id` | なし（必須） | オーナーのユーザー ID。この人とだけ話す |
| `channel_ids` | `[]` | 入ってよいボイスチャンネル（ふたりきりのとき）。空ならサーバーのどれでも |
| `shared_channel_ids` | `[]` | ほかの人がいても居座るボイスチャンネル。`channel_ids` に無くてもよい。その間は呼びかけが要る |
| `chat_channel_id` | なし | チャットのテキストチャンネル（オーナーだけが見られる所）。Message Content Intent が要る |
| `report_dir` | なし | task-runner の報告の置き場（task-runner の `report_dir` と同じ）。書くなら下のどちらかが要る |
| `report_channel_id` | なし | 報告の全文を書くテキストチャンネル（オーナーだけが見られる所） |
| `report_brief_channel_id` | なし | 報告の件名と結末だけを書くテキストチャンネル（ほかの人も見てよい所） |
| `socket` | `/tmp/desk-companion-discord.sock` | companion が待つ Unix ソケット |
| `activity` | なし | プレイ中・視聴中への一言。`app-bridge` の設定と同じ鍵のオブジェクト（`enabled: true` で動く。`others` の既定は `true`、`apps` の既定は空で、表示の名前をそのまま呼び名にする。`socket` は本体の `--ext-events`、既定 `/tmp/desk-companion-ext.sock`）。Presence Intent が要る |

## companion との枠

`desk_companion_proto::audio_link`。1 枠 = 種類 1 バイト + 長さ（u32 LE）+ 中身。companion が待ち、bridge がつなぐ。切れたら bridge が 0.5〜10 秒の間でつなぎ直し、通話に入っていれば `Join` を送り直す。

- bridge → companion: `Hello`・`Join`・`Leave`・`Company`（ほかの人もいるか。`Join` のあとと、変わったとき。つなぎ直したときも送り直す）・`Audio`（オーナーの声）・`ChatIn`（オーナーが書いた文。UTF-8）
- companion → bridge: `Hello`・`Audio`（相棒の声。周波数は自由。モノラル i16）・`End`（1 回の返事の終わり）・`Stop`（割り込み）・`ChatOut`（相棒の返事の文）
- 枠の版（`VERSION`）は 3。companion と bridge は同じ版どうしでしか話さないので、入れ替えるときは両方そろえる
