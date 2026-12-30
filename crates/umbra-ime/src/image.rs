//! `umbra-dictgen` が作る辞書のバイト列を、展開せずに引く。
//!
//! 読みは LOUDS のトライ、語は可変長の並び、連接コストは 1 要素 1 バイトの表。
//! 整数はリトルエンディアン。先頭は [`MAGIC`] と、各部分の開始位置 (4 バイトずつ) と全体の大きさ。
//!
//! | 部分 | 内容 |
//! | --- | --- |
//! | `Louds` | 節ごとに「子の数だけ 1、最後に 0」を幅優先で並べたビット列 |
//! | `LoudsIndex` | [`SELECT_STEP`] 個おきの 0 の位置 (3 バイト) |
//! | `Labels` | 節に入る枝の文字番号 (根を除く) |
//! | `Ends` | その節で終わる読みがあるか |
//! | `EndsIndex` | [`RANK_STEP`] ビットおきの、それまでの 1 の数 (3 バイト) |
//! | `Alphabet` | 読みの文字番号から文字へ (3 バイト) |
//! | `WordsIndex` | [`WORDS_STEP`] 読みおきの `Words` 内の位置 (3 バイト) |
//! | `Chars` | 表記の文字番号から文字へ (3 バイト)。よく使う順 |
//! | `Pairs` | 品詞番号から (左の組, 右の組と付属語の印) へ (4 バイト) |
//! | `Rarity` | 左の組の珍しさ (2 バイト) |
//! | `Matrix` | 連接コスト。先頭 2 バイトは列の数 |
//! | `Unknown` | 未知語の組とコスト |
//! | `Stamp` | `Words` の先頭 4 バイトと同じ値。別の版の組み合わせを見分ける |
//! | `Words` | 読みごとの語の並び。最後に置き、ここだけ別の場所 (SD カードなど) から読める |
//!
//! 語は「先頭の 1 バイト、表記の固有の部分、品詞番号、コスト」。先頭の 1 バイトは最上位ビットが
//! 「この読みの最後の語」、残りが表記の持ち方を表す。
//!
//! - [`SAME_AS_READING`]、[`KATAKANA`]、[`SAME_AS_PREVIOUS`]: 読みのまま、カタカナ、直前の語と同じ。
//! - [`STEM`]` | (固有の文字数 - 1) << 2 | 読みの末尾と共通する文字数`: 短い表記。
//! - [`LONG_STEM`]: 続く 2 バイトが、固有の文字数と共通する文字数。

use alloc::boxed::Box;
use alloc::string::String;
use core::cell::RefCell;

use crate::dict::{Dictionary, Word};

pub const MAGIC: &[u8; 4] = b"UMD2";
pub const SELECT_STEP: usize = 32;
pub const RANK_STEP: usize = 256;
pub const WORDS_STEP: usize = 16;
/// コストは 2 のこの乗数で割って 1 バイトに収める。
pub const COST_SHIFT: u32 = 6;
/// 1 バイトで表す文字番号と品詞番号の数。残りは 2 バイト。
pub const SHORT_CHARS: usize = 0xa0;
pub const SHORT_PAIRS: usize = 0xc0;

pub const LAST: u8 = 0x80;
pub const LONG_STEM: u8 = 0x40;
pub const STEM: u8 = 0x20;
pub const SAME_AS_READING: u8 = 0;
pub const KATAKANA: u8 = 1;
pub const SAME_AS_PREVIOUS: u8 = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Section {
    Louds,
    LoudsIndex,
    Labels,
    Ends,
    EndsIndex,
    Alphabet,
    WordsIndex,
    Chars,
    Pairs,
    Rarity,
    Matrix,
    Unknown,
    Stamp,
    Words,
}

pub const SECTIONS: usize = Section::Words as usize + 1;
pub const HEADER_LEN: usize = MAGIC.len() + 4 * (SECTIONS + 1);

/// 語の並び (`Words`) の置き場所。
pub trait WordStore {
    /// 並びの中の 1 バイト。読めなければ `None` で、その語は辞書にないものとして扱う。
    fn byte(&self, at: usize) -> Option<u8>;
}

