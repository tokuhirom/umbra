use umbra_ed::{COLS, DOCK_ROWS, Editor, Found, Grid, Rect, Screen, Style, char_cells};
use umbra_hal::{Key, KeyEvent};
use umbra_ime::{Converter, Ime, Mode, State};

use crate::Keymap;
use crate::prompt::{Prompt, PromptKind};

/// アプリの外側で実行する処理。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Effect {
    Save,
    Sync,
    Quit,
}

/// 検索で見つけた場所を順に見ている状態。
struct Search {
    query: String,
    found: Found,
    /// 検索を始めたときのカーソル。
    origin: usize,
}

pub struct App<C> {
    file_name: String,
    editor: Editor,
    ime: Ime<C>,
    keymap: Keymap,
    command_bar: bool,
    /// 開いている間は、打った文字が本文ではなくここに入る。
    prompt: Option<Prompt>,
    search: Option<Search>,
    last_query: String,
    /// ドックに出す一時的なメッセージ。次のキーで消える。
    notice: Option<String>,
    quit_warned: bool,
    shown: Screen,
}

impl<C: Converter> App<C> {
    pub fn new(file_name: &str, text: &str, converter: C) -> Self {
        Self {
            file_name: file_name.into(),
            editor: Editor::new(text),
            ime: Ime::new(converter),
            keymap: Keymap::default(),
            command_bar: false,
            prompt: None,
            search: None,
            last_query: String::new(),
            notice: None,
            quit_warned: false,
            shown: Screen::default(),
        }
    }

    pub fn editor(&self) -> &Editor {
        &self.editor
    }

    pub fn ime(&self) -> &Ime<C> {
        &self.ime
    }

    /// 変換方式や辞書を取り替える。変換中なら同じ読みを変換し直す。
    pub fn set_converter(&mut self, converter: C) {
        self.ime.set_converter(converter);
        self.keymap = Keymap::default();
    }

    /// 最後に [`App::refresh`] した画面。
    pub fn screen(&self) -> &Screen {
        &self.shown
    }

    pub fn notify(&mut self, message: &str) {
        self.notice = Some(message.into());
    }

    pub fn mark_saved(&mut self) {
        self.editor.mark_saved();
        self.notify("保存しました");
    }

    pub fn handle(&mut self, event: KeyEvent) -> Option<Effect> {
        self.notice = None;
        if self.command_bar {
            return self.handle_command(event.key);
        }
        if self.search.is_some() && self.handle_search(event.key) {
            return None;
        }
        let before = self.ime.state();
        let action = self.keymap.action(event, before);
        let response = action.map(|a| self.ime.handle(a));
        if self.ime.state() != State::Converting {
            self.keymap = Keymap::default();
        }
        if let Some(text) = response.as_ref().and_then(|r| r.commit.as_deref()) {
            match &mut self.prompt {
                Some(prompt) => prompt.text.push_str(text),
                None => self.editor.insert(text),
            }
        }
        if before == State::Idle && !response.is_some_and(|r| r.consumed) {
            match self.prompt {
                Some(_) => self.edit_prompt(event.key),
                None => self.edit(event.key),
            }
        }
        None
    }

    /// IME が使わなかったキーを本文に適用する。
    fn edit(&mut self, key: Key) {
        let ed = &mut self.editor;
        match key {
            Key::Char(c) => ed.insert(c.encode_utf8(&mut [0; 4])),
            Key::Enter => ed.insert("\n"),
            Key::Tab => ed.insert("\t"),
            Key::Esc => self.command_bar = true,
            Key::Backspace => ed.backspace(),
            Key::Delete => ed.delete(),
            Key::Up => ed.up(),
            Key::Down => ed.down(),
            Key::Left => ed.left(),
            Key::Right => ed.right(),
            Key::Home => ed.home(),
            Key::End => ed.end(),
            Key::F(_) => {}
        }
    }

    /// IME が使わなかったキーを入力欄に適用する。
    fn edit_prompt(&mut self, key: Key) {
        let Some(prompt) = &mut self.prompt else { return };
        match key {
            Key::Char(c) => prompt.text.push(c),
            Key::Backspace => {
                prompt.text.pop();
            }
            Key::Esc => self.prompt = None,
            Key::Enter => match prompt.kind {
                PromptKind::Find => {
                    let query = std::mem::take(&mut prompt.text);
                    self.start_search(query);
                }
            },
            _ => {}
        }
    }

    /// 空なら前と同じ語を探す。
    fn start_search(&mut self, query: String) {
        let query = if query.is_empty() { self.last_query.clone() } else { query };
        if query.is_empty() {
            return;
        }
        self.last_query.clone_from(&query);
        let origin = self.editor.cursor();
        match self.editor.find(&query, origin, false) {
            Some(found) => {
                self.prompt = None;
                self.search = Some(Search { query, found, origin });
            }
            None => self.notify(&format!("見つかりません: {query}")),
        }
    }

    /// 検索の操作なら真。ほかのキーは検索を終えて、本文への操作として扱う。
    fn handle_search(&mut self, key: Key) -> bool {
        let Some(mut search) = self.search.take() else { return false };
        let at = search.found.at;
        let found = match key {
            Key::Down | Key::Right => self.editor.find(&search.query, at + 1, false),
            Key::Up | Key::Left => self.editor.find(&search.query, at, true),
            Key::Esc => {
                self.editor.set_cursor(search.origin);
                return true;
            }
            _ => {
                self.editor.clear_highlight();
                return key == Key::Enter;
            }
        };
        if let Some(found) = found {
            search.found = found;
            self.search = Some(search);
        }
        true
    }

