//! フォルダの中の項目と、名前。

use alloc::string::String;
use alloc::vec::Vec;

use crate::{BLOCK_LEN, Block, BlockDevice, Error, Fat, u16_at, u32_at};

const SLOT: usize = 32;
const SLOTS: usize = BLOCK_LEN / SLOT;
const FREE: u8 = 0xe5;
/// これより後ろに項目はない。
const LAST: u8 = 0;
const LONG: u8 = 0x0f;
const VOLUME: u8 = 0x08;
pub(crate) const FOLDER: u8 = 0x10;
pub(crate) const FILE: u8 = 0x20;
/// 長い名前の項目 1 つに入る文字 (UTF-16) の場所。
const UNITS: [usize; 13] = [1, 3, 5, 7, 9, 14, 16, 18, 20, 22, 24, 28, 30];
const MAX_UNITS: usize = 255;
/// 規格の上限。
const MAX_ENTRIES: u32 = 65536;

/// フォルダの中の場所。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Place {
    block: u32,
    index: usize,
}

impl Place {
    fn range(self) -> core::ops::Range<usize> {
        self.index * SLOT..(self.index + 1) * SLOT
    }
}

/// 空いている項目と、終わりの印を移す先。
type Room = (Vec<Place>, Option<Place>);

#[derive(Debug, Clone)]
pub(crate) struct Entry {
    pub folder: bool,
    pub cluster: u32,
    pub len: u32,
    /// 日付を上位 16 ビット、時刻を下位 16 ビットに入れたもの。
    pub modified: u32,
    /// 使っている項目。最後が本体で、その前は長い名前。
    places: Vec<Place>,
}

/// フォルダの項目を順に読む。
struct Cursor {
    cluster: u32,
    block: u32,
    index: usize,
    read: u32,
}

impl<D: BlockDevice> Fat<D> {
    fn cursor(&self, folder: u32) -> Cursor {
        Cursor { cluster: folder, block: 0, index: 0, read: 0 }
    }

    /// 次の項目の場所。中身は `self.sector` に入る。つながりの終わりまで来たら `None`。
    fn step(&mut self, cursor: &mut Cursor) -> Result<Option<Place>, Error<D::Error>> {
        if cursor.index == SLOTS {
            cursor.index = 0;
            cursor.block += 1;
        }
        if cursor.block == self.geometry.cluster_blocks {
            let Some(next) = self.next(cursor.cluster)? else { return Ok(None) };
            cursor.cluster = next;
            cursor.block = 0;
        }
        if cursor.read == MAX_ENTRIES {
            return Err(Error::Corrupt);
        }
        let place =
            Place { block: self.block_of(cursor.cluster)? + cursor.block, index: cursor.index };
        self.load_sector(place.block)?;
        cursor.index += 1;
        cursor.read += 1;
        Ok(Some(place))
    }

    /// `folder` の項目を順に渡す。`each` が真を返したら、その項目を返して終わる。
    pub(crate) fn scan(
        &mut self,
        folder: u32,
        mut each: impl FnMut(&str, &[u8; 11], bool) -> bool,
    ) -> Result<Option<Entry>, Error<D::Error>> {
        let mut cursor = self.cursor(folder);
        let mut long = LongName::default();
        let mut name = String::new();
        while let Some(place) = self.step(&mut cursor)? {
            let slot = &self.sector.block[place.range()];
            match (slot[0], slot[11]) {
                (LAST, _) => break,
                (FREE, _) => long.clear(),
                (_, LONG) => long.push(slot, place),
                (_, kind) if kind & VOLUME != 0 => long.clear(),
                (_, kind) => {
                    let short: &[u8; 11] = slot.first_chunk().ok_or(Error::Corrupt)?;
                    let mut places = long.take(short, slot[12], &mut name);
                    let folder = kind & FOLDER != 0;
                    if short[0] != b'.' && each(&name, short, folder) {
                        places.push(place);
                        return Ok(Some(Entry {
                            folder,
                            cluster: u16_at(slot, 20) << 16 | u16_at(slot, 26),
                            len: u32_at(slot, 28),
                            modified: u16_at(slot, 24) << 16 | u16_at(slot, 22),
                            places,
                        }));
                    }
                }
            }
        }
        Ok(None)
    }

