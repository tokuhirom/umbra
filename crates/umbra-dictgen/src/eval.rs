//! 変換の質の測定。

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::path::Path;
use std::sync::Mutex;
use std::{fs, io, thread};

use umbra_ime::image::{BLOCK_LEN, WordStore};
use umbra_ime::{Converter, Dictionary, LatticeConverter, LongestMatchConverter, Personal, Word};

pub struct Case {
    pub reading: String,
    pub expected: Vec<String>,
}

pub fn load_cases(path: &Path) -> io::Result<Vec<Case>> {
    Ok(fs::read_to_string(path)?
        .lines()
        .filter_map(|line| {
            let mut col = line.split('\t').map(str::to_string);
            Some(Case { reading: col.next()?, expected: col.collect() })
        })
        .collect())
}

/// 正解と違ったところを、読む人の困り方で分けたもの。後ろほど重い。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Miss {
    /// ひらがなとカタカナの違いなど、漢字が関わらない。
    Kana,
    /// 漢字で書くところが、かなのまま残った。
    Left,
    /// かなで書くところが漢字になった。「出来る」のような表記の揺れも含む。
    Extra,
    /// 別の漢字になった。
    Wrong,
}

/// 最も重い違い。一致していれば `None`。
pub fn miss(output: &str, expected: &str) -> Option<Miss> {
    let a: Vec<char> = output.chars().collect();
    let b: Vec<char> = expected.chars().collect();
    // common[i][j]: a[i..] と b[j..] の最長共通部分列の長さ
    let mut common = vec![vec![0; b.len() + 1]; a.len() + 1];
    for i in (0..a.len()).rev() {
        for j in (0..b.len()).rev() {
            common[i][j] = if a[i] == b[j] {
                common[i + 1][j + 1] + 1
            } else {
                common[i + 1][j].max(common[i][j + 1])
            };
        }
    }
    let is_kanji = |c: &char| matches!(c, '一'..='鿿' | '々' | '〆');
    let (mut i, mut j) = (0, 0);
    let mut worst = None;
    while i < a.len() || j < b.len() {
        let (from_i, from_j) = (i, j);
        while (i < a.len() || j < b.len()) && !(i < a.len() && j < b.len() && a[i] == b[j]) {
            if j == b.len() || i < a.len() && common[i + 1][j] >= common[i][j + 1] {
                i += 1;
            } else {
                j += 1;
            }
        }
        if (from_i, from_j) == (i, j) {
            (i, j) = (i + 1, j + 1);
            continue;
        }
        let kanji = (a[from_i..i].iter().any(is_kanji), b[from_j..j].iter().any(is_kanji));
        worst = worst.max(Some(match kanji {
            (false, false) => Miss::Kana,
            (false, true) => Miss::Left,
            (true, false) => Miss::Extra,
            (true, true) => Miss::Wrong,
        }));
    }
    worst
}

#[derive(Debug, Clone, Copy, Default)]
pub struct Score {
    pub cases: usize,
    /// 直さずにそのまま確定できた件数。
    pub exact: usize,
    /// 正解と一致した文字数 (最長共通部分列)。
    pub matched: usize,
    pub expected_chars: usize,
    pub output_chars: usize,
    /// 完全一致しなかった件数を [`Miss`] の順に分けたもの。
    pub misses: [usize; 4],
    pub reading_chars: usize,
    /// 辞書から取り出した語の数。候補作りのぶんも含む。
    pub words: usize,
    /// 1 件の変換で取り出した語の数の最大値。
    pub most_words: usize,
    /// 1 件の変換で読んだ、語の並びの 512 バイトのブロック数の合計と最大値。
    pub blocks: usize,
    pub most_blocks: usize,
    /// 連接コスト表を引いた回数。
    pub connections: usize,
}

impl Score {
    pub fn exact_rate(&self) -> f64 {
        self.exact as f64 / self.cases.max(1) as f64
    }

    /// 文字単位の F 値。
    pub fn char_f(&self) -> f64 {
        2.0 * self.matched as f64 / (self.expected_chars + self.output_chars).max(1) as f64
    }
}

/// 変換方式。
#[derive(Debug, Clone, Copy)]
pub enum Method {
    /// 最小コスト法。値は、ひらがなに開くコスト差。
    Lattice(i32),
    /// N 文節最長一致法。
    Longest(usize),
}

pub fn convert<D: Dictionary>(dict: &D, reading: &str, method: Method) -> String {
    let (dict, personal) = (ByRef(dict), Personal::default());
    let segments = method.with(dict).convert(reading, &personal);
    segments.iter().map(|s| s.surface()).collect()
}

impl Method {
    /// `dict` を使う変換器を作る。
    pub fn with<'d, D: Dictionary + 'd>(self, dict: D) -> Box<dyn Converter + 'd> {
        match self {
            Self::Lattice(margin) => Box::new(LatticeConverter::new(dict).with_open_margin(margin)),
            Self::Longest(n) => Box::new(LongestMatchConverter::new(dict, n)),
        }
    }
}

/// 語の並びを読んだ 512 バイトのブロックを、変換 1 件ごとに数える。
#[derive(Debug, Clone, Copy)]
pub struct CountingStore<'d>(pub &'d [u8]);

thread_local! {
    static TOUCHED: RefCell<HashSet<usize>> = RefCell::default();
}

impl WordStore for CountingStore<'_> {
    fn byte(&self, at: usize) -> Option<u8> {
        TOUCHED.with_borrow_mut(|t| t.insert(at / BLOCK_LEN));
        self.0.byte(at)
    }
}

