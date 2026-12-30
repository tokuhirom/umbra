use std::convert::Infallible;
use std::time::Duration;

use umbra_hal::{Battery, Charge, Clock};
use umbra_ime::Converter;
use umbra_sync::SyncState;

use crate::App;

/// 時計が合っていないときに、電池を読み直す間隔。
const BATTERY_EVERY: Duration = Duration::from_secs(60);

/// 最上部の右側に出すもの。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Status {
    pub sync: SyncState,
    pub battery: Option<Charge>,
    /// 時と分。
    pub time: Option<(u8, u8)>,
}

impl Status {
    /// 値が変わっても幅は変わらない。
    pub(crate) fn text(&self) -> String {
        let sync = match self.sync {
            SyncState::Unpaired => "送--",
            SyncState::Pending => "未送",
            SyncState::Sending => "送中",
            SyncState::Done => "送済",
            SyncState::Failed => "送×",
        };
        let battery = match self.battery {
            None => " --%".into(),
            Some(Charge { percent, charging: true }) if percent < 100 => {
                format!("{:>4}", format!("+{percent}%"))
            }
            Some(Charge { percent, .. }) => format!("{:>3}%", percent.min(100)),
        };
        let time = match self.time {
            None => "--:--".into(),
            Some((hour, minute)) => format!("{hour:02}:{minute:02}"),
        };
        format!("{sync} {battery} {time}")
    }
}

/// 時計と電池を読んで、最上部に反映する。
///
/// 描き直しが 1 分に 1 回で済むよう、電池は時計の分が変わるときに一緒に読む。
pub struct Meters<B, K> {
    battery: B,
    clock: K,
    /// 電池を最後に読んだ時刻。
    read_at: Option<Duration>,
}

impl<B: Battery, K: Clock> Meters<B, K> {
    pub fn new(battery: B, clock: K) -> Self {
        Self { battery, clock, read_at: None }
    }

    pub fn clock_mut(&mut self) -> &mut K {
        &mut self.clock
    }

    /// 電池を取り替える。次の [`Meters::update`] で読む。
    pub fn set_battery(&mut self, battery: B) {
        self.battery = battery;
        self.read_at = None;
    }

    /// ときどき呼ぶ。`now` は任意の起点からの時間。表示が変わったら真を返す。
    pub fn update<C: Converter>(&mut self, app: &mut App<C>, now: Duration) -> bool {
        let old = app.status();
        let mut status = old;
        // 読めなければ、古い値を出し続けずに値なしにする
        status.time = self.clock.now().ok().flatten().map(|time| time.hour_minute());
        let due = match self.read_at {
            None => true,
            Some(_) if status.time != old.time => true,
            Some(at) => status.time.is_none() && now.saturating_sub(at) >= BATTERY_EVERY,
        };
        if due {
            status.battery = self.battery.charge().ok().flatten();
            self.read_at = Some(now);
        }
        app.set_status(status);
        status != old
    }
}

/// 見た目を確かめるための、決まった値を返す電池。
#[derive(Debug, Clone, Copy)]
pub struct FakeBattery(pub Option<Charge>);

impl Default for FakeBattery {
    fn default() -> Self {
        Self(Some(Charge { percent: 85, charging: false }))
    }
}

impl FakeBattery {
    /// `85`、`85+` (充電中)、`none` (電池なし)。
    pub fn parse(text: &str) -> Option<Self> {
        if text == "none" {
            return Some(Self(None));
        }
        let (number, charging) = match text.strip_suffix('+') {
            Some(number) => (number, true),
            None => (text, false),
        };
        let percent = number.parse().ok().filter(|&p| p <= 100)?;
        Some(Self(Some(Charge { percent, charging })))
    }
}

impl Battery for FakeBattery {
    type Error = Infallible;

    fn charge(&mut self) -> Result<Option<Charge>, Infallible> {
        Ok(self.0)
    }
}

/// 見た目を確かめるための同期の状態。
pub fn parse_sync(text: &str) -> Option<SyncState> {
    Some(match text {
        "none" => SyncState::Unpaired,
        "pending" => SyncState::Pending,
        "sending" => SyncState::Sending,
        "done" => SyncState::Done,
        "failed" => SyncState::Failed,
        _ => return None,
    })
}
