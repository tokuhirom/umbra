//! PC 上で `umbra-ime` と `umbra-ed` をつないで動かすシミュレータ。
//!
//! [`App`] と [`Keymap`] は端末に依存しない。実機のファームウェアを作るときに
//! `no_std` のクレートへ切り出せるよう、`std` 固有の機能を使っていない。

mod app;
mod desk;
mod frame;
mod keymap;
mod options;
mod prompt;
mod script;
mod status;

pub use app::{App, Effect};
pub use desk::{AUTOSAVE_AFTER, Desk};
pub use frame::Frame;
pub use keymap::Keymap;
pub use options::{Converters, Method, Options};
pub use script::parse_script;
pub use status::{FakeBattery, Meters, Status, parse_sync};
