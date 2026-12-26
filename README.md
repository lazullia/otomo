# otomo

ローカル環境で動く、音声会話・長期記憶・自律声かけ対応の常駐デスクトップ・コンパニオン（Rust + Python TTS ブリッジ）。  
マイク（または Discord 通話）からの話しかけをローカル音声認識・ローカル LLM・音声合成で返し、予定・メール・Home Assistant・ポモドーロ・長期記憶と連携します。呼びかけワードや性格プロンプトを自由にカスタマイズして、自分だけの「お供」として育てられます。

> **Live2D 表示について**: Live2D 表示は **オプショナル拡張（`--features live2d`、既定オフ）** として分離しています。既定ビルドでは Live2D なしで音声・記憶・通知・各種アドオンが動作し、Live2D モデルを使いたい場合は利用者ご自身で Cubism Core とモデルを用意して拡張を有効化できます（詳細は [`docs/live2d-extension.md`](docs/live2d-extension.md)）。

## 主な特徴

- **ローカル完結の音声パイプライン**
  - **聞く（ASR）**: マイク入力の区間検出（VAD）・呼びかけワード判定・割り込み（`--barge-in`、既定オフ）・聞き取り補正（`--asr-fix` / `--heard-doubt`）。音声認識には `speech.cpp` + `Haas-ja-v1.0` を動的ロード。
  - **考える（LLM）**: ローカル `llama-server`（例: Gemma 4）へのストリーミング応答、文単位での先行発話、条件付き LoRA、トーン切り替え（`--tone gentle|normal|spicy`）、計画の前提指摘（`--plan-critique`、既定オフ）。
  - **話す（TTS）**: `Irodori-TTS` 仲立ちスクリプト（Python）による音声合成（末尾ノイズ除去 `--tail-clean`・文間ポーズ `IRODORI_SENT_GAP_MS` 対応、利用不可時は macOS 標準音声へフォールバック）。音声データはメモリ上のみで扱い、ファイルに書き出しません。
- **長期記憶と日記**
  - 会話の日次要約、週次・月次ロールアップ、語による想起（`--memory-recall`）、声での「今のは忘れて」、Obsidian 連携の日記生成（`--memory-dream`）、印象・話題インデックス、日をまたぐ機嫌（`--memory-mood`）、ブラウザ向け `/memory` ページ。
- **自分から話しかける仕組み & アドオン群（すべて既定オフ）**
  - ポモドーロ、声のタイマー、夜のお薬リマインダー、声でのスケジュール変更、朝のラジオ一言、夜のふりかえり、おやすみモード、天気予報（気象庁）、裏での調べもの（Wikipedia / Gemini Google 検索グラウンディング・sandbox 実行・ローカル知識ベース `GEMINI_SEARCH_KB`）、オンデマンド部屋カメラ見守り（`--room-cam` / `--room-watch`）。
  - Unix ソケット経由の独立アドオン: `ha-bridge`（Home Assistant）、`cal-bridge`（ICS カレンダー）、`mail-bridge`（Maildir / IMAP）、`ticker-bridge`（株価 / AI 利用枠）、`app-bridge`（前面アプリ利用時間）、`discord-bridge`（Discord 通話 / チャット）、`task-runner` / `task-cal` / `agent-notify` / `gemini-search`、`ble-meter`（SwitchBot CO2）。
- **オプショナル Live2D 表示拡張（`--features live2d`）**
  - 利用者が用意した公式 Cubism Core ライブラリと `.moc3` モデルを動的ロードし、CPU ラスタライザ・口パク・表情・仕草・背景切替・ブラウザ配信（`--web-view`）に対応。

## 構成

