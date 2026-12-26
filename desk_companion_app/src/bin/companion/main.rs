//! desk-companion のコマンド（Mac）。
//!
//!   companion live      常駐。マイクで話し終えるたびに 聞き取り（Haas）→ 返事（llama-server）→ 声（Irodori）→ 口 → 窓。
//!                       窓を閉じるか Esc で終わる。マイクが無ければ窓を出して待つ。--mic-wav W... でマイクの代わりに WAV を流す
//!   companion voice     文をそのまま声にする（聞き取り・返事なし。声と口と窓の確かめ）
//!   companion chat      文を聞き取った文として渡し、返事を考えさせて声にする（聞き取りなし）
//!   companion mic-check マイクだけを開いて、届いた量・強さ・話し始め/話し終えの見つかり方を出す
//!   companion echo-check（r69）自分の声をスピーカーから出してマイクで測り、回り込みの強さ・残る長さ・live の形で拾うかを出す
//!   companion devices   音の機器の一覧（読むだけ）
//!   companion llm-eval（r88）返事の LLM を問いの束（--eval-items F.jsonl）で測る（声・窓なし。eval/llm/ を参照）
//!   companion wake-check WAV を聞き取り、呼びかけの照合だけを数える（誤反応・聞き逃しの測定用。返事・声なし）
//!   companion asr-eval（r162）オーナーが手で動かす: 台本を 1 文ずつ読んで録り（0700 / 0600、送らない）、live と同じ Haas で字の誤りを出す
//!
//! r19: live は既定で呼びかけで聞き始める（文の頭が呼びかけの言葉のときだけ答え、ほかは捨てる）。窓が前にあるときの
//! スペースキー・窓のクリックで、次の 1 回は呼びかけなしで聞く。既定の呼びかけの言葉は「ルナ」（r73。--wake・wake.conf で変えられる）
//!
//! 声は Irodori-TTS（--irodori 起動用スクリプト。既定でサンプルの声を参照に。読めなければ自己参照）。使えないときは OS の声
//! （Kyoko）に替える。窓は公式の Cubism Core で 2D モデルを描き、ゆらぎ（呼吸・頭と体の揺れ）で髪・尻尾の物理を動かす。
//! 話すときの感情は返事の文から言葉で決める。音声はすべてメモリの中だけ（DC-ADR-3）。

mod args;
mod asr_eval;
mod checks;
mod config;
mod llm_eval;
mod memory_cmd;
mod setup;

use std::path::PathBuf;
use std::time::Instant;

use desk_companion_app::listen::LiveMic;
use desk_companion_app::run::{run, Config, InboxCfg, Input, LiveCfg, Logger, WindowCfg};
use desk_companion_proto::look::Framing;
use desk_companion_proto::vowel::VowelConfig;

use checks::{mic_check, wake_check};

/// r69: `echo-check` の既定の文（返事の長さの見本。短い・中くらい・長い）
const ECHO_TEXTS: [&str; 3] = [
    "うん、そうだね。",
    "おかえりなさい。今日はどうだった？ゆっくり休んでね。",
    "それはよかったね。明日は少し寒くなるみたいだから、上着を一枚持っていくといいよ。",
];
use memory_cmd::memory_cmd;
use setup::{
    make_asr_fix, make_llm, make_rec, make_voice, open_memory, read_wav, warm_start, warm_up,
    MemoryOpt,
};

/// 返事を聞く宛先（オーナーの llama-server）とモデルの名前。
const DEFAULT_HTTP_ADDR: &str = "127.0.0.1:8081";
const DEFAULT_HTTP_MODEL: &str = "gemma-4-26b-a4b-it-qat-q4_0";

/// Irodori の caption（声の様子を文で指定する）。
const IRODORI_CAPTION: &str = "落ち着いた若い女性の声で、やさしく話している。";

