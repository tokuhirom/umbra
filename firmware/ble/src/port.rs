//! 画面と原稿を受け持つ側と、無線を受け持つ側の間のやりとり。どちらも同じスレッドで動かす。

use core::cell::{Cell, RefCell};

use embassy_sync::blocking_mutex::raw::NoopRawMutex;
use embassy_sync::channel::Channel;
use embassy_sync::signal::Signal;
use umbra_hal::BleLink;

use crate::Peer;

/// 1 回に書き込める長さの上限。長さを伸ばした LE のパケット 1 つにちょうど収まる。
pub(crate) const WRITE_LEN: usize = 244;

pub(crate) type Packet = heapless::Vec<u8, WRITE_LEN>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    /// 何もしていない。
    Idle,
    /// 相手を探してつないでいる。
    Connecting,
    /// 相手の画面と同じ数字かを、使う人に確かめてほしい。
    Confirm(u32),
    /// 送れる。1 回に書き込める長さ。
    Ready(usize),
    /// 頼まれて切っている。
    Closing,
    /// 切れた。頼まれて切ったか、できなかった理由。
    Ended(Result<(), Failure>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failure {
    NotFound,
    /// 数字が違うと言われたか、相手が断ったか、時間切れ。
    Unpaired,
    /// 相手が同期アプリではないか、版が違う。
    Incompatible,
    Lost,
    /// 無線の部品が動かない。
    Radio,
}

pub struct Port {
    phase: Cell<Phase>,
    /// 覚えている相手。ペアリングすると入れ替わる。
    peer: RefCell<Option<Peer>>,
    renewed: Cell<bool>,
    pub(crate) up: Channel<NoopRawMutex, Packet, 8>,
    pub(crate) down: Channel<NoopRawMutex, Packet, 8>,
    pub(crate) answer: Signal<NoopRawMutex, bool>,
    pub(crate) close: Signal<NoopRawMutex, ()>,
    begin: Signal<NoopRawMutex, ()>,
}

impl Default for Port {
    fn default() -> Self {
        Self::new()
    }
}

impl Port {
    pub const fn new() -> Self {
        Self {
            phase: Cell::new(Phase::Idle),
            peer: RefCell::new(None),
            renewed: Cell::new(false),
            up: Channel::new(),
            down: Channel::new(),
            answer: Signal::new(),
            close: Signal::new(),
            begin: Signal::new(),
        }
    }

    pub fn phase(&self) -> Phase {
        self.phase.get()
    }

    /// つなぎ始める。前のものが終わっていること。
    pub fn begin(&self, peer: Option<Peer>) {
        self.up.clear();
        self.down.clear();
        self.answer.reset();
        self.close.reset();
        self.renewed.set(false);
        self.peer.replace(peer);
        self.phase.set(Phase::Connecting);
        self.begin.signal(());
    }

    /// 数字が同じだったか。
    pub fn answer(&self, same: bool) {
        // 続けて尋ねないようにする
        self.phase.set(Phase::Connecting);
        self.answer.signal(same);
    }

    /// 送り残しを送ってから切る。途中なら、そこでやめる。
    pub fn close(&self) {
        self.phase.set(Phase::Closing);
        self.close.signal(());
    }

    /// 終わったことを確かめたので、次に備える。
    pub fn reset(&self) {
        self.phase.set(Phase::Idle);
    }

    /// 新しくペアリングした相手。1 回だけ返す。
    pub fn take_new_peer(&self) -> Option<Peer> {
        self.renewed.take().then(|| self.peer.borrow().clone()).flatten()
    }

    /// 無線の側で、[`Port::begin`] を待つ。
    pub async fn wait_begin(&self) {
        self.begin.wait().await;
    }

    /// 無線の側で、後始末まで済んだことを知らせる。
    pub fn end(&self, result: Result<(), Failure>) {
        self.phase.set(Phase::Ended(result));
    }

    pub(crate) fn set_phase(&self, phase: Phase) {
        self.phase.set(phase);
    }

    pub(crate) fn peer(&self) -> Option<Peer> {
        self.peer.borrow().clone()
    }

    pub(crate) fn set_peer(&self, peer: Peer) {
        self.peer.replace(Some(peer));
        self.renewed.set(true);
    }
}

/// [`Phase::Ready`] の間だけ使える。
pub struct Link<'a>(pub &'a Port);

impl BleLink for Link<'_> {
    type Error = ();

    fn max_write_len(&self) -> usize {
        match self.0.phase() {
            Phase::Ready(len) => len,
            _ => 0,
        }
    }

    fn can_write(&mut self) -> bool {
        !self.0.up.is_full()
    }

    fn write(&mut self, data: &[u8]) -> Result<(), ()> {
        self.0.up.try_send(Packet::from_slice(data).map_err(|_| ())?).map_err(|_| ())
    }

    fn poll_notification(&mut self, buf: &mut [u8]) -> Result<Option<usize>, ()> {
        let Ok(packet) = self.0.down.try_receive() else { return Ok(None) };
        buf.get_mut(..packet.len()).ok_or(())?.copy_from_slice(&packet);
        Ok(Some(packet.len()))
    }
}
