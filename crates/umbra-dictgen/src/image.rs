//! Flash に置くバイト列の形式。
//!
//! 読みは LOUDS のトライ、語は可変長の並び、連接コストは 1 要素 1 バイトの表で持つ。
//! どの部分も展開せずに引ける。整数はリトルエンディアン。
//!
//! | 部分 | 内容 |
//! | --- | --- |
//! | `Louds` | 節ごとに「子の数だけ 1、最後に 0」を幅優先で並べたビット列 |
//! | `LoudsIndex` | [`SELECT_STEP`] 個おきの 0 の位置 (3 バイト) |
//! | `Labels` | 節に入る枝の文字番号 (根を除く) |
//! | `Ends` | その節で終わる読みがあるか |
//! | `EndsIndex` | [`RANK_STEP`] ビットおきの、それまでの 1 の数 (3 バイト) |
//! | `Alphabet` | 読みの文字番号から文字へ (3 バイト) |
//! | `Words` | 読みごとの語の並び。形式は [`push_word`] |
//! | `WordsIndex` | [`WORDS_STEP`] 読みおきの `Words` 内の位置 (3 バイト) |
//! | `Chars` | 表記の文字番号から文字へ (3 バイト)。よく使う順 |
//! | `Pairs` | 品詞番号から (左の組, 右の組と付属語の印) へ (4 バイト) |
//! | `Matrix` | 連接コスト。先頭 2 バイトは列の数 |
//! | `Unknown` | 未知語の組とコスト |

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::sync::Mutex;

use umbra_ime::{Dictionary, Word};

use crate::classes::Classes;
use crate::source::{Entry, Matrix, Source};

const MAGIC: &[u8; 4] = b"UMD1";
const SELECT_STEP: usize = 32;
const RANK_STEP: usize = 256;
const WORDS_STEP: usize = 16;
/// コストは 64 で割って 1 バイトに収める。
const COST_SHIFT: u32 = 6;
/// 1 バイトで表す文字番号と品詞番号の数。残りは 2 バイト。
const SHORT_CHARS: usize = 0xa0;
const SHORT_PAIRS: usize = 0xc0;

const LAST: u8 = 0x80;
const STEM: u8 = 0x20;
const LONG_STEM: u8 = 0x40;
const SAME_AS_READING: u8 = 0;
const KATAKANA: u8 = 1;
const SAME_AS_PREVIOUS: u8 = 2;

#[derive(Debug, Clone, Copy)]
pub enum Section {
    Louds,
    LoudsIndex,
    Labels,
    Ends,
    EndsIndex,
    Alphabet,
    Words,
    WordsIndex,
    Chars,
    Pairs,
    Matrix,
    Unknown,
}

pub const SECTIONS: usize = 12;

fn quantize(cost: i16) -> u8 {
    ((i32::from(cost) + (1 << (COST_SHIFT - 1))) >> COST_SHIFT).clamp(0, 255) as u8
}

fn restore(cost: u8) -> i16 {
    i16::from(cost) << COST_SHIFT
}

fn push_u24(out: &mut Vec<u8>, value: usize) {
    out.extend_from_slice(&u32::try_from(value).unwrap().to_le_bytes()[..3]);
}

fn push_code(out: &mut Vec<u8>, code: usize, short: usize) {
    if code < short {
        out.push(code as u8);
    } else {
        let rest = code - short;
        out.push(u8::try_from(short + (rest >> 8)).expect("番号が多すぎる"));
        out.push(rest as u8);
    }
}

fn to_katakana(s: &str) -> String {
    s.chars()
        .map(|c| {
            if ('ぁ'..='ゖ').contains(&c) { char::from_u32(c as u32 + 0x60).unwrap() } else { c }
        })
        .collect()
}

/// よく出る順に番号を付ける。
fn numbering<T: Ord + Copy + std::hash::Hash>(items: impl Iterator<Item = T>) -> Vec<T> {
    let mut count = BTreeMap::new();
    for item in items {
        *count.entry(item).or_insert(0usize) += 1;
    }
    let mut order: Vec<(T, usize)> = count.into_iter().collect();
    order.sort_by_key(|&(item, n)| (std::cmp::Reverse(n), item));
    order.into_iter().map(|(item, _)| item).collect()
}

fn invert<T: Eq + Copy + std::hash::Hash>(order: &[T]) -> HashMap<T, usize> {
    order.iter().enumerate().map(|(i, &item)| (item, i)).collect()
}

fn pack(bits: &[bool]) -> Vec<u8> {
    bits.chunks(8)
        .map(|c| c.iter().enumerate().fold(0, |byte, (i, &bit)| byte | (u8::from(bit) << i)))
        .collect()
}

#[derive(Default)]
struct Node {
    children: BTreeMap<char, usize>,
    words: Vec<usize>,
}

