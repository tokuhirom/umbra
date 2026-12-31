//! 所要時間とメモリの計測。

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::cell::RefCell;

use critical_section::Mutex;
use embassy_time::Instant;
use umbra_picocalc::stats::{Kind, Stats};

static STATS: Mutex<RefCell<Stats>> = Mutex::new(RefCell::new(Stats::new()));

pub fn add(kind: Kind, units: u32, micros: u32) {
    critical_section::with(|cs| STATS.borrow_ref_mut(cs).add(kind, units, micros));
}

/// `work` の時間を測る。測った値 (マイクロ秒) も返す。
pub fn timed<T>(kind: Kind, units: u32, work: impl FnOnce() -> T) -> (T, u32) {
    let start = Instant::now();
    let result = work();
    let micros = start.elapsed().as_micros() as u32;
    add(kind, units, micros);
    (result, micros)
}

/// 起動してからの集計。
pub fn report() -> Vec<String> {
    let stats = critical_section::with(|cs| *STATS.borrow_ref(cs));
    let mut lines: Vec<String> = stats.lines().map(|line| line.to_string()).collect();
    let (used, free) = crate::board::heap();
    let peak = crate::board::peak_heap();
    lines.push(format!("ヒープ 使用{}KB 最大{}KB 空き{}KB", used / 1024, peak / 1024, free / 1024));
    lines.push(format!("スタック 最大{}KB", crate::board::deepest_stack() / 1024));
    lines
}
