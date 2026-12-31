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
}
