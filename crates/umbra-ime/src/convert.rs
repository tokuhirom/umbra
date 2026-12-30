//! 変換方式の境界 ([`Converter`]) と、その最初の実装である最小コスト法。
//!
//! Phase 1 の [`LatticeConverter`] は変換のたびにラティスを作り直す。インクリメンタル更新は
//! 実辞書を載せて計測してから入れる。

use alloc::string::{String, ToString};
use alloc::vec::Vec;

use crate::dict::Dictionary;

/// 変換中の 1 文節。`candidates` は必ず 1 つ以上ある。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Segment {
    pub reading: String,
    pub candidates: Vec<String>,
    pub selected: usize,
}

impl Segment {
    pub fn surface(&self) -> &str {
        &self.candidates[self.selected]
    }
}

/// かな漢字変換の方式。状態機械はこのトレイトだけに依存する。
pub trait Converter {
    /// 読みを文節に区切って変換する。`reading` が空なら空を返し、
    /// それ以外では各文節の読みをつなぐと `reading` に一致すること。
    fn convert(&self, reading: &str) -> Vec<Segment>;

    /// 区切りを変えずに、読み全体を 1 文節として変換する (文節伸縮で使う)。
    fn convert_as_one(&self, reading: &str) -> Segment;
}

/// 単語コストと連接コストの和が最小になる経路を選ぶ方式。
#[derive(Debug, Clone, Copy, Default)]
pub struct LatticeConverter<D> {
    dict: D,
}

impl<D: Dictionary> LatticeConverter<D> {
    pub fn new(dict: D) -> Self {
        Self { dict }
    }
}

impl<D: Dictionary> Converter for LatticeConverter<D> {
    fn convert(&self, reading: &str) -> Vec<Segment> {
        let nodes = best_path(&self.dict, reading);
        let mut segments = Vec::new();
        let mut first = 0;
        for i in 1..=nodes.len() {
            let joins = nodes.get(i).is_some_and(|n| {
                // 連続する未知語は 1 つの文節にまとめる
                n.functional || (n.unknown && nodes[i - 1].unknown)
            });
            if !joins {
                let span = &nodes[first..i];
                let reading = &reading[span[0].start..span[span.len() - 1].end];
                segments.push(build_segment(&self.dict, reading, join(span)));
                first = i;
            }
        }
        segments
    }

    fn convert_as_one(&self, reading: &str) -> Segment {
        build_segment(&self.dict, reading, join(&best_path(&self.dict, reading)))
    }
}

struct Node<'a> {
    start: usize,
    end: usize,
    surface: &'a str,
    right_id: u16,
    functional: bool,
    unknown: bool,
    cost: i32,
    prev: Option<usize>,
}

fn join(nodes: &[Node]) -> String {
    nodes.iter().map(|n| n.surface).collect()
}

fn best_path<'a, D: Dictionary>(dict: &'a D, reading: &'a str) -> Vec<Node<'a>> {
    let mut nodes: Vec<Node> = Vec::new();
    let mut ending_at: Vec<Vec<usize>> = (0..=reading.len()).map(|_| Vec::new()).collect();

    // (直前のノード, 累積コスト)。未知語が全位置を埋めるので必ず見つかる。
    let best_prev = |nodes: &[Node], ends: &[usize], left_id: u16| {
        ends.iter()
            .map(|&p| {
                let cost = dict.connection_cost(nodes[p].right_id, left_id);
                (Some(p), nodes[p].cost + i32::from(cost))
            })
            .min_by_key(|&(_, cost)| cost)
            .unwrap_or_else(|| (None, i32::from(dict.connection_cost(D::BOUNDARY_ID, left_id))))
    };

    for (start, c) in reading.char_indices() {
        let rest = &reading[start..];
        let mut add = |end: usize, surface, left_id, right_id, cost: i16, functional, unknown| {
            let (prev, before) = best_prev(&nodes, &ending_at[start], left_id);
            ending_at[end].push(nodes.len());
            nodes.push(Node {
                start,
                end,
                surface,
                right_id,
                functional,
                unknown,
                cost: before + i32::from(cost),
                prev,
            });
        };
        dict.common_prefixes(rest, &mut |len, w| {
            add(start + len, w.surface, w.left_id, w.right_id, w.cost, w.functional, false);
        });
        let (id, cost) = dict.unknown();
        add(start + c.len_utf8(), &rest[..c.len_utf8()], id, id, cost, false, true);
    }

    let (mut at, _) = best_prev(&nodes, &ending_at[reading.len()], D::BOUNDARY_ID);
    let mut on_path = Vec::new();
    while let Some(i) = at {
        on_path.push(i);
        at = nodes[i].prev;
    }
    // on_path は末尾から先頭への降順なので、昇順に走査しながら後ろから取り出せる
    let mut path = Vec::with_capacity(on_path.len());
    for (i, node) in nodes.into_iter().enumerate() {
        if on_path.last() == Some(&i) {
            on_path.pop();
            path.push(node);
        }
    }
    path
}

fn build_segment<D: Dictionary>(dict: &D, reading: &str, best: String) -> Segment {
    let mut found: Vec<(i16, String)> = Vec::new();
    dict.common_prefixes(reading, &mut |len, w| {
        let suffix = &reading[len..];
        if is_functional_chain(dict, suffix) {
            found.push((w.cost, [w.surface, suffix].concat()));
        }
    });
    found.sort_by_key(|&(cost, _)| cost);

    let mut candidates = Vec::new();
    let kana = [reading.to_string(), to_katakana(reading)];
    for c in core::iter::once(best).chain(found.into_iter().map(|(_, s)| s)).chain(kana) {
        if !candidates.contains(&c) {
            candidates.push(c);
        }
    }
    Segment { reading: reading.to_string(), candidates, selected: 0 }
}

/// `text` が付属語だけで構成できるか (空文字列は真)。
fn is_functional_chain<D: Dictionary>(dict: &D, text: &str) -> bool {
    let mut reachable: Vec<bool> = (0..=text.len()).map(|i| i == 0).collect();
    for i in 0..text.len() {
        if reachable[i] {
            dict.common_prefixes(&text[i..], &mut |len, w| {
                if w.functional {
                    reachable[i + len] = true;
                }
            });
        }
    }
    reachable[text.len()]
}

fn to_katakana(s: &str) -> String {
    s.chars()
        .map(|c| match c {
            'ぁ'..='ゖ' => char::from_u32(c as u32 + 0x60).unwrap_or(c),
            _ => c,
        })
        .collect()
}
