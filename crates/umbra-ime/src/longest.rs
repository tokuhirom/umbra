//! N 文節最長一致法。

use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;

use crate::convert::{Converter, Segment, build_segment};
use crate::dict::Dictionary;
use crate::personal::{Overlay, Personal, word_in};

/// これより連接コストが高い組は、つながらないとみなす。
const CONNECTABLE: i16 = 4500;
/// つながらない組を無理につなぐことの重さ。
const BROKEN_COST: i32 = 12000;

/// N 文節の長さの合計が最大になる区切りを選び、先頭の 1 文節を確定して進む方式。
///
/// 連接コストは、つながるかどうかにしか使わない。
#[derive(Debug, Clone, Copy)]
pub struct LongestMatchConverter<D> {
    dict: D,
    segments: usize,
}

impl<D: Dictionary> LongestMatchConverter<D> {
    /// `segments` は先読みする文節の数。0 なら 1 とみなす。
    pub fn new(dict: D, segments: usize) -> Self {
        Self { dict, segments: segments.max(1) }
    }
}

impl<D: Dictionary> Converter for LongestMatchConverter<D> {
    fn convert(&self, reading: &str, personal: &Personal) -> Vec<Segment> {
        let dict = Overlay { dict: &self.dict, personal };
        let mut search =
            Search { dict: &dict, input: reading, heads: BTreeMap::new(), memo: BTreeMap::new() };
        let (mut at, mut right_id) = (0, D::BOUNDARY_ID);
        let mut segments = Vec::new();
        while let Some(first) = search.best(self.segments, at, right_id).first {
            let first = search.heads[&at][first].clone();
            let stem = first.stem_end - at;
            segments.push(build_segment(&dict, &reading[at..first.end], stem, [first.surface]));
            (at, right_id) = (first.end, first.right_id);
        }
        segments
    }

    fn convert_as_one(&self, reading: &str, personal: &Personal) -> Segment {
        let segments = self.convert(reading, personal);
        let best = segments.iter().map(Segment::surface).collect();
        let suffix = segments.last().map_or(0, |s| s.reading.len() - s.stem);
        let dict = Overlay { dict: &self.dict, personal };
        build_segment(&dict, reading, reading.len() - suffix, [best])
    }

    fn word_in(&self, segment: &Segment, personal: &Personal) -> Option<(String, String)> {
        let dict = Overlay { dict: &self.dict, personal };
        word_in(&dict, segment)
    }
}

/// 自立語 1 つと、それに続く付属語の並び。
#[derive(Debug, Clone)]
struct Bunsetsu {
    /// 自立語の終わり。
    stem_end: usize,
    end: usize,
    left_id: u16,
    right_id: u16,
    surface: String,
    cost: i32,
}

/// 前後のつながり方が同じなら、安いほうだけ残す。
fn add(list: &mut Vec<Bunsetsu>, new: Bunsetsu) {
    let key = |b: &Bunsetsu| (b.end, b.left_id, b.right_id);
    match list.iter_mut().find(|b| key(b) == key(&new)) {
        Some(b) if b.cost <= new.cost => {}
        Some(b) => *b = new,
        None => list.push(new),
    }
}

#[derive(Debug, Clone, Copy)]
struct Reach {
    end: usize,
    cost: i32,
    /// 最初の文節の、`heads` の中での番号。
    first: Option<usize>,
}

struct Search<'a, D> {
    dict: &'a D,
    input: &'a str,
    /// 位置ごとの、そこから始まる文節の候補。
    heads: BTreeMap<usize, Vec<Bunsetsu>>,
    /// (残りの文節数, 位置, 直前の右文脈 ID) ごとの結果。
    memo: BTreeMap<(usize, usize, u16), Reach>,
}

impl<D: Dictionary> Search<'_, D> {
    /// `at` から最大 `n` 文節で届く最も遠い位置。同じなら、つながらない組とコストの少ないほう。
    fn best(&mut self, n: usize, at: usize, right_id: u16) -> Reach {
        if n == 0 || at == self.input.len() {
            return Reach { end: at, cost: 0, first: None };
        }
        if let Some(&reach) = self.memo.get(&(n, at, right_id)) {
            return reach;
        }
        if !self.heads.contains_key(&at) {
            let list = self.bunsetsu(at);
            self.heads.insert(at, list);
        }
        let mut best = Reach { end: 0, cost: 0, first: None };
        for i in 0..self.heads[&at].len() {
            let Bunsetsu { end, left_id, right_id: next, cost, .. } = self.heads[&at][i];
            let rest = self.best(n - 1, end, next);
            let broken = if self.connectable(right_id, left_id) { 0 } else { BROKEN_COST };
            let cost = cost + rest.cost + broken;
            if best.first.is_none()
                || rest.end > best.end
                || rest.end == best.end && cost < best.cost
            {
                best = Reach { end: rest.end, cost, first: Some(i) };
            }
        }
        self.memo.insert((n, at, right_id), best);
        best
    }

    fn connectable(&self, right_id: u16, left_id: u16) -> bool {
        self.dict.connection_cost(right_id, left_id) < CONNECTABLE
    }

    /// 品詞の違う語どうしを比べられるコスト。
    fn cost(&self, cost: i16, left_id: u16) -> i32 {
        (i32::from(cost) + i32::from(self.dict.rarity(left_id))) / 2
    }

    fn bunsetsu(&self, start: usize) -> Vec<Bunsetsu> {
        let (dict, input) = (self.dict, self.input);
        let (mut list, mut functional) = (Vec::new(), Vec::new());
        dict.common_prefixes(&input[start..], &mut |len, w| {
            let end = start + len;
            let mut surface = String::new();
            dict.push_surface(w.id, &input[start..end], &mut surface);
            let cost = self.cost(w.cost, w.left_id);
            let (left_id, right_id) = (w.left_id, w.right_id);
            let new = Bunsetsu { stem_end: end, end, left_id, right_id, surface, cost };
            if w.functional { functional.push(new) } else { add(&mut list, new) }
        });
        // 付属語から始まるのは、自立語が 1 つも見つからないときだけ
        if list.is_empty() {
            functional.into_iter().for_each(|b| add(&mut list, b));
        }
        if list.is_empty() {
            let (id, cost) = dict.unknown();
            list.extend(input[start..].chars().next().map(|c| Bunsetsu {
                stem_end: start + c.len_utf8(),
                end: start + c.len_utf8(),
                left_id: id,
                right_id: id,
                surface: c.into(),
                cost: self.cost(cost, id),
            }));
        }
        // 付属語は後ろの位置にしか足されないので、位置の順にたどれば 1 回で済む
        for at in start + 1..input.len() {
            let heads: Vec<Bunsetsu> = list.iter().filter(|b| b.end == at).cloned().collect();
            if heads.is_empty() {
                continue;
            }
            dict.common_prefixes(&input[at..], &mut |len, w| {
                for b in heads.iter().filter(|_| w.functional) {
                    if self.connectable(b.right_id, w.left_id) {
                        let end = at + len;
                        let mut surface = b.surface.clone();
                        dict.push_surface(w.id, &input[at..end], &mut surface);
                        let cost = b.cost + self.cost(w.cost, w.left_id);
                        let (left_id, right_id) = (b.left_id, w.right_id);
                        let stem_end = b.stem_end;
                        let new = Bunsetsu { stem_end, end, left_id, right_id, surface, cost };
                        add(&mut list, new);
                    }
                }
            });
        }
        list
    }
}
