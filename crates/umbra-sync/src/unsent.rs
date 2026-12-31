use alloc::string::String;
use alloc::vec::Vec;
use core::fmt::Write;

use umbra_hal::Storage;

use crate::head::{is_safe_path, is_same_name};
use crate::sha256::{Digest, digest_file};

const PATH: &str = ".umbra/unsent";
const DELETED_MARK: &str = ",deleted";
/// 届いたか分からない内容を覚える数。
const MAX_UNSURE: usize = 7;
/// 一覧を読むときに 1 回で読む長さ。
const CHUNK: usize = 512;
/// 一覧を書くときに、1 つにまとめる長さ。長い文字列 1 つにすると、伸ばすたびに倍の場所が要る。
const PIECE: usize = 4 * 1024;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Entry {
    pub path: String,
    /// 書き始める前の内容。前に届けたものか、カードにもとからあったもの。新しい原稿なら `None`。
    pub base: Option<Digest>,
    /// 最後まで送ったが、届いたか分からない内容。古い順。
    pub unsure: Vec<Digest>,
    /// カードから消した。同じ名前のファイルがまたできていれば、ふつうの原稿として送る。
    /// 書く前に電源が落ちるかもしれないので、書き始めても偽には戻さない。
    pub deleted: bool,
    /// 書き換えるたびに変わる値。送っている間に変わったことに気付くため。
    pub revision: u32,
}

impl Entry {
    /// `digest` の内容を、もう送らなくてよいか。
    pub fn settled(&self, digest: &Digest) -> bool {
        self.unsure.is_empty() && self.base.as_ref() == Some(digest)
    }

    /// 相手が持っているかもしれないか。
    pub fn may_be_there(&self) -> bool {
        self.base.is_some() || !self.unsure.is_empty()
    }

    /// `digest` を送るときに、相手が上書きするか消してよい内容。
    pub fn known(&self, digest: &Digest) -> Vec<Digest> {
        self.base.iter().chain(&self.unsure).filter(|&d| d != digest).copied().collect()
    }
}

