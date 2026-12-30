use alloc::borrow::ToOwned;
use alloc::format;
use alloc::string::String;
use core::time::Duration;

use umbra_files::{CreateError, NameError, OpenError, Shelf, append_line, read_lines};
use umbra_hal::{KeyEvent, Storage};
use umbra_ime::Converter;

use crate::{App, Effect};

/// 変換の学習とユーザー辞書 (ADR 0017)。どちらもタブ区切りのテキスト。
const LEARNED_PATH: &str = ".umbra/learned.tsv";
const WORDS_PATH: &str = ".umbra/words.tsv";

/// 書き換えてから自動で保存するまでの時間。電源が切れたときに失う長さの上限になる。
pub const AUTOSAVE_AFTER: Duration = Duration::from_secs(5);

/// アプリに保管フォルダをつなぎ、保存と切り替えを行う。
///
/// 書き換えた本文は、保存できるまで手放さない。
pub struct Desk<C, S> {
    pub app: App<C>,
    shelf: Shelf<S>,
    /// 保存していない変更に気付いた時刻。
    modified_at: Option<Duration>,
    /// 学習を保存するか。ファイルを 1 つだけ開いたときは、そのフォルダに余計なものを作らない。
    keep_learned: bool,
}

impl<C: Converter, S: Storage> Desk<C, S> {
    /// 前回の続きを開く。なければ、名前のない空の文章で始める。
    pub fn resume(storage: S, converter: C) -> Self {
        let mut desk = Self::with_storage(storage, converter, true);
        if desk.shelf.resume(desk.app.editor_mut()) {
            desk.app.mark_opened(desk.shelf.path());
        }
        desk
    }

    /// `path` を開く。まだなければ、その名前の空の文章で始める。
    pub fn open(storage: S, converter: C, path: &str) -> Result<Self, String> {
        let mut desk = Self::blank(storage, converter);
        match desk.shelf.open(path, desk.app.editor_mut()) {
            Ok(()) => {}
            Err(OpenError::Missing) => desk.shelf.open_new(path),
            Err(e) => return Err(open_error(&e)),
        }
        desk.app.mark_opened(desk.shelf.path());
        Ok(desk)
    }

    /// 名前のない空の文章で始める。
    pub fn blank(storage: S, converter: C) -> Self {
        Self::with_storage(storage, converter, false)
    }

    fn with_storage(storage: S, converter: C, keep_learned: bool) -> Self {
        let app = App::new("", "", converter);
        let shelf = Shelf::new(storage);
        let mut desk = Self { app, shelf, modified_at: None, keep_learned };
        desk.load_learned();
        desk.load_words();
        desk
    }

    fn load_learned(&mut self) {
        let personal = self.app.ime_mut().personal_mut();
        let read = read_lines(self.shelf.storage(), LEARNED_PATH, &mut |line| {
            personal.load_learned(line);
            true
        });
        if read.is_err() {
            // 読めなかったものを、空に近い内容で上書きしない
            self.keep_learned = false;
            self.app.notify("変換の学習を読めません");
        }
    }

    fn load_words(&mut self) {
        let personal = self.app.ime_mut().personal_mut();
        personal.clear_words();
        let mut full = false;
        let read = read_lines(self.shelf.storage(), WORDS_PATH, &mut |line| {
            full = !personal.load_word(line);
            !full
        });
        if read.is_err() {
            self.app.notify("ユーザー辞書を読めません");
        } else if full {
            self.app.notify("ユーザー辞書が大きすぎます。途中まで使います");
        }
    }

    /// 失敗したら、次に保存するときにまた試す。
    fn save_learned(&mut self) {
        let personal = self.app.ime_mut().personal_mut();
        if self.keep_learned && personal.is_changed() {
            let learned = personal.learned().as_bytes();
            if self.shelf.storage().replace(LEARNED_PATH, &[learned]).is_ok() {
                personal.mark_saved();
            }
        }
    }

    fn add_word(&mut self, reading: &str, surface: &str) {
        // 辞書そのものを開いていたら、書きかけを保存してから足し、開き直す
        let open = self.shelf.path() == WORDS_PATH;
        if open && !self.save() {
            return;
        }
        let personal = self.app.ime_mut().personal_mut();
        let message = if personal.has_word(reading, surface) {
            "登録済みです"
        } else if !personal.add_word(reading, surface) {
            "ユーザー辞書がいっぱいです"
        } else {
            let line = format!("{reading}\t{surface}");
            match append_line(self.shelf.storage(), WORDS_PATH, &line) {
                Ok(()) => "登録しました",
                Err(_) => "登録しましたが、保存できません",
            }
        };
        if open {
            self.switch(WORDS_PATH);
        }
        self.app.notify(message);
    }

    fn open_words(&mut self) {
        // すでにあれば何もしない
        let made = match self.shelf.storage().stat(WORDS_PATH) {
            Ok(None) => self.shelf.storage().replace(WORDS_PATH, &[]).is_ok(),
            other => other.is_ok(),
        };
        if made {
            self.switch(WORDS_PATH);
        } else {
            self.app.notify("ユーザー辞書を開けません");
        }
    }

