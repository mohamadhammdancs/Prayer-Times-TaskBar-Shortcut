//! PrayerBar: prayer times on the Windows taskbar. Built on BatteryHub (a Rust recode of
//! github.com/krisgfx9/Wireless-Device-Battery-Monitor, C++, GPL-3.0).
//! Shared core: the strip's entry model, settings, the prayer-time calculation and the GUI helpers.
#![cfg(windows)]

pub mod cardfx;
pub mod cities;
pub mod device;
pub mod gui;
pub mod hijri;
pub mod i18n;
pub mod install;
pub mod notify;
pub mod prayer;
pub mod prefs;
pub mod settings;
pub mod settings_window;
pub mod tray_probe;
pub mod ui;
pub mod update;
pub mod util;
pub mod window_results;

pub use device::{DeviceKind, DeviceStatus};
