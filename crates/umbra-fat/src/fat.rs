//! ボリュームの場所と、クラスタのつながり。

use alloc::boxed::Box;

use crate::{BATCH, BLOCK_LEN, Block, BlockDevice, Cached, Error, Fat, Geometry, u16_at, u32_at};

const END: u32 = 0x0fff_ffff;
const MASK: u32 = 0x0fff_ffff;
/// これ以上なら、つながりの終わり。
const END_MIN: u32 = 0x0fff_fff8;
const BAD: u32 = 0x0fff_fff7;
/// 1 ブロックに入る FAT の項目の数。
const PER_BLOCK: u32 = BLOCK_LEN as u32 / 4;
/// FAT32 と見なす最小のクラスタ数。これより少ないと FAT16 や FAT12。
const MIN_CLUSTERS: u32 = 65525;
const UNKNOWN: [u8; 4] = [0xff; 4];

impl<D: BlockDevice> Fat<D> {
    /// 最初の FAT32 の区画を開く。区画表のないカードも開ける。
    pub fn mount(mut device: D) -> Result<Self, Error<D::Error>> {
        let mut first = [[0; BLOCK_LEN]];
        device.read(0, &mut first).map_err(Error::Device)?;
        let geometry = match geometry(&first[0], 0) {
            Some(geometry) => geometry,
            None => {
                let start = partition(&first[0]).ok_or(Error::NotFat32)?;
                device.read(start, &mut first).map_err(Error::Device)?;
                geometry(&first[0], start).ok_or(Error::NotFat32)?
            }
        };
        let mut fat = Self {
            device,
            geometry,
            table: Cached::new(),
            sector: Cached::new(),
            batch: Box::new([[0; BLOCK_LEN]; BATCH]),
            next_free: 2,
            info_cleared: false,
            last: None,
            seek: None,
            stamp: crate::time::UNKNOWN,
            untidy: false,
        };
        fat.load_sector(fat.geometry.info)?;
        let info = &fat.sector.block;
        if is_info(info) {
            fat.next_free = u32_at(info, 492);
            fat.info_cleared = info[488..492] == UNKNOWN;
        } else {
            fat.info_cleared = true;
        }
        if !(2..fat.geometry.end).contains(&fat.next_free) {
            fat.next_free = 2;
        }
        fat.finish_rename()?;
        Ok(fat)
    }

    /// 書き込みは済んだが、その後片付けに失敗したか。真なら、次に使う前に [`Fat::mount`] し直すこと。
    pub fn needs_remount(&self) -> bool {
        self.untidy
    }

    pub fn device(&mut self) -> &mut D {
        &mut self.device
    }

    pub(crate) fn load_sector(&mut self, at: u32) -> Result<(), Error<D::Error>> {
        if self.sector.at != Some(at) {
            self.sector.at = None;
            let block = core::slice::from_mut(&mut self.sector.block);
            self.device.read(at, block).map_err(Error::Device)?;
            self.sector.at = Some(at);
        }
        Ok(())
    }

    /// 書き換えた `sector` を、すぐに書き込む。
    pub(crate) fn store_sector(&mut self) -> Result<(), Error<D::Error>> {
        let at = self.sector.at.take().ok_or(Error::Corrupt)?;
        let block = core::slice::from_ref(&self.sector.block);
        self.device.write(at, block).map_err(Error::Device)?;
        self.sector.at = Some(at);
        Ok(())
    }

    /// 読んであるブロックが `start` から `len` 個の中にあれば、捨てる。
    pub(crate) fn forget_sector(&mut self, start: u32, len: u32) {
        if self.sector.at.is_some_and(|at| (start..start + len).contains(&at)) {
            self.sector.at = None;
        }
    }

    pub(crate) fn cluster_len(&self) -> u32 {
        self.geometry.cluster_blocks * BLOCK_LEN as u32
    }

    /// クラスタの先頭のブロック。
    pub(crate) fn block_of(&self, cluster: u32) -> Result<u32, Error<D::Error>> {
        if !(2..self.geometry.end).contains(&cluster) {
            return Err(Error::Corrupt);
        }
        Ok(self.geometry.data + (cluster - 2) * self.geometry.cluster_blocks)
    }

    fn load_table(&mut self, cluster: u32) -> Result<usize, Error<D::Error>> {
        if !(2..self.geometry.end).contains(&cluster) {
            return Err(Error::Corrupt);
        }
        let at = self.geometry.fat + cluster / PER_BLOCK;
        if self.table.at != Some(at) {
            self.flush()?;
            self.table.at = None;
            let block = core::slice::from_mut(&mut self.table.block);
            self.device.read(at, block).map_err(Error::Device)?;
            self.table.at = Some(at);
        }
        Ok((cluster % PER_BLOCK) as usize * 4)
    }

    /// 書き換えた FAT を書き込む。
    pub(crate) fn flush(&mut self) -> Result<(), Error<D::Error>> {
        if let (Some(at), true) = (self.table.at, self.table.dirty) {
            // 失敗したら、書けたかどうか分からない内容を使い続けない
            self.table.at = None;
            self.table.dirty = false;
            let block = core::slice::from_ref(&self.table.block);
            for copy in 0..self.geometry.copies {
                let at = at + copy * self.geometry.fat_len;
                self.device.write(at, block).map_err(Error::Device)?;
            }
            self.table.at = Some(at);
        }
        Ok(())
    }

