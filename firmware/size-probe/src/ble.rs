//! 無線チップの起動と、BLE での送信。
//!
//! 相手 (Android) の GATT サーバーにつなぐ側として組んでいる。何を送るかはアプリが決め、ここは運ぶだけ。

use core::sync::atomic::{AtomicU8, Ordering};
use core::time::Duration;

use bt_hci::controller::ExternalController;
use cyw43::{A4, Aligned};
use cyw43_firmware::{CYW43_43439A0, CYW43_43439A0_BTFW, CYW43_43439A0_CLM};
use cyw43_pio::{PioSpi, RM2_CLOCK_DIVIDER};
use embassy_executor::Spawner;
use embassy_futures::select::{Either, select};
use embassy_rp::gpio::{Level, Output};
use embassy_rp::peripherals::{DMA_CH0, PIN_23, PIN_24, PIN_25, PIN_29, PIO0};
use embassy_rp::pio::{self, Pio};
use embassy_rp::{Peri, bind_interrupts, dma};
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::channel::Channel;
use embassy_sync::signal::Signal;
use static_cell::StaticCell;
use trouble_host::prelude::*;
use umbra_app::Desk;
use umbra_hal::{BleLink, Storage};
use umbra_ime::Converter;
use umbra_sync::{REPLY_UUID, SERVICE_UUID, UPLOAD_UUID};

/// 1 回に書き込む長さ。
const WRITE_LEN: usize = 244;

type Packet = heapless::Vec<u8, WRITE_LEN>;

/// 相手に書き込むものと、相手から届いた通知。
static UP: Channel<CriticalSectionRawMutex, Packet, 8> = Channel::new();
static DOWN: Channel<CriticalSectionRawMutex, Packet, 4> = Channel::new();
/// 真でつなぎ、偽で切る。
static CONNECT: Signal<CriticalSectionRawMutex, bool> = Signal::new();
static STATE: AtomicU8 = AtomicU8::new(IDLE);
const IDLE: u8 = 0;
const CONNECTING: u8 = 1;
const CONNECTED: u8 = 2;
const LOST: u8 = 3;

struct Link;

impl BleLink for Link {
    type Error = ();

    fn max_write_len(&self) -> usize {
        WRITE_LEN
    }

    fn can_write(&mut self) -> bool {
        !UP.is_full()
    }

    fn write(&mut self, data: &[u8]) -> Result<(), ()> {
        UP.try_send(Packet::from_slice(data).map_err(|_| ())?).map_err(|_| ())
    }

    fn poll_notification(&mut self, buf: &mut [u8]) -> Result<Option<usize>, ()> {
        let Ok(packet) = DOWN.try_receive() else { return Ok(None) };
        buf.get_mut(..packet.len()).ok_or(())?.copy_from_slice(&packet);
        Ok(Some(packet.len()))
    }
}

/// アプリの望みに合わせて、つなぐ、送る、切る、のうちいまできることをする。
pub fn drive<C: Converter, S: Storage>(desk: &mut Desk<C, S>, now: Duration) {
    match (desk.wants_link(), STATE.load(Ordering::Acquire)) {
        (true, IDLE) => {
            STATE.store(CONNECTING, Ordering::Release);
            CONNECT.signal(true);
        }
        (true, CONNECTED) => desk.pump(now, &mut Link),
        (true, LOST) => {
            STATE.store(IDLE, Ordering::Release);
            desk.link_lost();
        }
        (false, CONNECTED) => CONNECT.signal(false),
        (false, LOST) => STATE.store(IDLE, Ordering::Release),
        _ => {}
    }
}

bind_interrupts!(struct Irqs {
    PIO0_IRQ_0 => pio::InterruptHandler<PIO0>;
    DMA_IRQ_0 => dma::InterruptHandler<DMA_CH0>;
    #[cfg(feature = "secure")]
    TRNG_IRQ => embassy_rp::trng::InterruptHandler<embassy_rp::peripherals::TRNG>;
});

static WIFI_FIRMWARE: Aligned<A4, [u8; CYW43_43439A0.len()]> = Aligned(*CYW43_43439A0);
static BT_FIRMWARE: Aligned<A4, [u8; CYW43_43439A0_BTFW.len()]> = Aligned(*CYW43_43439A0_BTFW);
/// ボードごとの設定値。クレートに入っていないので、同じくらいの大きさの空の値で代える。
static NVRAM: Aligned<A4, [u8; 744]> = Aligned([1; 744]);

type Spi = PioSpi<'static, PIO0, 0>;
type Controller = ExternalController<cyw43::bluetooth::BtDriver<'static>, 10>;

