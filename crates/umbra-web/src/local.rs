//! ブラウザの中の保管場所。読み書きは JavaScript の関数に任せる。
#![allow(unsafe_code)]

use umbra_hal::{Stat, Storage};

use crate::exports::take_input;

#[link(wasm_import_module = "env")]
unsafe extern "C" {
    /// 内容を `umbra_input` の場所に書き込んで真を返す。なければ偽。
    safe fn umbra_store_get(path: *const u8, path_len: usize) -> bool;
    safe fn umbra_store_set(
        path: *const u8,
        path_len: usize,
        data: *const u8,
        data_len: usize,
    ) -> bool;
    safe fn umbra_store_remove(path: *const u8, path_len: usize);
    /// 全部のパスを並べ替え、改行でつないで `umbra_input` の場所に書き込む。
    safe fn umbra_store_paths();
}

/// 名前と文章の組を並べただけの保管場所。フォルダはパスの `/` で表す。
#[derive(Default)]
pub struct LocalStorage {
    _private: (),
}

/// ブラウザが書き込みを断った。
pub struct Refused;

fn get(path: &str) -> Option<Vec<u8>> {
    umbra_store_get(path.as_ptr(), path.len()).then(take_input)
}

impl Storage for LocalStorage {
    type Error = Refused;

    fn stat(&mut self, path: &str) -> Result<Option<Stat>, Refused> {
        // 更新日時の代わりに、内容から求めた値を使う (FNV-1a)
        let hash = |data: &[u8]| {
            data.iter().fold(0xcbf2_9ce4_8422_2325, |hash: u64, &b| {
                (hash ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
            })
        };
        Ok(get(path).map(|data| Stat { len: data.len() as u64, modified: hash(&data) }))
    }

    fn list(&mut self, dir: &str, each: &mut dyn FnMut(&str, bool)) -> Result<(), Refused> {
        umbra_store_paths();
        let paths = String::from_utf8_lossy(&take_input()).into_owned();
        umbra_hal::list_paths(paths.lines(), dir, each);
        Ok(())
    }

    fn read(&mut self, path: &str, offset: u64, buf: &mut [u8]) -> Result<usize, Refused> {
        let data = get(path).ok_or(Refused)?;
        let rest = data.get(offset as usize..).unwrap_or_default();
        let len = rest.len().min(buf.len());
        buf[..len].copy_from_slice(&rest[..len]);
        Ok(len)
    }

    fn create(&mut self, path: &str) -> Result<bool, Refused> {
        if get(path).is_some() {
            return Ok(false);
        }
        self.replace(path, &[]).map(|()| true)
    }

    fn append(&mut self, path: &str, data: &[u8]) -> Result<(), Refused> {
        self.replace(path, &[&get(path).unwrap_or_default(), data])
    }

    fn replace(&mut self, path: &str, data: &[&[u8]]) -> Result<(), Refused> {
        let data = data.concat();
        let ok = umbra_store_set(path.as_ptr(), path.len(), data.as_ptr(), data.len());
        if ok { Ok(()) } else { Err(Refused) }
    }

    fn rename(&mut self, from: &str, to: &str) -> Result<bool, Refused> {
        if get(to).is_some() {
            return Ok(false);
        }
        self.replace(to, &[&get(from).ok_or(Refused)?])?;
        umbra_store_remove(from.as_ptr(), from.len());
        Ok(true)
    }

    fn replace_with(&mut self, from: &str, to: &str) -> Result<(), Refused> {
        self.replace(to, &[&get(from).ok_or(Refused)?])?;
        umbra_store_remove(from.as_ptr(), from.len());
        Ok(())
    }
}
