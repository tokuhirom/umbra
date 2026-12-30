//! アプリ本体を、画面、キーボード、Flash の辞書につなぐ。

use alloc::boxed::Box;
use core::convert::Infallible;
use core::time::Duration;

use embassy_time::{Instant, Timer};
use umbra_app::{Desk, Meters};
use umbra_draw::{Font, SHINONOME, Theme, paint};
use umbra_hal::{Battery, Charge, Clock, Keyboard, Storage, Time};
use umbra_ime::image::{HEADER_LEN, ImageDictionary, total_len};
use umbra_ime::{Converter, LatticeConverter};

use crate::board::{KeyboardI2c, Lcd};

/// 一度に送る画素数。文字 1 行ぶん。
const STRIP: usize = 320 * 22;
const OPEN_MARGIN: i32 = 300;

/// 電池の残量を読む部分は、まだない。
struct NoBattery;

impl Battery for NoBattery {
    type Error = Infallible;

    fn charge(&mut self) -> Result<Option<Charge>, Infallible> {
        Ok(None)
    }
}

/// 同期で受け取った時刻と、そのときのタイマー。
struct SyncedClock(Option<(Time, Instant)>);

impl Clock for SyncedClock {
    type Error = Infallible;

    fn now(&mut self) -> Result<Option<Time>, Infallible> {
        Ok(self.0.map(|(time, at)| Time { unix: time.unix + at.elapsed().as_secs(), ..time }))
    }
}

fn dictionary() -> &'static [u8] {
    unsafe extern "C" {
        static _dict_start: u8;
    }
    // SAFETY: 辞書の領域は Flash の中にあり、動いている間は書き換えない
    unsafe {
        let start = &raw const _dict_start;
        let header = core::slice::from_raw_parts(start, HEADER_LEN);
        core::slice::from_raw_parts(start, total_len(header).unwrap_or(0))
    }
}

pub async fn run(mut display: Lcd, mut keyboard: KeyboardI2c, storage: impl Storage) -> ! {
    let dict = ImageDictionary::from_bytes(dictionary()).unwrap();
    let converter: Box<dyn Converter> =
        Box::new(LatticeConverter::new(dict).with_open_margin(OPEN_MARGIN));
    let mut desk = Box::new(Desk::resume(storage, converter));
    let mut meters = Meters::new(NoBattery, SyncedClock(None));
    #[cfg(feature = "ble")]
    desk.enable_sync();

    let font = Font::from_bytes(SHINONOME).unwrap();
    let mut strip = alloc::vec![0; STRIP];
    loop {
        while let Ok(Some(event)) = keyboard.poll() {
            if desk.handle(event) {
                cortex_m::peripheral::SCB::sys_reset();
            }
        }
        let now = Duration::from_millis(Instant::now().as_millis());
        desk.tick(now);
        #[cfg(feature = "ble")]
        crate::ble::drive(&mut desk, now);
        if let Some(time) = desk.take_time() {
            meters.clock_mut().0 = Some((time, Instant::now()));
        }
        meters.update(&mut desk.app, now);
        for rect in desk.app.refresh() {
            let _ =
                paint(desk.app.screen(), rect, &font, &Theme::default(), &mut strip, &mut display);
        }
        Timer::after_millis(10).await;
    }
}
