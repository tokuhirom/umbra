//! ハードウェア抽象化層。Phase 1 ではトレイトの定義だけを置く。
//!
//! 実機が届いてから見直す前提の仮の形で、どれもブロッキングしない呼び出しにしている。
#![no_std]

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    /// 修飾キー適用後の文字。`Space` は `Char(' ')`。
    Char(char),
    Enter,
    Esc,
    Tab,
    Backspace,
    Delete,
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    /// `F1` は `F(1)`。
    F(u8),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyEvent {
    pub key: Key,
    pub shift: bool,
}

pub trait Keyboard {
    type Error;

    /// 溜まっているキーイベントを 1 つ取り出す。
    fn poll(&mut self) -> Result<Option<KeyEvent>, Self::Error>;
}

pub trait Display {
    type Error;

    /// 矩形を RGB565 の画素で塗る。`pixels` は行優先で `width * height` 個。
    fn blit(
        &mut self,
        x: u16,
        y: u16,
        width: u16,
        height: u16,
        pixels: &[u16],
    ) -> Result<(), Self::Error>;
}

/// ファイルの大きさと更新の目印。前と違えば、ほかで書き換えられている。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stat {
    pub len: u64,
    /// 更新日時など、書き換えると変わる値。
    pub modified: u64,
}

/// 原稿の保管フォルダ。パスは保管フォルダからの相対で、`/` で区切る。
pub trait Storage {
    type Error;

    /// ファイルがなければ `None`。
    fn stat(&mut self, path: &str) -> Result<Option<Stat>, Self::Error>;

    /// `dir` の直下にあるものを (名前, フォルダか) で順に渡す。順番は決まっていない。
    /// 保管フォルダそのものは空文字列で表す。
    fn list(&mut self, dir: &str, each: &mut dyn FnMut(&str, bool)) -> Result<(), Self::Error>;

    /// `offset` から読み、読めたバイト数を返す。ファイル末尾では 0。
    fn read(&mut self, path: &str, offset: u64, buf: &mut [u8]) -> Result<usize, Self::Error>;

    /// 空のファイルを作る。同じ名前のものがすでにあれば、触らずに偽を返す。
    fn create(&mut self, path: &str) -> Result<bool, Self::Error>;

    /// 末尾に追記し、カードに書き終えてから戻る。
    fn append(&mut self, path: &str, data: &[u8]) -> Result<(), Self::Error>;

    /// 内容を丸ごと置き換え、カードに書き終えてから戻る。ファイルや途中のフォルダがなければ作る。
    /// 途中で電源が落ちても元の内容か新しい内容のどちらかが残ること。
    fn replace(&mut self, path: &str, data: &[&[u8]]) -> Result<(), Self::Error>;

    /// ファイルを移す。`to` がすでにあれば、触らずに偽を返す。途中のフォルダがなければ作る。
    /// 途中で電源が落ちても、`from` か `to` の少なくとも一方に全文が残ること。
    fn rename(&mut self, from: &str, to: &str) -> Result<bool, Self::Error>;

    /// `to` を `from` の中身で置き換え、`from` をなくす。`to` がなければ [`Storage::rename`] と同じ。
    /// 途中で電源が落ちても `to` には元の内容か新しい内容のどちらかが残ること。`from` は失われてもよい。
    fn replace_with(&mut self, from: &str, to: &str) -> Result<(), Self::Error>;
}

/// フォルダを持たない保管場所のための [`Storage::list`]。`paths` は並べ替えてあること。
pub fn list_paths<'a>(
    paths: impl Iterator<Item = &'a str>,
    dir: &str,
    each: &mut dyn FnMut(&str, bool),
) {
    let mut last_folder = None;
    for path in paths {
        let rest = match dir {
            "" => Some(path),
            _ => path.strip_prefix(dir).and_then(|p| p.strip_prefix('/')),
        };
        match rest.map(|rest| rest.split_once('/').ok_or(rest)) {
            Some(Ok((folder, _))) if last_folder != Some(folder) => {
                last_folder = Some(folder);
                each(folder, true);
            }
            Some(Err(name)) => each(name, false),
            _ => {}
        }
    }
}

/// 接続済みの BLE GATT リンク。
pub trait BleLink {
    type Error;

    /// 1 回の書き込みで送れる最大バイト数 (ATT MTU - 3)。
    fn max_write_len(&self) -> usize;

    /// いま書き込めるか。前の書き込みが詰まっていれば偽。
    fn can_write(&mut self) -> bool;

    fn write(&mut self, data: &[u8]) -> Result<(), Self::Error>;

    /// 届いている通知を 1 つ読み、そのバイト数を返す。
    fn poll_notification(&mut self, buf: &mut [u8]) -> Result<Option<usize>, Self::Error>;
}

/// 電池の状態。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Charge {
    /// 残量 (0〜100)。
    pub percent: u8,
    pub charging: bool,
}

pub trait Battery {
    type Error;

    /// 電池が入っていないか、まだ分からなければ `None`。
    fn charge(&mut self) -> Result<Option<Charge>, Self::Error>;
}

/// 時刻と、その場所の時差。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Time {
    /// UNIX 時刻 (秒)。
    pub unix: u64,
    /// UTC より進んでいる分数。日本なら 540。
    pub utc_offset_minutes: i16,
}

impl Time {
    /// その場所での時と分。
    pub fn hour_minute(&self) -> (u8, u8) {
        const DAY: i64 = 24 * 60;
        // 1 日の範囲に収めてから足すので、桁あふれしない
        let utc = (self.unix / 60 % DAY as u64) as i64;
        let local = (utc + i64::from(self.utc_offset_minutes)).rem_euclid(DAY);
        ((local / 60) as u8, (local % 60) as u8)
    }
}

pub trait Clock {
    type Error;

    /// 時刻がまだ合っていなければ `None`。
    fn now(&mut self) -> Result<Option<Time>, Self::Error>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shows_the_time_of_the_place() {
        let at = |unix, utc_offset_minutes| Time { unix, utc_offset_minutes }.hour_minute();
        assert_eq!(at(0, 0), (0, 0));
        assert_eq!(at(15 * 3600 - 1, 540), (23, 59));
        assert_eq!(at(15 * 3600, 540), (0, 0));
        assert_eq!(at(0, -210), (20, 30));
        assert_eq!(at(u64::MAX, i16::MAX), (1, 7));
    }
}
