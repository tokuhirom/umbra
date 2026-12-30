use alloc::collections::VecDeque;
use alloc::string::String;
use alloc::vec::Vec;
use core::cell::Cell;

use crate::buffer::GapBuffer;
use crate::layout::{Row, char_cells, wrap_paragraph};
use crate::screen::{COLS, EDITOR_ROWS, Grid, Style};

/// Undo 履歴に残すテキスト量の既定の上限。PSRAM がなくても収まる量にしてある。
const DEFAULT_UNDO_LIMIT: usize = 16 * 1024;

/// `at` にあった `removed` を `inserted` に置き換えた記録。
#[derive(Debug, Clone)]
struct Edit {
    at: usize,
    removed: String,
    inserted: String,
}

impl Edit {
    fn bytes(&self) -> usize {
        self.removed.len() + self.inserted.len()
    }
}

/// [`Editor::find`] で見つけたもの。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Found {
    pub at: usize,
    /// 何番目か。1 から数える。
    pub number: usize,
    pub total: usize,
    /// 端まで探して、反対の端から続けた。
    pub wrapped: bool,
}

pub struct Editor {
    buffer: GapBuffer,
    cursor: usize,
    /// 画面の先頭行の開始位置。
    top: usize,
    /// 上下移動で保つ列。
    goal_col: Option<usize>,
    undo: VecDeque<Edit>,
    undo_bytes: usize,
    undo_limit: usize,
    redo: Vec<Edit>,
    /// 次の 1 文字入力を直前の Undo 単位にまとめてよいか。
    coalesce: bool,
    modified: bool,
    /// 反転して見せる範囲。カーソルが動くと消える。
    highlight: Option<(usize, usize)>,
    /// 折り返しを計算したバイト数。
    wrapped: Cell<usize>,
}

