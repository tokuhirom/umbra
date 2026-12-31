//! 選ばれたフォルダを、PicoCalc のカードとそろえる側の処理。
//!
//! `no_std` + `alloc`。手順のテストで Android の役をし、Android アプリの処理が従う手本になる。
//! 形式と手順は `docs/sync-protocol.md` にある。
#![no_std]

extern crate alloc;

mod outgoing;

use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use outgoing::Outgoing;
use umbra_hal::Storage;
use umbra_sync::{
    DELETED, Digest, Error, Head, Message, REPORT_EVERY, Reason, digest_file, is_safe_path,
    is_same_name, sha256,
};

/// 受け取るデータの上限 (バイト)。
pub const MAX_TOTAL: u32 = 16 * 1024 * 1024;

/// 受け取りかけのデータ。id(8) total(4) に続けて、届いた分を置く。
const PARTIAL: &str = "partial";
const PARTIAL_HEADER_LEN: usize = 12;
/// 原稿ごとに、最後に保存したもの。新しい順で、1 行に `id<TAB>別名なら 1<TAB>SHA-256<TAB>パス`。
const SAVED: &str = "saved";
const MAX_SAVED: usize = 1000;
/// 消したものを移す、保存先の中のフォルダ。
const TRASH: &str = ".trash";

struct Partial {
    id: u64,
    total: u32,
    /// 届いた長さ。
    received: u32,
    /// 最後に相手へ知らせた位置。
    reported: u32,
}

struct Saved {
    id: u64,
    renamed: bool,
    digest: Digest,
    path: String,
}

/// 受け取る側。`vault` は原稿の保管場所、`private` はアプリだけが使う場所。
///
/// 再起動すると [`Gate::new`] で途中から続ける。
pub struct Gate<V, P> {
    vault: V,
    private: P,
    partial: Option<Partial>,
    saved: Vec<Saved>,
    outgoing: Outgoing,
}

enum Failure<E> {
    /// 途中で壊れていた。最初からもらい直す。
    Corrupt,
    Path,
    Storage(E),
}

impl<E> From<E> for Failure<E> {
    fn from(e: E) -> Self {
        Self::Storage(e)
    }
}

