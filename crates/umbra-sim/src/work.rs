//! 実機にさせることになる仕事の量を数える。時間への換算は [`crate::Pace`]。
//!
//! 数えるのは処理の回数だけで、PC の速さには左右されない。

use std::cell::Cell;
use std::rc::Rc;

use umbra_ed::Rect;
use umbra_hal::{Stat, Storage};
use umbra_ime::image::{BLOCK_LEN, WordStore};
use umbra_ime::{Dictionary, Word};

use crate::frame::STRIP;

/// Cortex-M33 向けに `opt-level = "s"` でビルドし、エミュレータで数えた命令数 (ADR 0024)。
mod cost {
    /// キーを 1 回処理して画面を組み立てる。本文の長さによらない部分。
    pub const REFRESH: u64 = 70_000;
    /// 折り返しの計算 1 バイトぶんと、その文字を格子に置く手間 (ADR 0026)。日本語 1 文字は 3 バイト。
    pub const WRAPPED_BYTE: u64 = 160;
    pub const PIXEL: u64 = 52;
    pub const CONNECTION: u64 = 70;
    pub const SURFACE: u64 = 1_700;
    pub const RARITY: u64 = 1_700;
    pub const WORD_BYTE: u64 = 60;
    /// SD のブロックを残す `BlockCache` を通すとき。
    pub const CACHED_WORD_BYTE: u64 = 100;
}

/// ファイルを開くまでに読むブロック数。以下のファイル操作の数は、実装が決まるまでの仮定。
const LOOKUP: u64 = 4;
/// 1 ブロックに入るフォルダの項目数。長い名前は 1 件で 4 つほど使う。
const NAMES_PER_BLOCK: u64 = 4;
/// 中身のほかに書くブロック数 (FAT、フォルダの項目、一時ファイルからの置き換え)。
const APPEND_WRITES: u64 = 4;
const REPLACE_WRITES: u64 = 8;
/// 移す前と後のフォルダの項目。
const RENAME_WRITES: u64 = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Work {
    pub keys: u64,
    pub instructions: u64,
    /// 画面へ送る矩形と画素。
    pub blits: u64,
    pub pixels: u64,
    /// SD カードの 512 バイトのブロック。
    pub sd_reads: u64,
    pub sd_writes: u64,
}

/// 仕事量の記録。写しも同じ記録を指す。
#[derive(Debug, Clone, Default)]
pub struct Meter(Rc<Cell<Work>>);

impl Meter {
    /// 前回呼んでからの仕事量。
    pub fn take(&self) -> Work {
        self.0.take()
    }

    fn add(&self, f: impl FnOnce(&mut Work)) {
        let mut work = self.0.get();
        f(&mut work);
        self.0.set(work);
    }

    pub fn key(&self) {
        self.add(|w| w.keys += 1);
    }

    /// 画面を組み立て、`dirty` を描き直した。`wrapped` は `Editor::take_wrapped` の値。
    pub fn screen(&self, wrapped: usize, dirty: &[Rect]) {
        self.add(|w| {
            w.instructions += cost::REFRESH + cost::WRAPPED_BYTE * wrapped as u64;
            for rect in dirty {
                let (width, height) = (u64::from(rect.width), u64::from(rect.height));
                w.blits += height.div_ceil(STRIP as u64 / width);
                w.pixels += width * height;
                w.instructions += cost::PIXEL * width * height;
            }
        });
    }

    fn instructions(&self, n: u64) {
        self.add(|w| w.instructions += n);
    }

    pub(crate) fn sd(&self, reads: u64, writes: u64) {
        self.add(|w| {
            w.sd_reads += reads;
            w.sd_writes += writes;
        });
    }
}

/// 引いた量を数える辞書。
pub(crate) struct MeteredDictionary<D> {
    pub dict: D,
    pub meter: Meter,
}

impl<D: Dictionary> Dictionary for MeteredDictionary<D> {
    const BOUNDARY_ID: u16 = D::BOUNDARY_ID;

    fn common_prefixes(&self, input: &str, found: &mut dyn FnMut(usize, Word)) {
        // 手間のほとんどは語の並びを読むところにあり、`MeteredWords` が数える
        self.dict.common_prefixes(input, found);
    }