/// `keep` の語だけを含むバイト列を作る。
pub fn build(source: &Source, classes: &Classes, keep: &[usize]) -> Vec<u8> {
    // 組が同じになった重複は、コストの低いものだけ残す
    let pair_of = |e: &Entry| {
        (
            classes.left[usize::from(e.left)],
            classes.right[usize::from(e.right)] << 1
                | u16::from(source.functional[usize::from(e.left)]),
        )
    };
    let mut words: BTreeMap<(&str, &str, (u16, u16)), i16> = BTreeMap::new();
    for &i in keep {
        let e = &source.entries[i];
        let cost = words.entry((&e.reading, &e.surface, pair_of(e))).or_insert(e.cost);
        *cost = e.cost.min(*cost);
    }
    let words: Vec<_> = words.into_iter().collect();

    let alphabet = numbering(words.iter().flat_map(|((r, _, _), _)| r.chars()));
    assert!(alphabet.len() <= 256, "読みの文字が 256 種類を超える");
    let letter = invert(&alphabet);
    let pairs = numbering(words.iter().map(|((_, _, p), _)| *p));
    let pair_code = invert(&pairs);
    let chars = numbering(words.iter().flat_map(|((r, s, _), _)| stem(r, s).0.chars()));
    let char_code = invert(&chars);

    let mut nodes = vec![Node::default()];
    for (i, ((reading, _, _), _)) in words.iter().enumerate() {
        let mut at = 0;
        for c in reading.chars() {
            let new = nodes.len();
            let next = *nodes[at].children.entry(c).or_insert(new);
            if next == new {
                nodes.push(Node::default());
            }
            at = next;
        }
        nodes[at].words.push(i);
    }

    let (mut louds, mut ends, mut labels) = (Vec::new(), Vec::new(), Vec::new());
    let (mut louds_index, mut ends_index) = (Vec::new(), Vec::new());
    let (mut list, mut list_index) = (Vec::new(), Vec::new());
    let (mut zeros, mut readings) = (0, 0);
    let mut queue = VecDeque::from([0]);
    while let Some(at) = queue.pop_front() {
        let node = &nodes[at];
        for (c, &child) in &node.children {
            louds.push(true);
            labels.push(letter[c] as u8);
            queue.push_back(child);
        }
        if zeros % SELECT_STEP == 0 {
            push_u24(&mut louds_index, louds.len());
        }
        zeros += 1;
        louds.push(false);

        if ends.len() % RANK_STEP == 0 {
            push_u24(&mut ends_index, readings);
        }
        ends.push(!node.words.is_empty());
        if node.words.is_empty() {
            continue;
        }
        if readings % WORDS_STEP == 0 {
            push_u24(&mut list_index, list.len());
        }
        readings += 1;
        let mut previous = None;
        for (n, &i) in node.words.iter().enumerate() {
            let ((reading, surface, pair), cost) = words[i];
            let last = n + 1 == node.words.len();
            push_word(&mut list, reading, surface, previous, last, &char_code);
            push_code(&mut list, pair_code[&pair], SHORT_PAIRS);
            list.push(quantize(cost));
            previous = Some(surface);
        }
    }

    let mut alphabet_bytes = Vec::new();
    alphabet.iter().for_each(|&c| push_u24(&mut alphabet_bytes, c as usize));
    let mut char_bytes = Vec::new();
    chars.iter().for_each(|&c| push_u24(&mut char_bytes, c as usize));
    let pair_bytes =
        pairs.iter().flat_map(|(l, r)| [l.to_le_bytes(), r.to_le_bytes()].concat()).collect();
    let mut matrix = (classes.matrix.lefts as u16).to_le_bytes().to_vec();
    matrix.extend(classes.matrix.costs.iter().map(|&c| quantize(c)));
    let unknown = classes.left[usize::from(source.unknown_id)];
    let unknown = [unknown.to_le_bytes(), source.unknown_cost.to_le_bytes()].concat();

    let sections: [Vec<u8>; SECTIONS] = [
        pack(&louds),
        louds_index,
        labels,
        pack(&ends),
        ends_index,
        alphabet_bytes,
        list,
        list_index,
        char_bytes,
        pair_bytes,
        matrix,
        unknown,
    ];
    let mut out = MAGIC.to_vec();
    let mut at = MAGIC.len() + 4 * (SECTIONS + 1);
    for s in &sections {
        out.extend_from_slice(&(at as u32).to_le_bytes());
        at += s.len();
    }
    out.extend_from_slice(&(at as u32).to_le_bytes());
    sections.iter().for_each(|s| out.extend_from_slice(s));
    out
}

