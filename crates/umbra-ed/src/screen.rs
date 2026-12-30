//! 320×320 の画面構成と差分矩形の計算。

use alloc::vec::Vec;

use crate::layout::char_cells;

pub const SCREEN_WIDTH: u16 = 320;
pub const SCREEN_HEIGHT: u16 = STATUS_HEIGHT + EDITOR_HEIGHT + DOCK_HEIGHT;
pub const STATUS_HEIGHT: u16 = 20;
pub const EDITOR_HEIGHT: u16 = 256;
pub const DOCK_HEIGHT: u16 = 44;
pub const EDITOR_ROWS: usize = 16;
pub const DOCK_ROWS: usize = 2;
/// 半角 1 文字の幅。
pub const CELL_WIDTH: u16 = 8;
pub const COLS: usize = (SCREEN_WIDTH / CELL_WIDTH) as usize;

const _: () = assert!(SCREEN_HEIGHT == 320);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rect {
    pub x: u16,
    pub y: u16,
    pub width: u16,
    pub height: u16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Style {
    #[default]
    Normal,
    Reverse,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cell {
    /// 全角文字の右半分は [`Cell::RIGHT_HALF`]。
    pub ch: char,
    pub style: Style,
}

impl Cell {
    pub const RIGHT_HALF: char = '\0';
    const BLANK: Self = Self { ch: ' ', style: Style::Normal };
}

/// `ROWS` 行の文字格子。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Grid<const ROWS: usize> {
    cells: [[Cell; COLS]; ROWS],
    /// (行, 列)。列は `COLS` (行がいっぱいのときの右端) もとり得る。
    caret: Option<(usize, usize)>,
}

impl<const ROWS: usize> Default for Grid<ROWS> {
    fn default() -> Self {
        Self { cells: [[Cell::BLANK; COLS]; ROWS], caret: None }
    }
}

impl<const ROWS: usize> Grid<ROWS> {
    pub fn clear(&mut self) {
        *self = Self::default();
    }

    /// 文字を置き、次の列を返す。右端からはみ出す文字は置かない。
    pub fn put(&mut self, row: usize, col: usize, c: char, style: Style) -> usize {
        let next = col + char_cells(c, col);
        if next > COLS {
            return col;
        }
        let cells = &mut self.cells[row][col..next];
        if c.is_control() {
            cells.fill(Cell { ch: ' ', style });
        } else {
            cells.fill(Cell { ch: Cell::RIGHT_HALF, style });
            cells[0].ch = c;
        }
        next
    }

    /// 入りきるところまで置き、次の列を返す。
    pub fn put_str(&mut self, row: usize, col: usize, text: &str, style: Style) -> usize {
        let mut col = col;
        for c in text.chars() {
            let next = self.put(row, col, c, style);
            if next == col {
                break;
            }
            col = next;
        }
        col
    }

    pub fn set_caret(&mut self, row: usize, col: usize) {
        self.caret = Some((row, col));
    }

    pub fn hide_caret(&mut self) {
        self.caret = None;
    }

    pub fn caret(&self) -> Option<(usize, usize)> {
        self.caret
    }

    pub fn row(&self, row: usize) -> &[Cell; COLS] {
        &self.cells[row]
    }

    /// `old` から変わったセルを行ごとに 1 ビットずつ立てて返す。
    fn dirty_cells(&self, old: &Self, row: usize) -> u64 {
        let (new_row, old_row) = (&self.cells[row], &old.cells[row]);
        let mut mask = 0;
        for col in 0..COLS {
            if new_row[col] == old_row[col] {
                continue;
            }
            mask |= 1 << col;
            // 全角文字は左右どちらかが変われば両方描き直す
            for r in [new_row, old_row] {
                if r[col].ch == Cell::RIGHT_HALF {
                    mask |= 1 << (col - 1);
                } else if r.get(col + 1).is_some_and(|c| c.ch == Cell::RIGHT_HALF) {
                    mask |= 1 << (col + 1);
                }
            }
        }
        if self.caret != old.caret {
            for (_, col) in [self.caret, old.caret].into_iter().flatten().filter(|c| c.0 == row) {
                mask |= 1 << col.min(COLS - 1);
            }
        }
        mask
    }

    fn diff(&self, old: &Self, top: u16, height: u16, out: &mut Vec<Rect>) {
        let row_height = height / ROWS as u16;
        for row in 0..ROWS {
            let y = top + row as u16 * row_height;
            let mut mask = self.dirty_cells(old, row);
            while mask != 0 {
                let start = mask.trailing_zeros() as u16;
                let count = (mask >> start).trailing_ones() as u16;
                mask &= !(((1 << count) - 1) << start);
                let (x, width) = (start * CELL_WIDTH, count * CELL_WIDTH);
                // 真上の矩形と幅が揃っていれば縦につなぐ
                match out.iter_mut().find(|r| (r.x, r.width, r.y + r.height) == (x, width, y)) {
                    Some(above) if y > top => above.height += row_height,
                    _ => out.push(Rect { x, y, width, height: row_height }),
                }
            }
        }
    }
}

/// 画面 1 枚ぶんの内容。前回描いたものと比べて差分を出す。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Screen {
    pub status: Grid<1>,
    pub editor: Grid<EDITOR_ROWS>,
    pub dock: Grid<DOCK_ROWS>,
}

impl Screen {
    /// `old` を表示中の画面を `self` にするために描き直す矩形。互いに重ならない。
    pub fn diff(&self, old: &Self) -> Vec<Rect> {
        let mut rects = Vec::new();
        self.status.diff(&old.status, 0, STATUS_HEIGHT, &mut rects);
        self.editor.diff(&old.editor, STATUS_HEIGHT, EDITOR_HEIGHT, &mut rects);
        self.dock.diff(&old.dock, STATUS_HEIGHT + EDITOR_HEIGHT, DOCK_HEIGHT, &mut rects);
        rects
    }
}
