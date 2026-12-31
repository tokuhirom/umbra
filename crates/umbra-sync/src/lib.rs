//! PicoCalc と Android の間で原稿をそろえる手順。
//!
//! `no_std` + `alloc`。形式と手順は `docs/sync-protocol.md` にある。時計も無線も持たず、呼び出し側が
//! 時刻と届いたバイト列を渡し、返ってきたバイト列を送る。本文は RAM に置かず、送る分だけカードから読む。
#![no_std]

extern crate alloc;

mod card;
mod crc32;
mod downlink;
mod head;
mod message;
mod session;
mod sha256;
mod state;
mod unsent;
mod uplink;

pub use crc32::crc32;
pub use head::{DELETED, Head, MAX_BODY, is_receivable, is_safe_path, is_same_name, transfer_id};
pub use message::{Error, MIN_WRITE_LEN, Message, Reason};
pub use session::{End, Event, Session, Step};
pub use sha256::{Digest, Sha256, digest_file, sha256};
pub use state::SyncState;
pub use unsent::Unsent;

/// 受け取る側が用意する GATT サービス。
pub const SERVICE_UUID: u128 = 0x7cca2b3b1ee9422f95716ce0895bb3fc;
/// PicoCalc から Android への書き込み。
pub const UPLOAD_UUID: u128 = 0x0a4e4cd0576c484da2f3d0ac9ae8748d;
/// Android から PicoCalc への通知。
pub const REPLY_UUID: u128 = 0x565037fc82af4c608561cd514a5d83d6;

/// 受け取ったと確かめられていないデータを、続けて送ってよい量 (バイト)。
pub const WINDOW: u32 = 4096;
/// 受け取る側は、前に知らせてからこれだけ届くたびに位置を知らせる。
pub const REPORT_EVERY: u32 = WINDOW / 2;
