//! 起動、メモリ、キーボードと電池、再起動。

use core::cell::RefCell;
use core::sync::atomic::{AtomicUsize, Ordering};

use embassy_executor::Spawner;
use embassy_rp::Peri;
use embassy_rp::i2c::{self, Blocking, I2c};
use embassy_rp::peripherals::{I2C1, PIN_6, PIN_7};
use embassy_rp::watchdog::{ResetReason, Watchdog};
use embassy_time::{Duration, Instant, block_for};
use embedded_alloc::LlffHeap;
use static_cell::StaticCell;
use umbra_hal::{Battery, Charge, KeyEvent, Keyboard};
use umbra_picocalc::keyboard::{ADDRESS, BATTERY, FIFO, Keys, Read, VERSION, charge, version};
use umbra_picocalc::stats::Kind;

use crate::{card, kept, lcd, log, stats, usb};

#[global_allocator]
static HEAP: LlffHeap = LlffHeap::empty();

/// スタックに残す量。残りの RAM をヒープにする。
const STACK_LEN: usize = 48 * 1024;
/// まだ使っていないスタックの印。
const UNUSED: u32 = 0x5ac5_5ac5;
/// これだけ反応がなければ再起動する。
const PATIENCE: Duration = Duration::from_secs(8);

static STACK_BOTTOM: AtomicUsize = AtomicUsize::new(0);

unsafe extern "C" {
    static mut __sheap: u8;
    static _stack_start: u8;
}

/// 起動時に 1 度だけ呼ぶ。
fn init_memory() {
    let (start, end) = (&raw mut __sheap as usize, &raw const _stack_start as usize);
    let bottom = end - STACK_LEN;
    // SAFETY: 静的な変数とスタックの間で、ほかに使うものはない
    unsafe { HEAP.init(start, bottom - start) }
    STACK_BOTTOM.store(bottom, Ordering::Relaxed);
    // あふれたら、ヒープを壊す前に止まるようにする
    // SAFETY: スタックは今 `bottom` よりずっと上にある
    unsafe { cortex_m::register::msplim::write(bottom as u32) };
    let used = cortex_m::register::msp::read() as usize - 256;
    for at in (bottom..used).step_by(4) {
        // SAFETY: 今のスタックより下の、まだ使っていない所
        unsafe { (at as *mut u32).write_volatile(UNUSED) };
    }
}

/// (使っている量, 空き)
pub fn heap() -> (usize, usize) {
    (HEAP.used(), HEAP.free())
}

/// これまでに使ったスタックの最大。
pub fn deepest_stack() -> usize {
    let bottom = STACK_BOTTOM.load(Ordering::Relaxed);
    // SAFETY: スタックとして確保してある範囲を読むだけ
    let is_unused = |at: &usize| unsafe { (*at as *const u32).read_volatile() } == UNUSED;
    let unused = (bottom..bottom + STACK_LEN).step_by(4).take_while(is_unused).count() * 4;
    STACK_LEN - unused
}

/// PC から書き込めるモードで再起動する。
pub fn enter_bootsel() -> ! {
    embassy_rp::pac::WATCHDOG.ctrl().modify(|w| w.set_enable(false));
    embassy_rp::rom_data::reset_to_usb_boot(0, 0);
    loop {
        cortex_m::asm::nop();
    }
}

pub struct Board {
    pub lcd: lcd::Lcd,
    pub keyboard: PicoKeyboard,
    pub battery: PicoBattery,
    pub card: card::Card,
    pub watchdog: Alive,
    /// 前回止まった理由と、その前のログ。
    pub crash: Option<(alloc::string::String, alloc::string::String)>,
}

