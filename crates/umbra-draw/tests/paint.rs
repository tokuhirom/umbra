use std::convert::Infallible;

use umbra_draw::{Font, Glyph, SHINONOME, Theme, paint};
use umbra_ed::{Rect, SCREEN_HEIGHT, SCREEN_WIDTH, Screen, Style};
use umbra_hal::Display;

const FULL_SCREEN: Rect = Rect { x: 0, y: 0, width: SCREEN_WIDTH, height: SCREEN_HEIGHT };
const THEME: Theme = Theme { text: 1, background: 2, bar: 3, caret: 4 };

struct Memory {
    pixels: Vec<u16>,
    blits: usize,
}

impl Memory {
    fn new() -> Self {
        Self { pixels: vec![0; 320 * 320], blits: 0 }
    }

    fn at(&self, x: usize, y: usize) -> u16 {
        self.pixels[y * 320 + x]
    }

    fn count(&self, color: u16) -> usize {
        self.pixels.iter().filter(|&&p| p == color).count()
    }
}

impl Display for Memory {
    type Error = Infallible;

    fn blit(&mut self, x: u16, y: u16, w: u16, h: u16, pixels: &[u16]) -> Result<(), Infallible> {
        assert_eq!(pixels.len(), usize::from(w) * usize::from(h));
        self.blits += 1;
        for (row, line) in pixels.chunks(usize::from(w)).enumerate() {
            let start = (usize::from(y) + row) * 320 + usize::from(x);
            self.pixels[start..start + line.len()].copy_from_slice(line);
        }
        Ok(())
    }
}

/// `a` は左端の縦線、`あ` は右端の縦線だけのフォント。
fn font_bytes() -> Vec<u8> {
    let mut bytes = b"UMF1\x01\x00\x01\x00".to_vec();
    bytes.extend(u16::to_le_bytes('a' as u16));
    bytes.extend(u16::to_le_bytes('あ' as u16));
    bytes.extend([0x80; 16]);
    bytes.extend([0x00, 0x01].repeat(16));
    bytes
}

fn draw(screen: &Screen, rect: Rect, buffer: usize) -> Memory {
    let bytes = font_bytes();
    let font = Font::from_bytes(&bytes).unwrap();
    let mut memory = Memory::new();
    paint(screen, rect, &font, &THEME, &mut vec![0; buffer], &mut memory).unwrap();
    memory
}

#[test]
fn finds_glyphs_and_rejects_broken_fonts() {
    let bytes = font_bytes();
    let font = Font::from_bytes(&bytes).unwrap();
    assert!(matches!(font.glyph('a'), Some(Glyph::Half(_))));
    assert_eq!(font.glyph('あ').unwrap().row(15), 1);
    assert_eq!(font.glyph('い'), None);
    assert_eq!(font.glyph('𠮟'), None);
    assert!(Font::from_bytes(&bytes[..bytes.len() - 1]).is_none());
    assert!(Font::from_bytes(b"UMF1").is_none());
    assert!(Font::from_bytes(&[0; 64]).is_none());
}

#[test]
fn places_text_in_each_area() {
    let mut screen = Screen::default();
    screen.status.put_str(0, 0, "a", Style::Normal);
    screen.editor.put_str(1, 1, "あ", Style::Normal);
    screen.dock.put_str(1, 0, "a", Style::Reverse);
    screen.editor.set_caret(0, 40);
    let memory = draw(&screen, FULL_SCREEN, 320);

    // ステータスバーは上下 2 ドットずつ空く
    assert_eq!(
        [memory.at(0, 1), memory.at(0, 2), memory.at(0, 17), memory.at(0, 18)],
        [3, 1, 1, 3]
    );
    // 本文の 2 行目は y=36 から。全角の右端は 8 + 15
    assert_eq!(
        [memory.at(23, 35), memory.at(23, 36), memory.at(23, 51), memory.at(23, 52)],
        [2, 1, 1, 2]
    );
    assert_eq!(memory.at(8, 36), 2);
    // ドックの 2 行目は y=298 から。上下 3 ドットずつ空き、反転は行の高さいっぱい
    assert_eq!(
        [memory.at(0, 298), memory.at(0, 301), memory.at(1, 301), memory.at(8, 301)],
        [1, 3, 1, 3]
    );
    // 行末のカーソルは画面の内側に出る
    assert_eq!([memory.at(317, 20), memory.at(318, 20), memory.at(319, 35)], [2, 4, 4]);
    assert_eq!(memory.count(4), 32);
}

#[test]
fn buffer_size_only_changes_the_number_of_transfers() {
    let mut screen = Screen::default();
    screen.editor.put_str(3, 0, "aあaあい", Style::Normal);
    let small = draw(&screen, FULL_SCREEN, 320);
    let large = draw(&screen, FULL_SCREEN, 320 * 22);
    assert!(small.pixels == large.pixels);
    assert_eq!((small.blits, large.blits), (320, 15));
}

/// 差分の矩形だけを描いた結果が、全体を描いた結果と一致する。
#[test]
fn dirty_rectangles_are_enough() {
    let mut old = Screen::default();
    old.editor.put_str(0, 0, "aあaあ", Style::Normal);
    old.editor.set_caret(0, 6);
    old.dock.put_str(0, 0, "あa", Style::Reverse);
    let mut new = Screen::default();
    new.editor.put_str(0, 0, "あaい", Style::Normal);
    new.editor.set_caret(1, 0);
    new.dock.put_str(0, 1, "あa", Style::Normal);

    let mut memory = draw(&old, FULL_SCREEN, 320);
    let bytes = font_bytes();
    let font = Font::from_bytes(&bytes).unwrap();
    for rect in new.diff(&old) {
        paint(&new, rect, &font, &THEME, &mut [0; 1000], &mut memory).unwrap();
    }
    assert!(memory.pixels == draw(&new, FULL_SCREEN, 320).pixels);
}

#[test]
fn unknown_characters_become_a_box() {
    let mut screen = Screen::default();
    screen.editor.put_str(0, 0, "い", Style::Normal);
    let memory = draw(&screen, FULL_SCREEN, 320);
    // 1 ドット内側の枠
    assert_eq!(
        [memory.at(0, 21), memory.at(1, 21), memory.at(14, 21), memory.at(15, 21)],
        [2, 1, 1, 2]
    );
    assert_eq!(
        [memory.at(1, 28), memory.at(2, 28), memory.at(13, 28), memory.at(14, 28)],
        [1, 2, 2, 1]
    );
}

#[test]
fn bundled_font_covers_everyday_text() {
    let font = Font::from_bytes(SHINONOME).unwrap();
    let half = (' '..='~').chain('｡'..='ﾟ');
    assert!(half.into_iter().all(|c| matches!(font.glyph(c), Some(Glyph::Half(_)))));
    // 波線やダッシュは、よく使われる 2 通りの符号位置のどちらでも出る
    for c in "ぁんァヶー、。「」・…〜～―—－亜腕弌熙　".chars() {
        assert!(matches!(font.glyph(c), Some(Glyph::Full(_))), "{c}");
    }
    // 「一」は中ほどの横線 1 本
    let rows: Vec<u16> = (0..16).map(|y| font.glyph('一').unwrap().row(y)).collect();
    assert_eq!(rows.iter().filter(|r| r.count_ones() > 12).count(), 1);
}