    fn push_surface(&self, id: u32, reading: &str, out: &mut String) {
        self.meter.instructions(cost::SURFACE);
        self.dict.push_surface(id, reading, out);
    }

    fn learned_prefixes(&self, input: &str, found: &mut dyn FnMut(usize, &str)) {
        self.dict.learned_prefixes(input, found);
    }

    fn connection_cost(&self, right_id: u16, left_id: u16) -> i16 {
        self.meter.instructions(cost::CONNECTION);
        self.dict.connection_cost(right_id, left_id)
    }

    fn unknown(&self) -> (u16, i16) {
        self.dict.unknown()
    }

    fn rarity(&self, left_id: u16) -> i16 {
        self.meter.instructions(cost::RARITY);
        self.dict.rarity(left_id)
    }
}

/// 読んだバイト数を数える、語の並び。
pub(crate) struct MeteredWords<S> {
    words: S,
    meter: Meter,
    per_byte: u64,
}

impl<S> MeteredWords<S> {
    pub fn flash(words: S, meter: Meter) -> Self {
        Self { words, meter, per_byte: cost::WORD_BYTE }
    }

    pub fn card(words: S, meter: Meter) -> Self {
        Self { words, meter, per_byte: cost::CACHED_WORD_BYTE }
    }
}

impl<S: WordStore> WordStore for MeteredWords<S> {
    fn byte(&self, at: usize) -> Option<u8> {
        self.meter.instructions(self.per_byte);
        self.words.byte(at)
    }
}

/// SD カードの読み書きを数える保管フォルダ。
#[derive(Default)]
pub struct MeteredStorage<S> {
    pub inner: S,
    meter: Meter,
}

impl<S> MeteredStorage<S> {
    pub fn new(inner: S, meter: Meter) -> Self {
        Self { inner, meter }
    }
}

fn blocks(bytes: usize) -> u64 {
    bytes.div_ceil(BLOCK_LEN) as u64
}

impl<S: Storage> Storage for MeteredStorage<S> {
    type Error = S::Error;

    fn stat(&mut self, path: &str) -> Result<Option<Stat>, S::Error> {
        self.meter.sd(LOOKUP, 0);
        self.inner.stat(path)
    }

    fn list(&mut self, dir: &str, each: &mut dyn FnMut(&str, bool)) -> Result<(), S::Error> {
        let mut names = 0;
        let result = self.inner.list(dir, &mut |name, folder| {
            names += 1;
            each(name, folder);
        });
        self.meter.sd(LOOKUP + names / NAMES_PER_BLOCK, 0);
        result
    }

    fn read(&mut self, path: &str, offset: u64, buf: &mut [u8]) -> Result<usize, S::Error> {
        let len = self.inner.read(path, offset, buf)?;
        self.meter.sd(LOOKUP + blocks(len), 0);
        Ok(len)
    }

    fn create(&mut self, path: &str) -> Result<bool, S::Error> {
        self.meter.sd(LOOKUP, APPEND_WRITES);
        self.inner.create(path)
    }

    fn append(&mut self, path: &str, data: &[u8]) -> Result<(), S::Error> {
        self.meter.sd(LOOKUP + 1, blocks(data.len()) + APPEND_WRITES);
        self.inner.append(path, data)
    }

    fn replace(&mut self, path: &str, data: &[&[u8]]) -> Result<(), S::Error> {
        let len = data.iter().map(|part| part.len()).sum();
        self.meter.sd(2 * LOOKUP, blocks(len) + REPLACE_WRITES);
        self.inner.replace(path, data)
    }

    fn rename(&mut self, from: &str, to: &str) -> Result<bool, S::Error> {
        self.meter.sd(2 * LOOKUP, RENAME_WRITES);
        self.inner.rename(from, to)
    }

    fn replace_with(&mut self, from: &str, to: &str) -> Result<(), S::Error> {
        self.meter.sd(2 * LOOKUP, RENAME_WRITES);
        self.inner.replace_with(from, to)
    }
}
