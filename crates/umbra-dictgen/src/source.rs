//! Mozc の `data/dictionary_oss` の読み込みと、縮める前の辞書。

use std::collections::HashMap;
use std::path::Path;
use std::{fs, io};

use umbra_ime::{Dictionary, Word};

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Entry {
    pub reading: String,
    pub surface: String,
    pub left: u16,
    pub right: u16,
    pub cost: i16,
    /// 辞書を縮めるときも必ず残す。
    pub keep: bool,
}

/// 連接コスト表。`costs[right * lefts + left]`
#[derive(Debug, Clone, Default)]
pub struct Matrix {
    pub lefts: usize,
    pub costs: Vec<i16>,
}

impl Matrix {
    pub fn get(&self, right: u16, left: u16) -> i16 {
        self.costs[usize::from(right) * self.lefts + usize::from(left)]
    }

    pub fn rights(&self) -> usize {
        self.costs.len() / self.lefts
    }
}

/// 縮めていない辞書。質の上限を測る基準に使う。
#[derive(Debug, Clone)]
pub struct Source {
    /// 読みの順に並ぶ。
    pub entries: Vec<Entry>,
    pub matrix: Matrix,
    /// 文脈 ID ごとに、前の語にくっつく語かどうか。
    pub functional: Vec<bool>,
    pub unknown_id: u16,
    /// 連接コスト表をまとめるときに、ほかと混ぜない文脈 ID。
    pub apart: Vec<u16>,
    pub unknown_cost: i16,
    index: HashMap<String, (usize, usize)>,
    longest: usize,
}

/// 辞書にない 1 文字のコスト。開発用データで選んだ値。
const UNKNOWN_COST: i16 = 4000;

/// 「読み、表記、新しいコスト」のタブ区切り。`#` で始まる行は読み飛ばす。
const ADJUSTMENTS: &str = include_str!("adjust.tsv");

/// 元のデータのままでは変換がおかしくなる語のコストを置き換え、必ず残すようにする。
/// 書式が違うか、当てはまる語のない行があれば、その行を返す。
fn adjust<'a>(entries: &mut [Entry], adjustments: &'a str) -> Result<(), &'a str> {
    for line in adjustments.lines().filter(|l| !l.starts_with('#')) {
        let mut col = line.split('\t');
        let (Some(reading), Some(surface), Some(cost), None) =
            (col.next(), col.next(), col.next(), col.next())
        else {
            return Err(line);
        };
        let cost = cost.parse().map_err(|_| line)?;
        let mut found = false;
        for e in entries.iter_mut().filter(|e| e.reading == reading && e.surface == surface) {
            (e.cost, e.keep) = (cost, true);
            found = true;
        }
        if !found {
            return Err(line);
        }
    }
    Ok(())
}

impl Source {
    pub fn new(
        mut entries: Vec<Entry>,
        matrix: Matrix,
        functional: Vec<bool>,
        unknown_id: u16,
    ) -> Self {
        entries.sort();
        let mut index = HashMap::new();
        let mut first = 0;
        for i in 1..=entries.len() {
            if i == entries.len() || entries[i].reading != entries[first].reading {
                index.insert(entries[first].reading.clone(), (first, i));
                first = i;
            }
        }
        let longest = entries.iter().map(|e| e.reading.len()).max().unwrap_or(0);
        Self {
            entries,
            matrix,
            functional,
            unknown_id,
            apart: Vec::new(),
            unknown_cost: UNKNOWN_COST,
            index,
            longest,
        }
    }