impl Editor {
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            buffer: GapBuffer::new(text),
            cursor: 0,
            top: 0,
            goal_col: None,
            undo: VecDeque::new(),
            undo_bytes: 0,
            undo_limit: DEFAULT_UNDO_LIMIT,
            redo: Vec::new(),
            coalesce: false,
            modified: false,
            highlight: None,
            wrapped: Cell::new(0),
        }
    }

    /// 前回呼んでから折り返しを計算したバイト数。シミュレータが実機での時間を見積もるのに使う。
    pub fn take_wrapped(&self) -> usize {
        self.wrapped.take()
    }

    /// Undo 履歴に残すテキスト量の上限 (バイト)。超えたら古いものから捨てる。
    pub fn set_undo_limit(&mut self, bytes: usize) {
        self.undo_limit = bytes;
    }

    /// 本文が `bytes` になるまで、メモリを確保し直さないようにする。
    pub fn reserve(&mut self, bytes: usize) {
        self.buffer.reserve(bytes);
    }

    /// 本文を [`GapBuffer::load`] で入れ替え、カーソルと Undo の履歴も初めに戻す。
    pub fn load<E>(
        &mut self,
        len: usize,
        fill: impl FnOnce(&mut [u8]) -> Result<(), E>,
    ) -> Result<bool, E> {
        self.undo = VecDeque::new();
        self.undo_bytes = 0;
        self.redo = Vec::new();
        self.modified = false;
        self.top = 0;
        self.move_to(0);
        self.buffer.load(len, fill)
    }

    pub fn buffer(&self) -> &GapBuffer {
        &self.buffer
    }

    pub fn text(&self) -> String {
        self.buffer.chars_from(0).map(|(_, c)| c).collect()
    }

    pub fn cursor(&self) -> usize {
        self.cursor
    }

    pub fn is_modified(&self) -> bool {
        self.modified
    }

    pub fn mark_saved(&mut self) {
        self.modified = false;
    }

    /// カーソルを `pos` に置く。本文の外や文字の途中なら、手前の文字境界に寄せる。
    pub fn set_cursor(&mut self, pos: usize) {
        self.move_to(self.floor_boundary(pos));
    }

    /// `from` 以降で最初 (`backward` なら `from` より前で最後) の `query` へカーソルを動かし、反転する。
    ///
    /// 端まで行ったら反対の端から続ける。どこにもなければ何も変えない。
    pub fn find(&mut self, query: &str, from: usize, backward: bool) -> Option<Found> {
        let (mut total, mut before) = (0, 0);
        let (mut first, mut last_before, mut next, mut last) = (None, None, None, None);
        for at in self.buffer.matches(query) {
            total += 1;
            first = first.or(Some(at));
            last = Some(at);
            if at < from {
                before = total;
                last_before = Some(at);
            } else {
                next = next.or(Some(at));
            }
        }
        let (inside, outside) = if backward {
            (last_before.map(|at| (at, before)), last.map(|at| (at, total)))
        } else {
            (next.map(|at| (at, before + 1)), first.map(|at| (at, 1)))
        };
        let (at, number) = inside.or(outside)?;
        self.move_to(at);
        self.highlight = Some((at, at + query.len()));
        Some(Found { at, number, total, wrapped: inside.is_none() })
    }

    pub fn clear_highlight(&mut self) {
        self.highlight = None;
    }

    /// カーソル位置に挿入する。続けて打った 1 文字ずつの入力は 1 回の Undo で戻る。
    pub fn insert(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        let single = text.chars().count() == 1 && text != "\n";
        if single
            && self.coalesce
            && let Some(last) = self.undo.back_mut()
        {
            last.inserted.push_str(text);
            self.undo_bytes += text.len();
            self.buffer.insert(self.cursor, text);
            self.cursor += text.len();
            self.modified = true;
            return;
        }
        self.apply(Edit { at: self.cursor, removed: String::new(), inserted: text.into() });
        self.coalesce = single;
    }

    pub fn backspace(&mut self) {
        if let Some(c) = self.buffer.char_before(self.cursor) {
            self.remove(self.cursor - c.len_utf8(), self.cursor);
        }
    }

    pub fn delete(&mut self) {
        if let Some(c) = self.buffer.char_at(self.cursor) {
            self.remove(self.cursor, self.cursor + c.len_utf8());
        }
    }

    fn remove(&mut self, start: usize, end: usize) {
        let removed = self.buffer.chars_from(start).take_while(|&(p, _)| p < end);
        let removed = removed.map(|(_, c)| c).collect();
        self.apply(Edit { at: start, removed, inserted: String::new() });
    }

    fn apply(&mut self, edit: Edit) {
        self.redo.clear();
        self.replace(edit.at, edit.removed.len(), &edit.inserted);
        self.push_undo(edit);
    }

    fn push_undo(&mut self, edit: Edit) {
        self.undo_bytes += edit.bytes();
        self.undo.push_back(edit);
        while self.undo_bytes > self.undo_limit
            && let Some(old) = self.undo.pop_front()
        {
            self.undo_bytes -= old.bytes();
        }
    }

    fn replace(&mut self, at: usize, removed_len: usize, inserted: &str) {
        self.buffer.remove(at, at + removed_len);
        self.buffer.insert(at, inserted);
        self.move_to(at + inserted.len());
        self.modified = true;
    }

    pub fn undo(&mut self) -> bool {
        let Some(edit) = self.undo.pop_back() else { return false };
        self.undo_bytes -= edit.bytes();
        self.replace(edit.at, edit.inserted.len(), &edit.removed);
        self.redo.push(edit);
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(edit) = self.redo.pop() else { return false };
        self.replace(edit.at, edit.removed.len(), &edit.inserted);
        self.push_undo(edit);
        true
    }

    fn move_to(&mut self, pos: usize) {
        self.cursor = pos;
        self.goal_col = None;
        self.coalesce = false;
        self.highlight = None;
    }

    pub fn left(&mut self) {
        let len = self.buffer.char_before(self.cursor).map_or(0, char::len_utf8);
        self.move_to(self.cursor - len);
    }

    pub fn right(&mut self) {
        let len = self.buffer.char_at(self.cursor).map_or(0, char::len_utf8);
        self.move_to(self.cursor + len);
    }

    /// 表示行の先頭へ。
    pub fn home(&mut self) {
        self.move_to(self.row_at(self.cursor).start);
    }

    /// 表示行の末尾へ。折り返しの途中では、次の行に移らないよう最後の文字の手前で止まる。
    pub fn end(&mut self) {
        let row = self.row_at(self.cursor);
        self.move_to(self.last_position(row));
    }

    pub fn up(&mut self) {
        if let Some(row) = self.row_before(self.row_at(self.cursor)) {
            self.move_to_row(row);
        }
    }

    pub fn down(&mut self) {
        if let Some(row) = self.row_after(self.row_at(self.cursor)) {
            self.move_to_row(row);
        }
    }

    fn move_to_row(&mut self, row: Row) {
        let goal = self.goal_col.unwrap_or_else(|| self.col_of(self.cursor));
        let last = self.last_position(row);
        let mut target = last;
        let mut col = 0;
        for (pos, c) in self.buffer.chars_from(row.start).take_while(|&(p, _)| p < last) {
            col += char_cells(c, col);
            if col > goal {
                target = pos;
                break;
            }
        }
        self.move_to(target);
        self.goal_col = Some(goal);
    }

    fn col_of(&self, pos: usize) -> usize {
        self.buffer
            .chars_from(self.row_at(pos).start)
            .take_while(|&(p, _)| p < pos)
            .fold(0, |col, (_, c)| col + char_cells(c, col))
    }

    /// カーソルが `row` に表示される最後の位置。
    fn last_position(&self, row: Row) -> usize {
        let wrapped = self.buffer.char_at(row.end).is_some_and(|c| c != '\n');
        let last_char = self.buffer.char_before(row.end).filter(|_| wrapped);
        row.end - last_char.map_or(0, char::len_utf8)
    }

    fn paragraph_start(&self, pos: usize) -> usize {
        let mut at = pos;
        while let Some(c) = self.buffer.char_before(at) {
            if c == '\n' {
                break;
            }
            at -= c.len_utf8();
        }
        at
    }

    /// `start` から始まる段落の行。
    fn wrap(&self, start: usize) -> Vec<Row> {
        let rows = wrap_paragraph(&self.buffer, start, COLS);
        let end = rows.last().map_or(start, |r| r.end);
        self.wrapped.set(self.wrapped.get() + end - start);
        rows
    }

    /// `pos` を含む段落の行。`pos` がある行の番号も返す。
    fn rows_around(&self, pos: usize) -> (Vec<Row>, usize) {
        let rows = self.wrap(self.paragraph_start(pos));
        let index = rows.iter().rposition(|r| r.start <= pos).unwrap_or(0);
        (rows, index)
    }

    fn row_at(&self, pos: usize) -> Row {
        let (rows, index) = self.rows_around(pos);
        rows[index]
    }

    fn row_before(&self, row: Row) -> Option<Row> {
        let c = self.buffer.char_before(row.start)?;
        Some(self.row_at(row.start - c.len_utf8()))
    }

    fn row_after(&self, row: Row) -> Option<Row> {
        let next = match self.buffer.char_at(row.end)? {
            '\n' => row.end + 1,
            _ => row.end,
        };
        Some(self.row_at(next))
    }

    fn floor_boundary(&self, pos: usize) -> usize {
        let mut pos = pos.min(self.buffer.len());
        while !self.buffer.is_boundary(pos) {
            pos -= 1;
        }
        pos
    }

    /// 画面に出す行。カーソルが収まるように先頭行を最小限だけ動かす。
    fn visible_rows(&mut self) -> Vec<Row> {
        let top = self.floor_boundary(self.top);
        let cursor_row = self.row_at(self.cursor);
        let mut first = self.row_at(top);
        if cursor_row.start < first.start {
            first = cursor_row;
        }
        let mut rows = self.rows_from(first);
        if !rows.contains(&cursor_row) {
            first = cursor_row;
            for _ in 1..EDITOR_ROWS {
                let Some(row) = self.row_before(first) else { break };
                first = row;
            }
            rows = self.rows_from(first);
        }
        self.top = first.start;
        rows
    }

    /// `first` から画面ぶんの行。段落ごとに 1 回だけ折り返しを計算する。
    fn rows_from(&self, first: Row) -> Vec<Row> {
        let (mut rows, index) = self.rows_around(first.start);
        rows.drain(..index);
        while rows.len() < EDITOR_ROWS {
            let end = rows[rows.len() - 1].end;
            if self.buffer.char_at(end).is_none() {
                break;
            }
            rows.extend(self.wrap(end + 1));
        }
        rows.truncate(EDITOR_ROWS);
        rows
    }

    pub fn render(&mut self, grid: &mut Grid<EDITOR_ROWS>) {
        grid.clear();
        let rows = self.visible_rows();
        let cursor_row = rows.iter().rposition(|r| r.start <= self.cursor);
        for (y, row) in rows.iter().enumerate() {
            let mut col = 0;
            for (pos, c) in self.buffer.chars_from(row.start) {
                if pos == self.cursor && cursor_row == Some(y) {
                    grid.set_caret(y, col);
                }
                if pos >= row.end {
                    break;
                }
                let highlighted = self.highlight.is_some_and(|(s, e)| (s..e).contains(&pos));
                let style = if highlighted { Style::Reverse } else { Style::Normal };
                col = grid.put(y, col, c, style);
            }
            if self.cursor == self.buffer.len() && cursor_row == Some(y) {
                grid.set_caret(y, col);
            }
        }
    }
}
