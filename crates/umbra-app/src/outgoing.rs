use alloc::string::String;
use core::time::Duration;

use umbra_hal::{BleLink, Stat, Storage, Time};
use umbra_sync::{End, Event, MIN_WRITE_LEN, Session, Step, SyncState, Unsent};

/// GATT の値の長さの上限。
const MAX_WRITE_LEN: usize = 512;
/// [`Outgoing::pump`] の 1 回で送受信する数。間にキー入力を挟めるようにする。
const MAX_STEPS: usize = 32;

/// 原稿を書き込む直前に、未送信の一覧に加える保管フォルダ。
///
/// 保存する場所ごとに加えるのを忘れないよう、書き込みそのものを包む。`.umbra/` のファイルは加えない。
pub(crate) struct Tracked<S> {
    pub storage: S,
    /// 読めていなければ `None`。空の一覧で続けると、前に書いた原稿を忘れてしまう。
    unsent: Option<Unsent>,
    enabled: bool,
}

impl<S: Storage> Tracked<S> {
    pub fn new(mut storage: S, enabled: bool) -> Self {
        let unsent = if enabled { Unsent::load(&mut storage).ok() } else { None };
        Self { storage, unsent, enabled }
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled
    }

    fn unsent(&mut self) -> Option<(&mut Unsent, &mut S)> {
        if self.enabled && self.unsent.is_none() {
            self.unsent = Unsent::load(&mut self.storage).ok();
        }
        Some((self.unsent.as_mut()?, &mut self.storage))
    }

    /// 一覧に書けなくても、原稿の保存は止めない。
    fn mark(&mut self, path: &str) {
        if let Some((unsent, storage)) = self.unsent() {
            let _ = unsent.mark(storage, path);
        }
    }
}

impl<S: Storage> Storage for Tracked<S> {
    type Error = S::Error;

    fn stat(&mut self, path: &str) -> Result<Option<Stat>, S::Error> {
        self.storage.stat(path)
    }

    fn list(&mut self, dir: &str, each: &mut dyn FnMut(&str, bool)) -> Result<(), S::Error> {
        self.storage.list(dir, each)
    }

    fn read(&mut self, path: &str, offset: u64, buf: &mut [u8]) -> Result<usize, S::Error> {
        self.storage.read(path, offset, buf)
    }

    /// 空のファイルは送らない。書き込んだときに加わる。
    fn create(&mut self, path: &str) -> Result<bool, S::Error> {
        self.storage.create(path)
    }

    fn append(&mut self, path: &str, data: &[u8]) -> Result<(), S::Error> {
        self.mark(path);
        self.storage.append(path, data)
    }

    fn replace(&mut self, path: &str, data: &[&[u8]]) -> Result<(), S::Error> {
        self.mark(path);
        self.storage.replace(path, data)
    }

    fn rename(&mut self, from: &str, to: &str) -> Result<bool, S::Error> {
        if self.storage.stat(to)?.is_some() {
            return Ok(false);
        }
        if let Some((unsent, storage)) = self.unsent() {
            let _ = unsent.rename(storage, from, to);
        }
        self.storage.rename(from, to)
    }

    fn replace_with(&mut self, from: &str, to: &str) -> Result<(), S::Error> {
        self.mark(to);
        self.storage.replace_with(from, to)
    }
}

/// 1 回の同期。
struct Progress {
    session: Session,
    connected: bool,
    renamed: bool,
    /// 消したものが、相手側では書き換えられていて残った。
    kept: bool,
    refused: bool,
    /// カードの原稿を書き換えたか、ゴミ箱に移した。
    received: bool,
}

/// カードの原稿が、同期で変わった。
pub(crate) enum Change {
    Received(String),
    Removed(String),
}

/// 同期の始まりから終わりまで。
#[derive(Default)]
pub(crate) struct Outgoing {
    progress: Option<Progress>,
    /// 最後の同期が失敗したか。
    pub failed: bool,
    /// 相手から受け取った時刻。
    pub time: Option<Time>,
    /// まだ画面に出していない結果。
    pub report: Option<&'static str>,
    /// 画面にまだ反映していない変化。
    pub change: Option<Change>,
}

impl Outgoing {
    pub fn start(&mut self) {
        self.progress = Some(Progress {
            session: Session::new(),
            connected: false,
            renamed: false,
            kept: false,
            refused: false,
            received: false,
        });
    }

