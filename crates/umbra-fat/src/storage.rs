use alloc::format;

use umbra_hal::{Stat, Storage, Time};

use crate::dir::{Entry, FILE};
use crate::{BLOCK_LEN, BlockDevice, Error, Fat};

/// 名前を変えている途中のファイルを書いておく場所。
pub const JOURNAL_PATH: &str = ".umbra/moving";

fn split(path: &str) -> (&str, &str) {
    path.rsplit_once('/').unwrap_or(("", path))
}

impl<D: BlockDevice> Fat<D> {
    /// 以後の書き込みに付ける日時。
    pub fn set_time(&mut self, time: Time) {
        self.stamp = crate::time::stamp(time);
    }

    /// フォルダの先頭のクラスタ。`make` なら、なければ作る。
    fn folder(&mut self, path: &str, make: bool) -> Result<u32, Error<D::Error>> {
        let mut folder = self.geometry.root;
        for name in path.split('/').filter(|name| !name.is_empty()) {
            folder = match self.find(folder, name)? {
                Some(entry) if entry.folder => entry.cluster,
                Some(_) => return Err(Error::NotFolder),
                None if make => self.make_folder(folder, name)?,
                None => return Err(Error::NotFound),
            };
        }
        Ok(folder)
    }

    /// ファイルかフォルダを探す。
    fn look_up(&mut self, path: &str) -> Result<Option<Entry>, Error<D::Error>> {
        if let Some((last, entry)) = &self.last
            && last == path
        {
            return Ok(Some(entry.clone()));
        }
        let (dir, name) = split(path);
        let folder = match self.folder(dir, false) {
            Ok(folder) => folder,
            Err(Error::NotFound) => return Ok(None),
            Err(e) => return Err(e),
        };
        let found = self.find(folder, name)?;
        self.last = found.clone().map(|entry| (path.into(), entry));
        Ok(found)
    }

    fn file(&mut self, path: &str) -> Result<Option<Entry>, Error<D::Error>> {
        match self.look_up(path)? {
            Some(entry) if entry.folder => Err(Error::IsFolder),
            found => Ok(found),
        }
    }

    /// `first` から始まる長さ `len` の中身の後ろに `data` を書き、新しい先頭と長さを返す。
    ///
    /// 項目はまだ書き換えないので、ここで止まっても元の内容のままになる。
    fn write_after(
        &mut self,
        first: u32,
        len: u32,
        data: &[&[u8]],
    ) -> Result<(u32, u32), Error<D::Error>> {
        let added = data.iter().try_fold(0u32, |sum, part| sum.checked_add(part.len() as u32));
        let end = added.and_then(|added| len.checked_add(added)).ok_or(Error::TooLarge)?;
        let old_tail = match len {
            0 => None,
            _ => Some(self.nth(first, (len - 1) / self.cluster_len())?),
        };
        let mut added = None;
        let result = self.write_blocks(old_tail, len, end, data, &mut added);
        match (result, added) {
            (Ok(()), added) => Ok((if len == 0 { added.unwrap_or(0) } else { first }, end)),
            (Err(e), added) => {
                // 足りなくなったら、取ったぶんを返す。装置の故障なら、できるところまで
                if let Some(tail) = old_tail {
                    let _ = self.terminate(tail);
                }
                let _ = self.release(added.unwrap_or(0));
                Err(e)
            }
        }
    }

