//! SD カードの FAT32 のファイル。

use alloc::string::String;
use alloc::vec;

use embassy_rp::Peri;
use embassy_rp::gpio::{Level, Output, Pin};
use embassy_rp::peripherals::SPI0;
use embassy_rp::spi::{self, Blocking, ClkPin, MisoPin, MosiPin, Spi};
use embedded_hal_bus::spi::{ExclusiveDevice, NoDelay};
use embedded_sdmmc::{
    Error, Mode, SdCard, SdCardError, TimeSource, Timestamp, VolumeIdx, VolumeManager,
};

struct NoClock;

impl TimeSource for NoClock {
    fn get_timestamp(&self) -> Timestamp {
        Timestamp::from_calendar(2026, 1, 1, 0, 0, 0).unwrap()
    }
}

type Device = ExclusiveDevice<Spi<'static, SPI0, Blocking>, Output<'static>, NoDelay>;

pub struct Card(VolumeManager<SdCard<Device, embassy_time::Delay>, NoClock>);

const FILE: &str = "MEMO.MD";

impl Card {
    pub fn new(
        spi: Peri<'static, SPI0>,
        clock: Peri<'static, impl ClkPin<SPI0>>,
        mosi: Peri<'static, impl MosiPin<SPI0>>,
        miso: Peri<'static, impl MisoPin<SPI0>>,
        select: Peri<'static, impl Pin>,
    ) -> Self {
        let mut config = spi::Config::default();
        config.frequency = 400_000;
        let spi = Spi::new_blocking(spi, clock, mosi, miso, config);
        let select = Output::new(select, Level::High);
        let device = ExclusiveDevice::new_no_delay(spi, select).unwrap();
        Self(VolumeManager::new(SdCard::new(device, embassy_time::Delay), NoClock))
    }

    pub fn read(&mut self) -> Result<String, Error<SdCardError>> {
        let volume = self.0.open_volume(VolumeIdx(0))?;
        let root = volume.open_root_dir()?;
        let file = root.open_file_in_dir(FILE, Mode::ReadOnly)?;
        let mut bytes = vec![0; file.length() as usize];
        let len = file.read(&mut bytes)?;
        bytes.truncate(len);
        Ok(String::from_utf8(bytes).unwrap_or_default())
    }

    pub fn write(&mut self, text: &[u8]) -> Result<(), Error<SdCardError>> {
        let volume = self.0.open_volume(VolumeIdx(0))?;
        let root = volume.open_root_dir()?;
        let file = root.open_file_in_dir(FILE, Mode::ReadWriteCreateOrTruncate)?;
        file.write(text)?;
        file.close()
    }
}
