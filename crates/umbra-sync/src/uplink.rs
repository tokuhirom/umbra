use alloc::string::String;
use alloc::vec::Vec;

use umbra_hal::Storage;

use crate::WINDOW;
use crate::head::{DELETED, Head, transfer_id};
use crate::message::{Error, MIN_WRITE_LEN, Message, Reason};
use crate::sha256::{Digest, digest_file};
use crate::unsent::Unsent;

/// 返事を待つ時間 (ミリ秒)。Android の保存が遅くても、同じことを尋ね直すだけで害はない。
const TIMEOUT: u64 = 2_000;
/// 進まないまま尋ねる回数。
const MAX_TRIES: u8 = 8;
/// 送っている間に原稿が変わったとき、同じ接続で送り直す回数。
const MAX_RESTARTS: u8 = 3;

/// GATT の値は 512 バイトまでなので、これより長くは送れない。
const MAX_PAYLOAD: usize = Message::payload_len(512);

/// [`Uplink::poll`] の結果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// `out` の先頭からこの長さを送り、もう一度呼ぶ。
    Send(usize),
    /// 返事が届くか、この時刻 (ミリ秒) になるまで待つ。
    Wait(u64),
    /// 切断してよい。
    End(End),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum End {
    /// すべての原稿について、送るか、断られるかした。残りは [`Unsent::is_empty`] で分かる。
    Finished,
    NoReply,
    /// 相手の形式の版が違う。
    Incompatible,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    /// 時計を合わせる。
    Time {
        unix: u64,
        utc_offset_minutes: i16,
    },
    /// 相手が 1 件を保存した。
    Saved {
        renamed: bool,
    },
    /// 相手に消してもらった。`kept` なら、相手側で書き換えられていたので残っている。
    Deleted {
        kept: bool,
    },
    Refused(Reason),
}

#[derive(Debug)]
enum Phase {
    Greeting,
    /// 次に送る原稿を調べる。
    Choosing,
    /// 相手がどこまで持っているかを尋ねている。
    Offering,
    Sending,
    Ended(End),
}

#[derive(Debug)]
struct Transfer {
    id: u64,
    path: String,
    revision: u32,
    /// 消したことを伝えるなら `None`。
    digest: Option<Digest>,
    head: Vec<u8>,
    total: u32,
    /// 相手がここまで受け取った。
    acked: u32,
    /// 次に送る位置。
    next: u32,
    /// これまでに届いた一番先の位置。進んでいるかを見る。
    best: u32,
}

/// PicoCalc 側の 1 回の接続。つなぐたびに作る。
///
/// 切れたら捨ててよい。続きは [`Unsent`] と、相手が持っている途中までのデータから分かる。
#[derive(Debug)]
pub struct Uplink {
    phase: Phase,
    /// 調べている原稿の、一覧での位置。
    index: usize,
    transfer: Option<Transfer>,
    deadline: Option<u64>,
    tries: u8,
    restarts: u8,
    /// いまの原稿について、相手から返事があったか。
    answered: bool,
}

impl Default for Uplink {
    fn default() -> Self {
        Self::new()
    }
}

impl Uplink {
    pub fn new() -> Self {
        Self {
            phase: Phase::Greeting,
            index: 0,
            transfer: None,
            deadline: None,
            tries: 0,
            restarts: 0,
            answered: false,
        }
    }

