//! エディタのほかの画面。起動したときの案内、止まった理由、終わったあとのメニューに使う。

use alloc::vec::Vec;

use umbra_draw::{Font, SHINONOME, Theme, paint};
use umbra_ed::{COLS, Rect, SCREEN_HEIGHT, SCREEN_WIDTH, Screen, Style, char_cells};
use umbra_picocalc::stats::Kind;

use crate::lcd::Lcd;
use crate::stats;

/// 一度に送る画素数。文字 1 行ぶん。
const STRIP: usize = SCREEN_WIDTH as usize * 22;
const WHOLE: Rect = Rect { x: 0, y: 0, width: SCREEN_WIDTH, height: SCREEN_HEIGHT };

pub struct Painter {
    pub lcd: Lcd,
    font: Font<'static>,
    strip: Vec<u16>,
}

impl Painter {
    pub fn new(lcd: Lcd) -> Self {
        let font = Font::from_bytes(SHINONOME).expect("同梱のフォント");
        Self { lcd, font, strip: alloc::vec![0; STRIP] }
    }

    /// かかった時間 (マイクロ秒) を返す。
    pub fn paint(&mut self, screen: &Screen, rects: &[Rect]) -> u32 {
        let mut micros = 0;
        for &rect in rects {
            let pixels = u32::from(rect.width) * u32::from(rect.height);
            let Self { lcd, font, strip } = self;
            let work = || paint(screen, rect, font, &Theme::default(), strip, lcd);
            micros += stats::timed(Kind::Paint, pixels, work).1;
        }
        micros
    }

    pub fn paint_all(&mut self, screen: &Screen) -> u32 {
        self.paint(screen, &[WHOLE])
    }

    /// 見出し、本文、下の案内を出す。長い行は折り返し、入りきらない行は捨てる。
    pub fn show(&mut self, title: &str, text: &str, help: &str) {
        let mut screen = Screen::default();
        screen.status.put_str(0, 0, title, Style::Normal);
        for (row, line) in wrap(text).take(umbra_ed::EDITOR_ROWS).enumerate() {
            screen.editor.put_str(row, 0, line, Style::Normal);
        }
        for (row, line) in help.lines().take(umbra_ed::DOCK_ROWS).enumerate() {
            screen.dock.put_str(row, 0, line, Style::Normal);
        }
        self.paint_all(&screen);
    }
}

/// 画面の幅で折り返す。
fn wrap(text: &str) -> impl Iterator<Item = &str> {
    text.lines().flat_map(|line| {
        let mut rest = Some(line);
        core::iter::from_fn(move || {
            let line = rest?;
            let mut col = 0;
            let end = line.char_indices().find(|&(_, c)| {
                col += char_cells(c, col);
                col > COLS
            });
            let (head, tail) = line.split_at(end.map_or(line.len(), |(at, _)| at));
            rest = (!tail.is_empty()).then_some(tail);
            Some(head)
        })
    })
}
