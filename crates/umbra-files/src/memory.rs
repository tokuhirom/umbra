use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;

use umbra_hal::{Stat, Storage};

/// メモリ上のファイル。テスト用。
#[derive(Debug, Clone, Default)]
pub struct MemoryStorage {
    files: BTreeMap<String, (Vec<u8>, u64)>,
    writes: u64,
    /// 真の間は書き込みがすべて失敗する。
    pub broken: bool,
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
}
