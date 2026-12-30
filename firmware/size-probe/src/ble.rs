//! 無線チップの起動と、BLE での送信。
//!
//! 相手 (Android) の GATT サーバーに outbox のレコードを書き込む側として組んでいる。

use alloc::string::String;
use alloc::vec;

use bt_hci::controller::ExternalController;
use cyw43::{A4, Aligned};
use cyw43_firmware::{CYW43_43439A0, CYW43_43439A0_BTFW, CYW43_43439A0_CLM};
use cyw43_pio::{PioSpi, RM2_CLOCK_DIVIDER};
use embassy_executor::Spawner;
use embassy_futures::select::select;
use embassy_rp::gpio::{Level, Output};
use embassy_rp::peripherals::{DMA_CH0, PIN_23, PIN_24, PIN_25, PIN_29, PIO0};
use embassy_rp::pio::{self, Pio};
use embassy_rp::{Peri, bind_interrupts, dma};
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::signal::Signal;
use static_cell::StaticCell;
use trouble_host::prelude::*;
use umbra_sync::{ACK_UUID, ItemId, Operation, OutboxItem, SERVICE_UUID, UPLOAD_UUID, chunks};

/// 送る本文。
pub static OUTBOX: Signal<CriticalSectionRawMutex, String> = Signal::new();
/// 送れたか。
pub static RESULT: Signal<CriticalSectionRawMutex, bool> = Signal::new();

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
            let text = OUTBOX.wait().await;
            RESULT.signal(send(&stack, &mut central, &text).await.is_ok());
        }
    })
    .await;
}

type BleError = BleHostError<cyw43::bluetooth::Error>;

async fn send<'s>(
    stack: &'s Stack<'s, Controller, DefaultPacketPool>,
    central: &mut Central<'s, Controller, DefaultPacketPool>,
    text: &str,
) -> Result<(), BleError> {
    let id = ItemId { queue: 1, seq: 1 };
    let item = OutboxItem {
        id,
        operation: Operation::Append,
        created_at: 0,
        path: "memo.md",
        body: text.as_bytes(),
    };
    let mut record = vec![0; item.encoded_len()];
    item.encode(&mut record).map_err(|_| Error::Other)?;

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
        let ack: Characteristic<[u8]> =
            client.characteristic_by_uuid(service, &uuid(ACK_UUID)).await?;
        let mut acks = client.subscribe(&ack, false).await?;
        let mut packet = [0; 244];
        for chunk in chunks(1, &record, packet.len()).map_err(|_| Error::Other)? {
            let len = chunk.encode(&mut packet).map_err(|_| Error::Other)?;
            client.write_characteristic(&upload, &packet[..len]).await?;
        }
        acks.next().await;
        Ok(())
    };
    match select(client.task(), upload).await {
        embassy_futures::select::Either::First(ended) => ended,
        embassy_futures::select::Either::Second(sent) => sent,
    }
}

fn uuid(value: u128) -> Uuid {
    Uuid::new_long(value.to_le_bytes())
}
