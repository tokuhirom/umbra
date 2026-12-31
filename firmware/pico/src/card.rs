//! SD カードと、その上の保管フォルダ。

use alloc::boxed::Box;
use core::cell::RefCell;

use embassy_rp::Peri;
use embassy_rp::gpio::{Input, Level, Output, Pull};
use embassy_rp::peripherals::{PIN_16, PIN_17, PIN_18, PIN_19, PIN_22, SPI0};
use embassy_rp::spi::{self, Blocking, Spi};
use embassy_time::{Delay, Duration, Instant, block_for};
use embedded_hal::spi::{SpiBus, SpiDevice};
use embedded_hal_bus::spi::{ExclusiveDevice, NoDelay};
use embedded_sdmmc::sdcard::spi::AcquireOpts;
use embedded_sdmmc::{Block, BlockDevice as _, BlockIdx, SdCard, SdCardError};
use static_cell::StaticCell;
use umbra_fat::Fat;
use umbra_hal::{Stat, Storage, Time};
use umbra_picocalc::stats::Kind;

use crate::{board, log, stats};

/// カードを見つけるときの速さ。規格は 400kHz までだが、PicoCalc では 1MHz でないと見つからないカードがある。
const ACQUIRE_HZ: [u32; 3] = [400_000, 400_000, 1_000_000];
/// 読み書きの速さ。読めるものが見つかるまで、順に下げる。
const TRANSFER_HZ: [u32; 6] = [25_000_000, 20_000_000, 12_000_000, 8_000_000, 4_000_000, 1_000_000];
/// 一度に送るブロック数。
const BATCH: usize = 8;
/// カードの応答を待つ回数。400kHz では 1 回に約 0.3 秒かかる。既定の 50 回では見張り役の 8 秒を超える。
const ACQUIRE_RETRIES: u32 = 3;
/// 開けなかったあと、次に試すまでの時間。その間は前の失敗を返し、打鍵が何度も止まらないようにする。
const RETRY_AFTER: Duration = Duration::from_secs(10);
/// 続けて書いたあと、カードが書き終えるのを待つ上限。
const WRITE_LIMIT: Duration = Duration::from_millis(500);

type Bus = ExclusiveDevice<Spi<'static, SPI0, Blocking>, Output<'static>, NoDelay>;

pub struct Pins {
    pub spi: Peri<'static, SPI0>,
    pub clock: Peri<'static, PIN_18>,
    pub mosi: Peri<'static, PIN_19>,
    pub miso: Peri<'static, PIN_16>,
    pub select: Peri<'static, PIN_17>,
    pub detect: Peri<'static, PIN_22>,
}

struct Slot {
    sd: SdCard<Bus, Delay>,
    buffer: Box<[Block; BATCH]>,
    /// `TRANSFER_HZ` の何番目から試すか。読み書きに失敗するたびに、1 つ遅くする。
    slower: usize,
}

impl Slot {
    fn set_speed(&self, hz: u32) {
        self.sd.spi(|device| device.bus_mut().set_frequency(hz));
    }

    /// 電源を入れ直したカードを、読み書きできるようにする。使う速さを返す。
    fn acquire(&mut self) -> Result<u32, SdCardError> {
        block_for(Duration::from_millis(20));
        let mut found = Err(SdCardError::CardNotFound);
        for hz in ACQUIRE_HZ {
            board::feed_during_io();
            self.set_speed(hz);
            self.sd.mark_card_uninit();
            // カードを選ばずに 74 クロック以上送ると、SPI で動き始める
            let _ = self.sd.spi(|device| device.bus_mut().write(&[0xff; 20]));
            found = self.sd.num_bytes();
            board::feed_during_io();
            if found.is_ok() {
                break;
            }
            block_for(Duration::from_millis(5));
        }
        found?;
        let mut result = Err(SdCardError::CardNotFound);
        for &hz in &TRANSFER_HZ[self.slower..] {
            board::feed_during_io();
            self.set_speed(hz);
            // 誤りの検査が付いた 512 バイトを読めれば、その速さで使える
            result = self.sd.read(&mut self.buffer[..1], BlockIdx(0)).map(|()| hz);
            if result.is_ok() {
                break;
            }
        }
        result
    }

    /// `buffer` の先頭から `len` ブロックを書く。
    fn write(&mut self, at: u32, len: usize) -> Result<(), SdCardError> {
        self.sd.write(&self.buffer[..len], BlockIdx(at))?;
        // 1 ブロックなら、書き終わりと結果を embedded-sdmmc が確かめている
        if len > 1 { self.sd.spi(finish_write) } else { Ok(()) }
    }

