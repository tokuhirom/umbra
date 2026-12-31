use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use umbra_ed::{COLS, DOCK_ROWS, Editor, Found, Grid, Rect, Screen, Style, char_cells};
use umbra_files::{Finder, Found as FoundFile, MAX_LEN, Picked, Picker, file_name, parent, stem};
use umbra_hal::{Key, KeyEvent};
use umbra_ime::{Converter, Ime, Mode, State};

use crate::prompt::{Prompt, PromptKind};
use crate::{Keymap, Status};

/// アプリの外側で実行する処理。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Effect {
    Save,
    Sync,
    /// 保存してから終わる。
    Quit,
    /// 保存できないと知ったうえで終わる。
    QuitWithoutSaving,
    /// フォルダの一覧を出す。
    List(String),
    /// 保存してから、ほかのファイルに切り替える。
    Open(String),
    /// 新しいファイルを作って切り替える。
    Create {
        dir: String,
        name: String,
    },
    /// 保存してから、保管フォルダ全体から探す。
    FindAll(String),
    /// 保存してからファイルを開き、最初に見つかる場所に移る。
    OpenFound {
        path: String,
        query: String,
    },
    /// ファイルの名前を変える。
    Rename {
        path: String,
        name: String,
    },
    /// ファイルをゴミ箱に移す。
    Trash(String),
    /// ペアリングの数字が、相手の画面と同じだったか。
    Paired(bool),
    /// ユーザー辞書に登録する。
    AddWord {
        reading: String,
        surface: String,
    },
    /// ユーザー辞書を本文と同じように開く。
    OpenWords,
}

/// 検索で見つけた場所を順に見ている状態。
struct Search {
    query: String,
    found: Found,
    /// 検索を始めたときのカーソル。
    origin: usize,
}

pub struct App<C> {
    /// 開いているファイル。まだ名前がなければ空。
    path: String,
    editor: Editor,
    ime: Ime<C>,
    keymap: Keymap,
    command_bar: bool,
    /// 開いている間は、打った文字が本文ではなくここに入る。
    prompt: Option<Prompt>,
    search: Option<Search>,
    picker: Option<Picker>,
    /// 保管フォルダ全体の検索。一覧の上に重ねて出す。
    finder: Option<Finder>,
    /// 消してよいかを尋ねているファイル。
    trashing: Option<String>,
    /// 相手の画面と同じかを尋ねている、ペアリングの数字。
    pairing: Option<u32>,
    last_query: String,
    /// ドックに出す一時的なメッセージ。次のキーで消える。
    notice: Option<String>,
    /// 保存できずに終われなかった。
    unsaved_warning: bool,
    status: Status,
    shown: Screen,
}

impl<C: Converter> App<C> {
    pub fn new(path: &str, text: &str, converter: C) -> Self {
        let mut editor = Editor::new(text);
        // 書いている途中で足りなくならないよう、本文の場所は初めに全部取っておく
        editor.reserve(MAX_LEN);
        Self {
            path: path.into(),
            editor,
            ime: Ime::new(converter),
            keymap: Keymap::default(),
            command_bar: false,
            prompt: None,
            search: None,
            picker: None,
            finder: None,
            trashing: None,
            pairing: None,
            last_query: String::new(),
            notice: None,
            unsaved_warning: false,
            status: Status::default(),
            shown: Screen::default(),
        }
    }

    pub fn editor(&self) -> &Editor {
        &self.editor
    }

    pub fn editor_mut(&mut self) -> &mut Editor {
        &mut self.editor
    }

    pub fn ime(&self) -> &Ime<C> {
        &self.ime
    }