impl Board {
    /// 起動して、画面を出せる状態にする。
    pub async fn start(_spawner: Spawner) -> Self {
        kept::start();
        init_memory();
        let p = embassy_rp::init(Default::default());
        let mut watchdog = Watchdog::new(p.WATCHDOG);
        let timed_out = watchdog.reset_reason() == Some(ResetReason::TimedOut);
        let crash = kept::take_crash()
            .or_else(|| timed_out.then(|| "応答がないので再起動しました".into()))
            .map(|reason| (reason, kept::log_tail(1024)));
        log!("---- {} ----", crate::VERSION);
        if let Some((reason, _)) = &crash {
            log!("前回止まった理由: {reason}");
        }
        usb::start(p.USB);
        watchdog.start(PATIENCE);
        let mut lcd = lcd::Lcd::new(lcd::Pins {
            spi: p.SPI1,
            clock: p.PIN_10,
            mosi: p.PIN_11,
            select: p.PIN_13,
            data: p.PIN_14,
            reset: p.PIN_15,
        });
        if lcd.start().await.is_err() {
            log!("画面を初期化できません");
        }
        let bus = Bus::new(p.I2C1, p.PIN_7, p.PIN_6);
        let card = card::Card::new(card::Pins {
            spi: p.SPI0,
            clock: p.PIN_18,
            mosi: p.PIN_19,
            miso: p.PIN_16,
            select: p.PIN_17,
            detect: p.PIN_22,
        });
        Self {
            lcd,
            keyboard: PicoKeyboard { bus, keys: Keys::default(), power: false },
            battery: PicoBattery(bus),
            card,
            watchdog: Alive { watchdog, marked: false },
            crash,
        }
    }
}

/// 動いていることを、見張り役に知らせる。
pub struct Alive {
    watchdog: Watchdog,
    marked: bool,
}

impl Alive {
    pub fn feed(&mut self) {
        self.watchdog.feed(PATIENCE);
        // 見張り役の待ち時間より長く動けば、起動はできている
        if !self.marked && Instant::now().as_secs() > PATIENCE.as_secs() + 2 {
            kept::mark_running();
            self.marked = true;
        }
    }
}

/// `Watchdog::new` を通さずに、長い SD の読み書きの途中で呼ぶ。
pub(crate) fn feed_during_io() {
    embassy_rp::pac::WATCHDOG.load().write(|w| w.set_load(PATIENCE.as_micros() as u32));
}

/// キーボードを受け持つマイコンとの I2C。電池も同じ相手から読む。
pub struct Bus(RefCell<I2c<'static, I2C1, Blocking>>);

impl Bus {
    fn new(
        i2c: Peri<'static, I2C1>,
        clock: Peri<'static, PIN_7>,
        data: Peri<'static, PIN_6>,
    ) -> &'static Self {
        static BUS: StaticCell<Bus> = StaticCell::new();
        let mut config = i2c::Config::default();
        config.frequency = 100_000;
        BUS.init(Self(RefCell::new(I2c::new_blocking(i2c, clock, data, config))))
    }

    fn read(&self, register: u8) -> Result<[u8; 2], i2c::Error> {
        let mut i2c = self.0.borrow_mut();
        let mut value = [0; 2];
        i2c.blocking_write(ADDRESS, &[register])?;
        // 相手が値を用意するまで待つ。KotoOS と同じ長さ
        block_for(Duration::from_micros(250));
        i2c.blocking_read(ADDRESS, &mut value)?;
        Ok(value)
    }
}

pub struct PicoKeyboard {
    bus: &'static Bus,
    keys: Keys,
    power: bool,
}

impl PicoKeyboard {
    /// 読んだままの 2 バイト (状態、番号)。
    pub fn raw(&mut self) -> Result<[u8; 2], i2c::Error> {
        stats::timed(Kind::KeyRead, 1, || self.bus.read(FIFO)).0
    }

    pub fn version(&self) -> Result<(u8, u8), i2c::Error> {
        self.bus.read(VERSION).map(version)
    }

    /// 電源ボタンが短く押されたか。
    pub fn take_power(&mut self) -> bool {
        core::mem::take(&mut self.power)
    }

    pub fn decode(&mut self, raw: [u8; 2]) -> Read {
        self.keys.read(raw)
    }
}

impl Keyboard for PicoKeyboard {
    type Error = i2c::Error;

    fn poll(&mut self) -> Result<Option<KeyEvent>, i2c::Error> {
        loop {
            let raw = self.raw()?;
            match self.keys.read(raw) {
                Read::Empty => return Ok(None),
                Read::Skip => {}
                Read::Key(event) => return Ok(Some(event)),
                Read::PowerButton => {
                    self.power = true;
                    return Ok(None);
                }
            }
        }
    }
}

pub struct PicoBattery(&'static Bus);

impl Battery for PicoBattery {
    type Error = i2c::Error;

    fn charge(&mut self) -> Result<Option<Charge>, i2c::Error> {
        self.0.read(BATTERY).map(charge)
    }
}
