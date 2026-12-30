//! 折り返しと日本語禁則。

use crate::buffer::GapBuffer;

/// 表示上の 1 行。`end` は改行文字を含まない。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Row {
    pub start: usize,
    pub end: usize,
}

const TAB_CELLS: usize = 4;

/// 行頭に置けない文字か。本文の全文字で呼ぶので、文字列の検索ではなく場合分けにする。
#[rustfmt::skip]
fn not_at_start(c: char) -> bool {
    matches!(
        c,
        '、' | '。' | '，' | '．' | '・' | '：' | '；' | '！' | '？' | 'ー' | '〜' | '…' | '‥'
        | '）' | '」' | '』' | '】' | '〕' | '〉' | '》' | '｝' | '］'
        | '々' | 'ゝ' | 'ゞ' | 'ヽ' | 'ヾ'
        | 'ぁ' | 'ぃ' | 'ぅ' | 'ぇ' | 'ぉ' | 'っ' | 'ゃ' | 'ゅ' | 'ょ' | 'ゎ'
        | 'ァ' | 'ィ' | 'ゥ' | 'ェ' | 'ォ' | 'ッ' | 'ャ' | 'ュ' | 'ョ' | 'ヮ' | 'ヵ' | 'ヶ'
        | '｡' | '､' | '｣' | 'ｰ'
        | ',' | '.' | ':' | ';' | '!' | '?' | ')' | ']' | '}'
    )
}

/// 行末に置けない文字か。
fn not_at_end(c: char) -> bool {
    matches!(
        c,
        '（' | '「' | '『' | '【' | '〔' | '〈' | '《' | '｛' | '［' | '｢' | '(' | '[' | '{'
    )
}

/// `col` に置いた `c` が占めるセル数。
pub fn char_cells(c: char, col: usize) -> usize {
    match c {
        '\t' => TAB_CELLS - col % TAB_CELLS,
        '\0'..='\u{7f}' | '｡'..='ﾟ' => 1,
        _ => 2,
    }
}

fn can_break(before: char, after: char) -> bool {
    let in_word = |c: char| c.is_ascii_graphic();
    !(not_at_end(before) || not_at_start(after) || in_word(before) && in_word(after))
}

/// `start` から始まる 1 行を `cols` セルで折り返す。`start` は段落 (改行まで) か行の先頭。
///
/// 禁則に当たるときは前の文字ごと次の行へ送る (追い出し)。行内に折れる場所が
/// なければ禁則を無視して `cols` で折る。
///
/// 結果は、`start` からおよそ `cols` 文字だけで決まり、それより前の文章にはよらない。
pub fn wrap_row(buffer: &GapBuffer, start: usize, cols: usize) -> Row {
    let mut col = 0;
    let mut break_at = None;
    let mut previous = None;
    let mut end = start;

    for (pos, c) in buffer.chars_from(start) {
        if c == '\n' {
            break;
        }
        if previous.is_some_and(|p| can_break(p, c)) {
            break_at = Some(pos);
        }
        let next = col + char_cells(c, col);
        if next > cols && pos > start {
            return Row { start, end: break_at.unwrap_or(pos) };
        }
        col = next;
        previous = Some(c);
        end = pos + c.len_utf8();
    }
    Row { start, end }
}