    pub(crate) fn find(
        &mut self,
        folder: u32,
        name: &str,
    ) -> Result<Option<Entry>, Error<D::Error>> {
        self.scan(folder, |long, short, _| {
            same_name(long, name) || same_name(&short_name(short, 0), name)
        })
    }

    /// `folder` に項目を足す。同じ名前がないことを確かめてから呼ぶ。
    pub(crate) fn insert(
        &mut self,
        folder: u32,
        name: &str,
        kind: u8,
        cluster: u32,
        len: u32,
    ) -> Result<Entry, Error<D::Error>> {
        let mut units: Vec<u16> = name.encode_utf16().collect();
        if units.is_empty() || units.len() > MAX_UNITS {
            return Err(Error::BadName);
        }
        let short = self.unused_short_name(folder, name)?;
        // 余りは、0 で終わりを示してから 0xffff で埋める
        if !units.len().is_multiple_of(UNITS.len()) {
            units.push(0);
            units.resize(units.len().next_multiple_of(UNITS.len()), 0xffff);
        }
        let pieces: Vec<&[u16]> = units.chunks(UNITS.len()).collect();
        let (places, end) = self.make_room(folder, pieces.len() + 1)?;
        if let Some(end) = end {
            // 終わりの印を使ったので、次の項目に移す。先に書けば、途中で止まっても余計なものが見えない
            self.load_sector(end.block)?;
            if self.sector.block[end.range()][0] != LAST {
                self.sector.block[end.range()][0] = LAST;
                self.store_sector()?;
            }
        }
        let (date, time) = self.stamp;
        for (i, place) in places.iter().enumerate() {
            let mut slot = [0; SLOT];
            if let Some(number) = pieces.len().checked_sub(i + 1) {
                let first = if i == 0 { 0x40 } else { 0 };
                slot[0] = (number as u8 + 1) | first;
                slot[11] = LONG;
                slot[13] = checksum(&short);
                for (at, unit) in UNITS.iter().zip(pieces[number]) {
                    slot[*at..at + 2].copy_from_slice(&unit.to_le_bytes());
                }
            } else {
                slot[..11].copy_from_slice(&short);
                slot[11] = kind;
                slot[14..16].copy_from_slice(&time.to_le_bytes());
                slot[16..18].copy_from_slice(&date.to_le_bytes());
                Self::fill(&mut slot, cluster, len, self.stamp);
            }
            self.load_sector(place.block)?;
            self.sector.block[place.range()].copy_from_slice(&slot);
            if places.get(i + 1).is_none_or(|next| next.block != place.block) {
                self.store_sector()?;
            }
        }
        let modified = u32::from(date) << 16 | u32::from(time);
        Ok(Entry { folder: kind == FOLDER, cluster, len, modified, places })
    }

    fn fill(slot: &mut [u8], cluster: u32, len: u32, (date, time): (u16, u16)) {
        slot[18..20].copy_from_slice(&date.to_le_bytes());
        slot[20..22].copy_from_slice(&((cluster >> 16) as u16).to_le_bytes());
        slot[22..24].copy_from_slice(&time.to_le_bytes());
        slot[24..26].copy_from_slice(&date.to_le_bytes());
        slot[26..28].copy_from_slice(&(cluster as u16).to_le_bytes());
        slot[28..32].copy_from_slice(&len.to_le_bytes());
    }