/// まだ届いたと確かめていない原稿の一覧。カードの `.umbra/unsent` に置く。
///
/// 1 行に 1 件で、`base` (なければ `-`) と `unsure` の SHA-256 (16 進、`,` 区切り)、タブ、パスの順。
/// 消した原稿には、SHA-256 の並びの後に `deleted` を足す。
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
        let mut line = Vec::new();
        let mut chunk = [0; CHUNK];
        let mut offset = 0;
        // 件数が多いと長いので、1 行ずつ読む
        while offset < stat.len {
            let n = storage.read(PATH, offset, &mut chunk)?;
            if n == 0 {
                break;
            }
            offset += n as u64;
            for part in chunk[..n].split_inclusive(|&b| b == b'\n') {
                line.extend_from_slice(part);
                if line.pop_if(|b| *b == b'\n').is_some() {
                    unsent.read_line(&line);
                    line.clear();
                }
            }
        }
        unsent.read_line(&line);
        Ok(unsent)
    }

    fn read_line(&mut self, line: &[u8]) {
        let Ok(line) = core::str::from_utf8(line) else { return };
        let Some((known, path)) = line.split_once('\t') else { return };
        if is_safe_path(path) {
            // 読めない値は捨てる。相手側で別の名前になるだけで、失うものはない
            let mut digests = known.split(',').map(parse_digest);
            self.revision += 1;
            self.entries.push(Entry {
                path: path.into(),
                base: digests.next().flatten(),
                unsure: digests.flatten().collect(),
                deleted: known.ends_with(DELETED_MARK),
                revision: self.revision,
            });
        }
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
        if let Some(index) = self.find(path) {
            self.revision += 1;
            self.entries[index].revision = self.revision;
            if self.stale {
                self.write(storage)?;
            }
            return Ok(true);
        }
        let before = digest_file(storage, path);
        self.add(path, before.as_ref().ok().and_then(|b| *b).map(|(digest, _)| digest));
        self.write(storage)?;
        before.map(|_| true)
    }

    /// 原稿を `from` から `to` に移す直前に呼ぶ。`to` にはまだファイルがないこと。
    ///
    /// 新しい名前で送ることと、前の名前を消したことを、この順に加える。送れないパスの分は加えないので、
    /// `.` で始まるフォルダに移せば、消したことだけを伝える。移すのに失敗しても、カードの中身を見て送るので
    /// 害はない。
    pub fn rename<S: Storage>(
        &mut self,
        storage: &mut S,
        from: &str,
        to: &str,
    ) -> Result<(), S::Error> {
        let old = match self.find(from) {
            Some(index) => Some(self.entries.remove(index)),
            None if is_safe_path(from) => {
                // 読めなければ、相手側に残るだけで、失うものはない
                let digest = digest_file(storage, from).ok().flatten().map(|(digest, _)| digest);
                Some(Entry { path: from.into(), base: digest, ..Entry::default() })
            }
            None => None,
        };
        if is_safe_path(to) {
            self.add(to, None);
        }
        // 一度も送っていない原稿でも加える。移す前に電源が落ちて、カードに残っているかもしれない
        if let Some(old) = old {
            self.revision += 1;
            self.entries.push(Entry { deleted: true, revision: self.revision, ..old });
        }
        self.write(storage)
    }

    fn find(&self, path: &str) -> Option<usize> {
        self.entries.iter().position(|e| e.path == path)
    }

    /// `path` をこれから書く原稿として加える。`base` は、カードにいまある内容。
    fn add(&mut self, path: &str, base: Option<Digest>) {
        self.revision += 1;
        // スマホは大文字と小文字を区別しない。別の原稿として扱うと、新しい名前で書いた後に、同じファイルを
        // 前の名前で消してしまう
        let same = |e: &Entry| {
            e.path == path || e.deleted && base.is_none() && is_same_name(&e.path, path)
        };
        match self.entries.iter_mut().find(|e| same(e)) {
            Some(entry) => {
                entry.path = path.into();
                entry.revision = self.revision;
            }
            None => self.entries.push(Entry {
                path: path.into(),
                base,
                revision: self.revision,
                ..Entry::default()
            }),
        }
    }

    /// カードにもとからある原稿を、相手に知らせるために加える。相手が何を持っているかは分からない。
    pub(crate) fn announce<S: Storage>(
        &mut self,
        storage: &mut S,
        paths: &[&str],
    ) -> Result<(), S::Error> {
        let before = self.entries.len();
        for path in paths {
            if self.entries.iter().any(|e| is_same_name(&e.path, path)) {
                continue;
            }
            // 相手も持っているかもしれない。送る前に消したら、そのことを伝える
            if let Some((digest, _)) = digest_file(storage, path)? {
                self.add(path, None);
                if let Some(entry) = self.entries.last_mut() {
                    entry.unsure.push(digest);
                }
            }
        }
        if self.entries.len() > before { self.write(storage) } else { Ok(()) }
    }

    /// カードと相手が同じ内容になった。
    pub(crate) fn forget<S: Storage>(
        &mut self,
        storage: &mut S,
        path: &str,
    ) -> Result<(), S::Error> {
        let before = self.entries.len();
        self.entries.retain(|e| !is_same_name(&e.path, path));
        if self.entries.len() < before { self.write(storage) } else { Ok(()) }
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
        path: &str,
        digest: Digest,
    ) -> Result<(), S::Error> {
        let Some(index) = self.find(path) else { return Ok(()) };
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

    /// 相手が `digest` を保存したか、`None` なら消した。その後に書き換えていれば、続きを送るために残す。
    pub(crate) fn delivered<S: Storage>(
        &mut self,
        storage: &mut S,
        path: &str,
        digest: Option<Digest>,
        revision: u32,
    ) -> Result<(), S::Error> {
        let Some(index) = self.find(path) else { return Ok(()) };
        if self.entries[index].revision == revision {
            return self.remove(storage, index);
        }
        self.entries[index].base = digest;
        self.entries[index].unsure.clear();
        // 送っている間に消したのなら、続けてそのことを伝える
        self.entries[index].deleted &= digest.is_some();
        self.write(storage)
    }

    fn write<S: Storage>(&mut self, storage: &mut S) -> Result<(), S::Error> {
        let mut pieces: Vec<String> = Vec::new();
        for entry in &self.entries {
            // SHA-256 1 つで 65 バイト、印とタブと改行で 10 バイトまで
            let len = 65 * (1 + entry.unsure.len()) + 10 + entry.path.len();
            if pieces.last().is_none_or(|p| p.len() + len > p.capacity()) {
                pieces.push(String::with_capacity(PIECE.max(len)));
            }
            let Some(text) = pieces.last_mut() else { continue };
            match &entry.base {
                Some(digest) => push_hex(text, digest),
                None => text.push('-'),
            }
            for digest in &entry.unsure {
                text.push(',');
                push_hex(text, digest);
            }
            if entry.deleted {
                text.push_str(DELETED_MARK);
            }
            text.push('\t');
            text.push_str(&entry.path);
            text.push('\n');
        }
        let pieces: Vec<&[u8]> = pieces.iter().map(String::as_bytes).collect();
        self.stale = true;
        storage.replace(PATH, &pieces)?;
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
