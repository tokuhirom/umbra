//! PicoCalc の画面。

use embassy_rp::Peri;
use embassy_rp::gpio::{Level, Output};
use embassy_rp::peripherals::{PIN_10, PIN_11, PIN_13, PIN_14, PIN_15, SPI1};
use embassy_rp::spi::{self, Blocking, Error, Spi};
use embassy_time::Timer;
use umbra_hal::Display;
use umbra_picocalc::lcd::{COLUMNS, INIT, ROWS, WRITE, range, wire};

/// KotoOS が Pico 2 W で確かめた速さ。
const SPI_HZ: u32 = 37_500_000;
/// 一度に変換して送る画素数。
const CHUNK: usize = 128;

pub struct Lcd {
    spi: Spi<'static, SPI1, Blocking>,
    select: Output<'static>,
    data: Output<'static>,
    reset: Output<'static>,
}

pub struct Pins {
    pub spi: Peri<'static, SPI1>,
    pub clock: Peri<'static, PIN_10>,
    pub mosi: Peri<'static, PIN_11>,
    pub select: Peri<'static, PIN_13>,
    pub data: Peri<'static, PIN_14>,
    pub reset: Peri<'static, PIN_15>,
}

impl Lcd {
    pub fn new(pins: Pins) -> Self {
        let mut config = spi::Config::default();
        config.frequency = SPI_HZ;
        Self {
            spi: Spi::new_blocking_txonly(pins.spi, pins.clock, pins.mosi, config),
            select: Output::new(pins.select, Level::High),
            data: Output::new(pins.data, Level::High),
            reset: Output::new(pins.reset, Level::High),
        }
    }

    /// 起動し直して、表示を始める。電源を入れた直後の画面の中身は、でたらめのまま。
    pub async fn start(&mut self) -> Result<(), Error> {
        Timer::after_millis(10).await;
        self.reset.set_low();
        Timer::after_millis(10).await;
        self.reset.set_high();
        Timer::after_millis(200).await;
        for command in INIT {
            self.select.set_low();
            let sent = self.command(command.code, command.args);
            self.select.set_high();
            sent?;
            Timer::after_millis(command.wait_ms.into()).await;
        }
        Ok(())
    }

    fn command(&mut self, code: u8, args: &[u8]) -> Result<(), Error> {
        self.write(false, &[code])?;
        self.write(true, args)
    }

    fn write(&mut self, data: bool, bytes: &[u8]) -> Result<(), Error> {
        self.data.set_level(data.into());
        self.spi.blocking_write(bytes)?;
        // 送り終わる前に、データと命令の線を切り替えない
        self.spi.flush()
    }

    fn send(&mut self, x: u16, y: u16, w: u16, h: u16, pixels: &[u16]) -> Result<(), Error> {
        self.command(COLUMNS, &range(x, w))?;
        self.command(ROWS, &range(y, h))?;
        self.command(WRITE, &[])?;
        let mut bytes = [0; CHUNK * 3];
        for part in pixels.chunks(CHUNK) {
            for (to, &pixel) in bytes.as_chunks_mut::<3>().0.iter_mut().zip(part) {
                *to = wire(pixel);
            }
            self.spi.blocking_write(&bytes[..part.len() * 3])?;
        }
        self.spi.flush()
    }
}

impl Display for Lcd {
    type Error = Error;

    fn blit(&mut self, x: u16, y: u16, w: u16, h: u16, pixels: &[u16]) -> Result<(), Error> {
        if w == 0 || h == 0 {
            return Ok(());
        }
        self.select.set_low();
        let sent = self.send(x, y, w, h, pixels);
        self.select.set_high();
        sent
    }
}
