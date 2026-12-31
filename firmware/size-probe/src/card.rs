//! SD カードの FAT32 を原稿の保管フォルダにする。
//!
//! `embedded-sdmmc` は長いファイル名を新しく作れないので、短い名前 (8.3 形式) で組んでいる。

use embassy_rp::Peri;
use embassy_rp::gpio::{Level, Output, Pin};
use embassy_rp::peripherals::SPI0;
use embassy_rp::spi::{self, Blocking, ClkPin, MisoPin, MosiPin, Spi};
use embedded_hal_bus::spi::{ExclusiveDevice, NoDelay};
use embedded_sdmmc::{
    Directory, LfnBuffer, Mode, SdCard, SdCardError, TimeSource, Timestamp, VolumeIdx,
    VolumeManager,
};
use umbra_hal::{Stat, Storage};

pub struct NoClock;

impl TimeSource for NoClock {
    fn get_timestamp(&self) -> Timestamp {
        Timestamp::from_calendar(2026, 1, 1, 0, 0, 0).unwrap()
    }
}

type Spi0 = ExclusiveDevice<Spi<'static, SPI0, Blocking>, Output<'static>, NoDelay>;
type Device = SdCard<Spi0, embassy_time::Delay>;
type Folder<'a> = Directory<'a, Device, NoClock, 4, 4, 1>;
type Error = embedded_sdmmc::Error<SdCardError>;

pub struct Card(VolumeManager<Device, NoClock>);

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

    /// `dir` を開いて `work` に渡す。`make` なら、途中のフォルダも作る。
    fn within<T>(
        &mut self,
        dir: &str,
        make: bool,
        work: impl FnOnce(&Folder) -> Result<T, Error>,
    ) -> Result<T, Error> {
        let volume = self.0.open_volume(VolumeIdx(0))?;
        let mut folder = volume.open_root_dir()?;
        for name in dir.split('/').filter(|name| !name.is_empty()) {
            if make && !folder.directory_entry_exists(name) {
                folder.make_dir_in_dir(name)?;
            }
            folder.change_dir(name)?;
        }
        work(&folder)
    }

    fn write(&mut self, path: &str, mode: Mode, data: &[&[u8]]) -> Result<(), Error> {
        let (dir, name) = split(path);
        self.within(dir, true, |folder| {
            let file = folder.open_file_in_dir(name, mode)?;
            for part in data {
                file.write(part)?;
            }
            file.close()
        })
    }
}

fn split(path: &str) -> (&str, &str) {
    path.rsplit_once('/').unwrap_or(("", path))
}

impl Storage for Card {
    type Error = Error;

    fn stat(&mut self, path: &str) -> Result<Option<Stat>, Error> {
        let (dir, name) = split(path);
        match self.within(dir, false, |folder| folder.find_directory_entry(name)) {
            Ok(entry) => {
                let time = entry.mtime;
                let parts = [
                    time.year_since_1970,
                    time.zero_indexed_month,
                    time.zero_indexed_day,
                    time.hours,
                    time.minutes,
                    time.seconds,
                ];
                let modified = parts.iter().fold(0, |sum, &part| sum << 8 | u64::from(part));
                Ok(Some(Stat { len: entry.size.into(), modified }))
            }
            Err(Error::NotFound) => Ok(None),
            Err(e) => Err(e),
        }
    }

    fn list(&mut self, dir: &str, each: &mut dyn FnMut(&str, bool)) -> Result<(), Error> {
        self.within(dir, false, |folder| {
            let mut storage = [0; 256];
            let mut buffer = LfnBuffer::new(&mut storage);
            folder.iterate_dir_lfn(&mut buffer, |entry, name| {
                if let Some(name) = name {
                    each(name, entry.attributes.is_directory());
                }
                core::ops::ControlFlow::Continue(())
            })
        })
    }

    fn read(&mut self, path: &str, offset: u64, buf: &mut [u8]) -> Result<usize, Error> {
        let (dir, name) = split(path);
        self.within(dir, false, |folder| {
            let file = folder.open_file_in_dir(name, Mode::ReadOnly)?;
            file.seek_from_start(offset as u32)?;
            file.read(buf)
        })
    }

    fn create(&mut self, path: &str) -> Result<bool, Error> {
        match self.write(path, Mode::ReadWriteCreate, &[]) {
            Ok(()) => Ok(true),
            Err(Error::FileAlreadyExists) => Ok(false),
            Err(e) => Err(e),
        }
    }

    fn append(&mut self, path: &str, data: &[u8]) -> Result<(), Error> {
        self.write(path, Mode::ReadWriteCreateOrAppend, &[data])
    }

    /// 電源が落ちたときの備えはない。名前の変更ができないクレートなので、直に上書きする。
    fn replace(&mut self, path: &str, data: &[&[u8]]) -> Result<(), Error> {
        self.write(path, Mode::ReadWriteCreateOrTruncate, data)
    }

    /// 名前の変更ができないクレートなので、写してから消す。
    fn rename(&mut self, from: &str, to: &str) -> Result<bool, Error> {
        if !self.create(to)? {
            return Ok(false);
        }
        let mut chunk = [0; 512];
        let mut offset = 0;
        loop {
            let n = self.read(from, offset, &mut chunk)?;
            if n == 0 {
                break;
            }
            self.append(to, &chunk[..n])?;
            offset += n as u64;
        }
        let (dir, name) = split(from);
        self.within(dir, false, |folder| folder.delete_entry_in_dir(name))?;
        Ok(true)
    }
}
