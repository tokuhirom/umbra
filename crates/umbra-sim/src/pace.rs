//! 仕事量を、実機でかかる時間に換算する。

use std::fmt;
use std::time::Duration;

use crate::work::Work;

/// 実機の速さの見積もり。どれも実機では測っていない。出どころは ADR 0024。
///
/// 値はナノ秒。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pace {
    /// 押してから読み取りが始まるまで。まとめて処理するキーでは 1 回だけかかる。
    key_wait: u64,
    /// I2C での読み取り 1 回。
    key_read: u64,
    /// 1,000 命令。
    instructions: u64,
    /// 矩形の位置を画面に伝える手間。
    blit: u64,
    pixel: u64,
    sd_read: u64,
    sd_write: u64,
}

const US: u64 = 1_000;
const MS: u64 = 1_000_000;

impl Pace {
    pub const TYPICAL: Self = Self {
        key_wait: 15 * MS,
        key_read: 1_300 * US,
        instructions: 12_500,
        blit: 10 * US,
        pixel: 640,
        sd_read: 540 * US,
        sd_write: 2 * MS,
    };
    /// 遅いほうに外れた場合。
    pub const SLOW: Self = Self {
        key_wait: 30 * MS,
        key_read: 4_800 * US,
        instructions: 20_000,
        blit: 20 * US,
        pixel: 1_000,
        sd_read: 2 * MS,
        sd_write: 10 * MS,
    };

    /// `typical` か `slow`。続けて `,sd=2.5` のように書くと、SD の 1 ブロックの読み出しだけを
    /// そのミリ秒に変える。
    pub fn parse(text: &str) -> Option<Self> {
        let (name, card) = match text.split_once(",sd=") {
            Some((name, ms)) => (name, Some(ms.parse::<f64>().ok()?)),
            None => (text, None),
        };
        let mut pace = match name {
            "typical" => Self::TYPICAL,
            "slow" => Self::SLOW,
            _ => return None,
        };
        if let Some(ms) = card {
            if !(0.0..=1000.0).contains(&ms) {
                return None;
            }
            pace.sd_read = (ms * MS as f64) as u64;
        }
        Some(pace)
    }

    pub fn time(&self, work: &Work) -> Time {
        let wait = if work.keys > 0 { self.key_wait } else { 0 };
        Time {
            keys: Duration::from_nanos(wait + work.keys * self.key_read),
            cpu: Duration::from_nanos(work.instructions * self.instructions / 1_000),
            screen: Duration::from_nanos(work.blits * self.blit + work.pixels * self.pixel),
            card: Duration::from_nanos(
                work.sd_reads * self.sd_read + work.sd_writes * self.sd_write,
            ),
        }
    }
}

/// 実機でかかる時間の見積もり。並行には進まないものとして足し合わせる。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Time {
    pub keys: Duration,
    pub cpu: Duration,
    pub screen: Duration,
    pub card: Duration,
}

impl Time {
    pub fn total(&self) -> Duration {
        self.keys + self.cpu + self.screen + self.card
    }
}

impl fmt::Display for Time {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let ms = |d: Duration| d.as_secs_f64() * 1000.0;
        write!(f, "実機の推定 {:.0} ms (キー {:.0}", ms(self.total()), ms(self.keys))?;
        write!(f, "、計算 {:.0}、画面 {:.0}", ms(self.cpu), ms(self.screen))?;
        write!(f, "、SD {:.0})", ms(self.card))
    }
}
