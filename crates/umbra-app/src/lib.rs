//! IME とエディタをつないだアプリ本体。
//!
//! `no_std` + `alloc`。シミュレータと実機のファームウェアが同じものを使う。
//! ファイルの読み書きや描画は、[`Effect`] と描き直す矩形を受け取った側が行う。
#![no_std]

extern crate alloc;

mod app;
mod keymap;

pub use app::{App, Effect};
pub use keymap::Keymap;
