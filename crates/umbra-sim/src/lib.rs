//! アプリ本体 (`umbra-app`) を PC で動かすシミュレータ。

mod fake;
mod frame;
mod options;
mod script;

pub use fake::{FakeBattery, parse_sync};
pub use frame::Frame;
pub use options::{Converters, Method, Options};
pub use script::parse_script;
pub use umbra_app::{AUTOSAVE_AFTER, App, Desk, Effect, Keymap, Meters, Status};