impl WordStore for &[u8] {
    fn byte(&self, at: usize) -> Option<u8> {
        self.get(at).copied()
    }
}

pub const BLOCK_LEN: usize = 512;

/// SD カードのようにブロック単位で読む装置。
pub trait BlockReader {
    /// 語の並びの `block` 番目の 512 バイトを読む。末尾で足りないぶんは何が入ってもよい。
    /// 失敗したら偽。
    fn read(&mut self, block: u32, buf: &mut [u8; BLOCK_LEN]) -> bool;
}

/// 最近読んだブロックを `N` 個まで RAM に残す [`WordStore`]。
pub struct BlockCache<R, const N: usize>(RefCell<Cache<R, N>>);

struct Cache<R, const N: usize> {
    reader: R,
    /// (ブロック番号, 最後に使った時刻)
    slots: [Option<(u32, u32)>; N],
    data: Box<[[u8; BLOCK_LEN]]>,
    clock: u32,
    /// 最後に使った枠。
    last: usize,
}

impl<R: BlockReader, const N: usize> BlockCache<R, N> {
    pub fn new(reader: R) -> Self {
        const { assert!(N > 0) };
        let data = alloc::vec![[0; BLOCK_LEN]; N].into_boxed_slice();
        Self(RefCell::new(Cache { reader, slots: [None; N], data, clock: 0, last: 0 }))
    }
}

impl<R: BlockReader, const N: usize> WordStore for BlockCache<R, N> {
    fn byte(&self, at: usize) -> Option<u8> {
        let mut cache = self.0.borrow_mut();
        let cache = &mut *cache;
        let block = u32::try_from(at / BLOCK_LEN).ok()?;
        // 1 バイトずつ続けて読むことが多い。最後に使った枠なら、探すことも時刻の更新も要らない
        if cache.slots[cache.last].is_some_and(|(b, _)| b == block) {
            return Some(cache.data[cache.last][at % BLOCK_LEN]);
        }
        cache.clock = cache.clock.wrapping_add(1);
        let now = cache.clock;
        let hit = cache.slots.iter().position(|s| s.is_some_and(|(b, _)| b == block));
        let slot = match hit {
            Some(slot) => slot,
            None => {
                let oldest = (0..N).max_by_key(|&i| {
                    cache.slots[i].map_or(u32::MAX, |(_, used)| now.wrapping_sub(used))
                })?;
                // 読み込みに失敗したら、古い内容を新しい番号で返さないように空にする
                cache.slots[oldest] = None;
                if !cache.reader.read(block, &mut cache.data[oldest]) {
                    return None;
                }
                oldest
            }
        };
        cache.slots[slot] = Some((block, now));
        cache.last = slot;
        Some(cache.data[slot][at % BLOCK_LEN])
    }
}

/// バイト列の辞書。`index` は `Words` より前の部分で、内蔵 Flash (XIP) に置いたまま借用できる。
#[derive(Debug, Clone)]
pub struct ImageDictionary<'d, S> {
    index: &'d [u8],
    starts: [usize; SECTIONS],
    lefts: usize,
    words: S,
}

impl<'d> ImageDictionary<'d, &'d [u8]> {
    /// 全体がメモリ上 (Flash) にある辞書。
    pub fn from_bytes(bytes: &'d [u8]) -> Option<Self> {
        let (index, words) = bytes.split_at_checked(index_len(bytes)?)?;
        (total_len(bytes)? == bytes.len()).then_some(())?;
        Self::new(index, words)
    }
}

/// `Words` の開始位置、つまりそれより前の部分の長さ。先頭 [`HEADER_LEN`] バイトがあれば求まる。
pub fn index_len(header: &[u8]) -> Option<usize> {
    header.starts_with(MAGIC).then(|| offset(header, Section::Words as usize))?
}

/// 全体の長さ。
pub fn total_len(header: &[u8]) -> Option<usize> {
    header.starts_with(MAGIC).then(|| offset(header, SECTIONS))?
}

fn offset(header: &[u8], i: usize) -> Option<usize> {
    let at = MAGIC.len() + 4 * i;
    let bytes = header.get(at..at + 4)?;
    usize::try_from(u32::from_le_bytes(bytes.try_into().ok()?)).ok()
}

