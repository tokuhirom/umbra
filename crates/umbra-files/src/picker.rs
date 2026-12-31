use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use umbra_ed::{DOCK_ROWS, EDITOR_ROWS, Grid, Style};
use umbra_hal::{Key, KeyEvent};

use crate::name::{join, parent};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub folder: bool,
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
    entries: Vec<Entry>,
    selected: usize,
    top: usize,
    truncated: bool,
}

impl Picker {
    pub(crate) fn new(dir: &str, entries: Vec<Entry>, selected: usize, truncated: bool) -> Self {
        Self { dir: dir.into(), entries, selected, top: 0, truncated }
    }

    /// 保管フォルダの直下なら空。
    pub fn dir(&self) -> &str {
        &self.dir
    }

    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    pub fn selected(&self) -> Option<&Entry> {
        self.entries.get(self.selected)
    }

    /// 選んでいるものがなくなったときに、代わりに選ぶもの。
    pub fn neighbor(&self) -> Option<String> {
        let next = self.entries.get(self.selected + 1);
        let entry = next.or_else(|| self.entries.get(self.selected.checked_sub(1)?))?;
        Some(join(&self.dir, &entry.name))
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
                let path = join(&self.dir, &entry.name);
                return Some(if entry.folder { Picked::Folder(path) } else { Picked::File(path) });
            }
            Key::Left | Key::Backspace if !self.dir.is_empty() => {
                return Some(Picked::Folder(parent(&self.dir).into()));
            }
            Key::Char('n') => return Some(Picked::New),
            Key::Char('f') => return Some(Picked::FindAll),
            Key::Char(c @ ('r' | 'd')) => {
                let entry = self.selected()?;
                let path = join(&self.dir, &entry.name);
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
        for (row, entry) in self.entries[self.top..].iter().take(EDITOR_ROWS).enumerate() {
            let selected = self.top + row == self.selected;
            let style = if selected { Style::Reverse } else { Style::Normal };
            let col = grid.put_str(row, 0, &entry.name, style);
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