    /// 次にすることを返す。`out` は 1 回に書き込める長さ (ATT MTU - 3) にする。
    ///
    /// カードを読み書きできなければエラーを返す。そのときは切断する。
    pub fn poll<S: Storage>(
        &mut self,
        now: u64,
        unsent: &mut Unsent,
        storage: &mut S,
        out: &mut [u8],
    ) -> Result<Step, S::Error> {
        assert!(out.len() >= MIN_WRITE_LEN, "the write length is below the BLE minimum");
        loop {
            // 書き換えられた原稿は、送りかけでも新しい内容で始め直す
            if let Some(t) = &self.transfer
                && unsent.get(self.index).is_none_or(|e| e.revision != t.revision)
            {
                self.restart();
            }
            match (&self.phase, &mut self.transfer) {
                (&Phase::Ended(end), _) => return Ok(Step::End(end)),
                (Phase::Greeting, _) => {
                    if let Some(step) = self.ask(now, Message::Hello, out) {
                        return Ok(step);
                    }
                }
                (Phase::Offering, Some(t)) => {
                    let offer = Message::Offer { id: t.id, total: t.total };
                    if let Some(step) = self.ask(now, offer, out) {
                        return Ok(step);
                    }
                }
                (Phase::Sending, Some(t)) => {
                    if t.next < t.total.min(t.acked.saturating_add(WINDOW)) {
                        let mut payload = [0; MAX_PAYLOAD];
                        let room = Message::payload_len(out.len()).min(MAX_PAYLOAD);
                        let len = room.min((t.total - t.next) as usize);
                        if !t.read(storage, &mut payload[..len])? {
                            self.restart();
                            continue;
                        }
                        let data =
                            Message::Data { id: t.id, offset: t.next, payload: &payload[..len] };
                        let len_out = encode(data, out);
                        t.next += len as u32;
                        if let Some(digest) = t.digest.filter(|_| t.next == t.total) {
                            unsent.may_arrive(storage, &t.path, digest)?;
                        }
                        self.deadline = Some(now + TIMEOUT);
                        return Ok(Step::Send(len_out));
                    }
                    match self.deadline {
                        Some(deadline) if now < deadline => return Ok(Step::Wait(deadline)),
                        _ => {
                            self.phase = Phase::Offering;
                            self.deadline = None;
                        }
                    }
                }
                (Phase::Choosing | Phase::Offering | Phase::Sending, _) => {
                    self.choose(unsent, storage)?;
                }
            }
        }
    }

    /// 届いた通知を渡す。壊れたものや、関係のないものは無視する。
    pub fn receive<S: Storage>(
        &mut self,
        now: u64,
        data: &[u8],
        unsent: &mut Unsent,
        storage: &mut S,
    ) -> Result<Option<Event>, S::Error> {
        let message = match Message::decode(data) {
            Ok(message) => message,
            Err(Error::UnsupportedVersion(_)) => {
                self.phase = Phase::Ended(End::Incompatible);
                return Ok(None);
            }
            Err(_) => return Ok(None),
        };
        if let Message::Time { unix, utc_offset_minutes } = message {
            // 遅れて届いた 2 つ目で、時計を戻さない
            if !matches!(self.phase, Phase::Greeting) {
                return Ok(None);
            }
            self.go_to(0);
            return Ok(Some(Event::Time { unix, utc_offset_minutes }));
        }
        let Some(t) = &mut self.transfer else { return Ok(None) };
        match message {
            Message::Want { id, offset } if id == t.id && offset <= t.total => {
                self.answered = true;
                match self.phase {
                    Phase::Offering => {
                        t.acked = offset;
                        t.next = offset;
                        self.phase = Phase::Sending;
                    }
                    Phase::Sending if offset > t.acked => {
                        t.acked = offset;
                        t.next = t.next.max(offset);
                    }
                    _ => return Ok(None),
                }
                self.deadline = Some(now + TIMEOUT);
                if offset > t.best {
                    t.best = offset;
                    self.tries = 0;
                }
                Ok(None)
            }
            Message::Saved { id, renamed } if id == t.id => {
                let before = unsent.len();
                unsent.delivered(storage, &t.path, t.digest, t.revision)?;
                let deleted = t.digest.is_none();
                // 送っている間に書き換えた分は、次の接続で送る
                self.go_to(self.index + usize::from(unsent.len() == before));
                Ok(Some(match deleted {
                    true => Event::Deleted { kept: renamed },
                    false => Event::Saved { renamed },
                }))
            }
            Message::Refused { id, reason } if id == t.id => {
                self.go_to(self.index + 1);
                Ok(Some(Event::Refused(reason)))
            }
            _ => Ok(None),
        }
    }

