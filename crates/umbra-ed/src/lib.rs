//! エディタコア。
//!
//! `no_std` + `alloc`。画面は半角 1 文字ぶん (8px) を 1 セルとする格子で持ち、
//! 前回との差分から描き直す矩形だけを求める。
#![no_std]

extern crate alloc;

mod buffer;
mod editor;
mod history;
mod layout;
mod screen;

pub use buffer::GapBuffer;
pub use editor::{Editor, Found};
pub use layout::{Row, char_cells, wrap_row};
pub use screen::{
    CELL_WIDTH, COLS, Cell, DOCK_HEIGHT, DOCK_ROWS, EDITOR_HEIGHT, EDITOR_ROWS, Grid, Rect,
    SCREEN_HEIGHT, SCREEN_WIDTH, STATUS_HEIGHT, Screen, Style,
};
