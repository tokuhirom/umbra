use alloc::collections::BTreeSet;
use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use umbra_ed::{DOCK_ROWS, EDITOR_ROWS, Grid, Style};
use umbra_hal::{Key, KeyEvent, Storage};

use crate::name::{file_name, is_text, join, parent};

/// 見つけるファイルの数の上限。RAM を使いすぎないようにする。
const MAX_HITS: usize = 100;
/// 一度に覚えておくファイル名の長さの合計 (バイト)。超えた分は、フォルダをもう一度読んで続ける。
const MAX_NAME_BYTES: usize = 4 * 1024;
/// たどるフォルダの深さ。PC のフォルダで、リンクが輪になっていても終わるようにする。
const MAX_DEPTH: usize = 16;
/// 1 回で読む長さ。
const CHUNK: usize = 4 * 1024;
/// [`Finder::step`] の 1 回で、カードを読む回数。
const READS_PER_STEP: usize = 8;
/// 見つけた場所の前と、全体で見せる長さ (バイト)。
const LEAD: usize = 30;
const SNIPPET: usize = 160;
const ROWS_PER_HIT: usize = 2;
const HITS_PER_PAGE: usize = EDITOR_ROWS / ROWS_PER_HIT;

/// 見つけたファイルと、最初に見つけた場所の前後。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hit {
    pub path: String,
    pub snippet: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Found {
    File(String),
    Close,
}

struct Reading {
    path: String,
    offset: u64,
    /// 前の回の終わり。語が 2 回に分かれていても見つけられるように残す。
    tail: Vec<u8>,
}

/// 保管フォルダのすべての文章から語を探し、見つけたファイルを本文の場所に出す。
///
/// [`Finder::step`] を呼ぶたびに少しずつ進む。間にキー入力を挟め、いつでもやめられる。
pub struct Finder {
    query: String,
    /// いま調べているフォルダ。
    dir: String,
    /// `dir` のうち、これから調べるファイル。名前の逆順。
    names: Vec<String>,
    /// `dir` のうち、`names` に入れ終えた最後の名前。
    listed: String,
    /// `dir` に、まだ `names` に入れていないファイルがあるかもしれない。
    more: bool,
    /// `dir` のうち、中を調べ終えた最後のフォルダ。
    passed: String,
    reading: Option<Reading>,
    done: bool,
    /// 調べ終えたファイルの数。
    looked: usize,
    /// 読めなかったファイルとフォルダの数。
    failed: usize,
    hits: Vec<Hit>,
    selected: usize,
    top: usize,
}

impl Finder {
    /// `query` は空でないこと。
    pub fn new(query: &str) -> Self {
        Self {
            query: query.into(),
            dir: String::new(),
            names: Vec::new(),
            listed: String::new(),
            more: true,
            passed: String::new(),
            reading: None,
            done: query.is_empty(),
            looked: 0,
            failed: 0,
            hits: Vec::new(),
            selected: 0,
            top: 0,
        }
    }

    pub fn query(&self) -> &str {
        &self.query
    }

    pub fn hits(&self) -> &[Hit] {
        &self.hits
    }

    pub fn is_done(&self) -> bool {
        self.done
    }

    /// 続きを少し調べる。
    pub fn step<S: Storage>(&mut self, storage: &mut S) {
        for _ in 0..READS_PER_STEP {
            if self.done {
                return;
            }
            if let Some(reading) = self.reading.take() {
                self.read(storage, reading);
            } else if let Some(name) = self.names.pop() {
                let path = join(&self.dir, &name);
                self.read(storage, Reading { path, offset: 0, tail: Vec::new() });
            } else if self.more {
                self.list(storage);
            } else {
                self.next_folder(storage);
            }
        }
    }

    fn read<S: Storage>(&mut self, storage: &mut S, mut reading: Reading) {
        let kept = reading.tail.len();
        let mut bytes = core::mem::take(&mut reading.tail);
        bytes.resize(kept + CHUNK, 0);
        let Ok(n) = storage.read(&reading.path, reading.offset, &mut bytes[kept..]) else {
            self.failed += 1;
            return;
        };
        if n == 0 {
            self.looked += 1;
            return;
        }
        bytes.truncate(kept + n);
        let query = self.query.as_bytes();
        if let Some(at) = bytes.windows(query.len()).position(|w| w.eq_ignore_ascii_case(query)) {
            let at = reading.offset - kept as u64 + at as u64;
            self.looked += 1;
            let snippet = snippet(storage, &reading.path, at).unwrap_or_default();
            self.hits.push(Hit { path: reading.path, snippet });
            self.done = self.hits.len() == MAX_HITS;
            return;
        }
        reading.offset += n as u64;
        bytes.drain(..(bytes.len() + 1).saturating_sub(query.len()));
        bytes.shrink_to_fit();
        reading.tail = bytes;
        self.reading = Some(reading);
    }

