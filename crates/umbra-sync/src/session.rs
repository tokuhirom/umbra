use umbra_hal::Storage;

use alloc::string::String;

use crate::card::Card;
use crate::downlink::Downlink;
use crate::message::Reason;
use crate::unsent::Unsent;
use crate::uplink::Uplink;

/// 送ってから受け取るまでを繰り返す回数の上限。
const MAX_ROUNDS: u8 = 3;

/// [`Session::poll`] の結果。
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
    /// 相手が、保存先のフォルダを読めない。
    Unreadable,
}

#[derive(Debug, Clone, PartialEq, Eq)]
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
    /// 相手の内容を、カードのこのファイルに書いた。
    Received(String),
    /// 相手で消されていたので、カードのこのファイルをゴミ箱に移した。
    Removed(String),
}

/// PicoCalc 側の 1 回の接続。つなぐたびに作り、切れたら捨てる。
///
/// 未送信のものを送り終えてから、相手側で変わったものを受け取る。両側で変わっていた原稿は、送ったときに
/// 相手側で別の名前になり、元の名前のものと一緒に戻ってくる。
#[derive(Debug, Default)]
pub struct Session {
    card: Option<Card>,
    up: Option<Uplink>,
    down: Option<Downlink>,
    rounds: u8,
    /// 時刻を受け取った。
    introduced: bool,
}

impl Session {
    pub fn new() -> Self {
        Self::default()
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
        loop {
            if let Some(down) = &mut self.down {
                let step = down.poll(now, out);
                if step != Step::End(End::Finished) || !down.again || self.rounds >= MAX_ROUNDS {
                    return Ok(step);
                }
                // 食い違いがあったので、カードのほうを送り、相手側で両方を残してもらう
                self.rounds += 1;
                self.down = None;
                if let Some(up) = &mut self.up {
                    up.again();
                }
            }
            let up = match &mut self.up {
                Some(up) => up,
                None => {
                    self.card = Card::load(storage)?;
                    if let Some(card) = &mut self.card {
                        card.announce(storage, unsent)?;
                    }
                    self.up.insert(Uplink::new(self.card.as_ref().map_or(0, |card| card.id)))
                }
            };
            let step = up.poll(now, unsent, storage, out)?;
            let (Step::End(End::Finished), Some(card)) = (step, &mut self.card) else {
                return Ok(step);
            };
            if card.announce(storage, unsent)? {
                up.again();
            } else {
                self.down = Some(Downlink::new(card.id));
            }
        }
    }

    /// 届いた通知を渡す。壊れたものや、関係のないものは無視する。
    ///
    /// `editing` は、保存していない変更があるファイル。その間は、カードにある内容も書き換えない。
    pub fn receive<S: Storage>(
        &mut self,
        now: u64,
        data: &[u8],
        unsent: &mut Unsent,
        storage: &mut S,
        editing: Option<&str>,
    ) -> Result<Option<Event>, S::Error> {
        if let Some(down) = &mut self.down {
            return down.receive(now, data, unsent, storage, editing);
        }
        let Some(up) = &mut self.up else { return Ok(None) };
        let event = up.receive(now, data, unsent, storage)?;
        if let Some(Event::Time { unix, .. }) = event {
            if self.card.is_none() {
                // 付けたばかりの番号を知らせるために、あいさつし直す
                let mut card = Card::create(storage, unix)?;
                card.announce(storage, unsent)?;
                self.up = Some(Uplink::new(card.id));
                self.card = Some(card);
            } else if self.introduced {
                return Ok(None);
            }
            self.introduced = true;
        }
        Ok(event)
    }
}
