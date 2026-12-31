//! Undo と Redo の履歴。

use alloc::string::String;
use alloc::vec::Vec;

/// 履歴に残すテキスト量の既定の上限。
const DEFAULT_LIMIT: usize = 16 * 1024;
/// 履歴に残す操作の数の上限。1 文字ずつ消し続けても、RAM を使いすぎないようにする。
const MAX_EDITS: usize = 2048;
/// 続けて打った文字を 1 つの操作にまとめる長さの上限 (バイト)。
const MAX_JOINED: usize = 1024;

/// `at` にあった `removed` を `inserted` に置き換える操作。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Edit {
    pub at: usize,
    pub removed: String,
    pub inserted: String,
}

/// 操作の場所と長さ。テキストは [`History::text`] にある。
#[derive(Debug, Clone, Copy)]
struct Record {
    at: u32,
    removed: u32,
    inserted: u32,
}

impl Record {
    fn len(self) -> usize {
        (self.removed + self.inserted) as usize
    }
}

/// 操作を古い順に並べたもの。戻した操作も、やり直せるように後ろに残す。
///
/// 操作ごとにメモリを確保しないので、使う量の上限が決まり、ヒープも細切れにならない。
pub(crate) struct History {
    records: Vec<Record>,
    /// 操作ごとに、消したものと入れたものを続けて並べたテキスト。
    text: String,
    /// 先頭から何個の操作が、いまの本文に反映されているか。
    done: usize,
    /// そのテキストの長さ。
    done_len: usize,
    limit: usize,
}

impl Default for History {
    fn default() -> Self {
        Self {
            records: Vec::new(),
            text: String::new(),
            done: 0,
            done_len: 0,
            limit: DEFAULT_LIMIT,
        }
    }
}

impl History {
    /// テキスト量の上限 (バイト)。超えたら古いものから捨てる。
    pub fn set_limit(&mut self, bytes: usize) {
        self.limit = bytes;
    }

    pub fn clear(&mut self) {
        *self = Self { limit: self.limit, ..Self::default() };
    }

    /// 新しい操作を加える。戻してあった操作は、やり直せなくなる。
    pub fn push(&mut self, at: usize, removed: &str, inserted: &str) {
        self.records.truncate(self.done);
        self.text.truncate(self.done_len);
        self.drop_old(removed.len() + inserted.len(), MAX_EDITS - 1);
        if removed.len() + inserted.len() <= self.limit {
            self.push_text(removed);
            self.push_text(inserted);
            let (removed, inserted) = (removed.len() as u32, inserted.len() as u32);
            self.records.push(Record { at: at as u32, removed, inserted });
        }
        self.done = self.records.len();
        self.done_len = self.text.len();
    }

    /// 最後の操作で入れたものの後ろに `inserted` を足す。足せなければ偽。
    pub fn join(&mut self, inserted: &str) -> bool {
        let last = self.records.last().filter(|_| self.done == self.records.len());
        if last.is_none_or(|last| last.len() + inserted.len() > MAX_JOINED.min(self.limit)) {
            return false;
        }
        self.drop_old(inserted.len(), MAX_EDITS);
        let Some(last) = self.records.last_mut() else { return false };
        last.inserted += inserted.len() as u32;
        self.push_text(inserted);
        self.done = self.records.len();
        self.done_len = self.text.len();
        true
    }

    /// 上限より大きな場所は取らない。足した後も上限を超えないこと。
    fn push_text(&mut self, text: &str) {
        let len = self.text.len() + text.len();
        if len > self.text.capacity() {
            let capacity = (self.text.capacity() * 2).clamp(len, self.limit);
            self.text.reserve_exact(capacity - self.text.len());
        }
        self.text.push_str(text);
    }

    /// `len` バイトを足しても上限を超えず、操作が `max` 個以下になるまで、古いものを捨てる。
    fn drop_old(&mut self, len: usize, max: usize) {
        let (mut count, mut bytes) = (0, 0);
        for record in &self.records {
            if self.text.len() - bytes + len <= self.limit && self.records.len() - count <= max {
                break;
            }
            count += 1;
            bytes += record.len();
        }
        self.records.drain(..count);
        self.text.drain(..bytes);
    }

    /// 最後の操作を戻し、それを打ち消す操作を返す。
    pub fn undo(&mut self) -> Option<Edit> {
        self.done = self.done.checked_sub(1)?;
        let record = self.records[self.done];
        let end = self.done_len;
        self.done_len -= record.len();
        let (removed, inserted) = self.text[self.done_len..end].split_at(record.removed as usize);
        Some(Edit { at: record.at as usize, removed: inserted.into(), inserted: removed.into() })
    }

    /// 戻した操作のうち、最後のものを返す。
    pub fn redo(&mut self) -> Option<Edit> {
        let record = *self.records.get(self.done)?;
        let start = self.done_len;
        self.done += 1;
        self.done_len += record.len();
        let (removed, inserted) = self.text[start..self.done_len].split_at(record.removed as usize);
        Some(Edit { at: record.at as usize, removed: removed.into(), inserted: inserted.into() })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn many_small_edits_stay_within_the_limit() {
        let mut history = History::default();
        for at in 0..10_000 {
            history.push(at, "あ", "");
        }
        let count = core::iter::from_fn(|| history.undo()).count();
        assert_eq!(count, MAX_EDITS);
        let edit = history.redo().unwrap();
        assert_eq!((edit.at, edit.removed.as_str()), (10_000 - MAX_EDITS, "あ"));
        assert!(history.text.capacity() <= DEFAULT_LIMIT);
    }

    #[test]
    fn a_long_run_of_typing_is_split() {
        let mut history = History::default();
        history.push(0, "", "a");
        for at in 1..5 * DEFAULT_LIMIT {
            if !history.join("a") {
                history.push(at, "", "a");
            }
        }
        // 上限に達したあとも、まとめて戻せる
        assert!(history.text.len() <= DEFAULT_LIMIT);
        assert_eq!(history.undo().unwrap().removed.len(), MAX_JOINED);
        assert_eq!(history.undo().unwrap().removed.len(), MAX_JOINED);
    }

    #[test]
    fn an_edit_over_the_limit_clears_the_history() {
        let mut history = History::default();
        history.set_limit(5);
        history.push(0, "", "abc");
        history.push(3, "", "abcdef");
        assert_eq!(history.undo(), None);
    }
}