    pub fn load(dir: &Path) -> io::Result<Self> {
        let bad = |what: &str| io::Error::new(io::ErrorKind::InvalidData, what.to_string());

        let mut functional = Vec::new();
        let mut unknown_id = 0;
        let mut apart = Vec::new();
        for line in fs::read_to_string(dir.join("id.def"))?.lines() {
            let (id, pos) = line.split_once(' ').ok_or_else(|| bad("id.def"))?;
            functional.push(
                [
                    "助詞,",
                    "助動詞,",
                    "動詞,非自立",
                    "動詞,接尾",
                    "形容詞,接尾",
                    "形容詞,非自立",
                    "名詞,接尾",
                ]
                .iter()
                .any(|p| pos.starts_with(p)),
            );
            // 「変換」「使用」など 1 語だけの品詞。語のコストは 0 で、出やすさは連接コストだけで決まる。
            // ほかと混ぜると、「変換する」が同じ読みの「返還する」に負ける
            if pos.starts_with("名詞,サ変接続,") && !pos.ends_with(",*") {
                apart.push(id.parse().map_err(|_| bad("id.def"))?);
            }
            if pos == "名詞,一般,*,*,*,*,*" {
                unknown_id = id.parse().map_err(|_| bad("id.def"))?;
            }
        }

        let text = fs::read_to_string(dir.join("connection_single_column.txt"))?;
        let mut numbers = text.lines().map(|l| l.parse::<i16>().map_err(|_| bad("connection")));
        let lefts = numbers.next().ok_or_else(|| bad("connection"))?? as usize;
        let costs = numbers.collect::<Result<Vec<_>, _>>()?;
        if costs.len() != lefts * lefts || functional.len() != lefts {
            return Err(bad("connection size"));
        }

        let mut entries = Vec::new();
        for i in 0..10 {
            for line in fs::read_to_string(dir.join(format!("dictionary{i:02}.txt")))?.lines() {
                let col: Vec<&str> = line.split('\t').collect();
                // 6 列目は「もしかして」用の誤った綴り
                let [reading, left, right, cost, surface] = col[..] else { continue };
                if !reading.chars().all(typable) {
                    continue;
                }
                entries.push(Entry {
                    reading: reading.to_string(),
                    surface: surface.to_string(),
                    left: left.parse().map_err(|_| bad("left id"))?,
                    right: right.parse().map_err(|_| bad("right id"))?,
                    cost: cost.parse().map_err(|_| bad("cost"))?,
                    keep: false,
                });
            }
        }
        adjust(&mut entries, ADJUSTMENTS).map_err(|line| bad(&format!("adjust.tsv: {line}")))?;
        Ok(Self { apart, ..Self::new(entries, Matrix { lefts, costs }, functional, unknown_id) })
    }
}

/// ローマ字入力の読みに現れる文字。記号そのものを読みにした語は対象外にする。
fn typable(c: char) -> bool {
    matches!(c, 'ぁ'..='ゖ' | 'ー' | '、' | '。' | '・' | '「' | '」' | '！' | '？' | '〜' | '!'..='~')
}

impl Dictionary for Source {
    fn common_prefixes(&self, input: &str, found: &mut dyn FnMut(usize, Word)) {
        for (at, c) in input.char_indices() {
            let len = at + c.len_utf8();
            if len > self.longest {
                break;
            }
            let Some(&(from, to)) = self.index.get(&input[..len]) else { continue };
            for (id, e) in (from..to).zip(&self.entries[from..to]) {
                found(
                    len,
                    Word {
                        id: id as u32,
                        cost: e.cost,
                        left_id: e.left,
                        right_id: e.right,
                        functional: self.functional[usize::from(e.left)],
                    },
                );
            }
        }
    }

    fn push_surface(&self, id: u32, _reading: &str, out: &mut String) {
        out.push_str(&self.entries[id as usize].surface);
    }

    fn connection_cost(&self, right_id: u16, left_id: u16) -> i16 {
        self.matrix.get(right_id, left_id)
    }

    fn unknown(&self) -> (u16, i16) {
        (self.unknown_id, self.unknown_cost)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adjustments_replace_costs_and_reject_unknown_words() {
        let entry = |surface: &str| Entry {
            reading: "ご".into(),
            surface: surface.into(),
            left: 0,
            right: 0,
            cost: 0,
            keep: false,
        };
        let mut entries = [entry("ご"), entry("御")];
        assert_eq!(adjust(&mut entries, "# 注釈\nご\tご\t1000\n"), Ok(()));
        assert_eq!(entries.each_ref().map(|e| (e.cost, e.keep)), [(1000, true), (0, false)]);
        assert_eq!(adjust(&mut entries, "ご\t語\t1"), Err("ご\t語\t1"));
        assert_eq!(adjust(&mut entries, "ご\tご"), Err("ご\tご"));
    }
}