    fn entry(&mut self, cluster: u32) -> Result<u32, Error<D::Error>> {
        let at = self.load_table(cluster)?;
        Ok(u32_at(&self.table.block, at) & MASK)
    }

    /// 次のクラスタ。終わりなら `None`。
    pub(crate) fn next(&mut self, cluster: u32) -> Result<Option<u32>, Error<D::Error>> {
        match self.entry(cluster)? {
            END_MIN.. => Ok(None),
            0 | 1 | BAD => Err(Error::Corrupt),
            next => Ok(Some(next)),
        }
    }

    fn set_entry(&mut self, cluster: u32, value: u32) -> Result<(), Error<D::Error>> {
        let at = self.load_table(cluster)?;
        let kept = u32_at(&self.table.block, at) & !MASK;
        self.table.block[at..at + 4].copy_from_slice(&(kept | value).to_le_bytes());
        self.table.dirty = true;
        Ok(())
    }

    pub(crate) fn link(&mut self, from: u32, to: u32) -> Result<(), Error<D::Error>> {
        self.set_entry(from, to)
    }

    pub(crate) fn terminate(&mut self, cluster: u32) -> Result<(), Error<D::Error>> {
        self.set_entry(cluster, END)
    }

    /// 空いているクラスタを 1 つ取る。
    pub(crate) fn allocate(&mut self) -> Result<u32, Error<D::Error>> {
        self.clear_info()?;
        let count = self.geometry.end - 2;
        for step in 0..count {
            let cluster = 2 + (self.next_free - 2 + step) % count;
            if self.entry(cluster)? == 0 {
                self.terminate(cluster)?;
                self.next_free = if cluster + 1 < self.geometry.end { cluster + 1 } else { 2 };
                return Ok(cluster);
            }
        }
        Err(Error::Full)
    }

    /// つながったクラスタを、すべて空きに戻す。
    pub(crate) fn release(&mut self, first: u32) -> Result<(), Error<D::Error>> {
        if first == 0 {
            return Ok(());
        }
        self.clear_info()?;
        self.seek = None;
        let mut next = Some(first);
        while let Some(cluster) = next {
            // 輪になっていても、2 度目は空きなので止まる
            next = self.next(cluster)?;
            self.set_entry(cluster, 0)?;
        }
        self.flush()
    }

    /// 空きの数を「不明」にする。書くたびに直さなくても、電源が落ちたあとに間違った数が残らない。
    fn clear_info(&mut self) -> Result<(), Error<D::Error>> {
        if !self.info_cleared {
            self.load_sector(self.geometry.info)?;
            self.sector.block[488..492].copy_from_slice(&UNKNOWN);
            self.store_sector()?;
            self.info_cleared = true;
        }
        Ok(())
    }

    /// `first` から `index` 番目のクラスタ。
    pub(crate) fn nth(&mut self, first: u32, index: u32) -> Result<u32, Error<D::Error>> {
        let (mut at, mut cluster) = match self.seek {
            Some((start, at, cluster)) if start == first && at <= index => (at, cluster),
            _ => (0, first),
        };
        while at < index {
            cluster = self.next(cluster)?.ok_or(Error::Corrupt)?;
            at += 1;
        }
        self.seek = Some((first, index, cluster));
        Ok(cluster)
    }
}

fn is_info(block: &Block) -> bool {
    block[..4] == *b"RRaA" && block[484..488] == *b"rrAa"
}

/// 区画表から、最初の FAT32 の区画の先頭を探す。
fn partition(block: &Block) -> Option<u32> {
    if block[510..] != [0x55, 0xaa] {
        return None;
    }
    let entries = block[446..510].as_chunks::<16>().0;
    entries.iter().find(|entry| matches!(entry[4], 0x0b | 0x0c)).map(|entry| u32_at(entry, 8))
}

fn geometry(block: &Block, start: u32) -> Option<Geometry> {
    let cluster_blocks = u32::from(block[13]);
    let copies = u32::from(block[16]);
    let fat_len = u32_at(block, 36);
    let total = u32_at(block, 32);
    if block[510..] != [0x55, 0xaa]
        || u16_at(block, 11) != BLOCK_LEN as u32
        || !cluster_blocks.is_power_of_two()
        || copies == 0
        // FAT16 以前だけが使う項目
        || u16_at(block, 17) != 0
        || u16_at(block, 22) != 0
    {
        return None;
    }
    let fat = u16_at(block, 14);
    let data = copies.checked_mul(fat_len)?.checked_add(fat)?;
    let clusters = total.checked_sub(data)? / cluster_blocks;
    let end = clusters.checked_add(2)?;
    if clusters < MIN_CLUSTERS || end > BAD || end.div_ceil(PER_BLOCK) > fat_len {
        return None;
    }
    start.checked_add(total)?;
    // 鏡写しをやめて、1 つだけ使っていることがある
    let flags = u16_at(block, 40);
    let single = flags & 0x80 != 0;
    let active = if single { flags & 0xf } else { 0 };
    if active >= copies {
        return None;
    }
    Some(Geometry {
        fat: start + fat + active * fat_len,
        fat_len,
        copies: if single { 1 } else { copies },
        data: start + data,
        cluster_blocks,
        end,
        root: u32_at(block, 44),
        info: start + u16_at(block, 48),
    })
}
