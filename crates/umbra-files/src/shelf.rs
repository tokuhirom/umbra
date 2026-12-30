use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use umbra_ed::GapBuffer;
use umbra_hal::{Stat, Storage};

use crate::name::{NameError, is_text, join, normalize, numbered, parent};
use crate::picker::{Entry, Picker};

/// 開ける本文の長さ (バイト)。日本語で約 4 万字。
///
/// 切り替えるときは前後 2 つの本文が RAM に並ぶので、RP2350 の 520KB に収まる長さにしてある。
pub const MAX_LEN: usize = 128 * 1024;
const UNTITLED: &str = "無題.md";
/// 最近開いたファイルとカーソルの位置。`.` で始まるので一覧にも Obsidian にも出ない。
const RECENT_PATH: &str = ".umbra/recent";
const MAX_RECENT: usize = 20;
/// 一覧に出す数の上限。名前だけで数十 KB の RAM を使う。
const MAX_ENTRIES: usize = 1000;

pub struct Document {
    pub path: String,
    pub text: String,
    pub cursor: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OpenError<E> {
    Missing,
    /// UTF-8 ではない。直して開くと元の内容を壊すので開かない。
    NotText,
    TooLarge,
    /// 途中までしか読めない。開いて保存すると残りが消えるので開かない。
    Incomplete,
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
    pub fn resume(&mut self) -> Option<Document> {
        self.keep_recent = true;
        let text = self.read_text(RECENT_PATH).ok()?;
        self.recent = text
            .lines()
            .filter_map(|line| {
                let (cursor, path) = line.split_once('\t')?;
                Some((path.into(), cursor.parse().ok()?))
            })
            .take(MAX_RECENT)
            .collect();
        let path = self.recent.first()?.0.clone();
        self.open(&path).ok()
    }

    /// 開けなければ、いま開いているファイルのままにする。
    pub fn open(&mut self, path: &str) -> Result<Document, OpenError<S::Error>> {
        // 読む間に書き換えられたら保存のときに気付けるよう、先に調べる
        let stat = self.storage.stat(path).map_err(OpenError::Storage)?;
        let text = self.read_text(path)?;
        let cursor = self.recent.iter().find(|r| r.0 == path).map_or(0, |r| r.1);
        self.current = Some(Current { path: path.into(), stat });
        Ok(Document { path: path.into(), text, cursor })
    }

    /// まだないファイルを、空の本文で開く。保存するまでファイルは作らない。
    pub fn open_new(&mut self, path: &str) {
        self.current = Some(Current { path: path.into(), stat: None });
    }

    fn read_text(&mut self, path: &str) -> Result<String, OpenError<S::Error>> {
        let stat = self.storage.stat(path).map_err(OpenError::Storage)?;
        let len = stat.ok_or(OpenError::Missing)?.len;
        if len > MAX_LEN as u64 {
            return Err(OpenError::TooLarge);
        }
        let mut bytes = vec![0; len as usize];
        let mut filled = 0;
        while filled < bytes.len() {
            let n = self
                .storage
                .read(path, filled as u64, &mut bytes[filled..])
                .map_err(OpenError::Storage)?;
            if n == 0 {
                return Err(OpenError::Incomplete);
            }
            filled += n;
        }
        String::from_utf8(bytes).map_err(|_| OpenError::NotText)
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
        if self.keep_recent {
            let lines: String =
                self.recent.iter().map(|(path, cursor)| format!("{cursor}\t{path}\n")).collect();
            let _ = self.storage.replace(RECENT_PATH, &[lines.as_bytes()]);
        }
    }

    /// `dir` のフォルダと文章のファイル。開いているファイルか、出てきたフォルダを選んだ状態にする。
    pub fn list(&mut self, dir: &str, from: &str) -> Result<Picker, S::Error> {
        let mut entries = Vec::new();
        let mut truncated = false;
        self.storage.list(dir, &mut |name, folder| {
            if name.starts_with('.') || !(folder || is_text(name)) {
                return;
            }
            if entries.len() == MAX_ENTRIES {
                truncated = true;
                return;
            }
            entries.push(Entry { name: name.into(), folder });
        })?;
        entries.sort_unstable_by(|a, b| b.folder.cmp(&a.folder).then_with(|| a.name.cmp(&b.name)));
        let from = if parent(from) == dir { from } else { self.path() };
        let selected = entries.iter().position(|e| join(dir, &e.name) == from);
        Ok(Picker::new(dir, entries, selected.unwrap_or(0), truncated))
    }
}