    fn write_blocks(
        &mut self,
        mut tail: Option<u32>,
        len: u32,
        end: u32,
        data: &[&[u8]],
        added: &mut Option<u32>,
    ) -> Result<(), Error<D::Error>> {
        const BLOCK: u32 = BLOCK_LEN as u32;
        let cluster_len = self.cluster_len();
        let mut bytes = data.iter().filter(|part| !part.is_empty());
        let mut part: &[u8] = &[];
        let mut at = len;
        while at < end {
            if at.is_multiple_of(cluster_len) {
                let new = self.allocate()?;
                added.get_or_insert(new);
                if let Some(tail) = tail {
                    self.link(tail, new)?;
                }
                tail = Some(new);
            }
            let start = self.block_of(tail.ok_or(Error::Corrupt)?)? + at % cluster_len / BLOCK;
            let room = cluster_len - at % cluster_len;
            let skip = (at % BLOCK) as usize;
            let n = ((end - at).min(room) as usize).min(self.batch.len() * BLOCK_LEN - skip);
            let blocks = (skip + n).div_ceil(BLOCK_LEN);
            if skip > 0 {
                self.load_sector(start)?;
                self.batch[0] = self.sector.block;
            }
            let buffer = &mut self.batch.as_flattened_mut()[..blocks * BLOCK_LEN];
            buffer[skip + n..].fill(0);
            let mut rest = &mut buffer[skip..skip + n];
            while !rest.is_empty() {
                if part.is_empty() {
                    part = bytes.next().ok_or(Error::Corrupt)?;
                }
                let (now, later) = part.split_at(part.len().min(rest.len()));
                rest[..now.len()].copy_from_slice(now);
                rest = &mut rest[now.len()..];
                part = later;
            }
            self.forget_sector(start, blocks as u32);
            self.device.write(start, &self.batch[..blocks]).map_err(Error::Device)?;
            at += n as u32;
        }
        self.flush()
    }

    /// 前回、名前を変える途中で止まっていたら、最後まで進める。
    pub(crate) fn finish_rename(&mut self) -> Result<(), Error<D::Error>> {
        match self.remove_old_name() {
            Err(Error::Device(e)) => Err(Error::Device(e)),
            // 記録が壊れていても、カードは使えるようにする
            _ => Ok(()),
        }
    }

    fn remove_old_name(&mut self) -> Result<(), Error<D::Error>> {
        let mut journal = [0; 2048];
        let len = self.read(JOURNAL_PATH, 0, &mut journal)?;
        let text = core::str::from_utf8(&journal[..len]).map_err(|_| Error::Corrupt)?;
        let (from, to) = text.split_once('\n').ok_or(Error::Corrupt)?;
        // 別のファイルなら、同じクラスタから始まることはない。空のファイルは両方残っても困らない
        if let (Some(old), Some(new)) = (self.file(from)?, self.file(to)?)
            && old.cluster == new.cluster
            && old.cluster != 0
        {
            self.last = None;
            self.remove(&old)?;
        }
        Ok(())
    }
}

impl<D: BlockDevice> Storage for Fat<D> {
    type Error = Error<D::Error>;

    fn stat(&mut self, path: &str) -> Result<Option<Stat>, Self::Error> {
        Ok(self.look_up(path)?.map(|entry| Stat {
            len: entry.len.into(),
            // 書き直すと中身の場所が変わるので、時計が合っていなくても違う値になる
            modified: u64::from(entry.cluster) << 32 | u64::from(entry.modified),
        }))
    }

    fn list(&mut self, dir: &str, each: &mut dyn FnMut(&str, bool)) -> Result<(), Self::Error> {
        let folder = self.folder(dir, false)?;
        self.scan(folder, |name, _, folder| {
            each(name, folder);
            false
        })?;
        Ok(())
    }

    fn read(&mut self, path: &str, offset: u64, buf: &mut [u8]) -> Result<usize, Self::Error> {
        let entry = self.file(path)?.ok_or(Error::NotFound)?;
        let Ok(offset) = u32::try_from(offset) else { return Ok(0) };
        let len = (entry.len.saturating_sub(offset) as usize).min(buf.len());
        let cluster_len = self.cluster_len();
        let mut done = 0;
        while done < len {
            let at = offset + done as u32;
            let cluster = self.nth(entry.cluster, at / cluster_len)?;
            let start = self.block_of(cluster)? + at % cluster_len / BLOCK_LEN as u32;
            let skip = at as usize % BLOCK_LEN;
            let room = (cluster_len - at % cluster_len) as usize;
            let rest = &mut buf[done..len];
            let direct = rest.len().min(room) / BLOCK_LEN;
            if skip == 0 && direct > 0 {
                let blocks = &mut rest.as_chunks_mut().0[..direct];
                self.device.read(start, blocks).map_err(Error::Device)?;
                done += direct * BLOCK_LEN;
            } else {
                self.load_sector(start)?;
                let n = rest.len().min(BLOCK_LEN - skip);
                rest[..n].copy_from_slice(&self.sector.block[skip..skip + n]);
                done += n;
            }
        }
        Ok(len)
    }

