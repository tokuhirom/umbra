//! BLE 同期プロトコルのデータ形式。
//!
//! `no_std` で、`alloc` も使わない。整数はすべてリトルエンディアン。
//!
//! 送る側は outbox のレコードを [`chunks`] で分割してそのまま送り、受ける側は
//! [`Chunk::offset`] の位置に書き込んで復元する。レコードには作成時に決まる
//! [`ItemId`] が付くので、受信側が適用済みの ID を覚えておけば再送しても重複しない。
#![no_std]

mod chunk;
mod crc32;
mod outbox;
mod state;

pub use chunk::{CHUNK_HEADER_LEN, Chunk, chunks};
pub use crc32::crc32;
pub use outbox::{ItemId, Operation, OutboxItem, Records};
pub use state::SyncState;

/// 仮の UUID。`umbra-gate` と合わせて確定させる。
pub const SERVICE_UUID: u128 = 0x7cca2b3b1ee9422f95716ce0895bb3fc;
/// PicoCalc から Android への書き込み。
pub const UPLOAD_UUID: u128 = 0x0a4e4cd0576c484da2f3d0ac9ae8748d;
/// Android から PicoCalc への受領通知。
pub const ACK_UUID: u128 = 0x565037fc82af4c608561cd514a5d83d6;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// 出力先が足りない、または長さがフィールドの上限を超える。
    TooLong,
    /// 途中で終わっている。追記中に電源が落ちたレコードもこれになる。
    Truncated,
    BadMagic,
    UnsupportedVersion(u8),
    BadCrc,
    /// CRC は合うが内容が不正。
    Malformed,
}
