//! desk-companion Live2D 拡張（オプショナル）: 2D モデル（.moc3）を公式の Cubism Core（`desk_companion_core`、実行時に動的ロード）で読み、
//! CPU ラスタライザで描画するクレート。
//!
//! - `params`: proto の 5 状態 → モデルのパラメータの値
//! - `raster`: 三角形を貼り込む CPU の描き手（テクスチャ・不透明度・乗算色/スクリーン色・3 種の重ね方・マスク）
//! - `model`: 公式 Core でモデルを読み、毎コマのパラメータを当てて描く
//! - `curves`: motion3.json の曲線の読み手（待機の動き用）
//! - `physics`: physics3.json のパーサー（Live2D Open Software License の Framework 物理計算自体は公開版には含めない）
//! - `panel`: 窓の左上のオーバーレイ板・キー処理
//! - `emotion`・`ambient`・`gesture`・`react`: 感情の上書き・呼吸と揺れ・目と手の仕草・話し始め/眠いときの反応
//!
//! 公式 Cubism Core ライブラリおよびモデルの素材（.moc3・テクスチャ）はこのクレートに含めない。置き場は実行時の引数で渡す。

pub mod ambient;
mod bands;
pub mod curves;
pub mod emotion;
pub mod gesture;
pub mod model;
pub mod panel;
pub mod params;
pub mod physics;
pub mod raster;
pub mod react;
pub mod rest;
