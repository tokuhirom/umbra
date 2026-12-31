//! 本物の BLE スタックで Android の同期アプリにつなぎ、原稿を運ぶ。
//!
//! 何を送るかは `Desk` が決め、ここは運ぶだけ。無線の部品の違いは [`Packets`] の外に出す。
//! PicoCalc では無線チップ、PC では仮想の BLE につなぎ、その間のコードは同じものを使う。
#![no_std]

mod desk;
mod keys;
mod packets;
mod port;
mod session;

pub use desk::{KEYS_PATH, drive};
pub use keys::Peer;
pub use packets::Packets;
pub use port::{Failure, Link, Phase, Port};
pub use session::run;
