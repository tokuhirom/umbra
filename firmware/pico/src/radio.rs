//! 無線チップ (CYW43439)。同期する間だけ電源を入れる。

use bt_hci::transport::Transport;
use bt_hci::{HostToControllerPacket, PacketKind, WriteHci};
use cyw43::bluetooth::BtDriver;
use cyw43::{A4, Aligned};
use cyw43_firmware::{CYW43_43439A0, CYW43_43439A0_BTFW, CYW43_43439A0_CLM};
use cyw43_pio::{PioSpi, RM2_CLOCK_DIVIDER};
use embassy_futures::select::{Either, select};
use embassy_rp::gpio::{Level, Output};
use embassy_rp::peripherals::{DMA_CH0, PIN_23, PIN_24, PIN_25, PIN_29, PIO0};
use embassy_rp::pio::{self, Pio};
use embassy_rp::{Peri, bind_interrupts, dma, otp};
use embassy_time::{Duration, Instant, with_timeout};
use embedded_io::ErrorKind;
use umbra_ble::{Failure, Packets, Port};

use crate::log;

bind_interrupts!(struct Irqs {
    PIO0_IRQ_0 => pio::InterruptHandler<PIO0>;
    DMA_IRQ_0 => dma::InterruptHandler<DMA_CH0>;
});

static WIFI_FIRMWARE: Aligned<A4, [u8; CYW43_43439A0.len()]> = Aligned(*CYW43_43439A0);
static BT_FIRMWARE: Aligned<A4, [u8; CYW43_43439A0_BTFW.len()]> = Aligned(*CYW43_43439A0_BTFW);
const NVRAM_BYTES: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/nvram.bin"));
static NVRAM: Aligned<A4, [u8; NVRAM_BYTES.len()]> = Aligned(*NVRAM_BYTES.as_array().unwrap());

/// 起動にかける時間の上限。ふだんは 2 秒ほど。
const START_TIMEOUT: Duration = Duration::from_secs(10);

pub(crate) struct Pins {
    pub pio: Peri<'static, PIO0>,
    pub dma: Peri<'static, DMA_CH0>,
    pub power: Peri<'static, PIN_23>,
    pub data: Peri<'static, PIN_24>,
    pub select: Peri<'static, PIN_25>,
    pub clock: Peri<'static, PIN_29>,
}

pub struct Radio {
    pio: Peri<'static, PIO0>,
    dma: Peri<'static, DMA_CH0>,
    data: Peri<'static, PIN_24>,
    select: Peri<'static, PIN_25>,
    clock: Peri<'static, PIN_29>,
    /// 使わない間も、低くしたままにして電源を切っておく。
    power: Output<'static>,
}

impl Radio {
    pub(crate) fn new(pins: Pins) -> Self {
        let Pins { pio, dma, power, data, select, clock } = pins;
        Self { pio, dma, data, select, clock, power: Output::new(power, Level::Low) }
    }

    /// 頼まれるたびに電源を入れてつなぎ、終わったら切る。
    pub async fn serve(mut self, port: &'static Port) -> ! {
        loop {
            port.wait_begin().await;
            let start = Instant::now();
            let result = self.sync(port).await;
            self.power.set_low();
            log!("同期: {result:?} 無線を使った時間{}ms", start.elapsed().as_millis());
            port.end(result);
        }
    }

    async fn sync(&mut self, port: &Port) -> Result<(), Failure> {
        let start = Instant::now();
        let mut pio = Pio::new(self.pio.reborrow(), Irqs);
        let spi = PioSpi::new(
            &mut pio.common,
            pio.sm0,
            // 既定の速さでは、Pico 2 W の無線チップと通信できないことがある
            RM2_CLOCK_DIVIDER,
            pio.irq0,
            Output::new(self.select.reborrow(), Level::High),
            self.data.reborrow(),
            self.clock.reborrow(),
            dma::Channel::new(self.dma.reborrow(), Irqs),
        );
        // 前の続きが残らないよう、毎回作り直す。20KB ほどあるが、場所はタスクの中に初めから取ってある
        let mut state = cyw43::State::new();
        let starting = cyw43::new_with_bluetooth(
            &mut state,
            &mut self.power,
            spi,
            &WIFI_FIRMWARE,
            &BT_FIRMWARE,
            &NVRAM,
        );
        let (_net, bluetooth, mut control, runner) =
            with_timeout(START_TIMEOUT, starting).await.map_err(|_| Failure::Radio)?;
        let work = async {
            with_timeout(START_TIMEOUT, control.init(CYW43_43439A0_CLM))
                .await
                .map_err(|_| Failure::Radio)?;
            log!("無線チップが起動しました ({}ms)", start.elapsed().as_millis());
            umbra_ble::run(Chip(bluetooth), own_address(), port).await
        };
        match select(runner.run(), work).await {
            Either::First(never) => never,
            Either::Second(result) => result,
        }
    }
}

#[embassy_executor::task]
pub async fn sync(radio: Radio, port: &'static Port) -> ! {
    radio.serve(port).await
}

/// この機器が使い続けるアドレス。RP2350 の番号は 1 つずつ違う。
fn own_address() -> [u8; 6] {
    let id = otp::get_chipid().unwrap_or_default().to_le_bytes();
    // 上位 2 ビットが 11 なら、変わらないアドレスになる
    [id[0], id[1], id[2], id[3], id[4], id[5] | 0xc0]
}

struct Chip<'a>(BtDriver<'a>);

impl Packets for Chip<'_> {
    async fn read(&self, buf: &mut [u8]) -> Result<usize, ErrorKind> {
        // `buf` に、種類も含めてそのまま入る。長さは返らないので、中のヘッダーから求める
        self.0.read(buf).await.map_err(|_| ErrorKind::InvalidData)?;
        let len = match buf[0] {
            2 => 5 + usize::from(u16::from_le_bytes([buf[3], buf[4]])),
            4 => 3 + usize::from(buf[2]),
            _ => return Err(ErrorKind::InvalidData),
        };
        Ok(len)
    }

    async fn write(&self, packet: &[u8]) -> Result<(), ErrorKind> {
        let written = match packet {
            [1, rest @ ..] => self.0.write(&Raw::<1>(rest)).await,
            [2, rest @ ..] => self.0.write(&Raw::<2>(rest)).await,
            _ => return Err(ErrorKind::InvalidInput),
        };
        written.map_err(|_| ErrorKind::Other)
    }
}

/// 組み立て済みのパケット。`KIND` は 1 が命令、2 がデータ。
struct Raw<'a, const KIND: u8>(&'a [u8]);

impl<const KIND: u8> HostToControllerPacket for Raw<'_, KIND> {
    const KIND: PacketKind = if KIND == 1 { PacketKind::Cmd } else { PacketKind::AclData };
}

impl<const KIND: u8> WriteHci for Raw<'_, KIND> {
    fn size(&self) -> usize {
        self.0.len()
    }

    fn write_hci<W: embedded_io::Write>(&self, mut writer: W) -> Result<(), W::Error> {
        writer.write_all(self.0)
    }

    async fn write_hci_async<W: embedded_io_async::Write>(
        &self,
        mut writer: W,
    ) -> Result<(), W::Error> {
        writer.write_all(self.0).await
    }
}