pub struct Radio {
    pub pio: Peri<'static, PIO0>,
    pub tx: Peri<'static, DMA_CH0>,
    pub power: Peri<'static, PIN_23>,
    pub data: Peri<'static, PIN_24>,
    pub select: Peri<'static, PIN_25>,
    pub clock: Peri<'static, PIN_29>,
    #[cfg(feature = "secure")]
    pub trng: Peri<'static, embassy_rp::peripherals::TRNG>,
}

#[embassy_executor::task]
async fn radio_task(runner: cyw43::Runner<'static, cyw43::SpiBus<Output<'static>, Spi>>) -> ! {
    runner.run().await
}

#[embassy_executor::task]
pub async fn sync_task(spawner: Spawner, radio: Radio) {
    let mut pio = Pio::new(radio.pio, Irqs);
    let spi = PioSpi::new(
        &mut pio.common,
        pio.sm0,
        RM2_CLOCK_DIVIDER,
        pio.irq0,
        Output::new(radio.select, Level::High),
        radio.data,
        radio.clock,
        dma::Channel::new(radio.tx, Irqs),
    );
    static CYW43: StaticCell<cyw43::State> = StaticCell::new();
    let (_net, bluetooth, mut control, runner) = cyw43::new_with_bluetooth(
        CYW43.init_with(cyw43::State::new),
        Output::new(radio.power, Level::Low),
        spi,
        &WIFI_FIRMWARE,
        &BT_FIRMWARE,
        &NVRAM,
    )
    .await;
    spawner.spawn(radio_task(runner).unwrap());
    control.init(CYW43_43439A0_CLM).await;

    let controller = Controller::new(bluetooth);
    static RESOURCES: StaticCell<HostResources<DefaultPacketPool, 1, 2>> = StaticCell::new();
    let stack = trouble_host::new(controller, RESOURCES.init_with(HostResources::new))
        .set_random_address(Address::random([0xff, 0x8f, 0x1b, 0x05, 0xe4, 0xff]));
    #[cfg(feature = "secure")]
    let stack = stack.set_random_generator_seed(&mut embassy_rp::trng::Trng::new(
        radio.trng,
        Irqs,
        Default::default(),
    ));
    let Host { mut central, mut runner, .. } = stack.build();

    select(runner.run(), async {
        loop {
            while !CONNECT.wait().await {}
            UP.clear();
            DOWN.clear();
            let stop = async { while CONNECT.wait().await {} };
            select(carry(&stack, &mut central), stop).await;
            STATE.store(LOST, Ordering::Release);
        }
    })
    .await;
}

type BleError = BleHostError<cyw43::bluetooth::Error>;

/// つないで、切れるまで運ぶ。
async fn carry<'s>(
    stack: &'s Stack<'s, Controller, DefaultPacketPool>,
    central: &mut Central<'s, Controller, DefaultPacketPool>,
) -> Result<(), BleError> {
    let target = Address::random([0xff, 0x8f, 0x1a, 0x05, 0xe4, 0xff]);
    let config = ConnectConfig {
        connect_params: Default::default(),
        scan_config: ScanConfig {
            filter_accept_list: &[(target.kind, &target.addr)],
            ..Default::default()
        },
    };
    let connection = central.connect(&config).await?;
    #[cfg(feature = "secure")]
    {
        connection.set_bondable(true)?;
        connection.request_security()?;
        loop {
            match connection.next().await {
                ConnectionEvent::PairingComplete { .. } => break,
                ConnectionEvent::PairingFailed(e) => return Err(e.into()),
                ConnectionEvent::Disconnected { .. } => return Err(Error::Disconnected.into()),
                _ => {}
            }
        }
    }

    let client = GattClient::<_, DefaultPacketPool, 4>::new(stack, &connection).await?;
    let upload = async {
        let services = client.services_by_uuid(&uuid(SERVICE_UUID)).await?;
        let service = services.first().ok_or(Error::NotFound)?;
        let upload: Characteristic<[u8]> =
            client.characteristic_by_uuid(service, &uuid(UPLOAD_UUID)).await?;
        let reply: Characteristic<[u8]> =
            client.characteristic_by_uuid(service, &uuid(REPLY_UUID)).await?;
        let mut replies = client.subscribe(&reply, false).await?;
        STATE.store(CONNECTED, Ordering::Release);
        loop {
            match select(UP.receive(), replies.next()).await {
                Either::First(packet) => {
                    client.write_characteristic_without_response(&upload, &packet).await?;
                }
                Either::Second(value) => {
                    if let Ok(packet) = Packet::from_slice(value.as_ref()) {
                        DOWN.send(packet).await;
                    }
                }
            }
        }
    };
    match select(client.task(), upload).await {
        Either::First(ended) => ended,
        Either::Second(sent) => sent,
    }
}

fn uuid(value: u128) -> Uuid {
    Uuid::new_long(value.to_le_bytes())
}