    fn create(&mut self, path: &str) -> Result<bool, Self::Error> {
        if self.look_up(path)?.is_some() {
            return Ok(false);
        }
        let (dir, name) = split(path);
        let folder = self.folder(dir, true)?;
        let entry = self.insert(folder, name, FILE, 0, 0)?;
        self.last = Some((path.into(), entry));
        Ok(true)
    }

    fn append(&mut self, path: &str, data: &[u8]) -> Result<(), Self::Error> {
        let old = self.file(path)?;
        self.last = None;
        let (cluster, len) = old.as_ref().map_or((0, 0), |entry| (entry.cluster, entry.len));
        let (cluster, len) = self.write_after(cluster, len, &[data])?;
        self.point(path, old, cluster, len)
    }

    fn replace(&mut self, path: &str, data: &[&[u8]]) -> Result<(), Self::Error> {
        let old = self.file(path)?;
        self.last = None;
        // 別の場所に書き終えてから、項目の指す先を変える
        let (cluster, len) = self.write_after(0, 0, data)?;
        let before = old.as_ref().map_or(0, |entry| entry.cluster);
        self.point(path, old, cluster, len)?;
        // もう新しい中身に切り替わった。古いほうを空けられなくても、場所が無駄になるだけ
        self.untidy |= self.release(before).is_err();
        Ok(())
    }

    fn rename(&mut self, from: &str, to: &str) -> Result<bool, Self::Error> {
        if self.look_up(to)?.is_some() {
            return Ok(false);
        }
        let old = self.file(from)?.ok_or(Error::NotFound)?;
        // 新しい名前と古い名前が両方ある間に止まったら、次に開いたときに古いほうを消す
        self.replace(JOURNAL_PATH, &[format!("{from}\n{to}").as_bytes()])?;
        self.last = None;
        let (dir, name) = split(to);
        let folder = self.folder(dir, true)?;
        self.insert(folder, name, FILE, old.cluster, old.len)?;
        // 新しい名前はもうある。古い名前が残っても、次に開いたときに消す
        self.untidy |= self.remove(&old).is_err();
        Ok(true)
    }

    fn replace_with(&mut self, from: &str, to: &str) -> Result<(), Self::Error> {
        let Some(mut target) = self.file(to)? else {
            return self.rename(from, to).map(|_| ());
        };
        let new = self.file(from)?.ok_or(Error::NotFound)?;
        self.last = None;
        // 2 つの項目が同じ中身を指すと、片方を書き換えたときにもう片方が壊れる。先に元の名前を消し、
        // ここで止まったら、受け取った中身を失うだけにする
        self.remove(&new)?;
        let before = target.cluster;
        self.update(&mut target, new.cluster, new.len)?;
        self.last = Some((to.into(), target));
        self.untidy |= self.release(before).is_err();
        Ok(())
    }
}

impl<D: BlockDevice> Fat<D> {
    /// 項目に中身を結び付ける。なければ作る。
    fn point(
        &mut self,
        path: &str,
        old: Option<Entry>,
        cluster: u32,
        len: u32,
    ) -> Result<(), Error<D::Error>> {
        let entry = match old {
            Some(mut entry) => {
                self.update(&mut entry, cluster, len)?;
                entry
            }
            None => {
                let (dir, name) = split(path);
                let made = self
                    .folder(dir, true)
                    .and_then(|folder| self.insert(folder, name, FILE, cluster, len));
                match made {
                    Ok(entry) => entry,
                    Err(e @ Error::Device(_)) => return Err(e),
                    Err(e) => {
                        self.release(cluster)?;
                        return Err(e);
                    }
                }
            }
        };
        self.last = Some((path.into(), entry));
        Ok(())
    }
}
