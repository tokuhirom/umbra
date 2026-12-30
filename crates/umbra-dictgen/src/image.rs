//! [`umbra_ime::image`] の形式で辞書を書き出す。

use std::collections::{BTreeMap, HashMap, VecDeque};

use umbra_ime::image::{
    COST_SHIFT, HEADER_LEN, KATAKANA, LAST, LONG_STEM, MAGIC, RANK_STEP, SAME_AS_PREVIOUS,
    SAME_AS_READING, SECTIONS, SELECT_STEP, SHORT_CHARS, SHORT_PAIRS, STEM, WORDS_STEP,
};

use crate::classes::{Classes, shares};
use crate::source::{Entry, Matrix, Source};

fn quantize(cost: i16) -> u8 {
    ((i32::from(cost) + (1 << (COST_SHIFT - 1))) >> COST_SHIFT).clamp(0, 255) as u8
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
    // 先頭の 4 バイトは最後に決まる版の印
    let (mut list, mut list_index) = (vec![0; 4], Vec::new());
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
    let pair_bytes: Vec<u8> =
        pairs.iter().flat_map(|(l, r)| [l.to_le_bytes(), r.to_le_bytes()].concat()).collect();
    let mut matrix = (classes.matrix.lefts as u16).to_le_bytes().to_vec();
    matrix.extend(classes.matrix.costs.iter().map(|&c| quantize(c)));
    let unknown = classes.left[usize::from(source.unknown_id)];
    let unknown = [unknown.to_le_bytes(), source.unknown_cost.to_le_bytes()].concat();

    // 品詞の割合の対数を、単語コストと同じ尺度に直したもの
    let stored = Matrix {
        lefts: classes.matrix.lefts,
        costs: classes.matrix.costs.iter().map(|&c| i16::from(quantize(c)) << COST_SHIFT).collect(),
    };
    let rarity = shares(&stored)
        .1
        .iter()
        .flat_map(|p| ((-500.0 * p.max(1e-9).ln()) as i16).to_le_bytes())
        .collect();

    // 索引と語の本体の両方から決まる値 (FNV-1a)
    let stamp = [&labels, &list, &char_bytes, &pair_bytes]
        .into_iter()
        .flatten()
        .fold(0x811c_9dc5_u32, |h, &b| (h ^ u32::from(b)).wrapping_mul(0x0100_0193))
        .to_le_bytes();
    list[..4].copy_from_slice(&stamp);

    // umbra_ime::image::Section の順
    let sections: [Vec<u8>; SECTIONS] = [
        pack(&louds),
        louds_index,
        labels,
        pack(&ends),
        ends_index,
        alphabet_bytes,
        list_index,
        char_bytes,
        pair_bytes,
        rarity,
        matrix,
        unknown,
        stamp.to_vec(),
        list,
    ];
    let mut out = MAGIC.to_vec();
    let mut at = HEADER_LEN;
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

/// 語の先頭の 1 バイトと、表記の固有の部分を書く。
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
