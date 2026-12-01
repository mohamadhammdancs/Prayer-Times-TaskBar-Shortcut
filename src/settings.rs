//! Settings storage: values under the app's settings key (HKCU), one subkey per group, one value
//! per entry.
use crate::install::{self as inst, HKCU};

fn sub(settings_key: &str, name: &str) -> String {
    format!(r"{settings_key}\{name}")
}

/// A DWORD value `value` of the group `group`.
pub fn dword(settings_key: &str, group: &str, value: &str) -> Option<u32> {
    let v = inst::open(HKCU, &sub(settings_key, group), false).and_then(|k| k.get(value))?;
    u32::from_str_radix(v.trim_start_matches("0x"), 16).ok()
}

pub fn set_dword(settings_key: &str, group: &str, value: &str, v: u32) -> bool {
    inst::create(HKCU, &sub(settings_key, group)).is_some_and(|k| k.set_dword(value, v))
}
