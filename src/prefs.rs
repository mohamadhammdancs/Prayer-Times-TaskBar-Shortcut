//! The user's prayer settings: city, method, Asr method, notifications, clock and language.
//! Stored as values under the app's settings key (HKCU).

use crate::install::{HKCU, create};
use crate::prayer::{AsrMethod, CalcMethod, default_method};
use crate::util::{reg_get_dword, reg_get_string};

/// The language of the user interface (`i18n`): English or Arabic.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Lang {
    #[default]
    En,
    Ar,
}

#[derive(Clone, PartialEq, Debug)]
pub struct SavedCity {
    pub name: String,
    pub country: String,
    pub lat: f64,
    pub lon: f64,
}

#[derive(Clone, PartialEq, Debug)]
pub struct PrayerPrefs {
    /// None until chosen.
    pub city: Option<SavedCity>,
    /// None = automatic from the city's country.
    pub method: Option<CalcMethod>,
    /// None = automatic from the city's country.
    pub asr: Option<AsrMethod>,
    /// One per prayer, in `Slot::ALL` order.
    pub notify: [bool; 6],
    pub clock24: bool,
    pub language: Lang,
}

impl Lang {
    fn key(self) -> &'static str {
        match self {
            Lang::En => "en",
            Lang::Ar => "ar",
        }
    }
    fn from_key(s: &str) -> Option<Lang> {
        match s {
            "en" => Some(Lang::En),
            "ar" => Some(Lang::Ar),
            _ => None,
        }
    }
    /// Arabic when Windows' display language is Arabic, else English.
    pub fn from_windows() -> Lang {
        // Primary language id of the UI language; LANG_ARABIC = 0x01.
        let id = unsafe { windows::Win32::Globalization::GetUserDefaultUILanguage() };
        if id & 0x3FF == 0x01 { Lang::Ar } else { Lang::En }
    }
}

pub const DEFAULT_NOTIFY: [bool; 6] = [true, false, true, true, true, true];

// Value names under the settings key.
const CITY: &str = "City";
const COUNTRY: &str = "CityCountry";
const LAT: &str = "CityLat";
const LON: &str = "CityLon";
const METHOD: &str = "Method";
const ASR: &str = "AsrMethod";
const NOTIFY: &str = "Notify";
const CLOCK24: &str = "Clock24";
const LANGUAGE: &str = "Language";

/// The prefs stored under `key`; defaults for whatever is missing or unreadable.
pub fn load(key: &str) -> PrayerPrefs {
    let s = |name| reg_get_string(key, name);
    let coord = |name| s(name).and_then(|v| v.parse::<f64>().ok()).filter(|v| v.is_finite());
    let city = match (s(CITY), coord(LAT), coord(LON)) {
        (Some(name), Some(lat), Some(lon)) if !name.is_empty() && lat.abs() <= 90.0 && lon.abs() <= 180.0 => {
            Some(SavedCity { name, country: s(COUNTRY).unwrap_or_default(), lat, lon })
        }
        _ => None,
    };
    let notify = match reg_get_dword(key, NOTIFY) {
        Some(bits) => std::array::from_fn(|i| bits & (1 << i) != 0),
        None => DEFAULT_NOTIFY,
    };
    PrayerPrefs {
        city,
        method: s(METHOD).and_then(|v| CalcMethod::from_key(&v)),
        asr: s(ASR).and_then(|v| AsrMethod::from_key(&v)),
        notify,
        clock24: reg_get_dword(key, CLOCK24).is_none_or(|v| v != 0),
        language: s(LANGUAGE).and_then(|v| Lang::from_key(&v)).unwrap_or_else(Lang::from_windows),
    }
}

/// Writes `p` under `key` (automatic method / no city: those values are removed).
pub fn save(key: &str, p: &PrayerPrefs) {
    let Some(k) = create(HKCU, key) else { return };
    match &p.city {
        Some(c) => {
            k.set_string(CITY, &c.name);
            k.set_string(COUNTRY, &c.country);
            k.set_string(LAT, &c.lat.to_string());
            k.set_string(LON, &c.lon.to_string());
        }
        None => {
            for name in [CITY, COUNTRY, LAT, LON] {
                k.delete_value(name);
            }
        }
    }
    match p.method {
        Some(m) => k.set_string(METHOD, m.key()),
        None => k.delete_value(METHOD),
    };
    match p.asr {
        Some(a) => k.set_string(ASR, a.key()),
        None => k.delete_value(ASR),
    };
    let bits = p.notify.iter().enumerate().fold(0u32, |acc, (i, on)| acc | ((*on as u32) << i));
    k.set_dword(NOTIFY, bits);
    k.set_dword(CLOCK24, p.clock24 as u32);
    k.set_string(LANGUAGE, p.language.key());
}

impl PrayerPrefs {
    /// The method and Asr method in use: the chosen ones, else the city's country's defaults.
    /// None until a city is chosen.
    pub fn effective(&self) -> Option<(CalcMethod, AsrMethod)> {
        let city = self.city.as_ref()?;
        let (m, a) = default_method(&city.country);
        Some((self.method.unwrap_or(m), self.asr.unwrap_or(a)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::install::delete_tree;

    const TEST_KEY: &str = r"Software\PrayerBar\Test";
    /// Both tests use the same key: one at a time.
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[test]
    fn prefs_round_trip() {
        let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        delete_tree(HKCU, TEST_KEY);
        let p = PrayerPrefs {
            city: Some(SavedCity { name: "Amman".into(), country: "JO".into(), lat: 31.9539, lon: 35.9106 }),
            method: Some(CalcMethod::Egyptian),
            asr: Some(AsrMethod::Hanafi),
            notify: [false, true, false, true, false, true],
            clock24: false,
            language: Lang::Ar,
        };
        save(TEST_KEY, &p);
        let back = load(TEST_KEY);
        // Back to automatic: the stored method values go.
        let auto = PrayerPrefs { method: None, asr: None, ..p.clone() };
        save(TEST_KEY, &auto);
        let back_auto = load(TEST_KEY);
        delete_tree(HKCU, TEST_KEY);
        assert_eq!(back, p);
        assert_eq!(back_auto, auto);
        assert_eq!(back_auto.effective(), Some((CalcMethod::Jordan, AsrMethod::Standard)));
    }

    #[test]
    fn prefs_defaults() {
        let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        delete_tree(HKCU, TEST_KEY);
        let p = load(TEST_KEY);
        delete_tree(HKCU, TEST_KEY);
        assert_eq!(p.city, None);
        assert_eq!(p.method, None);
        assert_eq!(p.asr, None);
        assert_eq!(p.notify, [true, false, true, true, true, true]);
        assert!(p.clock24);
        assert_eq!(p.effective(), None);
    }
}
