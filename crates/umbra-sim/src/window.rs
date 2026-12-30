//! 実機と同じ 320×320 の画素をウィンドウに出す。

use std::cell::RefCell;
use std::collections::VecDeque;
use std::io;
use std::rc::Rc;
use std::time::Instant;

use minifb::{InputCallback, Scale, Window, WindowOptions};
use umbra_ed::{SCREEN_HEIGHT, SCREEN_WIDTH};
use umbra_hal::{Key, KeyEvent};
use umbra_sim::Frame;

use crate::session::Session;

const WIDTH: usize = SCREEN_WIDTH as usize;
const HEIGHT: usize = SCREEN_HEIGHT as usize;

pub fn run(mut session: Session, scale: Scale) -> Result<(), String> {
    let options = WindowOptions { scale, ..WindowOptions::default() };
    let mut window = Window::new("Umbra", WIDTH, HEIGHT, options)
        .map_err(|e| format!("ウィンドウを開けません: {e}"))?;
    window.set_target_fps(60);
    let keys = Keys::default();
    window.set_input_callback(Box::new(keys.clone()));

    session.app.refresh();
    let mut frame = Frame::new(session.app.screen());
    window.set_title(&format!("Umbra - {}", session.describe(&[])));

    while window.is_open() {
        // 借用したまま処理すると、次の入力を受け取れない
        while let Some(event) = keys.next() {
            let start = Instant::now();
            if session.handle(event) {
                return Ok(());
            }
            let dirty = session.app.refresh();
            frame.paint(session.app.screen(), &dirty);
            let ms = start.elapsed().as_secs_f64() * 1000.0;
            window.set_title(&format!("Umbra - {}、{ms:.1} ms", session.describe(&dirty)));
        }
        window.update_with_buffer(frame.pixels(), WIDTH, HEIGHT).map_err(|e| e.to_string())?;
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
            K::F4 => Key::F(4),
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
}