    pub fn ime_mut(&mut self) -> &mut Ime<C> {
        &mut self.ime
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

    /// 最上部に出している同期、電池、時計。
    pub fn status(&self) -> Status {
        self.status
    }

    pub fn set_status(&mut self, status: Status) {
        self.status = status;
    }

    pub fn picker(&self) -> Option<&Picker> {
        self.picker.as_ref()
    }

    pub fn notice(&self) -> Option<&str> {
        self.notice.as_deref()
    }

    pub fn notify(&mut self, message: &str) {
        self.notice = Some(message.into());
    }

    /// 相手の画面と同じ数字かを尋ねる。`None` なら、尋ねるのをやめる。
    pub(crate) fn ask_pairing(&mut self, number: Option<u32>) {
        self.pairing = number;
    }

    pub(crate) fn is_asking_pairing(&self) -> bool {
        self.pairing.is_some()
    }

    pub fn path(&self) -> &str {
        &self.path
    }

    /// 本文を `path` に保存し終えた。
    pub fn mark_saved(&mut self, path: &str) {
        self.editor.mark_saved();
        self.path = path.into();
    }

    /// 開いていたファイルがなくなったので、名前のない空の文章にする。
    pub fn clear(&mut self) {
        let _ = self.editor.load(0, |_| Ok::<_, ()>(()));
        self.path.clear();
    }

    /// 本文を `path` のものに入れ替え終えた。IME の状態は残る。
    pub fn mark_opened(&mut self, path: &str) {
        self.path = path.into();
        self.prompt = None;
        self.search = None;
        self.picker = None;
        self.finder = None;
    }

    /// 本文が入れ替わったので、見つけた場所を忘れる。
    pub fn end_search(&mut self) {
        self.search = None;
    }

    /// 保管フォルダ全体から探し始める。[`Finder::step`] を呼んで進める。
    pub fn find_all(&mut self, query: &str) {
        self.prompt = None;
        self.finder = Some(Finder::new(query));
    }

    pub fn finder(&self) -> Option<&Finder> {
        self.finder.as_ref()
    }

    pub fn finder_mut(&mut self) -> Option<&mut Finder> {
        self.finder.as_mut()
    }

    /// 本文の先頭から探し、最初の場所に移る。
    pub fn find_first(&mut self, query: &str) {
        self.find_from(query.into(), 0);
    }

    /// 新しい一覧を読む前に、前の一覧の分のメモリを空ける。
    pub(crate) fn drop_files(&mut self) {
        self.picker = None;
    }

    pub fn show_files(&mut self, picker: Picker) {
        self.prompt = None;
        self.picker = Some(picker);
    }

    /// 保存できないので終わらず、捨ててよいかを尋ねる。
    pub fn warn_unsaved(&mut self) {
        self.command_bar = true;
        self.unsaved_warning = true;
    }

    pub fn handle(&mut self, event: KeyEvent) -> Option<Effect> {
        if self.pairing.is_some() {
            // 打っている途中に急に尋ねるので、日本語を打つときに使わないキーで答える
            let same = match event.key {
                Key::Char('=') => true,
                Key::Esc => false,
                _ => return None,
            };
            self.pairing = None;
            return Some(Effect::Paired(same));
        }
        self.notice = None;
        if self.command_bar {
            return self.handle_command(event.key);
        }
        if let Some(path) = self.trashing.take() {
            return (event.key == Key::Char('y')).then_some(Effect::Trash(path));
        }
        if self.search.is_some() && self.handle_search(event.key) {
            return None;
        }
        if self.prompt.is_none()
            && let Some(finder) = &mut self.finder
        {
            match finder.handle(event)? {
                FoundFile::File(path) => {
                    let query = finder.query().into();
                    return Some(Effect::OpenFound { path, query });
                }
                FoundFile::Close => self.finder = None,
            }
            return None;
        }
        if self.prompt.is_none() && self.picker.is_some() {
            return self.handle_picker(event);
        }
        let before = self.ime.state();
        let action = self.keymap.action(event, before);
        let spelling = self.prompt.as_ref().is_some_and(|p| p.kind == PromptKind::Word);
        self.ime.set_learning(!spelling);
        let response = action.map(|a| self.ime.handle(a));
        if self.ime.state() != State::Converting {
            self.keymap = Keymap::default();
        }
        if let Some(text) = response.as_ref().and_then(|r| r.commit.as_deref()) {
            match &mut self.prompt {
                Some(prompt) => prompt.text.push_str(text),
                None => self.insert(text),
            }
        }
        if before == State::Idle && !response.is_some_and(|r| r.consumed) {
            match self.prompt {
                Some(_) => return self.edit_prompt(event.key),
                None => self.edit(event.key),
            }
        }
        None
    }

    fn insert(&mut self, text: &str) {
        if self.editor.buffer().len() + text.len() > MAX_LEN {
            self.notify("長さの上限です。続きは別のファイルへ");
        } else {
            self.editor.insert(text);
        }
    }

    /// IME が使わなかったキーを本文に適用する。
    fn edit(&mut self, key: Key) {
        let ed = &mut self.editor;
        match key {
            Key::Char(c) => self.insert(c.encode_utf8(&mut [0; 4])),
            Key::Enter => self.insert("\n"),
            Key::Tab => self.insert("\t"),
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
    fn edit_prompt(&mut self, key: Key) -> Option<Effect> {
        let prompt = self.prompt.as_mut()?;
        match key {
            Key::Char(c) => prompt.text.push(c),
            Key::Backspace => {
                prompt.text.pop();
            }
            Key::Esc => self.prompt = None,
            Key::Enter => match &prompt.kind {
                PromptKind::Find => {
                    let query = core::mem::take(&mut prompt.text);
                    self.start_search(query);
                }
                PromptKind::FindAll => {
                    let query = core::mem::take(&mut prompt.text);
                    let query = if query.is_empty() { self.last_query.clone() } else { query };
                    if !query.is_empty() {
                        self.last_query.clone_from(&query);
                        return Some(Effect::FindAll(query));
                    }
                }
                // 作れなければ打ち直せるように、開いたままにする
                PromptKind::NewFile { dir } => {
                    return Some(Effect::Create { dir: dir.clone(), name: prompt.text.clone() });
                }
                PromptKind::Rename { path } => {
                    return Some(Effect::Rename { path: path.clone(), name: prompt.text.clone() });
                }
                PromptKind::Word if prompt.text.is_empty() => {
                    self.prompt = None;
                    return Some(Effect::OpenWords);
                }
                PromptKind::Word => {
                    let surface = core::mem::take(&mut prompt.text);
                    prompt.kind = PromptKind::WordReading { surface };
                }
                PromptKind::WordReading { .. } if !is_reading(&prompt.text) => {
                    self.notify("読みをひらがなで打ってください");
                }
                PromptKind::WordReading { surface } => {
                    let (reading, surface) = (prompt.text.clone(), surface.clone());
                    self.prompt = None;
                    return Some(Effect::AddWord { reading, surface });
                }
            },
            _ => {}
        }
        None
    }

    fn handle_picker(&mut self, event: KeyEvent) -> Option<Effect> {
        let picker = self.picker.as_mut()?;
        match picker.handle(event)? {
            Picked::File(path) if path != self.path => return Some(Effect::Open(path)),
            Picked::File(_) | Picked::Close => self.picker = None,
            Picked::Folder(dir) => return Some(Effect::List(dir)),
            Picked::New => {
                let dir = picker.dir().into();
                self.prompt = Some(Prompt::new(PromptKind::NewFile { dir }));
            }
            Picked::FindAll => self.prompt = Some(Prompt::new(PromptKind::FindAll)),
            Picked::Rename(path) => {
                let text = stem(&path).into();
                self.prompt = Some(Prompt { kind: PromptKind::Rename { path }, text });
            }
            Picked::Trash(path) => self.trashing = Some(path),
            Picked::NotFile => self.notify("フォルダは消せず、名前も変えられません"),
        }
        None
    }

    /// 空なら前と同じ語を探す。
    fn start_search(&mut self, query: String) {
        let query = if query.is_empty() { self.last_query.clone() } else { query };
        if query.is_empty() {
            return;
        }
        self.last_query.clone_from(&query);
        self.find_from(query, self.editor.cursor());
    }

    fn find_from(&mut self, query: String, from: usize) {
        let origin = self.editor.cursor();
        match self.editor.find(&query, from, false) {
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
        let unsaved_warning = core::mem::take(&mut self.unsaved_warning);
        self.command_bar = false;
        match key {
            Key::Char('s') => return Some(Effect::Save),
            Key::Char('f') => self.prompt = Some(Prompt::new(PromptKind::Find)),
            Key::Char('o') => return Some(Effect::List(parent(&self.path).into())),
            Key::Char('n') => {
                let dir = parent(&self.path).into();
                self.prompt = Some(Prompt::new(PromptKind::NewFile { dir }));
            }
            Key::Char('w') => self.prompt = Some(Prompt::new(PromptKind::Word)),
            Key::Char('y') => return Some(Effect::Sync),
            Key::Char('q') if unsaved_warning => return Some(Effect::QuitWithoutSaving),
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
        match (&mut self.finder, &mut self.picker) {
            (Some(finder), _) => finder.render(&mut screen.editor),
            (None, Some(picker)) => picker.render(&mut screen.editor),
            (None, None) => self.editor.render(&mut screen.editor),
        }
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
        let right = format!(" {mode} {}", self.status.text());
        let left = COLS - width(&right);
        if let Some(prompt) = &self.prompt {
            let col = grid.put_str(0, 0, prompt.kind.label(), Style::Normal);
            let col = grid.put_str(0, col, tail(&prompt.text, left - col), Style::Normal);
            grid.set_caret(0, col);
        } else if let Some(finder) = &self.finder {
            let col = grid.put_str(0, 0, "全検索: ", Style::Normal);
            grid.put_str(0, col, head(finder.query(), left - col), Style::Normal);
        } else if let Some(picker) = &self.picker {
            let col = grid.put_str(0, 0, "ファイル: ", Style::Normal);
            grid.put_str(0, col, tail(picker.dir(), left - col), Style::Normal);
        } else {
            let mark = if self.editor.is_modified() { "*" } else { "" };
            let name = if self.path.is_empty() { "(無題)" } else { file_name(&self.path) };
            let col = grid.put_str(0, 0, head(name, left - mark.len()), Style::Normal);
            grid.put_str(0, col, mark, Style::Normal);
        }
        grid.put_str(0, left, &right, Style::Normal);
    }

    fn draw_dock(&self, grid: &mut Grid<DOCK_ROWS>) {
        if let Some(number) = self.pairing {
            let (first, last) = (number / 1000, number % 1000);
            let line = format!("スマホに {first:03} {last:03} と出ていますか?");
            grid.put_str(0, 0, &line, Style::Normal);
            grid.put_str(1, 0, "=:同じ (スマホも許可する) Esc:やめる", Style::Normal);
        } else if self.unsaved_warning {
            grid.put_str(0, 0, "保存できません。終わると文章が消えます", Style::Normal);
            grid.put_str(1, 0, "q:捨てて終了 s:保存 Esc:戻る", Style::Normal);
        } else if self.command_bar {
            grid.put_str(0, 0, "s:保存 o:ファイル n:新規 f:検索 w:単語", Style::Normal);
            grid.put_str(1, 0, "u:取消 r:やり直す y:同期 q:終了 Esc:戻る", Style::Normal);
        } else if let Some(path) = &self.trashing {
            let name = head(file_name(path), COLS - width("「」を消しますか?"));
            grid.put_str(0, 0, &format!("「{name}」を消しますか?"), Style::Normal);
            grid.put_str(1, 0, "y:消す (.trash に移す) Esc:やめる", Style::Normal);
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
            if prompt.kind == PromptKind::Word {
                let hint =
                    if prompt.text.is_empty() { "登録した語を開く" } else { "読みへ" };
                grid.put_str(0, 0, "登録する語を打ってください", Style::Normal);
                grid.put_str(1, 0, &format!("Enter:{hint} Esc:やめる"), Style::Normal);
            } else if let PromptKind::WordReading { surface } = &prompt.kind {
                grid.put_str(0, 0, head(surface, COLS), Style::Normal);
                grid.put_str(1, 0, "Enter:登録 Esc:やめる", Style::Normal);
            } else if let PromptKind::NewFile { dir } = &prompt.kind {
                grid.put_str(0, 0, "Enter:作る Esc:やめる", Style::Normal);
                let place = if dir.is_empty() { "" } else { " フォルダ: " };
                let hint = if prompt.text.is_empty() { "空なら「無題」" } else { "" };
                grid.put_str(1, 0, &format!("{hint}{place}{dir}"), Style::Normal);
            } else if let PromptKind::Rename { path } = &prompt.kind {
                grid.put_str(0, 0, "Enter:変える Esc:やめる", Style::Normal);
                grid.put_str(1, 0, &format!("今の名前: {}", file_name(path)), Style::Normal);
            } else if prompt.text.is_empty() && !self.last_query.is_empty() {
                let line = format!("Enter:前と同じ語 {}", self.last_query);
                grid.put_str(0, 0, &line, Style::Normal);
                grid.put_str(1, 0, "Esc:やめる", Style::Normal);
            } else {
                grid.put_str(0, 0, "Enter:探す Esc:やめる", Style::Normal);
            }
        } else if let Some(finder) = &self.finder {
            finder.render_help(grid);
        } else if let Some(picker) = &self.picker {
            picker.render_help(grid);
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

fn is_reading(text: &str) -> bool {
    !text.is_empty() && text.chars().all(|c| matches!(c, 'ぁ'..='ゖ' | 'ァ'..='ヶ' | 'ー'))
}

/// `cols` に収まる先頭の部分。
fn head(text: &str, cols: usize) -> &str {
    let mut chars = text.chars();
    while width(chars.as_str()) > cols {
        chars.next_back();
    }
    chars.as_str()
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
