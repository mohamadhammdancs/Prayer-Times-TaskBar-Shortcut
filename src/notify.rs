//! Prayer notifications: which prayer times have just arrived, and the balloon text for them.
use chrono::{DateTime, Duration, Utc};

use crate::prayer::{DayTimes, Slot};
use crate::prefs::Lang;

/// The slots whose time lies in `(prev_check, now]` and is at most 2 minutes old (so waking
/// from sleep does not fire a burst of old prayers), among those enabled in `notify`
/// (in `Slot::ALL` order).
pub fn due(prev_check: DateTime<Utc>, now: DateTime<Utc>, today: &DayTimes, notify: [bool; 6]) -> Vec<Slot> {
    today
        .times
        .iter()
        .zip(notify)
        .filter(|((_, t), on)| *on && *t > prev_check && *t <= now && now - *t <= Duration::minutes(2))
        .map(|((s, _), _)| *s)
        .collect()
}

/// The balloon (title, text) for `slot` at the already formatted `time`: the title has both
/// names, the UI language first ("Asr · العصر" / "العصر · Asr").
pub fn message(lang: Lang, slot: Slot, time: &str) -> (String, String) {
    let title = match lang {
        Lang::En => format!("{} · {}", slot.en(), slot.ar()),
        Lang::Ar => format!("{} · {}", slot.ar(), slot.en()),
    };
    let text = if slot == Slot::Sunrise {
        lang.trf("Sunrise ({time})", &[("time", time)])
    } else {
        lang.trf("It's time for {prayer} ({time})", &[("prayer", lang.prayer(slot)), ("time", time)])
    };
    (title, text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::prefs::DEFAULT_NOTIFY;
    use chrono::{NaiveDate, TimeZone};

    fn at(h: u32, m: u32, s: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 12, 2, h, m, s).unwrap()
    }

    fn day() -> DayTimes {
        DayTimes {
            date: NaiveDate::from_ymd_opt(2026, 12, 2).unwrap(),
            times: [
                (Slot::Fajr, at(5, 53, 0)),
                (Slot::Sunrise, at(7, 20, 0)),
                (Slot::Dhuhr, at(12, 10, 0)),
                (Slot::Asr, at(15, 13, 0)),
                (Slot::Maghrib, at(17, 40, 0)),
                (Slot::Isha, at(19, 0, 0)),
            ],
        }
    }

    const ALL_ON: [bool; 6] = [true; 6];

    #[test]
    fn fires_once_at_time() {
        assert_eq!(due(at(15, 12, 30), at(15, 13, 10), &day(), ALL_ON), vec![Slot::Asr]);
        assert!(due(at(15, 13, 10), at(15, 13, 40), &day(), ALL_ON).is_empty());
    }

    #[test]
    fn no_late_notification_after_sleep() {
        assert!(due(at(5, 0, 0), at(7, 0, 0), &day(), ALL_ON).is_empty());
    }

    #[test]
    fn window_boundaries() {
        let asr = at(15, 13, 0);
        // A time equal to the previous check was already handled: excluded.
        assert!(due(asr, at(15, 13, 30), &day(), ALL_ON).is_empty());
        // A time equal to now: included.
        assert_eq!(due(at(15, 12, 30), asr, &day(), ALL_ON), vec![Slot::Asr]);
        // Exactly 2 minutes old: included; 2 minutes and 1 second: excluded.
        assert_eq!(due(at(15, 12, 0), at(15, 15, 0), &day(), ALL_ON), vec![Slot::Asr]);
        assert!(due(at(15, 12, 0), at(15, 15, 1), &day(), ALL_ON).is_empty());
    }

    #[test]
    fn sunrise_off_by_default() {
        let n = DEFAULT_NOTIFY;
        assert!(due(at(7, 19, 50), at(7, 20, 10), &day(), n).is_empty());
    }

    #[test]
    fn disabled_slot_skipped() {
        let mut n = ALL_ON;
        n[3] = false;
        assert!(due(at(15, 12, 30), at(15, 13, 10), &day(), n).is_empty());
    }

    #[test]
    fn balloon_text_in_both_languages() {
        let (t, x) = message(Lang::En, Slot::Asr, "15:13");
        assert_eq!((t.as_str(), x.as_str()), ("Asr · العصر", "It's time for Asr (15:13)"));
        let (t, x) = message(Lang::Ar, Slot::Asr, "15:13");
        assert_eq!((t.as_str(), x.as_str()), ("العصر · Asr", "حان الآن موعد صلاة العصر (15:13)"));
        assert_eq!(message(Lang::En, Slot::Sunrise, "07:20").1, "Sunrise (07:20)");
        assert_eq!(message(Lang::Ar, Slot::Sunrise, "07:20").1, "الشروق (07:20)");
    }
}
