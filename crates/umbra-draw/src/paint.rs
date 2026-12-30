use umbra_ed::{
    CELL_WIDTH, COLS, Cell, DOCK_HEIGHT, DOCK_ROWS, EDITOR_HEIGHT, EDITOR_ROWS, Rect,
    STATUS_HEIGHT, Screen, Style, char_cells,
};
use umbra_hal::Display;

use crate::font::{Font, GLYPH_HEIGHT};

/// カーソルの縦棒の幅。
const CARET_WIDTH: usize = 2;
const CELL: usize = CELL_WIDTH as usize;
const DOCK_TOP: u16 = STATUS_HEIGHT + EDITOR_HEIGHT;

/// 配色 (RGB565)。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Theme {
    pub text: u16,
    pub background: u16,
    /// 上のステータスバーと下の IME ドックの背景。
    pub bar: u16,
    pub caret: u16,
}

impl Default for Theme {
    fn default() -> Self {
        Self { text: 0x2104, background: 0xffdd, bar: 0xe71b, caret: 0xb9e4 }
    }
}

/// `rect` の範囲を描き直す。
///
/// `buffer` に入る行数ずつ組み立てて送る。`buffer` の長さは `rect.width` 以上にすること。
/// 大きいほど送る回数が減る。
pub fn paint<D: Display>(
    screen: &Screen,
    rect: Rect,
    font: &Font,
    theme: &Theme,
    buffer: &mut [u16],
    display: &mut D,
) -> Result<(), D::Error> {
    let width = usize::from(rect.width);
    if width == 0 {
        return Ok(());
    }
    let lines = (buffer.len() / width).max(1).min(usize::from(rect.height)) as u16;
    let bottom = rect.y + rect.height;
    let mut y = rect.y;
    while y < bottom {
        let height = lines.min(bottom - y);
        let pixels = &mut buffer[..width * usize::from(height)];
        for (line, row) in pixels.chunks_exact_mut(width).zip(y..) {
            draw_line(&Line::at(screen, row, theme), usize::from(rect.x), font, theme, line);
        }
        display.blit(rect.x, y, rect.width, height, pixels)?;
        y += height;
    }
    Ok(())
}

/// 画面の横 1 ドットぶんの行に出すもの。
struct Line<'a> {
    cells: &'a [Cell; COLS],
    /// カーソルの左端の x 座標。
    caret: Option<usize>,
    /// 字の形の何行目か。行間なら `None`。
    glyph_row: Option<usize>,
    background: u16,
}

impl<'a> Line<'a> {
    fn at(screen: &'a Screen, y: u16, theme: &Theme) -> Self {
        // 行の高さが字より大きいぶんは上下に分ける
        let split = |y: u16, height: u16| {
            let margin = (usize::from(height) - GLYPH_HEIGHT) / 2;
            let in_row = usize::from(y % height).checked_sub(margin);
            (usize::from(y / height), in_row.filter(|&r| r < GLYPH_HEIGHT))
        };
        if y < STATUS_HEIGHT {
            let (row, glyph_row) = split(y, STATUS_HEIGHT);
            let caret = caret_x(screen.status.caret(), row);
            Self { cells: screen.status.row(row), caret, glyph_row, background: theme.bar }
        } else if y < DOCK_TOP {
            let (row, glyph_row) = split(y - STATUS_HEIGHT, EDITOR_HEIGHT / EDITOR_ROWS as u16);
            let caret = caret_x(screen.editor.caret(), row);
            Self { cells: screen.editor.row(row), caret, glyph_row, background: theme.background }
        } else {
            let (row, glyph_row) = split(y - DOCK_TOP, DOCK_HEIGHT / DOCK_ROWS as u16);
            let caret = caret_x(screen.dock.caret(), row);
            Self { cells: screen.dock.row(row), caret, glyph_row, background: theme.bar }
        }
    }
}

/// カーソルが `row` にあれば、その x 座標。行がいっぱいのときは右端の内側に出す。
fn caret_x(caret: Option<(usize, usize)>, row: usize) -> Option<usize> {
    let (_, col) = caret.filter(|c| c.0 == row)?;
    Some((col * CELL).min(COLS * CELL - CARET_WIDTH))
}

/// `x0` から `out` の長さぶんの画素を作る。
fn draw_line(line: &Line, x0: usize, font: &Font, theme: &Theme, out: &mut [u16]) {
    let mut current = usize::MAX;
    let mut bits = 0;
    let (mut ink, mut paper) = (theme.text, line.background);
    for (x, pixel) in (x0..).zip(out) {
        let col = x / CELL;
        if col != current {
            current = col;
            bits = cell_bits(line, col, font);
            (ink, paper) = match line.cells[col].style {
                Style::Normal => (theme.text, line.background),
                Style::Reverse => (line.background, theme.text),
            };
        }
        let on_caret = line.caret.is_some_and(|c| (c..c + CARET_WIDTH).contains(&x));
        *pixel = if on_caret {
            theme.caret
        } else if bits & (0x80 >> (x % CELL)) != 0 {
            ink
        } else {
            paper
        };
    }
}

/// 1 セルの横 8 ドット。
fn cell_bits(line: &Line, col: usize, font: &Font) -> u8 {
    let Some(y) = line.glyph_row else { return 0 };
    let right = line.cells[col].ch == Cell::RIGHT_HALF;
    let c = line.cells[if right { col - 1 } else { col }].ch;
    if c == ' ' {
        return 0;
    }
    let row = match font.glyph(c) {
        Some(glyph) => glyph.row(y),
        None => missing(char_cells(c, 0) * CELL, y),
    };
    let [high, low] = row.to_be_bytes();
    if right { low } else { high }
}

/// フォントにない字の代わりに出す四角。
fn missing(width: usize, y: usize) -> u16 {
    let inner = u16::MAX << (16 - (width - 2)) >> 1;
    match y {
        1 | 14 => inner,
        2..=13 => inner & !(inner << 1 & inner >> 1),
        _ => 0,
    }
}
