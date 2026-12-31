//! 途中で電源が落ちる保管場所と、やりとりの記録。
#![allow(dead_code)] // テストごとに使うものが違う

use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;

use umbra_files::MemoryStorage;
use umbra_hal::{Stat, Storage};
use umbra_sync::Message;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PowerLoss;

#[derive(Default)]
struct Inner {
    files: MemoryStorage,
    /// あと何回書けるか。0 になる書き込みの途中で落ちる。
    fuse: Option<u32>,
    /// 落ちる書き込みを、終わった後に落ちたことにするか。
    finish_last: bool,
    /// 使う人が書いた内容。相手が受け取らないうちに同期が消したら失敗にする。
    protected: HashSet<Vec<u8>>,
    peer: Option<Disk>,
    seen: HashSet<Vec<u8>>,
}

/// 写しはどれも同じ中身を指す。プログラムを作り直しても中身は残る。
#[derive(Clone, Default)]
pub struct Disk(Rc<RefCell<Inner>>);

impl Inner {
    fn check_kept(&self, path: &str, data: &[u8]) {
        let kept = self.peer.as_ref().is_some_and(|peer| peer.has_seen(data));
        assert!(kept, "{path}: the sync removed what only this side has");
    }
}

impl Disk {
    /// 同期する相手。
    pub fn set_peer(&self, peer: &Disk) {
        self.0.borrow_mut().peer = Some(peer.clone());
    }

    pub fn get(&self, path: &str) -> Option<Vec<u8>> {
        self.0.borrow().files.get(path).map(<[u8]>::to_vec)
    }

    /// `.` で始まるフォルダを除いた (パス, 内容)。
    pub fn files(&self) -> Vec<(String, Vec<u8>)> {
        self.all_files().into_iter().filter(|(p, _)| !p.starts_with('.')).collect()
    }

    /// 直下のファイル。
    pub fn top_files(&self) -> Vec<(String, Vec<u8>)> {
        self.files().into_iter().filter(|(p, _)| !p.contains('/')).collect()
    }

    pub fn all_files(&self) -> Vec<(String, Vec<u8>)> {
        let files = &self.0.borrow().files;
        files.paths().map(|p| (p.into(), files.get(p).unwrap().to_vec())).collect()
    }

    /// 使う人が書く。同期がこの内容を上書きすると失敗する。
    pub fn write_by_user(&self, path: &str, data: &[u8]) {
        let mut inner = self.0.borrow_mut();
        inner.protected.insert(data.to_vec());
        inner.files.put(path, data);
    }

    pub fn delete(&self, path: &str) {
        self.0.borrow_mut().files.remove(path);
    }

    /// これまでに一度でも、この内容を同期が書いたか、使う人が書いたか。
    pub fn has_seen(&self, data: &[u8]) -> bool {
        let inner = self.0.borrow();
        inner.seen.contains(data) || inner.protected.contains(data)
    }

    pub fn cut_power_after(&self, writes: u32, finish_last: bool) {
        let mut inner = self.0.borrow_mut();
        inner.fuse = Some(writes);
        inner.finish_last = finish_last;
    }

    pub fn restore_power(&self) {
        self.0.borrow_mut().fuse = None;
    }

    pub fn is_dead(&self) -> bool {
        self.0.borrow().fuse == Some(0)
    }

    /// 書き込みを数える。途中で落ちるなら、残す割合を返す。
    fn spend(inner: &mut Inner) -> Result<Option<bool>, PowerLoss> {
        match &mut inner.fuse {
            Some(0) => Err(PowerLoss),
            Some(n) => {
                *n -= 1;
                Ok((*n == 0).then_some(inner.finish_last))
            }
            None => Ok(None),
        }
    }

    fn alive(&self) -> Result<(), PowerLoss> {
        if self.is_dead() { Err(PowerLoss) } else { Ok(()) }
    }
}

impl Storage for Disk {
    type Error = PowerLoss;

    fn stat(&mut self, path: &str) -> Result<Option<Stat>, PowerLoss> {
        self.alive()?;
        Ok(self.0.borrow_mut().files.stat(path).unwrap())
    }

    fn list(&mut self, dir: &str, each: &mut dyn FnMut(&str, bool)) -> Result<(), PowerLoss> {
        self.alive()?;
        self.0.borrow_mut().files.list(dir, each).unwrap();
        Ok(())
    }