    /// 中身の場所と長さを書き換える。1 ブロックの書き込みなので、途中の状態にはならない。
    pub(crate) fn update(
        &mut self,
        entry: &mut Entry,
        cluster: u32,
        len: u32,
    ) -> Result<(), Error<D::Error>> {
        let place = *entry.places.last().ok_or(Error::Corrupt)?;
        self.load_sector(place.block)?;
        let mut slot = [0; SLOT];
        slot.copy_from_slice(&self.sector.block[place.range()]);
        // 時計が合っていなくても、書き換えたことが日時で分かるようにする
        let stamp = self.stamp.max(crate::time::after(entry.modified));
        Self::fill(&mut slot, cluster, len, stamp);
        slot[11] |= FILE;
        self.sector.block[place.range()].copy_from_slice(&slot);
        self.store_sector()?;
        entry.cluster = cluster;
        entry.len = len;
        entry.modified = u32::from(stamp.0) << 16 | u32::from(stamp.1);
        Ok(())
    }

    /// 項目だけを消し、中身のクラスタは空けない。
    pub(crate) fn remove(&mut self, entry: &Entry) -> Result<(), Error<D::Error>> {
        // 本体から消す。途中で止まると長い名前だけが残るが、無視される
        for (i, place) in entry.places.iter().enumerate().rev() {
            self.load_sector(place.block)?;
            self.sector.block[place.range()][0] = FREE;
            if i == 0 || entry.places[i - 1].block != place.block {
                self.store_sector()?;
            }
        }
        Ok(())
    }

    /// 続いて空いている項目を `count` 個用意する。終わりの印を使うときは、次に印を置く場所も返す。
    fn make_room(&mut self, folder: u32, count: usize) -> Result<Room, Error<D::Error>> {
        let mut places = Vec::with_capacity(count);
        let mut cursor = self.cursor(folder);
        let mut ended = false;
        loop {
            let Some(place) = self.step(&mut cursor)? else {
                if places.len() == count {
                    return Ok((places, None));
                }
                let new = self.zeroed_cluster()?;
                self.link(cursor.cluster, new)?;
                self.flush()?;
                continue;
            };
            if places.len() == count {
                return Ok((places, Some(place)));
            }
            match self.sector.block[place.range()][0] {
                LAST => ended = true,
                _ if ended => {}
                FREE => {}
                _ => {
                    places.clear();
                    continue;
                }
            }
            places.push(place);
            if places.len() == count && !ended {
                return Ok((places, None));
            }
        }
    }

    /// 0 で埋めたクラスタ。まだどこからもつながっていない。
    pub(crate) fn zeroed_cluster(&mut self) -> Result<u32, Error<D::Error>> {
        let cluster = self.allocate()?;
        let start = self.block_of(cluster)?;
        let len = self.geometry.cluster_blocks;
        self.forget_sector(start, len);
        self.batch.fill([0; BLOCK_LEN]);
        for at in (0..len).step_by(self.batch.len()) {
            let n = self.batch.len().min((len - at) as usize);
            self.device.write(start + at, &self.batch[..n]).map_err(Error::Device)?;
        }
        Ok(cluster)
    }

    /// 新しいフォルダを作り、そのクラスタを返す。
    pub(crate) fn make_folder(&mut self, parent: u32, name: &str) -> Result<u32, Error<D::Error>> {
        let cluster = self.zeroed_cluster()?;
        let mut block: Block = [0; BLOCK_LEN];
        let up = if parent == self.geometry.root { 0 } else { parent };
        for (i, (name, to)) in [(b".          ", cluster), (b"..         ", up)].iter().enumerate()
        {
            let slot = &mut block[i * SLOT..(i + 1) * SLOT];
            slot[..11].copy_from_slice(*name);
            slot[11] = FOLDER;
            Self::fill(slot, *to, 0, self.stamp);
        }
        let start = self.block_of(cluster)?;
        self.device.write(start, &[block]).map_err(Error::Device)?;
        self.flush()?;
        self.insert(parent, name, FOLDER, cluster, 0)?;
        Ok(cluster)
    }

