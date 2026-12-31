use crate::crc32;

const VERSION: u8 = 1;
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
    /// 時刻を求める。接続して最初に送る。
    Hello,
    /// `Hello` への返事。
    Time {
        unix: u64,
        utc_offset_minutes: i16,
    },
    /// これから `total` バイトを送りたい。続きの位置を尋ね直すときにも使う。
    Offer {
        id: u64,
        total: u32,
    },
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

impl<'a> Message<'a> {
    /// 1 回に `max_len` バイトまで書けるとき、`Data` に入る本文の長さ。
    pub const fn payload_len(max_len: usize) -> usize {
        max_len.saturating_sub(DATA_OVERHEAD)
    }

    /// `out` に書き込み、書いたバイト数を返す。
    pub fn encode(&self, out: &mut [u8]) -> Result<usize, Error> {
        let mut w = Writer { out, len: 0 };
        let kind = match self {
            Message::Hello => 1,
            Message::Offer { .. } => 2,
            Message::Data { .. } => 3,
            Message::Time { .. } => 0x81,
            Message::Want { .. } => 0x82,
            Message::Saved { .. } => 0x83,
            Message::Refused { .. } => 0x84,
        };
        w.put(&[VERSION, kind])?;
        match self {
            Message::Hello => {}
            Message::Time { unix, utc_offset_minutes } => {
                w.put(&unix.to_le_bytes())?;
                w.put(&utc_offset_minutes.to_le_bytes())?;
            }
            Message::Offer { id, total: n } | Message::Want { id, offset: n } => {
                w.put(&id.to_le_bytes())?;
                w.put(&n.to_le_bytes())?;
            }
            Message::Data { id, offset, payload } => {
                w.put(&id.to_le_bytes())?;
                w.put(&offset.to_le_bytes())?;
                w.put(payload)?;
            }
            Message::Saved { id, renamed } => {
                w.put(&id.to_le_bytes())?;
                w.put(&[u8::from(*renamed)])?;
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
            1 => Message::Hello,
            0x81 => {
                let unix = u64::from_le_bytes(take(rest)?);
                let utc_offset_minutes = i16::from_le_bytes(take(rest)?);
                // 実在する時差は -12 時間から +14 時間まで
                if !(-12 * 60..=14 * 60).contains(&utc_offset_minutes) {
                    return Err(Error::Malformed);
                }
                Message::Time { unix, utc_offset_minutes }
            }
            2 | 3 | 0x82..=0x84 => {
                let id = u64::from_le_bytes(take(rest)?);
                match kind {
                    2 => Message::Offer { id, total: u32::from_le_bytes(take(rest)?) },
                    3 => {
                        let offset = u32::from_le_bytes(take(rest)?);
                        Message::Data { id, offset, payload: core::mem::take(rest) }
                    }
                    0x82 => Message::Want { id, offset: u32::from_le_bytes(take(rest)?) },
                    0x83 => match take(rest)? {
                        [renamed @ (0 | 1)] => Message::Saved { id, renamed: renamed == 1 },
                        _ => return Err(Error::Malformed),
                    },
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