    /// 読み書きに失敗した。次に開くときは、遅い速さから試す。
    fn slow_down(&mut self) {
        self.slower = (self.slower + 1).min(TRANSFER_HZ.len() - 1);
    }
}

fn read_byte(device: &mut Bus) -> Result<u8, SdCardError> {
    let mut byte = [0xff];
    device.transfer_in_place(&mut byte).map_err(|_| SdCardError::Transport)?;
    Ok(byte[0])
}

/// 続けて書いたブロックを書き終えるのを待ち、カードに結果を尋ねる (CMD13)。
fn finish_write(device: &mut Bus) -> Result<(), SdCardError> {
    // 終わりの印の次の 1 バイトは、まだ書き込み中かどうかを表さない
    read_byte(device)?;
    let start = Instant::now();
    while read_byte(device)? != 0xff {
        if start.elapsed() > WRITE_LIMIT {
            return Err(SdCardError::TimeoutWaitNotBusy);
        }
    }
    device.write(&[0x4d, 0, 0, 0, 0, 0x0d]).map_err(|_| SdCardError::Transport)?;
    for _ in 0..10 {
        let status = read_byte(device)?;
        if status & 0x80 == 0 {
            // 2 バイト目に、書き込みの失敗が出る
            return if status == 0 && read_byte(device)? == 0 {
                Ok(())
            } else {
                Err(SdCardError::WriteError)
            };
        }
    }
    Err(SdCardError::WriteError)
}

