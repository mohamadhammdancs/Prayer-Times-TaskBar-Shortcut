//! Prayer time calculation (pure): methods, per-country defaults, next-prayer countdown.

use chrono::{DateTime, Duration, NaiveDate, Utc};
use salah::prelude::*;
use salah::HighLatitudeRule;
use crate::i18n::n_;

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

impl CalcMethod {
    pub const ALL: [CalcMethod; 13] = [
        CalcMethod::Jordan, CalcMethod::Dubai, CalcMethod::UmmAlQura, CalcMethod::Egyptian, CalcMethod::Karachi,
        CalcMethod::Turkey, CalcMethod::MuslimWorldLeague, CalcMethod::NorthAmerica, CalcMethod::Kuwait,
        CalcMethod::Qatar, CalcMethod::Singapore, CalcMethod::Tehran, CalcMethod::MoonsightingCommittee,
    ];
    /// Stable name stored in the registry.
    pub fn key(self) -> &'static str {
        match self {
            CalcMethod::Jordan => "Jordan",
            CalcMethod::Dubai => "Dubai",
            CalcMethod::UmmAlQura => "UmmAlQura",
            CalcMethod::Egyptian => "Egyptian",
            CalcMethod::Karachi => "Karachi",
            CalcMethod::Turkey => "Turkey",
            CalcMethod::MuslimWorldLeague => "MuslimWorldLeague",
            CalcMethod::NorthAmerica => "NorthAmerica",
            CalcMethod::Kuwait => "Kuwait",
            CalcMethod::Qatar => "Qatar",
            CalcMethod::Singapore => "Singapore",
            CalcMethod::Tehran => "Tehran",
            CalcMethod::MoonsightingCommittee => "MoonsightingCommittee",
        }
    }
    pub fn from_key(s: &str) -> Option<CalcMethod> {
        CalcMethod::ALL.into_iter().find(|m| m.key() == s)
    }
    /// English name shown to the user (translated with `tr`).
    pub fn label(self) -> &'static str {
        match self {
            CalcMethod::Jordan => n_("Jordan (Awqaf)"),
            CalcMethod::Dubai => n_("Dubai (IACAD)"),
            CalcMethod::UmmAlQura => n_("Umm al-Qura"),
            CalcMethod::Egyptian => n_("Egyptian General Authority"),
            CalcMethod::Karachi => n_("Karachi (Islamic Sciences)"),
            CalcMethod::Turkey => n_("Turkey (Diyanet)"),
            CalcMethod::MuslimWorldLeague => n_("Muslim World League"),
            CalcMethod::NorthAmerica => n_("ISNA (North America)"),
            CalcMethod::Kuwait => n_("Kuwait"),
            CalcMethod::Qatar => n_("Qatar"),
            CalcMethod::Singapore => n_("Singapore (MUIS)"),
            CalcMethod::Tehran => n_("Tehran"),
            CalcMethod::MoonsightingCommittee => n_("Moonsighting Committee"),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum AsrMethod {
    Standard,
    Hanafi,
}

impl AsrMethod {
    pub fn key(self) -> &'static str {
        match self {
            AsrMethod::Standard => "Standard",
            AsrMethod::Hanafi => "Hanafi",
        }
    }
    pub fn from_key(s: &str) -> Option<AsrMethod> {
        [AsrMethod::Standard, AsrMethod::Hanafi].into_iter().find(|a| a.key() == s)
    }
    /// English name shown to the user ("Asr standard").
    pub fn label(self) -> &'static str {
        match self {
            AsrMethod::Standard => n_("standard"),
            AsrMethod::Hanafi => n_("Hanafi"),
        }
    }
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
    // Aladhan default: clamp Fajr/Isha to angle/60 of the night.
    p.high_latitude_rule = HighLatitudeRule::TwilightAngle;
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
        // salah's Dubai preset bakes in sunrise -3 and asr +3; the Aladhan reference
        // (Dec 2 and May 31) wants neither (summer Asr was 4 min late), so cancel both.
        CalcMethod::Dubai => Adjustment::new().sunrise(3).asr(-3).done(),
        // salah's MC preset adds dhuhr +5 and maghrib +3; Aladhan method 15 has
        // neither (2026 London and Sydney tables were exactly 5 / 3 min apart).
        CalcMethod::MoonsightingCommittee => Adjustment::new().dhuhr(-5).maghrib(-3).done(),
        _ => TimeAdjustment::default(),
    }
}

