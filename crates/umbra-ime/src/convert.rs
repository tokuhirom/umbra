//! 変換方式の境界 ([`Converter`]) と、最小コスト法。

use alloc::boxed::Box;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use crate::dict::{Dictionary, Word};
use crate::image::to_katakana;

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

/// 動かしたまま方式を切り替えられるようにする。
impl<C: Converter + ?Sized> Converter for Box<C> {
    fn convert(&self, reading: &str) -> Vec<Segment> {
        (**self).convert(reading)
    }

    fn convert_as_one(&self, reading: &str) -> Segment {
        (**self).convert_as_one(reading)
    }
}

/// 単語コストと連接コストの和が最小になる経路を選ぶ方式。
///
/// 変換のたびにラティスを作り直す。
#[derive(Debug, Clone, Copy, Default)]
pub struct LatticeConverter<D> {
    dict: D,
    open_margin: i32,
}

impl<D: Dictionary> LatticeConverter<D> {
    pub fn new(dict: D) -> Self {
        Self { dict, open_margin: 0 }
    }

    /// 自信のない語をひらがなに開く。語ごとに「その語を使わない最良の経路」とのコスト差を求め、
    /// `margin` より小さければ読みのまま残す。0 なら開かない。
    pub fn with_open_margin(self, margin: i32) -> Self {
        Self { open_margin: margin, ..self }
    }
}

impl<D: Dictionary> Converter for LatticeConverter<D> {
    fn convert(&self, reading: &str) -> Vec<Segment> {
        let words =
            Lattice::new(&self.dict, reading, self.open_margin > 0).best_path(self.open_margin);
        let mut segments = Vec::new();
        let mut first = 0;
        for i in 1..=words.len() {
            let joins = words.get(i).is_some_and(|w| {
                // 連続する未知語は 1 つの文節にまとめる
                w.functional || (w.unknown && words[i - 1].unknown)
            });
            if !joins {
                segments.push(self.segment(reading, &words[first..i]));
                first = i;
            }
        }
        segments
    }

    fn convert_as_one(&self, reading: &str) -> Segment {
        let words =
            Lattice::new(&self.dict, reading, self.open_margin > 0).best_path(self.open_margin);
        self.segment(reading, &words)
    }
}

impl<D: Dictionary> LatticeConverter<D> {
    fn segment(&self, input: &str, words: &[PathWord]) -> Segment {
        let (Some(first), Some(last)) = (words.first(), words.last()) else {
            return build_segment(&self.dict, "", [String::new()]);
        };
        // 開いた表記を先頭に、開く前の表記を次に出す
        let opened = words.iter().map(|w| if w.doubtful { w.reading } else { &w.surface });
        let best = [opened.collect(), words.iter().map(|w| w.surface.as_str()).collect()];
        build_segment(&self.dict, &input[first.start..last.start + last.reading.len()], best)
    }
}

struct PathWord<'a> {
    start: usize,
    reading: &'a str,
    surface: String,
    functional: bool,
    unknown: bool,
    doubtful: bool,
}

const NONE: u32 = u32::MAX;

// 変換中の RAM の大半を占めるので、大きくなったら気付けるようにする
const _: () = assert!(size_of::<Node>() == 32);

struct Node {
    /// 辞書の中での番号。[`NONE`] は辞書にない 1 文字。
    word: u32,
    start: u32,
    end: u32,
    /// 文頭からこの語までの最小コスト。
    total: i32,
    prev: u32,
    /// 同じ位置で終わる、1 つ前に足したノード。
    next_ending: u32,
    left_id: u16,
    right_id: u16,
    cost: i16,
    functional: bool,
}

/// `keep_all` なら、ノードは開始位置の順に並ぶ。
struct Lattice<'a, D> {
    dict: &'a D,
    input: &'a str,
    nodes: Vec<Node>,
    /// 位置ごとの、そこで終わる最後のノード。
    ending: Vec<u32>,
    keep_all: bool,
}

impl<'a, D: Dictionary> Lattice<'a, D> {
    /// `keep_all` が偽なら、終わりの位置と右文脈 ID が同じ語は、最小コストのものだけ残す。
    /// 最良の経路は変わらず、ノードが減る。
    fn new(dict: &'a D, input: &'a str, keep_all: bool) -> Self {
        let ending = alloc::vec![NONE; input.len() + 1];
        let mut lattice = Self { dict, input, nodes: Vec::new(), ending, keep_all };
        for (start, c) in input.char_indices() {
            dict.common_prefixes(&input[start..], &mut |len, w| {
                lattice.add(start, start + len, w.id, w);
            });
            let (id, cost) = dict.unknown();
            let word = Word { id: 0, cost, left_id: id, right_id: id, functional: false };
            lattice.add(start, start + c.len_utf8(), NONE, word);
        }
        lattice
    }

    fn add(&mut self, start: usize, end: usize, id: u32, word: Word) {
        let (prev, before) = self.best_ending_at(start, word.left_id);
        let mut node = Node {
            word: id,
            start: start as u32,
            end: end as u32,
            total: before + i32::from(word.cost),
            prev,
            next_ending: self.ending[end],
            left_id: word.left_id,
            right_id: word.right_id,
            cost: word.cost,
            functional: word.functional,
        };
        let slot = if self.keep_all { None } else { self.unlink_costlier(end, &node) };
        match slot {
            Some(Err(())) => {}
            // `end` から始まる語はまだないので、置き換えても参照は壊れない
            Some(Ok(slot)) => {
                node.next_ending = self.ending[end];
                self.nodes[slot as usize] = node;
                self.ending[end] = slot;
            }
            None => {
                self.nodes.push(node);
                self.ending[end] = self.nodes.len() as u32 - 1;
            }
        }
    }

