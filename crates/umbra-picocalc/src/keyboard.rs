//! 本体のキーボードと電池を受け持つマイコン (STM32) の、I2C での読み方。
//!
//! 番地を 1 バイト書いてから 2 バイト読む。値は標準のファームウェアのソースによる。
//! <https://github.com/clockworkpi/PicoCalc/tree/master/Code/picocalc_keyboard>

use umbra_hal::{Charge, Key, KeyEvent};

pub const ADDRESS: u16 = 0x1f;
pub const VERSION: u8 = 0x01;
pub const FIFO: u8 = 0x09;
pub const BATTERY: u8 = 0x0b;

const PRESSED: u8 = 1;
const RELEASED: u8 = 3;
const SHIFT_LEFT: u8 = 0xa2;
const SHIFT_RIGHT: u8 = 0xa3;
const CONTROL: u8 = 0xa5;

/// 電源ボタンの短押し。長押しは、本体が直に電源を切る。
pub const POWER: u8 = 0x91;

/// FIFO から読んだ 2 バイトを、キーの入力にする。
///
/// 押し続けたときのくり返しは、標準のファームウェアが「押した」を続けて送ってくる。
#[derive(Debug, Clone, Copy, Default)]
pub struct Keys {
    shift_left: bool,
    shift_right: bool,
    control: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Read {
    /// 溜まっているものはない。
    Empty,
    /// 離したときや修飾キーなど、入力にならないもの。
    Skip,
    Key(KeyEvent),
    PowerButton,
}

impl Keys {
    pub fn read(&mut self, [state, code]: [u8; 2]) -> Read {
        let held = state != RELEASED;
        match (state, code) {
            (0, _) => return Read::Empty,
            (_, SHIFT_LEFT) => self.shift_left = held,
            (_, SHIFT_RIGHT) => self.shift_right = held,
            (_, CONTROL) => self.control = held,
            (PRESSED, POWER) => return Read::PowerButton,
            (PRESSED, b' ') if self.control => return Read::Key(self.event(Key::F(1))),
            (PRESSED, _) => {
                if let Some(key) = key(code) {
                    return Read::Key(self.event(key));
                }
            }
            _ => {}
        }
        Read::Skip
    }

    fn event(&self, key: Key) -> KeyEvent {
        KeyEvent { key, shift: self.shift_left || self.shift_right }
    }
}

fn key(code: u8) -> Option<Key> {
    Some(match code {
        0x08 => Key::Backspace,
        0x09 => Key::Tab,
        0x0a => Key::Enter,
        0x20..0x7f => Key::Char(code.into()),
        0x81..=0x89 => Key::F(code - 0x80),
        0x90 => Key::F(10),
        0xb1 => Key::Esc,
        0xb4 => Key::Left,
        // Shift+↑/↓ は PageUp/PageDown になって届く
        0xb5 | 0xd6 => Key::Up,
        0xb6 | 0xd7 => Key::Down,
        0xb7 => Key::Right,
        0xd2 => Key::Home,
        0xd4 => Key::Delete,
        0xd5 => Key::End,
        _ => return None,
    })
}

/// [`BATTERY`] の値。0 は、電池がないときと区別できない。
pub fn charge([register, value]: [u8; 2]) -> Option<Charge> {
    let percent = value & 0x7f;
    let valid = register == BATTERY && (1..=100).contains(&percent);
    valid.then_some(Charge { percent, charging: value & 0x80 != 0 })
}

/// [`VERSION`] の値。1.6 なら `(1, 6)`。
pub fn version([_, value]: [u8; 2]) -> (u8, u8) {
    (value >> 4, value & 0xf)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(key: Key, shift: bool) -> Read {
        Read::Key(KeyEvent { key, shift })
    }

    #[test]
    fn reads_keys_and_modifiers() {
        let mut keys = Keys::default();
        assert_eq!(keys.read([0, 0]), Read::Empty);
        assert_eq!(keys.read([1, b'a']), event(Key::Char('a'), false));
        // 押し続けている印と、離した印
        assert_eq!(keys.read([2, 0xb1]), Read::Skip);
        assert_eq!(keys.read([3, b'a']), Read::Skip);
        assert_eq!(keys.read([1, SHIFT_LEFT]), Read::Skip);
        assert_eq!(keys.read([1, SHIFT_RIGHT]), Read::Skip);
        assert_eq!(keys.read([3, SHIFT_RIGHT]), Read::Skip);
        assert_eq!(keys.read([1, 0xb4]), event(Key::Left, true));
        assert_eq!(keys.read([3, SHIFT_LEFT]), Read::Skip);
        assert_eq!(keys.read([1, 0x90]), event(Key::F(10), false));
        assert_eq!(keys.read([1, CONTROL]), Read::Skip);
        assert_eq!(keys.read([1, b' ']), event(Key::F(1), false));
        assert_eq!(keys.read([3, CONTROL]), Read::Skip);
        assert_eq!(keys.read([1, b' ']), event(Key::Char(' '), false));
        assert_eq!(keys.read([1, POWER]), Read::PowerButton);
        assert_eq!(keys.read([1, 0xff]), Read::Skip);
    }

    #[test]
    fn reads_the_battery() {
        assert_eq!(charge([BATTERY, 73]), Some(Charge { percent: 73, charging: false }));
        assert_eq!(charge([BATTERY, 0x80 | 42]), Some(Charge { percent: 42, charging: true }));
        assert_eq!([charge([BATTERY, 0]), charge([BATTERY, 101]), charge([0, 50])], [None; 3]);
        assert_eq!(version([0, 0x16]), (1, 6));
    }
}
