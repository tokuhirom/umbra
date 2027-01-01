//! USB シリアル。ログを出し、PC から書き込みモードに入れられるようにする。
//!
//! 変換や SD の読み書きで主な処理がふさがっていても動くよう、割り込みの中で動かす。

use core::sync::atomic::{AtomicBool, AtomicU8, Ordering};

use embassy_executor::InterruptExecutor;
use embassy_futures::join::join3;
use embassy_futures::poll_once;
use embassy_futures::select::select;
use embassy_rp::interrupt::{InterruptExt, Priority};
use embassy_rp::peripherals::USB;
use embassy_rp::usb::{Driver, InterruptHandler};
use embassy_rp::{Peri, bind_interrupts, interrupt};
use embassy_time::{Duration, Timer};
use embassy_usb::class::cdc_acm::{CdcAcmClass, State};
use embassy_usb::{Builder, Config};
use static_cell::StaticCell;

use crate::{kept, log};

const PACKET: usize = 64;
/// この速さで開いて閉じると、書き込みモードに入る。Arduino などと同じ決まり。
const TOUCH_BAUD: u32 = 1200;

bind_interrupts!(struct Irqs {
    USBCTRL_IRQ => InterruptHandler<USB>;
});

static EXECUTOR: InterruptExecutor = InterruptExecutor::new();
static KEY: AtomicU8 = AtomicU8::new(0);
static REQUEST: AtomicBool = AtomicBool::new(false);
/// 主な処理が頼みを受け取るまで待つ長さ。
const PATIENCE: Duration = Duration::from_secs(5);

#[interrupt]
unsafe fn SWI_IRQ_0() {
    unsafe { EXECUTOR.on_interrupt() }
}

pub fn start(usb: Peri<'static, USB>) {
    interrupt::SWI_IRQ_0.set_priority(Priority::P3);
    let spawner = EXECUTOR.start(interrupt::SWI_IRQ_0);
    spawner.spawn(run(usb).unwrap());
}

/// PC から、書き込みモードに入るよう頼まれたか。1 度の頼みにつき 1 回だけ真を返す。
///
/// 真なら、保存してから [`crate::board::enter_bootsel`] を呼ぶ。保存できなければ、入らずに続けてよい。
pub fn take_request() -> bool {
    REQUEST.swap(false, Ordering::Relaxed)
}

/// PC で最後に押されたキー。1 回だけ返す。
pub fn take_key() -> Option<u8> {
    Some(KEY.swap(0, Ordering::Relaxed)).filter(|&key| key != 0)
}

#[embassy_executor::task]
async fn run(usb: Peri<'static, USB>) {
    static CONFIG_BUF: StaticCell<[u8; 256]> = StaticCell::new();
    static BOS_BUF: StaticCell<[u8; 256]> = StaticCell::new();
    static CONTROL_BUF: StaticCell<[u8; 64]> = StaticCell::new();
    static STATE: StaticCell<State> = StaticCell::new();

    // pid.codes の試験用の番号。tools/pico.py は名前で探す
    let mut config = Config::new(0x1209, 0x0001);
    config.manufacturer = Some("Umbra");
    config.product = Some("PicoCalc");
    config.serial_number = Some("umbra");
    let mut builder = Builder::new(
        Driver::new(usb, Irqs),
        config,
        CONFIG_BUF.init([0; 256]),
        BOS_BUF.init([0; 256]),
        &mut [],
        CONTROL_BUF.init([0; 64]),
    );
    let class = CdcAcmClass::new(&mut builder, STATE.init(State::new()), PACKET as u16);
    let mut device = builder.build();
    let (mut sender, mut receiver, control) = class.split_with_control();

    let logs = async {
        let mut packet = [0; PACKET];
        let mut cursor = 0;
        loop {
            sender.wait_connection().await;
            if !sender.dtr() {
                if sender.line_coding().data_rate() == TOUCH_BAUD {
                    let _ = poll_once(control.control_changed());
                    REQUEST.store(true, Ordering::Relaxed);
                    Timer::after(PATIENCE).await;
                    // 主な処理が受け取らないのは、止まっているとき。受け取ったのに続いているなら、
                    // 保存できなかったので、文章を失わないよう入らない
                    if take_request() {
                        log!("応答がないので、書き込みモードに入ります");
                        crate::board::enter_bootsel();
                    }
                    // 次に開き直されるまで、同じ頼みをくり返さない
                    control.control_changed().await;
                    continue;
                }
                // つなぐたびに、残っているログを初めから出す
                cursor = 0;
                Timer::after_millis(20).await;
                continue;
            }
            // 満杯のパケットの後は、PC が続きを待ってしまう
            let len = kept::read_log(&mut cursor, &mut packet[..PACKET - 1]);
            if len == 0 {
                Timer::after_millis(20).await;
                continue;
            }
            // PC が読むのをやめたら、書き終わるのを待たない
            select(sender.write_packet(&packet[..len]), control.control_changed()).await;
        }
    };
    // 読まないと PC の側が詰まる
    let keys = async {
        let mut packet = [0; PACKET];
        loop {
            receiver.wait_connection().await;
            while let Ok(len) = receiver.read_packet(&mut packet).await {
                // 人が押したキーは 1 バイトずつ届く。つないだときに PC がモデムかどうかを調べて送る文字列は捨てる
                if len == 1 {
                    KEY.store(packet[0], Ordering::Relaxed);
                }
            }
        }
    };
    join3(device.run(), logs, keys).await;
}
