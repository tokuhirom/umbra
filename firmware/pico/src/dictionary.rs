//! Flash に書き込んである変換辞書。

use alloc::boxed::Box;

use umbra_ime::image::{HEADER_LEN, ImageDictionary, total_len};
use umbra_ime::{Converter, LatticeConverter, mock::MockDictionary};

const OPEN_MARGIN: i32 = 300;

fn load() -> Option<ImageDictionary<'static, &'static [u8]>> {
    unsafe extern "C" {
        static _dict_start: u8;
        static _dict_len: u8;
    }
    // SAFETY: 辞書の領域は Flash の中にあり、動いている間は書き換えない
    let area = unsafe {
        core::slice::from_raw_parts(&raw const _dict_start, &raw const _dict_len as usize)
    };
    let len = total_len(&area[..HEADER_LEN])?;
    ImageDictionary::from_bytes(area.get(..len)?)
}

/// 変換器と、辞書が書き込んであったか。なければ、ほとんど変換できない仮の辞書を使う。
pub fn converter() -> (Box<dyn Converter>, bool) {
    match load() {
        Some(dict) => (Box::new(LatticeConverter::new(dict).with_open_margin(OPEN_MARGIN)), true),
        None => (Box::new(LatticeConverter::new(MockDictionary)), false),
    }
}