/// Why salah could not produce times.
enum Fail {
    /// A sun angle is never reached (twilight angle, or sunrise/sunset in polar regions).
    Angle,
    /// Anything else: must never trigger the high-latitude fallback.
    Other,
}

fn raw_times(lat: f64, lon: f64, date: NaiveDate, params: Parameters) -> Result<PrayerTimes, Fail> {
    PrayerSchedule::new()
        .on(date)
        .for_location(Coordinates::new(lat, lon))
        .with_configuration(params)
        .calculate()
        .map_err(|e| {
            if e.starts_with("ANGLE") {
                Fail::Angle
            } else {
                #[cfg(debug_assertions)]
                eprintln!("prayer: non-angle failure at {lat},{lon} {date}: {e}");
                Fail::Other
            }
        })
}

/// Times for the local calendar day `date` (in `utc_offset_minutes`), or `None` when they cannot be given sensibly:
/// the sun does not rise/set (polar day or night), or the six times do not
/// come out strictly increasing (extreme latitudes).
///
/// Where a Fajr/Isha twilight angle is never reached (high latitudes in
/// summer) the angle-based high-latitude rule is used: Fajr = sunrise and
/// Isha = sunset, moved by (angle / 60) of the night, based on the unadjusted
/// sunrise/sunset; the method's own Fajr/Isha adjustments are added after.
/// Moonsighting Committee never needs this: its Fajr/Isha are its own seasonal
/// twilight times (vendored salah patch), which exist at every latitude with a sunrise.
pub fn day_times(lat: f64, lon: f64, date: NaiveDate, utc_offset_minutes: i32, method: CalcMethod, asr: AsrMethod, ramadan: bool) -> Option<DayTimes> {
    // salah works on UTC dates and returns one transit per UTC date. Near the
    // antimeridian (transit close to 00:00 UTC) that mislabels days: the local day
    // can be the previous/next salah date, a UTC date can hold two transits, and
    // folded night lengths break. So: pick the salah date whose Dhuhr falls on
    // `date` in the given offset (date, date-1, date+1); if none works, repeat
    // with the longitude moved 15 degrees east/west (moves the transit by exactly
    // one hour, well away from 00:00 UTC) and shift the times back by that hour.
    let off = Duration::minutes(utc_offset_minutes as i64);
    [0i64, 1, -1].into_iter().find_map(|shift_hours| {
        // longitude moved by 15 deg * shift_hours east; events then come that much earlier
        let lon_eff = lon + 15.0 * shift_hours as f64;
        let back = Duration::hours(shift_hours);
        [0i64, -1, 1].into_iter().find_map(|delta| {
            let s = date.checked_add_signed(Duration::days(delta))?;
            let mut dt = day_times_at(lat, lon_eff, s, method, asr, ramadan)?;
            for (_, t) in dt.times.iter_mut() {
                *t += back;
            }
            if (dt.times[2].1 + off).date_naive() != date {
                return None;
            }
            dt.date = date;
            Some(dt)
        })
    })
}

