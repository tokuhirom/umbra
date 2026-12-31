use crate::crc32;

const VERSION: u8 = 2;
/// version(1) kind(1)
const HEADER_LEN: usize = 2;
const CRC_LEN: usize = 4;
const DATA_OVERHEAD: usize = HEADER_LEN + 8 + 4 + CRC_LEN;
/// 1 回に書ける長さの下限。BLE の既定の MTU (23) でも、遅いだけで最後まで送れる。
pub const MIN_WRITE_LEN: usize = 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// 出力先が足りない。
    TooLong,
    Truncated,
    BadCrc,
    UnsupportedVersion(u8),
    /// CRC は合うが内容が不正。
    Malformed,
}

/// 受け取れない理由。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reason {
    /// 保管フォルダの外や、`.` で始まる場所を指している。
    Path,
    TooLarge,
    /// 書き込めなかった。空きがないなど。
    Storage,
}

/// 1 回の GATT 書き込みか通知で送るもの。整数はリトルエンディアン。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Message<'a> {
    /// 時刻を求める。接続して最初に送る。`card` はカードの番号で、まだなければ 0。
    Hello {
        card: u64,
    },
    /// `Hello` への返事。`card` は、届いた番号の下 4 バイト。
    Time {
        card: u32,
        unix: u64,
        utc_offset_minutes: i16,
    },
    /// これから `total` バイトを送りたい。続きの位置を尋ね直すときにも使う。
    Offer {
        id: u64,
        total: u32,
    },
    /// どちらの向きにも使う。
    Data {
        id: u64,
        offset: u32,
        payload: &'a [u8],
    },
    /// `offset` より前は届いた。続きがほしい。
    Want {
        id: u64,
        offset: u32,
    },
    /// 保存した。`renamed` なら、相手側の変更を残すために別の名前にした。
    Saved {
        id: u64,
        renamed: bool,
    },
    Refused {
        id: u64,
        reason: Reason,
    },
    /// 相手側で変わったものを 1 件求める。`restart` なら、調べ直すところから始める。
    Next {
        card: u64,
        restart: bool,
    },
    /// `offset` から `len` バイトまでを求める。返事は [`Message::Data`]。
    Fetch {
        id: u64,
        offset: u32,
        len: u16,
    },
    /// 受け取りを終えた。`stored` でなければ、カード側の都合で見送った。
    Took {
        id: u64,
        stored: bool,
    },
    /// `Next` への返事。渡したいものがある。
    Give {
        id: u64,
        total: u32,
    },
    /// `Next` への返事。もう渡すものはない。
    Nothing,
    /// `Next` への返事。まだ調べている途中なので、もう一度尋ねてほしい。
    Checking,
    /// `Took` への返事。
    Noted {
        id: u64,
    },
}

/// 固定長の値を先頭から順に書く。
struct Writer<'a> {
    out: &'a mut [u8],
    len: usize,
}

impl Writer<'_> {
    fn put(&mut self, bytes: &[u8]) -> Result<(), Error> {
        let end = self.len + bytes.len();
        self.out.get_mut(self.len..end).ok_or(Error::TooLong)?.copy_from_slice(bytes);
        self.len = end;
        Ok(())
    }
}

fn take<const N: usize>(rest: &mut &[u8]) -> Result<[u8; N], Error> {
    let (value, tail) = rest.split_first_chunk().ok_or(Error::Malformed)?;
    *rest = tail;
    Ok(*value)
}

fn flag(rest: &mut &[u8]) -> Result<bool, Error> {
    match take(rest)? {
        [value @ (0 | 1)] => Ok(value == 1),
        _ => Err(Error::Malformed),
    }
}

impl<'a> Message<'a> {
    /// 1 回に `max_len` バイトまで書けるとき、`Data` に入る本文の長さ。
    pub const fn payload_len(max_len: usize) -> usize {
        max_len.saturating_sub(DATA_OVERHEAD)
    }

