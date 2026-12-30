//! シミュレータをブラウザで動かす。画面は `www/` にある。
//!
//! 辞書の取得と、ブラウザの保存領域の読み書きは JavaScript が受け持つ。

mod exports;
#[cfg(target_family = "wasm")]
mod local;
mod web;
