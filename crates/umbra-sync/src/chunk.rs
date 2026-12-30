use crate::{Error, crc32};

const VERSION: u8 = 1;
/// version(1) reserved(1) payload_len(2) transfer(4) offset(4) total_len(4) crc32(4)
pub const CHUNK_HEADER_LEN: usize = 20;
const CRC_AT: usize = 16;

/// 1 回の GATT 書き込みで送る断片。
///
/// 通し番号でなくバイト位置を持つので、重複や順序の入れ替わりがあっても同じ結果になり、
/// 再接続で MTU が変わっても続きから送れる。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Chunk<'a> {
    /// どの転送の断片か。
    pub transfer: u32,
    pub offset: u32,
    pub total_len: u32,
    pub payload: &'a [u8],
}

impl<'a> Chunk<'a> {
    /// `out` に書き込み、書いたバイト数を返す。
    pub fn encode(&self, out: &mut [u8]) -> Result<usize, Error> {
        let len = CHUNK_HEADER_LEN + self.payload.len();
        let payload_len = u16::try_from(self.payload.len()).map_err(|_| Error::TooLong)?;
        let out = out.get_mut(..len).ok_or(Error::TooLong)?;
        out[0] = VERSION;
        out[1] = 0;
        out[2..4].copy_from_slice(&payload_len.to_le_bytes());
        out[4..8].copy_from_slice(&self.transfer.to_le_bytes());
        out[8..12].copy_from_slice(&self.offset.to_le_bytes());
        out[12..16].copy_from_slice(&self.total_len.to_le_bytes());
        let crc = crc32(&[&out[..CRC_AT], self.payload]);
        out[CRC_AT..CHUNK_HEADER_LEN].copy_from_slice(&crc.to_le_bytes());
        out[CHUNK_HEADER_LEN..].copy_from_slice(self.payload);
        Ok(len)
    }

    /// `data` は 1 回の書き込みで届いた全体。
    pub fn decode(data: &'a [u8]) -> Result<Self, Error> {
        let (header, payload) =
            data.split_first_chunk::<CHUNK_HEADER_LEN>().ok_or(Error::Truncated)?;
        if header[0] != VERSION {
            return Err(Error::UnsupportedVersion(header[0]));
        }
        let u32_at =
            |i: usize| u32::from_le_bytes([header[i], header[i + 1], header[i + 2], header[i + 3]]);
        let payload_len = usize::from(u16::from_le_bytes([header[2], header[3]]));
        let payload = payload.get(..payload_len).ok_or(Error::Truncated)?;
        if crc32(&[&header[..CRC_AT], payload]) != u32_at(CRC_AT) {
            return Err(Error::BadCrc);
        }
        let chunk = Self { transfer: u32_at(4), offset: u32_at(8), total_len: u32_at(12), payload };
        match chunk.offset.checked_add(payload_len as u32) {
            Some(end) if end <= chunk.total_len => Ok(chunk),
            _ => Err(Error::Malformed),
        }
    }
}

/// `data` を、エンコード後の長さが `max_len` 以下の断片に分ける。
///
/// `max_len` がヘッダ以下なら 1 バイトも送れないので `TooLong` を返す
/// (BLE の既定 MTU 23 では足りず、MTU の拡張が必要)。
pub fn chunks(
    transfer: u32,
    data: &[u8],
    max_len: usize,
) -> Result<impl Iterator<Item = Chunk<'_>>, Error> {
    let total_len = u32::try_from(data.len()).map_err(|_| Error::TooLong)?;
    let size = max_len.saturating_sub(CHUNK_HEADER_LEN).min(usize::from(u16::MAX));
    if size == 0 {
        return Err(Error::TooLong);
    }
    Ok(data.chunks(size).enumerate().map(move |(i, payload)| Chunk {
        transfer,
        offset: (i * size) as u32,
        total_len,
        payload,
    }))
}
