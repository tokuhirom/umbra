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

/// SD カード上のファイル。
pub trait Storage {
    type Error;

    /// `offset` から読み、読めたバイト数を返す。ファイル末尾では 0。
    fn read(&mut self, path: &str, offset: u64, buf: &mut [u8]) -> Result<usize, Self::Error>;

    /// 末尾に追記し、カードに書き終えてから戻る。
    fn append(&mut self, path: &str, data: &[u8]) -> Result<(), Self::Error>;

    /// 内容を丸ごと置き換える。途中で電源が落ちても元の内容か新しい内容のどちらかが残ること。
    fn replace(&mut self, path: &str, data: &[&[u8]]) -> Result<(), Self::Error>;
}

/// 接続済みの BLE GATT リンク。
pub trait BleLink {
    type Error;

    /// 1 回の書き込みで送れる最大バイト数 (ATT MTU - 3)。
    fn max_write_len(&self) -> usize;

    fn write(&mut self, data: &[u8]) -> Result<(), Self::Error>;

    /// 届いている通知を 1 つ読み、そのバイト数を返す。
    fn poll_notification(&mut self, buf: &mut [u8]) -> Result<Option<usize>, Self::Error>;
}

pub trait Battery {
    type Error;

    /// 電池残量 (0〜100)。
    fn percent(&mut self) -> Result<u8, Self::Error>;
}
