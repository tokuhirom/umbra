use crate::{Error, crc32};

const MAGIC: [u8; 4] = *b"UMOB";
const VERSION: u8 = 1;
/// magic(4) version(1) operation(1) path_len(2) body_len(4) queue(8) seq(8) created_at(8)
const HEADER_LEN: usize = 36;
const CRC_LEN: usize = 4;

/// 項目の識別子。作成時に決め、再送しても変えない。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ItemId {
    /// outbox を新しく作るたびに振る乱数。SD を初期化しても古い ID と衝突しない。
    pub queue: u64,
    /// キュー内の連番。
    pub seq: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Operation {
    /// ファイル全体を置き換える。
    Replace,
    /// ファイルの末尾に加える。2 回適用しないために受信側での ID の照合が必須。
    Append,
}

/// `outbox/` に追記する 1 件。
///
/// 形式はヘッダ、パス、本文、CRC32 (それより前の全体) の順。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OutboxItem<'a> {
    pub id: ItemId,
    pub operation: Operation,
    /// UNIX 時刻 (秒)。時計が合っていなければ 0。
    pub created_at: u64,
    /// Vault のルートからの相対パス。区切りは `/`。
    pub path: &'a str,
    pub body: &'a [u8],
}

impl<'a> OutboxItem<'a> {
    pub fn encoded_len(&self) -> usize {
        HEADER_LEN + self.path.len() + self.body.len() + CRC_LEN
    }

    /// `out` に書き込み、書いたバイト数を返す。
    pub fn encode(&self, out: &mut [u8]) -> Result<usize, Error> {
        let path_len = u16::try_from(self.path.len()).map_err(|_| Error::TooLong)?;
        let body_len = u32::try_from(self.body.len()).map_err(|_| Error::TooLong)?;
        if !is_safe_path(self.path) {
            return Err(Error::Malformed);
        }
        let len = self.encoded_len();
        let out = out.get_mut(..len).ok_or(Error::TooLong)?;
        let (content, crc) = out.split_at_mut(len - CRC_LEN);
        content[..4].copy_from_slice(&MAGIC);
        content[4] = VERSION;
        content[5] = match self.operation {
            Operation::Replace => 0,
            Operation::Append => 1,
        };
        content[6..8].copy_from_slice(&path_len.to_le_bytes());
        content[8..12].copy_from_slice(&body_len.to_le_bytes());
        content[12..20].copy_from_slice(&self.id.queue.to_le_bytes());
        content[20..28].copy_from_slice(&self.id.seq.to_le_bytes());
        content[28..36].copy_from_slice(&self.created_at.to_le_bytes());
        let (path, body) = content[HEADER_LEN..].split_at_mut(self.path.len());
        path.copy_from_slice(self.path.as_bytes());
        body.copy_from_slice(self.body);
        crc.copy_from_slice(&crc32(&[content]).to_le_bytes());
        Ok(len)
    }

    /// 先頭の 1 件を読み、それに続くデータも返す。
    pub fn decode(data: &'a [u8]) -> Result<(Self, &'a [u8]), Error> {
        let header = data.first_chunk::<HEADER_LEN>().ok_or(Error::Truncated)?;
        if header[..4] != MAGIC {
            return Err(Error::BadMagic);
        }
        if header[4] != VERSION {
            return Err(Error::UnsupportedVersion(header[4]));
        }
        let u64_at = |i: usize| {
            let mut bytes = [0; 8];
            bytes.copy_from_slice(&header[i..i + 8]);
            u64::from_le_bytes(bytes)
        };
        let path_len = usize::from(u16::from_le_bytes([header[6], header[7]]));
        let body_len = u32::from_le_bytes([header[8], header[9], header[10], header[11]]) as usize;
        let content_len = (HEADER_LEN + path_len).checked_add(body_len).ok_or(Error::Truncated)?;
        let (content, rest) = data.split_at_checked(content_len).ok_or(Error::Truncated)?;
        let (crc, rest) = rest.split_first_chunk::<CRC_LEN>().ok_or(Error::Truncated)?;
        if crc32(&[content]) != u32::from_le_bytes(*crc) {
            return Err(Error::BadCrc);
        }
        let operation = match header[5] {
            0 => Operation::Replace,
            1 => Operation::Append,
            _ => return Err(Error::Malformed),
        };
        let (path, body) = content[HEADER_LEN..].split_at(path_len);
        let path = core::str::from_utf8(path).map_err(|_| Error::Malformed)?;
        if !is_safe_path(path) {
            return Err(Error::Malformed);
        }
        let id = ItemId { queue: u64_at(12), seq: u64_at(20) };
        Ok((Self { id, operation, created_at: u64_at(28), path, body }, rest))
    }
}

/// Vault の外を指さない相対パスか。
fn is_safe_path(path: &str) -> bool {
    !path.contains(['\\', '\0']) && path.split('/').all(|p| !matches!(p, "" | "." | ".."))
}

/// 追記キューを先頭から順に読む。エラーを 1 回返したらそこで終わる。
#[derive(Debug, Clone)]
pub struct Records<'a> {
    rest: &'a [u8],
}

impl<'a> Records<'a> {
    pub fn new(data: &'a [u8]) -> Self {
        Self { rest: data }
    }
}

impl<'a> Iterator for Records<'a> {
    type Item = Result<OutboxItem<'a>, Error>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.rest.is_empty() {
            return None;
        }
        match OutboxItem::decode(self.rest) {
            Ok((item, rest)) => {
                self.rest = rest;
                Some(Ok(item))
            }
            Err(e) => {
                self.rest = &[];
                Some(Err(e))
            }
        }
    }
}
