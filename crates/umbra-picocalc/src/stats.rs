//! 実機での所要時間の集計。シミュレータの見積もり (ADR 0024) と置き換えるための値を出す。

use core::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// キーボードを 1 回読む。
    KeyRead,
    /// キー 1 つの処理。SD の読み書きも含む。
    Handle,
    /// 画面の組み立てと差分の計算。
    Refresh,
    /// 画素への変換と送信。単位は画素。
    Paint,
    /// 単位は 512 バイト。
    CardRead,
    /// 単位は 512 バイト。
    CardWrite,
}

const KINDS: [(Kind, &str, &str); 6] = [
    (Kind::KeyRead, "キー読み取り", "回"),
    (Kind::Handle, "キーの処理", "回"),
    (Kind::Refresh, "画面の計算", "回"),
    (Kind::Paint, "画面へ送信", "画素"),
    (Kind::CardRead, "SD読み", "ブロック"),
    (Kind::CardWrite, "SD書き", "ブロック"),
];

#[derive(Debug, Clone, Copy, Default)]
struct Total {
    calls: u32,
    units: u64,
    micros: u64,
    longest: u32,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct Stats([Total; KINDS.len()]);

impl Stats {
    pub const fn new() -> Self {
        Self([Total { calls: 0, units: 0, micros: 0, longest: 0 }; KINDS.len()])
    }

    pub fn add(&mut self, kind: Kind, units: u32, micros: u32) {
        let total = &mut self.0[kind as usize];
        total.calls = total.calls.saturating_add(1);
        total.units += u64::from(units);
        total.micros += u64::from(micros);
        total.longest = total.longest.max(micros);
    }

    /// 項目ごとの行。まだ測っていないものは出さない。
    pub fn lines(&self) -> impl Iterator<Item = Line> {
        let measured = KINDS.into_iter().filter(|kind| self.0[kind.0 as usize].units > 0);
        measured.map(|(kind, label, unit)| Line { total: self.0[kind as usize], label, unit })
    }
}

pub struct Line {
    total: Total,
    label: &'static str,
    unit: &'static str,
}

impl fmt::Display for Line {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let Self { total, label, unit } = self;
        let nanos = total.micros * 1000 / total.units;
        write!(f, "{label} {}.{:02}us/{unit}", nanos / 1000, nanos % 1000 / 10)?;
        write!(f, " 最大{}.{}ms", total.longest / 1000, total.longest % 1000 / 100)?;
        write!(f, " {}回", total.calls)
    }
}

#[cfg(test)]
mod tests {
    extern crate std;
    use std::string::ToString;
    use std::vec::Vec;

    use super::*;

    #[test]
    fn averages_by_unit() {
        let mut stats = Stats::new();
        stats.add(Kind::Paint, 1000, 640);
        stats.add(Kind::Paint, 3000, 2160);
        stats.add(Kind::CardRead, 1, 540);
        let lines: Vec<_> = stats.lines().map(|line| line.to_string()).collect();
        let expected =
            ["画面へ送信 0.70us/画素 最大2.1ms 2回", "SD読み 540.00us/ブロック 最大0.5ms 1回"];
        assert_eq!(lines, expected);
    }
}
