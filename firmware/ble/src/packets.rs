//! バイト列の HCI パケットを、TrouBLE が求める形に合わせる。

use core::convert::Infallible;

use bt_hci_transport::{PacketKind, PacketToController, PacketToHost, ReadHciError, Transport};
use embassy_sync::blocking_mutex::raw::NoopRawMutex;
use embassy_sync::mutex::Mutex;
use embedded_io::{ErrorKind, ErrorType};

/// 種類 (1)、ACL のヘッダー (4)、データ (最大 255)。
pub(crate) const PACKET_LEN: usize = 260;

/// HCI のパケットを読み書きする部品。どちらも 1 バイト目は種類 (H4 と同じ)。
///
/// 同時に呼ばれるのは、読むほうと書くほうが 1 つずつまで。
#[allow(async_fn_in_trait)] // 1 つのスレッドの中だけで使う
pub trait Packets {
    /// 1 つ読み、長さを返す。`buf` は 260 バイト。
    async fn read(&self, buf: &mut [u8]) -> Result<usize, ErrorKind>;
    async fn write(&self, packet: &[u8]) -> Result<(), ErrorKind>;
}

pub(crate) struct Adapter<T> {
    packets: T,
    /// 命令とデータは別々のところから書かれる。cyw43 は、重なるとパニックする。
    writing: Mutex<NoopRawMutex, ()>,
}

impl<T> Adapter<T> {
    pub fn new(packets: T) -> Self {
        Self { packets, writing: Mutex::new(()) }
    }
}

#[derive(Debug)]
pub struct RadioError(ErrorKind);

impl core::fmt::Display for RadioError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "{self:?}")
    }
}

impl core::error::Error for RadioError {}

impl embedded_io::Error for RadioError {
    fn kind(&self) -> ErrorKind {
        self.0
    }
}

impl From<ReadHciError<Infallible>> for RadioError {
    fn from(_: ReadHciError<Infallible>) -> Self {
        Self(ErrorKind::InvalidData)
    }
}

impl<T> ErrorType for Adapter<T> {
    type Error = RadioError;
}

impl<T: Packets> Transport for Adapter<T> {
    async fn read<'a, P: PacketToHost<'a>>(&self, rx: &'a mut [u8]) -> Result<P, RadioError> {
        let mut buf = [0; PACKET_LEN];
        let len = self.packets.read(&mut buf).await.map_err(RadioError)?;
        let mut packet = buf.get(..len).ok_or(RadioError(ErrorKind::InvalidData))?;
        let invalid = |_| RadioError(ErrorKind::InvalidData);
        let kind = PacketKind::read(&mut packet).map_err(invalid)?;
        P::read_hci(kind, &mut packet, rx).map_err(invalid)
    }

    async fn write<P: PacketToController>(&self, tx: &P) -> Result<(), RadioError> {
        let mut buf = [0; PACKET_LEN];
        buf[0] = P::KIND as u8;
        let len = 1 + tx.size();
        let to = buf.get_mut(1..len).ok_or(RadioError(ErrorKind::OutOfMemory))?;
        tx.write_hci(to).map_err(|_| RadioError(ErrorKind::OutOfMemory))?;
        let _writing = self.writing.lock().await;
        self.packets.write(&buf[..len]).await.map_err(RadioError)
    }
}
