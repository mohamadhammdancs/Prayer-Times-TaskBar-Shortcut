//! Ramadan detection via the Windows Umm al-Qura calendar (no extra crate).

use chrono::{Datelike, NaiveDate};
use windows::Globalization::Calendar;
use windows::Foundation::DateTime;
use windows::core::HSTRING;

const TICKS_PER_DAY: i64 = 864_000_000_000;

/// True when `date` falls in Ramadan (month 9) of the Umm al-Qura calendar.
pub fn is_ramadan(date: NaiveDate) -> bool {
    month_umalqura(date).map(|m| m == 9).unwrap_or(false)
}

fn month_umalqura(date: NaiveDate) -> windows::core::Result<i32> {
    let cal = Calendar::new()?;
    cal.ChangeCalendarSystem(&HSTRING::from("UmAlQuraCalendar"))?;
    // Work in UTC at noon so the local time zone cannot shift the day.
    cal.ChangeTimeZone(&HSTRING::from("UTC"))?;
    let epoch = NaiveDate::from_ymd_opt(1601, 1, 1).unwrap();
    let days = (date.num_days_from_ce() - epoch.num_days_from_ce()) as i64;
    cal.SetDateTime(DateTime { UniversalTime: days * TICKS_PER_DAY + TICKS_PER_DAY / 2 })?;
    cal.Month()
}

#[cfg(test)]
mod tests {
    use super::*;
    fn d(y: i32, m: u32, day: u32) -> NaiveDate { NaiveDate::from_ymd_opt(y, m, day).unwrap() }

    #[test]
    fn ramadan_1447() { assert!(is_ramadan(d(2026, 3, 1))); }
    #[test]
    fn not_ramadan() {
        assert!(!is_ramadan(d(2026, 12, 2)));
        assert!(!is_ramadan(d(2026, 2, 10)));
    }
    #[test]
    fn ramadan_1448() { assert!(is_ramadan(d(2027, 2, 20))); }
}