/// 表記を、固有の部分と、読みの末尾と共通する文字数に分ける。
fn stem<'a>(reading: &str, surface: &'a str) -> (&'a str, usize) {
    if surface == reading || surface == to_katakana(reading) {
        return ("", 0);
    }
    let same = surface.chars().rev().zip(reading.chars().rev()).take_while(|(a, b)| a == b).count();
    let end = surface.char_indices().rev().nth(same.wrapping_sub(1)).map_or(surface.len(), |c| c.0);
    (&surface[..end], same)
}

/// 語の表記を書く。先頭の 1 バイトは最上位ビットが「この読みの最後の語」、残りが表記の持ち方。
///
/// - `0b000000kk`: 0 なら読みのまま、1 ならカタカナ、2 なら直前の語と同じ。
/// - `STEM | (固有の文字数 - 1) << 2 | 共通の文字数`: 短い表記。
/// - `LONG_STEM`: 続く 2 バイトが固有の文字数と共通の文字数。
fn push_word(
    out: &mut Vec<u8>,
    reading: &str,
    surface: &str,
    previous: Option<&str>,
    last: bool,
    char_code: &HashMap<char, usize>,
) {
    let last = if last { LAST } else { 0 };
    if previous == Some(surface) {
        return out.push(last | SAME_AS_PREVIOUS);
    }
    if surface == reading {
        return out.push(last | SAME_AS_READING);
    }
    let (own, same) = stem(reading, surface);
    if own.is_empty() && same == 0 {
        return out.push(last | KATAKANA);
    }
    let count = own.chars().count();
    if (1..=8).contains(&count) && same <= 3 {
        out.push(last | STEM | ((count - 1) << 2 | same) as u8);
    } else {
        out.push(last | LONG_STEM);
        out.push(u8::try_from(count).unwrap());
        out.push(u8::try_from(same).unwrap());
    }
    own.chars().for_each(|c| push_code(out, char_code[&c], SHORT_CHARS));
}

/// SD カードなどから読むときの 1 回の単位。
const BLOCK: usize = 512;

thread_local! {
    static TOUCHED: RefCell<[HashSet<usize>; 2]> = RefCell::default();
}

/// 前に呼んでから、このスレッドで読んだ 512 バイトのブロックの種類数。
/// `Words` のぶんと、連接コスト表を除く残り (索引など) のぶん。
pub fn take_touched_blocks() -> [usize; 2] {
    TOUCHED.take().map(|blocks| blocks.len())
}

/// [`build`] で作ったバイト列を直接引く辞書。
pub struct Image {
    bytes: Vec<u8>,
    /// `Word` が表記を借用で返す決まりなので、組み立てた文字列を解放せずに持ち続ける。評価用。
    surfaces: Mutex<HashSet<&'static str>>,
}

impl Image {
    pub fn new(bytes: Vec<u8>) -> Option<Self> {
        let image = Self { bytes, surfaces: Mutex::default() };
        let size = image.bytes.get(4 * (SECTIONS + 1)..4 * (SECTIONS + 2))?;
        (image.bytes.starts_with(MAGIC)
            && u32::from_le_bytes(size.try_into().ok()?) as usize == image.bytes.len())
        .then_some(image)
    }

    pub fn section(&self, section: Section) -> &[u8] {
        let at = |i: usize| {
            let p = 4 * (i + 1);
            u32::from_le_bytes(self.bytes[p..p + 4].try_into().unwrap()) as usize
        };
        &self.bytes[at(section as usize)..at(section as usize + 1)]
    }

    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    fn touch(&self, section: Section, from: usize, to: usize) {
        let start = section as usize * (1 << 32);
        let kind = usize::from(!matches!(section, Section::Words));
        TOUCHED.with_borrow_mut(|t| {
            t[kind].extend((from / BLOCK..=to / BLOCK).map(|block| start + block));
        });
    }

    pub fn matrix(&self) -> Matrix {
        let m = self.section(Section::Matrix);
        Matrix {
            lefts: usize::from(u16::from_le_bytes([m[0], m[1]])),
            costs: m[2..].iter().map(|&c| restore(c)).collect(),
        }
    }

    fn u24(&self, section: Section, i: usize) -> usize {
        self.touch(section, 3 * i, 3 * i + 2);
        let b = &self.section(section)[3 * i..3 * i + 3];
        usize::from(b[0]) | usize::from(b[1]) << 8 | usize::from(b[2]) << 16
    }

    fn character(&self, section: Section, i: usize) -> char {
        char::from_u32(self.u24(section, i) as u32).unwrap_or('〓')
    }

    /// 節 `node` の子が並び始めるビット位置。
    fn children(&self, node: usize) -> usize {
        if node == 0 {
            return 0;
        }
        let louds = self.section(Section::Louds);
        let mut left = (node - 1) % SELECT_STEP;
        let mut at = self.u24(Section::LoudsIndex, (node - 1) / SELECT_STEP);
        while left > 0 {
            at += 1;
            left -= usize::from(!bit(louds, at));
        }
        self.touch(Section::Louds, at / 8, at / 8);
        at + 1
    }

