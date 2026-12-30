//! 連文節変換エンジン。
//!
//! `no_std` + `alloc`。変換方式は [`Converter`]、辞書は [`Dictionary`]、語の本体の置き場所は
//! [`image::WordStore`] で差し替えられる。
#![no_std]

extern crate alloc;

mod convert;
mod dict;
mod engine;
pub mod image;
mod longest;
pub mod mock;
mod personal;
mod romaji;

pub use convert::{Converter, LatticeConverter, Segment};
pub use dict::{Dictionary, Word};
pub use engine::{Action, Ime, MAX_CONVERT_CHARS, Mode, Response, State};
pub use longest::LongestMatchConverter;
pub use personal::{LEARNED_LIMIT, Personal, WORDS_LIMIT};
