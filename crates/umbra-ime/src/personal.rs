//! 書き手ごとの言葉。変換を直した結果の学習と、ユーザー辞書 (ADR 0017)。
//!
//! 学習で変わるのは語のコストだけで、下げる幅にも上限がある。もともと僅差だった語だけが入れ替わり、
//! 離れた語が無理に選ばれることはない。

use alloc::string::String;
use alloc::vec::Vec;
use core::fmt::Write;

use crate::convert::{Converter, Segment, functional_suffixes};
use crate::dict::{Dictionary, Word};
use crate::image::{to_hiragana, to_katakana};

/// 直した回数 1 回ごとに語のコストを下げる幅と、効く回数の上限。
const BONUS: i16 = 400;
const MAX_COUNT: u8 = 3;
/// 辞書にない語のコスト。品詞は、辞書が未知語に使う名詞とみなす。
const WORD_COST: i16 = 4000;
/// これより短い読みの語は覚えない。1 文字の語は、関係のないところに当てはまりやすい。
const MIN_CHARS: usize = 2;
/// 辞書にないカタカナ語を覚える最小の長さ。
const MIN_NEW_CHARS: usize = 3;
/// 学習とユーザー辞書に使う RAM の上限 (索引を除くバイト数)。
pub const LEARNED_LIMIT: usize = 8 * 1024;
pub const WORDS_LIMIT: usize = 16 * 1024;

/// 「読み<TAB>表記<TAB>回数<改行>」を足した順に並べた一覧。
#[derive(Debug, Clone, Default)]
struct WordList {
    text: String,
    /// 行の先頭の位置を、読みの順、同じ読みでは足した順に並べたもの。
    lines: Vec<u32>,
}

#[derive(Debug, Clone, Copy)]
struct Entry<'a> {
    reading: &'a str,
    surface: &'a str,
    count: u8,
}

impl<'a> Entry<'a> {
    /// 読みか表記が空なら `None`。4 列目からは読まない。
    fn parse(line: &'a str) -> Option<Self> {
        let mut columns = line.split('\t').map(str::trim);
        let (reading, surface) = (columns.next()?, columns.next()?);
        let count = columns.next().and_then(|c| c.parse().ok()).unwrap_or(1);
        let valid = !reading.is_empty() && !surface.is_empty() && !reading.starts_with('#');
        valid.then_some(Self { reading, surface, count })
    }
}

impl WordList {
    fn entry(&self, at: u32) -> Entry<'_> {
        let line = self.text[at as usize..].split('\n').next();
        line.and_then(Entry::parse).unwrap_or(Entry { reading: "", surface: "", count: 0 })
    }

    /// `lines` のうち、読みが `prefix` 以上になる最初の番号。
    ///
    /// 変換中に何度も呼ぶので、行を列に分けずに比べる。タブは読みのどの文字より小さいので、
    /// 行のまま比べても読みの順になる。
    fn lower_bound(&self, prefix: &str) -> usize {
        self.lines.partition_point(|&at| self.line(at) < prefix.as_bytes())
    }

    fn line(&self, at: u32) -> &[u8] {
        &self.text.as_bytes()[at as usize..]
    }

    /// 読みが `reading` と一致する行。`from` は [`WordList::lower_bound`] の値。
    fn equal<'a>(&'a self, from: usize, reading: &'a str) -> impl Iterator<Item = u32> + 'a {
        let lines = self.lines[from..].iter().copied();
        lines.take_while(move |&at| {
            let rest = self.line(at).strip_prefix(reading.as_bytes());
            rest.is_some_and(|rest| rest.starts_with(b"\t"))
        })
    }

    fn of<'a>(&'a self, reading: &'a str) -> impl Iterator<Item = u32> + 'a {
        self.equal(self.lower_bound(reading), reading)
    }

    /// `input` の先頭に読みが一致する行を (読みのバイト長, 位置) で返す。
    fn prefixes(&self, input: &str) -> Vec<(usize, u32)> {
        let mut found = Vec::new();
        for (i, c) in input.char_indices() {
            let prefix = &input[..i + c.len_utf8()];
            let from = self.lower_bound(prefix);
            let next = self.lines.get(from);
            if !next.is_some_and(|&at| self.line(at).starts_with(prefix.as_bytes())) {
                break;
            }
            found.extend(self.equal(from, prefix).map(|at| (prefix.len(), at)));
        }
        found
    }

    fn push(&mut self, entry: Entry) {
        let at = self.text.len() as u32;
        let i = self.lower_bound(entry.reading) + self.of(entry.reading).count();
        self.lines.insert(i, at);
        // String への書き込みは失敗しない
        let _ = writeln!(self.text, "{}\t{}\t{}", entry.reading, entry.surface, entry.count);
    }

    fn remove(&mut self, at: u32) {
        let from = at as usize;
        let len = self.text[from..].find('\n').map_or(self.text.len() - from, |i| i + 1);
        self.text.drain(from..from + len);
        self.lines.retain(|&line| line != at);
        self.lines.iter_mut().filter(|line| **line > at).for_each(|line| *line -= len as u32);
    }
}

