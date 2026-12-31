//! ファームウェアと同じ BLE スタックで、シミュレータを Android につなぐ。仮想の BLE での試験に使う。
//!
//! 使い方: umbra-ble-link <ホスト:ポート> --state <フォルダ> [--cut-after <バイト>]
//!
//! HCI (H4) を TCP で話す相手につなぐ。標準入出力の形式は crates/umbra-sim/src/link.rs にある。
//! ペアリングの数字は標準エラーに出し、同じだと答えたことにする。

use std::error::Error;
use std::fs;
use std::io::{self, ErrorKind, Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Mutex;
use std::thread;

use embassy_futures::block_on;
use embassy_futures::select::{Either, select};
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::channel::Channel;
use embassy_time::Timer;
use umbra_ble::{Link, Packets, Peer, Phase, Port, run};
use umbra_hal::BleLink;

type Queue<T> = Channel<CriticalSectionRawMutex, T, 64>;

/// 仮想の無線の部品から届いたもの。
static RECEIVED: Queue<Vec<u8>> = Channel::new();
/// umbra-sim から届いたもの。閉じられたら `None`。
static INPUT: Queue<Option<Vec<u8>>> = Channel::new();

struct Tcp(Mutex<TcpStream>);

impl Packets for Tcp {
    async fn read(&self, buf: &mut [u8]) -> Result<usize, embedded_io::ErrorKind> {
        let packet = RECEIVED.receive().await;
        // 空なら切れている
        let to = buf.get_mut(..packet.len()).filter(|to| !to.is_empty());
        to.ok_or(embedded_io::ErrorKind::BrokenPipe)?.copy_from_slice(&packet);
        Ok(packet.len())
    }

    async fn write(&self, packet: &[u8]) -> Result<(), embedded_io::ErrorKind> {
        let written = self.0.lock().expect("not poisoned").write_all(packet);
        written.map_err(|_| embedded_io::ErrorKind::BrokenPipe)
    }
}

/// H4 のパケットを 1 つ読む。
fn read_packet(from: &mut impl Read) -> io::Result<Vec<u8>> {
    let mut packet = vec![0; 1];
    from.read_exact(&mut packet)?;
    let header = match packet[0] {
        2 => 4,
        4 => 2,
        _ => return Err(ErrorKind::InvalidData.into()),
    };
    packet.resize(1 + header, 0);
    from.read_exact(&mut packet[1..])?;
    let len: usize = if header == 4 {
        u16::from_le_bytes([packet[3], packet[4]]).into()
    } else {
        packet[2].into()
    };
    packet.resize(1 + header + len, 0);
    from.read_exact(&mut packet[1 + header..])?;
    Ok(packet)
}

fn read_frame(from: &mut impl Read) -> io::Result<Vec<u8>> {
    let mut len = [0; 2];
    from.read_exact(&mut len)?;
    let mut frame = vec![0; u16::from_le_bytes(len).into()];
    from.read_exact(&mut frame)?;
    Ok(frame)
}

fn emit(frame: &[u8]) -> io::Result<()> {
    let len = u16::try_from(frame.len()).map_err(|_| ErrorKind::InvalidData)?;
    let mut out = io::stdout().lock();
    out.write_all(&len.to_le_bytes())?;
    out.write_all(frame)?;
    out.flush()
}

fn log(message: &str) {
    eprintln!("ble-link: {message}");
}

/// 相手が同じ機器だと分かるよう、最初に決めたアドレスを使い続ける。
fn own_address(state: &Path) -> io::Result<[u8; 6]> {
    let path = state.join("address");
    if !path.exists() {
        let mut address = [0; 6];
        fs::File::open("/dev/urandom")?.read_exact(&mut address)?;
        address[5] |= 0xc0;
        fs::write(&path, address)?;
    }
    fs::read(&path)?.try_into().map_err(|_| ErrorKind::InvalidData.into())
}

/// ファームウェアで `Desk` がすることを、umbra-sim との間でする。
async fn forward(port: &Port, keys: &Path, cut_after: Option<usize>) -> Result<(), Box<dyn Error>> {
    let mut link = Link(port);
    let mut buf = [0; 512];
    let (mut ready, mut sent, mut replies) = (false, 0, 0);
    loop {
        if let Some(peer) = port.take_new_peer() {
            fs::write(keys, peer.to_bytes())?;
            log("ペアリングしました");
        }
        match port.phase() {
            Phase::Confirm(number) => {
                log(&format!(
                    "ペアリングの数字は {number:06} です。スマホの画面か通知で許可してください"
                ));
                port.answer(true);
            }
            Phase::Ready(len) if !ready => {
                ready = true;
                log(&format!("つながりました (書き込みは {len} バイトまで)"));
                emit(&u16::try_from(len)?.to_le_bytes())?;
            }
            _ => {}
        }
        while let Ok(Some(len)) = link.poll_notification(&mut buf) {
            replies += 1;
            emit(&buf[..len])?;
        }
        while matches!(port.phase(), Phase::Ready(_)) && link.can_write() {
            let Some(input) = INPUT.try_receive().ok() else { break };
            match input {
                Some(frame) if cut_after.is_none_or(|limit| sent < limit) => {
                    link.write(&frame).map_err(|()| "too long to write")?;
                    sent += frame.len();
                }
                Some(_) => {
                    log(&format!("{sent} バイトで切ります"));
                    port.close();
                }
                None => {
                    log(&format!("{sent} バイト送りました (返事 {replies} 件)"));
                    port.close();
                }
            }
        }
        // つながる前にやめたとき
        if !ready && matches!(INPUT.try_receive(), Ok(None)) {
            port.close();
        }
        Timer::after_millis(5).await;
    }
}

fn main() -> ExitCode {
    match start() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            log(&e.to_string());
            ExitCode::FAILURE
        }
    }
}

fn start() -> Result<(), Box<dyn Error>> {
    let mut args = std::env::args().skip(1);
    let controller = args.next().ok_or("umbra-ble-link <host:port> --state <dir>")?;
    let (mut state, mut cut_after) = (None, None);
    while let Some(name) = args.next() {
        let value = args.next().ok_or_else(|| format!("{name} needs a value"))?;
        match name.as_str() {
            "--state" => state = Some(PathBuf::from(value)),
            "--cut-after" => cut_after = Some(value.parse()?),
            _ => return Err(format!("unknown option: {name}").into()),
        }
    }
    let state = state.ok_or("--state is required")?;
    fs::create_dir_all(&state)?;
    let keys = state.join("pairing");

    let stream = TcpStream::connect(&controller)?;
    stream.set_nodelay(true)?;
    let mut reader = stream.try_clone()?;
    thread::spawn(move || {
        while let Ok(packet) = read_packet(&mut reader) {
            block_on(RECEIVED.send(packet));
        }
        block_on(RECEIVED.send(Vec::new()));
    });
    thread::spawn(|| {
        while let Ok(frame) = read_frame(&mut io::stdin()) {
            block_on(INPUT.send(Some(frame)));
        }
        block_on(INPUT.send(None));
    });

    let port = Port::new();
    port.begin(fs::read(&keys).ok().and_then(|bytes| Peer::from_bytes(&bytes)));
    let session = run(Tcp(Mutex::new(stream)), own_address(&state)?, &port);
    block_on(async {
        match select(session, forward(&port, &keys, cut_after)).await {
            Either::First(result) => {
                // 切れる直前にペアリングできていることがある
                if let Some(peer) = port.take_new_peer() {
                    fs::write(&keys, peer.to_bytes())?;
                }
                result.map_err(|failure| format!("{failure:?}").into())
            }
            Either::Second(result) => result,
        }
    })
}
