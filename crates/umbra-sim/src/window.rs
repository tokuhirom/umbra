//! 実機と同じ 320×320 の画素をウィンドウに出す。

use std::cell::RefCell;
use std::collections::VecDeque;
use std::convert::Infallible;
use std::io;
use std::rc::Rc;
use std::time::Instant;

use minifb::{InputCallback, Scale, Window, WindowOptions};
use umbra_draw::{Font, SHINONOME, Theme, paint};
use umbra_ed::{Rect, SCREEN_HEIGHT, SCREEN_WIDTH};
use umbra_hal::{Display, Key, KeyEvent};

use crate::session::Session;

const WIDTH: usize = SCREEN_WIDTH as usize;
const HEIGHT: usize = SCREEN_HEIGHT as usize;
/// 一度に送る画素数。文字 1 行ぶん。
const STRIP: usize = WIDTH * 22;

pub fn run(mut session: Session, scale: Scale) -> Result<(), String> {
    let options = WindowOptions { scale, ..WindowOptions::default() };
    let mut window = Window::new("Umbra", WIDTH, HEIGHT, options)
        .map_err(|e| format!("ウィンドウを開けません: {e}"))?;
    window.set_target_fps(60);
    let keys = Keys::default();
    window.set_input_callback(Box::new(keys.clone()));

    let font = Font::from_bytes(SHINONOME).expect("同梱のフォント");
    let mut frame = Frame { pixels: vec![0; WIDTH * HEIGHT] };
    let mut strip = vec![0; STRIP];
    session.app.refresh();
    let all = Rect { x: 0, y: 0, width: SCREEN_WIDTH, height: SCREEN_HEIGHT };
    frame.paint(&session, &[all], &font, &mut strip);
    window.set_title(&format!("Umbra - {}", session.describe(&[])));

    while window.is_open() {
        // 借用したまま処理すると、次の入力を受け取れない
        while let Some(event) = keys.next() {
            let start = Instant::now();
            if session.handle(event) {
                return Ok(());
            }
            let dirty = session.app.refresh();
            frame.paint(&session, &dirty, &font, &mut strip);
            let ms = start.elapsed().as_secs_f64() * 1000.0;
            window.set_title(&format!("Umbra - {}、{ms:.1} ms", session.describe(&dirty)));
        }
        window.update_with_buffer(&frame.pixels, WIDTH, HEIGHT).map_err(|e| e.to_string())?;
    }
    // 閉じるボタンは止められないので、書きかけの文章を別のファイルに残す
    match session.rescue() {
        Ok(None) => {}
        Ok(Some(path)) => eprintln!("未保存の文章を {} に残しました", path.display()),
        Err(e) => return Err(rescue_failed(&e, &session)),
    }
    Ok(())
}

fn rescue_failed(e: &io::Error, session: &Session) -> String {
    format!("未保存の文章を残せませんでした: {e}\n\n{}", session.app.editor().text())
}

/// 画面の代わり。0RGB の 32 ビットで持つ。
struct Frame {
    pixels: Vec<u32>,
}

impl Frame {
    fn paint(&mut self, session: &Session, dirty: &[Rect], font: &Font, strip: &mut [u16]) {
        for &rect in dirty {
            let Ok(()) = paint(session.app.screen(), rect, font, &Theme::default(), strip, self);
        }
    }
}

impl Display for Frame {
    type Error = Infallible;

    fn blit(&mut self, x: u16, y: u16, w: u16, _: u16, pixels: &[u16]) -> Result<(), Infallible> {
        for (row, line) in pixels.chunks(usize::from(w)).enumerate() {
            let start = (usize::from(y) + row) * WIDTH + usize::from(x);
            for (to, &from) in self.pixels[start..].iter_mut().zip(line) {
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

/// 届いた順のキー入力。文字と特殊キーの順番が入れ替わらないよう、1 本の列にする。
#[derive(Clone, Default)]
struct Keys(Rc<RefCell<KeyQueue>>);

#[derive(Default)]
struct KeyQueue {
    events: VecDeque<KeyEvent>,
    shift: Held,
    ctrl: Held,
}

/// 左右にある修飾キーの状態。
#[derive(Default)]
struct Held([bool; 2]);

impl Held {
    fn any(&self) -> bool {
        self.0[0] || self.0[1]
    }
}

impl Keys {
    fn next(&self) -> Option<KeyEvent> {
        self.0.borrow_mut().events.pop_front()
    }
}

impl InputCallback for Keys {
    /// 配列と修飾キーを適用した後の文字。
    fn add_char(&mut self, code: u32) {
        let mut queue = self.0.borrow_mut();
        if let Some(c @ ' '..='~') = char::from_u32(code)
            && !queue.ctrl.any()
        {
            let shift = queue.shift.any();
            queue.events.push_back(KeyEvent { key: Key::Char(c), shift });
        }
    }

    /// 押したままの間は、繰り返し `down` が真で呼ばれる。
    fn set_key_state(&mut self, key: minifb::Key, down: bool) {
        use minifb::Key as K;
        let mut queue = self.0.borrow_mut();
        match key {
            K::LeftShift => queue.shift.0[0] = down,
            K::RightShift => queue.shift.0[1] = down,
            K::LeftCtrl => queue.ctrl.0[0] = down,
            K::RightCtrl => queue.ctrl.0[1] = down,
            _ => {}
        }
        let key = match key {
            _ if !down => return,
            K::Space if queue.ctrl.any() => Key::F(1),
            K::Enter | K::NumPadEnter => Key::Enter,
            K::Escape => Key::Esc,
            K::Tab => Key::Tab,
            K::Backspace => Key::Backspace,
            K::Delete => Key::Delete,
            K::Up => Key::Up,
            K::Down => Key::Down,
            K::Left => Key::Left,
            K::Right => Key::Right,
            K::Home => Key::Home,
            K::End => Key::End,
            K::F1 => Key::F(1),
            K::F2 => Key::F(2),
            K::F3 => Key::F(3),
            _ => return,
        };
        let shift = queue.shift.any();
        queue.events.push_back(KeyEvent { key, shift });
    }
}

#[cfg(test)]
mod tests {
    use minifb::Key as K;

    use super::*;

    #[test]
    fn keeps_the_order_of_characters_and_keys() {
        let mut keys = Keys::default();
        keys.set_key_state(K::A, true);
        keys.add_char('a'.into());
        // Enter は文字としても届くが、二重に数えない
        keys.set_key_state(K::Enter, true);
        keys.add_char('\r'.into());
        keys.set_key_state(K::Enter, false);
        keys.set_key_state(K::LeftShift, true);
        keys.set_key_state(K::Left, true);
        keys.set_key_state(K::LeftShift, false);
        keys.set_key_state(K::LeftCtrl, true);
        keys.set_key_state(K::Space, true);
        keys.add_char(' '.into());
        let events: Vec<_> = std::iter::from_fn(|| keys.next()).map(|e| (e.key, e.shift)).collect();
        let expected =
            [(Key::Char('a'), false), (Key::Enter, false), (Key::Left, true), (Key::F(1), false)];
        assert_eq!(events, expected);
    }

    #[test]
    fn expands_colors() {
        assert_eq!([rgb888(0), rgb888(0xffff), rgb888(0xf800)], [0, 0xffffff, 0xff0000]);
    }
}
