//! 連文節変換エンジン。
//!
//! `no_std` + `alloc`。変換方式は [`Converter`] で差し替えられる。辞書は [`Dictionary`] 越しに借用で参照するので、
//! 内蔵 Flash (XIP) 上のデータをコピーせずに使える。
#![no_std]

extern crate alloc;

mod convert;
mod dict;
mod engine;
pub mod mock;
mod romaji;

pub use convert::{Converter, LatticeConverter, Segment};
pub use dict::{Dictionary, Word};
pub use engine::{Action, Ime, Mode, Response, State};
