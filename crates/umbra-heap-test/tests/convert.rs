//! 本物の辞書で変換する間のヒープの最大量と、実機での時間の見積もり。
//!
//! 辞書はリポジトリにないので、`tools/build-dict.sh` で作り、場所を `UMBRA_DICT` で渡す。
//! 数字を見るには `UMBRA_DICT=... cargo test -p umbra-heap-test --test convert -- --ignored --nocapture`。
#![allow(unsafe_code)]

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

use umbra_ime::{MAX_CONVERT_CHARS, Personal};
use umbra_sim::{Meter, Method, Pace, Source};

static USED: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

struct Counter;

// SAFETY: 確保と解放は System にそのまま任せる。realloc は既定の実装 (取って、写して、返す) を使う。
unsafe impl GlobalAlloc for Counter {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let used = USED.fetch_add(layout.size(), Relaxed) + layout.size();
        PEAK.fetch_max(used, Relaxed);
        // SAFETY: 呼び出し側の約束をそのまま渡す
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        USED.fetch_sub(layout.size(), Relaxed);
        // SAFETY: 呼び出し側の約束をそのまま渡す
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static COUNTER: Counter = Counter;

/// 上限の長さに切って使う。後ろの 3 つは、候補が多くなる不利な入力。
const READINGS: [&str; 7] = [
    "わたしのなまえはなかのです",
    "きょうはいいてんきなのでさんぽにいきました",
    "あたらしいきかいのせっけいをはじめるまえにひつようなぶひんのねだんをしらべておくことにした",
    "ぶんしょうをかくことにしゅうちゅうできるどうぐがほしいとおもいながらまいにちすこしずつつくっている",
    "かかかかかかかかかかかかかかかかかかかかかかかかかかかかかかかかかかかかかかかかかかかかかかかか",
    "しょうしょうしょうしょうしょうしょうしょうしょうしょうしょうしょうしょうしょうしょうしょうしょう",
    "いいいいいいいいいいいいいいいいいいいいいいいいいいいいいいいいいいいいいいいいいいいいいいいい",
];

#[test]
#[ignore = "UMBRA_DICT に 2MB の辞書が要る"]
fn converting_stays_within_the_limits() {
    let path = std::env::var_os("UMBRA_DICT").expect("UMBRA_DICT に辞書の場所を入れる");
    let source = Source::image(std::fs::read(path).unwrap(), false).expect("辞書の形式が違う");
    for method in [Method::Lattice(0), Method::Lattice(300)] {
        let meter = Meter::default();
        let converter = source.converter(method, &meter);
        for reading in READINGS {
            let end = reading.char_indices().nth(MAX_CONVERT_CHARS).map_or(reading.len(), |c| c.0);
            let reading = &reading[..end];
            meter.take();
            let before = USED.load(Relaxed);
            PEAK.store(before, Relaxed);
            let segments = converter.convert(reading, &Personal::default());
            let peak = PEAK.load(Relaxed) - before;
            let time = Pace::TYPICAL.time(&meter.take()).total();
            let text: String = segments.iter().map(|s| s.surface()).collect();
            let kib = peak as f64 / 1024.0;
            println!("{method}: {kib:.1} KiB、{:.0} ms {text}", time.as_secs_f64() * 1000.0);
            assert!(peak <= 64 * 1024, "{method}: {reading}: {peak}");
            assert!(time.as_millis() <= 250, "{method}: {reading}: {time:?}");
        }
    }
}