    /// `dir` のファイルのうち、`listed` より後のものを、名前順に入るだけ `names` に入れる。
    fn list<S: Storage>(&mut self, storage: &mut S) {
        let mut names = BTreeSet::<String>::new();
        let mut bytes = 0;
        let mut more = false;
        let listed = &self.listed;
        let result = storage.list(&self.dir, &mut |name, folder| {
            if folder || name.starts_with('.') || !is_text(name) || name <= listed.as_str() {
                return;
            }
            if more && names.last().is_some_and(|last| name > last.as_str()) {
                return;
            }
            bytes += name.len();
            names.insert(name.into());
            while bytes > MAX_NAME_BYTES && names.len() > 1 {
                bytes -= names.pop_last().map_or(0, |name| name.len());
                more = true;
            }
        });
        if result.is_err() {
            self.failed += 1;
            self.more = false;
            return;
        }
        if let Some(last) = names.last() {
            self.listed.clone_from(last);
        }
        self.more = more;
        self.names = names.into_iter().rev().collect();
    }

    /// `dir` の中の次のフォルダに入る。なければ上に戻る。
    fn next_folder<S: Storage>(&mut self, storage: &mut S) {
        let mut next: Option<String> = None;
        if depth(&self.dir) < MAX_DEPTH {
            // 読めないことは、ファイルを並べたときに数えてある
            let _ = storage.list(&self.dir, &mut |name, folder| {
                if folder
                    && !name.starts_with('.')
                    && name > self.passed.as_str()
                    && next.as_ref().is_none_or(|next| name < next.as_str())
                {
                    next = Some(name.into());
                }
            });
        }
        if let Some(name) = next {
            self.dir = join(&self.dir, &name);
            self.passed.clear();
            self.listed.clear();
            self.more = true;
        } else if self.dir.is_empty() {
            self.done = true;
        } else {
            self.passed = file_name(&self.dir).into();
            self.dir = parent(&self.dir).into();
        }
    }

    pub fn handle(&mut self, event: KeyEvent) -> Option<Found> {
        let step = if event.shift { HITS_PER_PAGE } else { 1 };
        let last = self.hits.len().saturating_sub(1);
        match event.key {
            Key::Up => self.selected = self.selected.saturating_sub(step),
            Key::Down => self.selected = (self.selected + step).min(last),
            Key::Home => self.selected = 0,
            Key::End => self.selected = last,
            Key::Enter | Key::Right => {
                return Some(Found::File(self.hits.get(self.selected)?.path.clone()));
            }
            Key::Esc => return Some(Found::Close),
            _ => {}
        }
        None
    }

    pub fn render(&mut self, grid: &mut Grid<EDITOR_ROWS>) {
        self.top = self.top.clamp((self.selected + 1).saturating_sub(HITS_PER_PAGE), self.selected);
        for (i, hit) in self.hits[self.top..].iter().take(HITS_PER_PAGE).enumerate() {
            let selected = self.top + i == self.selected;
            let style = if selected { Style::Reverse } else { Style::Normal };
            grid.put_str(i * ROWS_PER_HIT, 0, &hit.path, style);
            grid.put_str(i * ROWS_PER_HIT + 1, 2, &hit.snippet, Style::Normal);
        }
        if self.done && self.hits.is_empty() {
            grid.put_str(0, 0, "見つかりません", Style::Normal);
        }
    }

    pub fn render_help(&self, grid: &mut Grid<DOCK_ROWS>) {
        grid.put_str(0, 0, "↑↓:選ぶ Enter:開く Esc:戻る", Style::Normal);
        let place = if self.hits.is_empty() { 0 } else { self.selected + 1 };
        let state = match self.done {
            false => " 探しています",
            true if self.hits.len() == MAX_HITS => " ここまで",
            true => "",
        };
        let mut line = format!("{place}/{}件 {}個中{state}", self.hits.len(), self.looked);
        if self.failed > 0 {
            line += &format!(" 読めない:{}", self.failed);
        }
        grid.put_str(1, 0, &line, Style::Normal);
    }
}

fn depth(dir: &str) -> usize {
    if dir.is_empty() { 0 } else { dir.split('/').count() }
}

/// `at` のある行の、`at` の少し前から後ろ。
fn snippet<S: Storage>(storage: &mut S, path: &str, at: u64) -> Result<String, S::Error> {
    let start = at.saturating_sub(LEAD as u64);
    let lead = (at - start) as usize;
    let mut bytes = vec![0; SNIPPET];
    let mut filled = 0;
    while filled < bytes.len() {
        match storage.read(path, start + filled as u64, &mut bytes[filled..])? {
            0 => break,
            n => filled += n,
        }
    }
    bytes.truncate(filled);
    let lead = lead.min(filled);
    let is_break = |b: &u8| matches!(b, b'\n' | b'\r');
    let from = match bytes[..lead].iter().rposition(is_break) {
        Some(i) => i + 1,
        // 文字の途中から始まっていたら、次の文字まで飛ばす
        None => bytes[..lead].iter().take_while(|&&b| b & 0xc0 == 0x80).count(),
    };
    let to = bytes[lead..].iter().position(is_break).map_or(filled, |i| lead + i);
    let text = &bytes[from..to];
    let text = match core::str::from_utf8(text) {
        Err(e) if e.error_len().is_none() => &text[..e.valid_up_to()],
        _ => text,
    };
    Ok(String::from_utf8_lossy(text).replace(char::is_control, " "))
}