| パス | 内容 |
|---|---|
| `desk_companion_proto/` | 状態遷移・リップシンク・母音抽出・見た目/感情の純粋な型（`std` のみ） |
| `desk_companion_haas/` | `speech.cpp` (`libspeech`) C API の動的ロードラッパー |
| `desk_companion_app/` | 本体バイナリ `companion`（常駐ループ・音声・LLM・記憶・通知・タイマー等） |
| `desk_companion_shiori/` | 夜間の話題区切り用 `shiori-bert-jp` の candle（CPU）実装 |
| `desk_companion_bridge/` | 各種アドオン共通の 1 行 JSON / Unix ソケット基盤 |
| `desk_companion_ha/`・`_cal/`・`_mail/`・`_ticker/`・`_apps/` | 外部連携アドオン群（すべて既定オフ） |
| `desk_companion_discord/` | Discord ボイス / テキスト連携（ワークスペース外、要 cmake） |
| `desk_companion_task/` | 作業委譲ランナー（`task-runner`）・Google カレンダー同期（`task-cal`）・hooks 通知（`agent-notify`）・検索委譲（`gemini-search`） |
| `desk_companion_blemeter/` | SwitchBot CO2 センサー読み取り（macOS Swift） |
| `desk_companion_core/`・`desk_companion_l2d/` | **オプショナル Live2D 拡張**（`--features live2d` で有効化。Core・モデル・Framework 物理は未同梱） |
| `voice_irodori/` | Irodori-TTS との標準入出力パイプ仲立ち（Python） |
| `prompts/` | システムプロンプトおよび返事の例（`system-v6.txt`・`examples-v6.jsonl` 等） |
| `assets/backgrounds/` | 時間帯・部屋の明るさ別の背景 PNG 見本（6 枚） |
| `examples/`・`autostart/`・`scripts/` | 設定例（`companion.toml` 等）、常駐起動スクリプト、補助スクリプト |
| `docs/` | 各機能・アドオン・Live2D 拡張の手引き（一覧は [`docs/README.md`](docs/README.md)） |

## ビルドとテスト

Rust 1.89 以上が必要です（主な動作検証環境は macOS Apple Silicon です）。

```bash
# 既定ビルド（Live2D 拡張なし・コア機能とアドオン群）
cargo build --release
cargo test

# Live2D 拡張を有効にしてビルド・テスト
cargo build --release -p desk_companion_app --features live2d
cargo test --workspace
cargo test -p desk_companion_app --features live2d
```

コマンド引数の一覧は引数なしで実行すると表示されます：

```bash
./target/release/companion
```

実機でのセットアップ・常駐起動・モデル配置の手順は [`docs/live-runbook-r51.md`](docs/live-runbook-r51.md) および [`docs/config-file.md`](docs/config-file.md) を参照してください。

## 含まれていないもの

本リポジトリには以下の外部バイナリ・モデル・秘密情報は含まれていません。必要に応じて各自でご用意ください。

- `llama-server` および LLM モデルファイル（GGUF 等）
- `speech.cpp` (`libspeech`) および Haas-ja-v1.0 モデル
- Irodori-TTS 環境・モデル・参照サンプル音声
- `shiori-bert-jp` の重み・MeCab 辞書
- Live2D Cubism Core ライブラリ・Live2D モデル素材（`--features live2d` 使用時）
- 各種 API キー・トークン・設定ファイル

## Acknowledgements / 謝辞

詳細とライセンスの正本は [`NOTICE.md`](NOTICE.md) を参照してください。

- 設計の考え方を参考にしたプロジェクト: [OpenAmika](https://github.com/zeekk0/OpenAmika) (MIT), [myradio](https://github.com/monoradio102/myradio) (MIT), [Haru](https://github.com/higurashi-ai/Haru) (Apache-2.0)
- 実行時に組み合わせて使う主な OSS / モデル: [Irodori-TTS](https://github.com/Aratako/Irodori-TTS) (MIT), [speech.cpp](https://github.com/nyosegawa/speech.cpp) (MIT), [Haas-ja-v1.0](https://huggingface.co/third-intelligence/Haas-ja-v1.0) (Apache-2.0), [llama.cpp](https://github.com/ggml-org/llama.cpp) (MIT), [Gemma 4](https://ai.google.dev/gemma), [shiori-bert-jp](https://huggingface.co/melon1891/shiori-bert-jp) (Apache-2.0)

## License

MIT License — 詳細は [`LICENSE`](LICENSE) を参照してください。
