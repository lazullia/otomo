# Live2D Extension (`--features live2d`)

`desk-companion` は既定のビルドでは Live2D を使わず、音声・記憶・通知・各種アドオンを中心に動作します。  
Live2D モデルをデスクトップ窓やブラウザ（`--web-view`）に表示したい場合は、**オプショナル拡張**として `--features live2d` を有効にしてビルドできます。

## 含まれていないもの（利用者側で用意）

このリポジトリは MIT License であり、Live2D 社の著作物・プロプライエタリ資産は一切含んでいません。以下は利用者ご自身で Live2D 社の規約を確認のうえ用意してください。

1. **Live2D Cubism Core ライブラリ**（例: macOS の `libLive2DCubismCore.dylib`）
   - Live2D Proprietary Software License の下で提供されます。
   - 実行時に `--core /path/to/libLive2DCubismCore.dylib` で動的ロードします。
2. **Live2D モデル一式**（`.model3.json`・`.moc3`・テクスチャ PNG 等）
   - 実行時に `--window /path/to/model.model3.json` で指定します。
3. **物理演算（`physics3.json` の揺れ計算）**
   - Live2D Cubism Native Framework（Live2D Open Software License）の物理計算コードは、ライセンス互換性のため本リポジトリには同梱していません。
   - `desk_companion_l2d` には自前の `physics3.json` パーサーと CPU ラスタライザ・表情/口パク/待機ゆらぎ・モーション曲線再生が含まれますが、物理揺れの評価自体は既定で無効（no-op）になります。

## ビルド方法

```bash
# Live2D 拡張を有効にしてビルド
cargo build --release -p desk_companion_app --features live2d

# テスト（Live2D クレート含む全ワークスペース）
cargo test --workspace
cargo test -p desk_companion_app --features live2d
```

## 実行例

```bash
companion live \
  --window /path/to/your_model.model3.json \
  --core /path/to/libLive2DCubismCore.dylib \
  --size 800x1000 \
  --upper 0.4 \
  --background-dir ./assets/backgrounds
```

## 関連クレート

- `desk_companion_core/`: 公式 Cubism Core の C ABI を `libloading` で実行時に動的ロードする最小ラッパー
- `desk_companion_l2d/`: CPU ラスタライザ、`motion3.json` 曲線再生、表情・仕草・待機ゆらぎ・オーバーレイ描画
- `desk_companion_app/examples/expr_preview.rs`: 表情・仕草の連番 PNG プレビュー出力（`--features live2d` が必要）