/// カードを持つのは 1 か所だけにして、挿し直したら開き直せるようにする。
#[derive(Clone, Copy)]
pub struct Shared(&'static RefCell<Slot>);

impl umbra_fat::BlockDevice for Shared {
    type Error = SdCardError;

    fn read(&mut self, start: u32, blocks: &mut [umbra_fat::Block]) -> Result<(), SdCardError> {
        let Slot { sd, buffer, .. } = &mut *self.0.borrow_mut();
        for (at, part) in (start..).step_by(BATCH).zip(blocks.chunks_mut(BATCH)) {
            board::feed_during_io();
            let buffer = &mut buffer[..part.len()];
            stats::timed(Kind::CardRead, part.len() as u32, || sd.read(buffer, BlockIdx(at))).0?;
            for (to, from) in part.iter_mut().zip(buffer) {
                *to = from.contents;
            }
        }
        Ok(())
    }

    fn write(&mut self, start: u32, blocks: &[umbra_fat::Block]) -> Result<(), SdCardError> {
        let slot = &mut *self.0.borrow_mut();
        for (at, part) in (start..).step_by(BATCH).zip(blocks.chunks(BATCH)) {
            board::feed_during_io();
            for (to, from) in slot.buffer.iter_mut().zip(part) {
                to.contents = *from;
            }
            stats::timed(Kind::CardWrite, part.len() as u32, || slot.write(at, part.len())).0?;
        }
        Ok(())
    }
}

type FatError = umbra_fat::Error<SdCardError>;

#[derive(Debug)]
pub enum Error {
    /// 挿さっていない。
    Missing,
    Fat(FatError),
}

/// `at` に受け取った時刻から、いまの時刻を求める。
pub fn later(time: Time, at: Instant) -> Time {
    Time { unix: time.unix + at.elapsed().as_secs(), ..time }
}

/// 保管フォルダ。カードを抜いて挿し直したら、次に使うときに開き直す。
pub struct Card {
    slot: Shared,
    detect: Input<'static>,
    fat: Option<Fat<Shared>>,
    /// 開けなかった時刻と理由。
    failed: Option<(Instant, FatError)>,
    hz: u32,
    /// 受け取った時刻と、そのときのタイマー。
    time: Option<(Time, Instant)>,
}

impl Card {
    pub fn new(pins: Pins) -> Self {
        static SLOT: StaticCell<RefCell<Slot>> = StaticCell::new();
        let mut config = spi::Config::default();
        config.frequency = ACQUIRE_HZ[0];
        let spi = Spi::new_blocking(pins.spi, pins.clock, pins.mosi, pins.miso, config);
        let select = Output::new(pins.select, Level::High);
        let Ok(device) = ExclusiveDevice::new_no_delay(spi, select);
        let options = AcquireOpts { use_crc: true, acquire_retries: ACQUIRE_RETRIES };
        let slot = Slot {
            sd: SdCard::new_with_options(device, Delay, options),
            slower: 0,
            buffer: Box::new(core::array::from_fn(|_| Block::new())),
        };
        Self {
            slot: Shared(SLOT.init(RefCell::new(slot))),
            detect: Input::new(pins.detect, Pull::Up),
            fat: None,
            failed: None,
            hz: 0,
            time: None,
        }
    }

    /// 挿さっているか。抜かれていたら、開いていたものは忘れる。ときどき呼ぶ。
    pub fn is_present(&mut self) -> bool {
        let present = self.detect.is_low();
        if !present {
            // 次に挿したものは、別のカードかもしれない
            self.failed = None;
            self.slot.0.borrow_mut().slower = 0;
            if self.fat.take().is_some() {
                log!("SDカードが抜かれました");
            }
        }
        present
    }

    /// 使えるようにする。開いてあれば何もしない。
    pub fn open(&mut self) -> Result<&mut Fat<Shared>, Error> {
        if !self.is_present() {
            return Err(Error::Missing);
        }
        if self.fat.as_ref().is_some_and(Fat::needs_remount) {
            self.close_after_failure();
        }
        if self.fat.is_none() {
            if let Some((at, error)) = self.failed
                && at.elapsed() < RETRY_AFTER
            {
                return Err(Error::Fat(error));
            }
            match self.mount() {
                Ok(fat) => (self.fat, self.failed) = (Some(fat), None),
                Err(e) => {
                    self.failed = Some((Instant::now(), e));
                    return Err(Error::Fat(e));
                }
            }
        }
        let time = self.time.map(|(time, at)| later(time, at));
        let fat = self.fat.as_mut().ok_or(Error::Missing)?;
        if let Some(time) = time {
            fat.set_time(time);
        }
        Ok(fat)
    }

    fn mount(&mut self) -> Result<Fat<Shared>, FatError> {
        let start = Instant::now();
        let hz = self.slot.0.borrow_mut().acquire().map_err(umbra_fat::Error::Device)?;
        let fat = Fat::mount(self.slot).inspect_err(|e| {
            if matches!(e, umbra_fat::Error::Device(_)) {
                self.slot.0.borrow_mut().slow_down();
            }
        })?;
        log!("SDカードを開きました ({}kHz、{}ms)", hz / 1000, start.elapsed().as_millis());
        self.hz = hz;
        Ok(fat)
    }

    /// 読み書きに失敗した。次に使うときに、カードを初期化し直し、遅い速さから試す。
    fn close_after_failure(&mut self) {
        if self.fat.take().is_some() {
            self.slot.0.borrow_mut().slow_down();
        }
    }

    /// 読み書きに使っている速さ。まだ開いていなければ 0。
    pub fn hz(&self) -> u32 {
        self.hz
    }

    /// 以後の書き込みに付ける日時を合わせる。
    pub fn set_time(&mut self, time: Time) {
        self.time = Some((time, Instant::now()));
    }

    fn with<T>(
        &mut self,
        work: impl FnOnce(&mut Fat<Shared>) -> Result<T, FatError>,
    ) -> Result<T, Error> {
        let result = self.open().and_then(|fat| work(fat).map_err(Error::Fat));
        if let Err(e) = &result {
            log!("SDカード: {e:?}");
            if matches!(e, Error::Fat(umbra_fat::Error::Device(_))) {
                self.close_after_failure();
            }
        }
        result
    }
}

impl Storage for Card {
    type Error = Error;

    fn stat(&mut self, path: &str) -> Result<Option<Stat>, Error> {
        self.with(|fat| fat.stat(path))
    }

    fn list(&mut self, dir: &str, each: &mut dyn FnMut(&str, bool)) -> Result<(), Error> {
        self.with(|fat| fat.list(dir, each))
    }

    fn read(&mut self, path: &str, offset: u64, buf: &mut [u8]) -> Result<usize, Error> {
        self.with(|fat| fat.read(path, offset, buf))
    }

    fn create(&mut self, path: &str) -> Result<bool, Error> {
        self.with(|fat| fat.create(path))
    }

    fn append(&mut self, path: &str, data: &[u8]) -> Result<(), Error> {
        self.with(|fat| fat.append(path, data))
    }

    fn replace(&mut self, path: &str, data: &[&[u8]]) -> Result<(), Error> {
        self.with(|fat| fat.replace(path, data))
    }

    fn rename(&mut self, from: &str, to: &str) -> Result<bool, Error> {
        self.with(|fat| fat.rename(from, to))
    }

    fn replace_with(&mut self, from: &str, to: &str) -> Result<(), Error> {
        self.with(|fat| fat.replace_with(from, to))
    }
}
