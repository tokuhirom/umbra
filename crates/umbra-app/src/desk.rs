use alloc::borrow::ToOwned;
use alloc::format;
use alloc::string::String;
use core::time::Duration;

use umbra_files::{
    CreateError, NameError, OpenError, Picker, Shelf, append_line, parent, read_lines,
};
use umbra_hal::{BleLink, KeyEvent, Storage, Time};
use umbra_ime::{Converter, State};

use umbra_sync::is_same_name;

use crate::outgoing::{Change, Outgoing, Tracked};
use crate::{App, Effect};

/// 変換の学習とユーザー辞書 (ADR 0017)。どちらもタブ区切りのテキスト。
const LEARNED_PATH: &str = ".umbra/learned.tsv";
const WORDS_PATH: &str = ".umbra/words.tsv";

/// 書き換えてから自動で保存するまでの時間。電源が切れたときに失う長さの上限になる。
pub const AUTOSAVE_AFTER: Duration = Duration::from_secs(5);

/// アプリに保管フォルダをつなぎ、保存と切り替え、同期を行う。
///
/// 書き換えた本文は、保存できるまで手放さない。
pub struct Desk<C, S> {
    pub app: App<C>,
    shelf: Shelf<Tracked<S>>,
    /// 保存していない変更に気付いた時刻。
    modified_at: Option<Duration>,
    /// 学習を保存するか。ファイルを 1 つだけ開いたときは、そのフォルダに余計なものを作らない。
    keep_learned: bool,
    outgoing: Outgoing,
    /// 相手とつなぐ手段があるか。
    can_link: bool,
    pairing_answer: Option<bool>,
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

    /// `whole` なら、保管フォルダ全体を扱う。`.umbra/` に学習と未送信の一覧を置く。
    fn with_storage(storage: S, converter: C, whole: bool) -> Self {
        let mut desk = Self {
            app: App::new("", "", converter),
            shelf: Shelf::new(Tracked::new(storage, whole)),
            modified_at: None,
            keep_learned: whole,
            outgoing: Outgoing::default(),
            can_link: false,
            pairing_answer: None,
        };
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
        &mut self.shelf.storage().storage
    }

    /// 相手とつなぐ手段があると知らせる。以後、同期の操作を受け付け、最上部に状態を出す。
    ///
    /// ファイルを 1 つだけ開いているときは、未送信の一覧を作らないので同期できない。
    pub fn enable_sync(&mut self) {
        self.can_link = self.shelf.storage().is_enabled();
        self.show_sync();
    }

    /// 相手とつないでほしいか。真の間につなぎ、[`Desk::pump`] を呼び続ける。偽になったら切断する。
    pub fn wants_link(&self) -> bool {
        self.outgoing.is_active()
    }

    /// つながっている間、繰り返し呼ぶ。待たずに戻る。`now` は [`Desk::tick`] と同じ。
    pub fn pump<L: BleLink>(&mut self, now: Duration, link: &mut L) {
        // 書きかけの原稿は、足元のファイルを入れ替えない
        let busy = self.app.editor().is_modified() || self.app.ime().state() != State::Idle;
        let editing = busy.then(|| self.shelf.path().to_owned());
        self.outgoing.pump(now, self.shelf.storage(), link, editing.as_deref());
        if let Some(change) = self.outgoing.change.take() {
            self.apply(&change);
        }
        self.show_sync();
    }

    /// 同期で変わった原稿を開いていたら、画面にも反映する。
    fn apply(&mut self, change: &Change) {
        let (path, removed) = match change {
            Change::Received(path) => (path, false),
            Change::Removed(path) => (path, true),
        };
        if removed {
            self.shelf.forget(path);
        }
        if !is_same_name(self.app.path(), path) {
            return;
        }
        if removed {
            self.app.clear();
            self.app.notify("開いていた原稿は、スマホで消されました");
        } else if !self.shelf.reload(self.app.editor_mut()) {
            self.app.clear();
            self.app.notify("受け取った原稿を開き直せません");
        }
        self.app.end_search();
    }

    /// つながらなかったか、途中で切れた。
    pub fn link_lost(&mut self) {
        self.outgoing.lost();
        self.show_sync();
    }

    /// つながらなかったか、途中で切れた。その理由を画面に出す。
    pub fn link_failed(&mut self, reason: &'static str) {
        if self.wants_link() {
            self.outgoing.fail(reason);
            self.show_sync();
        }
    }

    /// 相手の画面と同じ数字 (6 桁) かを、使う人に尋ねる。`None` なら、尋ねるのをやめる。
    pub fn ask_pairing(&mut self, number: Option<u32>) {
        self.pairing_answer = None;
        self.app.ask_pairing(number);
    }

    pub fn is_asking_pairing(&self) -> bool {
        self.app.is_asking_pairing()
    }

    /// [`Desk::ask_pairing`] への答え。1 回だけ返す。
    pub fn take_pairing_answer(&mut self) -> Option<bool> {
        self.pairing_answer.take()
    }