    fn read(&mut self, path: &str, offset: u64, buf: &mut [u8]) -> Result<usize, PowerLoss> {
        self.alive()?;
        self.0.borrow_mut().files.read(path, offset, buf).map_err(|_| PowerLoss)
    }

    fn create(&mut self, path: &str) -> Result<bool, PowerLoss> {
        self.alive()?;
        Ok(self.0.borrow_mut().files.create(path).unwrap())
    }

    /// 落ちると、前半だけが残る。
    fn append(&mut self, path: &str, data: &[u8]) -> Result<(), PowerLoss> {
        let inner = &mut *self.0.borrow_mut();
        let cut = Self::spend(inner)?;
        let kept = if cut == Some(false) { &data[..data.len() / 2] } else { data };
        inner.files.append(path, kept).unwrap();
        if cut.is_some() { Err(PowerLoss) } else { Ok(()) }
    }

    /// 落ちても、前の内容か新しい内容のどちらかになる。
    fn replace(&mut self, path: &str, data: &[&[u8]]) -> Result<(), PowerLoss> {
        let inner = &mut *self.0.borrow_mut();
        let cut = Self::spend(inner)?;
        if cut != Some(false) {
            let data = data.concat();
            if let Some(old) = inner.files.get(path)
                && old != data
                && inner.protected.contains(old)
            {
                inner.check_kept(path, old);
            }
            inner.seen.insert(data.clone());
            inner.files.put(path, data);
        }
        if cut.is_some() { Err(PowerLoss) } else { Ok(()) }
    }

    /// 落ちても、移す前か移した後のどちらかになる。
    fn rename(&mut self, from: &str, to: &str) -> Result<bool, PowerLoss> {
        let inner = &mut *self.0.borrow_mut();
        let cut = Self::spend(inner)?;
        let mut moved = true;
        if cut != Some(false) {
            let data = inner.files.get(from).ok_or(PowerLoss)?;
            if inner.protected.contains(data) {
                inner.check_kept(from, data);
            }
            moved = inner.files.rename(from, to).unwrap();
        }
        if cut.is_some() { Err(PowerLoss) } else { Ok(moved) }
    }

    /// 落ちると、`from` だけを失うことがある。
    fn replace_with(&mut self, from: &str, to: &str) -> Result<(), PowerLoss> {
        let inner = &mut *self.0.borrow_mut();
        let cut = Self::spend(inner)?;
        if cut == Some(false) {
            inner.files.remove(from);
        } else {
            let data = inner.files.get(from).ok_or(PowerLoss)?.to_vec();
            if let Some(old) = inner.files.get(to).filter(|&old| old != data) {
                inner.check_kept(to, old);
            }
            inner.seen.insert(data);
            inner.files.replace_with(from, to).unwrap();
        }
        if cut.is_some() { Err(PowerLoss) } else { Ok(()) }
    }
}

/// Android 側の実装でも再生できる記録。形式は `testdata/sync/README.md` にある。
#[derive(Default)]
pub struct Trace {
    pub text: String,
    time: Option<(u64, i16)>,
}

impl Trace {
    pub fn case(&mut self, name: &str) {
        self.text += &format!("\ncase {name}\n");
        self.time = None;
    }

    pub fn line(&mut self, line: &str) {
        self.text += line;
        self.text.push('\n');
    }

    pub fn exchange(
        &mut self,
        sent: &[u8],
        unix: u64,
        utc_offset_minutes: i16,
        reply: Option<Message>,
    ) {
        if self.time != Some((unix, utc_offset_minutes)) {
            self.time = Some((unix, utc_offset_minutes));
            self.line(&format!("time {unix} {utc_offset_minutes}"));
        }
        self.line(&format!("> {}", hex(sent)));
        if let Some(reply) = reply {
            let mut buf = [0; 512];
            let len = reply.encode(&mut buf).unwrap();
            self.line(&format!("< {}", hex(&buf[..len])));
        }
    }

    pub fn files(&mut self, vault: &Disk) {
        for (path, data) in vault.all_files() {
            self.line(&format!("file {path}\t{}", escape(&data)));
        }
        self.line("end");
    }
}

pub fn hex(data: &[u8]) -> String {
    data.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn escape(data: &[u8]) -> String {
    str::from_utf8(data).unwrap().replace('\\', "\\\\").replace('\n', "\\n")
}
