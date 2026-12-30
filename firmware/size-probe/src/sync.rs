//! 同期の手順 (`umbra-sync`) を、無線とカードにつなぐ。

use embassy_time::Instant;
use umbra_hal::Storage;
use umbra_sync::{End, Step, Unsent, Uplink};

use crate::ble::{CONNECT, CONNECTED, DISCONNECT, MAX_WRITE, Packet, REPLIES, UPLOADS};

pub struct Sync {
    unsent: Unsent,
    uplink: Option<Uplink>,
}

impl Sync {
    pub fn new(storage: &mut impl Storage) -> Self {
        Self { unsent: Unsent::load(storage).unwrap_or_default(), uplink: None }
    }

    /// 本物では、原稿を保存する直前に `mark` を呼ぶ。
    pub fn start(&mut self, storage: &mut impl Storage, path: &str) {
        let _ = self.unsent.mark(storage, path);
        CONNECT.signal(());
    }

    /// 届いたものを処理し、送れるだけ送る。終わったら、全部送れたかを返す。
    pub fn step<S: Storage>(&mut self, storage: &mut S) -> Option<bool> {
        match CONNECTED.try_take() {
            Some(true) => self.uplink = Some(Uplink::new()),
            Some(false) => {
                self.uplink = None;
                return Some(self.unsent.is_empty());
            }
            None => {}
        }
        let uplink = self.uplink.as_mut()?;
        let now = Instant::now().as_millis();
        let result = (|| {
            while let Ok(reply) = REPLIES.try_receive() {
                let event =
                    uplink.receive(now, &reply.data[..reply.len], &mut self.unsent, storage)?;
                // 時計はまだないので、受け取った時刻が捨てられないようにだけする
                core::hint::black_box(event);
            }
            while !UPLOADS.is_full() {
                let mut packet = Packet { data: [0; MAX_WRITE], len: 0 };
                match uplink.poll(now, &mut self.unsent, storage, &mut packet.data)? {
                    Step::Send(len) => {
                        packet.len = len;
                        let _ = UPLOADS.try_send(packet);
                    }
                    Step::Wait(_) => break,
                    Step::End(end) => return Ok(Some(end)),
                }
            }
            Ok::<Option<End>, S::Error>(None)
        })();
        if !matches!(result, Ok(None)) {
            self.uplink = None;
            DISCONNECT.signal(());
        }
        None
    }
}
