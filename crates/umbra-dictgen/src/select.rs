//! 限られた容量に残す語の順位付け。

use umbra_ime::{Dictionary, Word};

use crate::classes::shares;
use crate::eval::{Method, convert, parallel};
use crate::source::Source;

/// ほかの語をつなげば同じ表記になる語を、後回しにする度合い。開発用データで選んだ値。
const COMPOSABLE_PENALTY: i32 = 1000;

/// 語ごとに、その語がなくても同じ読みから同じ表記が 1 番目に出るかを調べる。
pub fn composable(source: &Source) -> Vec<bool> {
    parallel(&source.entries, |e| {
        e.reading.chars().nth(1).is_some()
            && convert(&Without { source, len: e.reading.len() }, &e.reading, Method::Lattice(0))
                == e.surface
    })
}

/// 残す順に並べた `source.entries` の添字。よく使う語ほど先。
///
/// 単語コストは「その品詞の中での珍しさ」なので、品詞そのものの珍しさを足して比べる。
pub fn rank(source: &Source, composable: &[bool]) -> Vec<usize> {
    let rarity: Vec<i32> =
        shares(&source.matrix).1.iter().map(|p| (-500.0 * p.max(1e-12).ln()) as i32).collect();
    let mut order: Vec<usize> = (0..source.entries.len()).collect();
    order.sort_by_key(|&i| {
        let e = &source.entries[i];
        let cost = i32::from(e.cost)
            + rarity[usize::from(e.left)]
            + if composable[i] { COMPOSABLE_PENALTY } else { 0 };
        (!e.keep, cost)
    });
    order
}

/// 長さ `len` の語だけを隠した辞書。
struct Without<'a> {
    source: &'a Source,
    len: usize,
}

impl Dictionary for Without<'_> {
    fn common_prefixes(&self, input: &str, found: &mut dyn FnMut(usize, Word)) {
        self.source.common_prefixes(input, &mut |len, w| {
            if len != self.len {
                found(len, w);
            }
        });
    }

    fn push_surface(&self, id: u32, reading: &str, out: &mut String) {
        self.source.push_surface(id, reading, out);
    }

    fn connection_cost(&self, right_id: u16, left_id: u16) -> i16 {
        self.source.connection_cost(right_id, left_id)
    }

    fn unknown(&self) -> (u16, i16) {
        self.source.unknown()
    }
}
