//! 起動、メモリ、キーボードと電池、再起動。

use core::alloc::{GlobalAlloc, Layout};
use core::cell::RefCell;
use core::pin::pin;
use core::sync::atomic::{AtomicUsize, Ordering};
use core::task::{Context, Poll, Waker};

use embassy_executor::Spawner;
use embassy_rp::Peri;
use embassy_rp::bind_interrupts;
use embassy_rp::i2c::{self, Async, I2c};
use embassy_rp::peripherals::{I2C1, PIN_6, PIN_7};
use embassy_rp::watchdog::{ResetReason, Watchdog};
use embassy_time::{Duration, Instant, block_for};
use embedded_alloc::LlffHeap;
use static_cell::StaticCell;
use umbra_hal::{Battery, Charge, KeyEvent, Keyboard};
use umbra_picocalc::keyboard::{ADDRESS, BATTERY, FIFO, Keys, Read, VERSION, charge, version};
use umbra_picocalc::stats::Kind;

use crate::{card, kept, lcd, log, radio, stats, usb};

#[global_allocator]
static HEAP: Heap = Heap { inner: LlffHeap::empty(), peak: AtomicUsize::new(0) };

/// これまでに使った最大の量を覚えておくヒープ。
struct Heap {
    inner: LlffHeap,
    peak: AtomicUsize,
}

// SAFETY: 確保と解放は `LlffHeap` にそのまま任せる
unsafe impl GlobalAlloc for Heap {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        // SAFETY: 呼び出し側の約束をそのまま渡す
        let place = unsafe { self.inner.alloc(layout) };
        self.peak.fetch_max(self.inner.used(), Ordering::Relaxed);
        if place.is_null() {
            // このあと止まる。直前のログとして crash.txt に残る
            let (used, free) = (self.inner.used(), self.inner.free());
            log!("メモリ不足: {}バイト取れない 使用{used} 空き{free}", layout.size());
        }
        place
    }

    unsafe fn dealloc(&self, place: *mut u8, layout: Layout) {
        // SAFETY: 呼び出し側の約束をそのまま渡す
        unsafe { self.inner.dealloc(place, layout) }
    }
}

/// スタックに残す量。残りの RAM をヒープにする。
const STACK_LEN: usize = 48 * 1024;
/// まだ使っていないスタックの印。
const UNUSED: u32 = 0x5ac5_5ac5;
/// これだけ反応がなければ再起動する。
const PATIENCE: Duration = Duration::from_secs(8);

static STACK_BOTTOM: AtomicUsize = AtomicUsize::new(0);

unsafe extern "C" {
    static mut __sheap: u8;
    pub(crate) static _stack_start: u8;
}

/// 起動時に 1 度だけ呼ぶ。
fn init_memory() {
    let (start, end) = (&raw mut __sheap as usize, &raw const _stack_start as usize);
    let bottom = end - STACK_LEN;
    // SAFETY: 静的な変数とスタックの間で、ほかに使うものはない
    unsafe { HEAP.inner.init(start, bottom - start) }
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
    (HEAP.inner.used(), HEAP.inner.free())
}

/// これまでに使ったヒープの最大。
pub fn peak_heap() -> usize {
    HEAP.peak.load(Ordering::Relaxed)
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
    kept::leave();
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
    pub radio: radio::Radio,
    /// 前回止まった理由と、その前のログ。
    pub crash: Option<(alloc::string::String, alloc::string::String)>,
}

