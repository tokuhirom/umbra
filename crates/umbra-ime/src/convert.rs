//! 変換方式の境界 ([`Converter`]) と、最小コスト法。

use alloc::boxed::Box;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use crate::dict::{Dictionary, Word};
use crate::image::to_katakana;
use crate::personal::{Overlay, Personal, word_in};

/// 変換中の 1 文節。`candidates` は必ず 1 つ以上ある。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Segment {
    pub reading: String,
    /// 読みのうち、後ろの付属語を除いた部分のバイト長。付属語だけの文節では全体。
    pub stem: usize,
    pub candidates: Vec<String>,
    pub selected: usize,
    /// 区切りを直した文節か。
    pub resized: bool,
}

impl Segment {
    pub fn surface(&self) -> &str {
        &self.candidates[self.selected]
    }

    /// 変換器が最初に出した結果から、利用者が直したか。
    pub fn is_corrected(&self) -> bool {
        self.resized || self.selected != 0
    }

    /// かなの表記を「付属語を除いてカタカナ → 全体をカタカナ → ひらがな」の順に選ぶ。
    pub(crate) fn select_next_kana(&mut self) {
        let forms =
            [self.katakana(self.stem), self.katakana(self.reading.len()), self.reading.clone()];
        // 付属語がなければ最初の 2 つは同じなので、後ろから探して飛ばす
        let current = forms.iter().rposition(|f| f == self.surface());
        let next = current.map_or(0, |i| (i + 1) % forms.len());
        self.select(&forms[next]);
    }

    pub(crate) fn select_katakana(&mut self) {
        self.select(&self.katakana(self.reading.len()));
    }

    /// かなの表記は必ず候補にある。
    fn select(&mut self, surface: &str) {
        self.selected = self.candidates.iter().position(|c| c == surface).unwrap_or(self.selected);
    }

    /// 先頭から `len` バイトをカタカナにした表記。
    fn katakana(&self, len: usize) -> String {
        katakana(&self.reading, len)
    }
}

/// かな漢字変換の方式。状態機械はこのトレイトだけに依存する。
pub trait Converter {
    /// 読みを文節に区切って変換する。`reading` が空なら空を返し、
    /// それ以外では各文節の読みをつなぐと `reading` に一致すること。
    fn convert(&self, reading: &str, personal: &Personal) -> Vec<Segment>;

    /// 区切りを変えずに、読み全体を 1 文節として変換する (文節伸縮で使う)。
    fn convert_as_one(&self, reading: &str, personal: &Personal) -> Segment;

    /// 選んだ表記のもとになった語の (読み, 表記)。覚える価値のない語なら `None`。
    fn word_in(&self, segment: &Segment, personal: &Personal) -> Option<(String, String)>;
}

/// 動かしたまま方式を切り替えられるようにする。
impl<C: Converter + ?Sized> Converter for Box<C> {
    fn convert(&self, reading: &str, personal: &Personal) -> Vec<Segment> {
        (**self).convert(reading, personal)
    }

    fn convert_as_one(&self, reading: &str, personal: &Personal) -> Segment {
        (**self).convert_as_one(reading, personal)
    }

    fn word_in(&self, segment: &Segment, personal: &Personal) -> Option<(String, String)> {
        (**self).word_in(segment, personal)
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
    fn convert(&self, reading: &str, personal: &Personal) -> Vec<Segment> {
        let dict = Overlay { dict: &self.dict, personal };
        let words = Lattice::new(&dict, reading, self.open_margin).best_path();
        let mut segments = Vec::new();
        let mut first = 0;
        for i in 1..=words.len() {
            let joins = words.get(i).is_some_and(|w| {
                // 連続する未知語は 1 つの文節にまとめる
                w.functional || (w.unknown && words[i - 1].unknown)
            });
            if !joins {
                segments.push(segment(&dict, reading, &words[first..i]));
                first = i;
            }
        }
        segments
    }

    fn convert_as_one(&self, reading: &str, personal: &Personal) -> Segment {
        let dict = Overlay { dict: &self.dict, personal };
        let words = Lattice::new(&dict, reading, self.open_margin).best_path();
        segment(&dict, reading, &words)
    }

    fn word_in(&self, segment: &Segment, personal: &Personal) -> Option<(String, String)> {
        let dict = Overlay { dict: &self.dict, personal };
        word_in(&dict, segment)
    }
}

fn segment<D: Dictionary>(dict: &D, input: &str, words: &[PathWord]) -> Segment {
    let (Some(first), Some(last)) = (words.first(), words.last()) else {
        return build_segment(dict, "", 0, [String::new()]);
    };
    let stem = words.iter().rfind(|w| !w.functional).map_or(0, |w| w.end() - first.start);
    // 開いた表記を先頭に、開く前の表記を次に出す
    let opened = words.iter().map(|w| if w.doubtful { w.reading } else { &w.surface });
    let best = [opened.collect(), words.iter().map(|w| w.surface.as_str()).collect()];
    build_segment(dict, &input[first.start..last.end()], stem, best)
}

struct PathWord<'a> {
    start: usize,
    reading: &'a str,
    surface: String,
    functional: bool,
    unknown: bool,
    doubtful: bool,
}