impl<'d, S: WordStore> ImageDictionary<'d, S> {
    /// `index` の形式が違うか、`words` が別の版か読めなければ `None`。
    pub fn new(index: &'d [u8], words: S) -> Option<Self> {
        if index_len(index)? != index.len() {
            return None;
        }
        let mut starts = [0; SECTIONS];
        for (i, start) in starts.iter_mut().enumerate() {
            *start = offset(index, i)?;
        }
        if starts[0] != HEADER_LEN || !starts.is_sorted() {
            return None;
        }
        let matrix = starts[Section::Matrix as usize];
        let lefts = u16::from_le_bytes(index.get(matrix..matrix + 2)?.try_into().ok()?);
        let dict = Self { index, starts, lefts: lefts.into(), words };
        let stamp = dict.section(Section::Stamp);
        let same = stamp.len() == 4 && (0..4).all(|i| dict.words.byte(i) == Some(stamp[i]));
        same.then_some(dict)
    }

    pub fn word_store(&self) -> &S {
        &self.words
    }

    /// `Words` 以外の部分。
    pub fn section(&self, section: Section) -> &'d [u8] {
        let i = section as usize;
        &self.index[self.starts[i]..self.starts.get(i + 1).copied().unwrap_or(self.index.len())]
    }

    fn u16(&self, section: Section, i: usize) -> u16 {
        let b = &self.section(section)[2 * i..2 * i + 2];
        u16::from_le_bytes([b[0], b[1]])
    }

    fn u24(&self, section: Section, i: usize) -> usize {
        let b = &self.section(section)[3 * i..3 * i + 3];
        usize::from(b[0]) | usize::from(b[1]) << 8 | usize::from(b[2]) << 16
    }

    fn char(&self, section: Section, i: usize) -> Option<char> {
        let count = self.section(section).len() / 3;
        (i < count).then(|| char::from_u32(self.u24(section, i) as u32))?
    }

    /// 節 `node` の子が並び始めるビット位置。
    fn children(&self, node: usize) -> usize {
        let Some(before) = node.checked_sub(1) else { return 0 };
        let louds = self.section(Section::Louds);
        let mut at = self.u24(Section::LoudsIndex, before / SELECT_STEP);
        for _ in 0..before % SELECT_STEP {
            at += 1;
            while bit(louds, at) {
                at += 1;
            }
        }
        at + 1
    }

    fn child(&self, node: usize, label: u8) -> Option<usize> {
        let louds = self.section(Section::Louds);
        let labels = self.section(Section::Labels);
        // 位置 p より前には 0 が node 個あり、残りの 1 がそこまでの子の数
        (self.children(node)..)
            .take_while(|&p| bit(louds, p))
            .map(|p| p - node + 1)
            .find(|&child| labels[child - 1] == label)
    }

    /// 節 `node` で終わる読みの通し番号。
    fn reading_number(&self, node: usize) -> Option<usize> {
        let ends = self.section(Section::Ends);
        bit(ends, node).then(|| {
            let block = node / RANK_STEP;
            self.u24(Section::EndsIndex, block)
                + (block * RANK_STEP..node).filter(|&i| bit(ends, i)).count()
        })
    }

    /// `number` 番目の読みの語を列挙する。途中で読めなくなったら `None`。
    fn words(&self, number: usize, found: &mut dyn FnMut(Word)) -> Option<()> {
        let mut at = self.u24(Section::WordsIndex, number / WORDS_STEP);
        let mut skip = number % WORDS_STEP;
        let mut id = at;
        loop {
            let start = at;
            let head = self.next(&mut at)?;
            let (count, _) = self.stem(head, &mut at)?;
            for _ in 0..count {
                self.code(&mut at, SHORT_CHARS)?;
            }
            if head & !LAST != SAME_AS_PREVIOUS {
                id = start;
            }
            let pair = self.code(&mut at, SHORT_PAIRS)?;
            let cost = self.next(&mut at)?;
            // 語の並びが壊れていても、表の外は引かない
            if 4 * pair >= self.section(Section::Pairs).len() {
                return None;
            }
            if skip == 0 {
                let right = self.u16(Section::Pairs, 2 * pair + 1);
                found(Word {
                    id: id as u32,
                    cost: i16::from(cost) << COST_SHIFT,
                    left_id: self.u16(Section::Pairs, 2 * pair),
                    right_id: right >> 1,
                    functional: right & 1 != 0,
                });
            }
            if head & LAST != 0 {
                skip = match skip.checked_sub(1) {
                    Some(skip) => skip,
                    None => return Some(()),
                };
            }
        }
    }

    /// 表記の (固有の文字数, 読みの末尾と共通する文字数)。
    fn stem(&self, head: u8, at: &mut usize) -> Option<(usize, usize)> {
        let kind = head & !LAST;
        Some(if kind == LONG_STEM {
            (self.next(at)?.into(), self.next(at)?.into())
        } else if kind & STEM != 0 {
            (usize::from(kind >> 2 & 7) + 1, usize::from(kind & 3))
        } else {
            (0, 0)
        })
    }

    fn next(&self, at: &mut usize) -> Option<u8> {
        *at += 1;
        self.words.byte(*at - 1)
    }

    fn code(&self, at: &mut usize, short: usize) -> Option<usize> {
        let head = usize::from(self.next(at)?);
        Some(match head.checked_sub(short) {
            None => head,
            Some(high) => short + (high << 8 | usize::from(self.next(at)?)),
        })
    }

    fn surface(&self, id: u32, reading: &str, out: &mut String) -> Option<()> {
        let mut at = id as usize;
        let head = self.next(&mut at)?;
        match head & !LAST {
            SAME_AS_READING => out.push_str(reading),
            KATAKANA => out.extend(reading.chars().map(to_katakana)),
            _ => {
                let (count, same) = self.stem(head, &mut at)?;
                for _ in 0..count {
                    let code = self.code(&mut at, SHORT_CHARS)?;
                    out.push(self.char(Section::Chars, code)?);
                }
                let from = reading.chars().count().checked_sub(same)?;
                out.extend(reading.chars().skip(from));
            }
        }
        Some(())
    }
}