impl Board {
    /// 起動して、画面を出せる状態にする。
    pub async fn start(_spawner: Spawner) -> Self {
        let interrupted = kept::start();
        init_memory();
        let p = embassy_rp::init(Default::default());
        let mut watchdog = Watchdog::new(p.WATCHDOG);
        // UF2 を書き込んだあとの再起動にも見張り役が使われるので、それだけでは決められない
        let timed_out = interrupted && watchdog.reset_reason() == Some(ResetReason::TimedOut);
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
            keyboard: PicoKeyboard { bus, keys: Keys::default(), power: false, failures: 0 },
            battery: PicoBattery(bus),
            card,
            watchdog: Alive { watchdog, marked: false },
            radio: radio::Radio::new(radio::Pins {
                pio: p.PIO0,
                dma: p.DMA_CH0,
                power: p.PIN_23,
                data: p.PIN_24,
                select: p.PIN_25,
                clock: p.PIN_29,
            }),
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

bind_interrupts!(struct Irqs {
    I2C1_IRQ => i2c::InterruptHandler<I2C1>;
});

/// 相手が値を用意するまで待つ長さ。どちらも KotoOS と同じ。
const KEY_WAIT: Duration = Duration::from_micros(250);
const BATTERY_WAIT: Duration = Duration::from_millis(16);
/// 1 回のやりとりにかける時間の上限。2 バイトなら 1 ミリ秒もかからない。
const BUS_LIMIT: Duration = Duration::from_millis(10);
/// 続けてこれだけ読めなければ、応答がないと知らせる。
const SILENT: u32 = 20;

#[derive(Debug)]
pub enum BusError {
    I2c(i2c::Error),
    /// 相手がクロックの線を下げたまま止まった。
    TimedOut,
}

/// キーボードを受け持つマイコンとの I2C。電池も同じ相手から読む。
pub struct Bus(RefCell<I2c<'static, I2C1, Async>>);

impl Bus {
    fn new(
        i2c: Peri<'static, I2C1>,
        clock: Peri<'static, PIN_7>,
        data: Peri<'static, PIN_6>,
    ) -> &'static Self {
        static BUS: StaticCell<Bus> = StaticCell::new();
        BUS.init(Self(RefCell::new(connect(i2c, clock, data))))
    }

    fn read(&self, register: u8, wait: Duration) -> Result<[u8; 2], BusError> {
        let mut i2c = self.0.borrow_mut();
        let mut value = [0; 2];
        let result = limited(i2c.write_async(ADDRESS, [register])).and_then(|()| {
            block_for(wait);
            limited(i2c.read_async(ADDRESS, &mut value))
        });
        if matches!(result, Err(BusError::TimedOut)) {
            // SAFETY: 古いほうは、この代入で使い終わる
            *i2c = unsafe { connect(I2C1::steal(), PIN_7::steal(), PIN_6::steal()) };
        }
        result.map(|()| value)
    }
}

fn connect(
    i2c: Peri<'static, I2C1>,
    clock: Peri<'static, PIN_7>,
    data: Peri<'static, PIN_6>,
) -> I2c<'static, I2C1, Async> {
    let mut config = i2c::Config::default();
    config.frequency = 100_000;
    I2c::new_async(i2c, clock, data, Irqs, config)
}

/// 終わるまで待つ。embassy の待たずに読み書きする関数は時間の上限を持たないので、上限を過ぎたらやめる。
fn limited(work: impl Future<Output = Result<(), i2c::Error>>) -> Result<(), BusError> {
    let mut work = pin!(work);
    let mut context = Context::from_waker(Waker::noop());
    let start = Instant::now();
    loop {
        if let Poll::Ready(result) = work.as_mut().poll(&mut context) {
            return result.map_err(BusError::I2c);
        }
        if start.elapsed() > BUS_LIMIT {
            return Err(BusError::TimedOut);
        }
    }
}

pub struct PicoKeyboard {
    bus: &'static Bus,
    keys: Keys,
    power: bool,
    /// 続けて読めなかった回数。
    failures: u32,
}

impl PicoKeyboard {
    /// 読んだままの 2 バイト (状態、番号)。
    pub fn raw(&mut self) -> Result<[u8; 2], BusError> {
        let raw = stats::timed(Kind::KeyRead, 1, || self.bus.read(FIFO, KEY_WAIT)).0;
        match &raw {
            Ok(_) => self.failures = 0,
            Err(e) => {
                self.failures = self.failures.saturating_add(1);
                if self.failures == SILENT {
                    log!("キーボードから応答がありません: {e:?}");
                }
            }
        }
        raw
    }

    /// 応答がない状態が続いたか。続いている間に 1 回だけ真になる。
    pub fn went_silent(&self) -> bool {
        self.failures == SILENT
    }

    pub fn version(&self) -> Result<(u8, u8), BusError> {
        self.bus.read(VERSION, KEY_WAIT).map(version)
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
    type Error = BusError;

    fn poll(&mut self) -> Result<Option<KeyEvent>, BusError> {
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
    type Error = BusError;

    fn charge(&mut self) -> Result<Option<Charge>, BusError> {
        self.0.read(BATTERY, BATTERY_WAIT).map(charge)
    }
}
