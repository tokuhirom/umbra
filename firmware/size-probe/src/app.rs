//! アプリ本体を、画面、キーボード、Flash の辞書につなぐ。

use alloc::boxed::Box;

use embassy_time::Timer;
use umbra_app::{App, Effect};
use umbra_draw::{Font, SHINONOME, Theme, paint};
use umbra_hal::Keyboard;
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

pub async fn run(
    mut display: Lcd,
    mut keyboard: KeyboardI2c,
    #[cfg(feature = "sd")] mut card: crate::card::Card,
) -> ! {
    let dict = ImageDictionary::from_bytes(dictionary()).unwrap();
    let converter: Box<dyn Converter> =
        Box::new(LatticeConverter::new(dict).with_open_margin(OPEN_MARGIN));

    #[cfg(feature = "sd")]
    let text = card.read().unwrap_or_default();
    #[cfg(not(feature = "sd"))]
    let text = "";
    let mut app = Box::new(App::new("memo.md", &text[..], converter));

    let font = Font::from_bytes(SHINONOME).unwrap();
    let mut strip = alloc::vec![0; STRIP];
    loop {
        while let Ok(Some(event)) = keyboard.poll() {
            match app.handle(event) {
                None => {}
                Some(Effect::Quit) => cortex_m::peripheral::SCB::sys_reset(),
                #[cfg(feature = "sd")]
                Some(Effect::Save) => match card.write(app.editor().text().as_bytes()) {
                    Ok(()) => app.mark_saved(),
                    Err(_) => app.notify("保存失敗"),
                },
                #[cfg(feature = "ble")]
                Some(Effect::Sync) => crate::ble::OUTBOX.signal(app.editor().text()),
                #[cfg(not(feature = "ble"))]
                Some(_) => app.notify("まだ使えません"),
            }
            #[cfg(feature = "ble")]
            if let Some(sent) = crate::ble::RESULT.try_take() {
                app.notify(if sent { "同期しました" } else { "同期失敗" });
            }
            for rect in app.refresh() {
                let _ =
                    paint(app.screen(), rect, &font, &Theme::default(), &mut strip, &mut display);
            }
        }
        Timer::after_millis(10).await;
    }
}
