//! アプリ本体を、画面、キーボード、Flash の辞書につなぐ。

use alloc::boxed::Box;

use embassy_time::{Instant, Timer};
use umbra_app::Desk;
use umbra_draw::{Font, SHINONOME, Theme, paint};
use umbra_hal::{Keyboard, Storage};
use umbra_ime::image::{HEADER_LEN, ImageDictionary, total_len};
use umbra_ime::{Converter, LatticeConverter};

use crate::board::{KeyboardI2c, Lcd};

/// 一度に送る画素数。文字 1 行ぶん。
const STRIP: usize = 320 * 22;
const OPEN_MARGIN: i32 = 300;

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

    let font = Font::from_bytes(SHINONOME).unwrap();
    #[cfg(feature = "ble")]
    let mut sync = crate::sync::Sync::new(desk.storage());
    let mut strip = alloc::vec![0; STRIP];
    loop {
        while let Ok(Some(event)) = keyboard.poll() {
            // 同期の操作はまだアプリにないので、空いているキーで代える
            #[cfg(feature = "ble")]
            if event.key == umbra_hal::Key::F(10) {
                sync.start(desk.storage(), "memo.md");
            }
            if desk.handle(event) {
                cortex_m::peripheral::SCB::sys_reset();
            }
        }
        #[cfg(feature = "ble")]
        if let Some(sent) = sync.step(desk.storage()) {
            desk.app.notify(if sent { "同期しました" } else { "同期失敗" });
        }
        desk.tick(core::time::Duration::from_millis(Instant::now().as_millis()));
        for rect in desk.app.refresh() {
            let _ =
                paint(desk.app.screen(), rect, &font, &Theme::default(), &mut strip, &mut display);
        }
        Timer::after_millis(10).await;
    }
}
