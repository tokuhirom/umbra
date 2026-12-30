//! 原稿ファイルの一覧、切り替え、保存。
//!
//! `no_std` + `alloc`。読み書きは `umbra-hal` の `Storage` だけを通すので、SD カード、PC のフォルダ、
//! ブラウザの保存領域で同じものが動く。
#![no_std]

extern crate alloc;

mod lines;
mod memory;
mod name;
mod picker;
mod shelf;

pub use lines::{append_line, read_lines};
pub use memory::MemoryStorage;
pub use name::{NameError, file_name, join, parent};
pub use picker::{Entry, Picked, Picker};
pub use shelf::{CreateError, Document, MAX_LEN, OpenError, Shelf};