impl<V, P, E> Gate<V, P>
where
    V: Storage<Error = E>,
    P: Storage<Error = E>,
{
    pub fn new(vault: V, mut private: P) -> Result<Self, E> {
        let partial = read(&mut private, PARTIAL)?;
        let partial = partial.split_first_chunk::<PARTIAL_HEADER_LEN>().map(|(header, data)| {
            let [id @ .., a, b, c, d] = *header;
            let received = data.len() as u32;
            Partial {
                id: u64::from_le_bytes(id),
                total: u32::from_le_bytes([a, b, c, d]),
                received,
                reported: received,
            }
        });
        let saved = read(&mut private, SAVED)?;
        let saved = saved.split(|&b| b == b'\n').filter_map(|line| {
            let mut fields = core::str::from_utf8(line).ok()?.splitn(4, '\t');
            Some(Saved {
                id: u64::from_str_radix(fields.next()?, 16).ok()?,
                renamed: fields.next()? == "1",
                digest: outgoing::parse_digest(fields.next()?)?,
                path: fields.next()?.into(),
            })
        });
        let saved = saved.collect();
        Ok(Self { vault, private, partial, saved, outgoing: Outgoing::default() })
    }

    pub fn vault(&mut self) -> &mut V {
        &mut self.vault
    }

    /// 届いた書き込みを処理し、通知で返すものを返す。`unix` と `utc_offset_minutes` はいまの時刻。
    pub fn receive(
        &mut self,
        data: &[u8],
        unix: u64,
        utc_offset_minutes: i16,
    ) -> Option<Message<'_>> {
        let unreadable = Message::Refused { id: 0, reason: Reason::Storage };
        match Message::decode(data) {
            // 版が違うときも返事をし、相手がこちらの版に気付けるようにする
            Err(Error::UnsupportedVersion(_)) => {
                Some(Message::Time { card: 0, unix, utc_offset_minutes })
            }
            Ok(Message::Hello { card }) => {
                Some(match self.outgoing.meet(&mut self.private, card) {
                    Ok(()) => Message::Time { card: card as u32, unix, utc_offset_minutes },
                    Err(_) => unreadable,
                })
            }
            Ok(Message::Next { card, restart }) if card != 0 => {
                let Self { vault, private, outgoing, .. } = self;
                Some(outgoing.next(vault, private, card, restart).unwrap_or(unreadable))
            }
            Ok(Message::Fetch { id, offset, len }) => {
                Some(self.outgoing.fetch(&mut self.private, id, offset, len))
            }
            Ok(Message::Took { id, stored }) => Some(self.took(id, stored)),
            Ok(Message::Offer { id, total }) => self.offer(id, total),
            Ok(Message::Data { id, offset, payload }) => self.data(id, offset, payload),
            _ => None,
        }
    }

    fn offer(&mut self, id: u64, total: u32) -> Option<Message<'static>> {
        if let Some(saved) = self.saved.iter().find(|s| s.id == id) {
            // 前に保存したときは、どのカードのものか分からなかったかもしれない
            let agreed = self.outgoing.agree(&mut self.private, &saved.path, saved.digest);
            return Some(match agreed {
                Ok(()) => Message::Saved { id, renamed: saved.renamed },
                Err(_) => Message::Refused { id, reason: Reason::Storage },
            });
        }
        if total > MAX_TOTAL {
            return Some(Message::Refused { id, reason: Reason::TooLarge });
        }
        match &mut self.partial {
            Some(p) if p.id == id && p.total == total && p.received < total => {
                p.reported = p.received;
                Some(Message::Want { id, offset: p.received })
            }
            // 全部届いた後、保存する前に止まっていた
            Some(p) if p.id == id && p.total == total => Some(self.commit(id, total)),
            _ => Some(self.start(id, total)),
        }
    }

    fn start(&mut self, id: u64, total: u32) -> Message<'static> {
        self.partial = None;
        match self.private.replace(PARTIAL, &[&id.to_le_bytes(), &total.to_le_bytes()]) {
            Ok(()) => {
                self.partial = Some(Partial { id, total, received: 0, reported: 0 });
                Message::Want { id, offset: 0 }
            }
            Err(_) => Message::Refused { id, reason: Reason::Storage },
        }
    }

    fn data(&mut self, id: u64, offset: u32, payload: &[u8]) -> Option<Message<'static>> {
        let p = self.partial.as_mut().filter(|p| p.id == id && p.received == offset)?;
        let len = u32::try_from(payload.len()).ok()?;
        if len == 0 || len > p.total - offset {
            return None;
        }
        if self.private.append(PARTIAL, payload).is_err() {
            // どこまで書けたか分からない
            self.partial = None;
            return Some(Message::Refused { id, reason: Reason::Storage });
        }
        p.received += len;
        if p.received == p.total {
            let total = p.total;
            return Some(self.commit(id, total));
        }
        if p.received - p.reported < REPORT_EVERY {
            return None;
        }
        p.reported = p.received;
        Some(Message::Want { id, offset: p.received })
    }

    fn commit(&mut self, id: u64, total: u32) -> Message<'static> {
        match self.save(id) {
            Ok(renamed) => Message::Saved { id, renamed },
            Err(Failure::Corrupt) => self.start(id, total),
            Err(Failure::Path) => Message::Refused { id, reason: Reason::Path },
            Err(Failure::Storage(_)) => Message::Refused { id, reason: Reason::Storage },
        }
    }

    fn save(&mut self, id: u64) -> Result<bool, Failure<E>> {
        let data = read(&mut self.private, PARTIAL)?;
        let data = data.get(PARTIAL_HEADER_LEN..).ok_or(Failure::Corrupt)?;
        let (head, at) = Head::decode(data).map_err(|_| Failure::Corrupt)?;
        let body = &data[at..];
        if sha256(&data[..at])[..8] != id.to_le_bytes() || !is_intact(&head, body) {
            return Err(Failure::Corrupt);
        }
        if !is_safe_path(head.path) {
            return Err(Failure::Path);
        }
        let renamed = if head.digest == DELETED {
            self.trash(&head)?
        } else {
            let (target, same) = self.choose_target(&head)?;
            if !same {
                self.vault.replace(&target, &[body])?;
            }
            target != head.path
        };
        self.outgoing.agree(&mut self.private, head.path, head.digest)?;
        self.saved.retain(|s| s.path != head.path);
        self.saved.insert(0, Saved { id, renamed, digest: head.digest, path: head.path.into() });
        self.saved.truncate(MAX_SAVED);
        self.write_saved()?;
        Ok(renamed)
    }

    fn write_saved(&mut self) -> Result<(), E> {
        let line = |s: &Saved| {
            let digest = outgoing::hex(&s.digest);
            format!("{:016x}\t{}\t{digest}\t{}\n", s.id, u8::from(s.renamed), s.path)
        };
        let lines: String = self.saved.iter().map(line).collect();
        self.private.replace(SAVED, &[lines.as_bytes()])
    }

    /// 相手が受け取り終えた。
    fn took(&mut self, id: u64, stored: bool) -> Message<'static> {
        let Some((path, digest)) = self.outgoing.took(id) else { return Message::Noted { id } };
        if !stored {
            return Message::Noted { id };
        }
        // 同じ内容がまた同じ id で送られてきたときに、前に保存したからと受け取らずに済ませない
        self.saved.retain(|s| !is_same_name(&s.path, &path));
        let written =
            self.write_saved().and_then(|()| self.outgoing.agree(&mut self.private, &path, digest));
        match written {
            Ok(()) => Message::Noted { id },
            Err(_) => Message::Refused { id, reason: Reason::Storage },
        }
    }

    /// 相手が知っている内容ならゴミ箱に移す。その名前のファイルが残っていれば真を返す。
    fn trash(&mut self, head: &Head) -> Result<bool, E> {
        for number in 0.. {
            let path = numbered(head.path, number);
            match digest_file(&mut self.vault, &path)? {
                Some((digest, _)) if is_known(head, &digest) => {
                    let place = format!("{TRASH}/{path}");
                    let mut number = 1;
                    let mut to = place.clone();
                    while !self.vault.rename(&path, &to)? {
                        number += 1;
                        to = suffixed(&place, &format!(" {number}"));
                    }
                    break;
                }
                None if number > 0 => break,
                _ => {}
            }
        }
        Ok(self.vault.stat(head.path)?.is_some())
    }

    /// 保存する先と、すでに同じ内容かを返す。
    ///
    /// 相手が知っている内容だけを上書きする。それ以外は保存先で書いたものなので残し、別の名前にする。
    fn choose_target(&mut self, head: &Head) -> Result<(String, bool), E> {
        let mut vacant = None;
        for number in 0.. {
            let path = numbered(head.path, number);
            match digest_file(&mut self.vault, &path)? {
                Some((digest, _)) if digest == head.digest => return Ok((path, true)),
                Some((digest, _)) if is_known(head, &digest) => return Ok((path, false)),
                Some(_) => {}
                None => {
                    vacant.get_or_insert(path);
                    // 元の名前が消されていても、前に付けた別名に続きを書く
                    if number > 0 {
                        break;
                    }
                }
            }
        }
        Ok((vacant.unwrap_or_default(), false))
    }
}

