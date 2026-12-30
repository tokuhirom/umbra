use std::convert::Infallible;

use umbra_hal::{Battery, Charge};
use umbra_sync::SyncState;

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