    /// 最後の同期が失敗したか。送るものがなければ、失敗しても最上部は「送済」のまま。
    pub fn sync_failed(&self) -> bool {
        self.outgoing.failed
    }

    /// 相手から受け取った時刻。1 回だけ返す。すぐに時計を合わせること。
    pub fn take_time(&mut self) -> Option<Time> {
        self.outgoing.time.take()
    }

    fn start_sync(&mut self) {
        if !self.can_link {
            self.app.notify("ここでは同期できません");
        } else if self.wants_link() {
            self.app.notify("同期しています");
        } else if self.save() {
            self.outgoing.start();
            self.app.notify("スマホを探しています");
        }
    }

    fn show_sync(&mut self) {
        if !self.can_link {
            return;
        }
        let modified = self.app.editor().is_modified();
        let mut status = self.app.status();
        status.sync = self.outgoing.state(self.shelf.storage(), modified);
        self.app.set_status(status);
        // 変換の候補を隠さないよう、打ち終わるまで待つ
        if self.app.ime().state() == State::Idle
            && let Some(report) = self.outgoing.report.take()
        {
            self.app.notify(report);
        }
    }

    /// 終了するなら真を返す。
    pub fn handle(&mut self, event: KeyEvent) -> bool {
        let quit = self.handle_key(event);
        self.show_sync();
        quit
    }

    fn handle_key(&mut self, event: KeyEvent) -> bool {
        match self.app.handle(event) {
            None => {}
            Some(Effect::Sync) => self.start_sync(),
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
            Some(Effect::FindAll(query)) => {
                // 保存できなくても、ほかのファイルは探せる
                self.save();
                self.app.find_all(&query);
            }
            Some(Effect::OpenFound { path, query }) => {
                if path == self.shelf.path() {
                    self.app.mark_opened(&path);
                } else {
                    self.switch(&path);
                }
                if self.shelf.path() == path && self.app.finder().is_none() {
                    self.app.find_first(&query);
                }
            }
            Some(Effect::Rename { path, name }) => self.rename(&path, &name),
            Some(Effect::Trash(path)) => self.trash(&path),
            Some(Effect::Paired(same)) => self.pairing_answer = Some(same),
            Some(Effect::AddWord { reading, surface }) => self.add_word(&reading, &surface),
            Some(Effect::OpenWords) => self.open_words(),
        }
        false
    }

    /// 保管フォルダ全体から探している途中か。真の間は [`Desk::tick`] を続けて呼ぶと早く終わる。
    pub fn is_searching(&self) -> bool {
        self.app.finder().is_some_and(|finder| !finder.is_done())
    }

    /// 打っていない間も、ときどき呼ぶ。`now` は任意の起点からの時間。画面が変わりうるなら真を返す。
    pub fn tick(&mut self, now: Duration) -> bool {
        let searching = self.search();
        self.autosave(now) || searching
    }

    /// 全体の検索を少し進める。
    pub fn search(&mut self) -> bool {
        let searching = self.is_searching();
        if let Some(finder) = self.app.finder_mut() {
            finder.step(self.shelf.storage());
        }
        searching
    }

    /// 保存を試みたら真を返す。
    fn autosave(&mut self, now: Duration) -> bool {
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
        self.show_sync();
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
        self.app.drop_files();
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
            Err(e) => self.app.notify(&name_error(&e, "ファイルを作れません")),
        }
    }

    fn rename(&mut self, path: &str, name: &str) {
        if !self.save() {
            return;
        }
        match self.shelf.rename(path, name) {
            Ok(path) => {
                self.app.mark_saved(self.shelf.path());
                self.relist(&path);
            }
            // 打ち直せるように、入力欄を開いたままにする
            Err(e) => self.app.notify(&name_error(&e, "名前を変えられません")),
        }
    }

    fn trash(&mut self, path: &str) {
        if !self.save() {
            return;
        }
        let next = self.app.picker().and_then(Picker::neighbor);
        let open = self.shelf.path() == path;
        if self.shelf.trash(path).is_err() {
            return self.app.notify("消せません");
        }
        if open {
            self.app.clear();
        }
        self.relist(&next.unwrap_or_else(|| path.into()));
        if self.app.notice().is_none() {
            self.app.notify("ゴミ箱 (.trash) に移しました");
        }
    }

    /// 一覧を出し直し、`path` を選んだ状態にする。
    fn relist(&mut self, path: &str) {
        self.app.drop_files();
        match self.shelf.list(parent(path), path) {
            Ok(picker) => self.app.show_files(picker),
            Err(_) => {
                self.app.mark_opened(self.shelf.path());
                self.app.notify("一覧を読めません");
            }
        }
    }
}

fn name_error<E>(error: &CreateError<E>, storage: &str) -> String {
    match error {
        CreateError::Exists => "同じ名前のファイルがあります",
        CreateError::Name(NameError::Forbidden(c)) => {
            return format!("名前に使えない文字です: {c}");
        }
        CreateError::Name(NameError::LeadingDot) => "「.」で始まる名前は使えません",
        CreateError::Name(NameError::TooLong) => "名前が長すぎます",
        CreateError::Storage(_) => storage,
    }
    .into()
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
