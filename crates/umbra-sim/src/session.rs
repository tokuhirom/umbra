use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use umbra_ed::{Rect, SCREEN_HEIGHT, SCREEN_WIDTH};
use umbra_hal::{Clock, Key, KeyEvent, Time};
use umbra_ime::Converter;
use umbra_sim::{App, Converters, Desk, FakeBattery, MeteredStorage, Meters, Pace, Status};
use umbra_sync::SyncState;

use crate::disk::DiskStorage;
use crate::link::ProcessLink;

/// 全体の検索を、描き直さずに続ける時間。
const SEARCH_SLICE: Duration = Duration::from_millis(30);

pub type SimApp = App<Box<dyn Converter>>;

/// 保管フォルダをつないだアプリに、変換器の切り替えを足したもの。
pub struct Session {
    desk: Desk<Box<dyn Converter>, MeteredStorage<DiskStorage>>,
    converters: Converters,
    meters: Meters<FakeBattery, SimClock>,
    pace: Option<Pace>,
    started: Instant,
    /// 相手とつなぐプログラムを動かすコマンド。
    link_command: Option<String>,
    link: Option<ProcessLink>,
}

impl Session {
    /// `path` がフォルダなら保管フォルダとして開き、`resume` なら前回の続きから始める。
    /// ファイルなら、それがあるフォルダを保管フォルダにする。
    pub fn new(
        path: &Path,
        resume: bool,
        converters: Converters,
        pace: Option<Pace>,
    ) -> Result<Self, String> {
        let converter = converters.build();
        let folder =
            |root: PathBuf| MeteredStorage::new(DiskStorage::new(root), converters.meter().clone());
        let desk = if path.is_dir() {
            let storage = folder(path.into());
            if resume { Desk::resume(storage, converter) } else { Desk::blank(storage, converter) }
        } else {
            let fail = |e: &str| format!("{}: {e}", path.display());
            let name = path.file_name().and_then(|n| n.to_str());
            let name = name.ok_or_else(|| fail("ファイル名を読めません"))?;
            let dir = match path.parent() {
                Some(dir) if dir != Path::new("") => dir,
                _ => Path::new("."),
            };
            Desk::open(folder(dir.into()), converter, name).map_err(|e| fail(&e))?
        };
        // 起動するときの読み出しは数えない
        converters.meter().take();
        let meters = Meters::new(FakeBattery::default(), SimClock::from_pc());
        let started = Instant::now();
        Ok(Self { desk, converters, meters, pace, started, link_command: None, link: None })
    }

    pub fn app(&mut self) -> &mut SimApp {
        &mut self.desk.app
    }

    /// 終了するなら真を返す。
    pub fn handle(&mut self, event: KeyEvent) -> bool {
        self.converters.meter().key();
        // シミュレータだけの機能なので、アプリには渡さない
        match event.key {
            Key::F(2) => self.converters.next_method(),
            Key::F(3) => self.converters.next_dict(),
            _ => return self.desk.handle(event),
        }
        self.desk.app.set_converter(self.converters.build());
        false
    }

    /// 同期できるようにする。時計は実機と同じく、相手から時刻を受け取るまで合わない。
    pub fn enable_sync(&mut self, link_command: String) {
        self.link_command = Some(link_command);
        *self.meters.clock_mut() = SimClock::Synced(None);
        self.desk.enable_sync();
    }

    pub fn is_syncing(&self) -> bool {
        self.desk.wants_link()
    }

    pub fn is_searching(&self) -> bool {
        self.desk.is_searching()
    }

    pub fn sync_failed(&self) -> bool {
        self.desk.sync_failed()
    }

    /// つなぐ、送る、切る、のうち、いまできることをする。
    fn sync(&mut self, now: Duration) {
        if !self.desk.wants_link() {
            self.link = None;
            return;
        }
        let result = (|| {
            let link = match &mut self.link {
                Some(link) => link,
                None => {
                    let command = self.link_command.as_deref().unwrap_or_default();
                    self.link.insert(ProcessLink::start(command)?)
                }
            };
            if link.is_ready()? {
                self.desk.pump(now, link);
            }
            Ok::<_, std::io::Error>(())
        })();
        if result.is_err() {
            self.desk.link_lost();
        }
        if let Some(time) = self.desk.take_time() {
            *self.meters.clock_mut() = SimClock::Synced(Some((time, SystemTime::now())));
        }
        if !self.desk.wants_link() {
            self.link = None;
        }
    }

    /// 電池はつながっていないので、決めた値を出す。同期も、つなぐ手段がなければ決めた値にする。
    pub fn fake(&mut self, battery: FakeBattery, sync: SyncState) {
        self.meters.set_battery(battery);
        // 時計は動かし始めてから出す。キー列を流すだけなら、結果が毎回同じになる
        self.desk.app.set_status(Status { sync, battery: battery.0, time: None });
    }

    /// 打っていない間に呼ぶ。描き直すものがあれば真を返す。
    pub fn tick(&mut self) -> bool {
        let now = self.started.elapsed();
        let old = (self.desk.app.status(), self.desk.app.notice().map(str::to_owned));
        let saved = self.desk.tick(now);
        // 実機での時間を見積もらないなら、画面を描く合間にできるだけ進める
        while self.pace.is_none()
            && self.desk.is_searching()
            && self.started.elapsed() - now < SEARCH_SLICE
        {
            self.desk.search();
        }
        self.sync(now);
        self.meters.update(&mut self.desk.app, now);
        let app = &self.desk.app;
        saved || app.status() != old.0 || app.notice() != old.1.as_deref()
    }

