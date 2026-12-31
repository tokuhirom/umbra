//! SD カードの FAT32 を、原稿の保管フォルダとして読み書きする (ADR 0030)。
//!
//! 長いファイル名 (日本語) を作れ、どこで電源が落ちても、書き込む前か後のどちらかの内容が残る順番で書く。
//! 1 ブロックの書き込みは、途中までで終わらないものとする。
#![no_std]

extern crate alloc;

mod dir;
mod fat;
mod storage;
mod time;

use alloc::boxed::Box;
use alloc::string::String;

use dir::Entry;
pub use storage::JOURNAL_PATH;

pub const BLOCK_LEN: usize = 512;
pub type Block = [u8; BLOCK_LEN];

/// 一度に書き込むブロック数。
const BATCH: usize = 8;

/// 512 バイトごとに読み書きする装置。`write` は、書き終えてから戻ること。
pub trait BlockDevice {
    type Error;

    fn read(&mut self, start: u32, blocks: &mut [Block]) -> Result<(), Self::Error>;
    fn write(&mut self, start: u32, blocks: &[Block]) -> Result<(), Self::Error>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error<E> {
    Device(E),
    /// FAT32 ではない (exFAT など)。
    NotFat32,
    /// 管理情報のつじつまが合わない。
    Corrupt,
    NotFound,
    NotFolder,
    IsFolder,
    /// 空きがない。
    Full,
    TooLarge,
    BadName,
}

/// 読んであるブロック。
struct Cached {
    at: Option<u32>,
    dirty: bool,
    block: Block,
}

impl Cached {
    const fn new() -> Self {
        Self { at: None, dirty: false, block: [0; BLOCK_LEN] }
    }
}

struct Geometry {
    /// 使っている FAT の先頭。
    fat: u32,
    fat_len: u32,
    /// 同じ内容を書く FAT の数。`fat` から並ぶ。
    copies: u32,
    /// クラスタ 2 の先頭。
    data: u32,
    cluster_blocks: u32,
    /// クラスタの番号の上限 (これ未満)。
    end: u32,
    root: u32,
    info: u32,
}

/// FAT32 のボリューム。
///
/// 読んだ管理情報を覚えているので、ほかで書き換えたカードは [`Fat::mount`] し直すこと。
pub struct Fat<D> {
    device: D,
    geometry: Geometry,
    table: Cached,
    /// フォルダと、ブロックの一部だけを読むとき。
    sector: Cached,
    batch: Box<[Block; BATCH]>,
    /// 空きを探し始めるクラスタ。
    next_free: u32,
    /// 空きの数を「不明」に書き換えたか。
    info_cleared: bool,
    /// 最後に探したファイル。続けて読むときに、フォルダを読み直さない。
    last: Option<(String, Entry)>,
    /// (先頭のクラスタ, 何番目か, そのクラスタ)。続けて読むときに、先頭からたどり直さない。
    seek: Option<(u32, u32, u32)>,
    /// 書き込んだ日付と時刻。
    stamp: (u16, u16),
    /// 後片付けに失敗した。
    untidy: bool,
}

fn u16_at(bytes: &[u8], at: usize) -> u32 {
    u32::from(u16::from_le_bytes([bytes[at], bytes[at + 1]]))
}

fn u32_at(bytes: &[u8], at: usize) -> u32 {
    u16_at(bytes, at) | u16_at(bytes, at + 2) << 16
}
