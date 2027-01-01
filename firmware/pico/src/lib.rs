//! PicoCalc と Pico 2 W の、画面、キーボード、SD カード、電池、USB。
#![no_std]

extern crate alloc;

pub mod board;
pub mod card;
pub mod dictionary;
pub mod kept;
pub mod lcd;
pub mod panel;
pub mod radio;
pub mod stats;
pub mod usb;

pub const VERSION: &str = concat!("umbra ", env!("CARGO_PKG_VERSION"), " ", env!("UMBRA_COMMIT"));