    /// 止められない終わり方をするときに、文章を残す。元のファイルに保存できなければ別の場所に書く。
    pub fn close(&mut self) -> Result<(), String> {
        if self.desk.close() {
            return Ok(());
        }
        let text = self.desk.app.editor().text();
        let path = self.desk.app.path();
        let name = if path.is_empty() { "umbra" } else { umbra_files::file_name(path) };
        match rescue(&std::env::temp_dir().join(name), &text) {
            Ok(path) => Err(format!("保存できなかった文章を {} に残しました", path.display())),
            Err(e) => Err(format!("文章を残せませんでした: {e}\n\n{text}")),
        }
    }

    /// 画面を組み立て直し、描き直す矩形と、前回からの仕事に実機でかかる時間を返す。
    pub fn refresh(&mut self) -> Update {
        let dirty = self.desk.app.refresh();
        let meter = self.converters.meter();
        meter.screen(self.desk.app.editor().take_wrapped(), &dirty);
        let work = meter.take();
        Update { dirty, sd_reads: work.sd_reads, time: self.pace.map(|pace| pace.time(&work)) }
    }

    /// 選んでいる方式と辞書、描き直した量、SD の読み出し回数、実機での時間。
    pub fn describe(&self, update: &Update) -> String {
        let dirty = &update.dirty;
        let area: u32 = dirty.iter().map(|r| u32::from(r.width) * u32::from(r.height)).sum();
        let percent = f64::from(area) * 100.0 / f64::from(SCREEN_WIDTH) / f64::from(SCREEN_HEIGHT);
        let sd = match update.sd_reads {
            0 => String::new(),
            n => format!("、SD {n} 回"),
        };
        let label = self.converters.label();
        let time = update.time.map_or(String::new(), |time| format!("、{time}"));
        format!("{label}、描き直し {} 個 / 画面の {percent:.1}%{sd}{time}", dirty.len())
    }
}

/// 画面を組み立て直した結果。
pub struct Update {
    pub dirty: Vec<Rect>,
    sd_reads: u64,
    time: Option<umbra_sim::Time>,
}

impl Update {
    /// 処理を始めた時刻 `start` から、実機と同じだけ時間がたつまで待つ。
    pub fn wait(&self, start: Instant) {
        let time = self.time.map_or(Duration::ZERO, |time| time.total());
        std::thread::sleep(time.saturating_sub(start.elapsed()));
    }
}

enum SimClock {
    /// PC の時計。
    Pc { utc_offset_minutes: i16 },
    /// 同期で受け取った時刻と、そのときの PC の時計。
    Synced(Option<(Time, SystemTime)>),
}

impl SimClock {
    /// 標準ライブラリでは時差が分からないので、`date` に尋ねる。
    fn from_pc() -> Self {
        let output = Command::new("date").arg("+%z").output().ok();
        let offset = output.and_then(|o| parse_offset(std::str::from_utf8(&o.stdout).ok()?.trim()));
        Self::Pc { utc_offset_minutes: offset.unwrap_or(0) }
    }
}

impl Clock for SimClock {
    type Error = std::time::SystemTimeError;

    fn now(&mut self) -> Result<Option<Time>, Self::Error> {
        let now = SystemTime::now();
        Ok(match self {
            Self::Pc { utc_offset_minutes } => {
                let unix = now.duration_since(UNIX_EPOCH)?.as_secs();
                Some(Time { unix, utc_offset_minutes: *utc_offset_minutes })
            }
            Self::Synced(None) => None,
            Self::Synced(Some((time, at))) => {
                Some(Time { unix: time.unix + now.duration_since(*at)?.as_secs(), ..*time })
            }
        })
    }
}

/// `+0900` を分にする。
fn parse_offset(text: &str) -> Option<i16> {
    let (sign, digits) = match text.split_at_checked(1)? {
        ("+", digits) => (1, digits),
        ("-", digits) => (-1, digits),
        _ => return None,
    };
    let (hours, minutes) = digits.split_at_checked(2)?;
    Some(sign * (hours.parse::<i16>().ok()? * 60 + minutes.parse::<i16>().ok()?))
}

/// 前に残したものを上書きしない名前で書き、その場所を返す。
fn rescue(base: &Path, text: &str) -> std::io::Result<PathBuf> {
    let mut number = 1;
    loop {
        let mut name = base.as_os_str().to_owned();
        name.push(format!(".unsaved{number}"));
        let path = PathBuf::from(name);
        match std::fs::File::create_new(&path) {
            Ok(mut file) => {
                use std::io::Write;
                file.write_all(text.as_bytes())?;
                return Ok(path);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => number += 1,
            Err(e) => return Err(e),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::parse_offset;

    #[test]
    fn reads_the_utc_offset() {
        assert_eq!(parse_offset("+0900"), Some(540));
        assert_eq!(parse_offset("-0330"), Some(-210));
        assert_eq!(parse_offset(""), None);
        assert_eq!(parse_offset("JST"), None);
    }
}