fn usage() -> ! {
    eprintln!("使い方: companion live (--haas LIBSPEECH GGUF [--haas-device auto|gpu|cpu] | --scripted 文) [--mic-wav W... [--mic-gap ms（間。既定 2500）]] [--turns N] [--hang ms] [--start-db dB] [--preroll ms] ＋ 声・窓・返事の引数");
    eprintln!(
        "        companion voice [--text 文 | --texts \"文|文|…\"] [--runs N] ＋ 声・窓の引数"
    );
    eprintln!(
        "        companion chat [--text 文 | --texts \"文|文|…\"] [--runs N] ＋ 声・窓・返事の引数"
    );
    eprintln!("        companion mic-check [--seconds 8] [--hang ms] [--start-db dB] [--trivial-acoustic（r46: 声の強さ dBFS も出す）] [--trace-levels F（r71: 20 ms ごとの強さ dB の数だけを F に書く。0600。音・文は書かない）]");
    eprintln!("        companion echo-check ＋ 声の引数 [--text 文 | --texts \"文|文|…\"] [--start-db dB] [--hang ms] [--barge-in-db dB]（r69。自分の声の回り込みを測る。記録は強さの数だけ）");
    eprintln!("        companion devices");
    eprintln!("  声: [--irodori LAUNCHER] [--caption C] [--ref F... | --ref-dir D | --self-ref | --no-ref] [--irodori-timeout 秒] [--max-restarts N] [--no-fallback] [--fake] [--no-warm] [--melt-pick K（短い区切りを K 個作り近さの高い方）] [--melt-retry | --no-melt-retry（溶けたら 1 度作り直す。r27 から既定オン）] [--melt-punct（短い区切りの「。」を声だけ「！」に）] [--irodori-model M（既定は v4.1-Small-MF）] [--no-split-comma（読点「、」で区切らず文単位で作る。既定オフ）] [--tail-clean off|wave|asr|asr-always（末尾の言葉にならない音を波形／Haas トークン時刻で切除。既定 off）] [--tail-retry（末尾が急断・語尾欠けのままなら別 seed で 1 度作り直す。既定オフ）] [--end-bang（夜間 B。声に渡す文だけ終わりの「。」「、」を「！」に。既定オフ）] [--end-bang-on-cut（r33。切れた区切りだけ「！」で作り直す。既定オフ）] [--no-fast-first] [--no-warm-ping]");
    eprintln!("  区切りの終わり: [--tail-fade ms（既定 50。切れている区切りの最後を 0 まで下げる。0 で下げない）] [--no-ext-voice-gather（r116: 外のイベントの一言の区切りを作ったそばから鳴らす。既定は全部作り終えてから 1 つの声で鳴らし、文の間を空けない）]");
    eprintln!("  遅れの記録: [--latency-every N（r133: 話しかけを N 回終えるごとに、区間ごとの遅れ（件数・p50・p95）を記録に 1 行出す。既定 0 = 出さない。終わりのまとめには必ず出す）]");
    eprintln!("  文の間: [--gap-stretch（r141: 次の文の声がまだ届かず間が空きそうなとき、今の文の終わり（最後の 1 秒まで）を声の高さを変えずに少し延ばして待ちを薄くする。1 文 300 ms・1 回の返事で 3 回まで。最後の文・次が届いている文は延ばさない。既定オフ）] [--gap-stretch-ratio R（延ばす速さ。0.85〜1.0 に丸める。既定 0.9。--gap-stretch と一緒のときだけ効く）] [--tts-join（r163: 台本の読み上げ・おやすみモードだけ、読点では切らずに文ごと（短い文はつなげる）に声を作り、閉じかっこを同じ文に残し、切れ端の頭と終わりの無音をそろえて頭と終わりをなめらかにする。既定オフ）]");
    eprintln!("  出口: [--out-buffer-frames N（r136: 出口のバッファを N フレームで頼む実験。32〜8192、0 は付けないのと同じ。既定は付けない = 機器の既定の大きさ。機器の範囲に収め、作れなければ既定に戻す）] [--startup-test-tone（r167: 起動時に音の出口を開く。既定オフ。一部のスピーカーは開いたときに機械音を出すので、既定は最初の声のときに開く）] [--audio-null（r180: 音の出口の機器を開かず、声を実際の時間の速さで捨てる。確かめ用。既定オフ）]");
    eprintln!("  窓: [--window model3.json --core LIB [--idle motion3.json]] [--size WxH] [--upper R] [--no-ambient] [--mouth-voice-level（r53。口の開きを声の強さの 3 段で。既定オフ）] [--sleepy-hours HH:MM-HH:MM（r156。深夜の眠い仕草・穏やか返事の眠い化。既定オフ）]");
    eprintln!("  背景（r150、既定オフ）: [--background-dir DIR（morning.png・day.png・night.png と *-dark.png / bright.png / dark.png）] [--background-hours M,D,N（既定 5,10,17）] [--background-fade-ms N（既定 1200、0 で即切り替え）]");
    eprintln!("  返事: 既定は {DEFAULT_HTTP_ADDR} へ HTTP で聞く。[--llm-http ADDR] [--llm-model M] [--llm-timeout 秒] [--llm-max-chars N] [--llm-max-tokens N] [--llm-system 文] [--llm-examples turns|inline|marked|off] [--llm-examples-file F.jsonl（例を 1 行 1 組の JSON。user と reply で差し替える）] [--llm-lora ID[:強さ],…（返事の頼みだけ llama-server の LoRA を効かせる。既定オフ）] [--llm-lora-when down|always（down なら落ち込み・失敗の話のときだけ LoRA を効かせる。既定 always）] [--plan-critique on|off|F.jsonl（計画の話のときだけ、甘い前提を一言指摘する向け方と例を添える。F は例の差し替え。既定オフ）] [--llm-dump F.jsonl（頼みの messages と返事を 1 行ずつ足す。0600。学習の組を作るため）] [--llm-temperature T] [--llm-stream（返事を流れで受け、最初の区切りを先に作る）] [--avoid-short prompt,check,grammar（r27。溶けやすい短い返事を避ける。既定オフ）] [--avoid-short-min N（既定 8）] [--no-llm-warm] [--no-zh-ban（r65。中国語の言葉のトークンを禁じない）] [--no-llm]");
    eprintln!("  知らせ（live）: [--inbox DIR] [--inbox-state F] [--inbox-every 秒] [--inbox-after-talk 秒] [--quiet 23-7 | --quiet off] [--mute-minutes 分（M の長さ。既定は次の夜明けまで）]");
    eprintln!("  知らせの確かめ用（live）: [--sim-clock HH:MM[:SS]（今日のこの時刻から）] [--sim-speed 倍] [--sim-keys F@09:00,M@sound2]");
    eprintln!("  呼びかけ（live）: 既定は「{}」（前に「ねえ」を付けてもよい）。[--wake \"言葉|書き方…\"] [--wake-config F（既定 $DC_TRIAL/wake.conf があれば）] [--wake-fuzzy] [--wake-sound（r74。子音が同じで母音 1 拍の違いまで当てる。既定オフ）] [--wake-window 秒] [--wake-follow 秒（r76。返事のあと呼びかけなしで聞く。既定 8、0 で開けない）] [--wake-off（いつも答える）] [--sim-button N,M（確かめ用）]", desk_companion_app::wake::DEFAULT_PHRASES);
    eprintln!("        companion wake-check --haas LIB GGUF --mic-wav W... [--wake …] [--wake-fuzzy] [--wake-sound] [--show-text（確かめ用の WAV の文を出す）]");
    eprintln!("        companion asr-eval [--haas LIB GGUF] [--out DIR（置き場の根。既定 $DC_TRIAL/asr-eval → $T/asr-eval → ~/desk-companion-proto-trial/asr-eval）] [--freeform（自由に話して、言いたかった文を打つ）] [--score-only DIR（録った置き場を採点だけ。マイクは開かない）] [--haas-keywords 言葉（既定 ルナ。live と同じ。asr-eval では「|」で区切るといくつも）] [--asr-keywords-all（測る用: どの文も寄せて聞く）] [--asr-keywords-alpha X（測る用: 寄せる強さ。既定 1.0）] [--asr-no-keywords（測る用: 寄せない）] [--score-out DIR（結果をここに書く）] [--score-from-jsonl FILE（別に動かした聞き取りの文 {{id, hyp, ms}} で採点。聞き取りはしない）] [--prompts FILE（r164: 録る台本を 1 行 1 文のファイルに。# と空の行は飛ばす。既定は内蔵の 50 文）] [--wake …]（r162。端末から手で動かすときだけ録る。0700 / 0600、送らない）");
    eprintln!("        companion text-check [--wake …]  （r101: 標準入力の 1 行 1 文を、呼びかけ・文の終わりの呼びかけ・切れ端・話し終えの見立てでタブ区切りに）");
    eprintln!("  割り込み（live、r54。既定オフ）: [--barge-in（話している途中に強い声が来たら声を止めて聞く。回り込みの消し込みは無い）] [--barge-in-guard-ms 既定 {}] [--barge-in-db 既定 {}（どちらも実マイク未測定の仮値）] [--barge-backchannel（r79。相づちでは止めない）] [--barge-decide-ms 既定 800]", desk_companion_app::barge::DEFAULT_GUARD_MS, desk_companion_app::barge::DEFAULT_MIN_DB);
    eprintln!("  話し終えの下見（live、r77。既定オフ）: [--early-end（黙って少しで聞き直し、文の終わり方で待ちを変える）] [--early-end-ms 既定 250] [--hang-incomplete 既定 1200（途中らしいとき）] [--early-reply（r78。どちらでもないとき、待つ間に返事を頼み始める）]");
    eprintln!("  聞いている間のあいづち（live、r135。既定オン）: 長めに話している途中の息継ぎで、小さく「うん」「へえ」など。[--no-backchannel（止める）] [--backchannel-level low|mid|high（既定 low。最初に待つ・間隔・1 回の話しかけの上限 low 6 秒・10 秒・2 回、mid 5・8・2、high 4・6・3）] （--listen-backchannel は非推奨: 既定オンなので何も変えない。付けると記録に 1 度だけ知らせる）");
    eprintln!("  長い話しかけ（live、r118。既定オフ）: [--listen-long-ms N（例 45000。15 秒ごとの区切りを先に聞き取ってつなぎ、N ms まで 1 つのターンとして聞く。15001〜60000、0 でオフ）]");
    eprintln!("  マイクの開き直し（live、r132。既定オン）: [--no-mic-reopen（流れが止まったら既定の入力を開き直さない）] [--mic-reopen（明示のオン。後から書いた方が勝つ）]");
    eprintln!("  今日の日付・場所（r84）: 既定で、日付・時刻・天気・場所の言葉のときだけ今日の日付を添える。[--place 場所] [--context-config F（既定 $DC_TRIAL/context.conf があれば。place = 場所）] [--no-context]");
    eprintln!("  窓の出し方（r92。iPad の Sidecar など）: [--window-resizable（縦横比を保って広げられる・全画面にできる）] [--window-borderless] [--window-topmost] [--window-pos X,Y] [--window-fps N（1 秒に描く枚数。1〜60、既定 30）] [--window-idle-fps N（話していない静かな間の枚数。0〜60、既定 15、0 で落とさない）] [--window-threads N（絵を描く手の数。1〜16、既定 4）] [--window-idle-threads N（静かな間の手の数。1〜16、既定 1）] [--window-follow-extra（r95: 2 枚目の画面が現れたら移り、消えたら戻る）]");
    eprintln!("  ブラウザに映す（r96。iPad の Safari など）: [--web-view ADDR:PORT（例 0.0.0.0:8765）] [--web-view-fps N（既定 15）] [--web-view-token FILE|off（既定 $DC_TRIAL/web-view-token、0600。off は合言葉なしで、家の中の IP からだけ受ける）] [--web-view-story-audio（r104。おやすみモードの声を、頁で「音を iPad で鳴らす」を押した iPad から鳴らし、Mac は無音）] [--web-view-all-audio（3D フロントエンド向け。/audio に聞き手がつながっている間は通常会話を含む全ての声を流す）] [--web-view-memory（/memory の頁で、覚えていることの一覧・忘れさせる・日記を読む。記憶と合言葉が要る）]");
    eprintln!("  呼びかけの確かめ（r90）: [--haas-keywords 言葉（5 字までの短い文が呼びかけでなければ、言葉に寄せて聞き直す）] [--wake-log-text（捨てた文も記録に書く）]");
    eprintln!("  切れ端と呼びかけ（live、r99。既定オフ）: [--hold-fragments（窓の中の、かなだけ 3 字以下の切れ端に返事をせず次の話につなぐ。話している間の切れ端では止まらない）] [--wake-tail（「〜、ルナ」のように文の終わりの呼びかけも受け付ける）]");
    eprintln!("  前のやり取り（live、r100。既定 0）: [--llm-history N（返事の頼みに、この会話のやり取りを後ろに足していく。N 組を超えたら古い半分を落とす。10 分話さなければ新しい会話）] [--llm-slot N（llama-server のスロットを固定）] [--llm-ext-slot N（r105: イベントの言い方と温めの頼みだけ別のスロットに）] [--llm-keep-warm S（r105: 待っている間、S 秒ごとに重みを温める頼みを送る。既定 0＝送らない）]");
    eprintln!("  調べるかの判断の測り: companion search-judge-eval --eval-items F.jsonl（1 行 {{\"text\",\"want\":\"search\"|\"skip\",\"kind\",\"before\"?}}。外れた文も出すので手元で見る）");
    eprintln!("  LLM の測り（r88）: companion llm-eval --eval-items F.jsonl [--eval-out OUT.jsonl] [--eval-gap-ms 600] [--runs N] ＋ 返事の引数");
    eprintln!("  朝の一言の今日の予定（r103。既定なし）: [--morning-agenda FILE（cal-bridge の agenda が書く今日の予定。朝の一言のときだけ読んで添える）]");
    eprintln!("  天気予報（r85。既定オフ）: [--weather CMD（起動時・日付の替わった後・5・11・17 時の発表の後に CMD 場所 を回し、天気の言葉のときだけ添える。例 scripts/weather-jma.sh）]");
    eprintln!("  調べもの（live、r81。既定オフ）: [--delegate-search CMD（「〜を調べて」を裏で CMD 調べる言葉 に任せ、結果を待っている間に話す。例 scripts/web-search.sh・scripts/gemini-search.sh）] [--delegate-auto（頼みの言い方が無くても、制度・補助金・価格・数値・組織の問いは調べる。90 秒に 1 回まで）]");
    eprintln!("  聞き取りの直し（live、r161。既定オフ）: [--asr-fix（聞き取った文を、手元の LLM で聞き間違いだけ直す。呼びかけだけの文は直さない。--no-llm なら直さない）] [--asr-fix-ms N（待つ上限 ms。既定 350。過ぎたら、もとの文で進む）] [--asr-fix-slot N（頼む llama-server のスロット。既定は --llm-ext-slot。会話の --llm-slot と同じにはできない）]");
    eprintln!("  台本の読み上げ（live、r159。既定オフ。おやすみモードとは別）: [--script-read（iPad の /stories 頁で「読む」を押したら、その台本をすぐ読む。--web-view と合言葉のファイルが要る（--web-view-token off では使えない）。iPad で聞くなら --web-view-story-audio と頁の「音を iPad で鳴らす」）] [--script-dir D（置き場。既定は --story-dir、無ければ $DC_TRIAL/stories）]");
    eprintln!("  作業の頼み（chat・live、r158。既定オフ。調べものとは別）: [--task-ask --task-queue DIR（「Claudeに〇〇頼んで」「Geminiに〜調べてもらって」→聞き返し→「うん」で DIR に作業の札を 0600 で置く。動かすのは別の task-runner、結果は inbox に届く。時間の上限は既定なしで、「さっきの依頼やめて」「Claudeの依頼キャンセル」で止める札を置く。「作業どうなってる？」で様子を答える）] [--task-confirm-s 秒（答えを待つ時間。既定 60、10〜600）] [--task-redact（聞き返しの前に、メール・電話・郵便番号・カード番号らしい数字・鍵らしい文字列・パスワードの後の語を［伏せ字］にする。既定オフ）]");
    eprintln!("  つなぎの言葉（live、r77。既定オフ）: [--filler（問いかけのとき・返事が遅れるときに「えっとね」など）] [--filler-delay-ms 既定 2000]");
    eprintln!("  短すぎる聞き取り（live、r45。既定オフ）: [--drop-trivial-utterance（相づち・フィラー・記号だけなら返事をしない）] [--trivial-mode noise|fillers|short（既定 noise。fillers は「うん」を残す、short は OpenAmika に倣った長さの規則）] [--trivial-acoustic（r46: さらに声が短いか小さいときだけ）] [--trivial-short-ms 既定 {}] [--trivial-quiet-db 既定 {}（どちらも実マイク未測定の仮値）]", desk_companion_app::trivial::DEFAULT_SHORT_MS, desk_companion_app::trivial::DEFAULT_QUIET_DB);
    eprintln!("  記憶（chat・live、r48。既定オフ）: [--memory-dir DIR] [--memory-daily]（両方そろったときだけ。会話は当日分だけ DIR に 0600 で保存し、翌日に要約 1 つを返事の頼みに入れる）[--memory-rollup（r52。週と月。上の 2 つも要る）] [--memory-recall（r58。聞いた文の語で要約を探して当たったものを入れる。上の 2 つも要る）] [--memory-forget-voice（r59。「今のは忘れて」→聞き返し→「うん」で今日の会話の最後の 1 件を消す。上の 2 つも要る）] [--memory-diary-voice（「日記読んで」「昨日の日記読んで」で保管庫の日記を読み上げる。--memory-dream が要る）] [--memory-dream VAULT（r102。要約の代わりに前の日の会話を読み直し、Obsidian の保管庫に日記・あなたのこと・続きの話・頭の中を書く。頭の中は返事の system の終わりに 300 字まで。上の 2 つも要る）] [--memory-today YYYY-MM-DD（確かめ用）] [--memory-max-chars N（KV の実測用。既定 120）]");
    eprintln!("    （既定オフ）[--memory-guard（避ける時間帯・作業印ファイル・空きメモリ不足の間は記憶の整理を始めず、走っていれば止める。--memory-dir と --memory-daily も要る）] [--memory-avoid HH:MM-HH:MM（繰り返し可。既定 01:00-06:00。--shiori-night がオンならその時間も足す）] [--memory-avoid-margin-min N（避ける時間の開始何分前から新しく始めないか。既定 30）] [--memory-busy-file PATH（モデル作業中の印ファイル）] [--memory-busy-stale-min N（印ファイルを新鮮とみなす分。既定 10）]");
    eprintln!("    （既定オフ）[--memory-reflect（返事への反応〈続いた・お礼・割り込まれた・言い直された・否定された・聞き返した〉を言葉と時間だけで決め、日ごとの回数だけ DIR/sig/ に 120 日残す。本文は持たない。--memory-dream があれば週のふりかえりに数を書き足す。--memory-dir と --memory-daily も要る）] [--memory-mood（会話の印から機嫌を日をまたいで持ち越す。3 日以上話さないと少しすね、今日 6 回返事をしたら戻る。この 7 日のうち 5 日以上話していて否定がお礼より多くなければ少しやわらかい。返事の指示に一文足すだけ。--memory-reflect が要る）]");
    eprintln!("    （既定オフ）[--memory-keep-versions（記憶の整理〈読み直し・見直し・週と月の要約・日次の掃除〉を、版を残す一括の置き換えにする。書く前に今の中身を DIR/versions/ に取り、途中で失敗したら戻す。--memory-dir と --memory-daily も要る。--memory-dream の保管庫もそのまま版に入る）]");
    eprintln!("        companion memory list|forget|wipe --memory-dir DIR [--today | --date YYYY-MM-DD | --last N] [--yes]（--yes が無ければ件数を出すだけ）");
    eprintln!("    （既定オフ）[--memory-impression（--memory-dream の読み直しの終わりに、保管庫の 印象.md へ雰囲気〈最近 14 件の日記から毎晩作り直す。根拠の日付つき〉と話題の目次〈話題ごとに一行の様子と出た日の日記へのリンク〉を書く。雰囲気とよく話す話題の名前〈日付・様子は入れない。200 字まで〉を頭の中と並べて返事の system に入れ、聞いた文に目次の話題の名前があれば、その話題が出た日の日記を新しいほうから 2 件まで入れる）]");
    eprintln!("  毒の強さ（既定オフ）: [--tone gentle|normal|spicy（やさしめ＝指示のまま・ふつう＝めんどくさい頼みや言い訳に一言の毒・毒多め＝ふだんの話でもからかう。落ち込み・疲れ・具合・困りごと・調べものには入れない。live では声の「毒多めでいいよ」「もうちょっと優しくして」「毒なしで」「いつもの感じに戻して」で替える）] [--tone-state FILE（声で替えた強さを残す）]");
    eprintln!("    （既定オフ）[--memory-notes DIR（task-runner の notes_dir。聞いた文に「調べてもらった」「頼んだ」「Claude」「ジェミニ」などがあるときだけ、件名と頼んだことの語で当たった調べものメモ〈無ければ「調べてもらった」などのとき 14 日以内の一番新しいもの〉の答えを 300 字まで入れる）]");
    eprintln!("        companion memory impression-check --memory-dir DIR --vault DIR [--http ADDR] [--gap-ms N]（保管庫の日記から、印象を古い日から順に作り直す。目次は日記ごと、雰囲気は最後に 1 回。数だけ出す）");
    eprintln!("        companion memory signals --memory-dir DIR [--last N]（--memory-reflect の会話の印を、日ごと〈既定 14 日〉と合計で出す）");
    eprintln!("        companion memory recall-check --memory-dir DIR --text \"文\" [--memory-today YYYY-MM-DD]（r60。思い出す仕組みの点を見る。本文は出さない）");
    eprintln!("  Discord（live、既定オフ）: [--discord-audio SOCK（discord-bridge と音を行き来する。通話の間はマイクとスピーカーの代わりに使う）]");
    eprintln!("  外のイベント（live、r36。既定オフ）: [--ext-events SOCK（Unix ソケットで 1 行 JSON を受ける。ha-bridge など）] [--ext-quiet 22:00-07:00（既定なし）] [--ext-max-per-hour N（既定 3）] [--ext-queue-ttl 秒（既定 20）] [--ext-convo-hold 秒（既定 30。この間は priority low を捨てる）]");
    eprintln!("    （r117、既定オフ）[--ext-night-mail-hold（夜間の無音の間のメールの知らせを捨てずに件数と呼び名だけ取っておき、朝の一言に足す）] [--ext-night-mail-wait 分（朝の一言が来ないとき、明けてから待つ分。既定 120、0〜720）]");
    eprintln!("    （r38）[--ext-quiet-exempt kind,...（夜間の無音の例外。既定 morning。\"\" で例外なし。ほかの抑制はそのまま）]");
    eprintln!("    （r37）[--ext-dark-policy off|thin（既定 off。thin: 部屋が暗い間は おかえり・朝の一言・priority high だけを 1 時間に 1 回まで）] [--ext-log FILE（話した・捨てたを JSONL で。0600。本文は --log-text のときだけ）]");
    eprintln!("  おやすみモード（live、r97。既定オフ。--ext-events の暗さで始まる）: [--story] [--story-window 21:00-02:00] [--story-dark-s 60] [--story-minutes 12] [--story-gap-ms 3500] [--story-dir D（既定 $DC_TRIAL/stories）] [--story-caption C|off] [--story-prefix 👂🐢|off] [--story-volume 0.6] [--story-pick K（r101: K 個の seed で作り、聞き取り直して文に近い声を使う。--haas が要る。既定 1＝選ばない）] [--story-prepare K（r101: 会話が 30 分なければ、次に読む台本の声を前もって K 通りずつ作る。既定 0）] [--story-prepare-dir D（r105: 前もって作った声を D にも取っておき、立ち直しても作り直さない。既定はメモリの中だけ）]");
    eprintln!("  ラジオの一言（live、r55。既定オフ）: [--radio-briefing（地域の時刻を過ぎたら 1 日 1 回、短い一言を話す。話す間は窓の題に ON AIR）] [--radio-at HH:MM（既定 08:00。この機械の地域の時刻。--sim-clock で確かめられる）] [--radio-state FILE|off（既定 $DC_TRIAL/radio-state.txt、0600。話した日の番号だけ。再起動しても同じ日にもう一度話さない。確かめ用の時計では残さない）]");
    eprintln!("  なでる・つつく（live、既定オフ）: [--touch]（窓か iPad の頁で頭を左右になでると照れ隠しの一言、続けてつつくと「…しつこいんだけど」。決めた文で LLM は使わず、声は起動時に作る。短いクリックは今までどおり。設定ファイルは touch = true）");
    eprintln!("  聞き取りの疑い（live、既定オフ）: [--heard-doubt]（短くて意味の取りにくい聞き取りには、深読みせず軽く受けるよう返事の頼みに注を添える。日本語に無い字・同じ音のくり返しは決めた文で一言聞き返して窓を開ける（1 分に 1 回まで。ほかは注だけ）。声の長さに比べて字が多すぎる文には、話を作らず確かめるよう注を添える。設定ファイルは heard-doubt = true）");
    eprintln!("  音楽（live、既定オフ）: [--music]（「ジャズかけて」「音楽かけて」で YouTube Music の検索をブラウザで開く。止める・一時停止・次・再開はメディアキー。聞いている間と話している間は音楽だけを下げ、システムの音量は変えない。再生側の音量を分けられないときは一時停止して戻す。設定ファイルは music = true）");
    eprintln!("  夜のふりかえり（live、r155。既定オフ）: [--evening-recap（設定時刻を過ぎたら 1 日 1 回、今日の予定・会話・件数を短くふりかえる。90 分超過か --ext-quiet で見送る）] [--evening-recap-at HH:MM（既定 21:30。--sim-clock で確かめられる）] [--evening-recap-state FILE|off（既定 $DC_TRIAL/evening-recap-state.txt、0600。話した日の番号だけ。確かめ用の時計では残さない）]");
    eprintln!("  夜間の話題の区切り（live、r166。既定オフ）: [--shiori-night（--ext-quiet の無音時間に Irodori を下ろし、その日の会話を shiori-bert で話題ごとに区切って記憶に書き、朝までに声の子を戻す。--memory-dir と --shiori-model と --shiori-unidic も要る。失敗・時間切れでも声の子は戻す）] [--shiori-model DIR] [--shiori-unidic DIR] [--shiori-margin-min N（既定 90。無音の終わりの何分前までに戻す）] [--shiori-timeout-min N（既定 20）] [--shiori-start-delay-min N（既定 5）] [--shiori-min-free-pct N（既定 10。空きは free+inactive+purgeable+speculative の割合）] [--shiori-min-free-mb N（既定 0。0 なら MB では見ない）] [--shiori-window HH:MM-HH:MM（入れ替えの時間。既定は --ext-quiet と同じ。無音の時間の内側に限る。例 01:00-06:00）]");
    eprintln!("  ポモドーロ（live、r107。既定オン。起動しただけでは動かない）: [--no-pomodoro（外す。F は今までどおり集中中の切り替え）] [--pomodoro（明示のオン。後から書いた方が勝つ）]（「ポモドーロ始めて」「ポモドーロ止めて」「あと何分？」、窓のキー F で始める／止める。作業の間は知らせ・ラジオの一言・外のイベント（priority high を除く）を控え、区切りに「休憩しよっか」「再開だよ」） [--pomodoro-work 分（既定 25）] [--pomodoro-break 分（既定 5）] [--pomodoro-long-break 分（既定 15）] [--pomodoro-cycles N（既定 4。この回数の作業のあと長い休憩）] [--pomodoro-state FILE|off（既定 $DC_TRIAL/pomodoro-state.tsv、0600。段・終わりの時刻・回数だけ）]（長さは 1〜240 分）");
    eprintln!("  夜のお薬（live、既定オフ）: [--medicine（決めた時刻に一言。「飲んだ」で記録。15 分おきに 3 回まで、聞けなければ Discord に書き、戻ってきたらもう一度。次の朝に昨日の分を聞く。「薬飲んだっけ？」に記録から答える）] [--medicine-at HH:MM（既定 20:00）] [--medicine-state FILE|off（既定 $DC_TRIAL/medicine.tsv、0600。日付と時刻だけ）] [--medicine-report-dir DIR（discord-bridge の report_dir。オーナーだけの所に書く。無ければ書かない）]");
    eprintln!("  時刻の差し替え（live、既定オン。--medicine・--radio-briefing・--evening-recap のどれかのときだけ）: [--no-voice-schedule（外す）]（「明日のお薬を21時にして」「28日の朝のまとめを7時半にして」「金曜の夜のふりかえりを22時にして」でその日だけ、「これからずっとお薬を21時にして」「明日から毎日…」でずっと替える。今日・明日・あさって・日にち・曜日、2 か月くらい先まで。「明日のお薬いつもどおりにして」「これからのお薬いつもどおりにして」で戻す。「明日のお薬何時だっけ？」「いつものまとめ何時？」に答える。お薬を替えたら --medicine-report-dir にも書く） [--voice-schedule-state FILE|off（既定 $DC_TRIAL/schedule.tsv、0600。目当て・日付か default・時刻だけ）]");
    eprintln!("  声のタイマー（live、r144。既定オン）: [--no-voice-timer（外す）] [--voice-timer（明示のオン）]（「3分たったら教えて」「タイマー5分」で始め、時間になったら決めた一言。「タイマー止めて」「タイマーあと何分？」。5 秒〜3 時間、1 本だけ） [--voice-timer-state FILE|off（既定 $DC_TRIAL/voice-timer.tsv、0600。終わりの時刻と長さだけ）]");
    eprintln!("  予定・メールの問い（live、r110。r112 から既定オン）: [--no-ask-mailcal（止める。オンのときは、予定・メールの言葉が聞こえたときだけ、今日の予定（--morning-agenda のファイル）と、今日 --ext-events に届いたメールの知らせの数・登録した送り主の呼び名を返事の頼みに添える。件名・中身は持たない）] （--ask-mailcal は非推奨: 既定オンなので何も変えない。付けると記録に 1 度だけ知らせる）");
    eprintln!("  Grok Bot のまとめ（live、r109。既定オフ）: [--grokbot-digest（置き場の grokbot-YYYY-MM-DD*.jsonl / .json を読み、朝の一言（ha-bridge の morning）に importance high の題名を 3 件まで、ラジオの一言（--radio-briefing）に残りの要約を 4 件まで）] [--grokbot-dir DIR（既定 $DC_TRIAL/grokbot-inbox。作らない）] [--grokbot-state FILE|off（既定 $DC_TRIAL/grokbot-state.tsv、0600。日付と話題の指紋だけ）]");
    eprintln!("        companion digest-check [--grokbot-dir DIR] [--grokbot-state FILE] [--sim-clock HH:MM] [--log-text]（r109。置き場を読むだけ。移さない・印を付けない。文は --log-text のときだけ出す）");
    eprintln!("  記録: [--log F] [--log-text（会話文も書く。既定は字数だけ）]");
    eprintln!("  設定ファイル（r138。既定は読まない）: [--config FILE（TOML の平らな key = value。key は引数の名前から -- を外したもの。真偽は true/false、値は数か \"文字列\"、--haas・--ref・--mic-wav は [\"…\", …]。引数で書いたものが勝つ。知らない名前は 1 行知らせて飛ばす。秘密は書かない。例 examples/companion.toml・docs/config-file.md）]");
    std::process::exit(64)
}