impl PathWord<'_> {
    fn end(&self) -> usize {
        self.start + self.reading.len()
    }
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

/// ノードを何個ずつまとめて確保するか。1 本の `Vec` だと、伸びるときに新旧の領域が同時に要る。
const CHUNK: usize = 64;

struct Lattice<'a, D> {
    dict: &'a D,
    input: &'a str,
    chunks: Vec<Vec<Node>>,
    /// 要らなくなって使い回せるノード。`next_ending` でつながる。
    free: u32,
    /// 位置ごとの、そこで終わる最後のノード。
    ending: Vec<u32>,
    open_margin: i32,
}

impl<'a, D: Dictionary> Lattice<'a, D> {
    fn new(dict: &'a D, input: &'a str, open_margin: i32) -> Self {
        let ending = alloc::vec![NONE; input.len() + 1];
        let mut lattice = Self { dict, input, chunks: Vec::new(), free: NONE, ending, open_margin };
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

    /// 語を加える。終わりの位置と右文脈 ID が同じ語どうしは、この先のコストも同じになる。
    /// 最小のものより `open_margin` 以上高い語は、最良の経路にも、開くかどうかにも影響しないので捨てる。
    fn add(&mut self, start: usize, end: usize, id: u32, word: Word) {
        let (prev, before) = self.best_ending_at(start, word.left_id);
        let total = before + i32::from(word.cost);
        let mut newer = NONE;
        let mut i = self.ending[end];
        while let Some(old) = self.node(i) {
            let next = old.next_ending;
            if old.right_id == word.right_id && total - old.total >= self.open_margin {
                return;
            }
            // `end` から始まる語はまだないので、外しても参照は壊れない
            if old.right_id == word.right_id && old.total - total >= self.open_margin {
                match self.node_mut(newer) {
                    Some(n) => n.next_ending = next,
                    None => self.ending[end] = next,
                }
                let free = self.free;
                self.node_mut(i).unwrap().next_ending = free;
                self.free = i;
            } else {
                newer = i;
            }
            i = next;
        }
        let node = Node {
            word: id,
            start: start as u32,
            end: end as u32,
            total,
            prev,
            next_ending: self.ending[end],
            left_id: word.left_id,
            right_id: word.right_id,
            cost: word.cost,
            functional: word.functional,
        };
        self.ending[end] = self.store(node);
    }

    fn store(&mut self, node: Node) -> u32 {
        let slot = self.free;
        if let Some(old) = self.node_mut(slot) {
            let next = old.next_ending;
            *old = node;
            self.free = next;
            return slot;
        }
        if self.chunks.last().is_none_or(|c| c.len() == CHUNK) {
            self.chunks.push(Vec::with_capacity(CHUNK));
        }
        let last = self.chunks.len() - 1;
        self.chunks[last].push(node);
        (last * CHUNK + self.chunks[last].len() - 1) as u32
    }

    fn node(&self, i: u32) -> Option<&Node> {
        self.chunks.get(i as usize / CHUNK)?.get(i as usize % CHUNK)
    }

    fn node_mut(&mut self, i: u32) -> Option<&mut Node> {
        self.chunks.get_mut(i as usize / CHUNK)?.get_mut(i as usize % CHUNK)
    }

    /// `at` で終わる語を、新しい順に番号と一緒に返す。
    fn ending_at(&self, at: usize) -> impl Iterator<Item = (u32, &Node)> {
        let with_index = |i| self.node(i).map(|n| (i, n));
        core::iter::successors(with_index(self.ending[at]), move |(_, n)| with_index(n.next_ending))
    }

    /// `at` で終わる語のうち、`left_id` の語をつなぐと最も安いもの。
    /// 未知語が全位置を埋めるので、文頭以外では必ず見つかる。
    fn best_ending_at(&self, at: usize, left_id: u16) -> (u32, i32) {
        let mut best = (NONE, i32::MAX);
        for (i, node) in self.ending_at(at) {
            let cost = node.total + i32::from(self.dict.connection_cost(node.right_id, left_id));
            if cost <= best.1 {
                best = (i, cost);
            }
        }
        if best.0 == NONE {
            best.1 = self.dict.connection_cost(D::BOUNDARY_ID, left_id).into();
        }
        best
    }

    fn best_path(&self) -> Vec<PathWord<'a>> {
        let (mut at, best) = self.best_ending_at(self.input.len(), D::BOUNDARY_ID);
        let through = if self.open_margin > 0 { self.totals_through() } else { Vec::new() };
        let mut path = Vec::new();
        while let Some(node) = self.node(at) {
            let reading = self.reading(node);
            let surface = self.surface(node);
            let doubtful = surface != reading
                && !through.is_empty()
                && (node.start as usize + 1..self.ending.len())
                    .flat_map(|end| self.ending_at(end))
                    .any(|(i, other)| {
                        other.start < node.end
                            && through[i as usize].saturating_sub(best) < self.open_margin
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
        let len = self.chunks.iter().map(Vec::len).sum();
        let link = |a: &Node, left_id| i32::from(self.dict.connection_cost(a.right_id, left_id));
        // 後ろから順に、その語の後ろから文末までの最小コストを求め、前からのコストを足す
        let mut through = alloc::vec![i32::MAX; len];
        for end in (1..self.ending.len()).rev() {
            for (i, node) in self.ending_at(end) {
                let after = &mut through[i as usize];
                if end == self.input.len() {
                    *after = link(node, D::BOUNDARY_ID);
                }
                if *after == i32::MAX {
                    // 続く語がすべて捨てられた。この語を通る経路は `open_margin` 以上高い
                    continue;
                }
                let from_here = i32::from(node.cost) + *after;
                *after += node.total;
                for (j, prev) in self.ending_at(node.start as usize) {
                    let after = &mut through[j as usize];
                    *after = (*after).min(link(prev, node.left_id) + from_here);
                }
            }
        }
        through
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

/// 先頭から `len` バイトをカタカナにし、残りはそのまま足す。
fn katakana(reading: &str, len: usize) -> String {
    let (stem, rest) = reading.split_at(len);
    stem.chars().map(to_katakana).chain(rest.chars()).collect()
}

/// `best` を先頭に、辞書の候補とかなを並べる。`stem` は付属語を除いた長さ (0 なら付属語だけ)。
pub(crate) fn build_segment<D: Dictionary>(
    dict: &D,
    reading: &str,
    stem: usize,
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
    // 学習で 1 位にならなかった語も、次の候補で選べるようにする
    let mut learned = Vec::new();
    dict.learned_prefixes(reading, &mut |len, surface| {
        if functional[len] {
            learned.push([surface, &reading[len..]].concat());
        }
    });

    let words = found.into_iter().map(|(_, len, id)| {
        let mut surface = String::new();
        dict.push_surface(id, &reading[..len], &mut surface);
        surface + &reading[len..]
    });
    let stem = if stem == 0 { reading.len() } else { stem };
    let kana = [reading.to_string(), katakana(reading, stem), katakana(reading, reading.len())];
    let mut candidates = Vec::new();
    for c in best.into_iter().chain(learned).chain(words).chain(kana) {
        if !candidates.contains(&c) {
            candidates.push(c);
        }
    }
    Segment { reading: reading.to_string(), stem, candidates, selected: 0, resized: false }
}

/// 位置ごとに、そこから最後までを付属語だけで埋められるか (最後の位置は真)。
pub(crate) fn functional_suffixes<D: Dictionary>(dict: &D, text: &str) -> Vec<bool> {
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
