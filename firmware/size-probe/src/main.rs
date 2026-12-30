//! Pico 2 W 向けにビルドして、Flash と RAM の使用量を測るためのプログラム (ADR 0019)。
//!
//! 使うものがリンクで捨てられないよう、本物に近い形でつないでいる。実機では確かめておらず、
//! 画面の初期化も入っていない。書き込んで使うものではない。
#![no_std]
#![no_main]

extern crate alloc;

#[cfg(feature = "app")]
mod app;
#[cfg(feature = "ble")]
mod ble;
#[cfg(feature = "app")]
mod board;
#[cfg(feature = "sd")]
mod card;
#[cfg(feature = "ble")]
mod sync;

use embassy_executor::Spawner;
use embedded_alloc::LlffHeap;

#[global_allocator]
static HEAP: LlffHeap = LlffHeap::empty();

/// スタックに残す量。残りの RAM をヒープにする。
const STACK_LEN: usize = 32 * 1024;

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    cortex_m::interrupt::disable();
    loop {
        cortex_m::asm::wfe();
    }
}

fn init_heap() {
    unsafe extern "C" {
        static mut __sheap: u8;
        static _stack_start: u8;
    }
    let (start, end) = (&raw mut __sheap as usize, &raw const _stack_start as usize);
    // SAFETY: 静的な変数とスタックの間で、ほかに使うものはない。起動時に 1 度だけ呼ぶ
    unsafe { HEAP.init(start, end - STACK_LEN - start) }
}

#[embassy_executor::main]
async fn main(spawner: Spawner) {
    let _ = spawner;
    init_heap();
    let p = embassy_rp::init(Default::default());

    #[cfg(feature = "ble")]
    {
        let radio = ble::Radio {
            pio: p.PIO0,
            tx: p.DMA_CH0,
            power: p.PIN_23,
            data: p.PIN_24,
            select: p.PIN_25,
            clock: p.PIN_29,
            #[cfg(feature = "secure")]
            trng: p.TRNG,
        };
        spawner.spawn(ble::sync_task(spawner, radio).unwrap());
    }
    #[cfg(feature = "app")]
    {
        let display = board::Lcd::new(p.SPI1, p.PIN_10, p.PIN_11, p.PIN_13, p.PIN_14);
        let keyboard = board::KeyboardI2c::new(p.I2C1, p.PIN_7, p.PIN_6);
        #[cfg(feature = "sd")]
        let card = card::Card::new(p.SPI0, p.PIN_18, p.PIN_19, p.PIN_16, p.PIN_17);
        #[cfg(not(feature = "sd"))]
        let card = umbra_files::MemoryStorage::default();
        app::run(display, keyboard, card).await;
    }
    #[cfg(not(feature = "app"))]
    loop {
        embassy_time::Timer::after_secs(1).await;
        core::hint::black_box((&p.PIN_0, alloc::vec![0u8; 4]));
    }
}
