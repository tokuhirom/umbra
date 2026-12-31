use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use umbra_hal::{Stat, Storage};

use crate::head::{DELETED, Head, MAX_BODY, is_receivable, is_same_name, transfer_id};
use crate::message::{MIN_WRITE_LEN, Message};
use crate::session::{End, Event, Step};
use crate::sha256::{Digest, digest_file};
use crate::unsent::Unsent;
use crate::uplink::{MAX_PAYLOAD, MAX_TRIES, TIMEOUT, encode};

/// 受け取っている途中の本文。全部そろってから、原稿と入れ替える。
const INCOMING: &str = ".umbra/incoming";
const TRASH: &str = ".trash";
/// カードに一度に書く長さ。
const CHUNK: usize = 4096;
/// 返事を待たずに求めてよい数。BLE の部品が溜められる通知の数に合わせる。
const MAX_FETCHES: u32 = 4;
/// 本文より前の部分の上限。
const MAX_HEAD: usize = 1024;

#[derive(Debug)]
enum Phase {
    /// 次に受け取るものを尋ねている。
    Asking,
    Fetching(Download),
    /// 受け取りを終えたことを伝えている。
    Telling {
        id: u64,
        stored: bool,
    },
    Ended(End),
}

#[derive(Debug)]
struct Download {
    id: u64,
    total: u32,
    /// ここまで届いた。
    next: u32,
    /// ここまで求めた。
    asked: u32,
    /// 1 回に求める長さ。最初に求めるまでは 0。
    step: u32,
    /// 本文より前の部分。読めるまで溜める。
    head: Vec<u8>,
    target: Option<Target>,
    /// カードにまだ書いていない本文。
    pending: Vec<u8>,
}

/// 書き換えるファイル。
#[derive(Debug)]
struct Target {
    path: String,
    digest: Digest,
    /// 書き換えてよいと確かめたときの状態。
    stat: Option<Stat>,
}

/// 本文より前の部分を読んで決めたこと。
enum Decision {
    Fetch(Target),
    /// 本文は要らない。
    Done {
        stored: bool,
        event: Option<Event>,
    },
}

/// 相手側で変わったものを受け取る。
#[derive(Debug)]
pub(crate) struct Downlink {
    card: u64,
    phase: Phase,
    /// 相手に、調べ直すところから始めてもらう。
    restart: bool,
    deadline: Option<u64>,
    tries: u8,
    /// カードにしかない内容を、一覧に加えた。もう一度送るところから始めると、両方が残る。
    pub again: bool,
}

impl Downlink {
    pub fn new(card: u64) -> Self {
        Self { card, phase: Phase::Asking, restart: true, deadline: None, tries: 0, again: false }
    }

    pub fn poll(&mut self, now: u64, out: &mut [u8]) -> Step {
        assert!(out.len() >= MIN_WRITE_LEN, "the write length is below the BLE minimum");
        let waiting = self.deadline.is_some_and(|deadline| now < deadline);
        let message = match &mut self.phase {
            Phase::Ended(end) => return Step::End(*end),
            Phase::Asking => Message::Next { card: self.card, restart: self.restart },
            Phase::Telling { id, stored } => Message::Took { id: *id, stored: *stored },
            Phase::Fetching(d) => {
                if d.step == 0 {
                    d.step = Message::payload_len(out.len()).min(MAX_PAYLOAD) as u32;
                }
                if self.deadline.is_some() && !waiting {
                    // 届いたところから求め直す
                    d.asked = d.next;
                }
                if d.asked < d.total.min(d.next.saturating_add(d.step * MAX_FETCHES)) {
                    if d.asked == d.next && !waiting {
                        if self.tries == MAX_TRIES {
                            return self.give_up();
                        }
                        self.tries += 1;
                    }
                    let len = d.step.min(d.total - d.asked);
                    let message = Message::Fetch { id: d.id, offset: d.asked, len: len as u16 };
                    d.asked += len;
                    self.deadline = Some(now + TIMEOUT);
                    return Step::Send(encode(message, out));
                }
                return Step::Wait(self.deadline.unwrap_or(now + TIMEOUT));
            }
        };
        match self.deadline {
            Some(deadline) if waiting => Step::Wait(deadline),
            _ if self.tries == MAX_TRIES => self.give_up(),
            _ => {
                self.tries += 1;
                self.deadline = Some(now + TIMEOUT);
                Step::Send(encode(message, out))
            }
        }
    }

    fn give_up(&mut self) -> Step {
        self.phase = Phase::Ended(End::NoReply);
        Step::End(End::NoReply)
    }

    fn go_to(&mut self, phase: Phase) {
        self.phase = phase;
        self.deadline = None;
        self.tries = 0;
    }

