use umbra_hal::{Key, KeyEvent};
use umbra_ime::{Action, State};

/// 物理キーを IME の操作に割り当てる。
///
/// 標準のキーボードファームウェアでは `Shift + ←/→` が届かない可能性があるため、
/// 変換中の `Tab` で `←/→` の役割を文節移動と文節伸縮で切り替えられる (仮の割り当て)。
#[derive(Debug, Clone, Default)]
pub struct Keymap {
    resizing: bool,
}

impl Keymap {
    /// `←/→` が文節伸縮になっているか。
    pub fn is_resizing(&self) -> bool {
        self.resizing
    }

    /// IME が [`State::Idle`] でないときに `None` を返したキーは無視する。
    pub fn action(&mut self, event: KeyEvent, state: State) -> Option<Action> {
        if state != State::Converting {
            self.resizing = false;
        } else if event.key == Key::Tab {
            self.resizing = !self.resizing;
            return None;
        }
        let resize = self.resizing || event.shift;
        Some(match event.key {
            Key::Char(' ') if event.shift => Action::PrevCandidate,
            Key::Char(' ') | Key::Down => Action::Convert,
            Key::Up => Action::PrevCandidate,
            Key::Char(c) => Action::Input(c),
            Key::Left if resize => Action::ShrinkSegment,
            Key::Right if resize => Action::ExtendSegment,
            Key::Left => Action::FocusPrev,
            Key::Right => Action::FocusNext,
            Key::Enter => Action::Commit,
            Key::Esc => Action::Cancel,
            Key::Backspace => Action::Backspace,
            Key::F(1) => Action::ToggleMode,
            Key::F(4) => Action::Kana,
            _ => return None,
        })
    }
}
