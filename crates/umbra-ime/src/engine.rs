//! IME の状態機械。

use alloc::string::String;
use alloc::vec::Vec;

use crate::convert::{Converter, Segment};
use crate::romaji;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    /// 未入力。
    Idle,
    /// 読みを入力中。
    Preedit,
    /// 変換候補を選択中。
    Converting,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// `あ`
    Hiragana,
    /// `A`
    Direct,
}

/// IME への操作。物理キーではなく意味で表すので、キー割り当ては外側で自由に変えられる。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Input(char),
    /// 変換開始、変換中なら次の候補。
    Convert,
    PrevCandidate,
    FocusPrev,
    FocusNext,
    ShrinkSegment,
    ExtendSegment,
    Commit,
    Cancel,
    Backspace,
    ToggleMode,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Response {
    /// 偽なら IME は何もしていない。キーはエディタ側で処理する。
    pub consumed: bool,
    /// 本文に挿入する確定文字列。
    pub commit: Option<String>,
}

impl Response {
    const IGNORED: Self = Self { consumed: false, commit: None };
    const CONSUMED: Self = Self { consumed: true, commit: None };
}

pub struct Ime<C> {
    converter: C,
    mode: Mode,
    state: State,
    reading: String,
    /// まだかなになっていないローマ字。
    pending: String,
    segments: Vec<Segment>,
    focus: usize,
}

impl<C: Converter> Ime<C> {
    pub fn new(converter: C) -> Self {
        Self {
            converter,
            mode: Mode::Hiragana,
            state: State::Idle,
            reading: String::new(),
            pending: String::new(),
            segments: Vec::new(),
            focus: 0,
        }
    }

    /// 変換方式や辞書を取り替える。変換中なら同じ読みを変換し直す。
    pub fn set_converter(&mut self, converter: C) {
        self.converter = converter;
        if self.state == State::Converting {
            self.segments = self.converter.convert(&self.reading);
            self.focus = 0;
        }
    }

    pub fn state(&self) -> State {
        self.state
    }

    pub fn mode(&self) -> Mode {
        self.mode
    }

    /// 入力中の読み (未確定のローマ字を含む)。
    pub fn preedit(&self) -> String {
        [self.reading.as_str(), &self.pending].concat()
    }

    /// 変換中の文節。`Converting` 以外では空。
    pub fn segments(&self) -> &[Segment] {
        &self.segments
    }

    /// 注目している文節の番号。
    pub fn focus(&self) -> usize {
        self.focus
    }

    pub fn handle(&mut self, action: Action) -> Response {
        if action == Action::ToggleMode {
            let commit = self.take_commit();
            self.mode = match self.mode {
                Mode::Hiragana => Mode::Direct,
                Mode::Direct => Mode::Hiragana,
            };
            return Response { consumed: true, commit };
        }
        match self.state {
            State::Idle => self.handle_idle(action),
            State::Preedit => self.handle_preedit(action),
            State::Converting => self.handle_converting(action),
        }
    }

    fn handle_idle(&mut self, action: Action) -> Response {
        match action {
            Action::Input(c) if self.mode == Mode::Hiragana && romaji::starts_reading(c) => {
                self.input(c);
                Response::CONSUMED
            }
            _ => Response::IGNORED,
        }
    }

    fn handle_preedit(&mut self, action: Action) -> Response {
        match action {
            Action::Input(c) => self.input(c),
            Action::Convert => {
                romaji::flush(&mut self.pending, &mut self.reading);
                self.segments = self.converter.convert(&self.reading);
                self.focus = 0;
                self.state = State::Converting;
            }
            Action::Commit => {
                return Response { consumed: true, commit: self.take_commit() };
            }
            Action::Cancel => self.reset(),
            Action::Backspace => {
                if self.pending.pop().is_none() {
                    self.reading.pop();
                }
                if self.pending.is_empty() && self.reading.is_empty() {
                    self.reset();
                }
            }
            // 読みの途中へのカーソル移動は未対応。本文のカーソルが動かないよう消費だけする。
            _ => {}
        }
        Response::CONSUMED
    }

    fn handle_converting(&mut self, action: Action) -> Response {
        let segment = &mut self.segments[self.focus];
        let count = segment.candidates.len();
        match action {
            // 変換結果を確定して、続きの入力を始める
            Action::Input(c) => {
                let mut commit = self.take_commit();
                if romaji::starts_reading(c) {
                    self.input(c);
                } else if let Some(text) = &mut commit {
                    text.push(c);
                }
                return Response { consumed: true, commit };
            }
            Action::Convert => segment.selected = (segment.selected + 1) % count,
            Action::PrevCandidate => segment.selected = (segment.selected + count - 1) % count,
            Action::FocusPrev => self.focus = self.focus.saturating_sub(1),
            Action::FocusNext => self.focus = (self.focus + 1).min(self.segments.len() - 1),
            Action::ShrinkSegment => self.resize(false),
            Action::ExtendSegment => self.resize(true),
            Action::Commit => {
                return Response { consumed: true, commit: self.take_commit() };
            }
            Action::Cancel | Action::Backspace => {
                self.segments.clear();
                self.focus = 0;
                self.state = State::Preedit;
            }
            Action::ToggleMode => {}
        }
        Response::CONSUMED
    }

    fn input(&mut self, c: char) {
        romaji::feed(&mut self.pending, &mut self.reading, c);
        self.state = State::Preedit;
    }

    /// 注目文節の右端を 1 文字動かし、それより後ろを区切り直す。
    /// 前の文節で選んだ候補は変えない。
    fn resize(&mut self, extend: bool) {
        let rest: String = self.segments[self.focus..].iter().map(|s| s.reading.as_str()).collect();
        let current = self.segments[self.focus].reading.chars().count();
        let len = if extend { current + 1 } else { current - 1 };
        if len == 0 || len > rest.chars().count() {
            return;
        }
        let split = rest.char_indices().nth(len).map_or(rest.len(), |(i, _)| i);
        self.segments.truncate(self.focus);
        self.segments.push(self.converter.convert_as_one(&rest[..split]));
        self.segments.extend(self.converter.convert(&rest[split..]));
    }

    fn take_commit(&mut self) -> Option<String> {
        let text = match self.state {
            State::Idle => return None,
            State::Preedit => {
                romaji::flush(&mut self.pending, &mut self.reading);
                core::mem::take(&mut self.reading)
            }
            State::Converting => self.segments.iter().map(Segment::surface).collect(),
        };
        self.reset();
        Some(text)
    }

    fn reset(&mut self) {
        self.reading.clear();
        self.pending.clear();
        self.segments.clear();
        self.focus = 0;
        self.state = State::Idle;
    }
}