    pub fn receive<S: Storage>(
        &mut self,
        now: u64,
        data: &[u8],
        unsent: &mut Unsent,
        storage: &mut S,
        editing: Option<&str>,
    ) -> Result<Option<Event>, S::Error> {
        let Ok(message) = Message::decode(data) else { return Ok(None) };
        match (&mut self.phase, message) {
            (Phase::Asking, Message::Give { id, total }) => {
                self.restart = false;
                self.go_to(Phase::Fetching(Download {
                    id,
                    total,
                    next: 0,
                    asked: 0,
                    step: 0,
                    head: Vec::new(),
                    target: None,
                    pending: Vec::new(),
                }));
            }
            (Phase::Asking, Message::Checking) => {
                self.restart = false;
                self.go_to(Phase::Asking);
            }
            (Phase::Asking, Message::Nothing) => self.go_to(Phase::Ended(End::Finished)),
            (Phase::Asking, Message::Refused { id: 0, .. }) => {
                self.go_to(Phase::Ended(End::Unreadable));
            }
            (&mut Phase::Telling { id, .. }, Message::Noted { id: noted }) if id == noted => {
                self.go_to(Phase::Asking);
            }
            // 相手がもう持っていない。次を尋ねる
            (Phase::Fetching(d), Message::Refused { id, .. }) if id == d.id => {
                self.go_to(Phase::Asking);
            }
            (Phase::Fetching(d), Message::Data { id, offset, payload })
                if id == d.id
                    && offset == d.next
                    && !payload.is_empty()
                    && payload.len() as u32 <= d.total - d.next =>
            {
                d.next += payload.len() as u32;
                d.asked = d.asked.max(d.next);
                self.deadline = Some(now + TIMEOUT);
                self.tries = 0;
                let done = d.accept(payload, unsent, storage, editing, &mut self.again)?;
                if let Some((stored, event)) = done {
                    self.go_to(Phase::Telling { id, stored });
                    return Ok(event);
                }
            }
            _ => {}
        }
        Ok(None)
    }
}

impl Download {
    /// 続きを受け取る。終わったら、カードに反映したかと、起きたことを返す。
    fn accept<S: Storage>(
        &mut self,
        payload: &[u8],
        unsent: &mut Unsent,
        storage: &mut S,
        editing: Option<&str>,
        again: &mut bool,
    ) -> Result<Option<(bool, Option<Event>)>, S::Error> {
        const SKIPPED: Option<(bool, Option<Event>)> = Some((false, None));
        if self.target.is_some() {
            self.pending.extend_from_slice(payload);
        } else {
            self.head.extend_from_slice(payload);
            let Ok((head, at)) = Head::decode(&self.head) else {
                let hopeless = self.head.len() > MAX_HEAD || self.next == self.total;
                return Ok(if hopeless { SKIPPED } else { None });
            };
            if transfer_id(&self.head[..at]) != self.id || self.total - at as u32 > MAX_BODY {
                return Ok(SKIPPED);
            }
            match decide(&head, unsent, storage, editing, again)? {
                Decision::Done { stored, event } => return Ok(Some((stored, event))),
                Decision::Fetch(target) => self.target = Some(target),
            }
            storage.replace(INCOMING, &[])?;
            self.pending.reserve_exact(CHUNK + MAX_PAYLOAD);
            self.pending.extend_from_slice(&self.head[at..]);
            self.head = Vec::new();
        }
        let finished = self.next == self.total;
        if self.pending.len() >= CHUNK || finished {
            storage.append(INCOMING, &self.pending)?;
            self.pending.clear();
        }
        let Some(target) = self.target.as_ref().filter(|_| finished) else { return Ok(None) };
        let intact = digest_file(storage, INCOMING)?.is_some_and(|(d, _)| d == target.digest);
        // 受け取っている間に PicoCalc で書いていたら、次の同期で両方を残す
        if !intact
            || is_editing(editing, &target.path)
            || storage.stat(&target.path)? != target.stat
        {
            return Ok(SKIPPED);
        }
        storage.replace_with(INCOMING, &target.path)?;
        unsent.forget(storage, &target.path)?;
        Ok(Some((true, Some(Event::Received(target.path.clone())))))
    }
}

fn is_editing(editing: Option<&str>, path: &str) -> bool {
    editing.is_some_and(|editing| is_same_name(editing, path))
}

/// カードにある内容と比べて、どうするかを決める。相手が知っている内容だけを書き換える。
fn decide<S: Storage>(
    head: &Head,
    unsent: &mut Unsent,
    storage: &mut S,
    editing: Option<&str>,
    again: &mut bool,
) -> Result<Decision, S::Error> {
    let path = head.path;
    let skipped = Decision::Done { stored: false, event: None };
    if !is_receivable(path) || is_editing(editing, path) {
        return Ok(skipped);
    }
    let stat = storage.stat(path)?;
    let current = digest_file(storage, path)?.map(|(digest, _)| digest);
    let deleted = head.digest == DELETED;
    if current == Some(head.digest).filter(|_| !deleted) {
        unsent.forget(storage, path)?;
        return Ok(Decision::Done { stored: true, event: None });
    }
    match current {
        Some(current) if !head.known.contains(&current) => {
            unsent.announce(storage, &[path])?;
            *again = true;
            return Ok(skipped);
        }
        _ if !deleted => {
            return Ok(Decision::Fetch(Target { path: path.into(), digest: head.digest, stat }));
        }
        None => return Ok(Decision::Done { stored: true, event: None }),
        Some(_) => {}
    }
    let (stem, extension) = path.rsplit_once('.').unwrap_or((path, ""));
    let mut to = format!("{TRASH}/{path}");
    let mut number = 1;
    while !storage.rename(path, &to)? {
        number += 1;
        to = format!("{TRASH}/{stem} {number}.{extension}");
    }
    unsent.forget(storage, path)?;
    Ok(Decision::Done { stored: true, event: Some(Event::Removed(path.into())) })
}
