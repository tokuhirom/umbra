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
    /// 保存先のフォルダからの相対パス。区切りは `/`。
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
pub fn transfer_id(head: &[u8]) -> u64 {
    let [a, b, c, d, e, f, g, h, ..] = sha256(head);
    u64::from_le_bytes([a, b, c, d, e, f, g, h])
}

/// スマホから受け取る本文の上限 (バイト)。Umbra で開ける長さと同じ。
pub const MAX_BODY: u32 = 128 * 1024;

/// スマホからカードに送る名前か。保存先の直下にある文章のファイルだけにする。
pub fn is_receivable(name: &str) -> bool {
    let text = name.rsplit_once('.').is_some_and(|(stem, extension)| {
        !stem.is_empty()
            && (extension.eq_ignore_ascii_case("md") || extension.eq_ignore_ascii_case("txt"))
    });
    // カードの FAT で使えない文字も断る
    text && is_safe_path(name) && !name.contains(['/', ':', '*', '?', '"', '<', '>', '|'])
}

/// 大文字と小文字だけの違いは、カードでもスマホでも同じ名前になる。
pub fn is_same_name(a: &str, b: &str) -> bool {
    a.chars().flat_map(char::to_lowercase).eq(b.chars().flat_map(char::to_lowercase))
}

/// 受け取ってよいパスか。
///
/// 保管フォルダの外と、`.` で始まる名前を断る。`.` で始まるフォルダには、ほかのアプリの設定や
/// ゴミ箱がある。
pub fn is_safe_path(path: &str) -> bool {
    !path.contains(|c: char| c == '\\' || c.is_control())
        && path.split('/').all(|name| !name.is_empty() && !name.starts_with('.'))
}