/// 全件を変換し、集計と、件ごとの変換結果と違いの種類を返す。
pub fn evaluate<D: Dictionary + Sync>(
    dict: &D,
    cases: &[Case],
    method: Method,
) -> (Score, Vec<(String, Option<Miss>)>) {
    let results = parallel(cases, |case| {
        let dict = Counted { dict, words: 0.into(), connections: 0.into() };
        let output = convert(&dict, &case.reading, method);
        (output, dict.words.get(), dict.connections.get(), TOUCHED.take().len())
    });
    let mut score = Score {
        cases: cases.len(),
        reading_chars: cases.iter().map(|c| c.reading.chars().count()).sum(),
        words: results.iter().map(|r| r.1).sum(),
        most_words: results.iter().map(|r| r.1).max().unwrap_or(0),
        blocks: results.iter().map(|r| r.3).sum(),
        most_blocks: results.iter().map(|r| r.3).max().unwrap_or(0),
        connections: results.iter().map(|r| r.2).sum(),
        ..Score::default()
    };
    let outputs: Vec<String> = results.into_iter().map(|r| r.0).collect();
    let mut grades = Vec::new();
    for (case, output) in cases.iter().zip(&outputs) {
        let out: Vec<char> = output.chars().collect();
        let (matched, len) = case
            .expected
            .iter()
            .map(|e| {
                let e: Vec<char> = e.chars().collect();
                (lcs(&out, &e), e.len())
            })
            .max_by(|a, b| {
                let f = |(m, n): (usize, usize)| m as f64 / (n + out.len()) as f64;
                f(*a).total_cmp(&f(*b))
            })
            .unwrap_or((0, 0));
        let miss = case.expected.iter().map(|e| miss(output, e)).min().flatten();
        match miss {
            None => score.exact += 1,
            Some(miss) => score.misses[miss as usize] += 1,
        }
        grades.push(miss);
        score.matched += matched;
        score.expected_chars += len;
        score.output_chars += out.len();
    }
    (score, outputs.into_iter().zip(grades).collect())
}

fn lcs(a: &[char], b: &[char]) -> usize {
    let mut row = vec![0; b.len() + 1];
    for x in a {
        let mut diagonal = 0;
        for (j, y) in b.iter().enumerate() {
            let up = row[j + 1];
            row[j + 1] = if x == y { diagonal + 1 } else { up.max(row[j]) };
            diagonal = up;
        }
    }
    row[b.len()]
}

/// 順序を保って全 CPU で処理する。
pub fn parallel<T: Sync, R: Send>(items: &[T], f: impl Fn(&T) -> R + Sync) -> Vec<R> {
    let threads = thread::available_parallelism().map_or(1, |n| n.get());
    let chunk = (items.len() / (threads * 16)).max(1);
    let queue = Mutex::new(items.chunks(chunk).enumerate());
    let done = Mutex::new(Vec::new());
    thread::scope(|s| {
        for _ in 0..threads {
            s.spawn(|| {
                loop {
                    let next = queue.lock().unwrap().next();
                    let Some((i, chunk)) = next else { break };
                    let result: Vec<R> = chunk.iter().map(&f).collect();
                    done.lock().unwrap().push((i, result));
                }
            });
        }
    });
    let mut done = done.into_inner().unwrap();
    done.sort_by_key(|&(i, _)| i);
    done.into_iter().flat_map(|(_, r)| r).collect()
}

/// 参照のまま [`LatticeConverter`] に渡すための包み。
struct ByRef<'a, D>(&'a D);

impl<D: Dictionary> Dictionary for ByRef<'_, D> {
    const BOUNDARY_ID: u16 = D::BOUNDARY_ID;

    fn common_prefixes(&self, input: &str, found: &mut dyn FnMut(usize, Word)) {
        self.0.common_prefixes(input, found);
    }

    fn push_surface(&self, id: u32, reading: &str, out: &mut String) {
        self.0.push_surface(id, reading, out);
    }

    fn rarity(&self, left_id: u16) -> i16 {
        self.0.rarity(left_id)
    }

    fn connection_cost(&self, right_id: u16, left_id: u16) -> i16 {
        self.0.connection_cost(right_id, left_id)
    }

    fn unknown(&self) -> (u16, i16) {
        self.0.unknown()
    }
}

/// 引いた回数を数える辞書。
struct Counted<'a, D> {
    dict: &'a D,
    words: Cell<usize>,
    connections: Cell<usize>,
}

impl<D: Dictionary> Dictionary for Counted<'_, D> {
    const BOUNDARY_ID: u16 = D::BOUNDARY_ID;

    fn common_prefixes(&self, input: &str, found: &mut dyn FnMut(usize, Word)) {
        let mut words = 0;
        self.dict.common_prefixes(input, &mut |len, w| {
            words += 1;
            found(len, w);
        });
        self.words.set(self.words.get() + words);
    }

    fn push_surface(&self, id: u32, reading: &str, out: &mut String) {
        self.dict.push_surface(id, reading, out);
    }

    fn rarity(&self, left_id: u16) -> i16 {
        self.dict.rarity(left_id)
    }

    fn connection_cost(&self, right_id: u16, left_id: u16) -> i16 {
        self.connections.set(self.connections.get() + 1);
        self.dict.connection_cost(right_id, left_id)
    }

    fn unknown(&self) -> (u16, i16) {
        self.dict.unknown()
    }
}
