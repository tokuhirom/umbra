use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;
use core::ops::Range;

use umbra_hal::{Stat, Storage};

/// メモリ上のファイル。テスト用。
#[derive(Debug, Clone, Default)]
pub struct MemoryStorage {
    files: BTreeMap<String, (Vec<u8>, u64)>,
    writes: u64,
    /// 真の間は書き込みがすべて失敗する。
    pub broken: bool,
    /// これまでに読んだ回数。
    pub reads: usize,
    /// 何回目から何回目までの読み出しを失敗させるか。
    pub broken_reads: Range<usize>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Broken;

impl MemoryStorage {
    pub fn get(&self, path: &str) -> Option<&[u8]> {
        self.files.get(path).map(|(data, _)| data.as_slice())
    }

    pub fn put(&mut self, path: &str, data: impl Into<Vec<u8>>) {
        self.writes += 1;
        self.files.insert(path.into(), (data.into(), self.writes));
    }

    /// 大きさと更新の目印を変えずに、中身を壊す。
    pub fn corrupt(&mut self, path: &str) {
        if let Some((data, _)) = self.files.get_mut(path) {
            data.fill(0);
        }
    }

    pub fn remove(&mut self, path: &str) {
        self.files.remove(path);
    }

    pub fn paths(&self) -> impl Iterator<Item = &str> {
        self.files.keys().map(String::as_str)
    }

    fn check(&self) -> Result<(), Broken> {
        if self.broken { Err(Broken) } else { Ok(()) }
    }
}

impl Storage for MemoryStorage {
    type Error = Broken;

    fn stat(&mut self, path: &str) -> Result<Option<Stat>, Broken> {
        let stat = |(data, modified): &(Vec<u8>, u64)| Stat {
            len: data.len() as u64,
            modified: *modified,
        };
        Ok(self.files.get(path).map(stat))
    }

    fn list(&mut self, dir: &str, each: &mut dyn FnMut(&str, bool)) -> Result<(), Broken> {
        umbra_hal::list_paths(self.paths(), dir, each);
        Ok(())
    }

    fn read(&mut self, path: &str, offset: u64, buf: &mut [u8]) -> Result<usize, Broken> {
        self.reads += 1;
        if self.broken_reads.contains(&self.reads) {
            return Err(Broken);
        }
        let data = self.get(path).ok_or(Broken)?;
        let rest = data.get(offset as usize..).unwrap_or_default();
        let len = rest.len().min(buf.len());
        buf[..len].copy_from_slice(&rest[..len]);
        Ok(len)
    }

    fn create(&mut self, path: &str) -> Result<bool, Broken> {
        self.check()?;
        let new = !self.files.contains_key(path);
        if new {
            self.put(path, "");
        }
        Ok(new)
    }

    fn append(&mut self, path: &str, data: &[u8]) -> Result<(), Broken> {
        self.check()?;
        let all = [self.get(path).unwrap_or_default(), data].concat();
        self.put(path, all);
        Ok(())
    }

    fn replace(&mut self, path: &str, data: &[&[u8]]) -> Result<(), Broken> {
        self.check()?;
        self.put(path, data.concat());
        Ok(())
    }

    fn rename(&mut self, from: &str, to: &str) -> Result<bool, Broken> {
        self.check()?;
        if self.files.contains_key(to) {
            return Ok(false);
        }
        let file = self.files.remove(from).ok_or(Broken)?;
        self.files.insert(to.into(), file);
        Ok(true)
    }

    fn replace_with(&mut self, from: &str, to: &str) -> Result<(), Broken> {
        self.check()?;
        let file = self.files.remove(from).ok_or(Broken)?;
        self.files.insert(to.into(), file);
        Ok(())
    }
}
