use alloc::vec::Vec;

use crate::message::Error;
use crate::sha256::{Digest, sha256};

/// 消したことを伝えるときに、本文の SHA-256 の代わりに置く値。本文は空にする。
pub const DELETED: Digest = [0; 32];

/// 送るデータの先頭に付ける、原稿の情報。この直後に本文が続く。
///
/// 形式は digest(32) 件数(1) known(32×件数) path_len(2) path の順。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Head<'a> {
    /// Vault のルートからの相対パス。区切りは `/`。
    pub path: &'a str,
    /// 本文の SHA-256 か、[`DELETED`]。
    pub digest: Digest,
    /// 上書きするか消してよい内容の SHA-256。この原稿の元になった、以前の内容。
    pub known: Vec<Digest>,
}

impl<'a> Head<'a> {
    pub fn encode(&self) -> Result<Vec<u8>, Error> {
        let known = u8::try_from(self.known.len()).map_err(|_| Error::TooLong)?;
        let path_len = u16::try_from(self.path.len()).map_err(|_| Error::TooLong)?;
        Ok([
            &self.digest[..],
            &[known],
            self.known.as_flattened(),
            &path_len.to_le_bytes(),
            self.path.as_bytes(),
        ]
        .concat())
    }

    /// 本文の始まる位置も返す。まだ足りなければ `Truncated`。
    pub fn decode(data: &'a [u8]) -> Result<(Self, usize), Error> {
        let (digest, rest) = data.split_first_chunk().ok_or(Error::Truncated)?;
        let (&count, rest) = rest.split_first().ok_or(Error::Truncated)?;
        let (known, rest) =
            rest.split_at_checked(usize::from(count) * 32).ok_or(Error::Truncated)?;
        let (&len, rest) = rest.split_first_chunk().ok_or(Error::Truncated)?;
        let path = rest.get(..usize::from(u16::from_le_bytes(len))).ok_or(Error::Truncated)?;
        let head = Self {
            path: core::str::from_utf8(path).map_err(|_| Error::Malformed)?,
            digest: *digest,
            known: known.as_chunks().0.to_vec(),
        };
        Ok((head, data.len() - rest.len() + path.len()))
    }
}

/// 同じ原稿、同じ元の内容なら同じになる番号。再起動しても続きから送れ、届いたかも確かめられる。
pub(crate) fn transfer_id(head: &[u8]) -> u64 {
    let [a, b, c, d, e, f, g, h, ..] = sha256(head);
    u64::from_le_bytes([a, b, c, d, e, f, g, h])
}

/// 受け取ってよいパスか。
///
/// 保管フォルダの外と、`.` で始まる名前を断る。`.obsidian` に書けると、Obsidian の設定や
/// プラグインを書き換えられてしまう。
pub fn is_safe_path(path: &str) -> bool {
    !path.contains(|c: char| c == '\\' || c.is_control())
        && path.split('/').all(|name| !name.is_empty() && !name.starts_with('.'))
}
