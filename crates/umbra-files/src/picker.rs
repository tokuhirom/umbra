use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use umbra_ed::{DOCK_ROWS, EDITOR_ROWS, Grid, Style};
use umbra_hal::{Key, KeyEvent};

use crate::name::{join, parent};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Entry<'a> {
    pub name: &'a str,
    pub folder: bool,
}

/// 名前を詰める場所 1 つの長さ (バイト)。FAT32 の名前はどれも 1 つに収まる。
const NAMES_LEN: usize = 4 * 1024;

/// 一覧に出すもの。
///
/// 1000 個並んでも RAM を使いすぎないよう、名前は決まった大きさの場所に詰める。1 本の文字列にすると、
/// 伸びるときに新旧の領域が同時に要る。
#[derive(Default)]
pub(crate) struct Entries {
    names: Vec<String>,
    places: Vec<Place>,
}

/// `names` の何番目の、どこにあるか。
#[derive(Clone, Copy)]
struct Place {
    names: u16,
    at: u16,
    len: u16,
    folder: bool,
}

impl Entries {
    pub fn push(&mut self, name: &str, folder: bool) {
        if self.names.last().is_none_or(|names| names.len() + name.len() > names.capacity()) {
            self.names.push(String::with_capacity(NAMES_LEN.max(name.len())));
        }
        let index = self.names.len() - 1;
        let names = &mut self.names[index];
        let (at, len) = (names.len() as u16, name.len() as u16);
        names.push_str(name);
        self.places.push(Place { names: index as u16, at, len, folder });
    }

    pub fn len(&self) -> usize {
        self.places.len()
    }

    pub fn is_empty(&self) -> bool {
        self.places.is_empty()
    }

    /// 名前の長さの合計 (バイト)。
    pub fn name_bytes(&self) -> usize {
        self.names.iter().map(String::len).sum()
    }

    /// フォルダを先にして、名前の順に並べる。
    pub fn sort(&mut self) {
        let Self { names, places } = self;
        places.sort_unstable_by(|a, b| {
            b.folder.cmp(&a.folder).then_with(|| a.entry(names).name.cmp(b.entry(names).name))
        });
    }

    fn get(&self, index: usize) -> Option<Entry<'_>> {
        self.places.get(index).map(|place| place.entry(&self.names))
    }

    pub fn iter(&self) -> impl Iterator<Item = Entry<'_>> {
        self.places.iter().map(|place| place.entry(&self.names))
    }
}

impl Place {
    fn entry(self, names: &[String]) -> Entry<'_> {
        let at = usize::from(self.at);
        let name = &names[usize::from(self.names)][at..at + usize::from(self.len)];
        Entry { name, folder: self.folder }
    }
}

/// 一覧で選んだこと。パスは保管フォルダからの相対。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Picked {
    File(String),
    Folder(String),
    /// このフォルダに新しく作る。
    New,
    /// 保管フォルダ全体から探す。
    FindAll,
    Rename(String),
    Trash(String),
    /// フォルダを選んでいるので、名前を変えることも消すこともできない。
    NotFile,
    Close,
}

/// 本文の場所に出すファイルの一覧。1 画面に 1 つのフォルダを出す。
pub struct Picker {
    dir: String,
    entries: Entries,
    selected: usize,
    top: usize,
    truncated: bool,
}

impl Picker {
    pub(crate) fn new(dir: &str, entries: Entries, selected: usize, truncated: bool) -> Self {
        Self { dir: dir.into(), entries, selected, top: 0, truncated }
    }

    /// 保管フォルダの直下なら空。
    pub fn dir(&self) -> &str {
        &self.dir
    }

    pub fn entries(&self) -> impl Iterator<Item = Entry<'_>> {
        self.entries.iter()
    }

    pub fn selected(&self) -> Option<Entry<'_>> {
        self.entries.get(self.selected)
    }

    /// 選んでいるものがなくなったときに、代わりに選ぶもの。
    pub fn neighbor(&self) -> Option<String> {
        let next = self.entries.get(self.selected + 1);
        let entry = next.or_else(|| self.entries.get(self.selected.checked_sub(1)?))?;
        Some(join(&self.dir, entry.name))
    }

    pub fn handle(&mut self, event: KeyEvent) -> Option<Picked> {
        let step = if event.shift { EDITOR_ROWS - 1 } else { 1 };
        let last = self.entries.len().saturating_sub(1);
        match event.key {
            Key::Up => self.selected = self.selected.saturating_sub(step),
            Key::Down => self.selected = (self.selected + step).min(last),
            Key::Home => self.selected = 0,
            Key::End => self.selected = last,
            Key::Enter | Key::Right => {
                let entry = self.selected()?;
                let path = join(&self.dir, entry.name);
                return Some(if entry.folder { Picked::Folder(path) } else { Picked::File(path) });
            }
            Key::Left | Key::Backspace if !self.dir.is_empty() => {
                return Some(Picked::Folder(parent(&self.dir).into()));
            }
            Key::Char('n') => return Some(Picked::New),
            Key::Char('f') => return Some(Picked::FindAll),
            Key::Char(c @ ('r' | 'd')) => {
                let entry = self.selected()?;
                let path = join(&self.dir, entry.name);
                return Some(match c {
                    _ if entry.folder => Picked::NotFile,
                    'r' => Picked::Rename(path),
                    _ => Picked::Trash(path),
                });
            }
            Key::Esc => return Some(Picked::Close),
            _ => {}
        }
        None
    }

    pub fn render(&mut self, grid: &mut Grid<EDITOR_ROWS>) {
        self.top = self.top.clamp((self.selected + 1).saturating_sub(EDITOR_ROWS), self.selected);
        for (row, entry) in self.entries.iter().skip(self.top).take(EDITOR_ROWS).enumerate() {
            let selected = self.top + row == self.selected;
            let style = if selected { Style::Reverse } else { Style::Normal };
            let col = grid.put_str(row, 0, entry.name, style);
            if entry.folder {
                grid.put(row, col, '/', style);
            }
        }
        if self.entries.is_empty() {
            grid.put_str(0, 0, "ファイルがありません", Style::Normal);
        }
    }

    pub fn render_help(&self, grid: &mut Grid<DOCK_ROWS>) {
        let help = if self.truncated && self.selected + 1 == self.entries.len() {
            "多いので、一部だけを出しています"
        } else {
            "↑↓:選ぶ Enter:開く n:新規 Esc:戻る"
        };
        grid.put_str(0, 0, help, Style::Normal);
        let mut col = 0;
        if !self.entries.is_empty() {
            let more = if self.truncated { "+" } else { "" };
            let count = format!("{}/{}{more} ", self.selected + 1, self.entries.len());
            col = grid.put_str(1, 0, &count, Style::Normal);
        }
        if self.selected().is_some_and(|e| !e.folder) {
            col = grid.put_str(1, col, "r:名前 d:消す ", Style::Normal);
        }
        col = grid.put_str(1, col, "f:全検索 ", Style::Normal);
        if !self.dir.is_empty() {
            grid.put_str(1, col, "←:上", Style::Normal);
        }
    }
}