    fn handle_command(&mut self, key: Key) -> Option<Effect> {
        let quit_warned = std::mem::take(&mut self.quit_warned);
        self.command_bar = false;
        match key {
            Key::Char('s') => return Some(Effect::Save),
            Key::Char('f') => self.prompt = Some(Prompt::new(PromptKind::Find)),
            Key::Char('y') => return Some(Effect::Sync),
            Key::Char('q') if self.editor.is_modified() && !quit_warned => {
                self.command_bar = true;
                self.quit_warned = true;
            }
            Key::Char('q') => return Some(Effect::Quit),
            // 続けて戻せるようにコマンドバーを開いたままにする
            Key::Char('u') => {
                self.editor.undo();
                self.command_bar = true;
            }
            Key::Char('r') => {
                self.editor.redo();
                self.command_bar = true;
            }
            Key::Esc => {}
            _ => self.command_bar = true,
        }
        None
    }

    /// 画面を組み立て直し、前回から変わった矩形を返す。
    pub fn refresh(&mut self) -> Vec<Rect> {
        let mut screen = Screen::default();
        self.editor.render(&mut screen.editor);
        self.draw_status(&mut screen.status);
        if self.prompt.is_some() {
            screen.editor.hide_caret();
        }
        self.draw_dock(&mut screen.dock);
        let dirty = screen.diff(&self.shown);
        self.shown = screen;
        dirty
    }

    fn draw_status(&self, grid: &mut Grid<1>) {
        let mode = match self.ime.mode() {
            _ if self.keymap.is_resizing() => "伸縮",
            Mode::Hiragana => "あ",
            Mode::Direct => "A",
        };
        // BLE と電池は実機がないので値なしの表示
        let right = format!(" {mode} BT:- --%");
        let left = COLS - width(&right);
        if let Some(prompt) = &self.prompt {
            let col = grid.put_str(0, 0, prompt.kind.label(), Style::Normal);
            let col = grid.put_str(0, col, tail(&prompt.text, left - col), Style::Normal);
            grid.set_caret(0, col);
        } else {
            let mark = if self.editor.is_modified() { "*" } else { "" };
            let col = grid.put_str(0, 0, &self.file_name, Style::Normal);
            grid.put_str(0, col, mark, Style::Normal);
        }
        grid.put_str(0, left, &right, Style::Normal);
    }

    fn draw_dock(&self, grid: &mut Grid<DOCK_ROWS>) {
        if self.quit_warned {
            grid.put_str(0, 0, "未保存の変更があります", Style::Normal);
            grid.put_str(1, 0, "q:破棄して終了 s:保存 Esc:戻る", Style::Normal);
        } else if self.command_bar {
            grid.put_str(0, 0, "s:保存 f:検索 u:元に戻す r:やり直す", Style::Normal);
            grid.put_str(1, 0, "y:同期 q:終了 Esc:戻る", Style::Normal);
        } else if let Some(notice) = &self.notice {
            grid.put_str(0, 0, notice, Style::Normal);
        } else if self.ime.state() == State::Converting {
            let (segments, focus) = (self.ime.segments(), self.ime.focus());
            let mut surfaces: Vec<&str> = segments.iter().map(|s| s.surface()).collect();
            surfaces.extend(Some(self.ime.rest()).filter(|rest| !rest.is_empty()));
            draw_strip(grid, 0, &surfaces, focus);
            let focused = &segments[focus];
            let candidates: Vec<&str> = focused.candidates.iter().map(String::as_str).collect();
            draw_strip(grid, 1, &candidates, focused.selected);
        } else if let Some(Search { query, found, .. }) = &self.search {
            let wrapped = if found.wrapped { " 端から続けて" } else { "" };
            let line = format!("{}/{}{wrapped} {query}", found.number, found.total);
            grid.put_str(0, 0, &line, Style::Normal);
            grid.put_str(1, 0, "↓:次 ↑:前 Enter:ここで編集 Esc:戻る", Style::Normal);
        } else if let (Some(prompt), State::Idle) = (&self.prompt, self.ime.state()) {
            if prompt.text.is_empty() && !self.last_query.is_empty() {
                let line = format!("Enter:前と同じ語 {}", self.last_query);
                grid.put_str(0, 0, &line, Style::Normal);
                grid.put_str(1, 0, "Esc:やめる", Style::Normal);
            } else {
                grid.put_str(0, 0, "Enter:探す Esc:やめる", Style::Normal);
            }
        } else {
            // 長い読みは末尾が見えるように先頭を切る
            grid.put_str(0, 0, tail(&self.ime.preedit(), COLS), Style::Normal);
        }
    }
}

/// 項目を横に並べ、`selected` を反転する。`selected` が入るまで左側を省く。
fn draw_strip<const ROWS: usize>(
    grid: &mut Grid<ROWS>,
    row: usize,
    items: &[&str],
    selected: usize,
) {
    let mut first = selected;
    let mut used = width(items[selected]);
    while first > 0 && used + 1 + width(items[first - 1]) <= COLS {
        first -= 1;
        used += 1 + width(items[first]);
    }
    let mut col = 0;
    for (i, item) in items.iter().enumerate().skip(first) {
        let style = if i == selected { Style::Reverse } else { Style::Normal };
        col = grid.put_str(row, col, item, style) + 1;
        if col >= COLS {
            break;
        }
    }
}

/// `cols` に収まる末尾の部分。
fn tail(text: &str, cols: usize) -> &str {
    let mut chars = text.chars();
    while width(chars.as_str()) > cols {
        chars.next();
    }
    chars.as_str()
}

fn width(text: &str) -> usize {
    text.chars().fold(0, |col, c| col + char_cells(c, col))
}