    pub fn is_active(&self) -> bool {
        self.progress.is_some()
    }

    pub fn state<S: Storage>(&self, tracked: &Tracked<S>, modified: bool) -> SyncState {
        match &tracked.unsent {
            _ if self.is_active() => SyncState::Sending,
            Some(unsent) if unsent.is_empty() && !modified => SyncState::Done,
            Some(_) if !self.failed => SyncState::Pending,
            _ => SyncState::Failed,
        }
    }

    /// つながらなかったか、途中で切れた。
    pub fn lost(&mut self) {
        if let Some(progress) = &self.progress {
            self.fail(if progress.connected {
                "同期が途中で切れました"
            } else {
                "スマホが見つかりません"
            });
        }
    }

    pub fn fail(&mut self, report: &'static str) {
        self.progress = None;
        self.failed = true;
        self.report = Some(report);
    }

    /// いま送れるだけ送り、届いているものを受け取る。待たずに戻る。
    ///
    /// `editing` は、保存していない変更がある原稿。カードの原稿が変わったら `change` に入れ、すぐに戻る。
    pub fn pump<S: Storage, L: BleLink>(
        &mut self,
        now: Duration,
        tracked: &mut Tracked<S>,
        link: &mut L,
        editing: Option<&str>,
    ) {
        let now = now.as_millis() as u64;
        let mut buf = [0; MAX_WRITE_LEN];
        for _ in 0..MAX_STEPS {
            let Some(progress) = &mut self.progress else { return };
            progress.connected = true;
            let Some((unsent, storage)) = tracked.unsent() else {
                return self.fail("未送信の記録を読めません");
            };
            let received = match link.poll_notification(&mut buf) {
                Ok(received) => received,
                Err(_) => return self.lost(),
            };
            if let Some(len) = received {
                match progress.session.receive(now, &buf[..len], unsent, storage, editing) {
                    Ok(None) => {}
                    Ok(Some(Event::Time { unix, utc_offset_minutes })) => {
                        self.time = Some(Time { unix, utc_offset_minutes });
                    }
                    Ok(Some(Event::Saved { renamed })) => progress.renamed |= renamed,
                    Ok(Some(Event::Deleted { kept })) => progress.kept |= kept,
                    Ok(Some(Event::Refused(_))) => progress.refused = true,
                    Ok(Some(Event::Received(path))) => {
                        progress.received = true;
                        self.change = Some(Change::Received(path));
                        return;
                    }
                    Ok(Some(Event::Removed(path))) => {
                        progress.received = true;
                        self.change = Some(Change::Removed(path));
                        return;
                    }
                    Err(_) => return self.fail("カードを読み書きできず、同期できません"),
                }
                continue;
            }
            if !link.can_write() {
                return;
            }
            let room = link.max_write_len().min(MAX_WRITE_LEN);
            if room < MIN_WRITE_LEN {
                return self.lost();
            }
            match progress.session.poll(now, unsent, storage, &mut buf[..room]) {
                Ok(Step::Send(len)) => {
                    if link.write(&buf[..len]).is_err() {
                        return self.lost();
                    }
                }
                Ok(Step::Wait(_)) => return,
                Ok(Step::End(End::NoReply)) => return self.fail("スマホから返事がありません"),
                Ok(Step::End(End::Incompatible)) => {
                    return self.fail("スマホのアプリと版が合いません");
                }
                Ok(Step::End(End::Unreadable)) => {
                    return self.fail("スマホのフォルダを読めません");
                }
                Ok(Step::End(End::Finished)) => {
                    if progress.refused {
                        return self.fail("スマホに保存できない原稿がありました");
                    }
                    self.report = Some(if progress.renamed {
                        "両方で変わった原稿は、両方を残しました"
                    } else if progress.kept {
                        "スマホで書き換えた原稿は残しました"
                    } else if !unsent.is_empty() {
                        "続きは次の同期で送ります"
                    } else if progress.received {
                        "スマホの変更を受け取りました"
                    } else {
                        "同期しました"
                    });
                    self.failed = false;
                    self.progress = None;
                }
                Err(_) => return self.fail("カードを読み書きできず、同期できません"),
            }
        }
    }
}
