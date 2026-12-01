//! Prayer time calculation (pure): methods, per-country defaults, next-prayer countdown.

use chrono::{DateTime, Duration, NaiveDate, Utc};
use salah::prelude::*;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Slot {
    Fajr,
    Sunrise,
    Dhuhr,
    Asr,
    Maghrib,
    Isha,
}

impl Slot {
    pub const ALL: [Slot; 6] = [Slot::Fajr, Slot::Sunrise, Slot::Dhuhr, Slot::Asr, Slot::Maghrib, Slot::Isha];
    pub fn en(self) -> &'static str {
        match self {
            Slot::Fajr => "Fajr",
            Slot::Sunrise => "Sunrise",
            Slot::Dhuhr => "Dhuhr",
            Slot::Asr => "Asr",
            Slot::Maghrib => "Maghrib",
            Slot::Isha => "Isha",
        }
    }
    pub fn ar(self) -> &'static str {
        match self {
            Slot::Fajr => "الفجر",
            Slot::Sunrise => "الشروق",
            Slot::Dhuhr => "الظهر",
            Slot::Asr => "العصر",
            Slot::Maghrib => "المغرب",
            Slot::Isha => "العشاء",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CalcMethod {
    Jordan,
    Dubai,
    UmmAlQura,
    Egyptian,
    Karachi,
    Turkey,
    MuslimWorldLeague,
    NorthAmerica,
    Kuwait,
    Qatar,
    Singapore,
    Tehran,
    MoonsightingCommittee,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum AsrMethod {
    Standard,
    Hanafi,
}

pub fn default_method(country: &str) -> (CalcMethod, AsrMethod) {
    let method = match country {
        "JO" => CalcMethod::Jordan,
        "AE" => CalcMethod::Dubai,
        "SA" => CalcMethod::UmmAlQura,
        "EG" => CalcMethod::Egyptian,
        "PK" | "IN" | "BD" | "AF" => CalcMethod::Karachi,
        "TR" => CalcMethod::Turkey,
        "KW" => CalcMethod::Kuwait,
        "QA" => CalcMethod::Qatar,
        "MY" | "ID" | "SG" => CalcMethod::Singapore,
        "IR" => CalcMethod::Tehran,
        "US" | "CA" => CalcMethod::NorthAmerica,
        "GB" => CalcMethod::MoonsightingCommittee,
        _ => CalcMethod::MuslimWorldLeague,
    };
    let asr = match country {
        "PK" | "IN" | "BD" | "AF" => AsrMethod::Hanafi,
        _ => AsrMethod::Standard,
    };
    (method, asr)
}

pub struct DayTimes {
    pub date: NaiveDate,
    pub times: [(Slot, DateTime<Utc>); 6],
}

/// Salah parameters for a method. Preset adjustments are kept; extra per-method
/// minute corrections (tuned against reference tables) go into `adjustments`.
fn params_for(method: CalcMethod, asr: AsrMethod) -> Parameters {
    let mut p = match method {
        CalcMethod::Jordan => Configuration::new(18.0, 18.0)
            .method_adjustments(Adjustment::new().maghrib(5).done())
            .done(),
        CalcMethod::Dubai => Method::Dubai.parameters(),
        CalcMethod::UmmAlQura => Method::UmmAlQura.parameters(),
        CalcMethod::Egyptian => Method::Egyptian.parameters(),
        CalcMethod::Karachi => Method::Karachi.parameters(),
        CalcMethod::Turkey => Method::Turkey.parameters(),
        CalcMethod::MuslimWorldLeague => Method::MuslimWorldLeague.parameters(),
        CalcMethod::NorthAmerica => Method::NorthAmerica.parameters(),
        CalcMethod::Kuwait => Method::Kuwait.parameters(),
        CalcMethod::Qatar => Method::Qatar.parameters(),
        CalcMethod::Singapore => Method::Singapore.parameters(),
        CalcMethod::Tehran => Method::Tehran.parameters(),
        CalcMethod::MoonsightingCommittee => Method::MoonsightingCommittee.parameters(),
    };
    p.adjustments = method_tuning(method);
    p.madhab = match asr {
        AsrMethod::Standard => Madhab::Shafi,
        AsrMethod::Hanafi => Madhab::Hanafi,
    };
    p
}

/// Per-method minute corrections applied on top of the salah preset.
fn method_tuning(method: CalcMethod) -> TimeAdjustment {
    match method {
        // salah's Dubai preset puts Sunrise 3 min before the reference table
        // (it bakes in a -3 sunrise offset); cancel it.
        CalcMethod::Dubai => Adjustment::new().sunrise(3).done(),
        _ => TimeAdjustment::default(),
    }
}

/// Rough solar declination (degrees) for a date; only used to decide whether a
/// solar angle is reachable (salah panics when it is not).
fn declination_deg(date: NaiveDate) -> f64 {
    use chrono::Datelike;
    let n = date.ordinal() as f64;
    -23.44 * (2.0 * std::f64::consts::PI / 365.0 * (n + 10.0)).cos()
}

/// Does the sun get `angle` degrees below the horizon at `lat` on `date`
/// (with a safety margin, so salah never sees an unreachable angle)?
fn angle_reachable(angle: f64, lat: f64, date: NaiveDate) -> bool {
    let (phi, delta) = (lat.to_radians(), declination_deg(date).to_radians());
    let denom = phi.cos() * delta.cos();
    if denom.abs() < 1e-6 {
        return false;
    }
    let cos_h = ((-angle).to_radians().sin() - phi.sin() * delta.sin()) / denom;
    cos_h.abs() < if angle <= 1.0 { 0.95 } else { 0.9 }
}

fn raw_times(lat: f64, lon: f64, date: NaiveDate, params: Parameters) -> Option<PrayerTimes> {
    PrayerSchedule::new()
        .on(date)
        .for_location(Coordinates::new(lat, lon))
        .with_configuration(params)
        .calculate()
        .ok()
}

/// Times for one day. Returns `None` where the sun does not rise/set (polar
/// day or night). Where the Fajr/Isha twilight angle is never reached (high
/// latitudes in summer) Fajr/Isha fall back to a fraction of the night
/// (1/7 above 48 degrees, 1/2 otherwise).
pub fn day_times(lat: f64, lon: f64, date: NaiveDate, method: CalcMethod, asr: AsrMethod, ramadan: bool) -> Option<DayTimes> {
    let mut params = params_for(method, asr);
    let days = [date, date.succ_opt()?, date.succ_opt()?.succ_opt()?];
    let all = |angle: f64| days.iter().all(|d| angle_reachable(angle, lat, *d));
    if !all(1.0) {
        return None; // polar day/night: no sunrise or sunset
    }
    let fajr_fallback = !all(params.fajr_angle);
    let isha_fallback = params.isha_interval == 0 && !all(params.isha_angle);
    if fajr_fallback {
        params.fajr_angle = 0.0;
    }
    if isha_fallback {
        params.isha_angle = 0.0;
    }
    if params.maghrib_angle > 0.0 && !all(params.maghrib_angle) {
        params.maghrib_angle = 0.0;
    }
    let t = raw_times(lat, lon, date, params)?;
    let maghrib = t.time(Prayer::Maghrib);
    let sunrise = t.time(Prayer::Sunrise);
    let (mut fajr, mut isha) = (t.time(Prayer::Fajr), t.time(Prayer::Isha));
    if fajr_fallback || isha_fallback {
        let portion = if lat.abs() > 48.0 { 1.0 / 7.0 } else { 0.5 };
        let night = raw_times(lat, lon, days[1], params)?.time(Prayer::Sunrise) - maghrib;
        let part = Duration::seconds((night.num_seconds() as f64 * portion) as i64);
        if fajr_fallback {
            fajr = sunrise - part + Duration::minutes(params.time_adjustments(Prayer::Fajr));
        }
        if isha_fallback {
            isha = maghrib + part + Duration::minutes(params.time_adjustments(Prayer::Isha));
        }
    }
    if ramadan && method == CalcMethod::UmmAlQura {
        isha = maghrib + Duration::minutes(120);
    }
    Some(DayTimes {
        date,
        times: [
            (Slot::Fajr, fajr),
            (Slot::Sunrise, sunrise),
            (Slot::Dhuhr, t.time(Prayer::Dhuhr)),
            (Slot::Asr, t.time(Prayer::Asr)),
            (Slot::Maghrib, maghrib),
            (Slot::Isha, isha),
        ],
    })
}

/// First slot strictly after `now`; past Isha it is tomorrow's Fajr.
pub fn next_slot(now: DateTime<Utc>, today: &DayTimes, tomorrow: &DayTimes) -> (Slot, DateTime<Utc>) {
    today
        .times
        .iter()
        .find(|(_, t)| *t > now)
        .copied()
        .unwrap_or(tomorrow.times[0])
}

pub fn countdown_text(slot: Slot, minutes_left: i64) -> String {
    let m = minutes_left.max(0);
    if m >= 60 {
        format!("{} {}h {:02}m", slot.en(), m / 60, m % 60)
    } else {
        format!("{} {}m", slot.en(), m)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn d(y: i32, m: u32, dd: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, dd).unwrap()
    }

    /// Local HH:MM strings -> expected UTC instants; each computed time must be within 2 min.
    fn check(lat: f64, lon: f64, date: NaiveDate, m: CalcMethod, a: AsrMethod, ramadan: bool, off: i64, exp: [&str; 6]) {
        let dt = day_times(lat, lon, date, m, a, ramadan).expect("times");
        for (i, (slot, got)) in dt.times.iter().enumerate() {
            assert_eq!(*slot, Slot::ALL[i]);
            let (h, mi) = exp[i].split_once(':').unwrap();
            let local = date.and_hms_opt(h.parse().unwrap(), mi.parse().unwrap(), 0).unwrap().and_utc();
            let want = local - Duration::hours(off);
            let diff = (*got - want).num_seconds().abs();
            assert!(diff <= 120, "{:?} {:?}: got {} want {} (local {}) diff {}s", m, slot, got, want, exp[i], diff);
        }
    }

    const STD: AsrMethod = AsrMethod::Standard;

    #[test]
    fn amman_jordan() {
        check(31.9539, 35.9106, d(2026, 12, 2), CalcMethod::Jordan, STD, false, 3, ["05:53", "07:19", "12:26", "15:13", "17:37", "18:58"]);
    }
    #[test]
    fn dubai_uae() {
        check(25.2048, 55.2708, d(2026, 12, 2), CalcMethod::Dubai, STD, false, 4, ["05:26", "06:48", "12:11", "15:09", "17:32", "18:50"]);
    }
    #[test]
    fn makkah_umm_al_qura() {
        check(21.4225, 39.8262, d(2026, 12, 2), CalcMethod::UmmAlQura, STD, false, 3, ["05:22", "06:42", "12:10", "15:17", "17:38", "19:08"]);
    }
    #[test]
    fn makkah_ramadan_isha() {
        check(21.4225, 39.8262, d(2026, 3, 1), CalcMethod::UmmAlQura, STD, true, 3, ["05:25", "06:41", "12:33", "15:54", "18:25", "20:25"]);
    }
    #[test]
    fn cairo_egyptian() {
        check(30.0444, 31.2357, d(2026, 12, 2), CalcMethod::Egyptian, STD, false, 2, ["05:02", "06:34", "11:44", "14:36", "16:55", "18:17"]);
    }
    #[test]
    fn karachi_hanafi() {
        check(24.8607, 67.0011, d(2026, 12, 2), CalcMethod::Karachi, AsrMethod::Hanafi, false, 5, ["05:40", "07:00", "12:21", "16:07", "17:42", "19:03"]);
    }
    #[test]
    fn istanbul_turkey() {
        check(41.0082, 28.9784, d(2026, 12, 2), CalcMethod::Turkey, STD, false, 3, ["06:32", "08:03", "12:58", "15:22", "17:43", "19:09"]);
    }
    #[test]
    fn london_mwl() {
        check(51.5074, -0.1278, d(2026, 12, 2), CalcMethod::MuslimWorldLeague, STD, false, 0, ["05:43", "07:45", "11:50", "13:38", "15:54", "17:50"]);
    }

    #[test]
    fn default_method_table() {
        assert_eq!(default_method("JO"), (CalcMethod::Jordan, AsrMethod::Standard));
        assert_eq!(default_method("TR"), (CalcMethod::Turkey, AsrMethod::Standard));
        assert_eq!(default_method("PK"), (CalcMethod::Karachi, AsrMethod::Hanafi));
        assert_eq!(default_method("ZZ"), (CalcMethod::MuslimWorldLeague, AsrMethod::Standard));
    }

    fn amman(date: NaiveDate) -> DayTimes {
        day_times(31.9539, 35.9106, date, CalcMethod::Jordan, STD, false).unwrap()
    }
    fn local(date: NaiveDate, h: u32, m: u32) -> DateTime<Utc> {
        Utc.from_utc_datetime(&date.and_hms_opt(h, m, 0).unwrap()) - Duration::hours(3)
    }

    #[test]
    fn next_after_isha_is_tomorrows_fajr() {
        let (t, tm) = (amman(d(2026, 12, 2)), amman(d(2026, 12, 3)));
        let (slot, at) = next_slot(local(d(2026, 12, 2), 20, 0), &t, &tm);
        assert_eq!(slot, Slot::Fajr);
        assert_eq!(at, tm.times[0].1);
    }

    #[test]
    fn next_before_fajr_is_todays_fajr() {
        let (t, tm) = (amman(d(2026, 12, 2)), amman(d(2026, 12, 3)));
        let (slot, at) = next_slot(local(d(2026, 12, 2), 3, 0), &t, &tm);
        assert_eq!(slot, Slot::Fajr);
        assert_eq!(at, t.times[0].1);
    }

    #[test]
    fn sunrise_counts_as_next_after_fajr() {
        let (t, tm) = (amman(d(2026, 12, 2)), amman(d(2026, 12, 3)));
        let (slot, _) = next_slot(local(d(2026, 12, 2), 6, 30), &t, &tm);
        assert_eq!(slot, Slot::Sunrise);
    }

    #[test]
    fn countdown_text_formats() {
        assert_eq!(countdown_text(Slot::Asr, 72), "Asr 1h 12m");
        assert_eq!(countdown_text(Slot::Asr, 42), "Asr 42m");
        assert_eq!(countdown_text(Slot::Fajr, 60), "Fajr 1h 00m");
        assert_eq!(countdown_text(Slot::Isha, 0), "Isha 0m");
    }

    #[test]
    fn high_latitude_summer_has_ordered_times() {
        let dt = day_times(64.1466, -21.9426, d(2026, 6, 21), CalcMethod::MuslimWorldLeague, STD, false).expect("some");
        for w in dt.times.windows(2) {
            assert!(w[0].1 < w[1].1, "{:?} {} !< {:?} {}", w[0].0, w[0].1, w[1].0, w[1].1);
        }
    }

    #[test]
    fn never_panics_across_latitudes_and_seasons() {
        for lat in (-80..=80).step_by(4) {
            for (m, dd) in [(3, 20), (6, 21), (9, 22), (12, 21)] {
                for method in [CalcMethod::MuslimWorldLeague, CalcMethod::UmmAlQura, CalcMethod::Tehran, CalcMethod::Turkey] {
                    let _ = day_times(lat as f64, 10.0, d(2026, m, dd), method, STD, false);
                }
            }
        }
    }
}
