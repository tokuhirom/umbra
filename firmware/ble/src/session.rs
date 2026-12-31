//! 1 回の同期の間の無線。探し、確かめ、運び、切る。

use core::cell::Cell;
use core::convert::Infallible;
use core::future::pending;

use bt_hci::param::{FilterDuplicates, LeAdvReportsIter};
use embassy_futures::select::{Either, Either3, select, select3};
use embassy_sync::blocking_mutex::raw::NoopRawMutex;
use embassy_sync::signal::Signal;
use embassy_time::{Duration, Instant, Timer, with_timeout};
use trouble_host::prelude::*;
use umbra_sync::{REPLY_UUID, SERVICE_UUID, UPLOAD_UUID};

use crate::packets::{Adapter, PACKET_LEN};
use crate::port::{Packet, WRITE_LEN};
use crate::{Failure, Packets, Peer, Phase, Port};

const SCAN_TIMEOUT: Duration = Duration::from_secs(15);
/// 知らない相手は、覚えている相手が近くにいないと分かるまで待ってから選ぶ。
const PREFER_KNOWN: Duration = Duration::from_secs(5);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// スマホで許可する操作を待つ。
const PAIR_TIMEOUT: Duration = Duration::from_secs(60);
/// 暗号化してから、送れるようになるまで。
const SETUP_TIMEOUT: Duration = Duration::from_secs(20);
const DISCONNECT_TIMEOUT: Duration = Duration::from_secs(2);

type Controller<T> = ExternalController<Adapter<T>, 4>;
type Pool = DefaultPacketPool;

/// つないで、[`Port::close`] を呼ばれるか、切れるまで運ぶ。
///
/// `address` は、この機器が使い続けるアドレス。上位 2 ビットは立てておく。
/// 戻った後は、無線の部品の電源を切ってよい。
pub async fn run<T: Packets>(packets: T, address: [u8; 6], port: &Port) -> Result<(), Failure> {
    const { assert!(PACKET_LEN > 1 + 4 + <Pool as PacketPool>::MTU) }
    let mut resources = HostResources::<Pool, 1, 2, 1, 2>::new();
    let controller = Controller::new(Adapter::new(packets));
    let stack = trouble_host::new(controller, &mut resources)
        .set_random_address(Address::random(address))
        .set_io_capabilities(IoCapabilities::DisplayYesNo)
        .build();
    let known = port.peer().map(|peer| peer.0);
    let finder = Finder { known: known.map(|bond| bond.identity), ..Finder::default() };
    let mut runner = stack.runner();
    match select(runner.run_with_handler(&finder), talk(&stack, &finder, port)).await {
        Either::First(_) => Err(Failure::Radio),
        Either::Second(result) => result,
    }
}

async fn talk<T: Packets>(
    stack: &Stack<'_, Controller<T>, Pool>,
    finder: &Finder,
    port: &Port,
) -> Result<(), Failure> {
    let target = match select(port.close.wait(), limited(SCAN_TIMEOUT, find(stack, finder))).await {
        Either::First(()) => return Ok(()),
        Either::Second(target) => target?,
    };
    // 相手のアドレスは変わるが、見分けるのは `Finder` でする。TrouBLE に見分ける鍵まで渡すと、探している途中で
    // 無線の部品も見分け始めて、見つけたときのアドレスではつながらなくなる
    if let Some(Peer(mut bond)) = port.peer()
        && bond.identity.match_address(&target)
    {
        bond.identity = Identity { addr: target, irk: None };
        let _ = stack.add_bond_information(bond);
    }
    loop {
        let connecting = limited(CONNECT_TIMEOUT, connect(stack, target));
        let connection = match select(port.close.wait(), connecting).await {
            Either::First(()) => return Ok(()),
            Either::Second(connection) => connection?,
        };
        let ended = match select(port.close.wait(), prepare(stack, &connection, port)).await {
            Either::First(()) => return hang_up(&connection, Ok(())).await,
            Either::Second(Ok(never)) => match never {},
            Either::Second(Err(ended)) => hang_up(&connection, ended).await,
        };
        match ended {
            Stop::Failed(failure) => return Err(failure),
            // TrouBLE 0.8 は、覚えている相手とそのままペアリングし直すと、相手のアドレスを取り違えて失敗する。
            // 忘れてから、つなぎ直す。覚えていなければ、ここには来ない
            Stop::Forgotten(identity) => {
                stack.remove_bond_information(identity).map_err(lost)?;
            }
        }
    }
}

/// 送れなくなった理由。
enum Stop {
    Failed(Failure),
    /// こちらは覚えているのに、相手がペアリングを忘れている。
    Forgotten(Identity),
}

