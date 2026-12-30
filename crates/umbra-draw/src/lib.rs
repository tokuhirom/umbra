//! 文字の格子 ([`umbra_ed::Screen`]) を画素にする。
//!
//! `no_std` で `alloc` も使わない。フォントは Flash に置いたまま参照し、
//! 画素は呼び出し側が渡す小さなバッファに少しずつ作って [`umbra_hal::Display`] へ送る。
#![no_std]

mod font;
mod paint;

pub use font::{Font, GLYPH_HEIGHT, Glyph};

/// 東雲ゴシック。実機では Flash に置いたまま使う (約 230KB)。
pub const SHINONOME: &[u8] = include_bytes!("../fonts/shinonome16.umf");
pub use paint::{Theme, paint};
