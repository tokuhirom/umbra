//! Mozc の公開辞書を、Flash に置ける大きさの 1 つのバイト列に縮める。
//!
//! [`source`] で読み込み、[`classes`] で連接コスト表を粗くし、[`select`] で語を選び、
//! [`image`] でバイト列にする。[`eval`] は変換の質を測る。

pub mod classes;
pub mod eval;
pub mod heuristic;
pub mod image;
pub mod open;
pub mod select;
pub mod source;