impl From<Failure> for Stop {
    fn from(failure: Failure) -> Self {
        Self::Failed(failure)
    }
}

/// 無線の部品が命令に答えなくなっても、いつまでも待たない。
async fn limited<T>(
    expected: Duration,
    work: impl Future<Output = Result<T, Failure>>,
) -> Result<T, Failure> {
    with_timeout(expected + Duration::from_secs(5), work).await.unwrap_or(Err(Failure::Radio))
}

/// 切ったことを相手に伝え終わるまで待つ。黙って消えると、相手は数秒つながったままだと思う。
async fn hang_up<R>(connection: &Connection<'_, Pool>, result: R) -> R {
    if connection.is_connected() {
        connection.disconnect();
        let _ = with_timeout(DISCONNECT_TIMEOUT, watch(connection)).await;
    }
    result
}

const SCAN: ScanConfig<'static> = ScanConfig {
    active: true,
    filter_accept_list: &[],
    phys: PhySet::M1,
    interval: Duration::from_millis(100),
    window: Duration::from_millis(100),
    timeout: Duration::from_ticks(0),
    filter_duplicates: FilterDuplicates::Disabled,
};

async fn find<T: Packets>(
    stack: &Stack<'_, Controller<T>, Pool>,
    finder: &Finder,
) -> Result<Address, Failure> {
    let mut central = stack.central();
    let session = Scanner::new(&mut central).scan(&SCAN).await.map_err(|_| Failure::Radio)?;
    let target = finder.wait().await;
    session.stop().await;
    target.ok_or(Failure::NotFound)
}

async fn connect<'s, T: Packets>(
    stack: &'s Stack<'_, Controller<T>, Pool>,
    target: Address,
) -> Result<Connection<'s, Pool>, Failure> {
    let config = ConnectConfig {
        connect_params: RequestedConnParams {
            min_connection_interval: Duration::from_millis(15),
            max_connection_interval: Duration::from_millis(30),
            supervision_timeout: Duration::from_secs(5),
            ..Default::default()
        },
        scan_config: ScanConfig { filter_accept_list: &[target], ..SCAN },
    };
    match with_timeout(CONNECT_TIMEOUT, stack.central().connect(&config)).await {
        Ok(Ok(connection)) => Ok(connection),
        _ => Err(Failure::NotFound),
    }
}

/// つないだ後のことをする。切れるまで戻らない。
async fn prepare<'s, T: Packets>(
    stack: &Stack<'_, Controller<T>, Pool>,
    connection: &Connection<'s, Pool>,
    port: &Port,
) -> Result<Infallible, Stop> {
    with_timeout(PAIR_TIMEOUT, secure(connection, port)).await.map_err(|_| Failure::Unpaired)??;
    let too_slow = async {
        Timer::after(SETUP_TIMEOUT).await;
        if !matches!(port.phase(), Phase::Ready(_)) {
            return Err(Failure::Lost);
        }
        pending().await
    };
    let work = async {
        // 1 つのパケットに入る量を増やし、短い時間で送り終える。断られても、そのまま送れる
        let _ = connection.update_data_length(stack, 251, 2120).await;
        let client = GattClient::<_, Pool, 2>::new(stack, connection).await.map_err(lost)?;
        match select(client.task(), carry(&client, connection, port)).await {
            Either::First(_) => Err(Failure::Lost),
            Either::Second(result) => result,
        }
    };
    match select3(work, watch(connection), too_slow).await {
        Either3::Second(()) => Err(Failure::Lost.into()),
        Either3::First(result) | Either3::Third(result) => result.map_err(Stop::from),
    }
}

/// 出来事を受け取り続ける。溜まると、無線の処理が止まる。
async fn watch(connection: &Connection<'_, Pool>) {
    while !matches!(connection.next().await, ConnectionEvent::Disconnected { .. }) {}
}

fn lost<E>(_: E) -> Failure {
    Failure::Lost
}

/// 覚えている鍵で暗号化する。初めてなら、ペアリングする。
async fn secure(connection: &Connection<'_, Pool>, port: &Port) -> Result<(), Stop> {
    connection.set_bondable(true).map_err(lost)?;
    connection.request_security().map_err(lost)?;
    loop {
        let event = match select(connection.next(), port.answer.wait()).await {
            Either::First(event) => event,
            Either::Second(true) => {
                connection.pass_key_confirm().map_err(lost)?;
                continue;
            }
            Either::Second(false) => {
                let _ = connection.pass_key_cancel();
                return Err(Failure::Unpaired.into());
            }
        };
        match event {
            ConnectionEvent::PassKeyConfirm(number) => {
                port.set_phase(Phase::Confirm(number.value()))
            }
            // 前からの鍵で暗号化できたときにも届く。そのときは `bond` がない
            ConnectionEvent::PairingComplete { security_level, bond } => {
                if !security_level.authenticated() {
                    return Err(Failure::Unpaired.into());
                }
                if let Some(bond) = bond {
                    port.set_peer(Peer(bond));
                }
                return Ok(());
            }
            ConnectionEvent::BondLost => {
                return Err(Stop::Forgotten(connection.peer_identity()));
            }
            ConnectionEvent::PairingFailed(_) => return Err(Failure::Unpaired.into()),
            ConnectionEvent::Disconnected { .. } => return Err(Failure::Lost.into()),
            _ => {}
        }
    }
}

