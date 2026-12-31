//! IME とエディタをつないだアプリ本体。
//!
//! `no_std` + `alloc`。シミュレータと実機のファームウェアが同じものを使う。
//! [`Desk`] がファイルの保存と切り替え、同期まで行い、読み書きそのものは `umbra_hal::Storage` に任せる。
#![no_std]

extern crate alloc;

mod app;
mod desk;
mod keymap;
mod outgoing;
mod prompt;
mod status;

pub use app::{App, Effect};
pub use desk::{AUTOSAVE_AFTER, Desk};
pub use keymap::Keymap;
pub use status::{Meters, Status};
