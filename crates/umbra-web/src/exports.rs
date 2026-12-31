//! JavaScript から呼ぶ関数。
//!
//! 文字列や辞書は [`umbra_input`] が返す場所に書き込んでから、それを使う関数を呼ぶ。
//! 返した場所は、次に何かを呼ぶまで有効。
#![allow(unsafe_code)]

use std::cell::RefCell;

use umbra_hal::Time;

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

#[cfg(target_family = "wasm")]
pub(crate) fn take_input() -> Vec<u8> {
    INPUT.take()
}

/// `len` バイトの入力を書き込む場所。
#[unsafe(no_mangle)]
pub extern "C" fn umbra_input(len: usize) -> *mut u8 {
    INPUT.with_borrow_mut(|input| {
        *input = vec![0; len];
        input.as_mut_ptr()
    })
}

/// 保存してあるものを読み直し、前回の続きを開く。
#[unsafe(no_mangle)]
pub extern "C" fn umbra_resume() {
    with(Web::resume);
}

/// 入力の辞書を加えて番号を返す。形式が違えば -1。
#[unsafe(no_mangle)]
pub extern "C" fn umbra_add_dictionary() -> i32 {
    let bytes = INPUT.take();
    with(|web| web.add_dictionary(bytes)).map_or(-1, |i| i as i32)
}

/// 辞書の番号とその置き場所、入力の方式名 (`open300` など) を選ぶ。
#[unsafe(no_mangle)]
pub extern "C" fn umbra_choose(dict: usize, on_card: bool) -> bool {
    with_input(|web, method| web.choose(dict, on_card, method))
}

/// 入力の名前 (`typical` か `slow`) の速さで、実機での時間を見積もる。`off` なら見積もらない。
#[unsafe(no_mangle)]
pub extern "C" fn umbra_pace() {
    with_input(|web, name| web.set_pace(name));
}

/// 前回からの変化を [`umbra_pixels`] に描き、実機でかかる時間 (ミリ秒) を返す。見積もらないなら 0。
#[unsafe(no_mangle)]
pub extern "C" fn umbra_refresh() -> f64 {
    with(|web| {
        web.refresh();
        web.time().map_or(0.0, |time| time.total().as_secs_f64() * 1000.0)
    })
}

/// 実機でかかる時間の内訳を用意し、長さを返す。見積もらないなら 0。場所は [`umbra_output`]。
#[unsafe(no_mangle)]
pub extern "C" fn umbra_time() -> usize {
    output(with(|web| web.time().map_or(String::new(), |time| time.to_string())))
}

/// 入力の `KeyboardEvent.key` を渡す。
#[unsafe(no_mangle)]
pub extern "C" fn umbra_key(shift: bool) {
    with_input(|web, name| web.key(name, shift));
}

/// 今の UNIX 時刻 (秒) と、UTC より進んでいる分数を渡す。表示が変わるなら真を返す。
#[unsafe(no_mangle)]
pub extern "C" fn umbra_clock(unix: f64, utc_offset_minutes: i32) -> bool {
    let utc_offset_minutes = i16::try_from(utc_offset_minutes).unwrap_or(0);
    with(|web| web.set_time(Time { unix: unix as u64, utc_offset_minutes }))
}

/// 入力の仮の電池残量 (`85`、`85+`、`none`) を出す。
#[unsafe(no_mangle)]
pub extern "C" fn umbra_battery() -> bool {
    with_input(Web::set_battery)
}

/// 入力の仮の同期状態 (`none`、`pending`、`sending`、`done`、`failed`) を出す。
#[unsafe(no_mangle)]
pub extern "C" fn umbra_sync() -> bool {
    with_input(Web::set_sync)
}

/// 全体の検索の途中なら真を返す。その間は [`umbra_search`] を呼び続ける。
#[unsafe(no_mangle)]
pub extern "C" fn umbra_is_searching() -> bool {
    with(|web| web.is_searching())
}

#[unsafe(no_mangle)]
pub extern "C" fn umbra_search() {
    with(|web| web.search());
}

/// 書き換えていれば保存する。
#[unsafe(no_mangle)]
pub extern "C" fn umbra_autosave() {
    with(Web::autosave);
}

/// ページを離れる前に、文章とカーソルの位置を保存する。
#[unsafe(no_mangle)]
pub extern "C" fn umbra_suspend() {
    with(Web::suspend);
}

/// 本文を UTF-8 で用意し、長さを返す。場所は [`umbra_output`]。
#[unsafe(no_mangle)]
pub extern "C" fn umbra_text() -> usize {
    output(with(|web| web.text()))
}

/// 開いているファイルの名前を用意し、長さを返す。場所は [`umbra_output`]。
#[unsafe(no_mangle)]
pub extern "C" fn umbra_name() -> usize {
    output(with(|web| web.name()))
}

fn output(text: String) -> usize {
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
