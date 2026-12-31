//! SD カードと、その上の保管フォルダ。

use alloc::boxed::Box;
use core::cell::RefCell;

use embassy_rp::Peri;
use embassy_rp::gpio::{Input, Level, Output, Pull};
use embassy_rp::peripherals::{PIN_16, PIN_17, PIN_18, PIN_19, PIN_22, SPI0};
use embassy_rp::spi::{self, Blocking, Spi};
use embassy_time::{Delay, Duration, block_for};
use embedded_hal::spi::SpiBus;
use embedded_hal_bus::spi::{ExclusiveDevice, NoDelay};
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
        for hz in TRANSFER_HZ {
            self.set_speed(hz);
            // 誤りの検査が付いた 512 バイトを読めれば、その速さで使える
            result = self.sd.read(&mut self.buffer[..1], BlockIdx(0)).map(|()| hz);
            if result.is_ok() {
                break;
            }
        }
        result
    }
}

/// カードを持つのは 1 か所だけにして、挿し直したら開き直せるようにする。
#[derive(Clone, Copy)]
pub struct Shared(&'static RefCell<Slot>);

impl umbra_fat::BlockDevice for Shared {
    type Error = SdCardError;

    fn read(&mut self, start: u32, blocks: &mut [umbra_fat::Block]) -> Result<(), SdCardError> {
        let Slot { sd, buffer } = &mut *self.0.borrow_mut();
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
        let Slot { sd, buffer } = &mut *self.0.borrow_mut();
        for (at, part) in (start..).step_by(BATCH).zip(blocks.chunks(BATCH)) {
            board::feed_during_io();
            let buffer = &mut buffer[..part.len()];
            for (to, from) in buffer.iter_mut().zip(part) {
                to.contents = *from;
            }
            stats::timed(Kind::CardWrite, part.len() as u32, || sd.write(buffer, BlockIdx(at))).0?;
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

/// 保管フォルダ。カードを抜いて挿し直したら、次に使うときに開き直す。
pub struct Card {
    slot: Shared,
    detect: Input<'static>,
    fat: Option<Fat<Shared>>,
    time: Option<Time>,
}

impl Card {
    pub fn new(pins: Pins) -> Self {
        static SLOT: StaticCell<RefCell<Slot>> = StaticCell::new();
        let mut config = spi::Config::default();
        config.frequency = ACQUIRE_HZ[0];
        let spi = Spi::new_blocking(pins.spi, pins.clock, pins.mosi, pins.miso, config);
        let select = Output::new(pins.select, Level::High);
        let Ok(device) = ExclusiveDevice::new_no_delay(spi, select);
        let slot = Slot {
            sd: SdCard::new(device, Delay),
            buffer: Box::new(core::array::from_fn(|_| Block::new())),
        };
        Self {
            slot: Shared(SLOT.init(RefCell::new(slot))),
            detect: Input::new(pins.detect, Pull::Up),
            fat: None,
            time: None,
        }
    }

    /// 挿さっているか。抜かれていたら、開いていたものは忘れる。ときどき呼ぶ。
    pub fn is_present(&mut self) -> bool {
        let present = self.detect.is_low();
        if !present && self.fat.take().is_some() {
            log!("SDカードが抜かれました");
        }
        present
    }

    /// 使えるようにする。開いてあれば何もしない。
    pub fn open(&mut self) -> Result<&mut Fat<Shared>, Error> {
        if !self.is_present() {
            return Err(Error::Missing);
        }
        if self.fat.is_none() {
            let hz = self.slot.0.borrow_mut().acquire();
            let hz = hz.map_err(|e| Error::Fat(umbra_fat::Error::Device(e)))?;
            let mut fat = Fat::mount(self.slot).map_err(Error::Fat)?;
            log!("SDカードを開きました ({}kHz)", hz / 1000);
            if let Some(time) = self.time {
                fat.set_time(time);
            }
            self.fat = Some(fat);
        }
        self.fat.as_mut().ok_or(Error::Missing)
    }

    /// 以後の書き込みに付ける日時。
    pub fn set_time(&mut self, time: Time) {
        self.time = Some(time);
        if let Some(fat) = &mut self.fat {
            fat.set_time(time);
        }
    }

    fn with<T>(
        &mut self,
        work: impl FnOnce(&mut Fat<Shared>) -> Result<T, FatError>,
    ) -> Result<T, Error> {
        let result = self.open().and_then(|fat| work(fat).map_err(Error::Fat));
        if let Err(e) = &result {
            log!("SDカード: {e:?}");
            if matches!(e, Error::Fat(umbra_fat::Error::Device(_))) {
                // 次に使うときに、カードを初期化し直す
                self.fat = None;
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
}