/// 学習とユーザー辞書。
#[derive(Debug, Clone, Default)]
pub struct Personal {
    learned: WordList,
    words: WordList,
    changed: bool,
}

impl Personal {
    /// 学習の内容。保存して、1 行ずつ [`Personal::load_learned`] に渡せば元に戻る。
    pub fn learned(&self) -> &str {
        &self.learned.text
    }

    /// 前回 [`Personal::mark_saved`] を呼んでから、保存するほどの変化が学習にあったか。
    pub fn is_changed(&self) -> bool {
        self.changed
    }

    pub fn mark_saved(&mut self) {
        self.changed = false;
    }

    /// 保存した学習の 1 行を読み込む。壊れた行は飛ばす。
    pub fn load_learned(&mut self, line: &str) {
        if let Some(entry) = Entry::parse(line) {
            self.put(entry.reading, entry.surface, entry.count);
        }
    }

    /// ユーザー辞書の 1 行「読み<TAB>表記」を読み込む。空きがなければ偽。
    /// `#` で始まる行と、ほかの列は読まない。
    pub fn load_word(&mut self, line: &str) -> bool {
        let entry = Entry::parse(line.trim_start_matches('\u{feff}'));
        entry.is_none_or(|e| self.add_word(e.reading, e.surface))
    }

    pub fn clear_words(&mut self) {
        self.words = WordList::default();
    }

    pub fn has_word(&self, reading: &str, surface: &str) -> bool {
        let reading: String = reading.chars().map(to_hiragana).collect();
        self.words.of(&reading).any(|at| self.words.entry(at).surface == surface)
    }

    /// ユーザー辞書に語を足す。空きがなければ偽。すでにあれば何もしない。
    pub fn add_word(&mut self, reading: &str, surface: &str) -> bool {
        if self.has_word(reading, surface) {
            return true;
        }
        let reading: String = reading.chars().map(to_hiragana).collect();
        // タブ 2 つ、回数、改行
        if self.words.text.len() + reading.len() + surface.len() + 4 > WORDS_LIMIT {
            return false;
        }
        self.words.push(Entry { reading: &reading, surface, count: 1 });
        true
    }

    /// 確定した文節から学ぶ。
    ///
    /// 覚えるのは、候補を選び直すか区切りを直した文節だけ。そのまま確定した文節は、もう覚えている語が
    /// 古いほうから消えるのを遅らせるだけにする。
    pub fn learn(&mut self, converter: &impl Converter, segments: &[Segment]) {
        for segment in segments {
            let Some((reading, surface)) = converter.word_in(segment, self) else { continue };
            let known = self.learned_count(&reading, &surface);
            if segment.is_corrected() {
                self.put(&reading, &surface, (known + 1).min(MAX_COUNT));
                self.changed = true;
            } else if known > 0 {
                self.put(&reading, &surface, known);
            }
        }
    }

    /// 覚えていなければ 0。
    fn learned_count(&self, reading: &str, surface: &str) -> u8 {
        let entries = self.learned.of(reading).map(|at| self.learned.entry(at));
        entries.filter(|e| e.surface == surface).map(|e| e.count).next().unwrap_or(0)
    }

    /// 1 つの読みで覚える表記は 1 つだけ。別の表記に直したら入れ替える。
    fn put(&mut self, reading: &str, surface: &str, count: u8) {
        let old = self.learned.of(reading).next();
        if let Some(at) = old {
            self.learned.remove(at);
        }
        self.learned.push(Entry { reading, surface, count: count.clamp(1, MAX_COUNT) });
        while self.learned.text.len() > LEARNED_LIMIT {
            self.learned.remove(0);
        }
    }
}

