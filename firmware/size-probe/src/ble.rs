//! 無線チップの起動と、BLE での送信。
//!
//! 相手 (Android) の GATT サーバーに書き込む側として組んでいる。送る内容はアプリの側で `umbra-sync` が決め、
//! ここは運ぶだけにする。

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
use umbra_sync::{REPLY_UUID, SERVICE_UUID, UPLOAD_UUID};

/// 1 回に書き込む長さ。MTU 247 で送れる最大。
pub const MAX_WRITE: usize = 244;
type Mutex = CriticalSectionRawMutex;

pub struct Packet {
    pub data: [u8; MAX_WRITE],
    pub len: usize,
}

/// 接続を始める。
pub static CONNECT: Signal<Mutex, ()> = Signal::new();
/// 送り終えたので切断する。
pub static DISCONNECT: Signal<Mutex, ()> = Signal::new();
/// つながったら真、切れたか、つながらなければ偽。
pub static CONNECTED: Signal<Mutex, bool> = Signal::new();
pub static UPLOADS: Channel<Mutex, Packet, 2> = Channel::new();
pub static REPLIES: Channel<Mutex, Packet, 2> = Channel::new();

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
    static STATE: StaticCell<cyw43::State> = StaticCell::new();
    let (_net, bluetooth, mut control, runner) = cyw43::new_with_bluetooth(
        STATE.init_with(cyw43::State::new),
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
            CONNECT.wait().await;
            DISCONNECT.reset();
            UPLOADS.clear();
            REPLIES.clear();
            let _ = carry(&stack, &mut central).await;
            CONNECTED.signal(false);
        }
    })
    .await;
}

type BleError = BleHostError<cyw43::bluetooth::Error>;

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
    let carry = async {
        let services = client.services_by_uuid(&uuid(SERVICE_UUID)).await?;
        let service = services.first().ok_or(Error::NotFound)?;
        let upload: Characteristic<[u8]> =
            client.characteristic_by_uuid(service, &uuid(UPLOAD_UUID)).await?;
        let reply: Characteristic<[u8]> =
            client.characteristic_by_uuid(service, &uuid(REPLY_UUID)).await?;
        let mut replies = client.subscribe(&reply, false).await?;
        CONNECTED.signal(true);
        let send = async {
            let error: BleError = loop {
                let packet = UPLOADS.receive().await;
                let data = &packet.data[..packet.len];
                if let Err(e) = client.write_characteristic_without_response(&upload, data).await {
                    break e;
                }
            };
            Err::<(), _>(error)
        };
        let receive = async {
            loop {
                let reply = replies.next().await;
                let len = reply.as_ref().len().min(MAX_WRITE);
                let mut packet = Packet { data: [0; MAX_WRITE], len };
                packet.data[..len].copy_from_slice(&reply.as_ref()[..len]);
                REPLIES.send(packet).await;
            }
        };
        match select(select(send, receive), DISCONNECT.wait()).await {
            Either::First(Either::First(failed)) => failed,
            Either::First(Either::Second(never)) => never,
            Either::Second(()) => Ok(()),
        }
    };
    match select(client.task(), carry).await {
        Either::First(ended) => ended,
        Either::Second(sent) => sent,
    }
}

fn uuid(value: u128) -> Uuid {
    Uuid::new_long(value.to_le_bytes())
}