    /// `out` に書き込み、書いたバイト数を返す。
    pub fn encode(&self, out: &mut [u8]) -> Result<usize, Error> {
        let mut w = Writer { out, len: 0 };
        let kind = match self {
            Message::Hello { .. } => 1,
            Message::Offer { .. } => 2,
            Message::Data { .. } => 3,
            Message::Next { .. } => 4,
            Message::Fetch { .. } => 5,
            Message::Took { .. } => 6,
            Message::Time { .. } => 0x81,
            Message::Want { .. } => 0x82,
            Message::Saved { .. } => 0x83,
            Message::Refused { .. } => 0x84,
            Message::Give { .. } => 0x85,
            Message::Nothing => 0x86,
            Message::Checking => 0x87,
            Message::Noted { .. } => 0x88,
        };
        w.put(&[VERSION, kind])?;
        match self {
            Message::Nothing | Message::Checking => {}
            Message::Hello { card: id } | Message::Noted { id } => w.put(&id.to_le_bytes())?,
            Message::Time { card, unix, utc_offset_minutes } => {
                w.put(&card.to_le_bytes())?;
                w.put(&unix.to_le_bytes())?;
                w.put(&utc_offset_minutes.to_le_bytes())?;
            }
            Message::Offer { id, total: n }
            | Message::Want { id, offset: n }
            | Message::Give { id, total: n } => {
                w.put(&id.to_le_bytes())?;
                w.put(&n.to_le_bytes())?;
            }
            Message::Data { id, offset, payload } => {
                w.put(&id.to_le_bytes())?;
                w.put(&offset.to_le_bytes())?;
                w.put(payload)?;
            }
            Message::Fetch { id, offset, len } => {
                w.put(&id.to_le_bytes())?;
                w.put(&offset.to_le_bytes())?;
                w.put(&len.to_le_bytes())?;
            }
            Message::Saved { id, renamed: flag }
            | Message::Next { card: id, restart: flag }
            | Message::Took { id, stored: flag } => {
                w.put(&id.to_le_bytes())?;
                w.put(&[u8::from(*flag)])?;
            }
            Message::Refused { id, reason } => {
                w.put(&id.to_le_bytes())?;
                w.put(&[match reason {
                    Reason::Path => 1,
                    Reason::TooLarge => 2,
                    Reason::Storage => 3,
                }])?;
            }
        }
        let crc = crc32(&[&w.out[..w.len]]);
        w.put(&crc.to_le_bytes())?;
        Ok(w.len)
    }

    /// `data` は 1 回の書き込みか通知で届いた全体。
    pub fn decode(data: &'a [u8]) -> Result<Self, Error> {
        let (content, crc) = data.split_last_chunk::<CRC_LEN>().ok_or(Error::Truncated)?;
        if crc32(&[content]) != u32::from_le_bytes(*crc) {
            return Err(Error::BadCrc);
        }
        let (&[version, kind], mut rest) =
            content.split_first_chunk::<HEADER_LEN>().ok_or(Error::Truncated)?;
        if version != VERSION {
            return Err(Error::UnsupportedVersion(version));
        }
        let rest = &mut rest;
        let message = match kind {
            0x86 => Message::Nothing,
            0x87 => Message::Checking,
            0x81 => {
                let card = u32::from_le_bytes(take(rest)?);
                let unix = u64::from_le_bytes(take(rest)?);
                let utc_offset_minutes = i16::from_le_bytes(take(rest)?);
                // 実在する時差は -12 時間から +14 時間まで
                if !(-12 * 60..=14 * 60).contains(&utc_offset_minutes) {
                    return Err(Error::Malformed);
                }
                Message::Time { card, unix, utc_offset_minutes }
            }
            1..=6 | 0x82..=0x85 | 0x88 => {
                let id = u64::from_le_bytes(take(rest)?);
                match kind {
                    1 => Message::Hello { card: id },
                    2 => Message::Offer { id, total: u32::from_le_bytes(take(rest)?) },
                    3 => {
                        let offset = u32::from_le_bytes(take(rest)?);
                        Message::Data { id, offset, payload: core::mem::take(rest) }
                    }
                    0x82 => Message::Want { id, offset: u32::from_le_bytes(take(rest)?) },
                    4 => Message::Next { card: id, restart: flag(rest)? },
                    5 => {
                        let offset = u32::from_le_bytes(take(rest)?);
                        Message::Fetch { id, offset, len: u16::from_le_bytes(take(rest)?) }
                    }
                    6 => Message::Took { id, stored: flag(rest)? },
                    0x83 => Message::Saved { id, renamed: flag(rest)? },
                    0x85 => Message::Give { id, total: u32::from_le_bytes(take(rest)?) },
                    0x88 => Message::Noted { id },
                    _ => {
                        let reason = match take(rest)? {
                            [1] => Reason::Path,
                            [2] => Reason::TooLarge,
                            [3] => Reason::Storage,
                            _ => return Err(Error::Malformed),
                        };
                        Message::Refused { id, reason }
                    }
                }
            }
            _ => return Err(Error::Malformed),
        };
        if rest.is_empty() { Ok(message) } else { Err(Error::Malformed) }
    }
}
