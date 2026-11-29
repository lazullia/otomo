# NOTICE

このリポジトリ（`otomo`）のソースコードは **MIT License**（ルート直下の [`LICENSE`](LICENSE)）の下で公開しています。  
以下は、設計上の参考にしたプロジェクト、および実行時に外部から組み合わせて利用するコンポーネント・データの帰属と利用条件に関する事実の記録です。

## 考え方を参考にしたプロジェクト（コードは写していません）

- **OpenAmika** (https://github.com/zeekk0/OpenAmika , Copyright (c) 2026 MekaHime Inc., MIT License)
  - `desk_companion_app/src/trivial.rs`: 短すぎる発話・相づちのフィルタリングの考え方
  - `desk_companion_app/src/barge.rs`: 割り込み（barge-in）と、どこまで話したかを次ターンへ引き継ぐ考え方
- **myradio** (https://github.com/monoradio102/myradio , MIT License)
  - `desk_companion_app/src/mouthlevel.rs`: 音声 RMS と自動利得・ヒステリシスで口の開きを 3 段に分ける考え方
  - `desk_companion_app/src/radio.rs`: 決めた時刻に流れる自分だけのローカル・ラジオの発想
- **Haru** (https://github.com/higurashi-ai/Haru , Apache License 2.0)
  - 区間ごとのレイテンシ計測（p50 / p95）、WSOLA によるピッチ維持の再生速度調整（`desk_companion_app/src/wsola.rs`）、聞いている間の短いあいづち、出力バッファ調整の考え方

## 実行時に外部から利用するもの（本リポジトリには含めていません）

モデル・重み・外部ライブラリ・サンプル音声は本リポジトリに含めていません。利用時は各配布元のライセンス・利用規約を各自でご確認ください。

- **speech.cpp** (https://github.com/nyosegawa/speech.cpp , MIT License) と **Haas-ja-v1.0** (https://huggingface.co/third-intelligence/Haas-ja-v1.0 , Apache License 2.0)
  - `desk_companion_haas/` が `libspeech` の C API を実行時に動的ロードして日本語音声認識を行います。
- **llama.cpp** (https://github.com/ggml-org/llama.cpp , MIT License) と任意のローカル LLM（例: Gemma 4, https://ai.google.dev/gemma ）
  - 別途起動した `llama-server` へ HTTP で応答生成を依頼します。
- **Irodori-TTS** (https://github.com/Aratako/Irodori-TTS , MIT License) とモデル (https://huggingface.co/collections/Aratako/irodori-tts )
  - `voice_irodori/` は外部の Irodori-TTS 環境とパイプで通信する仲立ちスクリプトのみを含みます。
  - 参照音声を使う場合は、モデルの利用条件（Ethical Restrictions：本人の同意なく実在の人物の声を模倣しない等）を利用者の責任で遵守してください。音声データはメモリ上のみで扱い、ファイルに保存しません。
- **shiori-bert-jp** (https://huggingface.co/melon1891/shiori-bert-jp , Apache License 2.0)
  - `desk_companion_shiori/` は candle（CPU）上で BERT 分類を実行する独自実装です。重みは同梱せず、`--shiori-night` 指定時のみ実行時に読み込みます。
- **MeCab** (https://github.com/taku910/mecab , BSD / GPL / LGPL) と **unidic-lite** (https://github.com/polm/unidic-lite )
  - `scripts/vendor-mecab.sh` により利用者がソースから静的リンクする構成（成果物・辞書は未同梱）。
- **Live2D Cubism Core**（オプショナル拡張 `--features live2d` 利用時のみ）
  - Live2D、Cubism は株式会社 Live2D の商標または登録商標です。
  - 本リポジトリには Live2D Cubism Core（Live2D Proprietary Software License）、Cubism SDK / Framework のソースコード・派生コード、およびモデル素材は一切含まれていません。
  - `--features live2d` を有効にした場合、利用者が用意した公式 Cubism Core ライブラリを `--core` で実行時に動的ロードします。Live2D 社の利用許諾契約（リリースライセンス条件等を含む）は利用者の責任でご確認ください。

## 外部 API / データ（オプション有効時のみ）

- **気象庁ホームページ** (https://www.jma.go.jp/bosai/ ): `--weather scripts/weather-jma.sh` 指定時のみ予報・注意報 JSON を取得します。
- **ウィキペディア公開 API**: `--delegate-search scripts/web-search.sh` 指定時のみ記事冒頭を取得します。
- **Gemini API（Google 検索グラウンディング）**: `--delegate-search scripts/gemini-search.sh` 指定時かつ利用者自身の API キー設定時のみ利用します。

## テスト・見本素材

- **音声認識テスト用サンプルの取得元**: `asr/samples/SOURCES.md`（Wikimedia Commons / Lingua Libre、CC0 1.0。音声本体は未同梱）
- **背景画像見本**: `assets/backgrounds/*.png`（詳細は `assets/backgrounds/README.md`）
- **Rust クレート依存**: `Cargo.lock` に記載の各クレートのライセンスに従います。
