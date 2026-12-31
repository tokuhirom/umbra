use std::convert::Infallible;

use umbra_draw::{Font, SHINONOME, Theme, paint};
use umbra_ed::{Rect, SCREEN_HEIGHT, SCREEN_WIDTH, Screen};
use umbra_hal::Display;

const WIDTH: usize = SCREEN_WIDTH as usize;
const HEIGHT: usize = SCREEN_HEIGHT as usize;
/// 一度に送る画素数。文字 1 行ぶん。
pub(crate) const STRIP: usize = WIDTH * 22;

/// 実機の画面の代わりに画素を受け取る。
pub struct Frame {
    font: Font<'static>,
    strip: Vec<u16>,
    pixels: Pixels,
}

impl Frame {
    /// `screen` の全体を描いた状態で始める。
    pub fn new(screen: &Screen) -> Self {
        let mut frame = Self {
            font: Font::from_bytes(SHINONOME).expect("同梱のフォント"),
            strip: vec![0; STRIP],
            pixels: Pixels(vec![0; WIDTH * HEIGHT]),
        };
        let all = Rect { x: 0, y: 0, width: SCREEN_WIDTH, height: SCREEN_HEIGHT };
        frame.paint(screen, &[all]);
        frame
    }

    pub fn paint(&mut self, screen: &Screen, dirty: &[Rect]) {
        let theme = Theme::default();
        for &rect in dirty {
            let Ok(()) = paint(screen, rect, &self.font, &theme, &mut self.strip, &mut self.pixels);
        }
    }

    /// 左上から横に並べた 0RGB の 32 ビット。
    pub fn pixels(&self) -> &[u32] {
        &self.pixels.0
    }
}

struct Pixels(Vec<u32>);

impl Display for Pixels {
    type Error = Infallible;

    fn blit(&mut self, x: u16, y: u16, w: u16, _: u16, pixels: &[u16]) -> Result<(), Infallible> {
        for (row, line) in pixels.chunks(usize::from(w)).enumerate() {
            let start = (usize::from(y) + row) * WIDTH + usize::from(x);
            for (to, &from) in self.0[start..].iter_mut().zip(line) {
                *to = rgb888(from);
            }
        }
        Ok(())
    }
}

fn rgb888(c: u16) -> u32 {
    let (r, g, b) = (u32::from(c >> 11), u32::from(c >> 5 & 0x3f), u32::from(c & 0x1f));
    (r << 3 | r >> 2) << 16 | (g << 2 | g >> 4) << 8 | (b << 3 | b >> 2)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expands_colors() {
        assert_eq!([rgb888(0), rgb888(0xffff), rgb888(0xf800)], [0, 0xffffff, 0xff0000]);
    }
}