    /// 返事が来るまで、間を空けて同じことを尋ねる。諦めたら `None`。
    fn ask(&mut self, now: u64, message: Message, out: &mut [u8]) -> Option<Step> {
        match self.deadline {
            Some(deadline) if now < deadline => Some(Step::Wait(deadline)),
            _ if self.tries < MAX_TRIES => {
                self.tries += 1;
                self.deadline = Some(now + TIMEOUT);
                Some(Step::Send(encode(message, out)))
            }
            // 返事はあるのに進まないなら、その原稿だけを後回しにする
            _ if self.answered => {
                self.go_to(self.index + 1);
                None
            }
            _ => {
                self.phase = Phase::Ended(End::NoReply);
                None
            }
        }
    }

    /// `index` 番目の原稿に移る。
    fn go_to(&mut self, index: usize) {
        self.phase = Phase::Choosing;
        self.index = index;
        self.transfer = None;
        self.deadline = None;
        self.tries = 0;
        self.restarts = 0;
        self.answered = false;
    }

    fn restart(&mut self) {
        let restarts = self.restarts + 1;
        self.go_to(self.index + usize::from(restarts > MAX_RESTARTS));
        if restarts <= MAX_RESTARTS {
            self.restarts = restarts;
        }
    }

    fn choose<S: Storage>(&mut self, unsent: &mut Unsent, storage: &mut S) -> Result<(), S::Error> {
        let Some(entry) = unsent.get(self.index) else {
            self.phase = Phase::Ended(End::Finished);
            return Ok(());
        };
        let (digest, len) = match digest_file(storage, &entry.path)? {
            Some((digest, _)) if entry.settled(&digest) => {
                return unsent.remove(storage, self.index);
            }
            Some((digest, len)) => (Some(digest), len),
            None if entry.deleted && entry.may_be_there() => (None, 0),
            // 書く前に電源が落ちたか、Umbra の外でカードから消された
            None => return unsent.remove(storage, self.index),
        };
        let shown = digest.unwrap_or(DELETED);
        let head = Head { path: &entry.path, digest: shown, known: entry.known(&shown) }.encode();
        let head = head.unwrap_or_default();
        let total = u32::try_from(len + head.len() as u64).unwrap_or_default();
        if head.is_empty() || total == 0 {
            // パスが 64 KB を超えるか、本文が 4 GB を超える
            self.go_to(self.index + 1);
            return Ok(());
        }
        self.transfer = Some(Transfer {
            id: transfer_id(&head),
            path: entry.path.clone(),
            revision: entry.revision,
            digest,
            head,
            total,
            acked: 0,
            next: 0,
            best: 0,
        });
        self.phase = Phase::Offering;
        Ok(())
    }
}

impl Transfer {
    /// `next` の位置から `buf` を埋める。ファイルが短くなっていたら偽。
    fn read<S: Storage>(&self, storage: &mut S, buf: &mut [u8]) -> Result<bool, S::Error> {
        let mut at = self.next as usize;
        let mut filled = 0;
        if at < self.head.len() {
            filled = buf.len().min(self.head.len() - at);
            buf[..filled].copy_from_slice(&self.head[at..at + filled]);
            at += filled;
        }
        while filled < buf.len() {
            let n = storage.read(&self.path, (at - self.head.len()) as u64, &mut buf[filled..])?;
            if n == 0 {
                return Ok(false);
            }
            filled += n;
            at += n;
        }
        Ok(true)
    }
}

/// 長さは `poll` の始めに確かめてある。
fn encode(message: Message, out: &mut [u8]) -> usize {
    message.encode(out).expect("fits in the write length")
}