fn day_times_at(lat: f64, lon: f64, date: NaiveDate, method: CalcMethod, asr: AsrMethod, ramadan: bool) -> Option<DayTimes> {
    let params = params_for(method, asr);
    let with = |f: f64, i: f64, m: f64| {
        let mut p = params;
        p.fajr_angle = f;
        p.isha_angle = i;
        p.maghrib_angle = m;
        p
    };
    let (f, i, m) = (params.fajr_angle, params.isha_angle, params.maghrib_angle);

    // `Other` failures (never an unreachable angle) give None, never the fallback.
    let (t, fajr_fb, isha_fb) = match raw_times(lat, lon, date, params) {
        Ok(t) => (t, false, false),
        Err(Fail::Other) => return None,
        Err(Fail::Angle) => {
            // Which angle is unreachable? Probe with the others neutralised.
            raw_times(lat, lon, date, with(0.0, 0.0, 0.0)).ok()?; // else polar: no sunrise/sunset
            let fajr_fb = match raw_times(lat, lon, date, with(f, 0.0, 0.0)) {
                Ok(_) => false,
                Err(Fail::Angle) => true,
                Err(Fail::Other) => return None,
            };
            let isha_fb = match raw_times(lat, lon, date, with(0.0, i, 0.0)) {
                Ok(_) => false,
                Err(Fail::Angle) => true,
                Err(Fail::Other) => return None,
            };
            let (fa, ia) = (if fajr_fb { 0.0 } else { f }, if isha_fb { 0.0 } else { i });
            let t = raw_times(lat, lon, date, with(fa, ia, m)).or_else(|_| raw_times(lat, lon, date, with(fa, ia, 0.0))).ok()?;
            (t, fajr_fb, isha_fb)
        }
    };
    let maghrib = t.time(Prayer::Maghrib);
    let sunrise = t.time(Prayer::Sunrise);
    let (mut fajr, mut isha) = (t.time(Prayer::Fajr), t.time(Prayer::Isha));
    if fajr_fb || isha_fb {
        let mut bare = with(0.0, 0.0, 0.0);
        bare.adjustments = TimeAdjustment::default();
        bare.method_adjustments = TimeAdjustment::default();
        let today = raw_times(lat, lon, date, bare).ok()?;
        let tomorrow = raw_times(lat, lon, date.succ_opt()?, bare).ok()?;
        let (sunrise0, sunset0) = (today.time(Prayer::Sunrise), today.time(Prayer::Maghrib));
        let night = Duration::seconds((tomorrow.time(Prayer::Sunrise) - sunset0).num_seconds().rem_euclid(86_400));
        let part = |angle: f64| Duration::seconds((night.num_seconds() as f64 * angle / 60.0) as i64);
        if fajr_fb {
            fajr = sunrise0 - part(f) + Duration::minutes(params.time_adjustments(Prayer::Fajr));
        }
        if isha_fb {
            isha = sunset0 + part(i) + Duration::minutes(params.time_adjustments(Prayer::Isha));
        }
    }
    if ramadan && method == CalcMethod::UmmAlQura {
        isha = maghrib + Duration::minutes(120);
    }
    let times = [
        (Slot::Fajr, fajr),
        (Slot::Sunrise, sunrise),
        (Slot::Dhuhr, t.time(Prayer::Dhuhr)),
        (Slot::Asr, t.time(Prayer::Asr)),
        (Slot::Maghrib, maghrib),
        (Slot::Isha, isha),
    ];
    if !times.windows(2).all(|w| w[0].1 < w[1].1) {
        return None;
    }
    Some(DayTimes { date, times })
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
        let dt = day_times(lat, lon, date, (off * 60) as i32, m, a, ramadan).expect("times");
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
        day_times(31.9539, 35.9106, date, 180, CalcMethod::Jordan, STD, false).unwrap()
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
        let dt = day_times(64.1466, -21.9426, d(2026, 6, 21), 0, CalcMethod::MuslimWorldLeague, STD, false).expect("some");
        for w in dt.times.windows(2) {
            assert!(w[0].1 < w[1].1, "{:?} {} !< {:?} {}", w[0].0, w[0].1, w[1].0, w[1].1);
        }
    }

    #[test]
    fn milan_mwl_june() {
        check(45.4642, 9.19, d(2026, 6, 21), CalcMethod::MuslimWorldLeague, STD, false, 2, ["03:05", "05:35", "13:25", "17:35", "21:15", "23:37"]);
    }
    #[test]
    fn london_mwl_may() {
        check(51.5074, -0.1278, d(2026, 5, 8), CalcMethod::MuslimWorldLeague, STD, false, 1, ["02:42", "05:20", "12:57", "17:04", "20:35", "23:04"]);
    }

    const ALL_METHODS: [CalcMethod; 13] = [
        CalcMethod::Jordan, CalcMethod::Dubai, CalcMethod::UmmAlQura, CalcMethod::Egyptian, CalcMethod::Karachi,
        CalcMethod::Turkey, CalcMethod::MuslimWorldLeague, CalcMethod::NorthAmerica, CalcMethod::Kuwait,
        CalcMethod::Qatar, CalcMethod::Singapore, CalcMethod::Tehran, CalcMethod::MoonsightingCommittee,
    ];

    /// Exhaustive: every day of 2026 x lat -89..89 step 0.5 x all methods x both madhabs.
    /// Must never panic (panic=abort in release) and every Some must be strictly increasing.
    #[test]
    fn exhaustive_no_panic_and_ordered() {
        let (mut some, mut none) = (0u64, 0u64);
        for day in 0..365 {
            let date = d(2026, 1, 1) + Duration::days(day);
            for step in -178..=178 {
                let lat = step as f64 * 0.5;
                for m in ALL_METHODS {
                    for a in [AsrMethod::Standard, AsrMethod::Hanafi] {
                        match day_times(lat, 10.0, date, 60, m, a, false) {
                            Some(dt) => {
                                some += 1;
                                for w in dt.times.windows(2) {
                                    assert!(w[0].1 < w[1].1, "{lat} {date} {m:?} {a:?}: {:?} !< {:?}", w[0], w[1]);
                                }
                            }
                            None => none += 1,
                        }
                    }
                }
            }
        }
        eprintln!("exhaustive: {some} Some, {none} None");
    }

    #[test]
    fn dubai_may31_regression() {
        // Fajr used to come out 96 min early (24:00 rollover bug in salah).
        check(25.2048, 55.2708, d(2026, 5, 31), CalcMethod::Dubai, STD, false, 4, ["04:00", "05:29", "12:20", "15:40", "19:07", "20:33"]);
    }

    // New York, method 2 (ISNA): days where a time lands at ~24:00 UTC.
    const NY: (f64, f64) = (40.7128, -74.006);
    #[test]
    fn new_york_isha_at_midnight_utc_winter() {
        check(NY.0, NY.1, d(2026, 2, 27), CalcMethod::NorthAmerica, STD, false, -5, ["05:18", "06:33", "12:09", "15:15", "17:45", "19:00"]);
    }
    #[test]
    fn new_york_isha_at_midnight_utc_september() {
        check(NY.0, NY.1, d(2026, 9, 26), CalcMethod::NorthAmerica, STD, false, -4, ["05:32", "06:48", "12:47", "16:10", "18:46", "20:01"]);
    }
    #[test]
    fn new_york_maghrib_at_midnight_utc_may() {
        check(NY.0, NY.1, d(2026, 5, 8), CalcMethod::NorthAmerica, STD, false, -4, ["04:18", "05:46", "12:53", "16:46", "19:59", "21:27"]);
    }

    /// Longitudes every 15 deg, |lat| <= 45, every day of 2026, every method:
    /// always Some and strictly increasing (catches the 24:00 UTC rollover class of bugs).
    #[test]
    fn longitude_sweep_always_some_and_ordered() {
        for day in 0..365 {
            let date = d(2026, 1, 1) + Duration::days(day);
            for lon in (-180..=165).step_by(15) {
                for lat in (-45..=45).step_by(5) {
                    for m in ALL_METHODS {
                        let dt = day_times(lat as f64, lon as f64, date, (lon as f64 / 15.0).round() as i32 * 60, m, STD, false)
                            .unwrap_or_else(|| panic!("None at {lat},{lon} {date} {m:?}"));
                        for w in dt.times.windows(2) {
                            assert!(w[0].1 < w[1].1, "{lat},{lon} {date} {m:?}: {:?} !< {:?}", w[0], w[1]);
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn suva_fiji_local_day() {
        check(-18.1416, 178.4419, d(2026, 10, 15), CalcMethod::MuslimWorldLeague, STD, false, 12, ["04:24", "05:38", "11:52", "15:11", "18:07", "19:17"]);
    }
    #[test]
    fn apia_samoa_local_day() {
        check(-13.8333, -171.75, d(2026, 10, 15), CalcMethod::MuslimWorldLeague, STD, false, 13, ["04:48", "06:01", "12:13", "15:25", "18:25", "19:33"]);
    }

    // Moonsighting Committee (Aladhan method 15). In London's summer 18 deg is never
    // reached; MC must then use its own seasonal twilight, not the angle/60 rule.
    const LONDON: (f64, f64) = (51.5074, -0.1278);
    #[test]
    fn london_moonsighting_june() {
        check(LONDON.0, LONDON.1, d(2026, 6, 21), CalcMethod::MoonsightingCommittee, STD, false, 1, ["02:43", "04:43", "13:02", "17:25", "21:22", "22:42"]);
    }
    #[test]
    fn london_moonsighting_may() {
        check(LONDON.0, LONDON.1, d(2026, 5, 22), CalcMethod::MoonsightingCommittee, STD, false, 1, ["03:09", "04:59", "12:57", "17:13", "20:56", "22:07"]);
    }
    #[test]
    fn sydney_moonsighting_october() {
        // Southern hemisphere after late June: salah's days_since_solstice used to overflow.
        check(-33.8688, 151.2093, d(2026, 10, 15), CalcMethod::MoonsightingCommittee, STD, false, 11, ["04:43", "06:14", "12:41", "16:17", "19:08", "20:21"]);
    }

    #[test]
    fn edinburgh_moonsighting_above_55() {
        // lat >= 55: salah's MC 1/7-of-night branch. Aladhan method 15, times in UTC.
        let (lat, lon) = (55.9533, -3.1883);
        let m = CalcMethod::MoonsightingCommittee;
        check(lat, lon, d(2026, 6, 21), m, STD, false, 0, ["01:22", "03:26", "12:15", "16:47", "21:03", "22:24"]);
        check(lat, lon, d(2026, 12, 15), m, STD, false, 0, ["06:55", "08:38", "12:08", "13:26", "15:38", "17:17"]);
        check(lat, lon, d(2026, 3, 21), m, STD, false, 0, ["04:38", "06:13", "12:20", "15:32", "18:28", "19:45"]);
    }

    /// Consecutive-day Fajr and Isha (compared in UTC, so DST days do not count)
    /// move by at most `max_min` minutes, from `from` for `days` days.
    fn assert_mc_continuity(lat: f64, lon: f64, off_min: i32, from: NaiveDate, days: i64, max_min: i64) {
        let mut prev: Option<(DateTime<Utc>, DateTime<Utc>)> = None;
        for day in 0..days {
            let date = from + Duration::days(day);
            let dt = day_times(lat, lon, date, off_min, CalcMethod::MoonsightingCommittee, STD, false)
                .unwrap_or_else(|| panic!("None {lat},{lon} {date}"));
            let (fajr, isha) = (dt.times[0].1, dt.times[5].1);
            if let Some((pf, pi)) = prev {
                for (name, now, before) in [("Fajr", fajr, pf), ("Isha", isha, pi)] {
                    let step = (now - before - Duration::hours(24)).num_seconds().abs();
                    assert!(step <= max_min * 60, "{lat},{lon} {date} {name}: step {step}s ({before} -> {now})");
                }
            }
            prev = Some((fajr, isha));
        }
    }

    #[test]
    fn london_moonsighting_continuity_2026() {
        assert_mc_continuity(LONDON.0, LONDON.1, 0, d(2026, 1, 1), 365, 10);
    }

    #[test]
    fn southern_moonsighting_continuity_across_new_year() {
        // Sydney, Nuku'alofa, Chatham (+13:45): Dec 2025 through Jan 2027, incl. both Jan 1 steps.
        for (lat, lon, off) in [(-33.8688, 151.2093, 11 * 60), (-21.1394, -175.2018, 13 * 60), (-43.9535, -176.5597, 13 * 60 + 45)] {
            assert_mc_continuity(lat, lon, off, d(2025, 12, 1), 427, 10);
        }
    }

    /// Dhuhr stays on the requested local day and advances ~24 h per day across the date line.
    #[test]
    fn date_line_continuity() {
        let places = [(-18.1416, 178.4419, 12), (-16.4167, 179.3833, 12), (-13.8333, -171.75, 13), (-21.1394, -175.2018, 13)];
        for (lat, lon, h) in places {
            let mut prev: Option<DateTime<Utc>> = None;
            for day in 0..365 {
                let date = d(2026, 1, 1) + Duration::days(day);
                let dt = day_times(lat, lon, date, h * 60, CalcMethod::MuslimWorldLeague, STD, false)
                    .unwrap_or_else(|| panic!("None {lat},{lon} {date}"));
                let dhuhr = dt.times[2].1;
                assert_eq!((dhuhr + Duration::hours(h as i64)).date_naive(), date, "{lat},{lon} {date}");
                assert_eq!(dt.date, date);
                if let Some(p) = prev {
                    let diff = (dhuhr - p - Duration::hours(24)).num_seconds().abs();
                    assert!(diff <= 120, "{lat},{lon} {date}: dhuhr step off by {diff}s");
                }
                prev = Some(dhuhr);
            }
        }
    }
}
