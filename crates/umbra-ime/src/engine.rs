//! IME の状態機械。

use alloc::string::String;
use alloc::vec::Vec;

use crate::convert::{Converter, Segment};
use crate::personal::Personal;
use crate::romaji;

/// 一度に変換する読みの最大の文字数。変換の作業メモリを抑える (ADR 0012)。
/// 超えたぶんは [`Ime::rest`] に残り、確定した後に続けて変換できる。
pub const MAX_CONVERT_CHARS: usize = 48;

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
    /// カタカナにする。変換中は注目文節だけを変え、続けるとひらがなにも切り替わる。
    Kana,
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
    personal: Personal,
    learning: bool,
    mode: Mode,
    state: State,
    /// 変換中は、前から順に `segments` に対応し、残りは今回の変換に入らなかった読み。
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
            personal: Personal::default(),
            learning: true,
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
            self.segments = self.convert_front();
            self.focus = 0;
        }
    }

    /// 学習とユーザー辞書。保存と読み込みは外側で行う。
    pub fn personal(&self) -> &Personal {
        &self.personal
    }

    pub fn personal_mut(&mut self) -> &mut Personal {
        &mut self.personal
    }

    /// 確定した文節から学ぶか。単語登録の表記のように、変則的な読みで打つ間は切る。
    pub fn set_learning(&mut self, learning: bool) {
        self.learning = learning;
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

    /// 変換中の文節の後ろに残っている、長すぎて今回の変換に入らなかった読み。
    pub fn rest(&self) -> &str {
        let converted: usize = self.segments.iter().map(|s| s.reading.len()).sum();
        &self.reading[converted..]
    }

    /// 注目している文節の番号。
    pub fn focus(&self) -> usize {
        self.focus
    }

    pub fn handle(&mut self, action: Action) -> Response {
        if action == Action::ToggleMode {
            let mut commit = self.take_commit();
            // 残った読みも、かなのまま確定する
            if let (Some(text), Some(rest)) = (&mut commit, self.take_commit()) {
                text.push_str(&rest);
            }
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
                self.segments = self.convert_front();
                self.focus = 0;
                self.state = State::Converting;
            }
            Action::Kana => {
                romaji::flush(&mut self.pending, &mut self.reading);
                let mut segment = self.converter.convert_as_one(self.front(), &self.personal);
                segment.select_katakana();
                self.segments = alloc::vec![segment];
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
                if self.state == State::Preedit || romaji::starts_reading(c) {
                    self.input(c);
                } else if let Some(text) = &mut commit {
                    text.push(c);
                }
                return Response { consumed: true, commit };
            }
            Action::Convert => segment.selected = (segment.selected + 1) % count,
            Action::PrevCandidate => segment.selected = (segment.selected + count - 1) % count,
            Action::Kana => segment.select_next_kana(),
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

    /// 読みの先頭から [`MAX_CONVERT_CHARS`] 文字まで。
    fn front(&self) -> &str {
        let cut = self.reading.char_indices().nth(MAX_CONVERT_CHARS);
        &self.reading[..cut.map_or(self.reading.len(), |(i, _)| i)]
    }

    /// [`Ime::front`] を変換する。
    fn convert_front(&self) -> Vec<Segment> {
        let front = self.front();
        let mut segments = self.converter.convert(front, &self.personal);
        // 最後の文節は途中で切れているかもしれないので、残りの読みに回す
        if front.len() < self.reading.len() && segments.len() > 1 {
            segments.pop();
        }
        segments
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
        let mut segment = self.converter.convert_as_one(&rest[..split], &self.personal);
        segment.resized = true;
        self.segments.push(segment);
        self.segments.extend(self.converter.convert(&rest[split..], &self.personal));
    }

    /// 確定する文字列を取り出す。変換に入らなかった読みがあれば、入力中の読みとして残す。
    fn take_commit(&mut self) -> Option<String> {
        let rest = match self.state {
            State::Converting => String::from(self.rest()),
            _ => String::new(),
        };
        let text = match self.state {
            State::Idle => return None,
            State::Preedit => {
                romaji::flush(&mut self.pending, &mut self.reading);
                core::mem::take(&mut self.reading)
            }
            State::Converting => {
                if self.learning {
                    self.personal.learn(&self.converter, &self.segments);
                }
                self.segments.iter().map(Segment::surface).collect()
            }
        };
        self.reset();
        if !rest.is_empty() {
            self.reading = rest;
            self.state = State::Preedit;
        }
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