async fn carry<T: Packets>(
    client: &GattClient<'_, Controller<T>, Pool, 2>,
    connection: &Connection<'_, Pool>,
    port: &Port,
) -> Result<Infallible, Failure> {
    let missing = |e| match e {
        BleHostError::BleHost(Error::NotFound | Error::Att(_)) => Failure::Incompatible,
        _ => Failure::Lost,
    };
    let services = client.services_by_uuid(&uuid(SERVICE_UUID)).await.map_err(missing)?;
    let service = services.first().ok_or(Failure::Incompatible)?;
    let upload: Characteristic<[u8]> =
        client.characteristic_by_uuid(service, &uuid(UPLOAD_UUID)).await.map_err(missing)?;
    let reply: Characteristic<[u8]> =
        client.characteristic_by_uuid(service, &uuid(REPLY_UUID)).await.map_err(missing)?;
    let mut replies = client.subscribe(&reply, false).await.map_err(missing)?;
    port.set_phase(Phase::Ready(usize::from(connection.att_mtu() - 3).min(WRITE_LEN)));
    let send = async {
        loop {
            let packet = port.up.receive().await;
            if client.write_characteristic_without_response(&upload, &packet).await.is_err() {
                return;
            }
        }
    };
    let receive = async {
        loop {
            // 長すぎるものは、手順にないので捨てる
            if let Ok(packet) = Packet::from_slice(replies.next().await.as_ref()) {
                port.down.send(packet).await;
            }
        }
    };
    match select(send, receive).await {
        Either::First(()) => Err(Failure::Lost),
        Either::Second(never) => never,
    }
}

fn uuid(value: u128) -> Uuid {
    Uuid::new_long(value.to_le_bytes())
}

/// 同期アプリの広告を探す。
#[derive(Default)]
struct Finder {
    known: Option<Identity>,
    found: Signal<NoopRawMutex, Address>,
    /// 覚えている相手ではないもの。
    stranger: Cell<Option<Address>>,
}

impl Finder {
    async fn wait(&self) -> Option<Address> {
        let start = Instant::now();
        loop {
            // 覚えている相手がいなければ、`found` にすぐ入る
            if let Ok(address) = with_timeout(PREFER_KNOWN, self.found.wait()).await {
                return Some(address);
            }
            if self.stranger.get().is_some() || start.elapsed() >= SCAN_TIMEOUT {
                return self.stranger.get();
            }
        }
    }
}

impl EventHandler for Finder {
    fn on_adv_reports(&self, reports: LeAdvReportsIter) {
        for report in reports.flatten().filter(|report| offers_service(report.data)) {
            let address = Address::new(report.addr_kind, report.addr);
            if self.known.is_none_or(|known| known.match_address(&address)) {
                self.found.signal(address);
            } else {
                self.stranger.set(Some(address));
            }
        }
    }
}

/// 広告に、同期アプリの印があるか。
fn offers_service(mut data: &[u8]) -> bool {
    while let [len, rest @ ..] = data
        && let Some((field, rest)) = rest.split_at_checked((*len).into())
    {
        // 128 ビットの UUID の一覧 (途中までと、全部)
        if let [6 | 7, uuids @ ..] = field
            && uuids.chunks(16).any(|uuid| uuid == SERVICE_UUID.to_le_bytes())
        {
            return true;
        }
        data = rest;
    }
    false
}

#[cfg(test)]
mod tests {
    extern crate std;

    use super::*;

    #[test]
    fn finds_the_service_in_advertisements() {
        let service = SERVICE_UUID.to_le_bytes();
        let flags = [2, 1, 6];
        let listed = |kind: u8| [&flags[..], &[17, kind], &service].concat();
        assert!(offers_service(&listed(7)));
        assert!(offers_service(&listed(6)));
        // 同じ値でも、UUID の一覧でなければ違う
        assert!(!offers_service(&listed(0x21)));
        assert!(!offers_service(&listed(7)[..19]));
        assert!(!offers_service(&flags));
        assert!(!offers_service(&[0, 0, 200]));
        assert!(!offers_service(&[]));
    }
}