fn bit(bits: &[u8], i: usize) -> bool {
    bits[i / 8] >> (i % 8) & 1 != 0
}

pub(crate) fn to_katakana(c: char) -> char {
    match c {
        'ぁ'..='ゖ' => char::from_u32(c as u32 + 0x60).unwrap_or(c),
        _ => c,
    }
}

pub(crate) fn to_hiragana(c: char) -> char {
    match c {
        'ァ'..='ヶ' => char::from_u32(c as u32 - 0x60).unwrap_or(c),
        _ => c,
    }
}

impl<S: WordStore> Dictionary for ImageDictionary<'_, S> {
    fn common_prefixes(&self, input: &str, found: &mut dyn FnMut(usize, Word)) {
        let mut node = 0;
        for (at, c) in input.char_indices() {
            let letters = self.section(Section::Alphabet).len() / 3;
            let Some(label) = (0..letters).find(|&i| self.char(Section::Alphabet, i) == Some(c))
            else {
                return;
            };
            let Some(child) = self.child(node, label as u8) else { return };
            node = child;
            if let Some(number) = self.reading_number(node) {
                self.words(number, &mut |w| found(at + c.len_utf8(), w));
            }
        }
    }

    fn push_surface(&self, id: u32, reading: &str, out: &mut String) {
        let len = out.len();
        if self.surface(id, reading, out).is_none() {
            out.truncate(len);
            out.push_str(reading);
        }
    }

    fn connection_cost(&self, right_id: u16, left_id: u16) -> i16 {
        let at = 2 + usize::from(right_id) * self.lefts + usize::from(left_id);
        i16::from(self.section(Section::Matrix)[at]) << COST_SHIFT
    }

    fn unknown(&self) -> (u16, i16) {
        (self.u16(Section::Unknown, 0), self.u16(Section::Unknown, 1) as i16)
    }

    fn rarity(&self, left_id: u16) -> i16 {
        self.u16(Section::Rarity, left_id.into()) as i16
    }
}
