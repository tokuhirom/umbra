use umbra_hal::Time;

/// 時計が合っていないときの日付。2026-01-01 00:00。
pub(crate) const UNKNOWN: (u16, u16) = ((46 << 9) | (1 << 5) | 1, 0);

/// FAT の日付と時刻。表せるのは 1980 年から 2107 年まで。
pub(crate) fn stamp(time: Time) -> (u16, u16) {
    let local = time.unix as i64 + i64::from(time.utc_offset_minutes) * 60;
    let (days, seconds) = (local.div_euclid(86400), local.rem_euclid(86400));
    // 1 年を 3 月から数えると、うるう日が最後に来る
    let shifted = days + 719_468;
    let era = shifted.div_euclid(146_097);
    let day_of_era = shifted.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month + 2) / 5 + 1;
    let month = if month < 10 { month + 3 } else { month - 9 };
    let year = year_of_era + era * 400 + i64::from(month <= 2) - 1980;
    if !(0..128).contains(&year) {
        return UNKNOWN;
    }
    let date = (year << 9) | (month << 5) | day;
    let clock = ((seconds / 3600) << 11) | ((seconds / 60 % 60) << 5) | (seconds % 60 / 2);
    (date as u16, clock as u16)
}

/// 2 秒後。日付と時刻をつなげた値から求める。壊れた日時なら、いちばん古い日時にする。
pub(crate) fn after(modified: u32) -> (u16, u16) {
    let (date, time) = ((modified >> 16) as u16, modified as u16);
    let (year, month, day) = (date >> 9, date >> 5 & 15, date & 31);
    let (hour, minute, half) = (time >> 11, time >> 5 & 63, time & 31);
    // 1980 年から 2107 年までで、4 で割り切れるのにうるう年でないのは 2100 年だけ
    let days = match month {
        2 if year.is_multiple_of(4) && year != 120 => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        1..=12 => 31,
        _ => 0,
    };
    if !(1..=days).contains(&day) || hour > 23 || minute > 59 || half > 29 {
        return (0, 0);
    }
    if half < 29 {
        return (date, time + 1);
    }
    if minute < 59 {
        return (date, hour << 11 | (minute + 1) << 5);
    }
    if hour < 23 {
        return (date, (hour + 1) << 11);
    }
    let next = match (month, day) {
        (_, day) if day < days => date + 1,
        (12, _) if year == 127 => return (date, time),
        (12, _) => (year + 1) << 9 | 1 << 5 | 1,
        _ => year << 9 | (month + 1) << 5 | 1,
    };
    (next, 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_the_local_date() {
        let at = |unix| {
            let (date, time) = stamp(Time { unix, utc_offset_minutes: 540 });
            let date = (1980 + (date >> 9), date >> 5 & 15, date & 31);
            (date, (time >> 11, time >> 5 & 63, (time & 31) * 2))
        };
        assert_eq!(at(1_798_681_650), ((2026, 12, 31), (10, 47, 30)));
        assert_eq!(at(1_709_218_798), ((2024, 2, 29), (23, 59, 58)));
        assert_eq!(at(1_709_218_800), ((2024, 3, 1), (0, 0, 0)));
        assert_eq!(at(0), ((2026, 1, 1), (0, 0, 0)));
    }

    #[test]
    fn advances_by_two_seconds() {
        // 平年、うるう年、年末をまたいで、計算し直した日時と同じになる
        for start in [1_740_700_000u64, 1_709_100_000, 1_798_600_000, 4_107_500_000] {
            for unix in (start..start + 300_000).step_by(2) {
                let at = |unix| stamp(Time { unix, utc_offset_minutes: 0 });
                let (date, time) = at(unix);
                assert_eq!(after(u32::from(date) << 16 | u32::from(time)), at(unix + 2));
            }
        }
        assert_eq!(after(0), (0, 0));
    }
}