/// 知らせ・外のイベントの時計（`--sim-clock` があれば確かめ用、`sim_speed` 倍）。
fn notice_clock(
    sim_clock: Option<(u32, u32, u32)>,
    sim_speed: u32,
    off: i64,
) -> desk_companion_app::notice::Clock {
    match sim_clock {
        Some(hms) => desk_companion_app::notice::Clock::simulated(off, hms, sim_speed),
        None => desk_companion_app::notice::Clock::system(),
    }
}

/// r109: Grok Bot のまとめの置き場と状態ファイル（既定は $DC_TRIAL/grokbot-inbox・$DC_TRIAL/grokbot-state.tsv）
fn grokbot_cfg(
    dir: Option<PathBuf>,
    state: Option<PathBuf>,
    state_off: bool,
) -> desk_companion_app::grokbot::DigestCfg {
    let trial = PathBuf::from(std::env::var("DC_TRIAL").unwrap_or_else(|_| ".".into()));
    let dir = dir.unwrap_or_else(|| trial.join("grokbot-inbox"));
    let state = if state_off {
        None
    } else {
        Some(state.unwrap_or_else(|| trial.join("grokbot-state.tsv")))
    };
    desk_companion_app::grokbot::DigestCfg::new(dir, state)
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let Some(cmd) = a.get(1).cloned() else {
        usage()
    };
    if cmd == "memory" {
        std::process::exit(memory_cmd(&a[2..]));
    }
    let args::Args {
        runs,
        text,
        texts,
        fake,
        warm,
        haas,
        haas_device,
        scripted,
        log_path,
        window,
        idle,
        core,
        upper,
        window_fps,
        window_idle_fps,
        window_threads,
        window_idle_threads,
        ambient,
        mouth_voice_level,
        irodori,
        caption,
        fallback,
        mut iopts,
        llm_opt,
        mut ep_cfg,
        turns,
        seconds,
        mic_wavs,
        inbox_dir,
        inbox_state,
        inbox_every,
        inbox_after_talk,
        quiet,
        wake_on,
        wake_phrases,
        wake_config,
        wake_fuzzy,
        wake_sound,
        wake_window,
        wake_follow,
        early_end,
        early_ms,
        hang_incomplete,
        listen_long_ms,
        filler,
        filler_delay_ms,
        early_reply,
        barge_bc,
        barge_decide_ms,
        listen_bc,
        bc_level,
        delegate_search,
        delegate_auto,
        place,
        context_config,
        context_on,
        weather,
        morning_agenda,
        llm_keep_warm_s,
        eval_items,
        eval_out,
        eval_gap_ms,
        llm_examples: _,
        haas_keywords,
        wake_log_text,
        wake_tail,
        hold_fragments,
        llm_history,
        look,
        web_view,
        background_dir,
        background_hours,
        background_fade_ms,
        room_cam,
        room_watch,
        room_watch_min,
        story,
        sim_button,
        mute_minutes,
        mic_gap,
        warm_start_n,
        tail_fade_ms,
        hold_margin_ms,
        hold_max_ms,
        hold_adaptive,
        hold_first_ms,
        ext_voice_gather,
        latency_every,
        out_buffer_frames,
        startup_test_tone,
        audio_null,
        gap_stretch,
        gap_stretch_ratio,
        tts_join,
        sim_clock,
        sim_speed,
        sim_keys,
        show_text,
        asr_out,
        asr_freeform,
        asr_score_only,
        asr_kw,
        asr_score_out,
        asr_score_hyps,
        asr_prompts,
        trace_levels,
        log_text,
        llm_stream: _,
        ext_events,
        discord_audio,
        ext_policy,
        ext_log,
        ext_night_mail_hold,
        ext_night_mail_wait_min,
        drop_trivial,
        trivial_mode,
        trivial_acoustic,
        acoustic,
        barge_in,
        barge,
        memory_dir,
        memory_daily,
        memory_rollup,
        memory_recall,
        memory_forget_voice,
        memory_diary_voice,
        memory_reflect,
        memory_mood: _,
        memory_dream,
        memory_notes,
        memory_impression,
        memory_today,
        memory_max,
        memory_guard,
        memory_keep_versions,
        memory_avoid,
        memory_avoid_margin_min,
        memory_busy_file,
        memory_busy_stale_min,
        radio_briefing,
        music: music_on,
        touch,
        heard_doubt,
        radio_at_min,
        radio_state,
        radio_state_off,
        evening_recap,
        evening_recap_at_min,
        evening_recap_state,
        evening_recap_state_off,
        shiori_night: enable_shiori_night,
        shiori_model,
        shiori_unidic,
        shiori_margin_min,
        shiori_timeout_min,
        shiori_start_delay_min,
        shiori_min_free_pct,
        shiori_min_free_mb,
        shiori_window,
        pomodoro,
        pomodoro_cfg,
        pomodoro_state_off,
        voice_timer,
        voice_timer_state,
        voice_timer_state_off,
        medicine,
        medicine_at,
        medicine_state,
        medicine_state_off,
        medicine_report_dir,
        voice_schedule,
        voice_schedule_state,
        voice_schedule_state_off,
        grokbot_digest,
        ask_mailcal,
        grokbot_dir,
        grokbot_state,
        grokbot_state_off,
        sleepy_hours,
        task_ask,
        task_redact,
        task_queue,
        task_confirm_s,
        script_read,
        script_dir,
        mic_reopen,
        notes,
        tone: _,
        tone_state,
        w,
        h,
    } = args::parse(&a);
    let t0 = Instant::now();
    let mut log = Logger::new(log_path.as_ref(), t0);
    log.text = log_text;
    // r138: 設定ファイル（--config）を読んだ・知らない名前・非推奨の引数（1 つにつき 1 行、1 度だけ）
    for n in notes {
        log.line(n);
    }
    log.line(if log_text {
        "会話文を記録中（--log-text）: 聞き取った文・返事の文をそのまま書く。止めるには --log-text を外して起動し直す".into()
    } else {
        "会話文は記録しない（字数だけ。書くときは --log-text）".into()
    });
    if let Some(sock) = room_cam.as_ref() {
        log.line(format!(
            "部屋カメラ（--room-cam）: {}（視覚の頼みがあった時だけ 1 枚撮影し、保存せずローカル LLM へ渡す）",
            sock.display()
        ));
    }
    // r84: 今日の日付・場所。既定（日付だけ）→ 設定ファイル（$DC_TRIAL/context.conf があれば）→ 引数 の順に上書き
    let context = context_on.then(|| {
        let mut c = desk_companion_app::context::Context::new(None);
        let conf = context_config.clone().or_else(|| {
            std::env::var_os("DC_TRIAL")
                .map(|t| PathBuf::from(t).join("context.conf"))
                .filter(|p| p.is_file())
        });
        if let Some(p) = conf.as_ref() {
            match std::fs::read_to_string(p) {
                Ok(t) => {
                    for n in c.apply_file_text(&t) {
                        log.line(format!("場所の設定ファイル {}: {n}（飛ばした）", p.display()));
                    }
                    log.line(format!("場所の設定ファイルを読んだ: {}", p.display()));
                }
                Err(e) => log.line(format!("場所の設定ファイルを読めない {}: {e}", p.display())),
            }
        }
        if let Some(p) = place.clone().filter(|p| !p.trim().is_empty()) {
            c.place = Some(p);
        }
        log.line(format!(
            "今日の日付（r84）: 日付・時刻・天気・場所の言葉が聞こえたときだけ、返事の頼みに今日の日付・曜日・時刻{}を添える",
            match c.place.as_deref() {
                Some(_) => "と場所（設定）".to_string(),
                None => "（場所は未設定。--place か context.conf の place = で書く）".to_string(),
            }
        ));
        c
    });
    // r85: 天気予報（場所は r84 の場所。無ければ動かさない）。Config に 1 度だけ渡す
    let weather = match (weather, context.as_ref().and_then(|c| c.place.clone())) {
        (Some(cmd), Some(place)) => {
            log.line(format!(
                "天気予報（r85）: {} を起動時・日付の替わった後・5・11・17 時の発表の後に裏で回し（場所の言葉を渡す）、天気の言葉のときだけ返事の頼みに添える",
                cmd.display()
            ));
            Some(desk_companion_app::weather::Weather::new(cmd, place))
        }
        (Some(_), None) => {
            log.line("天気予報（--weather）は場所が要る（--place か context.conf の place =）。今回は使わない".into());
            None
        }
        _ => None,
    };
    let weather = std::cell::RefCell::new(weather);
    // r19: 呼びかけの設定。既定 → 設定ファイル → 引数 の順に上書き
    let mut wake_cfg = desk_companion_app::wake::WakeCfg::default();
    let conf = wake_config.clone().or_else(|| {
        std::env::var_os("DC_TRIAL")
            .map(|t| PathBuf::from(t).join("wake.conf"))
            .filter(|p| p.is_file())
    });
    if let Some(p) = conf.as_ref() {
        match std::fs::read_to_string(p) {
            Ok(t) => {
                for n in wake_cfg.apply_file_text(&t) {
                    log.line(format!(
                        "呼びかけの設定ファイル {}: {n}（飛ばした）",
                        p.display()
                    ));
                }
                log.line(format!("呼びかけの設定ファイルを読んだ: {}", p.display()));
            }
            Err(e) => log.line(format!(
                "呼びかけの設定ファイルを読めない {}: {e}",
                p.display()
            )),
        }
    }
    if let Some(p) = wake_phrases.as_deref() {
        let v = desk_companion_app::wake::split_phrases(p);
        if v.is_empty() {
            usage()
        }
        wake_cfg.phrases = v;
    }
    if wake_fuzzy {
        wake_cfg.fuzzy = true;
    }
    if wake_sound {
        wake_cfg.sound = true;
    }
    if let Some(w) = wake_window {
        wake_cfg.window_ms = (w * 1000.0) as u64;
    }
    // r77: 話し終えの下見は live だけ（--early-end のときに Endpointer が Pause を出す）
    if early_end && cmd == "live" {
        ep_cfg.early_ms = early_ms;
    }
    // r135: 聞いている間のあいづちの息継ぎの知らせも live だけ
    if listen_bc && cmd == "live" {
        ep_cfg.breath_ms = desk_companion_app::run::BC_BREATH_MS;
    }
    // r118: 長い話しかけも live だけ（mic-check・echo-check は今まで通り 15 秒で切る）
    if cmd == "live" {
        ep_cfg.long_ms = listen_long_ms;
    }
    if let Some(w) = wake_follow {
        wake_cfg.follow_ms = (w.max(0.0) * 1000.0) as u64;
    }
    wake_cfg.log_text = wake_log_text;
    wake_cfg.tail = wake_tail;
    if wake_tail {
        log.line("文の終わりの呼びかけ（「〜、ルナ」。読点などのすぐ後だけ）も受け付ける（--wake-tail、r99）".into());
    }
    if wake_log_text {
        log.line("捨てた文も記録に書く（--wake-log-text、r90。安定するまでの確かめ用）".into());
    }
    let keywords = haas_keywords.map(|k| (k, wake_cfg.clone()));
    match cmd.as_str() {
        "mic-check" => {
            return mic_check(
                ep_cfg,
                seconds,
                trivial_acoustic,
                trace_levels.as_deref(),
                &mut log,
            )
        }
        "devices" => {
            // 読むだけ: cpal が見える音の機器の一覧
            for l in desk_companion_app::audio_out::list_devices() {
                log.line(l);
            }
            return;
        }
        "wake-check" => {
            return wake_check(haas, keywords, &mic_wavs, &wake_cfg, show_text, &mut log)
        }
        "text-check" => return checks::text_check(&wake_cfg),
        // r162: オーナーが端末から動かしたときだけ。聞き直しは live と同じ（--haas-keywords が無ければ「ルナ」）
        "asr-eval" => {
            let keywords = keywords.or_else(|| Some(("ルナ".to_string(), wake_cfg.clone())));
            return asr_eval::asr_eval(
                asr_eval::AsrOpt {
                    out: asr_out,
                    freeform: asr_freeform,
                    score_only: asr_score_only,
                    kw: asr_kw,
                    score_out: asr_score_out,
                    hyps: asr_score_hyps,
                    prompts: asr_prompts,
                },
                haas,
                scripted,
                keywords,
                &mut log,
            );
        }
        "digest-check" => {
            return checks::digest_check(
                grokbot_cfg(
                    grokbot_dir.clone(),
                    grokbot_state.clone(),
                    grokbot_state_off,
                ),
                sim_clock,
                sim_speed,
                &mut log,
            )
        }
        "llm-eval" => {
            let Some(items) = eval_items.as_deref() else {
                usage()
            };
            return llm_eval::llm_eval(
                &llm_opt,
                items,
                eval_out.as_deref(),
                eval_gap_ms,
                runs.max(1),
                &mut log,
            );
        }
        "search-judge-eval" => {
            let Some(items) = eval_items.as_deref() else {
                usage()
            };
            return checks::search_judge_eval(items, &mut log);
        }
        "live" | "voice" | "chat" | "echo-check" => {}
        _ => usage(),
    }
    // r101: おやすみモードの声を聞き取りで選ぶ・前もって作るときは、仲立ちに --haas と同じ Haas を渡す
    let prepare_k = story.as_ref().map_or(0, |s| s.prepare);
    if prepare_k > 1 {
        log.line(format!(
            "おやすみモードの声（r101）: 会話が 30 分なければ、次に読む台本の声を前もって {prepare_k} 通りずつ作り、聞き取りでいちばん良い声を仲立ちのメモリの中に取っておく{}",
            if iopts.prepared_dir.is_some() { "（r105: 置き場のファイルにも取っておく。立ち直したら読み直す）" } else { "" }
        ));
    }
    let need_tail_asr = matches!(iopts.tail_clean.as_deref(), Some("asr" | "asr-always"));
    if iopts.asr_pick > 1 || prepare_k > 1 || need_tail_asr {
        iopts.asr_paths = haas.as_ref().map(|(l, m)| {
            (
                l.to_string_lossy().into_owned(),
                m.to_string_lossy().into_owned(),
            )
        });
        if iopts.asr_pick > 1 || prepare_k > 1 {
            log.line(match &iopts.asr_paths {
                Some(_) if iopts.asr_pick > 1 => format!(
                    "おやすみモードの声（r101）: 前もって作った声が無い文は、{} 個の seed で作り、聞き取り直して文にいちばん近い声を使う",
                    iopts.asr_pick
                ),
                Some(_) => "おやすみモードの声（r101）: 前もって作った声が無い文は、1 つだけ作る".into(),
                None => "おやすみモードの声（r101）: --story-pick・--story-prepare には --haas が要る（選ばず・前もって作らない）".into(),
            });
        }
        if need_tail_asr {
            log.line(match &iopts.asr_paths {
                Some(_) => format!(
                    "末尾の言葉にならない音対策（--tail-clean {}）: 波形切除に加えて Haas のトークン時刻で言い終わり直後を精密カットする",
                    iopts.tail_clean.as_deref().unwrap_or("")
                ),
                None => format!(
                    "末尾の言葉にならない音対策（--tail-clean {}）: --haas が無いため波形切除だけで動く",
                    iopts.tail_clean.as_deref().unwrap_or("")
                ),
            });
        }
    } else if let Some(m) = iopts.tail_clean.as_deref().filter(|&m| m != "off") {
        log.line(format!(
            "末尾の言葉にならない音対策（--tail-clean {m}）: 波形・音響特徴で末尾の孤立ゴミ・崩れ尾を切除する"
        ));
    }
    let mut voice = make_voice(
        fake,
        irodori.as_deref().map(|l| (l, caption.as_str())),
        fallback,
        iopts,
        tts_join,
        &mut log,
    );
    log.line(format!("声の作り手: {}", voice.name()));
    let expect_rate = if irodori.is_some() { 48_000 } else { 22_050 };
    let vowel = if warm {
        warm_up(
            voice.as_mut(),
            &mut log,
            if irodori.is_some() { 120 } else { 10 },
        )
    } else {
        VowelConfig::default()
    };
    if warm_start_n > 0 && irodori.is_some() {
        warm_start(voice.as_mut(), &mut log, warm_start_n, 120);
    }
    let background = background_dir.map(|dir| {
        let mut c = desk_companion_app::backdrop::BackdropCfg::new(dir);
        c.bands = background_hours;
        c.fade_ms = background_fade_ms;
        c
    });
    // r159: 台本の読み上げ（既定オフ）。iPad の頁が選ぶ所なので --web-view と、本物の合言葉のファイル（off ではない）が要る
    let script_read = script_read.then(|| {
        if let Some(e) = args::script_read_web_err(web_view.as_ref()) {
            eprintln!("{e}");
            usage()
        }
        let trial = PathBuf::from(std::env::var("DC_TRIAL").unwrap_or_else(|_| ".".into()));
        let dir = script_dir
            .clone()
            .or_else(|| story.as_ref().and_then(|s| s.dir.clone()))
            .unwrap_or_else(|| trial.join("stories"));
        if !dir.is_dir() {
            let mut b = std::fs::DirBuilder::new();
            b.recursive(true);
            #[cfg(unix)]
            std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o700);
            if let Err(e) = b.create(&dir) {
                eprintln!("--script-read の置き場 {} を作れない: {e}", dir.display());
                usage()
            }
        }
        log.line(format!(
            "台本の読み上げ（r159）: iPad の /stories 頁で「読む」を押したら、{} のその台本をすぐ読む（区切りの間 {} ms。静かな時間でも読む。読んでいる間は自分から話すものを後に回す。「止めて」「やめて」「ストップ」は呼びかけ無しで止める。記録には中身も名前も書かない）",
            dir.display(),
            desk_companion_app::story::SCRIPT_GAP_MS
        ));
        let mut sr = desk_companion_app::script_read::ScriptRead::new(dir);
        sr.join = tts_join;
        sr
    });
    if tts_join {
        log.line("文の切れ目のつなぎ（--tts-join、r163）: 台本の読み上げ・おやすみモードは、読点では切らずに文ごとに声を作り（短い文はつなげる）、閉じかっこを同じ文に残し、切れ端の頭と終わりの無音をそろえる".to_string());
    }
    let script_read = std::cell::RefCell::new(script_read);
    // r161: 聞き取りの直し（既定オフ）
    let asr_fix = std::cell::RefCell::new(make_asr_fix(&llm_opt, &mut log));
    let window = window.map(|model| WindowCfg {
        model,
        core,
        idle,
        w,
        h,
        framing: if upper >= 1.0 {
            Framing::Full
        } else {
            Framing::Upper(upper)
        },
        shrink: 2,
        ambient,
        mouth_voice_level,
        look,
        web: web_view,
        background,
        fps: window_fps,
        idle_fps: window_idle_fps,
        threads: window_threads,
        idle_threads: window_idle_threads,
    });
    let pick = |k: usize| {
        texts
            .as_ref()
            .filter(|t| !t.is_empty())
            .map(|t| t[k % t.len()].clone())
            .unwrap_or_else(|| text.clone())
    };
    // r110: 予定・メールの問い（r112 から既定オン。--no-ask-mailcal で止める）
    let mailcal = ask_mailcal.then(|| {
        log.line(format!(
            "予定・メールの問い（r110）: 予定・メールの言葉が聞こえたときだけ、今日の予定（{}）と今日届いたメールの知らせの数・登録した送り主の呼び名を返事の頼みに添える（件名・中身は持たない）",
            morning_agenda
                .as_deref()
                .map(|p| p.display().to_string())
                .unwrap_or_else(|| "--morning-agenda が無いので分からないと言う".into())
        ));
        desk_companion_app::mailcal::MailCal::new(morning_agenda.clone())
    });
    // r158: 作業の頼み（既定オフ。--task-ask には --task-queue が要る）
    if task_ask && task_queue.is_none() {
        eprintln!("--task-ask には --task-queue DIR が要る");
        usage()
    }
    let task_ask = task_queue.filter(|_| task_ask).map(|q| {
        log.line(format!(
            "作業の頼み（r158）: 「Claudeに〇〇頼んで」「Geminiに〜調べてもらって」などは聞き返してから、答えが「うん」なら {} に作業の札を置く（{} 秒待つ。{}頼みの文は記録に書かない。動かすのは task-runner）",
            q.display(),
            task_confirm_s,
            if task_redact { "伏せ字オン。" } else { "" }
        ));
        desk_companion_app::task_ask::TaskAsk::new(q, task_confirm_s).with_redact(task_redact)
    });
    // 3 つの cmd で同じ値（入力・常駐・記憶だけが違う）
    let config = |inputs, live, memory| Config {
        inputs,
        gap_ms: 700,
        hold_first_ms,
        hold_adaptive,
        hold_margin_ms,
        tail_fade_ms,
        hold_max_ms,
        ext_voice_gather,
        latency_every,
        out_buffer_frames,
        startup_test_tone,
        audio_null,
        gap_stretch: desk_companion_app::gap_stretch::active_ratio(gap_stretch, gap_stretch_ratio),
        window,
        expect_rate,
        vowel,
        live,
        memory,
        context: context.clone(),
        weather: weather.borrow_mut().take(),
        mailcal: mailcal.clone(),
        morning_agenda,
        llm_keep_warm_s,
        sleepy_hours,
        task_ask: task_ask.clone(),
        script_read: script_read.borrow_mut().take(),
        asr_fix: asr_fix.borrow_mut().take(),
    };
    match cmd.as_str() {
        "echo-check" => {
            // r69: 自分の声の回り込み。既定の文は返事の長さの見本 3 本（--text・--texts で替えられる）
            let list: Vec<String> = match texts.as_ref().filter(|t| !t.is_empty()) {
                Some(t) => t.clone(),
                None if text != args::Args::default().text => vec![text.clone()],
                None => ECHO_TEXTS.iter().map(|s| s.to_string()).collect(),
            };
            checks::echo_check(voice.as_mut(), ep_cfg, &list, barge.min_db, &mut log);
        }
        "voice" => {
            let inputs = (0..runs).map(|k| Input::Text(pick(k))).collect();
            run(
                config(inputs, None, None),
                voice.as_mut(),
                None,
                None,
                t0,
                &mut log,
            );
        }
        "chat" => {
            let llm = make_llm(&llm_opt, &mut log);
            let memory = open_memory(
                MemoryOpt {
                    dir: memory_dir.as_deref(),
                    daily: memory_daily,
                    rollup: memory_rollup,
                    recall: memory_recall,
                    forget_voice: memory_forget_voice,
                    diary_voice: memory_diary_voice,
                    reflect: memory_reflect,
                    today: memory_today.clone(),
                    max_chars: memory_max,
                    dream: memory_dream.as_deref(),
                    notes: memory_notes.as_deref(),
                    impression: memory_impression,
                    guard: memory_guard,
                    keep_versions: memory_keep_versions,
                    avoid: &memory_avoid,
                    avoid_margin_min: memory_avoid_margin_min,
                    busy_file: memory_busy_file.as_deref(),
                    busy_stale_min: memory_busy_stale_min,
                    shiori_night: enable_shiori_night,
                    shiori_window,
                    ext_quiet: ext_policy.quiet,
                    min_free_pct: shiori_min_free_pct,
                    min_free_mb: shiori_min_free_mb,
                },
                &llm_opt,
                &mut log,
            );
            let inputs = (0..runs).map(|k| Input::Heard(pick(k))).collect();
            run(
                config(inputs, None, memory),
                voice.as_mut(),
                None,
                llm.as_ref(),
                t0,
                &mut log,
            );
        }
        _ => {
            let rec = make_rec(haas, scripted, keywords, haas_device, &mut log);
            let llm = make_llm(&llm_opt, &mut log);
            let memory = open_memory(
                MemoryOpt {
                    dir: memory_dir.as_deref(),
                    daily: memory_daily,
                    rollup: memory_rollup,
                    recall: memory_recall,
                    forget_voice: memory_forget_voice,
                    diary_voice: memory_diary_voice,
                    reflect: memory_reflect,
                    today: memory_today.clone(),
                    max_chars: memory_max,
                    dream: memory_dream.as_deref(),
                    notes: memory_notes.as_deref(),
                    impression: memory_impression,
                    guard: memory_guard,
                    keep_versions: memory_keep_versions,
                    avoid: &memory_avoid,
                    avoid_margin_min: memory_avoid_margin_min,
                    busy_file: memory_busy_file.as_deref(),
                    busy_stale_min: memory_busy_stale_min,
                    shiori_night: enable_shiori_night,
                    shiori_window,
                    ext_quiet: ext_policy.quiet,
                    min_free_pct: shiori_min_free_pct,
                    min_free_mb: shiori_min_free_mb,
                },
                &llm_opt,
                &mut log,
            );
            let opened = if mic_wavs.is_empty() {
                LiveMic::open_default(ep_cfg)
            } else {
                let clips: Vec<_> = mic_wavs.iter().map(|p| read_wav(p, &mut log).1).collect();
                LiveMic::simulated(&clips, mic_gap, ep_cfg)
            };
            let mic = match opened {
                Ok(m) => Some(m),
                // 本物のマイクが無いときは窓を出して待ち、つながったら聞き始める（--mic-wav の誤りは終わる）
                Err(e) if mic_wavs.is_empty() => {
                    log.line(format!("マイクを開けない（つながるまで待つ）: {e}"));
                    None
                }
                Err(e) => {
                    log.line(format!("流す WAV を用意できない: {e}"));
                    std::process::exit(2)
                }
            };
            log.line(format!("話し始め・話し終えの見つけ方: {ep_cfg:?}"));
            let inbox = inbox_dir.as_ref().map(|d| {
                // 読んだ印は置き場の隣（既定 <置き場の親>/inbox-read.tsv）。中身・声は書かない
                let st = inbox_state.clone().unwrap_or_else(|| d.parent().unwrap_or(d).join("inbox-read.tsv"));
                let ib = desk_companion_app::inbox::Inbox::open(d, &st);
                log.line(format!(
                    "作業の結果の知らせ: 置き場 {}、読んだ印 {}、{} 秒ごとに 1 件まで、話しかけの後 {} 秒あける、静かにする時間 {}",
                    d.display(),
                    st.display(),
                    inbox_every,
                    inbox_after_talk,
                    quiet.map(|q| format!("{}〜{} 時", q.start_h, q.end_h)).unwrap_or_else(|| "なし".into())
                ));
                let off = desk_companion_app::notice::local_offset_s().unwrap_or(0);
                let clock = notice_clock(sim_clock, sim_speed, off);
                log.line(format!(
                    "知らせの決まり（r20）: 夜が明けて最初に話せるときに、夜の分の未読を 1 回にまとめる。同じ件名と要約は 24 時間言わない。読んだ印は 30 日より前で置き場に無い行を除く。F 集中中・M 黙らせる（{}）。時計 {}{}",
                    mute_minutes.map(|m| format!("{m} 分")).unwrap_or_else(|| "次の夜明けまで".into()),
                    clock.hhmm(clock.now()),
                    if clock.is_sim() { format!("（確かめ用、{sim_speed} 倍）") } else { String::new() }
                ));
                InboxCfg {
                    inbox: ib,
                    every_ms: inbox_every * 1000,
                    gate: desk_companion_app::notice::NoticeGate::new(quiet, off, mute_minutes),
                    clock,
                    after_talk_ms: inbox_after_talk * 1000,
                }
            });
            log.line(if wake_on {
                format!(
                    "呼びかけで聞き始める: {}。窓が前にあるときのスペースキー・クリックで、次の 1 回は呼びかけなしで聞く",
                    wake_cfg.describe()
                )
            } else {
                "呼びかけ: 照合しない（--wake-off。r18 までと同じく、いつも答える）".into()
            });
            if drop_trivial {
                log.line(format!(
                    "短すぎる聞き取りは返事をしない（--drop-trivial-utterance、{}）",
                    trivial_mode.name()
                ));
            }
            if drop_trivial && trivial_acoustic {
                log.line(format!(
                    "  声の長さ・強さと併用（--trivial-acoustic）: 文字が当たり、かつ声の部分 {} ms 未満か {:.1} dBFS 未満のときだけ（実マイク未測定の仮値）",
                    acoustic.short_ms, acoustic.quiet_db
                ));
            } else if trivial_acoustic {
                log.line(
                    "--trivial-acoustic は --drop-trivial-utterance が無いので使わない".into(),
                );
            }
            if barge_in {
                log.line(format!(
                    "割り込み（--barge-in、r54）: 声の出始めから {} ms たったらマイクを開け、声の強さ {:.1} dBFS 以上の話し始めで声を止めて聞く（回り込みの消し込みは無い。仮の値）",
                    barge.guard_ms, barge.min_db
                ));
            }
            if let Some(p) = &discord_audio {
                desk_companion_app::discord_audio::listen(p).unwrap_or_else(|e| {
                    log.line(format!("Discord の音の口を開けない（{}）: {e}", p.display()));
                    std::process::exit(2)
                });
                log.line(format!(
                    "Discord（--discord-audio）: {} で discord-bridge を待つ。通話の間はマイクとスピーカーの代わりに Discord を使う",
                    p.display()
                ));
            }
            let ext = ext_events.as_ref().map(|p| {
                let off = desk_companion_app::notice::local_offset_s().unwrap_or(0);
                let clock = notice_clock(sim_clock, sim_speed, off);
                let inlet = desk_companion_app::ext::Inlet::listen(p).unwrap_or_else(|e| {
                    log.line(format!("外のイベントの入口を開けない（{}）: {e}", p.display()));
                    std::process::exit(2)
                });
                let pol = desk_companion_app::ext::Policy { offset_s: off, ..ext_policy.clone() };
                log.line(format!(
                    "外のイベント（r36）: 入口 {}、夜間の無音 {}、1 時間に {} 回まで、待ち {} 秒、会話の後 {} 秒は軽いものを捨てる。時計 {}{}",
                    p.display(),
                    pol.quiet
                        .map(|q| format!("{:02}:{:02}〜{:02}:{:02}", q.start_min / 60, q.start_min % 60, q.end_min / 60, q.end_min % 60))
                        .unwrap_or_else(|| "なし".into()),
                    pol.max_per_hour,
                    pol.queue_ttl_s,
                    pol.convo_hold_s,
                    clock.hhmm(clock.now()),
                    if clock.is_sim() { format!("（確かめ用、{sim_speed} 倍）") } else { String::new() }
                ));
                let elog = ext_log.as_ref().map(|lp| {
                    let l = desk_companion_app::ext::ExtLog::open(lp, log_text, off).unwrap_or_else(|e| {
                        log.line(format!("外のイベント: {e}"));
                        std::process::exit(2)
                    });
                    log.line(format!(
                        "外のイベント（r37）: 暗い間の方針 {:?}、夜間の無音の例外 {:?}、発話の記録 {}（{}）",
                        pol.dark,
                        pol.quiet_exempt,
                        lp.display(),
                        if log_text { "本文も" } else { "字数だけ" }
                    ));
                    l
                });
                if elog.is_none() {
                    log.line(format!(
                        "外のイベント（r37）: 暗い間の方針 {:?}、夜間の無音の例外 {:?}、発話の記録 なし",
                        pol.dark, pol.quiet_exempt
                    ));
                }
                // r117: 夜間の無音の間のメールの知らせを取っておく（既定オフ。夜間の無音が無ければ取っておくものが無い）
                let night_mail = match (ext_night_mail_hold, pol.quiet) {
                    (true, Some(_)) => {
                        log.line(format!(
                            "外のイベント（r117）: 夜間の無音の間のメールの知らせ（mail_new・mail_suspicious）を件数と呼び名だけ取っておき、朝の一言の後ろに決めた文で足す。朝の一言が来なければ、明けて {ext_night_mail_wait_min} 分たったあとの最初に空いた時に話す（メモリの中だけ。次の日になったら捨てる）"
                        ));
                        Some(desk_companion_app::nightmail::NightMail::new(ext_night_mail_wait_min, off))
                    }
                    (true, None) => {
                        log.line("外のイベント（r117）: --ext-night-mail-hold は --ext-quiet が無いので効かない".into());
                        None
                    }
                    _ => None,
                };
                desk_companion_app::run::ExtCfg {
                    inlet,
                    gate: desk_companion_app::ext::Gate::new(pol),
                    clock,
                    log: elog,
                    night_mail,
                    sitting_long_hint_day: None,
                    arrived: None,
                }
            });
            // r55: 決めた時刻のラジオの一言（既定オフ。時刻はこの機械の地域の時刻）
            let radio = radio_briefing.then(|| {
                let off = desk_companion_app::notice::local_offset_s().unwrap_or(0);
                let clock = notice_clock(sim_clock, sim_speed, off);
                log.line(format!(
                    "ラジオの一言（r55）: 地域の {:02}:{:02} を過ぎたら 1 日 1 回、待っている間に決めた言い方で話す（話す間は窓の題に ON AIR）。材料 {}。時計 {}{}",
                    radio_at_min / 60,
                    radio_at_min % 60,
                    if ext.is_some() { "今日届いた予定・メールの知らせの件数（外のイベントの入口）" } else { "なし（決めた一言だけ）" },
                    clock.hhmm(clock.now()),
                    if clock.is_sim() { format!("（確かめ用、{sim_speed} 倍）") } else { String::new() }
                ));
                let sim = clock.is_sim();
                let mut r = desk_companion_app::radio::Radio::new(radio_at_min, clock, ext.is_some());
                // r121: 話した日をファイルに残す（再起動しても同じ日にもう一度話さない）。確かめ用の時計では残さない
                if !radio_state_off && !sim {
                    let trial =
                        PathBuf::from(std::env::var("DC_TRIAL").unwrap_or_else(|_| ".".into()));
                    let path = radio_state.clone().unwrap_or_else(|| trial.join("radio-state.txt"));
                    let shown = path.display().to_string();
                    match r.keep_in(path) {
                        Ok(_) => {
                            let t = r.clock.now();
                            log.line(format!(
                                "ラジオの一言（r121）: 話した日を {shown} に残す（今日は{}）",
                                if r.fired_today(t) { "もう話した" } else { "まだ話していない" }
                            ));
                        }
                        Err(e) => log.line(format!("ラジオの一言（r121）: {shown}: {e}")),
                    }
                }
                r
            });
            // r155: 夜に 1 日 1 回のふりかえりの一言（既定オフ。地域の既定 21:30）
            let evening = evening_recap.then(|| {
                let off = desk_companion_app::notice::local_offset_s().unwrap_or(0);
                let clock = notice_clock(sim_clock, sim_speed, off);
                let sim = clock.is_sim();
                let state_path = (!evening_recap_state_off && !sim).then(|| {
                    let trial =
                        PathBuf::from(std::env::var("DC_TRIAL").unwrap_or_else(|_| ".".into()));
                    evening_recap_state
                        .clone()
                        .unwrap_or_else(|| trial.join("evening-recap-state.txt"))
                });
                let now_t = clock.now();
                let hhmm = clock.hhmm(now_t);
                log.line(format!(
                    "夜のふりかえり（r155）: 地域の {:02}:{:02} 以降（90 分以内・無音帯前）に 1 日 1 回話す。時計 {}{}",
                    evening_recap_at_min / 60,
                    evening_recap_at_min % 60,
                    hhmm,
                    if sim {
                        format!("（確かめ用、{sim_speed} 倍）")
                    } else {
                        String::new()
                    }
                ));
                let ev = desk_companion_app::evening::EveningRecap::new(
                    evening_recap_at_min,
                    off,
                    clock,
                    state_path.clone(),
                );
                if let Some(path) = state_path {
                    let already = ev.last_day() == Some(ev.day_of(now_t));
                    log.line(format!(
                        "夜のふりかえり（r155）: 話した日を {} に残す（今日は{}）",
                        path.display(),
                        if already {
                            "もう話した"
                        } else {
                            "まだ話していない"
                        }
                    ));
                }
                ev
            });
            // r166: 夜間に声の子を止めて話題を区切る（既定オフ）
            let shiori_night = enable_shiori_night.then(|| {
                let off = desk_companion_app::notice::local_offset_s().unwrap_or(0);
                let window_note = match shiori_window {
                    Some(w) => format!(
                        "入れ替え {:02}:{:02}–{:02}:{:02}（--shiori-window。無音の時間の内側）",
                        w.start_min / 60,
                        w.start_min % 60,
                        w.end_min / 60,
                        w.end_min % 60
                    ),
                    None => "入れ替えは無音の時間と同じ".into(),
                };
                log.line(format!(
                    "夜間の話題の区切り（r166）: 無音の時間に声の子を止め、その日の会話を話題ごとに区切って記憶に書く。終わったら朝までに声の子を戻す。{window_note}、終わりの {shiori_margin_min} 分前までに戻す"
                ));
                desk_companion_app::shiori_night::ShioriNight::new(
                    desk_companion_app::shiori_night::ShioriCfg {
                        model_dir: shiori_model.clone().unwrap_or_default(),
                        unidic_dir: shiori_unidic.clone().unwrap_or_default(),
                        margin_min: shiori_margin_min,
                        timeout_min: shiori_timeout_min,
                        start_delay_min: shiori_start_delay_min,
                        min_free_pct: shiori_min_free_pct,
                        min_free_mb: shiori_min_free_mb,
                        offset_s: off,
                        window: shiori_window,
                    },
                )
            });
            // r72: 呼びかけだけのときの返事は決まった文なので、声を前もって作っておく（作り手が冷えていても待たない）
            if wake_on || touch || heard_doubt {
                let mut cv = desk_companion_app::voice::CachedVoice::new(voice);
                for reply in wake_cfg.all_replies().into_iter().filter(|_| wake_on) {
                    match cv.prepare(reply, 60) {
                        Ok((n, rate, ms, lv)) => log.line(format!(
                            "呼びかけへの返事「{reply}」の声を前もって作った（{} 字、{} ms 分、作るのに {ms} ms。{}。メモリの中だけ）",
                            reply.chars().count(),
                            n as u64 * 1000 / rate.max(1) as u64,
                            even_note(lv)
                        )),
                        Err(e) => log.line(format!(
                            "呼びかけへの返事「{reply}」の声を前もって作れない（{e}）。そのつど作る"
                        )),
                    }
                }
                for line in desk_companion_app::heard_doubt::all_lines().filter(|_| heard_doubt) {
                    match cv.prepare(line, 60) {
                        Ok((n, rate, ms, lv)) => log.line(format!(
                            "聞き返しの一言「{line}」の声を前もって作った（{} ms 分、作るのに {ms} ms。{}。メモリの中だけ）",
                            n as u64 * 1000 / rate.max(1) as u64,
                            even_note(lv)
                        )),
                        Err(e) => log.line(format!(
                            "聞き返しの一言「{line}」の声を前もって作れない（{e}）。そのつど作る"
                        )),
                    }
                }
                for line in desk_companion_app::touch::all_lines().filter(|_| touch) {
                    match cv.prepare(line, 60) {
                        Ok((n, rate, ms, lv)) => log.line(format!(
                            "なでる・つつくの一言「{line}」の声を前もって作った（{} ms 分、作るのに {ms} ms。{}。メモリの中だけ）",
                            n as u64 * 1000 / rate.max(1) as u64,
                            even_note(lv)
                        )),
                        Err(e) => log.line(format!(
                            "なでる・つつくの一言「{line}」の声を前もって作れない（{e}）。そのつど作る"
                        )),
                    }
                }
                voice = Box::new(cv);
            }
            // r77: つなぎの言葉の声を前もって作る（--filler。メモリの中だけ）
            let fillers = filler.then(|| {
                let mut make = |list: &[&str]| -> Vec<(String, Vec<i16>, u32)> {
                    list.iter()
                        .filter_map(|t| {
                            let (mut s, rate, ms) =
                                desk_companion_app::voice::collect_whole(voice.as_mut(), t, 60);
                            if s.is_empty() || rate == 0 {
                                log.line(format!("つなぎの言葉「{t}」の声を作れない（{ms} ms）"));
                                return None;
                            }
                            let lv = desk_companion_app::voice::even_out(
                                &mut s,
                                rate,
                                desk_companion_app::voice::EVEN_TARGET_DB,
                            );
                            log.line(format!(
                                "つなぎの言葉「{t}」の声を前もって作った（{} ms 分、作るのに {ms} ms。{}。メモリの中だけ）",
                                s.len() as u64 * 1000 / rate as u64,
                                even_note(lv)
                            ));
                            Some((t.to_string(), s, rate))
                        })
                        .collect()
                };
                let question = make(desk_companion_app::run::FILLER_QUESTION);
                let delay = make(desk_companion_app::run::FILLER_DELAY);
                log.line(format!(
                    "つなぎの言葉（r77）: 問いかけのときすぐ・聞き取りから {filler_delay_ms} ms たっても返事が来ないとき（1 回に 1 度まで）"
                ));
                desk_companion_app::run::Fillers {
                    question,
                    delay,
                    delay_ms: filler_delay_ms,
                    next_q: 0,
                    next_d: 0,
                }
            });
            if barge_bc && !barge_in {
                log.line("割り込みと相づちの聞き分け（--barge-backchannel）は --barge-in と併せて使う。今回は使わない".into());
            }
            if barge_in && barge_bc {
                log.line(format!("割り込みと相づちの聞き分け（r79）: 強い声ではすぐ止めず音量を下げ、声が {barge_decide_ms} ms を超えたら止める。短い声は聞き取り、相づち・自分の声の回り込みなら話し続ける"));
            }
            if early_reply && !early_end {
                log.line(
                    "先回りの返事（--early-reply）は --early-end と併せて使う。今回は使わない"
                        .into(),
                );
            }
            if early_end && early_reply {
                log.line("先回りの返事（r78）: 下見が「どちらでもない」とき、話し終えを待つ間に下見の文で LLM に頼み始め、同じ文なら使う（流れ --llm-stream・短すぎる聞き取りの判定とは併せない）".into());
            }
            // r135（r80 を置き換え）: 聞いている間のあいづちの声を前もって作る（既定オン。小さめにしてメモリの中だけ）。
            // 作れなかった言葉は使わない（全部作れなければ言わない）
            let listen_bc = listen_bc.then(|| {
                let voices: Vec<(String, Vec<i16>, u32)> = desk_companion_app::run::BC_TEXTS
                    .iter()
                    .filter_map(|t| {
                        let (mut s, rate, ms) =
                            desk_companion_app::voice::collect_whole(voice.as_mut(), t, 60);
                        if s.is_empty() || rate == 0 {
                            log.line(format!("あいづち「{t}」の声を作れない（{ms} ms）"));
                            return None;
                        }
                        let lv = desk_companion_app::voice::even_out(
                            &mut s,
                            rate,
                            desk_companion_app::voice::EVEN_TARGET_DB,
                        );
                        for x in s.iter_mut() {
                            *x = (*x as f32 * desk_companion_app::run::BC_GAIN) as i16;
                        }
                        log.line(format!(
                            "あいづち「{t}」の声を前もって作った（{} ms 分、作るのに {ms} ms。{}、そこから小さめに。メモリの中だけ）",
                            s.len() as u64 * 1000 / rate as u64,
                            even_note(lv)
                        ));
                        Some((t.to_string(), s, rate))
                    })
                    .collect();
                let p = bc_level.pace();
                log.line(format!(
                    "聞いている間のあいづち（r135、段 {}）: 話し始めから {} 秒より長く話している途中の {} ms の息継ぎで、小さく 1 回（{} 秒に 1 回まで、1 回の話しかけで {} 回まで。答える話の中だけ。--no-backchannel で止める）{}",
                    bc_level.label(),
                    p.first_ms / 1000,
                    desk_companion_app::run::BC_BREATH_MS,
                    p.every_ms / 1000,
                    p.max_per_turn,
                    if voices.is_empty() { "。声を作れなかったので言わない" } else { "" }
                ));
                if ep_cfg.hang_ms <= desk_companion_app::run::BC_BREATH_MS {
                    log.line(format!(
                        "聞いている間のあいづち（r135）: 話し終えの待ち（--hang {} ms）が息継ぎ（{} ms）より短いので、言わない",
                        ep_cfg.hang_ms,
                        desk_companion_app::run::BC_BREATH_MS
                    ));
                }
                desk_companion_app::run::Backchannel::new(voices, bc_level)
            });
            if listen_long_ms > 0 {
                log.line(format!(
                    "長い話しかけ（r118）: {} 秒ごとの区切りを先に聞き取り、話し終えるまで（最大 {} 秒）続けて 1 つのターンにする",
                    ep_cfg.max_ms / 1000,
                    listen_long_ms as f64 / 1000.0
                ));
            }
            if early_end {
                log.line(format!(
                    "話し終えの下見（r77）: 黙って {early_ms} ms で聞き直し、言い終えらしければその場で話し終え、途中らしければ {hang_incomplete} ms まで待つ"
                ));
            }
            // r81: 裏に任せる調べもの
            let delegate = delegate_search.map(|cmd| {
                log.line(format!(
                    "調べもの（r81）: 「〜を調べて」「〜を検索して」などの頼みは、その場で「{}」と返し、裏で {} を回して、結果を待っている間に話す（送るのは調べる言葉だけ）",
                    desk_companion_app::delegate::ACK,
                    cmd.display()
                ));
                if delegate_auto {
                    log.line(format!(
                        "調べもの（--delegate-auto）: 頼みの言い方が無くても、制度・補助金・価格・数値・組織の問いは調べる（{} 秒に 1 回まで）",
                        desk_companion_app::delegate::AUTO_COOLDOWN.as_secs()
                    ));
                }
                desk_companion_app::delegate::Delegate::new(cmd).with_auto(delegate_auto)
            });
            // r97: おやすみモード。題材の置き場・使った題材の記録の既定は試しの場所
            let story = story.map(|mut s| {
                s.join = tts_join;
                let trial = PathBuf::from(std::env::var("DC_TRIAL").unwrap_or_else(|_| ".".into()));
                if s.dir.is_none() {
                    s.dir = Some(trial.join("stories")).filter(|d| d.is_dir());
                }
                s.state_file
                    .get_or_insert_with(|| trial.join("story-used.tsv"));
                desk_companion_app::story::Story::new(s)
            });
            // r107: ポモドーロ（既定オン、--no-pomodoro で外す。タイマーは声か F で始めるまで動かない）。状態ファイルの既定は試しの場所
            let pomodoro = pomodoro.then(|| {
                let mut c = pomodoro_cfg;
                if !pomodoro_state_off && c.state_file.is_none() {
                    let trial =
                        PathBuf::from(std::env::var("DC_TRIAL").unwrap_or_else(|_| ".".into()));
                    c.state_file = Some(trial.join("pomodoro-state.tsv"));
                }
                let off = desk_companion_app::notice::local_offset_s().unwrap_or(0);
                let clock = notice_clock(sim_clock, sim_speed, off);
                let t = clock.now();
                let (p, note) = desk_companion_app::pomodoro::Pomodoro::new(c, clock, t);
                if let Some(n) = note {
                    log.line(n);
                }
                p
            });
            // r144: 声のタイマー（既定オン、--no-voice-timer で外す）。状態ファイルの既定は試しの場所
            let timer = voice_timer.then(|| {
                let state = voice_timer_state.or_else(|| {
                    (!voice_timer_state_off).then(|| {
                        PathBuf::from(std::env::var("DC_TRIAL").unwrap_or_else(|_| ".".into()))
                            .join("voice-timer.tsv")
                    })
                });
                let off = desk_companion_app::notice::local_offset_s().unwrap_or(0);
                let clock = notice_clock(sim_clock, sim_speed, off);
                let t = clock.now();
                let (v, note) = desk_companion_app::timer::VoiceTimer::new(clock, state, t);
                if let Some(n) = note {
                    log.line(n);
                }
                v
            });
            // 夜のお薬の飲み忘れ防止（--medicine、既定オフ）。記録の既定は試しの場所
            let medicine = medicine.then(|| {
                let state = medicine_state.or_else(|| {
                    (!medicine_state_off).then(|| {
                        PathBuf::from(std::env::var("DC_TRIAL").unwrap_or_else(|_| ".".into()))
                            .join("medicine.tsv")
                    })
                });
                let mut mc = desk_companion_app::medicine::MedCfg {
                    state,
                    report_dir: medicine_report_dir,
                    ..Default::default()
                };
                if let Some(at) = medicine_at {
                    mc.at_min = at;
                }
                let off = desk_companion_app::notice::local_offset_s().unwrap_or(0);
                let clock = notice_clock(sim_clock, sim_speed, off);
                let t = clock.now();
                let (v, note) = desk_companion_app::medicine::Medicine::new(clock, mc, t);
                if let Some(n) = note {
                    log.line(n);
                }
                v
            });
            // 声で決める時刻の差し替え（既定オン、お薬かラジオの一言を使うときだけ）。置き場の既定は試しの場所。
            // 確かめ用の時計では残さない（ラジオの話した日と同じ）
            let mut medicine = medicine;
            let mut radio = radio;
            let mut evening = evening;
            let schedule = (voice_schedule && (medicine.is_some() || radio.is_some() || evening.is_some())).then(|| {
                let off = desk_companion_app::notice::local_offset_s().unwrap_or(0);
                let clock = notice_clock(sim_clock, sim_speed, off);
                let state = voice_schedule_state.or_else(|| {
                    (!voice_schedule_state_off && !clock.is_sim()).then(|| {
                        PathBuf::from(std::env::var("DC_TRIAL").unwrap_or_else(|_| ".".into()))
                            .join("schedule.tsv")
                    })
                });
                log.line(format!(
                    "時刻の差し替え: 「明日のお薬を21時にして」「28日の朝のまとめを7時半にして」「これからずっと夜のふりかえりを22時にして」で替える（置き場 {}）",
                    state.as_ref().map_or("なし（メモリだけ）".to_string(), |p| p.display().to_string())
                ));
                let (s, note) = desk_companion_app::schedule::Overrides::new(clock, state);
                if let Some(n) = note {
                    log.line(n);
                }
                use desk_companion_app::schedule::Target;
                if let Some(m) = medicine.as_mut() {
                    m.set_overrides(s.for_target(Target::Medicine));
                }
                if let Some(r) = radio.as_mut() {
                    r.set_overrides(s.for_target(Target::Radio));
                }
                if let Some(e) = evening.as_mut() {
                    e.set_overrides(s.for_target(Target::Evening));
                }
                s
            });
            // r109: Grok Bot のまとめ（既定オフ）。置き場・状態ファイルの既定は試しの場所
            let grokbot = grokbot_digest.then(|| {
                let c = grokbot_cfg(
                    grokbot_dir.clone(),
                    grokbot_state.clone(),
                    grokbot_state_off,
                );
                let off = desk_companion_app::notice::local_offset_s().unwrap_or(0);
                let g = desk_companion_app::grokbot::Digest::new(c, off);
                log.line(format!(
                    "Grok Bot のまとめ（r109）: {}。朝の一言は {}、ラジオの一言は {}",
                    g.describe(),
                    if ext.is_some() {
                        "ha-bridge の morning のとき"
                    } else {
                        "外のイベントの入口が無いので無し"
                    },
                    if radio.is_some() {
                        "--radio-briefing の時刻"
                    } else {
                        "--radio-briefing が無いので無し"
                    },
                ));
                g
            });
            let live = Some(LiveCfg {
                mic,
                ep: ep_cfg,
                max_turns: turns,
                inbox,
                wake: desk_companion_app::wake::WakeGate::new(wake_cfg, wake_on),
                sim_button,
                sim_keys,
                ext,
                drop_trivial: drop_trivial.then_some(trivial_mode),
                trivial_acoustic: (drop_trivial && trivial_acoustic).then_some(acoustic),
                barge_in: barge_in.then_some(barge),
                radio,
                evening,
                story,
                early_end: early_end.then_some(hang_incomplete),
                fillers,
                early_reply: early_end && early_reply,
                hold_fragments,
                llm_history: {
                    if llm_history > 0 {
                        log.line(format!(
                            "前のやり取り（--llm-history、r100）: 返事の頼みに、この会話のやり取りを後ろに足していく（{llm_history} 組を超えたら古い半分を落とす。{} 分話さなければ新しい会話）",
                            desk_companion_app::run::SESSION_GAP_MS / 60_000
                        ));
                    }
                    llm_history
                },
                listen_bc,
                delegate,
                pomodoro,
                timer,
                medicine,
                schedule,
                grokbot,
                mic_reopen,
                shiori_night,
                tone: llm_opt.style.tone.clone().map(|h| {
                    let (t, note) = desk_companion_app::tone::Tone::new(h, tone_state.clone());
                    if let Some(n) = note {
                        log.line(n);
                    }
                    log.line(format!(
                        "毒の強さ（--tone）: {}。「毒多めでいいよ」「もうちょっと優しくして」「毒なしで」「いつもの感じに戻して」で替える（置き場 {}）",
                        t.level().label(),
                        tone_state.as_ref().map_or("なし（メモリだけ）".to_string(), |p| p.display().to_string())
                    ));
                    t
                }),
                heard_doubt: heard_doubt.then(|| {
                    log.line(format!(
                        "聞き取りの疑い（--heard-doubt。既定はオフ）: {} 字以下の取りにくい一言には深読みしないよう注を添え、日本語に無い字・同じ音のくり返しは決めた文で聞き返す（{} 秒に 1 回まで）。声の長さに比べて字が多すぎる文には確かめるよう注を添える",
                        desk_companion_app::heard_doubt::SHORT_CHARS,
                        desk_companion_app::heard_doubt::ASK_COOLDOWN_MS / 1000
                    ));
                    desk_companion_app::heard_doubt::HeardDoubt::new()
                }),
                room_watch: if room_watch && !llm_opt.no_llm {
                    room_cam.clone().map(|sock| {
                        let addr = llm_opt
                            .http
                            .clone()
                            .unwrap_or_else(|| DEFAULT_HTTP_ADDR.to_string());
                        let model = llm_opt
                            .model
                            .clone()
                            .unwrap_or_else(|| DEFAULT_HTTP_MODEL.to_string());
                        let slot = llm_opt.ext_slot.or(llm_opt.slot);
                        let seed = std::time::SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH)
                            .map(|d| d.as_nanos() as u64)
                            .unwrap_or(11);
                        let rw = desk_companion_app::vision::RoomWatch::new(
                            sock,
                            addr,
                            model,
                            slot,
                            room_watch_min,
                            seed,
                        );
                        log.line(format!(
                            "部屋見守り（--room-watch）: 約 {} 分ごとに静かな昼間だけそっと確認し、変化があれば 1 日 {} 回まで一言かける（夜間・暗所・集中中・ミュート・居眠り中は見送り）",
                            rw.interval_min(),
                            desk_companion_app::vision::WATCH_MAX_PER_DAY
                        ));
                        rw
                    })
                } else {
                    None
                },
                touch: touch.then(|| {
                    log.line(format!(
                        "なでる・つつく（--touch。既定はオフ）: 窓の上のほう（頭）を左右になでると照れ隠しの一言、{} 秒の間に {} 回つつくと返す（続けてつつくと「しつこい」）。短いクリックは今までどおり次の 1 回を呼びかけなしで聞く。決めた文で、声は起動時に作る",
                        desk_companion_app::touch::POKE_TAP_WINDOW_MS / 1000,
                        desk_companion_app::touch::POKE_TAPS
                    ));
                    desk_companion_app::touch::Touch::new()
                }),
                music: music_on.then(|| {
                    log.line(
                        "音楽: 使える（--music。既定はオフ）。「〜かけて」で YouTube Music の検索を開く。止める・一時停止・次・再開はメディアキー。聞いている間と話している間は音楽だけを下げ、システムの音量は変えない。再生側の音量を分けられないときは一時停止して、終わったら戻す"
                            .into(),
                    );
                    desk_companion_app::music::Music::youtube()
                }),
                barge_bc: (barge_in && barge_bc).then_some(
                    desk_companion_app::barge::Backchannel {
                        decide_ms: barge_decide_ms,
                        ..Default::default()
                    },
                ),
            });
            run(
                config(Vec::new(), live, memory),
                voice.as_mut(),
                Some(&rec),
                llm.as_ref(),
                t0,
                &mut log,
            );
        }
    }
}

/// r111: 前もって作った声の大きさをそろえた結果の書き方
fn even_note(
    lv: Option<(
        desk_companion_app::voice::Level,
        desk_companion_app::voice::Level,
    )>,
) -> String {
    match lv {
        Some((b, a)) if b == a => format!("大きさ {b}、そのまま"),
        Some((b, a)) => format!("大きさ {b} → {a} にそろえた"),
        None => "大きさを測れない（そのまま）".into(),
    }
}
