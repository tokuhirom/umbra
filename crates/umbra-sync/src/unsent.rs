use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::fmt::Write;

use umbra_hal::Storage;

use crate::head::is_safe_path;
use crate::sha256::{Digest, digest_file};

const PATH: &str = ".umbra/unsent";
/// 届いたか分からない内容を覚える数。
const MAX_UNSURE: usize = 7;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Entry {
    pub path: String,
    /// 書き始める前の内容。前に届けたものか、カードにもとからあったもの。新しい原稿なら `None`。
    pub base: Option<Digest>,
    /// 最後まで送ったが、届いたか分からない内容。古い順。
    pub unsure: Vec<Digest>,
    /// 書き換えるたびに変わる値。送っている間に変わったことに気付くため。
    pub revision: u32,
}

impl Entry {
    /// `digest` の内容を、もう送らなくてよいか。
    pub fn settled(&self, digest: &Digest) -> bool {
        self.unsure.is_empty() && self.base.as_ref() == Some(digest)
    }

    /// `digest` を送るときに、相手が上書きしてよい内容。
    pub fn known(&self, digest: &Digest) -> Vec<Digest> {
        self.base.iter().chain(&self.unsure).filter(|&d| d != digest).copied().collect()
    }
}

/// まだ届いたと確かめていない原稿の一覧。カードの `.umbra/unsent` に置く。
///
/// 1 行に 1 件で、`base` (なければ `-`) と `unsure` の SHA-256 (16 進、`,` 区切り)、タブ、パスの順。
#[derive(Debug, Default)]
pub struct Unsent {
    entries: Vec<Entry>,
    revision: u32,
    /// 一覧をカードに書けなかった。次の機会に書き直す。
    stale: bool,
}

impl Unsent {
    /// 読めなければエラーにする。空の一覧で続けると、まだ届いていない原稿を忘れてしまう。
    pub fn load<S: Storage>(storage: &mut S) -> Result<Self, S::Error> {
        let mut unsent = Self::default();
        let Some(stat) = storage.stat(PATH)? else { return Ok(unsent) };
        let mut bytes = vec![0; stat.len as usize];
        let mut filled = 0;
        while filled < bytes.len() {
            match storage.read(PATH, filled as u64, &mut bytes[filled..])? {
                0 => break,
                n => filled += n,
            }
        }
        for line in bytes[..filled].split(|&b| b == b'\n') {
            let Ok(line) = core::str::from_utf8(line) else { continue };
            let Some((known, path)) = line.split_once('\t') else { continue };
            if is_safe_path(path) {
                // 読めない値は捨てる。相手側で別の名前になるだけで、失うものはない
                let mut known = known.split(',').map(parse_digest);
                unsent.entries.push(Entry {
                    path: path.into(),
                    base: known.next().flatten(),
                    unsure: known.flatten().collect(),
                    revision: 0,
                });
            }
        }
        Ok(unsent)
    }

    /// 全部届いたと確かめられたか。
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// 原稿を保存する直前に、毎回呼ぶ。
    ///
    /// 保存した後では、元の内容が分からない。失敗しても保存は続けてよい。一覧は次の機会に書き直す。
    /// 送れないパス (`.` で始まるものなど) は加えずに偽を返す。
    pub fn mark<S: Storage>(&mut self, storage: &mut S, path: &str) -> Result<bool, S::Error> {
        if !is_safe_path(path) {
            return Ok(false);
        }
        self.revision += 1;
        if let Some(entry) = self.entries.iter_mut().find(|e| e.path == path) {
            entry.revision = self.revision;
            if self.stale {
                self.write(storage)?;
            }
            return Ok(true);
        }
        let before = digest_file(storage, path);
        self.entries.push(Entry {
            path: path.into(),
            base: before.as_ref().ok().and_then(|b| *b).map(|(digest, _)| digest),
            unsure: Vec::new(),
            revision: self.revision,
        });
        self.write(storage)?;
        before.map(|_| true)
    }

    pub(crate) fn get(&self, index: usize) -> Option<&Entry> {
        self.entries.get(index)
    }

    pub(crate) fn remove<S: Storage>(
        &mut self,
        storage: &mut S,
        index: usize,
    ) -> Result<(), S::Error> {
        self.entries.remove(index);
        self.write(storage)
    }

    /// 最後の断片を送る直前に呼ぶ。返事が届かなくても、相手はこの内容を持っているかもしれない。
    pub(crate) fn may_arrive<S: Storage>(
        &mut self,
        storage: &mut S,
        index: usize,
        digest: Digest,
    ) -> Result<(), S::Error> {
        let unsure = &mut self.entries[index].unsure;
        if !unsure.contains(&digest) {
            if unsure.len() == MAX_UNSURE {
                unsure.remove(0);
            }
            unsure.push(digest);
            self.write(storage)?;
        }
        Ok(())
    }

    /// 相手が `digest` を保存した。その後に書き換えていれば、続きを送るために残す。
    pub(crate) fn delivered<S: Storage>(
        &mut self,
        storage: &mut S,
        index: usize,
        digest: Digest,
        revision: u32,
    ) -> Result<(), S::Error> {
        if self.entries[index].revision == revision {
            return self.remove(storage, index);
        }
        self.entries[index].base = Some(digest);
        self.entries[index].unsure.clear();
        self.write(storage)
    }

    fn write<S: Storage>(&mut self, storage: &mut S) -> Result<(), S::Error> {
        let mut text = String::new();
        for entry in &self.entries {
            match &entry.base {
                Some(digest) => push_hex(&mut text, digest),
                None => text.push('-'),
            }
            for digest in &entry.unsure {
                text.push(',');
                push_hex(&mut text, digest);
            }
            text.push('\t');
            text.push_str(&entry.path);
            text.push('\n');
        }
        self.stale = true;
        storage.replace(PATH, &[text.as_bytes()])?;
        self.stale = false;
        Ok(())
    }
}

pub(crate) fn push_hex(text: &mut String, digest: &Digest) {
    for byte in digest {
        let _ = write!(text, "{byte:02x}");
    }
}

fn parse_digest(hex: &str) -> Option<Digest> {
    let mut digest = [0; 32];
    if hex.len() != 64 || !hex.is_ascii() {
        return None;
    }
    for (i, byte) in digest.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).ok()?;
    }
    Some(digest)
}
