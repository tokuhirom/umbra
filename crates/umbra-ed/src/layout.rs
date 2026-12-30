//! 折り返しと日本語禁則。

use alloc::vec::Vec;

use crate::buffer::GapBuffer;

/// 表示上の 1 行。`end` は改行文字を含まない。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Row {
    pub start: usize,
    pub end: usize,
}

const TAB_CELLS: usize = 4;

/// 行頭に置けない文字。
const NOT_AT_START: &str = "、。，．・：；！？ー〜…‥）」』】〕〉》｝］々ゝゞヽヾ\
    ぁぃぅぇぉっゃゅょゎァィゥェォッャュョヮヵヶ｡､｣ｰ,.:;!?)]}";
/// 行末に置けない文字。
const NOT_AT_END: &str = "（「『【〔〈《｛［｢([{";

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
    !NOT_AT_END.contains(before)
        && !NOT_AT_START.contains(after)
        && !(in_word(before) && in_word(after))
}

/// `start` から始まる段落 (改行まで) を `cols` セルで折り返す。空の段落も 1 行になる。
///
/// 禁則に当たるときは前の文字ごと次の行へ送る (追い出し)。行内に折れる場所が
/// なければ禁則を無視して `cols` で折る。
pub fn wrap_paragraph(buffer: &GapBuffer, start: usize, cols: usize) -> Vec<Row> {
    let mut rows = Vec::new();
    let mut row_start = start;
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
        // 追い出した部分だけで行が埋まることもあるので、収まるまで繰り返す
        while col + char_cells(c, col) > cols && pos > row_start {
            let at = break_at.take().unwrap_or(pos);
            rows.push(Row { start: row_start, end: at });
            row_start = at;
            col = buffer
                .chars_from(at)
                .take_while(|&(p, _)| p < pos)
                .fold(0, |col, (_, c)| col + char_cells(c, col));
        }
        col += char_cells(c, col);
        previous = Some(c);
        end = pos + c.len_utf8();
    }
    rows.push(Row { start: row_start, end });
    rows
}