fn is_intact(head: &Head, body: &[u8]) -> bool {
    if head.digest == DELETED { body.is_empty() } else { sha256(body) == head.digest }
}

fn is_known(head: &Head, digest: &Digest) -> bool {
    head.known.contains(digest)
}

/// 0 なら元のまま。1 からは `memo (PicoCalc).md`、`memo (PicoCalc 2).md` のような名前にする。
fn numbered(path: &str, number: u32) -> String {
    match number {
        0 => path.into(),
        1 => suffixed(path, " (PicoCalc)"),
        _ => suffixed(path, &format!(" (PicoCalc {number})")),
    }
}

/// 拡張子の前に `suffix` を入れる。
fn suffixed(path: &str, suffix: &str) -> String {
    let name_at = path.rfind('/').map_or(0, |i| i + 1);
    let dot = path[name_at..].rfind('.').map_or(path.len(), |i| name_at + i);
    let (stem, extension) = path.split_at(dot);
    format!("{stem}{suffix}{extension}")
}

/// ファイル全体。なければ空。
fn read<S: Storage>(storage: &mut S, path: &str) -> Result<Vec<u8>, S::Error> {
    let Some(stat) = storage.stat(path)? else { return Ok(Vec::new()) };
    let mut data = vec![0; stat.len as usize];
    let mut filled = 0;
    while filled < data.len() {
        match storage.read(path, filled as u64, &mut data[filled..])? {
            0 => break,
            n => filled += n,
        }
    }
    data.truncate(filled);
    Ok(data)
}
