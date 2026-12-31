use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use umbra_ed::{Editor, GapBuffer};
use umbra_hal::{Stat, Storage};

use crate::lines::read_lines;
use crate::name::{NameError, is_text, join, normalize, numbered, parent, renamed};
use crate::picker::{Entries, Picker};

/// 開ける本文の長さ (バイト)。日本語で約 4 万字。
///
/// 本文の場所は起動したときに 1 つだけ確保して使い回す。RP2350 の RAM に、変換や BLE と一緒に収まる長さ
/// にしてある。
pub const MAX_LEN: usize = 128 * 1024;
const UNTITLED: &str = "無題.md";
/// 最近開いたファイルとカーソルの位置。`.` で始まるので一覧に出ない。
const RECENT_PATH: &str = ".umbra/recent";
const MAX_RECENT: usize = 20;
/// 消したファイルを移す場所。Android 側の保存先でも同じ名前にする。
const TRASH: &str = ".trash";
/// 一覧に出す数と、名前の長さの合計 (バイト) の上限。RAM を使いすぎないようにする。
const MAX_ENTRIES: usize = 1000;
const MAX_NAME_BYTES: usize = 32 * 1024;
/// 確かめるときに 1 回で読む長さ。
const CHUNK: usize = 512;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OpenError<E> {
    Missing,
    /// UTF-8 ではない。直して開くと元の内容を壊すので開かない。
    NotText,
    /// [`MAX_LEN`] を超える。値は長さ。
    TooLarge(u64),
    /// 途中までしか読めない。開いて保存すると残りが消えるので開かない。
    Incomplete,
    /// 今の本文がファイルに残っていると確かめられないので、手放さなかった。
    NotKept,
    /// 今の本文を手放したあとに、開くファイルも元のファイルも読めなくなった。元の本文はファイルにある。
    Lost,
    Storage(E),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CreateError<E> {
    Name(NameError),
    Exists,
    Storage(E),
}

struct Current {
    path: String,
    /// 最後に読み書きしたときの状態。まだファイルがなければ `None`。
    stat: Option<Stat>,
}

/// 保管フォルダと、いま開いているファイル。
pub struct Shelf<S> {
    storage: S,
    /// 名前のない文章を書いている間は `None`。
    current: Option<Current>,
    /// (パス, カーソル)。新しい順。
    recent: Vec<(String, usize)>,
    keep_recent: bool,
}

impl<S: Storage> Shelf<S> {
    pub fn new(storage: S) -> Self {
        Self { storage, current: None, recent: Vec::new(), keep_recent: false }
    }

    pub fn storage(&mut self) -> &mut S {
        &mut self.storage
    }

    /// 開いているファイル。名前のない文章なら空。
    pub fn path(&self) -> &str {
        self.current.as_ref().map_or("", |c| &c.path)
    }

    /// 前回最後に開いていたファイルを開く。以後、開いているファイルを次回のために記録する。
    pub fn resume(&mut self, editor: &mut Editor) -> bool {
        self.keep_recent = true;
        let mut recent = Vec::new();
        let read = read_lines(&mut self.storage, RECENT_PATH, &mut |line| {
            if let Some((cursor, path)) = line.split_once('\t')
                && let Ok(cursor) = cursor.parse()
            {
                recent.push((String::from(path), cursor));
            }
            recent.len() < MAX_RECENT
        });
        self.recent = recent;
        let Some((path, _)) = self.recent.first() else { return false };
        let path = path.clone();
        read.is_ok() && self.check(&path).is_ok() && self.load(&path, editor).is_ok()
    }

    /// `path` を開き、`editor` の本文と入れ替える。
    ///
    /// 本文を 2 つ同時に RAM に置かないよう、今の本文は先に手放す。その前に、`path` が読めることと、
    /// 今の本文がファイルに残っていることを確かめ、どちらかがだめなら何も変えない。それでも読めなければ、
    /// 元のファイルを開き直す。今の本文は保存してあること。
    pub fn open(&mut self, path: &str, editor: &mut Editor) -> Result<(), OpenError<S::Error>> {
        self.check(path)?;
        self.keep(editor.buffer())?;
        let was_empty = editor.buffer().is_empty();
        let old = self.current.take();
        let Err(error) = self.load(path, editor) else { return Ok(()) };
        if was_empty {
            self.current = old;
            return Err(error);
        }
        match old {
            Some(old) if self.load(&old.path, editor).is_ok() => Err(error),
            _ => Err(OpenError::Lost),
        }
    }

    /// `path` を終わりまで読み、開けるものかを確かめる。
    fn check(&mut self, path: &str) -> Result<(), OpenError<S::Error>> {
        let len = self.len_of(path)?;
        let mut chunk = [0; CHUNK];
        // 前の回で途中までだった文字の長さ。`chunk` の先頭に残してある
        let mut kept = 0;
        let mut offset = 0;
        while offset < len as u64 {
            let end = kept + (len - offset as usize).min(CHUNK - kept);
            let n = self
                .storage
                .read(path, offset, &mut chunk[kept..end])
                .map_err(OpenError::Storage)?;
            if n == 0 {
                return Err(OpenError::Incomplete);
            }
            offset += n as u64;
            let filled = kept + n;
            let valid = match core::str::from_utf8(&chunk[..filled]) {
                Ok(_) => filled,
                Err(e) if e.error_len().is_none() => e.valid_up_to(),
                Err(_) => return Err(OpenError::NotText),
            };
            chunk.copy_within(valid..filled, 0);
            kept = filled - valid;
        }
        if kept == 0 { Ok(()) } else { Err(OpenError::NotText) }
    }

    fn len_of(&mut self, path: &str) -> Result<usize, OpenError<S::Error>> {
        let stat = self.storage.stat(path).map_err(OpenError::Storage)?;
        match stat.ok_or(OpenError::Missing)?.len {
            len if len > MAX_LEN as u64 => Err(OpenError::TooLarge(len)),
            len => Ok(len as usize),
        }
    }

    /// 保存してある今の本文を、手放してもファイルから読み直せるようにする。
    fn keep(&mut self, text: &GapBuffer) -> Result<(), OpenError<S::Error>> {
        if text.is_empty() {
            return Ok(());
        }
        let Some(current) = &self.current else { return Err(OpenError::NotKept) };
        let now = self.storage.stat(&current.path).map_err(OpenError::Storage)?;
        if now.is_some() && now != current.stat {
            // 保存したあとに、ほかで書き換えられた。新しいのはファイルのほう
            return Ok(());
        }
        if now.is_none() {
            // 保存したあとに消えた。今の本文しか残っていない
            self.save(text).map_err(OpenError::Storage)?;
        }
        if self.matches(text).map_err(OpenError::Storage)? {
            Ok(())
        } else {
            Err(OpenError::NotKept)
        }
    }

    /// 開いているファイルを読み直し、`text` と同じかを確かめる。
    fn matches(&mut self, text: &GapBuffer) -> Result<bool, S::Error> {
        let Some(current) = &self.current else { return Ok(false) };
        let mut chunk = [0; CHUNK];
        let mut offset = 0;
        let (head, tail) = text.as_slices();
        for mut part in [head, tail] {
            while !part.is_empty() {
                let want = part.len().min(CHUNK);
                let n = self.storage.read(&current.path, offset, &mut chunk[..want])?;
                if n == 0 || chunk[..n] != part[..n] {
                    return Ok(false);
                }
                offset += n as u64;
                part = &part[n..];
            }
        }
        Ok(self.storage.read(&current.path, offset, &mut chunk[..1])? == 0)
    }

    /// `path` を `editor` に読み込む。失敗したら本文は空になる。
    fn load(&mut self, path: &str, editor: &mut Editor) -> Result<(), OpenError<S::Error>> {
        // 読む間に書き換えられたら保存のときに気付けるよう、先に調べる
        let stat = self.storage.stat(path).map_err(OpenError::Storage)?;
        let len = self.len_of(path)?;
        let storage = &mut self.storage;
        let valid = editor.load(len, |bytes| {
            let mut filled = 0;
            while filled < bytes.len() {
                match storage.read(path, filled as u64, &mut bytes[filled..]) {
                    Ok(0) => return Err(OpenError::Incomplete),
                    Ok(n) => filled += n,
                    Err(e) => return Err(OpenError::Storage(e)),
                }
            }
            Ok(())
        })?;
        if !valid {
            return Err(OpenError::NotText);
        }
        editor.set_cursor(self.recent.iter().find(|r| r.0 == path).map_or(0, |r| r.1));
        self.current = Some(Current { path: path.into(), stat });
        Ok(())
    }

    /// まだないファイルを、空の本文で開く。保存するまでファイルは作らない。
    pub fn open_new(&mut self, path: &str) {
        self.current = Some(Current { path: path.into(), stat: None });
    }

    /// 空のファイルを作り、そのパスを返す。開くのは [`Shelf::open`]。名前が空なら「無題」にする。
    pub fn create(&mut self, dir: &str, name: &str) -> Result<String, CreateError<S::Error>> {
        let name = normalize(name).map_err(CreateError::Name)?;
        if name.is_empty() {
            return self.create_numbered(&join(dir, UNTITLED), 1).map_err(CreateError::Storage);
        }
        let path = join(dir, &name);
        match self.storage.create(&path) {
            Ok(true) => Ok(path),
            Ok(false) => Err(CreateError::Exists),
            Err(e) => Err(CreateError::Storage(e)),
        }
    }

    /// `path` に、空いている番号を付けて作る。1 番は番号なし。
    fn create_numbered(&mut self, path: &str, first: usize) -> Result<String, S::Error> {
        let mut number = first;
        loop {
            let path = if number == 1 { path.into() } else { numbered(path, number) };
            if self.storage.create(&path)? {
                return Ok(path);
            }
            number += 1;
        }
    }

    /// 同じフォルダの中で名前を変え、新しいパスを返す。開いているファイルなら、以後は新しい名前に保存する。
    pub fn rename(&mut self, path: &str, name: &str) -> Result<String, CreateError<S::Error>> {
        if name.trim().is_empty() {
            return Ok(path.into());
        }
        let to = renamed(path, name).map_err(CreateError::Name)?;
        if to == path {
            return Ok(to);
        }
        // 大文字と小文字だけの違いは、FAT では同じ名前になる
        if to.to_lowercase() == path.to_lowercase() {
            return Err(CreateError::Exists);
        }
        if !self.relocate(path, &to).map_err(CreateError::Storage)? {
            return Err(CreateError::Exists);
        }
        for recent in self.recent.iter_mut().filter(|r| r.0 == path) {
            recent.0.clone_from(&to);
        }
        self.write_recent();
        Ok(to)
    }

    /// `path` をゴミ箱に移す。開いているファイルなら、以後は名前のない文章になる。
    pub fn trash(&mut self, path: &str) -> Result<(), S::Error> {
        let place = join(TRASH, path);
        let mut to = place.clone();
        let mut number = 1;
        while !self.relocate(path, &to)? {
            number += 1;
            to = numbered(&place, number);
        }
        if self.path() == to {
            self.current = None;
        }
        self.recent.retain(|r| r.0 != path);
        self.write_recent();
        Ok(())
    }

    /// 開いているファイルを、カーソルの位置を変えずに読み直す。読めなければ、名前のない文章になる。
    pub fn reload(&mut self, editor: &mut Editor) -> bool {
        let cursor = editor.cursor();
        let Some(current) = self.current.take() else { return false };
        let loaded = self.load(&current.path, editor).is_ok();
        if loaded {
            editor.set_cursor(cursor);
        }
        loaded
    }

    /// `path` が、ほかの操作でなくなった。
    pub fn forget(&mut self, path: &str) {
        self.current.take_if(|current| current.path.to_lowercase() == path.to_lowercase());
        self.recent.retain(|r| r.0 != path);
        self.write_recent();
    }

    /// 開いているファイルを移しても、ほかで書き換えられたと間違えないようにする。
    fn relocate(&mut self, from: &str, to: &str) -> Result<bool, S::Error> {
        let before = self.storage.stat(from)?;
        if !self.storage.rename(from, to)? {
            return Ok(false);
        }
        let after = self.storage.stat(to).unwrap_or(None);
        if let Some(current) = self.current.as_mut().filter(|c| c.path == from) {
            current.path = to.into();
            if before == current.stat {
                current.stat = after;
            }
        }
        Ok(true)
    }

    /// 本文を書き込む。
    ///
    /// 名前のない文章には「無題」と付ける。ほかで書き換えられたファイルは上書きせず、別の名前に保存して
    /// そちらに移る。どちらも [`Shelf::path`] が変わる。
    pub fn save(&mut self, text: &GapBuffer) -> Result<(), S::Error> {
        let path = match &self.current {
            None => self.move_to_new(UNTITLED, 1)?,
            Some(current) => {
                let path = current.path.clone();
                let now = self.storage.stat(&path)?;
                // 消えていたら、同じ名前で書き直す
                if now.is_none() || now == current.stat {
                    path
                } else {
                    self.move_to_new(&path, 2)?
                }
            }
        };
        let (head, tail) = text.as_slices();
        self.storage.replace(&path, &[head, tail])?;
        let stat = self.storage.stat(&path)?;
        self.current = Some(Current { path, stat });
        Ok(())
    }

    /// 番号を付けた空のファイルに移る。続く書き込みが失敗しても、次は同じファイルに書く。
    fn move_to_new(&mut self, path: &str, first: usize) -> Result<String, S::Error> {
        let path = self.create_numbered(path, first)?;
        let stat = self.storage.stat(&path)?;
        self.current = Some(Current { path: path.clone(), stat });
        Ok(path)
    }

    /// 開いているファイルのカーソルの位置を覚える。文章ではないので、書けなくても知らせない。
    pub fn remember(&mut self, cursor: usize) {
        let Some(current) = &self.current else { return };
        if self.recent.first().is_some_and(|r| r.0 == current.path && r.1 == cursor) {
            return;
        }
        self.recent.retain(|r| r.0 != current.path);
        self.recent.insert(0, (current.path.clone(), cursor));
        self.recent.truncate(MAX_RECENT);
        self.write_recent();
    }

    fn write_recent(&mut self) {
        if self.keep_recent {
            let lines: String =
                self.recent.iter().map(|(path, cursor)| format!("{cursor}\t{path}\n")).collect();
            let _ = self.storage.replace(RECENT_PATH, &[lines.as_bytes()]);
        }
    }

    /// `dir` のフォルダと文章のファイル。開いているファイルか、出てきたフォルダを選んだ状態にする。
    pub fn list(&mut self, dir: &str, from: &str) -> Result<Picker, S::Error> {
        let mut entries = Entries::default();
        let mut truncated = false;
        self.storage.list(dir, &mut |name, folder| {
            if name.starts_with('.') || !(folder || is_text(name)) {
                return;
            }
            if entries.len() == MAX_ENTRIES || entries.name_bytes() + name.len() > MAX_NAME_BYTES {
                truncated = true;
                return;
            }
            entries.push(name, folder);
        })?;
        entries.sort();
        let from = if parent(from) == dir { from } else { self.path() };
        let selected = entries.iter().position(|e| join(dir, e.name) == from);
        Ok(Picker::new(dir, entries, selected.unwrap_or(0), truncated))
    }
}