/// `Word::id` のうち、辞書ではなく [`Personal`] の行を指すもの。
const WORDS: u32 = 1 << 31;
const LEARNED: u32 = WORDS | 1 << 30;

/// 辞書に、書き手の言葉を重ねたもの。
pub(crate) struct Overlay<'a, D> {
    pub dict: &'a D,
    pub personal: &'a Personal,
}

impl<D: Dictionary> Dictionary for Overlay<'_, D> {
    const BOUNDARY_ID: u16 = D::BOUNDARY_ID;

    fn common_prefixes(&self, input: &str, found: &mut dyn FnMut(usize, Word)) {
        let Personal { learned, words, .. } = self.personal;
        let mut favorites: Vec<_> =
            learned.prefixes(input).into_iter().map(|(len, at)| (len, at, false)).collect();
        let mut surface = String::new();
        let mut emit = |len: usize, mut word: Word| {
            // 表記を取り出すのは、同じ読みの語を覚えているときだけ
            if let Some((_, at, seen)) = favorites.iter_mut().find(|f| f.0 == len)
                && !word.functional
            {
                surface.clear();
                self.push_surface(word.id, &input[..len], &mut surface);
                let entry = learned.entry(*at);
                if surface == entry.surface {
                    word.cost = word.cost.saturating_sub(BONUS * i16::from(entry.count));
                    *seen = true;
                }
            }
            found(len, word);
        };
        self.dict.common_prefixes(input, &mut emit);
        let (id, _) = self.dict.unknown();
        let new =
            |at| Word { id: at, cost: WORD_COST, left_id: id, right_id: id, functional: false };
        for (len, at) in words.prefixes(input) {
            emit(len, new(WORDS | at));
        }
        for (len, at, seen) in favorites {
            if !seen {
                found(len, new(LEARNED | at));
            }
        }
    }

    fn push_surface(&self, id: u32, reading: &str, out: &mut String) {
        let Personal { learned, words, .. } = self.personal;
        match id & LEARNED {
            LEARNED => out.push_str(learned.entry(id & !LEARNED).surface),
            WORDS => out.push_str(words.entry(id & !LEARNED).surface),
            _ => self.dict.push_surface(id, reading, out),
        }
    }

    fn learned_prefixes(&self, input: &str, found: &mut dyn FnMut(usize, &str)) {
        let learned = &self.personal.learned;
        for (len, at) in learned.prefixes(input) {
            found(len, learned.entry(at).surface);
        }
    }

    fn connection_cost(&self, right_id: u16, left_id: u16) -> i16 {
        self.dict.connection_cost(right_id, left_id)
    }

    fn unknown(&self) -> (u16, i16) {
        self.dict.unknown()
    }

    fn rarity(&self, left_id: u16) -> i16 {
        self.dict.rarity(left_id)
    }
}

/// 文節の表記のもとになった語の (読み, 表記)。付属語は含めない。
pub(crate) fn word_in<D: Dictionary>(dict: &D, segment: &Segment) -> Option<(String, String)> {
    let Segment { reading, stem, .. } = segment;
    let functional = functional_suffixes(dict, reading);
    let surface = segment.surface();
    let long = |text: &str, min| text.chars().count() >= min;
    let mut best: Option<(usize, String)> = None;
    dict.common_prefixes(reading, &mut |len, w| {
        if w.functional || !functional[len] || !long(&reading[..len], MIN_CHARS) {
            return;
        }
        let Some(head) = surface.strip_suffix(&reading[len..]) else { return };
        let mut word = String::new();
        dict.push_surface(w.id, &reading[..len], &mut word);
        // 変換器が付属語と分けた位置を優先し、なければ短いほう
        let rank = |len: usize| (len != *stem, len);
        if word == head && best.as_ref().is_none_or(|(old, _)| rank(len) < rank(*old)) {
            best = Some((len, word));
        }
    });
    if let Some((len, word)) = best {
        return Some((reading[..len].into(), word));
    }
    let head = surface.strip_suffix(&reading[*stem..])?;
    let stem = &reading[..*stem];
    let new = head != stem && head.chars().eq(stem.chars().map(to_katakana));
    (new && long(head, MIN_NEW_CHARS)).then(|| (stem.into(), head.into()))
}