    pub fn storage(&mut self) -> &mut S {
        self.shelf.storage()
    }

    /// 終了するなら真を返す。
    pub fn handle(&mut self, event: KeyEvent) -> bool {
        match self.app.handle(event) {
            None => {}
            Some(Effect::Sync) => self.app.notify("同期はまだ使えません"),
            Some(Effect::Save) => {
                if self.save() && self.app.notice().is_none() {
                    self.app.notify("保存しました");
                }
                self.shelf.remember(self.app.editor().cursor());
            }
            Some(Effect::Quit) => {
                if self.close() {
                    return true;
                }
                self.app.warn_unsaved();
            }
            Some(Effect::QuitWithoutSaving) => return true,
            Some(Effect::List(dir)) => self.list(&dir),
            Some(Effect::Open(path)) => self.switch(&path),
            Some(Effect::Create { dir, name }) => self.create(&dir, &name),
            Some(Effect::AddWord { reading, surface }) => self.add_word(&reading, &surface),
            Some(Effect::OpenWords) => self.open_words(),
        }
        false
    }

    /// 打っていない間も、ときどき呼ぶ。`now` は任意の起点からの時間。保存を試みたら真を返す。
    pub fn tick(&mut self, now: Duration) -> bool {
        if !self.app.editor().is_modified() {
            self.modified_at = None;
            return false;
        }
        let since = *self.modified_at.get_or_insert(now);
        if now.saturating_sub(since) < AUTOSAVE_AFTER {
            return false;
        }
        // 失敗しても、また同じだけ待ってから試す
        self.modified_at = None;
        self.save();
        true
    }

    /// 書き換えていれば保存する。保存していない変更が残れば偽を返す。
    pub fn save(&mut self) -> bool {
        self.save_learned();
        if !self.app.editor().is_modified() {
            return true;
        }
        let result = self.shelf.save(self.app.editor().buffer());
        if result.is_err() {
            self.app.notify("保存できません。文章は開いたままです");
            return false;
        }
        let old = self.app.path().to_owned();
        self.app.mark_saved(self.shelf.path());
        if !old.is_empty() && old != self.shelf.path() {
            self.app.notify("ほかで変更あり。別の名前で保存しました");
        }
        if self.shelf.path() == WORDS_PATH {
            self.load_words();
        }
        true
    }

    /// 終わる前に、文章とカーソルの位置を保存する。文章を保存できなければ偽を返す。
    pub fn close(&mut self) -> bool {
        let saved = self.save();
        self.shelf.remember(self.app.editor().cursor());
        saved
    }

    fn list(&mut self, dir: &str) {
        let from = self.app.picker().map_or(self.app.path(), |p| p.dir()).to_owned();
        match self.shelf.list(dir, &from) {
            Ok(picker) => self.app.show_files(picker),
            Err(_) => self.app.notify("一覧を読めません"),
        }
    }

    fn switch(&mut self, path: &str) {
        if !self.close() {
            return;
        }
        let old = self.shelf.path().to_owned();
        let result = self.shelf.open(path, self.app.editor_mut());
        // 元のファイルに戻れたときは、一覧や入力欄を開いたままにする
        if result.is_ok() || self.shelf.path() != old {
            self.app.mark_opened(self.shelf.path());
        }
        match result {
            Ok(()) => self.shelf.remember(self.app.editor().cursor()),
            Err(e) => self.app.notify(&open_error(&e)),
        }
    }

    fn create(&mut self, dir: &str, name: &str) {
        if !self.save() {
            return;
        }
        match self.shelf.create(dir, name) {
            Ok(path) => self.switch(&path),
            Err(CreateError::Exists) => self.app.notify("同じ名前のファイルがあります"),
            Err(CreateError::Name(NameError::Forbidden(c))) => {
                self.app.notify(&format!("名前に使えない文字です: {c}"));
            }
            Err(CreateError::Name(NameError::LeadingDot)) => {
                self.app.notify("「.」で始まる名前は使えません");
            }
            Err(CreateError::Name(NameError::TooLong)) => self.app.notify("名前が長すぎます"),
            Err(CreateError::Storage(_)) => self.app.notify("ファイルを作れません"),
        }
    }
}

fn open_error<E>(error: &OpenError<E>) -> String {
    match error {
        OpenError::Missing => "ファイルが見つかりません",
        OpenError::NotText => "UTF-8 の文章ではないので開けません",
        OpenError::TooLarge(len) => {
            return format!("{}KB は大きすぎます (128KB まで)", len.div_ceil(1024));
        }
        OpenError::NotKept => "保存を確かめられないので切り替えません",
        OpenError::Lost => "読めなくなりました。元の文章は保存済みです",
        OpenError::Incomplete | OpenError::Storage(_) => "ファイルを読めません",
    }
    .into()
}
