//! 比較用の軽い変換方式。連接コストの大小は使わず、つながるかどうかの 1 ビットだけを見る。
//!
//! どちらも [`Unigram`] で包んだ辞書を渡す。

use std::collections::HashMap;

use umbra_ime::{Dictionary, Word};

use crate::classes::shares;
use crate::source::Matrix;

/// これより連接コストが高い組は、つながらないとみなす。開発用データで選んだ値。
const CONNECTABLE: i16 = 4500;
/// 文節数最小法で、文節を 1 つ増やすことの重さ。
pub const SEGMENT_COST: i16 = 3000;
/// つながらない組を無理につなぐことの重さ。
const BROKEN_COST: i16 = 12000;

/// 単語コストに品詞の珍しさを足して、品詞の違う語どうしを比べられるようにした辞書。
pub struct Unigram<D> {
    dict: D,
    rarity: Vec<i32>,
    /// 自立語 1 つごとに足すコスト。
    segment_cost: i16,
}

impl<D: Dictionary> Unigram<D> {
    pub fn new(dict: D, matrix: &Matrix, segment_cost: i16) -> Self {
        let rarity = shares(matrix).1.iter().map(|p| (-500.0 * p.max(1e-9).ln()) as i32).collect();
        Self { dict, rarity, segment_cost }
    }

    fn cost(&self, cost: i16, left_id: u16) -> i16 {
        // 桁あふれを避けるため半分にする。大小の比較しかしないので結果は変わらない
        ((i32::from(cost) + self.rarity[usize::from(left_id)]) / 2) as i16
    }
}

impl<D: Dictionary> Dictionary for Unigram<D> {
    const BOUNDARY_ID: u16 = D::BOUNDARY_ID;

    fn common_prefixes<'d>(&'d self, input: &str, found: &mut dyn FnMut(usize, Word<'d>)) {
        self.dict.common_prefixes(input, &mut |len, w| {
            let segment = if w.functional { 0 } else { self.segment_cost };
            found(len, Word { cost: self.cost(w.cost, w.left_id) + segment, ..w });
        });
    }

    fn connection_cost(&self, right_id: u16, left_id: u16) -> i16 {
        let connectable = self.dict.connection_cost(right_id, left_id) < CONNECTABLE;
        if connectable { 0 } else { BROKEN_COST }
    }

    fn unknown(&self) -> (u16, i16) {
        let (id, cost) = self.dict.unknown();
        (id, self.cost(cost, id) + self.segment_cost)
    }
}

/// 自立語 1 つと、それに続く付属語の並び。
#[derive(Debug, Clone)]
struct Bunsetsu {
    end: usize,
    left: u16,
    right: u16,
    surface: String,
    cost: i32,
}

fn add(list: &mut Vec<Bunsetsu>, new: Bunsetsu) {
    match list.iter_mut().find(|b| (b.end, b.left, b.right) == (new.end, new.left, new.right)) {
        Some(b) if b.cost <= new.cost => {}
        Some(b) => *b = new,
        None => list.push(new),
    }
}

fn bunsetsu<D: Dictionary>(dict: &D, input: &str, start: usize) -> Vec<Bunsetsu> {
    let (mut list, mut functional) = (Vec::new(), Vec::new());
    dict.common_prefixes(&input[start..], &mut |len, w| {
        let new = Bunsetsu {
            end: start + len,
            left: w.left_id,
            right: w.right_id,
            surface: w.surface.to_string(),
            cost: w.cost.into(),
        };
        if w.functional { functional.push(new) } else { add(&mut list, new) }
    });
    // 付属語から始まるのは、自立語が 1 つも見つからないときだけ
    if list.is_empty() {
        functional.into_iter().for_each(|b| add(&mut list, b));
    }
    if list.is_empty() {
        let first = input[start..].chars().next().unwrap();
        let (id, cost) = dict.unknown();
        list.push(Bunsetsu {
            end: start + first.len_utf8(),
            left: id,
            right: id,
            surface: first.to_string(),
            cost: cost.into(),
        });
    }
    // 付属語は後ろの位置にしか足されないので、位置の順にたどれば 1 回で済む
    for at in start + 1..input.len() {
        let heads: Vec<Bunsetsu> = list.iter().filter(|b| b.end == at).cloned().collect();
        if heads.is_empty() {
            continue;
        }
        dict.common_prefixes(&input[at..], &mut |len, w| {
            for b in heads.iter().filter(|_| w.functional) {
                if dict.connection_cost(b.right, w.left_id) == 0 {
                    let new = Bunsetsu {
                        end: at + len,
                        left: b.left,
                        right: w.right_id,
                        surface: [&b.surface, w.surface].concat(),
                        cost: b.cost + i32::from(w.cost),
                    };
                    add(&mut list, new);
                }
            }
        });
    }
    list
}

/// N 文節最長一致法。`n` 文節の長さの合計が最大になる区切りを選び、先頭の 1 文節を確定して進む。
pub fn longest_match<D: Dictionary>(dict: &D, input: &str, n: usize) -> String {
    let mut search = Search { dict, input, heads: HashMap::new(), memo: HashMap::new() };
    let (mut out, mut at, mut right) = (String::new(), 0, D::BOUNDARY_ID);
    while at < input.len() {
        let first = search.best(n, at, right).first.unwrap();
        let first = &search.heads[&at][first];
        out += &first.surface;
        (at, right) = (first.end, first.right);
    }
    out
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
    heads: HashMap<usize, Vec<Bunsetsu>>,
    memo: HashMap<(usize, usize, u16), Reach>,
}

impl<D: Dictionary> Search<'_, D> {
    /// `at` から最大 `n` 文節で届く最も遠い位置。同じなら、つながらない組とコストの少ないほう。
    fn best(&mut self, n: usize, at: usize, right: u16) -> Reach {
        if n == 0 || at == self.input.len() {
            return Reach { end: at, cost: 0, first: None };
        }
        if let Some(&reach) = self.memo.get(&(n, at, right)) {
            return reach;
        }
        let (dict, input) = (self.dict, self.input);
        let heads = self.heads.entry(at).or_insert_with(|| bunsetsu(dict, input, at));
        let heads: Vec<_> = heads.iter().map(|b| (b.end, b.left, b.right, b.cost)).collect();
        let mut best = Reach { end: 0, cost: 0, first: None };
        for (i, (end, left, next_right, cost)) in heads.into_iter().enumerate() {
            let rest = self.best(n - 1, end, next_right);
            let cost = cost + rest.cost + i32::from(dict.connection_cost(right, left));
            if best.first.is_none()
                || rest.end > best.end
                || rest.end == best.end && cost < best.cost
            {
                best = Reach { end: rest.end, cost, first: Some(i) };
            }
        }
        self.memo.insert((n, at, right), best);
        best
    }
}
