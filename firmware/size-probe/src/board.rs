//! PicoCalc の画面とキーボード。

use embassy_rp::Peri;
use embassy_rp::gpio::{Level, Output, Pin};
use embassy_rp::i2c::{self, I2c, SclPin, SdaPin};
use embassy_rp::peripherals::{I2C1, SPI1};
use embassy_rp::spi::{self, Blocking, ClkPin, MosiPin, Spi};
use umbra_hal::{Display, Key, KeyEvent, Keyboard};

pub struct Lcd {
    spi: Spi<'static, SPI1, Blocking>,
    select: Output<'static>,
    data: Output<'static>,
}

impl Lcd {
    pub fn new(
        spi: Peri<'static, SPI1>,
        clock: Peri<'static, impl ClkPin<SPI1>>,
        mosi: Peri<'static, impl MosiPin<SPI1>>,
        select: Peri<'static, impl Pin>,
        data: Peri<'static, impl Pin>,
    ) -> Self {
        let mut config = spi::Config::default();
        config.frequency = 25_000_000;
        Self {
            spi: Spi::new_blocking_txonly(spi, clock, mosi, config),
            select: Output::new(select, Level::High),
            data: Output::new(data, Level::High),
        }
    }

    fn command(&mut self, command: u8, args: &[u8]) -> Result<(), spi::Error> {
        self.data.set_low();
        self.spi.blocking_write(&[command])?;
        self.data.set_high();
        self.spi.blocking_write(args)
    }

    fn send(&mut self, x: u16, y: u16, w: u16, h: u16, pixels: &[u16]) -> Result<(), spi::Error> {
        let range = |from: u16, len: u16| {
            let ([a, b], [c, d]) = (from.to_be_bytes(), (from + len - 1).to_be_bytes());
            [a, b, c, d]
        };
        self.command(0x2a, &range(x, w))?;
        self.command(0x2b, &range(y, h))?;
        self.command(0x2c, &[])?;
        let mut bytes = [0; 128];
        for part in pixels.chunks(bytes.len() / 2) {
            for (to, pixel) in bytes.as_chunks_mut::<2>().0.iter_mut().zip(part) {
                *to = pixel.to_be_bytes();
            }
            self.spi.blocking_write(&bytes[..part.len() * 2])?;
        }
        Ok(())
    }
}

impl Display for Lcd {
    type Error = spi::Error;

    fn blit(&mut self, x: u16, y: u16, w: u16, h: u16, pixels: &[u16]) -> Result<(), spi::Error> {
        self.select.set_low();
        let sent = self.send(x, y, w, h, pixels);
        self.select.set_high();
        sent
    }
}

const KEYBOARD: u16 = 0x1f;
const FIFO: u8 = 0x09;
const PRESSED: u8 = 1;
const RELEASED: u8 = 3;
const SHIFT_LEFT: u8 = 0xa2;
const SHIFT_RIGHT: u8 = 0xa3;

pub struct KeyboardI2c {
    i2c: I2c<'static, I2C1, i2c::Blocking>,
    shift: bool,
}

impl KeyboardI2c {
    pub fn new(
        i2c: Peri<'static, I2C1>,
        clock: Peri<'static, impl SclPin<I2C1>>,
        data: Peri<'static, impl SdaPin<I2C1>>,
    ) -> Self {
        let mut config = i2c::Config::default();
        config.frequency = 10_000;
        Self { i2c: I2c::new_blocking(i2c, clock, data, config), shift: false }
    }
}

impl Keyboard for KeyboardI2c {
    type Error = i2c::Error;

    fn poll(&mut self) -> Result<Option<KeyEvent>, i2c::Error> {
        loop {
            let mut event = [0; 2];
            self.i2c.blocking_write(KEYBOARD, &[FIFO])?;
            self.i2c.blocking_read(KEYBOARD, &mut event)?;
            let [state, code] = event;
            match (state, code) {
                (0, _) => return Ok(None),
                (_, SHIFT_LEFT | SHIFT_RIGHT) => self.shift = state != RELEASED,
                (PRESSED, _) => {
                    if let Some(key) = key(code) {
                        return Ok(Some(KeyEvent { key, shift: self.shift }));
                    }
                }
                _ => {}
            }
        }
    }
}

fn key(code: u8) -> Option<Key> {
    Some(match code {
        0x08 => Key::Backspace,
        0x09 => Key::Tab,
        0x0a => Key::Enter,
        0x20..0x7f => Key::Char(code.into()),
        0x81..=0x8a => Key::F(code - 0x80),
        0xb1 => Key::Esc,
        0xb4 => Key::Left,
        0xb5 => Key::Up,
        0xb6 => Key::Down,
        0xb7 => Key::Right,
        0xd2 => Key::Home,
        0xd4 => Key::Delete,
        0xd5 => Key::End,
        _ => return None,
    })
}
