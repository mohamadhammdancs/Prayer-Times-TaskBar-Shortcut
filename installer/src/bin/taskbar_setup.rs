//! PrayerBar setup: install, update, reinstall, downgrade or uninstall the taskbar
//! edition, with a window, or silently with /S.
#![windows_subsystem = "windows"]

#[path = "../setup.rs"]
mod setup;
#[path = "../window.rs"]
mod window;

const PAYLOAD: &[u8] = include_bytes!(concat!(env!("BH_PAYLOAD_DIR"), "/prayerbar.exe"));

fn main() {
    let ed = prayerbar::install::TASKBAR;
    let o = setup::parse_opts(std::env::args().skip(1));
    // The language chosen in the program, else Windows' own.
    prayerbar::i18n::set_language(&prayerbar::util::reg_get_string(ed.settings_key, "Language").unwrap_or_default());
    let code = if o.silent { setup::run_silent(&ed, PAYLOAD, &o) } else { window::run(ed, PAYLOAD, &o) };
    std::process::exit(code);
}
