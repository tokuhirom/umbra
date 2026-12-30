//! JavaScript から呼ぶ関数。
//!
//! 文字列や辞書は [`umbra_input`] が返す場所に書き込んでから、それを使う関数を呼ぶ。
//! 返した場所は、次に何かを呼ぶまで有効。
#![allow(unsafe_code)]

use std::cell::RefCell;

use crate::web::Web;

thread_local! {
    static WEB: RefCell<Web> = RefCell::new(Web::new());
    static INPUT: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
    static OUTPUT: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
}

fn with<T>(f: impl FnOnce(&mut Web) -> T) -> T {
    WEB.with_borrow_mut(f)
}

fn with_input<T>(f: impl FnOnce(&mut Web, &str) -> T) -> T {
    let input = INPUT.take();
    with(|web| f(web, &String::from_utf8_lossy(&input)))
}

/// `len` バイトの入力を書き込む場所。
#[unsafe(no_mangle)]
pub extern "C" fn umbra_input(len: usize) -> *mut u8 {
    INPUT.with_borrow_mut(|input| {
        *input = vec![0; len];
        input.as_mut_ptr()
    })
}

/// 入力の文章を開く。
#[unsafe(no_mangle)]
pub extern "C" fn umbra_open() {
    with_input(Web::open);
}

/// 入力の辞書を加えて番号を返す。形式が違えば -1。
#[unsafe(no_mangle)]
pub extern "C" fn umbra_add_dictionary() -> i32 {
    let bytes = INPUT.take();
    with(|web| web.add_dictionary(bytes)).map_or(-1, |i| i as i32)
}

/// 辞書の番号と、入力の方式名 (`open300` など) を選ぶ。
#[unsafe(no_mangle)]
pub extern "C" fn umbra_choose(dict: usize) -> bool {
    with_input(|web, method| web.choose(dict, method))
}

/// 入力の `KeyboardEvent.key` を渡す。保存の操作なら真。
#[unsafe(no_mangle)]
pub extern "C" fn umbra_key(shift: bool) -> bool {
    with_input(|web, name| web.key(name, shift))
}

#[unsafe(no_mangle)]
pub extern "C" fn umbra_saved(ok: bool) {
    with(|web| web.saved(ok));
}

/// 本文を UTF-8 で用意し、長さを返す。場所は [`umbra_output`]。
#[unsafe(no_mangle)]
pub extern "C" fn umbra_text() -> usize {
    let text = with(|web| web.text());
    let len = text.len();
    OUTPUT.set(text.into_bytes());
    len
}

#[unsafe(no_mangle)]
pub extern "C" fn umbra_output() -> *const u8 {
    OUTPUT.with_borrow(|output| output.as_ptr())
}

/// 320×320 の画素。1 画素は R、G、B、A の 4 バイト。
#[unsafe(no_mangle)]
pub extern "C" fn umbra_pixels() -> *const u8 {
    with(|web| web.rgba().as_ptr())
}