    /// 長い名前を読めない機器のための、ほかと重ならない短い名前。
    fn unused_short_name(&mut self, folder: u32, name: &str) -> Result<[u8; 11], Error<D::Error>> {
        // FNV-1a
        let mut hash = name
            .bytes()
            .fold(0x811c_9dc5_u32, |hash, byte| (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193));
        loop {
            let mut short = *b"      ~1   ";
            for (i, to) in short[..6].iter_mut().enumerate() {
                *to = b"0123456789ABCDEF"[(hash >> (i * 4) & 15) as usize];
            }
            let extension = name.rsplit_once('.').map_or("", |(_, extension)| extension);
            let letters = extension.bytes().filter(u8::is_ascii_alphanumeric);
            for (to, letter) in short[8..].iter_mut().zip(letters) {
                *to = letter.to_ascii_uppercase();
            }
            if self.scan(folder, |_, used, _| *used == short)?.is_none() {
                return Ok(short);
            }
            hash = hash.wrapping_add(1);
        }
    }
}

/// 長い名前の項目を、本体が出てくるまで溜める。
#[derive(Default)]
struct LongName {
    places: Vec<Place>,
    /// 後ろの文字から順に並ぶ。
    units: Vec<u16>,
    next: u8,
    checksum: u8,
}

impl LongName {
    fn clear(&mut self) {
        self.places.clear();
        self.units.clear();
        self.next = 0;
    }

    fn push(&mut self, slot: &[u8], place: Place) {
        let number = slot[0] & 0x3f;
        if slot[0] & 0x40 != 0 {
            self.clear();
            self.next = number;
            self.checksum = slot[13];
        }
        if number == 0 || number != self.next || slot[13] != self.checksum {
            self.clear();
            return;
        }
        self.next = number - 1;
        self.places.push(place);
        self.units.extend(UNITS.iter().rev().map(|&at| u16_at(slot, at) as u16));
    }

    /// `name` に名前を入れ、長い名前の項目の場所を返す。長い名前がなければ短い名前を使う。
    fn take(&mut self, short: &[u8; 11], flags: u8, name: &mut String) -> Vec<Place> {
        name.clear();
        let complete =
            !self.places.is_empty() && self.next == 0 && self.checksum == checksum(short);
        if complete {
            let units = self.units.iter().rev().copied().take_while(|&unit| unit != 0);
            name.extend(
                char::decode_utf16(units).map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER)),
            );
        }
        let places = if complete { core::mem::take(&mut self.places) } else { Vec::new() };
        self.clear();
        if name.is_empty() {
            *name = short_name(short, flags);
        }
        places
    }
}

fn checksum(short: &[u8; 11]) -> u8 {
    short.iter().fold(0u8, |sum, &byte| sum.rotate_right(1).wrapping_add(byte))
}

/// `NAME.EXT` の形にする。`flags` は、小文字で出す部分に
/// Windows が付ける印。
fn short_name(short: &[u8; 11], flags: u8) -> String {
    let part = |bytes: &[u8], lower: bool| -> String {
        let text = bytes.trim_ascii_end().iter().map(|&byte| match byte {
            // 先頭の 0xe5 は消した印と重なるので、0x05 で書いてある
            _ if !byte.is_ascii() || byte == 0x05 => char::REPLACEMENT_CHARACTER,
            _ if lower => byte.to_ascii_lowercase().into(),
            _ => byte.into(),
        });
        text.collect()
    };
    let mut name = part(&short[..8], flags & 0x08 != 0);
    let extension = part(&short[8..], flags & 0x10 != 0);
    if !extension.is_empty() {
        name.push('.');
        name.push_str(&extension);
    }
    name
}

fn same_name(a: &str, b: &str) -> bool {
    a.chars().flat_map(char::to_lowercase).eq(b.chars().flat_map(char::to_lowercase))
}