    /// `end` で終わる語に `node` と同じ右文脈 ID のものがあるとき、`node` より高ければ一覧から外して
    /// その番号を返す。`node` 以下なら `Err` で、`node` のほうが要らない。
    fn unlink_costlier(&mut self, end: usize, node: &Node) -> Option<Result<u32, ()>> {
        let mut newer = NONE;
        let mut i = self.ending[end];
        while let Some(old) = self.nodes.get(i as usize) {
            let next = old.next_ending;
            if old.right_id == node.right_id {
                if old.total <= node.total {
                    return Some(Err(()));
                }
                match self.nodes.get_mut(newer as usize) {
                    Some(n) => n.next_ending = next,
                    None => self.ending[end] = next,
                }
                return Some(Ok(i));
            }
            (newer, i) = (i, next);
        }
        None
    }

    /// `at` で終わる語のうち、`left_id` の語をつなぐと最も安いもの。
    /// 未知語が全位置を埋めるので、文頭以外では必ず見つかる。
    fn best_ending_at(&self, at: usize, left_id: u16) -> (u32, i32) {
        let mut best = (NONE, i32::MAX);
        let mut i = self.ending[at];
        while let Some(node) = self.nodes.get(i as usize) {
            let cost = node.total + i32::from(self.dict.connection_cost(node.right_id, left_id));
            if cost <= best.1 {
                best = (i, cost);
            }
            i = node.next_ending;
        }
        if best.0 == NONE {
            best.1 = self.dict.connection_cost(D::BOUNDARY_ID, left_id).into();
        }
        best
    }

    fn best_path(&self, open_margin: i32) -> Vec<PathWord<'a>> {
        let (mut at, best) = self.best_ending_at(self.input.len(), D::BOUNDARY_ID);
        let through = if open_margin > 0 { self.totals_through() } else { Vec::new() };
        let mut path = Vec::new();
        while let Some(node) = self.nodes.get(at as usize) {
            let reading = self.reading(node);
            let surface = self.surface(node);
            let doubtful = surface != reading
                && through.iter().zip(&self.nodes).any(|(&total, other)| {
                    total - best < open_margin
                        && other.start < node.end
                        && node.start < other.end
                        && !self.same_text(node, &surface, other)
                });
            path.push(PathWord {
                start: node.start as usize,
                reading,
                surface,
                functional: node.functional,
                unknown: node.word == NONE,
                doubtful,
            });
            at = node.prev;
        }
        path.reverse();
        path
    }

    /// 語ごとの、その語を通る経路の最小コスト。
    fn totals_through(&self) -> Vec<i32> {
        // 後ろから順に、その語の後ろから文末までの最小コストを求める
        let mut after = alloc::vec![0; self.nodes.len()];
        for (i, node) in self.nodes.iter().enumerate().rev() {
            let link = |left_id| i32::from(self.dict.connection_cost(node.right_id, left_id));
            let from = self.nodes.partition_point(|n| n.start < node.end);
            after[i] = self.nodes[from..]
                .iter()
                .zip(&after[from..])
                .take_while(|(next, _)| next.start == node.end)
                .map(|(next, after)| link(next.left_id) + i32::from(next.cost) + after)
                .min()
                .unwrap_or_else(|| link(D::BOUNDARY_ID));
        }
        after.iter().zip(&self.nodes).map(|(after, node)| after + node.total).collect()
    }

    /// 区切りが違うだけで、同じ表記になる語どうしか。
    fn same_text(&self, a: &Node, a_surface: &str, b: &Node) -> bool {
        let inside = a.start <= b.start && b.end <= a.end;
        let outside = b.start <= a.start && a.end <= b.end;
        (inside || outside) && {
            let b_surface = self.surface(b);
            inside && a_surface.contains(&b_surface) || outside && b_surface.contains(a_surface)
        }
    }

    fn reading(&self, node: &Node) -> &'a str {
        &self.input[node.start as usize..node.end as usize]
    }

    fn surface(&self, node: &Node) -> String {
        let reading = self.reading(node);
        let mut out = String::new();
        match node.word {
            NONE => out.push_str(reading),
            id => self.dict.push_surface(id, reading, &mut out),
        }
        out
    }
}

/// `best` を先頭に、辞書の候補とかなを並べる。
pub(crate) fn build_segment<D: Dictionary>(
    dict: &D,
    reading: &str,
    best: impl IntoIterator<Item = String>,
) -> Segment {
    let functional = functional_suffixes(dict, reading);
    let mut found: Vec<(i16, usize, u32)> = Vec::new();
    dict.common_prefixes(reading, &mut |len, w| {
        if functional[len] {
            found.push((w.cost, len, w.id));
        }
    });
    found.sort_by_key(|&(cost, ..)| cost);

    let words = found.into_iter().map(|(_, len, id)| {
        let mut surface = String::new();
        dict.push_surface(id, &reading[..len], &mut surface);
        surface + &reading[len..]
    });
    let kana = [reading.to_string(), reading.chars().map(to_katakana).collect()];
    let mut candidates = Vec::new();
    for c in best.into_iter().chain(words).chain(kana) {
        if !candidates.contains(&c) {
            candidates.push(c);
        }
    }
    Segment { reading: reading.to_string(), candidates, selected: 0 }
}

/// 位置ごとに、そこから最後までを付属語だけで埋められるか (最後の位置は真)。
fn functional_suffixes<D: Dictionary>(dict: &D, text: &str) -> Vec<bool> {
    let mut reachable = alloc::vec![false; text.len() + 1];
    reachable[text.len()] = true;
    for (i, _) in text.char_indices().rev() {
        let mut found = false;
        dict.common_prefixes(&text[i..], &mut |len, w| {
            found |= w.functional && reachable[i + len];
        });
        reachable[i] = found;
    }
    reachable
}