    fn child(&self, node: usize, label: u8) -> Option<usize> {
        let louds = self.section(Section::Louds);
        let labels = self.section(Section::Labels);
        let first = self.children(node);
        // 位置 first より前には 0 が node 個あり、残りの 1 がそこまでの子の数
        (first..).take_while(|&p| bit(louds, p)).map(|p| p - node + 1).find(|&child| {
            self.touch(Section::Labels, child - 1, child - 1);
            labels[child - 1] == label
        })
    }

    /// 節 `node` で終わる読みの通し番号。
    fn reading_number(&self, node: usize) -> Option<usize> {
        let ends = self.section(Section::Ends);
        self.touch(Section::Ends, node / 8, node / 8);
        bit(ends, node).then(|| {
            let block = node / RANK_STEP;
            self.u24(Section::EndsIndex, block)
                + (block * RANK_STEP..node).filter(|&i| bit(ends, i)).count()
        })
    }

    fn words(&self, number: usize, reading: &str, found: &mut dyn FnMut(Word<'static>)) {
        let list = self.section(Section::Words);
        let mut at = self.u24(Section::WordsIndex, number / WORDS_STEP);
        let mut next = || {
            self.touch(Section::Words, at, at);
            at += 1;
            list[at - 1]
        };
        let mut skip = number % WORDS_STEP;
        let mut surface = String::new();
        loop {
            let head = next();
            let kind = head & !LAST;
            let (count, same) = match kind {
                LONG_STEM => (usize::from(next()), usize::from(next())),
                k if k & STEM != 0 => (usize::from(k >> 2 & 7) + 1, usize::from(k & 3)),
                _ => (0, 0),
            };
            if kind >= STEM {
                surface.clear();
            }
            for _ in 0..count {
                let c = code(&mut next, SHORT_CHARS);
                surface.push(self.character(Section::Chars, c));
            }
            let pair = code(&mut next, SHORT_PAIRS);
            let cost = next();
            if skip == 0 {
                match kind {
                    SAME_AS_READING => surface = reading.to_string(),
                    KATAKANA => surface = to_katakana(reading),
                    SAME_AS_PREVIOUS => {}
                    _ => {
                        let from = reading.chars().count() - same;
                        surface.extend(reading.chars().skip(from));
                    }
                }
                let p = &self.section(Section::Pairs)[4 * pair..4 * pair + 4];
                let right = u16::from_le_bytes([p[2], p[3]]);
                found(Word {
                    surface: self.intern(&surface),
                    cost: restore(cost),
                    left_id: u16::from_le_bytes([p[0], p[1]]),
                    right_id: right >> 1,
                    functional: right & 1 != 0,
                });
            }
            if head & LAST != 0 {
                if skip == 0 {
                    return;
                }
                skip -= 1;
            }
        }
    }

    fn intern(&self, s: &str) -> &'static str {
        let mut surfaces = self.surfaces.lock().unwrap();
        if let Some(s) = surfaces.get(s) {
            return s;
        }
        let s: &'static str = Box::leak(s.into());
        surfaces.insert(s);
        s
    }
}

fn bit(bits: &[u8], i: usize) -> bool {
    bits[i / 8] >> (i % 8) & 1 != 0
}

fn code(next: &mut impl FnMut() -> u8, short: usize) -> usize {
    let head = usize::from(next());
    if head < short { head } else { short + ((head - short) << 8 | usize::from(next())) }
}

impl Dictionary for Image {
    fn common_prefixes<'d>(&'d self, input: &str, found: &mut dyn FnMut(usize, Word<'d>)) {
        let alphabet = self.section(Section::Alphabet).len() / 3;
        let mut node = 0;
        for (at, c) in input.char_indices() {
            let Some(label) = (0..alphabet).find(|&i| self.character(Section::Alphabet, i) == c)
            else {
                return;
            };
            let Some(child) = self.child(node, label as u8) else { return };
            node = child;
            if let Some(number) = self.reading_number(node) {
                let len = at + c.len_utf8();
                self.words(number, &input[..len], &mut |w| found(len, w));
            }
        }
    }

    fn connection_cost(&self, right_id: u16, left_id: u16) -> i16 {
        let m = self.section(Section::Matrix);
        let lefts = usize::from(u16::from_le_bytes([m[0], m[1]]));
        restore(m[2 + usize::from(right_id) * lefts + usize::from(left_id)])
    }

    fn unknown(&self) -> (u16, i16) {
        let u = self.section(Section::Unknown);
        (u16::from_le_bytes([u[0], u[1]]), i16::from_le_bytes([u[2], u[3]]))
    }
}
