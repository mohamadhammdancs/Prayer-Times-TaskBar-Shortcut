//! PrayerBar. Runs in the background (the installer can add it to autostart) and draws its
//! entries straight onto the taskbar, left of the notification area; hovering one shows its card.
//! The entries are read again every 30 seconds. Right click opens the menu. When the taskbar
//! cannot host the strip (vertical taskbar, unknown Explorer layout) it falls back to one
//! notification-area icon per entry.
#![windows_subsystem = "windows"]

#[path = "taskbar/tray_space.rs"]
mod tray_space;

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::ffi::c_void;
use std::rc::Rc;
use std::time::Instant;

use prayerbar::cardfx::{BlurScratch, CardBg, CardContent, Layer, compose_card};
use prayerbar::i18n::{n_, tr, trf};
use prayerbar::ui::{self, rgb, split};
use prayerbar::DeviceStatus;
use prayerbar::prefs::{Lang, PrayerPrefs};
use chrono::{DateTime, Local, NaiveDate, Offset, TimeZone, Utc};
use windows::Win32::Foundation::{COLORREF, ERROR_ALREADY_EXISTS, GetLastError, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX2};
use windows::Win32::System::Threading::{CreateMutexW, GetCurrentProcess, OpenProcess, SetProcessWorkingSetSize, WaitForSingleObject, PROCESS_SYNCHRONIZE};
use windows::Win32::UI::HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForWindow, SetProcessDpiAwarenessContext};
use windows::Win32::UI::Input::KeyboardAndMouse::{TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent};
use windows::Win32::UI::Shell::{
    NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIIF_INFO, NIM_ADD, NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW, Shell_NotifyIconW,
};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::w;

const WM_TRAY: u32 = WM_APP + 3;
const WM_UPDATE_CHECKED: u32 = WM_APP + 5;
const WM_UPDATE_DOWNLOADED: u32 = WM_APP + 6;
/// The automatic check's own process ended: its exit code (see update_check_code).
const WM_AUTO_CHECKED: u32 = WM_APP + 11;
const WM_SHOW_UPDATED: u32 = WM_APP + 7;
/// tray_probe found where a secondary taskbar's notification area begins.
const WM_TRAY_PROBED: u32 = WM_APP + 8;

/// How often a popup widget is drawn again in case Windows lost its image.
const REDRAW_EVERY: std::time::Duration = std::time::Duration::from_millis(2_900);

/// Opens the menu a notification-area icon asked for (see WM_TRAY).
const WM_TRAY_MENU: u32 = WM_APP + 32;
/// Opens the settings window (posted, so it runs its own message loop with the app not borrowed).
const WM_OPEN_SETTINGS: u32 = WM_APP + 33;
/// Another window came to the front: copies over a full-screen window step aside at once.
const WM_FOREGROUND: u32 = WM_APP + 20;
// Not exported by the windows crate's WindowsAndMessaging module.
const WM_MOUSELEAVE: u32 = 0x02A3;
const TIMER_POLL: usize = 1;
/// How often the entries are read again (TIMER_POLL).
const POLL_MS: u32 = 30_000;
const TIMER_PLACE: usize = 2;
const TIMER_AUTO_UPDATE: usize = 6;
/// "Update finished" message shortly after the first start of an updated version.
const TIMER_UPDATED: usize = 7;
/// Frames of the hover card's fade / slide (~60 per second while it runs).
const TIMER_CARD: usize = 20;
/// Removes a notification's temporary icon.
const TIMER_NOTIFY: usize = 21;
/// While the mouse is off the strip with the card open: is it on the card, or gone?
const TIMER_AWAY: usize = 22;
/// Frames of entries appearing on or leaving the strip.
const TIMER_SLIDE: usize = 23;
/// Frames of a strip popping in as it appears on a monitor, or out as it leaves one.
const TIMER_MIRROR_IN: usize = 24;
/// Frames of the widget gliding to a new place or height (GLIDE_MS).
const TIMER_GLIDE: usize = 25;
/// The taskbar's items checked again soon after a window opens or closes (its task button comes
/// or goes): LEFT_PROBES times beside the icons, once next to the clock.
const TIMER_LEFT_PROBE: usize = 26;
/// Frames of an entry's text sliding to a new value (LEVEL_MS).
const TIMER_LEVEL: usize = 29;
/// Private memory the widget may keep resident; more is handed back to Windows at once.
const KEEP_RESIDENT: usize = 700 * 1024;
const MEMORY_LOOK: std::time::Duration = std::time::Duration::from_millis(10);
const LEFT_PROBES: u8 = 4;
/// Checks of the taskbar's items after its icons were aligned anew: Explorer moves them (and the
/// weather button) over a second or two.
const ALIGN_PROBES: u8 = 12;
/// How old the taskbar's items may be when checking room for the widget: next to the icons they
/// move all the time; next to the clock only a window opening or closing changes the room (the
/// shell hook marks the answer stale then), so this is only a fallback.
const ROOM_LEFT_AGE: std::time::Duration = std::time::Duration::from_secs(2);
const ROOM_AGE: std::time::Duration = std::time::Duration::from_secs(60);
/// Length of that glide.
const GLIDE_MS: f32 = 260.0;
/// Length of that pop-in.
const MIRROR_IN_MS: f32 = 320.0;
/// An item appearing on the strip first opens its space (the others move aside), then pops in;
/// one leaving pops out, then its space closes. Durations in ms.
const SPACE_MS: f32 = 200.0;
const POP_MS: f32 = 260.0;
/// Items appearing together pop in one after another, this far apart (ms).
const STAGGER_MS: u64 = 70;

/// An item appearing on or leaving the strip.
struct Presence {
    leaving: bool,
    /// When it started (later than now while it waits for its turn).
    at: Instant,
}

impl Presence {
    /// (share of its width it takes 0-1, how far it has popped in 0-1, finished).
    fn frame(&self) -> (f32, f32, bool) {
        let t = self.at.elapsed().as_secs_f32() * 1000.0;
        let ease = |v: f32| {
            let v = v.clamp(0.0, 1.0);
            v * v * (3.0 - 2.0 * v)
        };
        if self.leaving {
            (1.0 - ease((t - POP_MS) / SPACE_MS), 1.0 - (t / POP_MS).clamp(0.0, 1.0), t >= POP_MS + SPACE_MS)
        } else {
            (ease(t / SPACE_MS), ((t - SPACE_MS) / POP_MS).clamp(0.0, 1.0), t >= SPACE_MS + POP_MS)
        }
    }

    /// Turns around halfway (a device that comes back while leaving, or goes while appearing),
    /// from about where it is now.
    fn turn(&mut self, leaving: bool) {
        if self.leaving == leaving {
            return;
        }
        let (f, p, _) = self.frame();
        let t = match (leaving, p > 0.0) {
            (true, true) => POP_MS * (1.0 - p),
            (true, false) => POP_MS + SPACE_MS * (1.0 - f),
            (false, true) => SPACE_MS + POP_MS * p,
            (false, false) => SPACE_MS * f,
        };
        self.leaving = leaving;
        self.at = Instant::now().checked_sub(std::time::Duration::from_secs_f32(t / 1000.0)).unwrap_or_else(Instant::now);
    }
}

/// How long a level on a widget takes to reach a new value (ms).
const LEVEL_MS: f32 = 450.0;

/// A value shown on the widgets and the one before it, since `at`.
struct Change<T> {
    from: T,
    to: T,
    /// It went up.
    up: bool,
    at: Instant,
}

impl<T: PartialEq> Change<T> {
    /// How far it has got, eased (0 to 1).
    fn progress(&self, now: Instant) -> f32 {
        let p = (now.saturating_duration_since(self.at).as_secs_f32() * 1000.0 / LEVEL_MS).min(1.0);
        p * p * (3.0 - 2.0 * p)
    }

    fn going(&self, now: Instant) -> bool {
        self.from != self.to && self.progress(now) < 1.0
    }
}

/// One item on the strip this frame.
#[derive(Clone)]
struct Item {
    /// The entry (as it was last shown, while it leaves).
    dev: Option<DeviceStatus>,
    /// Its place among the visible entries (hit-testing); None while it leaves.
    vis: Option<usize>,
    /// Share of its width it takes, and how far it has popped in.
    f: f32,
    p: f32,
}
/// Notification-area id of a notification (fallback icons use hashes of their keys).
// Temporary notification icons use the high bit, outside the fallback icon ID range.
const NOTIFY_UID: u32 = 0x8000_0000;
const CARD_SHOW_MS: f32 = 160.0;
const CARD_HIDE_MS: f32 = 110.0;
/// How long the mouse may be off both the strip and the card before the card closes.
const CARD_AWAY_MS: u128 = 300;
/// Old and new card blending when the mouse moves to another device (like the taskbar's previews).
const CARD_CROSS_MS: f32 = 130.0;
/// Strongest blur of the card's content during its animations (px at 100 % scaling).
const BLUR_MAX: f32 = 6.0;
/// Automatic update check this long after start-up; when the network is not up yet (e.g. right
/// at sign-in) it is tried again every AUTO_UPDATE_RETRY_MS, at most AUTO_UPDATE_RETRIES times.
const AUTO_UPDATE_DELAY_MS: u32 = 2_000;
const AUTO_UPDATE_RETRY_MS: u32 = 15_000;
const AUTO_UPDATE_RETRIES: u32 = 8;
/// The right-click menu is open or being built: the strip shows no hover card, and — more
/// importantly — must not pop out, hide or move while it owns the menu. A transient "no room"
/// answer used to hide the owner, which dismissed the menu and left the widget seemingly dead
/// until the next placement tick put it back.
static MENU_OPEN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Guards `MENU_OPEN` for the whole life of one menu: ignores a second right-click while a menu is
/// already up (nested menus also confused the owner-drawn menu style) and always clears the flag,
/// even if opening the menu returns early.
struct MenuGuard;

impl MenuGuard {
    fn enter() -> Option<Self> {
        (!MENU_OPEN.swap(true, std::sync::atomic::Ordering::SeqCst)).then_some(Self)
    }
}

impl Drop for MenuGuard {
    fn drop(&mut self) {
        MENU_OPEN.store(false, std::sync::atomic::Ordering::SeqCst);
    }
}

static AUTO_UPDATE_TRIES: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
/// Seconds the strip may be impossible to place before falling back to notification-area icons.
const FALLBACK_AFTER_TICKS: u32 = 3;
/// Ticks with room again before the notification-area icons go back to the widget.
const CROWDED_CONFIRM_TICKS: u32 = 3;
/// Ticks without room before the widget gives way to notification-area icons: Windows' own tray
/// indicators come and go for several seconds, which must not switch modes and back (#609).
const CROWDED_ENTER_TICKS: u32 = 15;
/// A shown widget without room stays that long (following the notification area) before it hides.
const NO_ROOM_GRACE: std::time::Duration = std::time::Duration::from_secs(10);
/// Seconds without room before a notification says so: Windows' own indicators (microphone,
/// location) take the space for a short while.
const ROOM_SAID_TICKS: u32 = 30;
const PBT_APMRESUMEAUTOMATIC: usize = 0x0012;
const ID_EXIT: usize = 1;
const ID_SETTINGS: usize = 2;
const ID_ABOUT: usize = 3;
const ID_CHECK_UPDATES: usize = 4;
/// Widget positions (registry WidgetLeft): next to the clock, at the left end, right after the
/// taskbar icons, right before them (centred taskbar icons), or where it was put with the mouse.
const SIDE_RIGHT: u32 = 0;
const SIDE_LEFT: u32 = 1;
const SIDE_ICONS: u32 = 2;
const SIDE_BEFORE: u32 = 3;
const SIDE_FREE: u32 = 4;

pub const MAIN_CLASS: windows::core::PCWSTR = w!("PrayerBar.Main");
const STRIP_CLASS: windows::core::PCWSTR = w!("PrayerBar.Strip");
const SETTINGS_KEY: &str = prayerbar::install::TASKBAR.settings_key;

/// PB_PROFILE (measurements only): time spent on the hover card, written to the debug log
/// (%TEMP%\prayerbar.log, with PB_DEBUG) each time the card closes.
mod prof {
    use std::sync::atomic::{AtomicU64, Ordering};
    pub static FRAMES: AtomicU64 = AtomicU64::new(0);
    pub static COMPOSE_US: AtomicU64 = AtomicU64::new(0);
    pub static PRESENT_US: AtomicU64 = AtomicU64::new(0);
    pub static RENDERS: AtomicU64 = AtomicU64::new(0);
    pub static RENDER_US: AtomicU64 = AtomicU64::new(0);
    pub fn add(c: &AtomicU64, v: u64) {
        c.fetch_add(v, Ordering::Relaxed);
    }
    pub fn report() {
        if std::env::var_os("PB_PROFILE").is_none() {
            return;
        }
        let g = |c: &AtomicU64| c.load(Ordering::Relaxed);
        let f = g(&FRAMES).max(1);
        super::dbg_log(&format!(
            "card profile: {} frames, compose {} us/frame, present {} us/frame, {} renders ({} us each)",
            g(&FRAMES),
            g(&COMPOSE_US) / f,
            g(&PRESENT_US) / f,
            g(&RENDERS),
            g(&RENDER_US) / g(&RENDERS).max(1)
        ));
    }
}

/// The entries the strip shows (the next prayer), and the language they are in.
fn entries() -> (Vec<DeviceStatus>, Lang) {
    let prefs = prayerbar::prefs::load(SETTINGS_KEY);
    (vec![prayer_entry(&prefs, chrono::Local::now())], prefs.language)
}

/// The prayer times of local day `d` in `tz` (the UTC offset is taken at the day's noon, so DST
/// changes at night do not matter).
fn times_on<Tz: TimeZone>(
    city: &prayerbar::prefs::SavedCity,
    method: prayerbar::prayer::CalcMethod,
    asr: prayerbar::prayer::AsrMethod,
    tz: &Tz,
    d: NaiveDate,
) -> Option<prayerbar::prayer::DayTimes>
where
    Tz::Offset: std::fmt::Display,
{
    let offset_min = d
        .and_hms_opt(12, 0, 0)
        .and_then(|noon| tz.from_local_datetime(&noon).earliest())
        .map_or(0, |t| t.offset().fix().local_minus_utc() / 60);
    // Only Umm al-Qura changes in Ramadan; the calendar lookup is skipped for every other method.
    let ramadan = method == prayerbar::prayer::CalcMethod::UmmAlQura && prayerbar::hijri::is_ramadan(d);
    prayerbar::prayer::day_times(city.lat, city.lon, d, offset_min, method, asr, ramadan)
}

/// The prayer day shown at `now` and the next prayer (slot, time) in it. The prayer day is
/// yesterday's list until yesterday's Isha has passed (at high latitudes in summer the angle-based
/// rule puts Isha after local midnight, e.g. Oslo about 00:17 in late June), then today's; the
/// next prayer is the first time after `now`, past today's Isha tomorrow's Fajr. None where no
/// times can be given (polar day or night).
fn prayer_day<Tz: TimeZone>(
    city: &prayerbar::prefs::SavedCity,
    method: prayerbar::prayer::CalcMethod,
    asr: prayerbar::prayer::AsrMethod,
    now: &DateTime<Tz>,
) -> Option<(prayerbar::prayer::DayTimes, (prayerbar::prayer::Slot, DateTime<Utc>))>
where
    Tz::Offset: std::fmt::Display,
{
    let tz = now.timezone();
    let today = now.date_naive();
    let times = |d: NaiveDate| times_on(city, method, asr, &tz, d);
    let now_utc = now.with_timezone(&Utc);
    if let Some(y) = today.pred_opt().and_then(times).filter(|y| y.times[5].1 > now_utc) {
        let next = prayerbar::prayer::next_slot(now_utc, &y, &y);
        return Some((y, next));
    }
    let (t1, t2) = (times(today)?, today.succ_opt().and_then(times)?);
    let next = prayerbar::prayer::next_slot(now_utc, &t1, &t2);
    Some((t1, next))
}

/// A prayer time as the card shows it (24 h or 12 h clock).
fn clock_text<Tz: TimeZone>(t: DateTime<Utc>, tz: &Tz, clock24: bool, lang: Lang) -> String
where
    Tz::Offset: std::fmt::Display,
{
    let fmt = if clock24 { "%H:%M" } else { "%-I:%M %p" };
    let mut time = t.with_timezone(tz).format(fmt).to_string();
    if lang == Lang::Ar && time.contains('M') {
        // Western digits in both languages; AM / PM as Arabic apps write them. The
        // right-to-left mark makes the line read right to left, so "م" comes first
        // (on the left of the digits) on a card drawn with a left-to-right base.
        time = format!("\u{200F}{}", time.replace("AM", "ص").replace("PM", "م"));
    }
    time
}

/// The prayers whose time has just come (see `notify::due`) as balloon (title, text) pairs.
/// `last_check` is the previous check; the first one after start only records the time (no
/// notification for a prayer that passed before the app started).
fn prayer_balloons(last_check: &mut Option<DateTime<Utc>>, now: DateTime<Local>) -> Vec<(String, String)> {
    let now_utc = now.with_timezone(&Utc);
    let Some(prev) = last_check.replace(now_utc) else { return Vec::new() };
    balloons_between(&prayerbar::prefs::load(SETTINGS_KEY), prev, now)
}

/// The balloons for the prayers whose time lies in `(prev, now]` (see `notify::due`), from
/// yesterday's and today's lists: yesterday's Isha can fall after local midnight.
fn balloons_between<Tz: TimeZone>(p: &PrayerPrefs, prev: DateTime<Utc>, now: DateTime<Tz>) -> Vec<(String, String)>
where
    Tz::Offset: std::fmt::Display,
{
    let (Some(city), Some((method, asr))) = (p.city.as_ref(), p.effective()) else { return Vec::new() };
    let tz = now.timezone();
    let now_utc = now.with_timezone(&Utc);
    let today = now.date_naive();
    [today.pred_opt(), Some(today)]
        .into_iter()
        .flatten()
        .filter_map(|d| times_on(city, method, asr, &tz, d))
        .flat_map(|day| {
            prayerbar::notify::due(prev, now_utc, &day, p.notify)
                .into_iter()
                .filter_map(|slot| day.times.iter().find(|(s, _)| *s == slot).map(|(_, at)| (slot, *at)))
                .collect::<Vec<_>>()
        })
        .map(|(slot, at)| prayerbar::notify::message(p.language, slot, &clock_text(at, &tz, p.clock24, p.language)))
        .collect()
}

fn prayer_entry(p: &PrayerPrefs, now: DateTime<Local>) -> DeviceStatus {
    prayer_entry_at(p, now)
}

/// The prayer entry at `now` in `now`'s time zone: the city, the countdown to the next prayer
/// ("Asr 1h 12m"), the prayer day's six times (see `prayer_day`) as card rows
/// ("<1|0>\t<en>\t<time>\t<ar>", 1 = the next prayer) and the method as the card's footer, in the
/// prefs' language. Without a city it asks for one; where no times can be given (polar day or
/// night) it says so.
fn prayer_entry_at<Tz: TimeZone>(p: &PrayerPrefs, now: DateTime<Tz>) -> DeviceStatus
where
    Tz::Offset: std::fmt::Display,
{
    let lang = p.language;
    let mut e = DeviceStatus { key: "prayer:next".into(), name: "PrayerBar".into(), percent: -1, ..Default::default() };
    let (Some(city), Some((method, asr))) = (p.city.as_ref(), p.effective()) else {
        e.level_text = lang.tr("Set city");
        return e;
    };
    e.name = city.name.clone();
    e.via = lang.trf("{method} method · Asr {asr}", &[("method", &lang.tr(method.label())), ("asr", &lang.tr(asr.label()))]);
    let tz = now.timezone();
    let Some((day, (slot, at))) = prayer_day(city, method, asr, &now) else {
        e.level_text = lang.tr("No times");
        return e;
    };
    let now_utc = now.with_timezone(&Utc);
    let minutes = ((at - now_utc).num_seconds() + 59) / 60;
    e.level_text = lang.countdown(slot, minutes);
    e.detail = day
        .times
        .iter()
        .map(|(s, t)| {
            let next = *s == slot && *t == at;
            let time = clock_text(*t, &tz, p.clock24, lang);
            format!("{}\t{}\t{}\t{}", if next { "1" } else { "0" }, s.en(), time, s.ar())
        })
        .collect::<Vec<_>>()
        .join("\n");
    e
}

/// Left edge of a card line `width` wide: at the padding, or right-aligned right to left.
fn card_start_x(rtl: bool, w: i32, pad: i32, width: i32) -> i32 {
    if rtl { w - pad - width } else { pad }
}

/// Left edges of a card row's English name, time and Arabic name (`time`, `ar`: their widths) on a
/// card `w` wide with padding `pad`; the time column is `col` from the first name's side. Right to
/// left the row is mirrored: the Arabic name on the right, the time ending `col` from the right
/// edge, the English name on the left.
fn card_row_x(rtl: bool, w: i32, pad: i32, col: i32, time: i32, ar: i32) -> [i32; 3] {
    if rtl { [pad, w - pad - col - time, w - pad - ar] } else { [pad, pad + col, w - pad - ar] }
}

/// A notification-area icon to show: entry key, text in the icon, colour, level, tooltip.
type TrayIcon = (String, String, COLORREF, i32, String);

/// Blend two COLORREFs (stored as 0x00BBGGRR) channel by channel.
fn mix_color(a: COLORREF, b: COLORREF, t: f32) -> COLORREF {
    let (ar, ag, ab) = split(a);
    let (br, bg, bb) = split(b);
    let mix = |x: u8, y: u8| -> u8 { (x as f32 + (y as f32 - x as f32) * t).round().clamp(0.0, 255.0) as u8 };
    rgb(mix(ar, br), mix(ag, bg), mix(ab, bb))
}

#[derive(Default)]
struct App {
    main: HWND,
    strip: HWND,
    taskbar: HWND,
    /// The entries on the strip, in order.
    devices: Vec<DeviceStatus>,
    /// The main taskbar's widget: its render, hit ranges and animations.
    mv: View,
    /// The copies on other monitors (and the hidden ones kept ready), each rendered for its own
    /// taskbar: keyed by strip window.
    views: HashMap<isize, View>,
    /// Fonts for the other monitors' DPI scales (the main one's are `fonts`).
    fonts_more: Vec<Fonts>,
    /// Widget position (SIDE_*) and, for SIDE_FREE, its left edge (px at 100 %, from the
    /// taskbar's left end).
    side: u32,
    free_x: i32,
    /// "Mirror other widgets" (default on): every taskbar's widget has the main one's place and
    /// order. Off: each has its own (App.views[..].lay).
    mirroring: bool,
    /// "Grey hover card" (#850).
    grey_card: bool,
    /// Strip the right-click menu was opened on (its widget's settings are the ones changed).
    menu_on: HWND,
    /// Copies that lost their room during placement: they pop out (place_mirror_at).
    pop_out: RefCell<Vec<HWND>>,
    /// When each taskbar without room was last said (one notification per monitor, at most every
    /// 10 minutes).
    short_said: HashMap<isize, Instant>,
    /// Consecutive ticks each taskbar has been short, before saying so (#609).
    short_ticks: HashMap<isize, u32>,
    last_place: (RECT, RECT, i32),
    /// Main strip uses a topmost popup owned by `Shell_TrayWnd` (e.g. when Start11's SDTaskbar
    /// sits inside `Shell_TrayWnd` and fights child-window Z-order).
    strip_popup: bool,
    /// Main taskbar's notification area, to notice when it changes (see tray_probe).
    main_tray: RECT,
    /// Every copy on another monitor knows its place: the strips appear on all taskbars together.
    mirrors_ready: bool,
    /// Strips popping in or out (strip, start, leaving): copies on other monitors, and the main
    /// strip when the widget moves to or from another monitor. A copy that left is destroyed, the
    /// main strip hidden, once it has popped out.
    mirror_in: Vec<(HWND, Instant, bool)>,
    /// Hidden copies kept ready on taskbars that don't show the widget (taskbar, strip). A window
    /// created at the moment it is needed loses its first updates (its pop-in stalled, or it
    /// stayed blank), so a copy is made ahead of time and reused when the widget comes back.
    parked: Vec<(HWND, HWND)>,
    /// Hover card of the entry under the mouse.
    card: HWND,
    card_anim: CardAnim,
    /// Rendered card contents of the last two entries shown (moving back and forth between two
    /// entries reuses them instead of drawing them again).
    card_cache: Vec<Rc<CardContent>>,
    /// The card's bitmap, kept while the card is open (one allocation, not one per frame).
    card_surface: Option<Surface>,
    /// Scratch buffers of the card's blur, kept while the card is open.
    blur_scratch: BlurScratch,
    /// Since when the mouse is on neither the strip nor the card: the card closes shortly after,
    /// so the mouse can move from the strip onto it.
    card_away: Option<Instant>,
    /// Fonts of the strip and the card for the current DPI scale.
    fonts: Option<Fonts>,
    tip_for: Option<usize>,
    tracking: bool,
    taskbar_created: u32,
    use_tray_space: bool,
    tray_space: tray_space::Reservation,
    /// (taskbar client height, DPI, light theme) the strip was last rendered for; a change (e.g.
    /// after leaving full screen, a DPI or theme change) triggers a fresh render.
    painted_for: (i32, u32, bool),
    /// Notification-area icons instead of the strip (the taskbar cannot host it right now).
    fallback: bool,
    /// The taskbar is on the left or right edge: the strip is a column (icon over level, devices
    /// stacked) above the notification area, and hit ranges are along y.
    vertical: bool,
    /// Consecutive seconds the strip could not be placed.
    fail_ticks: u32,
    /// Fallback icons: entry key -> (icon id, icon handle).
    tray: BTreeMap<String, (u32, HICON)>,
    /// Light taskbar theme and the optional extra gap (TaskbarOffset), read once and again only
    /// when Windows reports a settings change - not from the registry every second.
    light: bool,
    offset: u32,
    /// Up / down shift of the widget in px (TaskbarOffsetY, + = down).
    offset_y: i32,
    /// The strip gliding to a new place (taskbar client coordinates): (from, to, when).
    glide: Option<(POINT, POINT, Instant)>,
    /// Copies on other monitors gliding to a new place (screen coordinates): (copy, from, to, when).
    mirror_glides: RefCell<Vec<(HWND, POINT, POINT, Instant)>>,
    /// Checks of the taskbar's left end left after a window opened or closed.
    left_probes: u8,
    /// The taskbar icons' alignment last seen (centred), to look at the items again when it changes.
    centred: Option<bool>,
    /// Per taskbar: whether the widget fits there without covering a task button (false: hidden
    /// there). Taskbars missing here have room as far as known.
    rooms: RefCell<HashMap<isize, bool>>,
    /// No taskbar the widget is shown on has room: the levels are notification-area icons.
    crowded: bool,
    /// "Not enough room on the taskbar" was said (once per start).
    crowded_said: bool,
    /// The language of the card (set from the prefs on every refresh).
    lang: Lang,
    /// Consecutive ticks with the opposite room answer, before switching modes (#609).
    crowded_ticks: u32,
    /// Since when the main widget has had no room.
    no_room_since: Option<Instant>,
    /// "SHELLHOOK" message: windows opening and closing.
    shell_msg: u32,
    /// Copies of the strip on the taskbars of other monitors ("Show widget on"): (taskbar, strip).
    mirrors: Vec<(HWND, HWND)>,
    /// Strip the tooltip belongs to (the main strip or a mirror).
    tip_on: HWND,
    /// Strip under the mouse: drawn with the taskbar's hover plate.
    hovered: HWND,
    /// "Show widget on": "all", "main" or the id of one other monitor (cached setting).
    choice: String,
    /// The widget is shown only on another monitor: the main taskbar's strip is hidden.
    primary_hidden: bool,
    /// Plate behind the widget for transparent taskbars (cached setting).
    background: bool,
    /// "Show as notification-area icons": Windows places and orders the icons (no strip).
    icons_mode: bool,
    /// "Widget position: left": next to the taskbar icons instead of the clock (horizontal taskbars).
    align_left: bool,
    /// With align_left: right after the last task button (also centred ones), not at the left end.
    after_icons: bool,
    /// Texts sliding to a new value (entry -> text), and the value each was last drawn for.
    digits: HashMap<String, Change<String>>,
    digit_values: HashMap<String, i32>,
    compact: bool,
    /// Version the setup just updated from (shown once in "Update finished").
    updated_from: Option<String>,
    /// When each popup widget was last drawn again just in case (see place_widget).
    redrawn: HashMap<isize, Instant>,
    /// (strip's screen x, tries) to have a segmented taskbar take the strip in (#850).
    segment_tries: (i32, u32),
    /// Icon of the notification while it is shown.
    notify_icon: Option<HICON>,
    notify_uid: u32,
    /// When prayer notifications were last checked (None until the first refresh).
    last_check: Option<DateTime<Utc>>,
    /// Items appearing on or leaving the strip, and the items of the last render (with the
    /// device as it was, so one that left can still pop out).
    presence: std::collections::HashMap<String, Presence>,
    shown: Vec<(String, Option<DeviceStatus>)>,
}

/// One taskbar's widget: what it shows and where its entries are. Every taskbar's widget is
/// rendered on its own, for that taskbar's DPI, height and orientation (a copy of the main one's
/// pixels came out at the wrong scale on a monitor with other scaling).
#[derive(Default)]
struct View {
    /// The last render (premultiplied), and the same on the hover plate.
    px: Vec<u32>,
    lit: Vec<u32>,
    size: SIZE,
    /// Ranges of the entries along the strip (x, or y on a vertical taskbar): (from, to, entry index).
    hits: Vec<(i32, i32, usize)>,
    /// DPI scale and orientation it was rendered for.
    scale: f32,
    vertical: bool,
    /// Its own place ("Mirror other widgets" off); None: the main widget's.
    lay: Option<Layout>,
}

/// Where a widget sits on its taskbar.
#[derive(Clone, Default, PartialEq)]
struct Layout {
    side: u32,
    /// Gap left of the notification area (px at 100 %), with SIDE_RIGHT.
    offset: u32,
    /// Up / down shift (px at 100 %, + = down).
    offset_y: i32,
    /// SIDE_FREE: left edge (px at 100 %) from the taskbar's left end.
    free_x: i32,
    /// Its own look, used with "Mirror other widgets" off.
    look: Look,
}

/// What a widget looks like: the settings each taskbar has for itself with "Mirror other
/// widgets" off.
#[derive(Clone, Default, PartialEq, Debug)]
struct Look {
    compact: bool,
    background: bool,
}

/// The registry names of a look's switches.
const LOOK_VALUES: [&str; 2] = ["CompactWidget", "WidgetBackground"];

impl Look {
    fn switches(&self) -> [bool; 2] {
        [self.compact, self.background]
    }

    fn from_switches([compact, background]: [bool; 2]) -> Look {
        Look { compact, background }
    }
}

/// The look saved for a widget under `key`; what it has not saved is the main widget's (`base`).
fn load_look(key: &str, base: &Look) -> Look {
    let main = base.switches();
    Look::from_switches(std::array::from_fn(|i| prayerbar::util::reg_get_dword(key, LOOK_VALUES[i]).map_or(main[i], |v| v != 0)))
}

/// Registry key of the widget on the monitor of taskbar `bar` (its own layout).
fn widget_key(bar: HWND) -> String {
    format!("{SETTINGS_KEY}\\Widgets\\{}", monitor_id(bar).replace(['\\', '/'], "#"))
}

/// The own layout saved for the widget on `bar`'s monitor, if there is one; `base` is the main
/// widget's look.
fn load_layout(bar: HWND, base: &Look) -> Option<Layout> {
    let key = widget_key(bar);
    let side = prayerbar::util::reg_get_dword(&key, "WidgetLeft")?;
    Some(Layout {
        side,
        offset: prayerbar::util::reg_get_dword(&key, "TaskbarOffset").unwrap_or(0),
        offset_y: prayerbar::util::reg_get_dword(&key, "TaskbarOffsetY").unwrap_or(0) as i32,
        free_x: prayerbar::util::reg_get_dword(&key, "WidgetFreeX").unwrap_or(0) as i32,
        look: load_look(&key, base),
    })
}

/// Windows 11 taskbar icons are centred (Settings > Personalization > Taskbar > Taskbar
/// behaviors > Taskbar alignment; centred unless set to left).
fn taskbar_centred() -> bool {
    thread_local!(static SEEN: LastSeen = const { Cell::new(None) });
    recently(&SEEN, || prayerbar::util::reg_get_dword(r"Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced", "TaskbarAl").is_none_or(|v| v != 0))
}

/// A taskbar setting and when it was read.
type LastSeen = Cell<Option<(Instant, bool)>>;
/// Shorter than the placement tick, so every tick reads anew.
const SEEN_FRESH: std::time::Duration = std::time::Duration::from_millis(900);

/// The placement tick asks for the taskbar's settings several times over (a registry read, or a
/// question to Explorer): read once, then answered from `cell` for SEEN_FRESH.
fn recently(cell: &'static std::thread::LocalKey<LastSeen>, read: impl FnOnce() -> bool) -> bool {
    if let Some((at, value)) = cell.get()
        && at.elapsed() < SEEN_FRESH
    {
        return value;
    }
    let value = read();
    cell.set(Some((Instant::now(), value)));
    value
}

/// What a widget is rendered for: its taskbar's DPI scale, orientation, and height (horizontal)
/// or width (vertical).
#[derive(Clone, Copy)]
struct Target {
    s: f32,
    vertical: bool,
    extent: i32,
    /// Up / down shift drawn now (px at 100 %).
    shift_y: f32,
}

/// The render `px` on the taskbar's hover plate: a rounded, slightly lighter (dark taskbar) or
/// darker (light taskbar) rectangle behind the content, like the taskbar's own buttons.
fn lit_pixels(px: &[u32], size: SIZE, s: f32, light: bool) -> Vec<u32> {
    let (w, h) = (size.cx, size.cy);
    let mut plate = Canvas { w, h, px: vec![0; (w * h).max(0) as usize] };
    let (color, alpha) = if light { (rgb(0, 0, 0), 14) } else { (rgb(255, 255, 255), 21) };
    plate.round_rect((4.0 * s).round() as i32, (4.0 * s).round() as i32, color, alpha);
    px.iter()
        .zip(&plate.px)
        .map(|(&c, &p)| {
            // Content over the plate, both premultiplied.
            let inv = 255 - (c >> 24);
            let ch = |sh: u32| (((c >> sh) & 0xFF) + ((p >> sh) & 0xFF) * inv / 255).min(255);
            ch(24) << 24 | ch(16) << 16 | ch(8) << 8 | ch(0)
        })
        .collect()
}

thread_local! {
    static APP: RefCell<App> = RefCell::new(App::default());
}

fn with_app<R>(f: impl FnOnce(&mut App) -> R) -> Option<R> {
    APP.with(|a| a.try_borrow_mut().ok().map(|mut a| f(&mut a)))
}

// ---- drawing -----------------------------------------------------------------------------------

/// Premultiplied BGRA canvas.
struct Canvas {
    w: i32,
    h: i32,
    px: Vec<u32>,
}

impl Canvas {

    /// Text mask at (x, y).
    fn draw(&mut self, m: &Mask, x: i32, y: i32, c: COLORREF, alpha: u32) {
        for yy in 0..m.h {
            for xx in 0..m.w {
                let a = m.a[(yy * m.w + xx) as usize] as u32 * alpha / 255;
                self.blend(x + xx, y + yy, c, a);
            }
        }
    }

    /// Fills the canvas with a rounded rectangle, `inset` from the top and bottom edge.
    fn round_rect(&mut self, inset: i32, radius: i32, c: COLORREF, a: u32) {
        let (w, h, r) = (self.w, self.h, radius.max(1));
        for y in inset..h - inset {
            for x in 0..w {
                let dx = if x < r {
                    r - x
                } else if x >= w - r {
                    x - (w - r - 1)
                } else {
                    0
                };
                let dy = if y < inset + r {
                    inset + r - y
                } else if y >= h - inset - r {
                    y - (h - inset - r - 1)
                } else {
                    0
                };
                if dx * dx + dy * dy <= r * r {
                    self.blend(x, y, c, a);
                }
            }
        }
    }

    fn blend(&mut self, x: i32, y: i32, c: COLORREF, a: u32) {
        if x < 0 || y < 0 || x >= self.w || y >= self.h || a == 0 {
            return;
        }
        let (r, g, b) = split(c);
        let d = &mut self.px[(y * self.w + x) as usize];
        let inv = 255 - a;
        let ch = |src: u8, shift: u32| ((src as u32 * a + ((*d >> shift) & 0xFF) * inv) / 255) & 0xFF;
        let na = (a + ((*d >> 24) & 0xFF) * inv / 255).min(255);
        *d = na << 24 | ch(r, 16) << 16 | ch(g, 8) << 8 | ch(b, 0);
    }
}

/// Ink coverage of `text`, cropped to the drawn pixels. Same technique as the original widget:
/// ClearType text, white on black (black on white for a light taskbar), coverage = RGB average.
#[derive(Clone)]
struct Mask {
    w: i32,
    h: i32,
    a: Vec<u8>,
}

/// A level's text on its way to a new one, `p` (0 to 1) of the way: the columns that change slide
/// out (up when the value went up) while the new ones come in from the other side; the rest stays.
/// Both are aligned on their right end, where the "%" is.
fn slide_mask(old: &Mask, new: &Mask, up: bool, p: f32) -> Mask {
    let (w, h) = (new.w, new.h);
    let at = |m: &Mask, x: i32, y: i32| {
        let x = x - (w - m.w);
        if (0..m.w).contains(&x) && (0..m.h).contains(&y) { m.a[(y * m.w + x) as usize] } else { 0 }
    };
    let p = p.clamp(0.0, 1.0);
    let gone = (p * h as f32).round() as i32;
    let dir = if up { 1 } else { -1 };
    let mut a = vec![0u8; (w * h).max(0) as usize];
    for x in 0..w {
        let same = (0..h).all(|y| at(old, x, y) == at(new, x, y));
        for y in 0..h {
            a[(y * w + x) as usize] = if same {
                at(new, x, y)
            } else {
                let out = at(old, x, y + dir * gone) as f32 * (1.0 - p);
                let in_ = at(new, x, y - dir * (h - gone)) as f32 * p;
                (out + in_).round().min(255.0) as u8
            };
        }
    }
    Mask { w, h, a }
}

thread_local! {
    /// Drawn texts and sensor icons by (font, dark, text), and their size in bytes: an animation
    /// draws the same ones frame after frame. Emptied when fonts are deleted (Windows hands their
    /// handles out again) and when full.
    static MASKS: RefCell<(HashMap<(isize, bool, String), Mask>, usize)> = RefCell::default();
}

const MASK_CACHE_BYTES: usize = 64 * 1024;

fn cached_mask(key: (isize, bool, String), draw: impl FnOnce() -> Mask) -> Mask {
    if let Some(m) = MASKS.with(|c| c.borrow().0.get(&key).cloned()) {
        return m;
    }
    let m = draw();
    // Large ones (the card's big texts) are drawn rarely: not kept.
    if !m.a.is_empty() && m.a.len() <= MASK_CACHE_BYTES / 16 {
        MASKS.with(|c| {
            let c = &mut *c.borrow_mut();
            if c.1 + m.a.len() > MASK_CACHE_BYTES {
                *c = Default::default();
            }
            c.1 += m.a.len();
            c.0.insert(key, m.clone());
        });
    }
    m
}

fn forget_masks() {
    // Not there any more while the thread ends.
    let _ = MASKS.try_with(|c| *c.borrow_mut() = Default::default());
}

/// `text` in `font` as coverage values.
fn mask(text: &str, font: HFONT, dark_on_light: bool) -> Mask {
    cached_mask((font.0 as isize, dark_on_light, text.into()), || draw_mask(text, font, dark_on_light))
}

fn draw_mask(text: &str, font: HFONT, dark_on_light: bool) -> Mask {
    unsafe {
        let dc = CreateCompatibleDC(None);
        let old_f = SelectObject(dc, HGDIOBJ(font.0));
        let wtext: Vec<u16> = text.encode_utf16().collect();
        let mut sz = SIZE::default();
        let _ = GetTextExtentPoint32W(dc, &wtext, &mut sz);
        let (w, h) = (sz.cx + 8, sz.cy + 8);
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits: *mut c_void = std::ptr::null_mut();
        let mut out = Mask { w: 0, h: 0, a: Vec::new() };
        if let Ok(bmp) = CreateDIBSection(Some(dc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0) {
            let old_b = SelectObject(dc, HGDIOBJ(bmp.0));
            let px = std::slice::from_raw_parts_mut(bits as *mut u32, (w * h) as usize);
            px.fill(if dark_on_light { 0xFFFF_FFFF } else { 0 });
            SetBkMode(dc, TRANSPARENT);
            SetTextColor(dc, if dark_on_light { rgb(0, 0, 0) } else { rgb(255, 255, 255) });
            let _ = TextOutW(dc, 4, 4, &wtext);
            let _ = GdiFlush();
            let cover = |v: u32| -> u8 {
                let c = ((v & 0xFF) + ((v >> 8) & 0xFF) + ((v >> 16) & 0xFF)) / 3;
                (if dark_on_light { 255 - c } else { c }) as u8
            };
            let (mut x0, mut y0, mut x1, mut y1) = (w, h, -1, -1);
            for y in 0..h {
                for x in 0..w {
                    if cover(px[(y * w + x) as usize]) != 0 {
                        x0 = x0.min(x);
                        x1 = x1.max(x);
                        y0 = y0.min(y);
                        y1 = y1.max(y);
                    }
                }
            }
            if x1 >= 0 {
                out.w = x1 - x0 + 1;
                out.h = y1 - y0 + 1;
                out.a = Vec::with_capacity((out.w * out.h) as usize);
                for y in 0..out.h {
                    for x in 0..out.w {
                        out.a.push(cover(px[((y0 + y) * w + x0 + x) as usize]));
                    }
                }
            }
            SelectObject(dc, old_b);
            let _ = DeleteObject(HGDIOBJ(bmp.0));
        }
        SelectObject(dc, old_f);
        let _ = DeleteDC(dc);
        out
    }
}

/// Creates a ClearType font, falling back when the preferred face is not installed (GDI would
/// otherwise silently substitute another face).
fn make_font(px: i32, weight: i32, face: &str, fallback: &str, fallback_px: i32) -> HFONT {
    for (f, size) in [(face, px), (fallback, if fallback_px > 0 { fallback_px } else { px })] {
        unsafe {
            let h = CreateFontW(
                -size,
                0,
                0,
                0,
                weight,
                0,
                0,
                0,
                DEFAULT_CHARSET,
                OUT_DEFAULT_PRECIS,
                CLIP_DEFAULT_PRECIS,
                CLEARTYPE_QUALITY,
                0,
                &windows::core::HSTRING::from(f),
            );
            if f == fallback {
                return h;
            }
            let dc = CreateCompatibleDC(None);
            let o = SelectObject(dc, HGDIOBJ(h.0));
            let mut got = [0u16; 64];
            GetTextFaceW(dc, Some(&mut got));
            SelectObject(dc, o);
            let _ = DeleteDC(dc);
            if prayerbar::util::from_wide(&got).eq_ignore_ascii_case(f) {
                return h;
            }
            let _ = DeleteObject(HGDIOBJ(h.0));
        }
    }
    unreachable!()
}

/// A premultiplied BGRA image (w x h) scaled by `k` around its centre, box-blurred with radius
/// `blur` (twice, close to a Gaussian) and faded to `fade`: one frame of a copy popping in.
fn pop_pixels(src: &[u32], w: usize, h: usize, k: f32, blur: usize, fade: f32) -> Vec<u32> {
    if src.len() != w * h || w == 0 || h == 0 {
        return src.to_vec();
    }
    let ch = |p: u32, i: u32| ((p >> (8 * i)) & 0xFF) as f32;
    let (cx, cy) = (w as f32 / 2.0, h as f32 / 2.0);
    let at = |x: i32, y: i32| if x < 0 || y < 0 || x >= w as i32 || y >= h as i32 { 0 } else { src[y as usize * w + x as usize] };
    let mut img = vec![[0f32; 4]; w * h];
    for y in 0..h {
        let sy = cy + (y as f32 + 0.5 - cy) / k - 0.5;
        let (y0, fy) = (sy.floor() as i32, sy - sy.floor());
        for x in 0..w {
            let sx = cx + (x as f32 + 0.5 - cx) / k - 0.5;
            let (x0, fx) = (sx.floor() as i32, sx - sx.floor());
            let (a, b, c, d) = (at(x0, y0), at(x0 + 1, y0), at(x0, y0 + 1), at(x0 + 1, y0 + 1));
            let o = &mut img[y * w + x];
            for (i, v) in o.iter_mut().enumerate() {
                let i = i as u32;
                let top = ch(a, i) * (1.0 - fx) + ch(b, i) * fx;
                let bottom = ch(c, i) * (1.0 - fx) + ch(d, i) * fx;
                *v = top * (1.0 - fy) + bottom * fy;
            }
        }
    }
    if blur > 0 {
        let r = blur as i32;
        let mut tmp = vec![[0f32; 4]; w.max(h)];
        for horizontal in [true, false, true, false] {
            let (lines, len) = if horizontal { (h, w) } else { (w, h) };
            for line in 0..lines {
                let idx = |i: usize| if horizontal { line * w + i } else { i * w + line };
                for i in 0..len {
                    tmp[i] = img[idx(i)];
                }
                for i in 0..len as i32 {
                    let mut sum = [0f32; 4];
                    for j in (i - r).max(0)..=(i + r).min(len as i32 - 1) {
                        for (s, v) in sum.iter_mut().zip(tmp[j as usize]) {
                            *s += v;
                        }
                    }
                    img[idx(i as usize)] = sum.map(|v| v / (2 * r + 1) as f32);
                }
            }
        }
    }
    img.iter()
        .map(|p| {
            let c = |i: usize| ((p[i] * fade).round().clamp(0.0, 255.0) as u32) << (8 * i);
            c(0) | c(1) | c(2) | c(3)
        })
        .collect()
}

/// Bilinear scaling of a mask by `k`.
fn scale_mask(m: &Mask, k: f32) -> Mask {
    let w = ((m.w as f32 * k).round() as i32).max(1);
    let h = ((m.h as f32 * k).round() as i32).max(1);
    let at = |x: i32, y: i32| if x < 0 || y < 0 || x >= m.w || y >= m.h { 0.0 } else { m.a[(y * m.w + x) as usize] as f32 };
    let mut a = Vec::with_capacity((w * h) as usize);
    for y in 0..h {
        let sy = (y as f32 + 0.5) / k - 0.5;
        let (y0, fy) = (sy.floor() as i32, sy - sy.floor());
        for x in 0..w {
            let sx = (x as f32 + 0.5) / k - 0.5;
            let (x0, fx) = (sx.floor() as i32, sx - sx.floor());
            let top = at(x0, y0) * (1.0 - fx) + at(x0 + 1, y0) * fx;
            let bottom = at(x0, y0 + 1) * (1.0 - fx) + at(x0 + 1, y0 + 1) * fx;
            a.push((top * (1.0 - fy) + bottom * fy).round().clamp(0.0, 255.0) as u8);
        }
    }
    Mask { w, h, a }
}

/// Draws a piece of an item popping in (`p` 0 to 1) or out (1 to 0): it grows from half its size
/// around the item's centre `c` with a small overshoot, fades in, and is blurred while it moves
/// (strongest at the start), like the strip's other motion.
#[allow(clippy::too_many_arguments)]
fn draw_popping(cv: &mut Canvas, m: &Mask, at: (i32, i32), c: (f32, f32), p: f32, s: f32, color: COLORREF, alpha: u32) {
    if p <= 0.0 {
        return;
    }
    let (c1, c3) = (1.70158f32, 2.70158f32);
    let back = 1.0 + c3 * (p - 1.0).powi(3) + c1 * (p - 1.0).powi(2);
    let k = (0.5 + 0.5 * back).max(0.05);
    let sm = scale_mask(m, k);
    let blur = ((1.0 - p) * (1.0 - p) * 4.0 * s).round() as i32;
    let sm = if blur > 0 { blur_mask(&blur_mask(&sm, blur, true), blur, false) } else { sm };
    // Where the piece's centre goes, scaled towards the item's centre.
    let (mx, my) = (at.0 as f32 + m.w as f32 / 2.0, at.1 as f32 + m.h as f32 / 2.0);
    let (nx, ny) = (c.0 + (mx - c.0) * k, c.1 + (my - c.1) * k);
    let fade = p * p * (3.0 - 2.0 * p);
    cv.draw(&sm, (nx - sm.w as f32 / 2.0).round() as i32, (ny - sm.h as f32 / 2.0).round() as i32, color, (alpha as f32 * fade).round() as u32);
}

/// Box blur (twice, close to a Gaussian) of a mask along x or y; the result is 2 * r larger on
/// that axis.
fn blur_mask(m: &Mask, r: i32, horizontal: bool) -> Mask {
    let (w, h) = if horizontal { (m.w + 2 * r, m.h) } else { (m.w, m.h + 2 * r) };
    let mut a = vec![0u32; (w * h) as usize];
    for y in 0..m.h {
        for x in 0..m.w {
            let (tx, ty) = if horizontal { (x + r, y) } else { (x, y + r) };
            a[(ty * w + tx) as usize] = m.a[(y * m.w + x) as usize] as u32;
        }
    }
    let (lines, len) = if horizontal { (h, w) } else { (w, h) };
    let at = |line: i32, i: i32| if horizontal { (line * w + i) as usize } else { (i * w + line) as usize };
    let mut tmp = vec![0u32; len as usize];
    for _ in 0..2 {
        for line in 0..lines {
            for i in 0..len {
                tmp[i as usize] = a[at(line, i)];
            }
            for i in 0..len {
                let (lo, hi) = ((i - r).max(0), (i + r).min(len - 1));
                let sum: u32 = (lo..=hi).map(|j| tmp[j as usize]).sum();
                a[at(line, i)] = sum / (2 * r + 1) as u32;
            }
        }
    }
    Mask { w, h, a: a.into_iter().map(|v| v.min(255) as u8).collect() }
}

/// The entry's icon: a crescent moon (Segoe Fluent/MDL2 U+E708) for prayer entries, else its
/// kind's glyph.
fn device_icon(d: &DeviceStatus, font: HFONT, light: bool) -> Mask {
    if d.key.starts_with("prayer:") {
        return mask("\u{E708}", font, light);
    }
    mask(&d.kind.glyph().to_string(), font, light)
}

struct Piece {
    /// Index of the entry this piece belongs to (for hover hit-testing), None for others.
    dev: Option<usize>,
    m: Mask,
    color: COLORREF,
    alpha: u32,
    gap_after: i32,
}

impl Piece {
    fn new(dev: Option<usize>, m: Mask, color: COLORREF, alpha: u32, gap_after: i32) -> Self {
        Piece { dev, m, color, alpha, gap_after }
    }
}

/// Every font the strip and the card draw with, for one DPI scale (creating a font and checking
/// its face costs a device context each time, so they are made once, not per render).
struct Fonts {
    scale: f32,
    icons: HFONT,
    text: HFONT,
    card_icon: HFONT,
    card_name: HFONT,
    card_big: HFONT,
    card_small: HFONT,
}

impl Fonts {
    fn new(s: f32) -> Self {
        let px = |v: f32| (v * s).round() as i32;
        Fonts {
            scale: s,
            icons: make_font(px(16.0), 400, "Segoe Fluent Icons", "Segoe MDL2 Assets", 0),
            text: make_font(px(13.0), 400, "Segoe UI Variable Text", "Segoe UI", px(12.0)),
            card_icon: make_font(px(16.0), 400, "Segoe Fluent Icons", "Segoe MDL2 Assets", 0),
            card_name: make_font(px(15.0), 600, "Segoe UI Variable Text", "Segoe UI", 0),
            card_big: make_font(px(30.0), 600, "Segoe UI Variable Display", "Segoe UI", 0),
            card_small: make_font(px(12.0), 400, "Segoe UI Variable Text", "Segoe UI", 0),
        }
    }
}

impl Drop for Fonts {
    fn drop(&mut self) {
        forget_masks();
        for f in [self.icons, self.text, self.card_icon, self.card_name, self.card_big, self.card_small] {
            unsafe {
                let _ = DeleteObject(HGDIOBJ(f.0));
            }
        }
    }
}

impl App {
    /// Creates the fonts for the current DPI scale when there are none yet or the scale changed.
    fn ensure_fonts(&mut self) {
        let s = self.scale();
        if self.fonts.as_ref().map(|f| f.scale) != Some(s) {
            self.fonts = Some(Fonts::new(s));
        }
    }

    /// Entry `i` of the strip.
    fn visible_at(&self, i: usize) -> Option<&DeviceStatus> {
        self.devices.get(i)
    }

    fn scale(&self) -> f32 {
        let dpi = unsafe { GetDpiForWindow(self.taskbar) };
        if dpi == 0 { 1.0 } else { dpi as f32 / 96.0 }
    }

    /// Opens the settings window (left click on the entry, or "Settings…" in the menu), once
    /// this message is done: see WM_OPEN_SETTINGS.
    fn open_settings(&mut self) {
        self.hide_tip();
        unsafe {
            let _ = PostMessageW(Some(self.main), WM_OPEN_SETTINGS, WPARAM(0), LPARAM(0));
        }
    }

    /// Shows a balloon for each prayer whose time has just come. If two are due in one check
    /// (practically never) the later one replaces the earlier balloon, which is kept simple
    /// on purpose: only the last is shown.
    fn notify_prayers(&mut self) {
        if let Some((title, text)) = prayer_balloons(&mut self.last_check, chrono::Local::now()).pop() {
            self.notify_info(&title, &text);
        }
    }

    /// Reads the entries again and draws the strip (at start, on TIMER_POLL, after resume, a
    /// clock change and saved settings). The cached cards are dropped only when an entry
    /// changed (their signatures would no longer match anyway).
    fn refresh(&mut self) {
        self.notify_prayers();
        let (fresh, lang) = entries();
        if lang != self.lang {
            self.lang = lang;
            self.card_cache.clear();
        }
        let same = fresh.len() == self.devices.len()
            && fresh.iter().zip(&self.devices).all(|(a, b)| {
                (&a.key, &a.name, a.percent, &a.level_text, &a.detail, &a.via) == (&b.key, &b.name, b.percent, &b.level_text, &b.detail, &b.via)
            });
        if !same {
            self.card_cache.clear();
        }
        self.devices = fresh;
        if self.fallback {
            self.sync_tray();
        } else {
            self.paint();
            // An open card shows the new text at once (the countdown ticks while it is open).
            if !same && self.card_anim.visible && self.card_anim.showing && !self.tip_on.0.is_null() {
                let (on, mut pt, mut rc) = (self.tip_on, POINT::default(), RECT::default());
                unsafe {
                    if GetCursorPos(&mut pt).is_ok() && GetWindowRect(on, &mut rc).is_ok() && PtInRect(&rc, pt).as_bool() {
                        let _ = ScreenToClient(on, &mut pt);
                        self.tip_for = None;
                        self.hover(on, pt.x, pt.y);
                    }
                }
            }
        }
    }

    /// Renders the strip and hands it to the layered window.
    fn paint(&mut self) {
        if self.crowded && !self.fallback {
            self.sync_tray();
        }
        if self.fallback {
            self.sync_tray();
            // Nothing is drawn: the animation frames stop once their time is up.
            self.sync_level_timer();
            return;
        }
        if self.strip.0.is_null() {
            return;
        }
        self.painted_for = self.render_target();
        let want = self.devices.iter().map(|d| (d.key.clone(), Some(d.clone()))).collect();
        let items = arrive_and_leave(&mut self.shown, &mut self.presence, want);
        // The main taskbar's widget.
        let target = self.bar_target(self.taskbar);
        let mut mv = std::mem::take(&mut self.mv);
        let before = mv.size;
        self.render(&mut mv, &items, target, self.strip);
        let resized = before != mv.size;
        self.mv = mv;
        if !self.popping(self.strip) {
            self.push(self.strip);
        }
        // Every copy on another monitor: rendered for its own taskbar.
        let copies: Vec<(HWND, HWND)> = self.mirrors.iter().chain(self.parked.iter()).copied().collect();
        self.views.retain(|k, _| copies.iter().any(|c| c.1.0 as isize == *k));
        let mut grown = Vec::new();
        for (bar, strip) in copies {
            let key = strip.0 as isize;
            let own = self.own_layout(strip);
            let mut v = self.views.remove(&key).unwrap_or_default();
            let before = v.size;
            let mut target = self.bar_target(bar);
            if own {
                // Its own place and look ("Mirror other widgets" off).
                if v.lay.is_none() {
                    v.lay = Some(load_layout(bar, &self.main_look()).unwrap_or_else(|| self.main_layout()));
                }
                let lay = v.lay.clone().unwrap_or_default();
                target.shift_y = lay.offset_y as f32;
                let main = self.main_look().switches();
                [self.compact, self.background] = lay.look.switches();
                self.render(&mut v, &items, target, strip);
                [self.compact, self.background] = main;
            } else {
                v.lay = None;
                self.render(&mut v, &items, target, strip);
            }
            let resized = before != v.size;
            self.views.insert(key, v);
            // A new size: its placement below gives it the image together with its new place.
            if resized && self.mirrors.iter().any(|m| m.1 == strip) {
                grown.push(strip);
            } else if !self.popping(strip) {
                self.push(strip);
            }
        }
        self.sync_slide_timer();
        self.sync_level_timer();
        let animating = !self.presence.is_empty() || self.levels_changing();
        if resized || !animating {
            self.last_place.2 = -1; // force a reposition with the new width
            self.place();
        }
        // The copies keep their left edge when their width changes: move them too, so their right
        // edge stays next to the clock (not only at the next timer tick).
        for i in 0..self.mirrors.len() {
            if !animating || grown.contains(&self.mirrors[i].1) {
                self.place_mirror_at(i);
            }
        }
    }

    /// DPI scale, orientation and size of the taskbar `bar` (what its widget is rendered for).
    fn bar_target(&self, bar: HWND) -> Target {
        let dpi = unsafe { GetDpiForWindow(bar) };
        let s = if dpi == 0 { 1.0 } else { dpi as f32 / 96.0 };
        let mut c = RECT::default();
        unsafe {
            let _ = GetClientRect(bar, &mut c);
        }
        let (w, h) = (c.right - c.left, c.bottom - c.top);
        let vertical = if bar == self.taskbar { self.vertical } else { h > w };
        Target { s, vertical, extent: if vertical { w } else { h }, shift_y: self.offset_y as f32 }
    }

    /// The fonts of the strip (icons, text) for DPI scale `s`.
    fn strip_fonts(&mut self, s: f32) -> (HFONT, HFONT) {
        let all = |f: &Fonts| (f.icons, f.text);
        if s == self.scale() {
            self.ensure_fonts();
            return self.fonts.as_ref().map(all).unwrap_or_default();
        }
        if !self.fonts_more.iter().any(|f| f.scale == s) {
            if self.fonts_more.len() >= 4 {
                self.fonts_more.remove(0);
            }
            self.fonts_more.push(Fonts::new(s));
        }
        self.fonts_more.iter().find(|f| f.scale == s).map(all).unwrap_or_default()
    }

    /// The mask of the level `text` (of the value `value`), its changed digits sliding in.
    fn level_mask(&mut self, id: &str, text: &str, value: i32, font: HFONT, light: bool) -> Mask {
        let now = Instant::now();
        let c = self.digits.entry(id.to_string()).or_insert_with(|| Change { from: text.into(), to: text.into(), up: false, at: now });
        // The value is kept beside the text: whether it went up.
        let last = self.digit_values.insert(id.to_string(), value).unwrap_or(value);
        if c.to != text {
            c.up = value >= last;
            c.from = std::mem::replace(&mut c.to, text.into());
            c.at = now;
        }
        let new = mask(text, font, light);
        if !c.going(now) {
            return new;
        }
        let (from, up, p) = (c.from.clone(), c.up, c.progress(now));
        slide_mask(&mask(&from, font, light), &new, up, p)
    }

    /// Some level is still on its way to a new value.
    fn levels_changing(&self) -> bool {
        let now = Instant::now();
        self.digits.values().any(|c| c.going(now))
    }

    /// TIMER_LEVEL runs while some level text slides to a new value.
    fn sync_level_timer(&self) {
        unsafe {
            if self.levels_changing() {
                SetTimer(Some(self.main), TIMER_LEVEL, 15, None);
            } else {
                let _ = KillTimer(Some(self.main), TIMER_LEVEL);
            }
        }
    }

    /// The pieces of every item (icon, then its text) drawn for DPI scale `s`.
    fn pieces(&mut self, items: &[Item], s: f32) -> Vec<Piece> {
        let px = |v: f32| (v * s).round() as i32;
        let light = self.light;
        let fg = if light { rgb(0, 0, 0) } else { rgb(255, 255, 255) };
        let (icons, text) = self.strip_fonts(s);
        let mut pieces: Vec<Piece> = Vec::new();
        for (i, it) in items.iter().enumerate() {
            let Some(d) = &it.dev else { continue };
            pieces.push(Piece::new(Some(i), device_icon(d, icons, light), fg, 255, px(5.0)));
            pieces.push(Piece::new(Some(i), self.level_mask(&d.key, &d.level(), d.percent, text, light), fg, 255, 0));
        }
        pieces
    }

    /// Renders one widget for `t` into `v` (pixels, size, hit ranges). `strip` is its window.
    fn render(&mut self, v: &mut View, items: &[Item], t: Target, strip: HWND) {
        let pieces = self.pieces(items, t.s);
        if t.vertical {
            let w = t.extent.clamp((32.0 * t.s).round() as i32, (160.0 * t.s).round() as i32);
            self.render_column(v, &pieces, items, w, t.s);
        } else {
            self.render_row(v, &pieces, items, t.extent, t.s, t.shift_y, self.row_padding(strip));
        }
        v.scale = t.s;
        v.vertical = t.vertical;
        v.lit = if strip == self.hovered { lit_pixels(&v.px, v.size, t.s, self.light) } else { Vec::new() };
    }

    /// Space at both ends of a horizontal strip.
    fn row_padding(&self, strip: HWND) -> f32 {
        // Explorer already supplies space on either side of a centered notification-area strip.
        if self.use_tray_space && strip == self.strip { 4.0 } else { 8.0 }
    }

    /// Whether the widget in `strip` fits at client `left`, `top` of `bar`, `w` wide.
    #[allow(clippy::too_many_arguments)]
    fn fits_at(&self, bar: HWND, br: RECT, left: i32, top: i32, w: i32, right: i32, lay: &Layout, shown: bool) -> bool {
        let mut x0 = POINT { x: left, y: top };
        unsafe {
            let _ = ClientToScreen(bar, &mut x0);
        }
        // Put there with the mouse: stays there.
        let age = if lay.side != SIDE_RIGHT { ROOM_LEFT_AGE } else { ROOM_AGE };
        lay.side == SIDE_FREE
            || prayerbar::tray_probe::room(bar, br, x0.x, x0.x + w, self.main, WM_TRAY_PROBED, age, shown).is_none_or(|r| r) && x0.x + w <= right
    }

    /// Whether the widget in `strip` has room on `bar` (see `fits_at`).
    #[allow(clippy::too_many_arguments)]
    fn has_room(&self, strip: HWND, bar: HWND, br: RECT, left: i32, top: i32, w: i32, right: i32, lay: &Layout) -> bool {
        let shown = unsafe { IsWindowVisible(strip).as_bool() };
        self.fits_at(bar, br, left, top, w, right, lay, shown)
    }

    /// Horizontal taskbar: the entries side by side, `bar_h` high.
    #[allow(clippy::too_many_arguments)]
    fn render_row(&mut self, v: &mut View, pieces: &[Piece], items: &[Item], bar_h: i32, s: f32, shift_y: f32, padding: f32) {
        let px = |x: f32| (x * s).round() as i32;
        let light = self.light;
        let h = bar_h.clamp(px(24.0), px(64.0));
        // The padding comes and goes with the first item and the last one.
        let fmax = items.iter().map(|it| it.f).fold(0.0, f32::max);
        let pad = px(padding) as f32 * fmax;
        let dev_gap = px(14.0) as f32;
        // Lay out: each item at its full width, taking only its share of it (the ones after it
        // follow at once), so an entry appearing makes room before it pops in.
        let n = items.len();
        let compact = self.compact && pieces.iter().all(|p| p.m.h * 2 + px(1.0) <= h);
        let mut xs = vec![0i32; pieces.len()];
        let mut ys = vec![None; pieces.len()];
        let mut ranges: Vec<(i32, i32)> = vec![(0, 0); n];
        // Compact: icons and texts differ in height; every entry gets the same two lines.
        let (icon_h, row_h) = compact_lines(&pieces.iter().map(|p| (p.dev, p.m.h)).collect::<Vec<_>>());
        let mut x = pad;
        let mut k = 0;
        for i in 0..n {
            if i > 0 {
                x += dev_gap * items[i - 1].f.min(items[i].f);
            }
            let start = x.round() as i32;
            let mut cx = 0;
            let first = k;
            while k < pieces.len() && pieces[k].dev == Some(i) {
                xs[k] = start + cx;
                cx += pieces[k].m.w + if pieces.get(k + 1).is_some_and(|q| q.dev == Some(i)) { pieces[k].gap_after } else { 0 };
                k += 1;
            }
            if compact && k > first + 1 {
                let icon = &pieces[first];
                let row_start = icon.m.w + icon.gap_after;
                let row_w = cx - row_start;
                let gap = px(1.0);
                let y = (h - icon_h - gap - row_h) / 2;
                cx = icon.m.w.max(row_w);
                xs[first] = start + (cx - icon.m.w) / 2;
                ys[first] = Some(y + (icon_h - icon.m.h) / 2);
                for j in first + 1..k {
                    xs[j] += (cx - row_w) / 2 - row_start;
                    ys[j] = Some(y + icon_h + gap + (row_h - pieces[j].m.h) / 2);
                }
            }
            ranges[i] = (start, start + cx);
            x += cx as f32 * items[i].f;
        }
        let w = ((x + pad).round() as i32).max(1);
        // Alpha 1 everywhere: fully transparent pixels of a layered window let clicks fall through.
        let mut cv = Canvas { w, h, px: vec![0x0100_0000; (w * h) as usize] };
        if self.background {
            // Rounded plate in the taskbar's own colour: keeps the text readable on a transparent
            // or restyled taskbar (e.g. TranslucentTB, Windhawk's Taskbar Styler).
            let plate = if light { rgb(243, 243, 243) } else { rgb(32, 32, 32) };
            cv.round_rect(px(4.0), px(6.0), plate, 235);
        }
        // Each visible entry owns its pieces plus half of the gap around them.
        v.hits.clear();
        for (i, it) in items.iter().enumerate() {
            if let Some(vi) = it.vis {
                let from = v.hits.last().map(|h| h.1).unwrap_or(0);
                v.hits.push((from, ranges[i].1 + (dev_gap / 2.0) as i32, vi));
            }
        }
        for ((p, &x), &y) in pieces.iter().zip(&xs).zip(&ys) {
            let y0 = (y.unwrap_or((h - p.m.h) / 2) + px(shift_y)).clamp(0, (h - p.m.h).max(0));
            match p.dev.filter(|&i| items[i].p < 1.0) {
                Some(i) => {
                    let c = ((ranges[i].0 + ranges[i].1) as f32 / 2.0, h as f32 / 2.0);
                    draw_popping(&mut cv, &p.m, (x, y0), c, items[i].p, s, p.color, p.alpha);
                }
                None => cv.draw(&p.m, x, y0, p.color, p.alpha),
            }
        }
        if let Some(last) = v.hits.last_mut() {
            last.1 = w;
        }
        v.size = SIZE { cx: w, cy: h };
        v.px = cv.px;
    }

    /// Vertical taskbar: each entry as its icon over its text, entries stacked, as wide as the
    /// taskbar. Hit ranges are rows (y).
    fn render_column(&mut self, v: &mut View, pieces: &[Piece], items: &[Item], w: i32, s: f32) {
        let light = self.light;
        let px = |x: f32| (x * s).round() as i32;
        let sizes: Vec<(Option<usize>, i32, i32)> = pieces.iter().map(|p| (p.dev, p.m.w, p.m.h)).collect();
        let (pad, dev_gap) = (px(8.0), px(12.0));
        let (placed, full_h, rows) = column_layout(&sizes, w, pad, px(2.0), dev_gap, px(2.0));
        let n = items.len();
        let mut ranges: Vec<(i32, i32)> = vec![(i32::MAX, 0); n];
        for (p, &(_, y, show)) in pieces.iter().zip(&placed) {
            if let (Some(i), true) = (p.dev, show) {
                ranges[i] = (ranges[i].0.min(y), ranges[i].1.max(y + p.m.h));
            }
        }
        // What each item gives back of its height while it appears or leaves: the items below it
        // move up by what the ones above gave back (the column stays on the notification area).
        let fmax = items.iter().map(|it| it.f).fold(0.0, f32::max);
        let mut gone = (1.0 - fmax) * pad as f32;
        let mut shift = vec![0i32; n];
        for i in 0..n {
            shift[i] = gone.round() as i32;
            gone += (1.0 - items[i].f) * (ranges[i].1 - ranges[i].0).max(0) as f32;
            if i + 1 < n {
                gone += (1.0 - items[i].f.min(items[i + 1].f)) * dev_gap as f32;
            }
        }
        let tail = gone.round() as i32;
        let h = (full_h - tail - ((1.0 - fmax) * pad as f32).round() as i32).max(1);
        for (i, r) in ranges.iter_mut().enumerate() {
            *r = (r.0 - shift[i], r.1 - shift[i]);
        }
        let ys: Vec<i32> = pieces.iter().zip(&placed).map(|(p, &(_, y, _))| y - p.dev.map(|i| shift[i]).unwrap_or(tail)).collect();
        let mut hits: Vec<(i32, i32, usize)> = rows.iter().filter_map(|&(a, b, i)| items[i].vis.map(|vi| (a - shift[i], b - shift[i], vi))).collect();
        if let Some(first) = hits.first_mut() {
            first.0 = 0;
        }
        if let Some(last) = hits.last_mut() {
            last.1 = h;
        }
        let mut cv = Canvas { w, h, px: vec![0x0100_0000; (w * h) as usize] };
        if self.background {
            let plate = if light { rgb(243, 243, 243) } else { rgb(32, 32, 32) };
            cv.round_rect(0, px(6.0), plate, 235);
        }
        for ((p, &(x, _, show)), &y) in pieces.iter().zip(&placed).zip(&ys) {
            if !show {
                continue;
            }
            match p.dev.filter(|&i| items[i].p < 1.0) {
                Some(i) => {
                    let c = (w as f32 / 2.0, (ranges[i].0 + ranges[i].1) as f32 / 2.0);
                    draw_popping(&mut cv, &p.m, (x, y), c, items[i].p, s, p.color, p.alpha);
                }
                None => cv.draw(&p.m, x, y, p.color, p.alpha),
            }
        }
        v.hits = hits;
        v.size = SIZE { cx: w, cy: h };
        v.px = cv.px;
    }

    /// The widget of `strip` (the main taskbar's or a copy's).
    fn view(&self, strip: HWND) -> Option<&View> {
        if strip == self.strip { Some(&self.mv) } else { self.views.get(&(strip.0 as isize)) }
    }

    fn view_mut(&mut self, strip: HWND) -> Option<&mut View> {
        if strip == self.strip { Some(&mut self.mv) } else { self.views.get_mut(&(strip.0 as isize)) }
    }

    /// Whether `strip` is drawn for a vertical taskbar.
    fn strip_vertical(&self, strip: HWND) -> bool {
        self.view(strip).map_or(self.vertical, |v| v.vertical)
    }

    /// The main widget's place and order (every widget's with "Mirror other widgets" on).
    fn main_layout(&self) -> Layout {
        Layout { side: self.side, offset: self.offset, offset_y: self.offset_y, free_x: self.free_x, look: self.main_look() }
    }

    fn main_look(&self) -> Look {
        Look::from_switches([self.compact, self.background])
    }

    /// `strip` is a copy with its own place and order ("Mirror other widgets" off).
    fn own_layout(&self, strip: HWND) -> bool {
        !self.mirroring && strip != self.strip && self.mirrors.iter().chain(self.parked.iter()).any(|m| m.1 == strip)
    }

    /// Place and order of the widget in `strip`.
    fn layout_of(&self, strip: HWND) -> Layout {
        if self.own_layout(strip)
            && let Some(lay) = self.view(strip).and_then(|v| v.lay.clone())
        {
            return lay;
        }
        if self.own_layout(strip) {
            return load_layout(self.bar_of(strip), &self.main_look()).unwrap_or_else(|| self.main_layout());
        }
        self.main_layout()
    }

    /// Taskbar of `strip` (the main one for the main strip or an unknown window).
    fn bar_of(&self, strip: HWND) -> HWND {
        self.mirrors.iter().chain(self.parked.iter()).find(|m| m.1 == strip).map_or(self.taskbar, |m| m.0)
    }

    /// Left edge (client x of `bar`) of a widget `w` wide on the horizontal taskbar `bar` (screen
    /// rectangle `br`, notification area from screen x `right`) with layout `lay`. None while
    /// the taskbar's items are not known yet (WM_TRAY_PROBED places it once they are).
    #[allow(clippy::too_many_arguments)]
    fn widget_left(&self, bar: HWND, br: RECT, right: i32, w: i32, s: f32, lay: &Layout) -> Option<i32> {
        let to_client = |x: i32| {
            let mut p = POINT { x, y: br.top };
            unsafe {
                let _ = ScreenToClient(bar, &mut p);
            }
            p.x
        };
        let gap = (6.0 * s) as i32;
        // Before the icons needs centred icons: at the left end otherwise.
        let side = if lay.side == SIDE_BEFORE && !taskbar_centred() { SIDE_LEFT } else { lay.side };
        let exclude = || screen_spans(bar, &foreign_widgets(bar));
        use prayerbar::tray_probe as tp;
        Some(match side {
            SIDE_LEFT => to_client(tp::left_content_end(bar, br, self.main, WM_TRAY_PROBED)?) + gap,
            SIDE_ICONS => to_client(tp::icons_end(bar, br, right, &exclude(), self.main, WM_TRAY_PROBED)?) + gap,
            SIDE_BEFORE => (to_client(tp::icons_start(bar, br, right, &exclude(), self.main, WM_TRAY_PROBED)?) - w - gap).max(0),
            SIDE_FREE => ((lay.free_x as f32 * s).round() as i32).clamp(0, (to_client(right) - w - (2.0 * s) as i32).max(0)),
            _ => {
                let mut left = to_client(right) - w - (2.0 * s) as i32;
                // Optional extra gap (DPI-independent px), e.g. to sit next to another taskbar widget.
                if lay.offset > 0 {
                    left -= (lay.offset as f32 * s) as i32;
                }
                // Other programs' widgets in the taskbar, and the taskbar's own items next to the
                // notification area (the weather button when the icons are on the left): sit left
                // of them instead of on top, but never over the task buttons.
                let pad = (4.0 * s) as i32;
                let mut others = foreign_widgets(bar);
                let mut floor = 0;
                if let Some((items, end)) = tp::items_and_buttons_end(bar, br, self.main, WM_TRAY_PROBED, ROOM_AGE, taskbar_centred()) {
                    others.extend(items.iter().map(|&(a, b)| (to_client(a), to_client(b))));
                    floor = to_client(end) + pad;
                }
                clear_spot(left, w, pad, &others, floor)
            }
        })
    }

    /// TIMER_SLIDE runs while entries appear or leave.
    fn sync_slide_timer(&self) {
        unsafe {
            if self.presence.is_empty() {
                let _ = KillTimer(Some(self.main), TIMER_SLIDE);
            } else {
                SetTimer(Some(self.main), TIMER_SLIDE, 15, None);
            }
        }
    }

    /// Shows or removes the hover plate when the mouse enters or leaves a strip.
    fn set_hovered(&mut self, on: HWND) {
        if on == self.hovered {
            return;
        }
        let old = std::mem::replace(&mut self.hovered, on);
        let light = self.light;
        if !on.0.is_null()
            && let Some(v) = self.view_mut(on)
        {
            v.lit = lit_pixels(&v.px, v.size, v.scale, light);
        }
        for strip in [old, on] {
            if !strip.0.is_null() && is_our_strip(strip) {
                self.push(strip);
            }
        }
    }

    /// push(), with the compositor made to draw the window again: sent a step fainter first, so the
    /// image differs from what it holds.
    fn redraw(&self, strip: HWND) {
        let Some(v) = self.view(strip) else { return };
        let px = if strip == self.hovered && v.lit.len() == v.px.len() { &v.lit } else { &v.px };
        self.push_alpha(strip, px, v.size, None, 254);
        self.push(strip);
    }

    /// Hands the last render to a strip window (the main strip or a mirror).
    fn push(&self, strip: HWND) {
        let Some(v) = self.view(strip) else { return };
        let px = if strip == self.hovered && v.lit.len() == v.px.len() { &v.lit } else { &v.px };
        self.push_px_at(strip, px, v.size, None);
    }



    /// Like push_px, and moves the window to `at` (screen) in the same step: a copy that changes
    /// size and place shows the new image in the new place at once, never for a frame in between.
    fn push_px_at(&self, strip: HWND, px: &[u32], size: SIZE, at: Option<POINT>) {
        self.push_alpha(strip, px, size, at, 255);
    }

    /// push_px_at at the window opacity `alpha`.
    fn push_alpha(&self, strip: HWND, px: &[u32], size: SIZE, at: Option<POINT>, alpha: u8) {
        let (w, h) = (size.cx, size.cy);
        if strip.0.is_null() || px.len() != (w * h) as usize {
            return;
        }
        unsafe {
            let screen = GetDC(None);
            let mem = CreateCompatibleDC(Some(screen));
            let bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w,
                    biHeight: -h,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits: *mut c_void = std::ptr::null_mut();
            if let Ok(bmp) = CreateDIBSection(Some(mem), &bmi, DIB_RGB_COLORS, &mut bits, None, 0) {
                std::ptr::copy_nonoverlapping(px.as_ptr(), bits as *mut u32, px.len());
                let ob = SelectObject(mem, HGDIOBJ(bmp.0));
                let src = POINT::default();
                let bf = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, BlendFlags: 0, SourceConstantAlpha: alpha, AlphaFormat: AC_SRC_ALPHA as u8 };
                let _ = UpdateLayeredWindow(strip, Some(screen), at.as_ref().map(|p| p as *const POINT), Some(&size), Some(mem), Some(&src), COLORREF(0), Some(&bf), ULW_ALPHA);
                SelectObject(mem, ob);
                let _ = DeleteObject(HGDIOBJ(bmp.0));
            }
            let _ = DeleteDC(mem);
            ReleaseDC(None, screen);
        }
    }

    // ---- taskbar placement ---------------------------------------------------------------------

    /// What the strip has to be rendered for right now: taskbar height, DPI and theme.
    fn render_target(&self) -> (i32, u32, bool) {
        let mut client = RECT::default();
        unsafe {
            let _ = GetClientRect(self.taskbar, &mut client);
            ((client.right - client.left) << 12 | (client.bottom - client.top), GetDpiForWindow(self.taskbar), self.light)
        }
    }

    /// Creates the strip as a child of the taskbar (again, after Explorer restarted). Returns false
    /// when the taskbar cannot host it right now: no taskbar / notification area (Explorer is
    /// restarting or uses an unknown layout), or a vertical taskbar.
    fn ensure_strip(&mut self) -> bool {
        unsafe {
            // The strip is only valid while it still is a window and a child of a live taskbar; a
            // handle that outlived Explorer can be reused by an unrelated window.
            let alive = !self.strip.0.is_null()
                && IsWindow(Some(self.strip)).as_bool()
                && IsWindow(Some(self.taskbar)).as_bool()
                && has_sdtaskbar(self.taskbar) == self.strip_popup
                && if self.strip_popup {
                    GetWindow(self.strip, GW_OWNER).is_ok_and(|p| p == self.taskbar)
                } else {
                    GetParent(self.strip).is_ok_and(|p| p == self.taskbar)
                };
            if alive && MENU_OPEN.load(std::sync::atomic::Ordering::Relaxed) {
                // Don't tear down the menu's owner because of a momentary layout change.
                return true;
            }
            if !alive {
                if is_our_strip(self.strip) {
                    let _ = DestroyWindow(self.strip);
                }
                self.strip = HWND::default();
                self.strip_popup = false;
                let Ok(taskbar) = FindWindowW(w!("Shell_TrayWnd"), None) else {
                    dbg_log("no Shell_TrayWnd");
                    return false;
                };
                if FindWindowExW(Some(taskbar), None, w!("TrayNotifyWnd"), None).is_err() {
                    dbg_log("no TrayNotifyWnd");
                    return false;
                }
                self.taskbar = taskbar;
            }
            let mut bar = RECT::default();
            let _ = GetWindowRect(self.taskbar, &mut bar);
            let vertical = bar.bottom - bar.top > bar.right - bar.left;
            if vertical != self.vertical {
                // Turned between horizontal and vertical: lay the strip out again.
                self.vertical = vertical;
                self.painted_for = Default::default();
                self.last_place = Default::default();
            }
            if alive {
                return true;
            }
            let popup = has_sdtaskbar(self.taskbar);
            let Some(strip) = (if popup { create_copy(self.taskbar) } else { create_strip(self.taskbar) }) else {
                return false;
            };
            dbg_log(&format!("strip created {:?} parent {:?} popup {}", strip, self.taskbar, popup));
            self.strip = strip;
            self.strip_popup = popup;
            self.last_place = Default::default();
            // Shown only on another monitor: the new main strip stays hidden from the start (no
            // flash on the main taskbar before the first sync hides it).
            self.primary_hidden = self.chosen_bars().1;
        }
        if !self.fallback {
            self.paint();
            // While copies on other monitors still wait for their place, place() shows it with them.
            if !self.primary_hidden
                && self.mirrors_ready
                && !(self.strip_popup && unsafe { fullscreen_over(self.taskbar) || !IsWindowVisible(self.taskbar).as_bool() })
            {
                unsafe {
                    let _ = ShowWindow(self.strip, SW_SHOWNOACTIVATE);
                }
            }
        }
        true
    }

    /// Destroys any other strip window of this process on the taskbar (only `self.strip` may exist).
    fn remove_orphan_strips(&self) {
        unsafe {
            let mut after: Option<HWND> = None;
            while let Ok(h) = FindWindowExW(Some(self.taskbar), after, STRIP_CLASS, None) {
                if h.0.is_null() {
                    break;
                }
                after = Some(h);
                if h != self.strip && is_our_strip(h) {
                    dbg_log(&format!("removing orphaned strip {h:?}"));
                    let _ = DestroyWindow(h);
                }
            }
        }
    }

    /// Switches between the taskbar strip and notification-area icons.
    fn set_fallback(&mut self, on: bool) {
        if self.fallback == on {
            return;
        }
        dbg_log(&format!("fallback to notification-area icons: {on}"));
        self.fallback = on;
        // Recomputed by the next tick (sync_crowded) once the strip is back.
        self.crowded = false;
        self.crowded_ticks = 0;
        self.short_ticks.clear();
        if on {
            self.hide_tip();
            self.drop_mirrors();
            if !self.strip.0.is_null() {
                unsafe {
                    let _ = ShowWindow(self.strip, SW_HIDE);
                }
            }
            self.sync_tray();
        } else {
            self.remove_tray();
            self.last_place = Default::default();
            self.paint();
        }
    }

    /// One tick of the 1 s placement timer: keep the strip in place, or fall back.
    fn tick(&mut self) {
        if !self.use_tray_space || self.icons_mode || self.primary_hidden || self.vertical {
            self.tray_space.clear(self.main);
        }
        if std::env::var_os("PB_FORCE_FALLBACK").is_some() {
            return;
        }
        // Icons aligned anew: the weather button and the task buttons move with no window opening
        // or closing, so look at the taskbar's items again while they move.
        if alignment_changed(&mut self.centred, taskbar_centred()) && !self.vertical && !self.fallback {
            prayerbar::tray_probe::left_refresh_soon();
            self.left_probes = ALIGN_PROBES;
            unsafe {
                SetTimer(Some(self.main), TIMER_LEFT_PROBE, 200, None);
            }
        }
        if self.icons_mode {
            // Notification-area icons by choice: Windows owns their place and order.
            if !self.fallback {
                self.set_fallback(true);
            }
            return;
        }
        if self.ensure_strip() {
            self.remove_orphan_strips();
            self.fail_ticks = 0;
            if self.fallback {
                self.set_fallback(false);
            }
            // Re-render when the taskbar changed height, DPI or theme since the last render
            // (e.g. after leaving a full-screen game).
            if self.render_target() != self.painted_for {
                self.paint();
            } else {
                self.place();
            }
            self.sync_mirrors();
            self.sync_crowded();
            self.keep_reveal_edges();
        } else {
            self.fail_ticks += 1;
            if self.fail_ticks >= FALLBACK_AFTER_TICKS {
                self.set_fallback(true);
            }
        }
    }

    /// Every widget leaves an auto-hiding taskbar's screen edge to the taskbar.
    fn keep_reveal_edges(&self) {
        let hides = taskbar_autohides();
        for &(bar, strip) in std::iter::once(&(self.taskbar, self.strip)).chain(&self.mirrors).chain(&self.parked) {
            if !strip.0.is_null() {
                keep_reveal_edge(bar, strip, hides);
            }
        }
    }

    /// Drops the last room answer for `bar`. A placement that could not be decided (UI Automation
    /// still pending, taskbar hidden by a game, copy not rendered yet...) must not leave an old
    /// "no room" behind for this tick to announce.
    fn forget_room(&self, bar: HWND) {
        self.rooms.borrow_mut().remove(&(bar.0 as isize));
    }

    /// No taskbar the widget is shown on has room beside its task buttons: the levels move to
    /// notification-area icons (said once in a notification) until one has room again.
    fn sync_crowded(&mut self) {
        // A mode switch while the menu is up would hide the strip that owns it (#609, menu).
        if MENU_OPEN.load(std::sync::atomic::Ordering::Relaxed) {
            return;
        }
        let mut bars: Vec<isize> = self.mirrors.iter().map(|m| m.0.0 as isize).collect();
        if !self.primary_hidden {
            bars.push(self.taskbar.0 as isize);
        }
        let crowded = {
            let rooms = self.rooms.borrow();
            !bars.is_empty() && bars.iter().all(|b| rooms.get(b) == Some(&false))
        };
        // One taskbar without room while others have it: said for that monitor.
        let short: HashSet<isize> = {
            let rooms = self.rooms.borrow();
            bars.iter().filter(|b| rooms.get(b) == Some(&false)).copied().collect()
        };
        // A tray-icon change lasting a single tick used to send a notification and switch to
        // notification-area icons, then switch straight back (#609). Require the answer to hold
        // for a few ticks before saying it or changing modes.
        self.short_ticks.retain(|b, _| short.contains(b));
        let new: Vec<isize> = short.iter().filter_map(|b| {
            let n = self.short_ticks.entry(*b).or_insert(0);
            *n += 1;
            (*n == ROOM_SAID_TICKS).then_some(*b)
        }).collect();
        if crowded {
            if !new.is_empty() {
                dbg_log("not enough room on any taskbar: notification-area icons");
            }
        } else {
            for b in new {
                if self.short_said.get(&b).is_none_or(|t| t.elapsed().as_secs() >= 600) {
                    self.short_said.insert(b, Instant::now());
                    let label = monitor_label(HWND(b as *mut c_void));
                    dbg_log(&format!("not enough room on {label}"));
                    self.notify_info(&trf("Not enough room on the taskbar of {monitor}", &[("monitor", &label)]), &tr(SHORT_ROOM_TEXT));
                }
            }
        }
        if crowded == self.crowded {
            self.crowded_ticks = 0;
            return;
        }
        self.crowded_ticks += 1;
        if self.crowded_ticks < if crowded { CROWDED_ENTER_TICKS } else { CROWDED_CONFIRM_TICKS } {
            return;
        }
        self.crowded_ticks = 0;
        self.crowded = crowded;
        dbg_log(&format!("not enough room on the taskbar: {crowded}"));
        if crowded_notice(&mut self.crowded_said, crowded) {
            self.notify_info(&tr(CROWDED_TITLE), &tr(CROWDED_TEXT));
        }
        if crowded {
            self.sync_tray();
        } else if !self.fallback {
            self.remove_tray();
        }
    }

    // ---- other monitors ("Show widget on") -----------------------------------------------------

    /// Keeps one copy of the strip on the taskbar of each extra monitor the user chose (left to
    /// right), next to that taskbar's clock. Taskbars of other monitors exist only when Windows
    /// shows the taskbar on all displays.
    fn sync_mirrors(&mut self) {
        // A menu opened on a copy owns that strip too: keep the copies as they are until it closes.
        if MENU_OPEN.load(std::sync::atomic::Ordering::Relaxed) {
            return;
        }
        if self.fallback || self.strip.0.is_null() {
            self.drop_mirrors();
            self.mirrors_ready = true;
            return;
        }
        let (bars, hide_primary) = self.chosen_bars();
        self.set_primary_hidden(hide_primary);
        // The notification bell or a longer date moves every taskbar's clock: check the Windows 11
        // secondary taskbars again when the main taskbar's notification area changes.
        if !bars.is_empty() {
            unsafe {
                if let Ok(tray) = FindWindowExW(Some(self.taskbar), None, w!("TrayNotifyWnd"), None) {
                    let mut tr = RECT::default();
                    let _ = GetWindowRect(tray, &mut tr);
                    if tr != self.main_tray {
                        self.main_tray = tr;
                        prayerbar::tray_probe::taskbars_changed();
                    }
                }
            }
        }
        // Drop copies whose taskbar is gone or no longer wanted.
        let all_bars = secondary_taskbars();
        // A taskbar that hides itself moves its children with its animation; a popup over it came up
        // late and lingered (#901, PR #902).
        let hides = taskbar_autohides();
        let child = |bar: HWND| hides && !segmented(bar);
        let usable = |bar: HWND, strip: HWND| strip_on(bar, strip, child(bar)) || (strip_on(bar, strip, true) && slid_away(bar));
        let create = |bar: HWND| if child(bar) { create_strip(bar) } else { create_copy(bar) };
        let mut keep = Vec::new();
        for (bar, strip) in std::mem::take(&mut self.mirrors) {
            if bars.contains(&bar) && usable(bar, strip) {
                keep.push((bar, strip));
            } else if all_bars.contains(&bar) && usable(bar, strip) {
                // No longer wanted on that monitor: pops out, then waits hidden for its return.
                if unsafe { IsWindowVisible(strip).as_bool() } {
                    self.start_pop(strip, true);
                }
                self.parked.push((bar, strip));
            } else if is_our_strip(strip) {
                unsafe {
                    let _ = DestroyWindow(strip);
                }
            }
        }
        self.mirrors = keep;
        // Parked copies whose taskbar is gone go too.
        for (bar, strip) in std::mem::take(&mut self.parked) {
            if all_bars.contains(&bar) && usable(bar, strip) {
                self.parked.push((bar, strip));
            } else if is_our_strip(strip) {
                self.mirror_in.retain(|(h, _, _)| *h != strip);
                unsafe {
                    let _ = DestroyWindow(strip);
                }
            }
        }
        let mut added = false;
        for bar in bars {
            if self.mirrors.iter().any(|m| m.0 == bar) {
                continue;
            }
            // A parked copy comes back (it pops in when place_mirror_at shows it).
            let strip = match self.parked.iter().position(|m| m.0 == bar) {
                Some(i) => self.parked.remove(i).1,
                None => {
                    let Some(strip) = create(bar) else { continue };
                    dbg_log(&format!("mirror strip {strip:?} on {bar:?}"));
                    strip
                }
            };
            self.mirrors.push((bar, strip));
            added = true;
        }
        // Every other taskbar gets a hidden copy ready, so the widget can appear there smoothly.
        for bar in all_bars {
            if self.mirrors.iter().any(|m| m.0 == bar) || self.parked.iter().any(|m| m.0 == bar) {
                continue;
            }
            if let Some(strip) = create(bar) {
                dbg_log(&format!("parked strip {strip:?} on {bar:?}"));
                self.parked.push((bar, strip));
                added = true;
            }
        }
        if added {
            self.paint(); // their own render, for their own taskbars
        }
        // Stray copies (e.g. left by an Explorer restart): our popups not in either list.
        {
            unsafe {
                let mut after: Option<HWND> = None;
                while let Ok(h) = FindWindowExW(None, after, STRIP_CLASS, None) {
                    if h.0.is_null() {
                        break;
                    }
                    after = Some(h);
                    if h != self.strip
                        && !self.mirrors.iter().any(|m| m.1 == h)
                        && !self.parked.iter().any(|m| m.1 == h)
                        && !self.popping(h)
                        && is_our_strip(h)
                    {
                        let _ = DestroyWindow(h);
                    }
                }
            }
        }
        let mut pending = false;
        for i in 0..self.mirrors.len() {
            pending |= self.place_mirror_at(i);
        }
        // The main strip waits for the copies, so all taskbars show the widget at the same moment.
        let was_ready = self.mirrors_ready;
        self.mirrors_ready = !pending;
        if self.mirrors_ready && !was_ready {
            self.last_place = Default::default();
            self.place();
        }
    }

    /// Taskbars of other monitors that show a copy of the widget, and whether the main taskbar's
    /// strip is hidden (the widget is shown only on one other monitor that is connected).
    fn chosen_bars(&self) -> (Vec<HWND>, bool) {
        let others = secondary_taskbars();
        match self.choice.as_str() {
            "all" => (others, false),
            "main" => (Vec::new(), false),
            id => {
                let ids: Vec<String> = others.iter().map(|b| monitor_id(*b)).collect();
                match find_monitor(&ids, id) {
                    Some(i) => (vec![others[i]], true),
                    None => (Vec::new(), false), // that monitor is not connected: main taskbar meanwhile
                }
            }
        }
    }

    /// Hides the main taskbar's strip while the widget is shown only on another monitor.
    fn set_primary_hidden(&mut self, hide: bool) {
        if self.strip.0.is_null() {
            self.primary_hidden = hide;
            return;
        }
        unsafe {
            if hide {
                if IsWindowVisible(self.strip).as_bool() && !self.primary_hidden {
                    // Leaving the main taskbar for another monitor: pops out, then hides.
                    self.start_pop(self.strip, true);
                } else if IsWindowVisible(self.strip).as_bool() && !self.popping(self.strip) {
                    let _ = ShowWindow(self.strip, SW_HIDE);
                }
                if !self.primary_hidden {
                    self.hide_tip();
                    // Windows 10 layout: give the task buttons their full width back.
                    if let (Ok(rebar), Ok(tray)) =
                        (FindWindowExW(Some(self.taskbar), None, w!("ReBarWindow32"), None), FindWindowExW(Some(self.taskbar), None, w!("TrayNotifyWnd"), None))
                    {
                        let (mut rr, mut tr) = (RECT::default(), RECT::default());
                        let _ = GetWindowRect(rebar, &mut rr);
                        let _ = GetWindowRect(tray, &mut tr);
                        let mut tl = POINT { x: rr.left, y: rr.top };
                        let mut tp = POINT { x: tr.left, y: tr.top };
                        let _ = ScreenToClient(self.taskbar, &mut tl);
                        let _ = ScreenToClient(self.taskbar, &mut tp);
                        if tp.x > tl.x {
                            let _ = MoveWindow(rebar, tl.x, tl.y, tp.x - tl.x, rr.bottom - rr.top, true);
                        }
                    }
                }
            } else if self.primary_hidden {
                self.last_place = Default::default();
                self.primary_hidden = false;
                let was = IsWindowVisible(self.strip).as_bool() && !self.popping(self.strip);
                self.place();
                if !was && IsWindowVisible(self.strip).as_bool() {
                    self.start_pop(self.strip, false);
                }
            }
        }
        self.primary_hidden = hide;
    }

    fn drop_mirrors(&mut self) {
        self.set_primary_hidden(false);
        self.mirror_in.retain(|(h, _, _)| *h == self.strip);
        let mut all = std::mem::take(&mut self.mirrors);
        all.append(&mut self.parked);
        for (_, strip) in all {
            if is_our_strip(strip) {
                unsafe {
                    let _ = DestroyWindow(strip);
                }
            }
        }
    }

    /// Places copy `i`; when that shows it (new, or hidden until now) it pops in with fresh content.
    fn place_mirror_at(&mut self, i: usize) -> bool {
        let (bar, strip) = self.mirrors[i];
        self.place_widget(bar, strip)
    }

    /// Places the popup widget `strip` on `bar` (a copy, or the sensors' widget).
    fn place_widget(&mut self, bar: HWND, strip: HWND) -> bool {
        let was = unsafe { IsWindowVisible(strip).as_bool() };
        if was && MENU_OPEN.load(std::sync::atomic::Ordering::Relaxed) {
            return true; // its menu is open: never pop it out now
        }
        // Shown on a taskbar that is hidden or sliding: it stays as it is (see slid_away).
        if is_child(strip) && unsafe { GetWindowLongW(strip, GWL_STYLE) as u32 & WS_VISIBLE.0 != 0 } && slid_away(bar) {
            return false;
        }
        let pending = self.place_mirror(bar, strip);
        let out = std::mem::take(&mut *self.pop_out.borrow_mut());
        if out.contains(&strip) {
            // No room on its taskbar any more: pops out, then hides.
            if !self.leaving(strip) {
                self.start_pop(strip, true);
            }
            return pending;
        }
        if self.leaving(strip) && unsafe { IsWindowVisible(strip).as_bool() } {
            // Room again while it was popping out: it turns around.
            self.start_pop(strip, false);
        } else if !was && unsafe { IsWindowVisible(strip).as_bool() } {
            self.start_pop(strip, false);
        } else if !self.popping(strip) && unsafe { IsWindowVisible(strip).as_bool() } {
            // A copy could stay invisible until the mouse went over it: its taskbar came to lie
            // above it, or what it showed got lost on the way to the screen (an unchanged image
            // sent again does not always help). Every tick it is put back on top, and every
            // REDRAW_EVERY redrawn.
            raise_over(bar, strip);
            if self.redrawn.get(&(strip.0 as isize)).is_none_or(|at| at.elapsed() >= REDRAW_EVERY) {
                self.redrawn.insert(strip.0 as isize, Instant::now());
                self.redraw(strip);
            }
        }
        pending
    }

    /// A strip is popping out.
    fn leaving(&self, strip: HWND) -> bool {
        self.mirror_in.iter().any(|(h, _, l)| *h == strip && *l)
    }

    /// A strip is popping in or out (its frames come from TIMER_MIRROR_IN).
    fn popping(&self, strip: HWND) -> bool {
        self.mirror_in.iter().any(|(h, _, _)| *h == strip)
    }

    /// Starts `strip` popping in, or out (`leaving`). A strip turning around part-way continues
    /// from where it is.
    fn start_pop(&mut self, strip: HWND, leaving: bool) {
        let now = Instant::now();
        let t0 = match self.mirror_in.iter().position(|(h, _, _)| *h == strip) {
            Some(i) => {
                let (_, t, was_leaving) = self.mirror_in.remove(i);
                let done = (t.elapsed().as_secs_f32() * 1000.0 / MIRROR_IN_MS).min(1.0);
                if was_leaving == leaving {
                    t
                } else {
                    now - std::time::Duration::from_secs_f32((1.0 - done) * MIRROR_IN_MS / 1000.0)
                }
            }
            None => now,
        };
        self.mirror_in.push((strip, t0, leaving));
        let p = (t0.elapsed().as_secs_f32() * 1000.0 / MIRROR_IN_MS).min(1.0);
        self.mirror_in_frame(strip, if leaving { 1.0 - p } else { p });
        unsafe {
            SetTimer(Some(self.main), TIMER_MIRROR_IN, 15, None);
        }
    }

    /// One frame of a copy popping in (`p` 0 to 1): it grows from 60 % around its centre with a
    /// small overshoot, fades in and is blurred while it moves, like the devices on the strip.
    fn mirror_in_frame(&self, strip: HWND, p: f32) {
        let Some(v) = self.view(strip) else { return };
        if p <= 0.0 {
            self.push_px_at(strip, &vec![0; v.px.len()], v.size, None);
            return;
        }
        if p >= 1.0 {
            self.push(strip);
            return;
        }
        let (c1, c3) = (1.70158f32, 2.70158f32);
        let back = 1.0 + c3 * (p - 1.0).powi(3) + c1 * (p - 1.0).powi(2);
        let k = (0.6 + 0.4 * back).max(0.05);
        let blur = ((1.0 - p) * (1.0 - p) * 4.0 * v.scale).round() as usize;
        let fade = p * p * (3.0 - 2.0 * p);
        let px = pop_pixels(&v.px, v.size.cx as usize, v.size.cy as usize, k, blur, fade);
        self.push_px_at(strip, &px, v.size, None);
    }

    /// TIMER_MIRROR_IN: advances the strips popping in or out; a copy that has popped out is
    /// destroyed, the main strip hidden. Stops when none is left.
    fn mirror_in_step(&mut self) {
        let list = std::mem::take(&mut self.mirror_in);
        for (strip, t0, leaving) in list {
            let p = (t0.elapsed().as_secs_f32() * 1000.0 / MIRROR_IN_MS).min(1.0);
            self.mirror_in_frame(strip, if leaving { 1.0 - p } else { p });
            if p < 1.0 {
                self.mirror_in.push((strip, t0, leaving));
            } else if leaving {
                unsafe {
                    // The main strip, a parked copy and a copy hidden for lack of room wait hidden.
                    if strip == self.strip || self.parked.iter().any(|m| m.1 == strip) || self.mirrors.iter().any(|m| m.1 == strip) {
                        let _ = ShowWindow(strip, SW_HIDE);
                        self.push(strip); // full content again for its next appearance
                    } else if is_our_strip(strip) && !self.mirrors.iter().any(|m| m.1 == strip) {
                        let _ = DestroyWindow(strip);
                    }
                }
            }
        }
        if self.mirror_in.is_empty() {
            unsafe {
                let _ = KillTimer(Some(self.main), TIMER_MIRROR_IN);
            }
        }
    }

    /// Places a copy just left of the secondary taskbar's clock (Windows 10 / ExplorerPatcher
    /// layout), or, when there is no clock window (Windows 11 draws it itself), just left of the
    /// first notification-area item that UI Automation reports (see tray_probe).
    /// Returns true while the copy is hidden because its place is not known yet.
    fn place_mirror(&self, bar: HWND, strip: HWND) -> bool {
        let forget = |a: &Self| a.forget_room(bar);
        unsafe {
            // A copy is a topmost window of its own: it must not stay over a full-screen game or
            // video on that monitor (the taskbar itself goes behind those).
            if !is_child(strip) && fullscreen_over(bar) {
                forget(self);
                if IsWindowVisible(strip).as_bool() {
                    let _ = ShowWindow(strip, SW_HIDE);
                }
                return false;
            }
            let mut br = RECT::default();
            let _ = GetWindowRect(bar, &mut br);
            let dpi = GetDpiForWindow(bar);
            let s = if dpi == 0 { 1.0 } else { dpi as f32 / 96.0 };
            // Its own render: its own size, for its own taskbar's orientation.
            let Some(size) = self.view(strip).filter(|v| v.size.cx > 0).map(|v| v.size) else {
                forget(self);
                return true;
            };
            if br.bottom - br.top > br.right - br.left {
                // A vertical taskbar (left / right): like the main one, just above its clock and
                // centred across its width.
                if !self.strip_vertical(strip) {
                    forget(self);
                    return true; // rendered for a horizontal one: drawn again first
                }
                dbg_log(&format!("mirror: vertical bar {bar:?} rect {},{},{},{} main vertical {}", br.left, br.top, br.right, br.bottom, self.vertical));
                let bottom = match FindWindowExW(Some(bar), None, w!("ClockButton"), None) {
                    Ok(clock) if !clock.0.is_null() && IsWindowVisible(clock).as_bool() => {
                        let mut cr = RECT::default();
                        let _ = GetWindowRect(clock, &mut cr);
                        cr.top
                    }
                    // Windows 11 (with a vertical-taskbar mod) draws the clock itself: ask UI
                    // Automation where its notification-area items start, as for horizontal ones.
                    _ => match prayerbar::tray_probe::tray_left(bar, br, self.main, WM_TRAY_PROBED) {
                        prayerbar::tray_probe::TrayEdge::Known(y) => y,
                        prayerbar::tray_probe::TrayEdge::Pending => {
                            forget(self);
                            return true;
                        }
                        prayerbar::tray_probe::TrayEdge::Unknown => br.bottom - (130.0 * s) as i32,
                    },
                };
                let mut p = POINT { x: br.left, y: bottom };
                let _ = ScreenToClient(bar, &mut p);
                let mut top = p.y - size.cy - (2.0 * s) as i32;
                let gap = self.layout_of(strip).offset;
                if gap > 0 {
                    top -= (gap as f32 * s) as i32;
                }
                let mut client = RECT::default();
                let _ = GetClientRect(bar, &mut client);
                let left = ((client.right - size.cx) / 2).max(0);
                forget(self);
                self.show_mirror_at(bar, strip, left, top.max(0), size);
                return false;
            }
            // StartAllBack draws its own notification area: the clock may not be a separate
            // child window there, but TrayNotifyWnd is (#612). Its left edge is where the tray
            // starts, so the widget must stay to the left of it.
            let mut tray_rect = RECT::default();
            let has_tray = FindWindowExW(Some(bar), None, w!("TrayNotifyWnd"), None).is_ok_and(|tray| {
                IsWindowVisible(tray).as_bool()
                    && GetWindowRect(tray, &mut tray_rect).is_ok()
                    && tray_rect.left > br.left
                    && tray_rect.left < br.right
                    && tray_rect.right > tray_rect.left
                    && tray_rect.top < br.bottom
                    && tray_rect.bottom > br.top
            });
            let right = if has_tray {
                tray_rect.left
            } else {
                match FindWindowExW(Some(bar), None, w!("ClockButton"), None) {
                    Ok(clock) if !clock.0.is_null() && IsWindowVisible(clock).as_bool() => {
                        let mut cr = RECT::default();
                        let _ = GetWindowRect(clock, &mut cr);
                        cr.left
                    }
                    // Windows 11 draws this taskbar's clock itself: ask UI Automation where its
                    // notification-area items start (cached; an estimate until the first answer).
                    _ => match prayerbar::tray_probe::tray_left(bar, br, self.main, WM_TRAY_PROBED) {
                        prayerbar::tray_probe::TrayEdge::Known(x) => x,
                        // Not known yet (well under a second): stay hidden rather than show the copy in
                        // the wrong place; WM_TRAY_PROBED places it as soon as the answer is there.
                        prayerbar::tray_probe::TrayEdge::Pending => {
                            forget(self);
                            return true;
                        }
                        prayerbar::tray_probe::TrayEdge::Unknown => br.right - (130.0 * s) as i32,
                    },
                }
            };
            let lay = self.layout_of(strip);
            let Some(left) = self.widget_left(bar, br, right, size.cx, s, &lay) else {
                forget(self);
                return true;
            };
            let mut client = RECT::default();
            let _ = GetClientRect(bar, &mut client);
            let top = ((client.bottom - size.cy) / 2).max(0);
            // Narrow the task buttons so they never slide under the copy.
            let buttons = if bar == self.taskbar { w!("ReBarWindow32") } else { w!("WorkerW") };
            if (bar != self.taskbar || lay.side == SIDE_RIGHT)
                && let Ok(worker) = FindWindowExW(Some(bar), None, buttons, None)
            {
                let mut wr = RECT::default();
                let _ = GetWindowRect(worker, &mut wr);
                let mut tl = POINT { x: wr.left, y: wr.top };
                let _ = ScreenToClient(bar, &mut tl);
                if tl.x + (wr.right - wr.left) > left && left > tl.x {
                    let _ = MoveWindow(worker, tl.x, tl.y, left - tl.x, wr.bottom - wr.top, true);
                }
            }
            // Not enough room beside this taskbar's task buttons: hidden (see tick).
            let room = self.has_room(strip, bar, br, left, top, size.cx, right, &lay);
            self.rooms.borrow_mut().insert(bar.0 as isize, room);
            if !room {
                self.mirror_glides.borrow_mut().retain(|g| g.0 != strip);
                // Pops out (place_mirror_at starts it), then hides.
                if IsWindowVisible(strip).as_bool() {
                    self.pop_out.borrow_mut().push(strip);
                }
                return false;
            }
            self.show_mirror_at(bar, strip, left, top, size);
        }
        false
    }

    /// Moves a copy to `left`, `top` (client coordinates of its taskbar) unless it is already there.
    /// Moving or resizing a layered child window can drop what it shows until its next update
    /// (it stayed blank until the mouse went over it), so it gets its image again after a move.
    fn show_mirror_at(&self, bar: HWND, strip: HWND, left: i32, top: i32, size: SIZE) {
        unsafe {
            let mut cur = RECT::default();
            let _ = GetWindowRect(strip, &mut cur);
            let mut cp = POINT { x: cur.left, y: cur.top };
            let _ = ScreenToClient(bar, &mut cp);
            let hidden = !IsWindowVisible(strip).as_bool();
            let same = cp.x == left && cp.y == top && cur.right - cur.left == size.cx && cur.bottom - cur.top == size.cy;
            if is_child(strip) {
                if hidden || !same || covered_by_others(strip) {
                    let _ = SetWindowPos(strip, Some(HWND_TOP), left, top, size.cx, size.cy, SWP_NOACTIVATE | SWP_SHOWWINDOW);
                    if !self.popping(strip) {
                        self.push(strip);
                    }
                }
                return;
            }
            if hidden || !same {
                // A popup: screen coordinates, above the (topmost) taskbar.
                let mut sp = POINT { x: left, y: top };
                let _ = ClientToScreen(bar, &mut sp);
                // Shown, same size, only a new place: it glides there (glide_step), like the main strip.
                let same_size = cur.right - cur.left == size.cx && cur.bottom - cur.top == size.cy;
                let mut glides = self.mirror_glides.borrow_mut();
                if !hidden && same_size && !self.popping(strip) {
                    let from = POINT { x: cur.left, y: cur.top };
                    match glides.iter_mut().find(|g| g.0 == strip) {
                        Some(g) if g.2 == sp => {}
                        Some(g) => *g = (strip, from, sp, Instant::now()),
                        None => glides.push((strip, from, sp, Instant::now())),
                    }
                    SetTimer(Some(self.main), TIMER_GLIDE, 15, None);
                    return;
                }
                glides.retain(|g| g.0 != strip);
                drop(glides);
                if self.popping(strip) {
                    let _ = SetWindowPos(strip, Some(HWND_TOPMOST), sp.x, sp.y, size.cx, size.cy, SWP_NOACTIVATE | SWP_SHOWWINDOW);
                } else {
                    // New image, size and place in one step, then shown (on top) if it was hidden.
                    let Some(v) = self.view(strip) else { return };
                    let px = if strip == self.hovered && v.lit.len() == v.px.len() { &v.lit } else { &v.px };
                    self.push_px_at(strip, px, v.size, Some(sp));
                    if hidden {
                        let _ = SetWindowPos(strip, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW);
                    }
                }
            }
        }
    }

    // ---- notification-area fallback ------------------------------------------------------------

    fn tray_data(&self, uid: u32) -> NOTIFYICONDATAW {
        NOTIFYICONDATAW { cbSize: size_of::<NOTIFYICONDATAW>() as u32, hWnd: self.main, uID: uid, ..Default::default() }
    }

    /// One icon per entry with its text drawn in it; the tooltip says the same.
    fn sync_tray(&mut self) {
        let light = self.light;
        let normal = if light { rgb(20, 20, 20) } else { rgb(255, 255, 255) };
        let size = unsafe { windows::Win32::UI::HiDpi::GetSystemMetricsForDpi(SM_CXSMICON, windows::Win32::UI::HiDpi::GetDpiForSystem()) };
        let wanted: Vec<TrayIcon> = self.devices.iter().map(|d| (d.key.clone(), d.level(), normal, d.percent, tip_of(d))).collect();
        let keep: HashSet<String> = wanted.iter().map(|w| w.0.clone()).collect();
        let stale: Vec<String> = self.tray.keys().filter(|k| !keep.contains(*k)).cloned().collect();
        for k in stale {
            self.remove_tray_icon(&k);
        }
        for (key, text, color, level, tip) in wanted {
            let Some(icon) = ui::number_icon(&text, color, level, size, light) else {
                continue;
            };
            // The id comes from the entry's key, so an entry keeps its icon id across restarts and
            // Windows remembers whether it is shown on the taskbar or hidden.
            let uid = match self.tray.get(&key) {
                Some((u, _)) => *u,
                None => tray_uid(&key, self.tray.values().map(|v| v.0).collect()),
            };
            let mut d = self.tray_data(uid);
            d.uFlags = NIF_ICON | NIF_TIP | NIF_MESSAGE | NIF_SHOWTIP;
            d.uCallbackMessage = WM_TRAY;
            d.hIcon = icon;
            ui::fill_wide(&mut d.szTip, &tip);
            unsafe {
                let known = self.tray.contains_key(&key);
                if !known || !Shell_NotifyIconW(NIM_MODIFY, &d).as_bool() {
                    let _ = Shell_NotifyIconW(NIM_ADD, &d);
                }
            }
            if let Some((_, old)) = self.tray.insert(key, (uid, icon)) {
                unsafe {
                    let _ = DestroyIcon(old);
                }
            }
        }
    }

    fn remove_tray_icon(&mut self, key: &str) {
        if let Some((uid, icon)) = self.tray.remove(key) {
            unsafe {
                let _ = Shell_NotifyIconW(NIM_DELETE, &self.tray_data(uid));
                let _ = DestroyIcon(icon);
            }
        }
    }

    fn remove_tray(&mut self) {
        let keys: Vec<String> = self.tray.keys().cloned().collect();
        for k in keys {
            self.remove_tray_icon(&k);
        }
    }

    /// Keeps the strip just left of the notification area (checked every second, like the original).
    fn place(&mut self) {
        // The strip owns the open menu; hiding, popping or moving it now dismisses the menu and
        // leaves the widget apparently off until the next placement tick brings it back.
        if MENU_OPEN.load(std::sync::atomic::Ordering::Relaxed) {
            return;
        }
        // Waiting for the copies only before the widget first appears (so every taskbar shows it at
        // the same moment): a shown widget keeps following its place while a copy's is not known
        // yet (it moved only on the other monitor after a position change).
        if self.strip.0.is_null() || self.primary_hidden || (!self.mirrors_ready && unsafe { !IsWindowVisible(self.strip).as_bool() }) {
            self.forget_room(self.taskbar);
            return;
        }
        unsafe {
            if self.strip_popup && (fullscreen_over(self.taskbar) || !IsWindowVisible(self.taskbar).as_bool()) {
                self.forget_room(self.taskbar);
                if IsWindowVisible(self.strip).as_bool() {
                    let _ = ShowWindow(self.strip, SW_HIDE);
                }
                return;
            }
            let Ok(tray) = FindWindowExW(Some(self.taskbar), None, w!("TrayNotifyWnd"), None) else {
                self.forget_room(self.taskbar);
                return;
            };
            let (mut tr, mut bar) = (RECT::default(), RECT::default());
            let _ = GetWindowRect(tray, &mut tr);
            let _ = GetWindowRect(self.taskbar, &mut bar);
            if self.vertical {
                // Above the notification area, centred across the taskbar's width.
                let mut p = POINT { x: bar.left, y: tr.top };
                let _ = ScreenToClient(self.taskbar, &mut p);
                let mut client = RECT::default();
                let _ = GetClientRect(self.taskbar, &mut client);
                let mut top = p.y - self.mv.size.cy - (2.0 * self.scale()) as i32;
                if self.offset > 0 {
                    top -= (self.offset as f32 * self.scale()) as i32;
                }
                let top = top.max(0);
                let left = ((client.right - self.mv.size.cx) / 2).max(0);
                self.forget_room(self.taskbar);
                self.place_strip_at(left, top, (tr, bar, top));
                return;
            }
            // Placed as soon as UI Automation has told where the taskbar's items are.
            let lay = self.main_layout();
            let dock = if self.use_tray_space && !self.icons_mode {
                self.tray_space.left(self.main, self.taskbar, tr, self.mv.size.cx)
            } else {
                None
            };
            let Some(left) = dock.or_else(|| self.widget_left(self.taskbar, bar, tr.left, self.mv.size.cx, self.scale(), &lay)) else {
                self.forget_room(self.taskbar);
                return;
            };
            let mut client = RECT::default();
            let _ = GetClientRect(self.taskbar, &mut client);
            let top = ((client.bottom - self.mv.size.cy) / 2).max(0);

            // Windows 10 / ExplorerPatcher taskbar: narrow the task buttons so they never slide under us.
            if let Ok(rebar) = FindWindowExW(Some(self.taskbar), None, w!("ReBarWindow32"), None).map_err(|_| ()).and_then(|r| if self.align_left { Err(()) } else { Ok(r) }) {
                let mut rr = RECT::default();
                let _ = GetWindowRect(rebar, &mut rr);
                let mut tl = POINT { x: rr.left, y: rr.top };
                let _ = ScreenToClient(self.taskbar, &mut tl);
                if tl.x + (rr.right - rr.left) > left && left > tl.x {
                    let _ = MoveWindow(rebar, tl.x, tl.y, left - tl.x, rr.bottom - rr.top, true);
                }
            }
            // Not enough room beside the task buttons: hidden here (see tick).
            let room = dock.is_some() || self.has_room(self.strip, self.taskbar, bar, left, top, self.mv.size.cx, tr.left, &lay);
            self.rooms.borrow_mut().insert(self.taskbar.0 as isize, room);
            if room {
                self.no_room_since = None;
            } else {
                let since = *self.no_room_since.get_or_insert_with(Instant::now);
                let shown = IsWindowVisible(self.strip).as_bool() && !self.leaving(self.strip);
                if !(shown && since.elapsed() < NO_ROOM_GRACE) {
                    self.glide = None;
                    self.last_place = Default::default();
                    // Pops out (the same animation as everywhere else), then hides.
                    if shown {
                        self.hide_tip();
                        self.start_pop(self.strip, true);
                    }
                    return;
                }
            }
            // Room again: one popping out turns around; a hidden one pops in once shown.
            let strip = self.strip;
            if self.leaving(strip) {
                self.start_pop(strip, false);
            }
            let was = IsWindowVisible(strip).as_bool();
            self.place_strip_at(left, top, (tr, bar, left));
            self.refresh_segments();
            if !was && IsWindowVisible(strip).as_bool() && !self.popping(strip) {
                self.start_pop(strip, false);
            }
        }
    }

    /// A taskbar split into segments (StartAllBack, "up to three segments") shows only its window
    /// region, worked out when its windows move; the strip moves after the notification area did,
    /// so its outer device stayed cut off (#850). While part of the strip is outside the region,
    /// the task buttons' window is resized by a pixel and back to have it worked out again.
    /// shortcut: relies on the taskbar redoing its segments then; if a version does not, the region
    /// itself would have to be widened.
    fn refresh_segments(&mut self) {
        if self.strip_popup || !segmented(self.taskbar) {
            return;
        }
        let Some(region) = window_region(self.taskbar) else { return };
        unsafe {
            let (mut s, mut b) = (RECT::default(), RECT::default());
            let _ = GetWindowRect(self.strip, &mut s);
            let _ = GetWindowRect(self.taskbar, &mut b);
            let own = CreateRectRgn(s.left - b.left, s.top - b.top, s.right - b.left, s.bottom - b.top);
            let out = CombineRgn(Some(own), Some(own), Some(region.0), RGN_DIFF);
            let _ = DeleteObject(HGDIOBJ(own.0));
            // A few tries per place: a region that never takes the strip in is left alone.
            if out == NULLREGION {
                self.segment_tries = (s.left, 0);
                return;
            }
            if self.segment_tries.0 != s.left {
                self.segment_tries = (s.left, 0);
            }
            if self.segment_tries.1 >= 3 {
                return;
            }
            self.segment_tries.1 += 1;
            let Ok(rebar) = FindWindowExW(Some(self.taskbar), None, w!("ReBarWindow32"), None) else { return };
            let mut r = RECT::default();
            let _ = GetWindowRect(rebar, &mut r);
            let mut at = POINT { x: r.left, y: r.top };
            let _ = ScreenToClient(self.taskbar, &mut at);
            let (w, h) = (r.right - r.left, r.bottom - r.top);
            dbg_log("strip outside the taskbar's region: segments worked out again");
            let _ = MoveWindow(rebar, at.x, at.y, (w - 1).max(0), h, true);
            let _ = MoveWindow(rebar, at.x, at.y, w, h, true);
        }
    }

    fn place_strip_at(&mut self, left: i32, top: i32, key: (RECT, RECT, i32)) {
        unsafe {
            if self.strip_popup {
                let mut sp = POINT { x: left, y: top };
                let _ = ClientToScreen(self.taskbar, &mut sp);
                let hidden = !IsWindowVisible(self.strip).as_bool();
                let mut cur = RECT::default();
                let _ = GetWindowRect(self.strip, &mut cur);
                let moved = cur.left != sp.x || cur.top != sp.y || cur.right - cur.left != self.mv.size.cx || cur.bottom - cur.top != self.mv.size.cy;
                if !hidden && !moved && self.last_place == key {
                    return;
                }
                self.last_place = key;
                if self.popping(self.strip) {
                    let _ = SetWindowPos(self.strip, Some(HWND_TOPMOST), sp.x, sp.y, self.mv.size.cx, self.mv.size.cy, SWP_NOACTIVATE | SWP_SHOWWINDOW);
                } else {
                    let px = if self.strip == self.hovered && self.mv.lit.len() == self.mv.px.len() { &self.mv.lit } else { &self.mv.px };
                    self.push_px_at(self.strip, px, self.mv.size, Some(sp));
                    if hidden {
                        let _ = SetWindowPos(self.strip, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW);
                    }
                }
                return;
            }
            let covered = covered_by_others(self.strip) || !IsWindowVisible(self.strip).as_bool();
            if !covered && self.last_place == key {
                return;
            }
            self.last_place = key;
            self.move_strip(left, top);
        }
    }

    /// Puts the strip at `left`, `top` (taskbar client coordinates), on top of the taskbar's own
    /// windows. A visible strip of the same size glides there (from where it is, also part-way
    /// through a glide) instead of jumping; a new size or a hidden strip is placed right away.
    fn move_strip(&mut self, left: i32, top: i32) {
        let to = POINT { x: left, y: top };
        unsafe {
            let mut cur = RECT::default();
            let _ = GetWindowRect(self.strip, &mut cur);
            let mut from = POINT { x: cur.left, y: cur.top };
            let _ = ScreenToClient(self.taskbar, &mut from);
            let same_size = cur.right - cur.left == self.mv.size.cx && cur.bottom - cur.top == self.mv.size.cy;
            let visible = IsWindowVisible(self.strip).as_bool();
            let raise = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW;
            if visible && same_size && self.glide.is_some_and(|g| g.1 == to) {
                let _ = SetWindowPos(self.strip, Some(HWND_TOP), 0, 0, 0, 0, raise);
                return;
            }
            // A segmented taskbar: no glide, it looks at where the strip is when its windows move.
            if visible && same_size && from != to && !segmented(self.taskbar) {
                self.glide = Some((from, to, Instant::now()));
                let _ = SetWindowPos(self.strip, Some(HWND_TOP), 0, 0, 0, 0, raise);
                SetTimer(Some(self.main), TIMER_GLIDE, 15, None);
                return;
            }
            self.glide = None;
            let _ = SetWindowPos(self.strip, Some(HWND_TOP), left, top, self.mv.size.cx, self.mv.size.cy, SWP_NOACTIVATE | SWP_SHOWWINDOW);
        }
    }

    /// TIMER_GLIDE: one frame of the strip (and its copies) moving to a new place.
    fn glide_step(&mut self) {
        if let Some((from, to, t0)) = self.glide {
            let e = glide_ease(t0);
            let x = from.x + ((to.x - from.x) as f32 * e).round() as i32;
            let y = from.y + ((to.y - from.y) as f32 * e).round() as i32;
            unsafe {
                let _ = SetWindowPos(self.strip, None, x, y, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
            }
            if e >= 1.0 {
                self.glide = None;
            }
        }
        let glides = std::mem::take(&mut *self.mirror_glides.borrow_mut());
        let mut going = Vec::new();
        for (strip, from, to, t0) in glides {
            if !self.mirrors.iter().any(|m| m.1 == strip) || unsafe { !IsWindowVisible(strip).as_bool() } {
                continue;
            }
            let e = glide_ease(t0);
            let at = POINT { x: from.x + ((to.x - from.x) as f32 * e).round() as i32, y: from.y + ((to.y - from.y) as f32 * e).round() as i32 };
            if let Some(v) = self.view(strip) {
                let px = if strip == self.hovered && v.lit.len() == v.px.len() { &v.lit } else { &v.px };
                self.push_px_at(strip, px, v.size, Some(at));
            }
            if e < 1.0 {
                going.push((strip, from, to, t0));
            }
        }
        self.mirror_glides.borrow_mut().extend(going);
        if self.glide.is_none() && self.mirror_glides.borrow().is_empty() {
            unsafe {
                let _ = KillTimer(Some(self.main), TIMER_GLIDE);
            }
        }
    }

    // ---- hover card ----------------------------------------------------------------------------

    /// Card colours: background, border. The background is the colour of `bar` as it is on screen
    /// (accent colour, transparency), when that suits the theme (#806).
    fn card_colors(&self, bar: HWND) -> (COLORREF, COLORREF) {
        match (!self.grey_card).then(|| taskbar_tone(&bar_pixels(bar), self.light)).flatten() {
            Some(bg) => (bg, mix_color(bg, if self.light { rgb(0, 0, 0) } else { rgb(255, 255, 255) }, 0.14)),
            None if self.light => (rgb(249, 249, 249), rgb(214, 214, 214)),
            None => (rgb(44, 44, 44), rgb(70, 70, 70)),
        }
    }

    /// What the card of `d` shows: when this changes, the card is drawn again.
    fn card_signature(&self, d: &DeviceStatus) -> u64 {
        let text = format!(
            "{}|{}|{}|{}|{}|{}|{}|{}|{}|{:?}",
            d.key,
            d.name,
            d.percent,
            d.level_text,
            d.detail,
            d.via,
            self.light,
            self.grey_card,
            self.scale().to_bits(),
            self.lang
        );
        prayerbar::util::fnv1a(&text) as u64
    }

    /// The card's content for `d`: from the cache when nothing changed, else drawn again.
    fn card_content(&mut self, d: &DeviceStatus) -> Rc<CardContent> {
        let sig = self.card_signature(d);
        if let Some(c) = self.card_cache.iter().find(|c| c.key == d.key && c.sig == sig) {
            return c.clone();
        }
        let t0 = Instant::now();
        let (w, h, px) = self.render_card(d);
        prof::add(&prof::RENDERS, 1);
        prof::add(&prof::RENDER_US, t0.elapsed().as_micros() as u64);
        let c = Rc::new(CardContent { sig, key: d.key.clone(), w, h, px, half: std::cell::OnceCell::new() });
        self.card_cache.retain(|o| o.key != d.key);
        self.card_cache.insert(0, c.clone());
        self.card_cache.truncate(2);
        c
    }

    /// Draws the content of the card for one entry on a transparent canvas: the city, the
    /// countdown large in the accent colour, one row per prayer (the next one in the accent
    /// colour) and the method as the footer. English: name, time, Arabic name dim on the right.
    /// Arabic: mirrored, right-aligned, the Arabic name first on the right. The rounded
    /// background is drawn per frame, so it can glide and stretch from one card to the next.
    fn render_card(&mut self, d: &DeviceStatus) -> (i32, i32, Vec<u32>) {
        self.ensure_fonts();
        let s = self.scale();
        let px = |v: f32| (v * s).round() as i32;
        let light = self.light;
        let rtl = self.lang.rtl();
        let fg = if light { rgb(0, 0, 0) } else { rgb(255, 255, 255) };
        let dim = if light { rgb(96, 96, 96) } else { rgb(170, 170, 170) };
        let accent = if light { rgb(16, 124, 16) } else { rgb(108, 203, 95) };
        let Some(f) = self.fonts.as_ref() else { return (1, 1, vec![0]) };
        let (name_f, big_f, small_f) = (f.card_name, f.card_big, f.card_small);
        let (w, pad) = (px(300.0), px(16.0));
        let tall = px(340.0);
        let mut cv = Canvas { w, h: tall, px: vec![0; (w * tall) as usize] };
        let start = |m: &Mask| card_start_x(rtl, w, pad, m.w);
        let mut y = pad;
        let name = mask(&d.name, name_f, light);
        cv.draw(&name, start(&name), y, fg, 255);
        y += px(30.0);
        let level = mask(&d.level(), big_f, light);
        cv.draw(&level, start(&level), y, accent, 255);
        y += px(46.0);
        for line in d.detail.lines() {
            let f: Vec<&str> = line.split('\t').collect();
            if f.len() < 4 {
                continue;
            }
            let next = f[0] == "1";
            let c = if next { accent } else { fg };
            let second = if next { accent } else { dim };
            let (en, time, ar) = (mask(f[1], small_f, light), mask(f[2], small_f, light), mask(f[3], small_f, light));
            let [en_x, time_x, ar_x] = card_row_x(rtl, w, pad, px(110.0), time.w, ar.w);
            cv.draw(&en, en_x, y, if rtl { second } else { c }, 255);
            cv.draw(&time, time_x, y, c, 255);
            cv.draw(&ar, ar_x, y, if rtl { c } else { second }, 255);
            y += px(22.0);
        }
        if !d.via.is_empty() {
            y += px(8.0);
            let via = mask(&d.via, small_f, light);
            cv.draw(&via, start(&via), y, dim, 255);
            y += px(14.0);
        }
        let h = (y + px(16.0)).min(tall);
        cv.px.truncate((w * h) as usize);
        (w, h, cv.px)
    }

    /// Shows the card for device `i` above (or below) its part of `strip`.
    fn show_card(&mut self, i: usize, strip: HWND, from: i32, to: i32) {
        let Some(d) = self.visible_at(i).cloned() else { return };
        if self.card.0.is_null() {
            self.card = create_card(self.main);
        }
        if self.card.0.is_null() {
            return;
        }
        let content = self.card_content(&d);
        let (w, h) = (content.w, content.h);
        unsafe {
            let mut rc = RECT::default();
            let _ = GetWindowRect(strip, &mut rc);
            let mut mi = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
            let _ = GetMonitorInfoW(MonitorFromWindow(strip, MONITOR_DEFAULTTONEAREST), &mut mi);
            let gap = (8.0 * self.scale()) as i32;
            let work = mi.rcWork;
            let vertical = self.strip_vertical(strip);
            let (x, y, slide) = if vertical {
                // Beside the taskbar, level with the hovered device (no slide: it fades in).
                let mid = (mi.rcMonitor.left + mi.rcMonitor.right) / 2;
                let x = if rc.left < mid { rc.right + gap } else { rc.left - w - gap };
                let y = (rc.top + (from + to) / 2 - h / 2).clamp(work.top + gap, (work.bottom - h - gap).max(work.top));
                // Slides 10 px sideways, away from the taskbar.
                (x, y, (10.0 * self.scale()) as i32 * if x > rc.left { -1 } else { 1 })
            } else {
                let x = (rc.left + (from + to) / 2 - w / 2).clamp(work.left + gap, (work.right - w - gap).max(work.left));
                let y = if rc.top - h - gap >= work.top { rc.top - h - gap } else { rc.bottom + gap };
                // Slides 10 px towards its place: up when above the taskbar, down when below it.
                (x, y, (10.0 * self.scale()) as i32 * if y < rc.top { 1 } else { -1 })
            };
            let was_shown = self.card_anim.visible && self.card_anim.showing;
            let old_key = self.card_anim.content.as_ref().map(|c| c.key.clone());
            let same = was_shown && old_key.as_deref() == Some(d.key.as_str());
            let old = std::mem::take(&mut self.card_anim);
            // Already open on another device: blend the old card into the new one. A switch while
            // another is still running starts from what is on screen now (no jump back), and the
            // card that is more visible at that moment is the one that fades out.
            let prev = match (&old.content, was_shown && !same) {
                (Some(c), true) => {
                    let outgoing = match (&old.prev, old.at) {
                        (Some((_, _, p)), Some(at)) if at.elapsed().as_secs_f32() * 1000.0 < CARD_CROSS_MS * 0.5 => p.clone(),
                        _ => c.clone(),
                    };
                    let (dx, dw) = if old.drawn.1 > 0 { old.drawn } else { (old.x, c.w) };
                    Some((dx, dw, outgoing))
                }
                _ => None,
            };
            let crossing = prev.is_some();
            let prev_y = if old.drawn.1 > 0 { old.drawn_y } else { old.y };
            let prev_h = if old.drawn_h > 0 { old.drawn_h } else { old.content.as_ref().map_or(h, |c| c.h) };
            let (bg, border) = self.card_colors(self.bar_of(strip));
            let radius = (8.0 * self.scale()).round() as i32;
            let scale = self.scale();
            self.card_anim =
                CardAnim {
                at: old.at,
                showing: true,
                visible: true,
                x,
                y,
                slide,
                content: Some(content),
                prev,
                drawn: old.drawn,
                vertical,
                prev_y,
                drawn_y: old.drawn_y,
                prev_h,
                drawn_h: old.drawn_h,
                bg,
                border,
                radius,
                scale,
            };
            if crossing {
                self.card_anim.at = Some(Instant::now());
                SetTimer(Some(self.main), TIMER_CARD, 15, None);
            } else if same && self.card_anim.at.is_none() {
                // Same device, new values: swap the content at once.
                self.card_frame(1.0);
            } else if was_shown && !same {
                // Another device whose card has another height (e.g. earbuds with two charts):
                // no cross-fade between those, so the new card takes over at once. Before, it
                // kept showing the old device, or picked up the old card's half-done animation.
                self.card_anim.at = None;
                self.card_frame(1.0);
            } else {
                if !was_shown {
                    self.card_anim.at = Some(Instant::now());
                    self.card_frame(0.0);
                }
                SetTimer(Some(self.main), TIMER_CARD, 15, None);
            }
            let _ = SetWindowPos(self.card, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW);
        }
    }

    /// The mouse left the strip. An open card stays while the mouse moves onto it (the gap
    /// between the two is crossed in a moment); TIMER_AWAY then watches where it is.
    fn leave_strip(&mut self) {
        self.tracking = false;
        self.set_hovered(HWND::default());
        if !self.card.0.is_null() && self.card_anim.visible && self.card_anim.showing {
            self.card_away = Some(Instant::now());
            unsafe {
                SetTimer(Some(self.main), TIMER_AWAY, 50, None);
            }
        } else {
            self.hide_tip();
        }
    }

    /// TIMER_AWAY: keeps the card while the mouse is on it, and closes it once the mouse has been
    /// on neither the card nor the strip for a moment.
    fn away_step(&mut self) {
        let mut pt = POINT::default();
        let under = unsafe { GetCursorPos(&mut pt).is_ok().then(|| WindowFromPoint(pt)) };
        if under.is_some_and(|w| w == self.card) && self.card_anim.showing {
            self.card_away = None;
            return;
        }
        let since = *self.card_away.get_or_insert_with(Instant::now);
        if since.elapsed().as_millis() >= CARD_AWAY_MS {
            self.hide_tip();
        }
    }

    /// Fades the card out (then hides it).
    fn hide_card(&mut self) {
        if self.card.0.is_null() || !self.card_anim.visible || !self.card_anim.showing {
            return;
        }
        // A switch that is still running ends where it is: the fade-out starts from that frame.
        if self.card_anim.prev.take().is_some() {
            self.card_frame(1.0);
        }
        self.card_anim.showing = false;
        self.card_anim.at = Some(Instant::now());
        unsafe {
            SetTimer(Some(self.main), TIMER_CARD, 15, None);
        }
    }

    /// One animation frame: `t` 0..1 of the running fade-in (with a short rise), fade-out, or
    /// switch between devices (background glides and stretches, contents cross-fade). Drawn
    /// straight into the card's bitmap: no allocation per frame.
    fn card_frame(&mut self, t: f32) {
        let Some(content) = self.card_anim.content.clone() else { return };
        if self.card.0.is_null() {
            return;
        }
        let t = t.clamp(0.0, 1.0);
        let a = &self.card_anim;
        let (bg, border, radius, scale) = (a.bg, a.border, a.radius, a.scale);
        let h = content.h;
        let (pos, size, bx, bw, layers, alpha): (POINT, SIZE, i32, i32, Vec<Layer>, u8);
        let (drawn_y, bh): (i32, i32);
        if let (true, Some((ox, ow, old))) = (a.showing, &a.prev) {
            // Ease in-out, like the taskbar's window previews moving between buttons.
            let e = if t < 0.5 { 4.0 * t * t * t } else { 1.0 - (-2.0 * t + 2.0).powi(3) / 2.0 };
            let lerp = |p: i32, q: i32| p + ((q - p) as f32 * e).round() as i32;
            let (cx, cw) = (lerp(*ox, a.x), lerp(*ow, content.w));
            // Old content blurs away while the new one comes into focus.
            let (ro, rn) = ((BLUR_MAX * e * scale).round() as i32, (BLUR_MAX * (1.0 - e) * scale).round() as i32);
            // Height and top glide together: above the taskbar the bottom edge stays put, beside
            // a vertical one the card stays centred on the device it moves to.
            let (cy, ch) = (lerp(a.prev_y, a.y), lerp(a.prev_h, h).max(1));
            if a.vertical {
                // Devices are above one another: the whole card glides to the new one.
                pos = POINT { x: cx, y: cy };
                size = SIZE { cx: cw, cy: ch };
                (bx, bw) = (0, cw);
            } else {
                let (ux0, ux1) = (a.x.min(*ox), (a.x + content.w).max(ox + ow));
                pos = POINT { x: ux0, y: cy };
                size = SIZE { cx: ux1 - ux0, cy: ch };
                (bx, bw) = (cx - ux0, cw);
            }
            (drawn_y, bh) = (cy, ch);
            layers = vec![(old.clone(), 1.0 - e, ro), (content.clone(), e, rn)];
            alpha = 255;
            self.card_anim.drawn = (cx, cw);
        } else {
            let ease = 1.0 - (1.0 - t).powi(3); // ease-out cubic, like Windows 11 flyouts
            let (fade, dy) = if a.showing { (ease, a.slide as f32 * (1.0 - ease)) } else { (1.0 - t, 0.0) };
            // Comes into focus while appearing, goes slightly out of focus while disappearing.
            let r = if a.showing { BLUR_MAX * (1.0 - ease) } else { BLUR_MAX * 0.6 * t };
            let d = dy.round() as i32;
            (drawn_y, bh) = (a.y, h);
            pos = if a.vertical { POINT { x: a.x + d, y: a.y } } else { POINT { x: a.x, y: a.y + d } };
            size = SIZE { cx: content.w, cy: h };
            (bx, bw) = (0, content.w);
            layers = vec![(content.clone(), 1.0, (r * scale).round() as i32)];
            alpha = (fade * 255.0).round() as u8;
            self.card_anim.drawn = (a.x, content.w);
        }
        self.card_anim.drawn_y = drawn_y;
        self.card_anim.drawn_h = bh;
        let surface = match self.card_surface.take() {
            Some(s) if s.w >= size.cx && s.h >= size.cy => Some(s),
            // A quarter more than needed now: switching between neighbouring devices (the usual
            // case) then reuses the bitmap.
            _ => Surface::new(size.cx + content.w / 4, size.cy),
        };
        let Some(mut surface) = surface else { return };
        let stride = surface.w as usize;
        let dst = surface.pixels();
        let bgc = CardBg { bx, bw, h: bh, radius, bg, border };
        let t0 = Instant::now();
        compose_card(dst, stride, size.cx, size.cy, &bgc, &layers, &mut self.blur_scratch);
        let t1 = Instant::now();
        surface.present(self.card, pos, size, alpha);
        prof::add(&prof::FRAMES, 1);
        prof::add(&prof::COMPOSE_US, (t1 - t0).as_micros() as u64);
        prof::add(&prof::PRESENT_US, t1.elapsed().as_micros() as u64);
        self.card_surface = Some(surface);
    }

    /// TIMER_CARD: advances the card's animation; stops the timer (and hides) when done.
    fn card_step(&mut self) {
        let Some(at) = self.card_anim.at else {
            unsafe {
                let _ = KillTimer(Some(self.main), TIMER_CARD);
            }
            return;
        };
        let total = match (self.card_anim.showing, self.card_anim.prev.is_some()) {
            (true, true) => CARD_CROSS_MS,
            (true, false) => CARD_SHOW_MS,
            _ => CARD_HIDE_MS,
        };
        let t = at.elapsed().as_secs_f32() * 1000.0 / total;
        self.card_frame(t);
        if t >= 1.0 {
            self.card_anim.at = None;
            if self.card_anim.prev.take().is_some() {
                self.card_frame(1.0); // end of a cross-fade: only the new card, at its own size
            }
            unsafe {
                let _ = KillTimer(Some(self.main), TIMER_CARD);
                if !self.card_anim.showing {
                    let _ = ShowWindow(self.card, SW_HIDE);
                    prof::report();
                    // Closed: the bitmap, blur buffers and cached contents go back to Windows.
                    self.card_anim = CardAnim::default();
                    self.card_surface = None;
                    self.blur_scratch = BlurScratch::default();
                    self.card_cache.clear();
                }
            }
        }
    }

    // ---- hover tooltip -------------------------------------------------------------------------

    /// Mouse at (x, y) on a strip: the card of the entry under it (along x, or along y on a
    /// vertical taskbar).
    fn hover(&mut self, on: HWND, x: i32, y: i32) {
        if MENU_OPEN.load(std::sync::atomic::Ordering::Relaxed) {
            return;
        }
        let x = if self.strip_vertical(on) { y } else { x };
        let hit = self.view(on).and_then(|v| v.hits.iter().find(|h| x >= h.0 && x < h.1).map(|h| (h.2, h.0, h.1)));
        // Mouse on the strip: the card stays. Cancel the away timer even when away_step() had just
        // cleared `card_away` while the mouse was on the card.
        self.card_away = None;
        unsafe {
            let _ = KillTimer(Some(self.main), TIMER_AWAY);
        }
        // The hover highlight, like Windows' own taskbar buttons.
        self.set_hovered(on);
        if on != self.tip_on {
            self.tip_on = on;
            self.tracking = false;
            self.tip_for = None;
        }
        unsafe {
            if !self.tracking {
                let mut tme = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: on, dwHoverTime: 0 };
                self.tracking = TrackMouseEvent(&mut tme).is_ok();
            }
        }
        let key = hit.map(|h| h.0).unwrap_or(usize::MAX);
        if self.tip_for == Some(key) {
            return;
        }
        self.tip_for = Some(key);
        // The card above the hovered entry; nothing between entries.
        match hit {
            Some((i, from, to)) => self.show_card(i, on, from, to),
            None => self.hide_card(),
        }
    }

    /// Closes the card and forgets what the mouse was on.
    fn hide_tip(&mut self) {
        self.set_hovered(HWND::default());
        self.card_away = None;
        unsafe {
            let _ = KillTimer(Some(self.main), TIMER_AWAY);
        }
        self.hide_card();
        self.tracking = false;
        self.tip_for = None;
    }

    /// After a menu closes, re-arm the strip under the cursor. `hide_tip` clears tracking, and if
    /// the mouse has not moved since the right-click no MOUSEMOVE comes to do it: the widget then
    /// looks dead until the pointer is nudged.
    fn after_menu(&mut self) {
        let mut pt = POINT::default();
        if !unsafe { GetCursorPos(&mut pt) }.is_ok() {
            return;
        }
        let strips: Vec<HWND> = std::iter::once(self.strip)
            .chain(self.mirrors.iter().chain(&self.parked).map(|m| m.1))
            .collect();
        for strip in strips {
            if strip.0.is_null() || !unsafe { IsWindow(Some(strip)) }.as_bool() {
                continue;
            }
            let mut rc = RECT::default();
            if unsafe { GetWindowRect(strip, &mut rc) }.is_ok() && unsafe { PtInRect(&rc, pt) }.as_bool() {
                let mut at = pt;
                let _ = unsafe { ScreenToClient(strip, &mut at) };
                self.hover(strip, at.x, at.y);
                break;
            }
        }
    }

    // ---- polling -------------------------------------------------------------------------------

    fn notification_data(&mut self) -> NOTIFYICONDATAW {
        self.notify_uid = self.notify_uid.wrapping_add(1) | NOTIFY_UID;
        self.tray_data(self.notify_uid)
    }

    /// Shows a Windows notification with the app's icon (see notify_low).
    fn notify_info(&mut self, title: &str, text: &str) {
        let size = unsafe { windows::Win32::UI::HiDpi::GetSystemMetricsForDpi(SM_CXSMICON, windows::Win32::UI::HiDpi::GetDpiForSystem()) };
        let icon = unsafe {
            let hinst = GetModuleHandleW(None).unwrap_or_default();
            let Ok(h) = LoadImageW(Some(hinst.into()), windows::core::PCWSTR(1 as _), IMAGE_ICON, size, size, LR_DEFAULTCOLOR) else { return };
            HICON(h.0)
        };
        self.end_notify();
        let mut d = self.notification_data();
        d.uFlags = NIF_ICON | NIF_TIP | NIF_MESSAGE | NIF_INFO;
        d.uCallbackMessage = WM_TRAY;
        d.hIcon = icon;
        d.dwInfoFlags = NIIF_INFO;
        ui::fill_wide(&mut d.szTip, "PrayerBar");
        ui::fill_wide(&mut d.szInfoTitle, title);
        ui::fill_wide(&mut d.szInfo, text);
        unsafe {
            if !Shell_NotifyIconW(NIM_ADD, &d).as_bool() {
                let _ = DestroyIcon(icon);
                return;
            }
            self.notify_icon = Some(icon);
            SetTimer(Some(self.main), TIMER_NOTIFY, 60_000, None);
        }
    }

    /// Removes the temporary notification icon.
    fn end_notify(&mut self) {
        if let Some(icon) = self.notify_icon.take() {
            unsafe {
                let _ = Shell_NotifyIconW(NIM_DELETE, &self.tray_data(self.notify_uid));
                let _ = DestroyIcon(icon);
                let _ = KillTimer(Some(self.main), TIMER_NOTIFY);
            }
        }
    }

}

/// The items of a widget that should show `want` and showed `shown` last time: what is new
/// appears, what is gone pops out where it was.
fn arrive_and_leave(shown: &mut Vec<(String, Option<DeviceStatus>)>, presence: &mut HashMap<String, Presence>, want: Vec<(String, Option<DeviceStatus>)>) -> Vec<Item> {
    let old = std::mem::take(shown);
    // Gone since the last render: pops out.
    for (k, _) in &old {
        if !want.iter().any(|w| &w.0 == k) {
            presence.entry(k.clone()).or_insert(Presence { leaving: true, at: Instant::now() }).turn(true);
        }
    }
    // New: waits until what leaves has popped out, then appears, one after another.
    let wait = presence
        .values()
        .filter(|p| p.leaving)
        .map(|p| (POP_MS - p.at.elapsed().as_secs_f32() * 1000.0).max(0.0) as u64)
        .max()
        .unwrap_or(0);
    let mut n = 0;
    for (k, _) in &want {
        if let Some(p) = presence.get_mut(k) {
            p.turn(false);
        } else if !old.iter().any(|o| &o.0 == k) {
            let at = Instant::now() + std::time::Duration::from_millis(wait + n * STAGGER_MS);
            presence.insert(k.clone(), Presence { leaving: false, at });
            n += 1;
        }
    }
    // Leaving items stay where they were: after the item before them in the last render.
    let mut list: Vec<(String, Option<DeviceStatus>, bool)> = want.into_iter().map(|(k, d)| (k, d, true)).collect();
    for (j, (k, d)) in old.iter().enumerate() {
        if list.iter().any(|l| &l.0 == k) || !presence.get(k).is_some_and(|p| p.leaving) {
            continue;
        }
        let at = old[..j].iter().rev().find_map(|(before, _)| list.iter().position(|l| &l.0 == before)).map(|i| i + 1).unwrap_or(0);
        list.insert(at, (k.clone(), d.clone(), false));
    }
    let mut out = Vec::with_capacity(list.len());
    let mut vis = 0;
    for (key, dev, live) in list {
        let (f, p, done) = presence.get(&key).map(|p| p.frame()).unwrap_or((1.0, 1.0, false));
        if done {
            presence.remove(&key);
            if !live {
                continue;
            }
        }
        let v = (live && dev.is_some()).then(|| {
            vis += 1;
            vis - 1
        });
        shown.push((key, dev.clone()));
        out.push(Item { dev, vis: v, f: if done { 1.0 } else { f }, p: if done { 1.0 } else { p } });
    }
    out
}

impl App {

}

impl App {
    /// Re-reads the taskbar theme and TaskbarOffset (start-up and WM_SETTINGCHANGE only).
    fn refresh_settings(&mut self) {
        self.light = ui::taskbar_is_light();
        self.offset = prayerbar::util::reg_get_dword(SETTINGS_KEY, "TaskbarOffset").unwrap_or(0);
        let side = prayerbar::util::reg_get_dword(SETTINGS_KEY, "WidgetLeft").unwrap_or(0);
        self.side = side.min(SIDE_FREE);
        self.align_left = side != SIDE_RIGHT;
        self.after_icons = side == SIDE_ICONS;
        self.free_x = prayerbar::util::reg_get_dword(SETTINGS_KEY, "WidgetFreeX").unwrap_or(0) as i32;
        self.mirroring = prayerbar::util::reg_get_dword(SETTINGS_KEY, "MirrorWidgets").is_none_or(|v| v != 0);
        self.grey_card = prayerbar::util::reg_get_dword(SETTINGS_KEY, "GreyCard").unwrap_or(0) != 0;
        self.offset_y = prayerbar::util::reg_get_dword(SETTINGS_KEY, "TaskbarOffsetY").unwrap_or(0) as i32;
        self.background = prayerbar::util::reg_get_dword(SETTINGS_KEY, "WidgetBackground").unwrap_or(0) != 0;
        self.icons_mode = prayerbar::util::reg_get_dword(SETTINGS_KEY, "NotificationIcons").unwrap_or(0) != 0;
        self.use_tray_space = prayerbar::util::reg_get_dword(SETTINGS_KEY, "WidgetInsideTray").unwrap_or(0) != 0;
        self.compact = prayerbar::util::reg_get_dword(SETTINGS_KEY, "CompactWidget").unwrap_or(0) != 0;
        self.choice = widget_choice();
    }
}

// ---- check for updates ---------------------------------------------------------------------

/// A check or download is running (the menu item is greyed out meanwhile).
static UPDATE_BUSY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
const UPDATE_TITLE: &str = n_("PrayerBar - Check for updates");

/// The running check was started automatically: only "a new update is available" is shown.
static UPDATE_SILENT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// The running download is a silent install: no message boxes, the setup runs without a window.
static UPDATE_QUIET: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn check_for_updates(main: HWND, silent: bool) {
    if UPDATE_BUSY.swap(true, std::sync::atomic::Ordering::Relaxed) {
        return;
    }
    UPDATE_SILENT.store(silent, std::sync::atomic::Ordering::Relaxed);
    prayerbar::window_results::spawn(main, WM_UPDATE_CHECKED, prayerbar::update::check);
}

fn retry_auto_update(main: HWND) {
    if AUTO_UPDATE_TRIES.fetch_add(1, std::sync::atomic::Ordering::Relaxed) < AUTO_UPDATE_RETRIES {
        unsafe {
            SetTimer(Some(main), TIMER_AUTO_UPDATE, AUTO_UPDATE_RETRY_MS, None);
        }
    }
}

/// The exit code of `--update-check`: 0 nothing newer, 2 a newer version, 1 no answer.
fn update_check_code(check: &prayerbar::update::Check) -> i32 {
    use prayerbar::update::Check;
    match check {
        Check::UpToDate { .. } => 0,
        Check::Available(_) => 2,
        Check::Failed(_) => 1,
    }
}

/// The automatic check, asked by a process of its own: the network libraries load into this one only
/// when there is a version to download.
fn auto_check(main: HWND) {
    prayerbar::window_results::spawn(main, WM_AUTO_CHECKED, || {
        let exe = std::env::current_exe().ok()?;
        std::process::Command::new(exe).arg("--update-check").status().ok()?.code()
    });
}

fn message(owner: HWND, text: &str, style: MESSAGEBOX_STYLE) -> MESSAGEBOX_RESULT {
    unsafe {
        let _ = SetForegroundWindow(owner);
        // Arabic: right-aligned, read right to left.
        let rtl = if prayerbar::i18n::lang().rtl() { MB_RTLREADING | MB_RIGHT } else { MESSAGEBOX_STYLE(0) };
        MessageBoxW(Some(owner), &windows::core::HSTRING::from(text), &windows::core::HSTRING::from(tr(UPDATE_TITLE)), style | rtl | MB_SETFOREGROUND | MB_TOPMOST)
    }
}

fn on_update_checked(main: HWND, check: prayerbar::update::Check) {
    use prayerbar::install::{label_of, version_label};
    use prayerbar::update::Check;
    let silent = UPDATE_SILENT.swap(false, std::sync::atomic::Ordering::Relaxed);
    if silent && !matches!(check, Check::Available(_)) {
        UPDATE_BUSY.store(false, std::sync::atomic::Ordering::Relaxed);
        if matches!(check, Check::Failed(_)) {
            retry_auto_update(main);
        }
        return;
    }
    match check {
        Check::UpToDate { latest } => {
            UPDATE_BUSY.store(false, std::sync::atomic::Ordering::Relaxed);
            message(
                main,
                &trf(
                    "No new updates.\n\nYou have the latest version ({current}).\nLatest release on GitHub: {latest}.",
                    &[("current", &version_label()), ("latest", &label_of(&latest))],
                ),
                MB_OK | MB_ICONINFORMATION,
            );
        }
        Check::Failed(e) => {
            UPDATE_BUSY.store(false, std::sync::atomic::Ordering::Relaxed);
            message(
                main,
                &trf(
                    "Could not check for updates:\n{error}\n\nNew versions are also on GitHub:\n{url}",
                    &[("error", &e.to_string()), ("url", &format!("https://github.com/{}/releases", prayerbar::update::REPO))],
                ),
                MB_OK | MB_ICONWARNING,
            );
        }
        // Automatic check with "Install updates silently": download and install, show nothing.
        Check::Available(r) if silent && silent_install() => {
            UPDATE_QUIET.store(true, std::sync::atomic::Ordering::Relaxed);
            prayerbar::window_results::spawn(main, WM_UPDATE_DOWNLOADED, move || prayerbar::update::download(&r));
        }
        Check::Available(r) => {
            let (current, new) = (version_label(), label_of(&r.version));
            let args = [("current", current.as_str()), ("new", new.as_str())];
            let text = match prayerbar::update::flavor() {
                prayerbar::update::Flavor::Installed => trf(
                    "A new update is available:\n\n        {current}  ->  {new}\n\nDo you want to update now?\n\nThe setup is downloaded from GitHub, checked against the release's SHA-256 checksum and started; it keeps your settings and autostart.",
                    &args,
                ),
                prayerbar::update::Flavor::Portable => trf(
                    "A new update is available:\n\n        {current}  ->  {new}\n\nDo you want to update now?\n\nPrayerBar.exe is downloaded from GitHub, checked against the release's SHA-256 checksum and replaced; PrayerBar then restarts with your settings.",
                    &args,
                ),
            };
            if message(main, &text, MB_YESNO | MB_ICONQUESTION) == IDYES {
                prayerbar::window_results::spawn(main, WM_UPDATE_DOWNLOADED, move || prayerbar::update::download(&r));
            } else {
                UPDATE_BUSY.store(false, std::sync::atomic::Ordering::Relaxed);
            }
        }
    }
}

fn on_update_downloaded(main: HWND, result: Result<prayerbar::update::Verified, String>) {
    UPDATE_BUSY.store(false, std::sync::atomic::Ordering::Relaxed);
    if UPDATE_QUIET.swap(false, std::sync::atomic::Ordering::Relaxed) {
        // No console window and no "Update finished" box afterwards. A failed download or start
        // is not shown either; the next start tries again.
        if let Ok(setup) = result {
            let portable = setup.is_portable();
            if setup.start(&["/update", "/S", "/nonotify"], true).is_ok() && portable {
                close_for_update(main);
            }
        }
        return;
    }
    match result {
        // The setup closes this program (and starts the new version) itself.
        Ok(setup) => {
            let path = setup.path().to_path_buf();
            let portable = setup.is_portable();
            match setup.start(&["/update"], false) {
                // Portable: the new exe is running; this process ends so it can take over.
                Ok(()) if portable => close_for_update(main),
                Ok(()) => {}
                // Portable: the old exe is back in place; the usual update error box.
                Err(e) if portable => {
                    message(main, &trf("The update could not be downloaded:\n{error}", &[("error", &e.to_string())]), MB_OK | MB_ICONWARNING);
                }
                Err(e) => {
                    message(
                        main,
                        &trf("Could not start the setup:\n{error}\n\n{path}", &[("error", &e.to_string()), ("path", &path.display().to_string())]),
                        MB_OK | MB_ICONWARNING,
                    );
                }
            }
        }
        Err(e) => {
            message(
                main,
                &trf("The update could not be downloaded:\n{error}", &[("error", &e.to_string())]),
                MB_OK | MB_ICONWARNING,
            );
        }
    }
}

/// After a portable update the new exe is running: close this window (and so this process).
fn close_for_update(main: HWND) {
    unsafe {
        let _ = DestroyWindow(main);
    }
}

/// `--after-update <pid>`: this exe was just started by the one being replaced; wait (at most
/// 15 s) for that process to end so it has released the single-instance mutex.
fn wait_for_updater() {
    let args: Vec<String> = std::env::args().collect();
    let Some(pid) = args.iter().position(|a| a == "--after-update").and_then(|i| args.get(i + 1)).and_then(|p| p.parse::<u32>().ok()) else {
        return;
    };
    unsafe {
        if let Ok(h) = OpenProcess(PROCESS_SYNCHRONIZE, false, pid) {
            WaitForSingleObject(h, 15_000);
            let _ = windows::Win32::Foundation::CloseHandle(h);
        }
    }
}

fn trim_memory() {
    unsafe {
        let _ = SetProcessWorkingSetSize(GetCurrentProcess(), usize::MAX, usize::MAX);
    }
}

/// The private memory resident now ("Memory" in Task Manager); None where Windows does not count it
/// (before Windows 11 and Windows 10 22H2).
fn private_resident() -> Option<usize> {
    let mut m = PROCESS_MEMORY_COUNTERS_EX2 { cb: size_of::<PROCESS_MEMORY_COUNTERS_EX2>() as u32, ..Default::default() };
    unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), (&raw mut m).cast(), m.cb) }.as_bool().then_some(m.PrivateWorkingSetSize)
}

/// Keeps the memory in use low from the first moment, on a thread of its own so that it also does
/// while the others are busy: whatever a read, a redraw or the start needed goes back to Windows
/// within a moment (a page used again comes back from its standby list, without the disk). Where the
/// figure is not counted, everything is handed back every ten seconds.
fn watch_memory() {
    let _ = std::thread::Builder::new().name("memory".into()).stack_size(64 * 1024).spawn(|| loop {
        match private_resident() {
            Some(bytes) => {
                if bytes > KEEP_RESIDENT {
                    trim_memory();
                }
                std::thread::sleep(MEMORY_LOOK);
            }
            None => {
                std::thread::sleep(std::time::Duration::from_secs(10));
                trim_memory();
            }
        }
    });
}

/// Check for updates when PrayerBar starts (default off).
fn auto_update() -> bool {
    prayerbar::util::reg_get_dword(SETTINGS_KEY, "AutoCheckUpdates").unwrap_or(0) != 0
}

/// With the automatic check: install a new version in the background without asking (default off).
fn silent_install() -> bool {
    prayerbar::util::reg_get_dword(SETTINGS_KEY, "SilentUpdates").unwrap_or(0) != 0
}

/// A full-screen window (game, video) is in front on the monitor of taskbar `bar`. Explorer
/// itself decides that: it takes such a monitor's taskbar out of the topmost band (it goes behind
/// the game), so the copy follows the taskbar. Guessing from the window's size hid it wrongly for
/// borderless windows that cover a monitor without being full-screen apps (e.g. Wallpaper Engine).
fn fullscreen_over(bar: HWND) -> bool {
    unsafe { GetWindowLongW(bar, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST.0 == 0 }
}

/// EVENT_SYSTEM_FOREGROUND: tells the main window, which places the copies again.
unsafe extern "system" fn foreground_changed(
    _hook: windows::Win32::UI::Accessibility::HWINEVENTHOOK,
    _event: u32,
    _hwnd: HWND,
    _object: i32,
    _child: i32,
    _thread: u32,
    _time: u32,
) {
    unsafe {
        if let Ok(main) = FindWindowW(MAIN_CLASS, None) {
            let _ = PostMessageW(Some(main), WM_FOREGROUND, WPARAM(0), LPARAM(0));
        }
    }
}

/// `r` reaches outside `screen`.
fn off_screen(r: RECT, screen: RECT) -> bool {
    r.left < screen.left || r.top < screen.top || r.right > screen.right || r.bottom > screen.bottom
}

/// A taskbar that hides itself is hidden or on its way: partly off its monitor. What looks wrong
/// about it then (its buttons, its region, its room) says nothing about where the widgets belong,
/// and its child widgets move with it by themselves. Acting on it took the copies on other monitors
/// away, so they came back after the taskbar had slid up (#901).
fn slid_away(bar: HWND) -> bool {
    if !taskbar_autohides() {
        return false;
    }
    unsafe {
        let mut r = RECT::default();
        let mut mi = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        GetWindowRect(bar, &mut r).is_ok() && GetMonitorInfoW(MonitorFromWindow(bar, MONITOR_DEFAULTTONEAREST), &mut mi).as_bool() && off_screen(r, mi.rcMonitor)
    }
}

/// `strip` is still a widget of ours on `bar`, of the wanted kind: a child of it, or a popup it owns.
fn strip_on(bar: HWND, strip: HWND, child: bool) -> bool {
    // GetParent gives a child's parent and a popup's owner.
    is_our_strip(strip) && is_child(strip) == child && unsafe { GetParent(strip).is_ok_and(|p| p == bar) }
}

/// What an auto-hiding taskbar leaves at the screen's edge, with some to spare (px at 100 %).
const REVEAL_EDGE: f32 = 4.0;

/// The part of a widget (`strip`) to keep on a taskbar that hides itself, in the widget's own
/// coordinates; None when it all stays. `k` px along both long edges of the taskbar `bar` are cut
/// off: one of them is all that stays on screen while it is hidden, and the pointer there must reach
/// the taskbar, or the widget showed its card and the taskbar did not come up (#905).
fn reveal_clip(strip: RECT, bar: RECT, k: i32) -> Option<RECT> {
    let whole = RECT { left: 0, top: 0, right: strip.right - strip.left, bottom: strip.bottom - strip.top };
    let mut keep = whole;
    if bar.right - bar.left >= bar.bottom - bar.top {
        keep.top = (bar.top + k - strip.top).clamp(0, whole.bottom);
        keep.bottom = (bar.bottom - k - strip.top).clamp(keep.top, whole.bottom);
    } else {
        keep.left = (bar.left + k - strip.left).clamp(0, whole.right);
        keep.right = (bar.right - k - strip.left).clamp(keep.left, whole.right);
    }
    (keep != whole).then_some(keep)
}

/// Gives `strip` the window region reveal_clip asks for (none when the taskbar stays put).
fn keep_reveal_edge(bar: HWND, strip: HWND, autohide: bool) {
    unsafe {
        let (mut s, mut b) = (RECT::default(), RECT::default());
        if GetWindowRect(strip, &mut s).is_err() || GetWindowRect(bar, &mut b).is_err() {
            return;
        }
        let dpi = GetDpiForWindow(bar);
        let scale = if dpi == 0 { 1.0 } else { dpi as f32 / 96.0 };
        let want = autohide.then(|| reveal_clip(s, b, (REVEAL_EDGE * scale).ceil() as i32)).flatten();
        let mut now = RECT::default();
        let have = (GetWindowRgnBox(strip, &mut now) != RGN_ERROR).then_some(now);
        if want != have {
            // The window owns the region from here on.
            let region = want.map(|r| CreateRectRgn(r.left, r.top, r.right, r.bottom));
            SetWindowRgn(strip, region, true);
        }
    }
}

/// `h` is a child window (a widget inside its taskbar), not a popup over it.
fn is_child(h: HWND) -> bool {
    unsafe { GetWindowLongW(h, GWL_STYLE) as u32 & WS_CHILD.0 != 0 }
}

/// Some window of the taskbar lies above the child `strip` (our other widget there does not
/// count: the two would keep raising themselves over each other).
fn covered_by_others(strip: HWND) -> bool {
    let mut at = strip;
    for _ in 0..50 {
        match unsafe { GetWindow(at, GW_HWNDPREV) } {
            Ok(above) if above.0.is_null() => return false,
            Ok(above) if is_our_strip(above) => at = above,
            Ok(_) => return true,
            Err(_) => return false,
        }
    }
    true
}

/// Puts the popup `strip` back on top when its taskbar `bar` lies above it.
fn raise_over(bar: HWND, strip: HWND) {
    unsafe {
        let mut at = strip;
        // The windows above the strip (topmost windows only, so the walk is short).
        for _ in 0..200 {
            match GetWindow(at, GW_HWNDPREV) {
                Ok(above) if above == bar => {
                    let _ = SetWindowPos(strip, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
                    return;
                }
                Ok(above) if !above.0.is_null() => at = above,
                _ => return,
            }
        }
    }
}

/// Creates a (hidden) copy for another monitor's taskbar: a topmost popup owned by that taskbar,
/// not a child of it. Windows 11 composes child windows of the secondary taskbars late (their
/// animations stuttered, and a new copy could stay blank), top-level windows on time.
fn create_copy(taskbar: HWND) -> Option<HWND> {
    unsafe {
        let hinst = GetModuleHandleW(None).unwrap_or_default();
        let r = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
            STRIP_CLASS,
            w!(""),
            WS_POPUP,
            0,
            0,
            1,
            1,
            Some(taskbar),
            None,
            Some(hinst.into()),
            None,
        );
        if r.is_err() {
            dbg_log(&format!("CreateWindowExW (copy) failed: {:?}", windows::Win32::Foundation::GetLastError()));
        }
        r.ok()
    }
}

/// Stardock Start11's enhanced taskbar sits inside `Shell_TrayWnd` as `SDTaskbar` and fights
/// child-window Z-order; a topmost popup owned by `Shell_TrayWnd` stays cleanly above it.
fn has_sdtaskbar(bar: HWND) -> bool {
    unsafe {
        let mut after: Option<HWND> = None;
        while let Ok(h) = FindWindowExW(Some(bar), after, w!("#32770"), None) {
            if h.0.is_null() {
                break;
            }
            after = Some(h);
            let mut txt = [0u16; 32];
            let n = GetWindowTextW(h, &mut txt) as usize;
            if prayerbar::util::from_wide(&txt[..n]) == "SDTaskbar" {
                return true;
            }
        }
        false
    }
}

/// Creates a (hidden) strip window as a child of a taskbar.
fn create_strip(taskbar: HWND) -> Option<HWND> {
    unsafe {
        let hinst = GetModuleHandleW(None).unwrap_or_default();
        let r = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_NOACTIVATE,
            STRIP_CLASS,
            w!(""),
            WS_CHILD | WS_CLIPSIBLINGS,
            0,
            0,
            1,
            1,
            Some(taskbar),
            None,
            Some(hinst.into()),
            None,
        );
        if r.is_err() {
            dbg_log(&format!("CreateWindowExW failed: {:?}", windows::Win32::Foundation::GetLastError()));
        }
        r.ok()
    }
}

/// Taskbars of the other monitors, left to right.
fn secondary_taskbars() -> Vec<HWND> {
    let mut out: Vec<(i32, i32, HWND)> = Vec::new();
    unsafe {
        let mut after: Option<HWND> = None;
        while let Ok(h) = FindWindowExW(None, after, w!("Shell_SecondaryTrayWnd"), None) {
            if h.0.is_null() {
                break;
            }
            after = Some(h);
            if !IsWindowVisible(h).as_bool() && !slid_away(h) {
                continue;
            }
            let mut r = RECT::default();
            let _ = GetWindowRect(h, &mut r);
            out.push((r.left, r.top, h));
        }
    }
    out.sort_by_key(|o| (o.0, o.1));
    out.into_iter().map(|o| o.2).collect()
}

/// "Show widget on": "all", "main" (default) or the id of one other monitor. v1.2 stored a number
/// of monitors instead (1 = main only, more = all).
fn widget_choice() -> String {
    if let Some(v) = prayerbar::util::reg_get_string(SETTINGS_KEY, "WidgetMonitor").filter(|v| !v.is_empty()) {
        return v;
    }
    match prayerbar::util::reg_get_dword(SETTINGS_KEY, "WidgetMonitors") {
        Some(n) if n >= 2 => "all".into(),
        _ => "main".into(),
    }
}

fn monitor_info(bar: HWND) -> Option<MONITORINFOEXW> {
    unsafe {
        let mon = MonitorFromWindow(bar, MONITOR_DEFAULTTONULL);
        if mon.is_invalid() {
            return None;
        }
        let mut mi = MONITORINFOEXW::default();
        mi.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
        GetMonitorInfoW(mon, &mut mi.monitorInfo as *mut MONITORINFO).as_bool().then_some(mi)
    }
}

/// A monitor's lasting identity: its device interface name (survives reboots, Explorer restarts and
/// Windows renumbering the displays), else "\\.\DISPLAYn".
fn monitor_id(bar: HWND) -> String {
    let Some(mi) = monitor_info(bar) else { return String::new() };
    let device = prayerbar::util::from_wide(&mi.szDevice);
    unsafe {
        let mut dd = DISPLAY_DEVICEW { cb: size_of::<DISPLAY_DEVICEW>() as u32, ..Default::default() };
        if EnumDisplayDevicesW(&windows::core::HSTRING::from(device.as_str()), 0, &mut dd, 1 /* EDD_GET_DEVICE_INTERFACE_NAME */).as_bool() {
            let id = prayerbar::util::from_wide(&dd.DeviceID);
            if !id.is_empty() {
                return id;
            }
        }
    }
    device
}

/// "Display 2 (left)": the number Windows gives the display and where it is next to the main one.
fn monitor_label(bar: HWND) -> String {
    let Some(mi) = monitor_info(bar) else { return tr("Other monitor") };
    let device = prayerbar::util::from_wide(&mi.szDevice);
    let mut label = match device.find("DISPLAY") {
        Some(i) => trf("Display {number}", &[("number", &device[i + 7..])]),
        None => tr("Other monitor"),
    };
    unsafe {
        let mon = MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY);
        let mut pm = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        if GetMonitorInfoW(mon, &mut pm).as_bool() {
            let (m, p) = (mi.monitorInfo.rcMonitor, pm.rcMonitor);
            let dx = (m.left + m.right - p.left - p.right) / 2;
            let dy = (m.top + m.bottom - p.top - p.bottom) / 2;
            let side = if dx.abs() >= dy.abs() {
                if dx < 0 { n_("{display} (left)") } else { n_("{display} (right)") }
            } else if dy < 0 {
                n_("{display} (above)")
            } else {
                n_("{display} (below)")
            };
            label = trf(side, &[("display", &label)]);
        }
    }
    label
}

/// The model part of a monitor id ("AUO7EAD" in \\?\DISPLAY#AUO7EAD#4&...#{...}).
fn monitor_model(id: &str) -> &str {
    let Some(a) = id.find("DISPLAY#").map(|a| a + 8) else { return "" };
    id[a..].find('#').map(|b| &id[a..a + b]).unwrap_or("")
}

/// Index of the chosen monitor among `ids`, or None when it is not connected. A saved id that
/// matches none exactly still matches the only connected monitor of the same model (a laptop
/// panel's id changes when a MUX switch moves it to the other GPU).
fn find_monitor(ids: &[String], choice: &str) -> Option<usize> {
    if let Some(i) = ids.iter().position(|i| i == choice) {
        return Some(i);
    }
    let model = monitor_model(choice);
    if model.is_empty() {
        return None;
    }
    let same: Vec<usize> = (0..ids.len()).filter(|&i| monitor_model(&ids[i]) == model).collect();
    (same.len() == 1).then(|| same[0])
}

/// A strip window created by this process (a handle that outlived Explorer may have been reused by
/// someone else's window, which must never be destroyed).
/// Notification-area icon id for a device: stable (from its key), never 0, and different from the
/// ids already in use (a hash clash moves to the next free id).
fn tray_uid(key: &str, used: Vec<u32>) -> u32 {
    let mut uid = (prayerbar::util::fnv1a(key) & 0x7FFF_FFFF).max(1);
    while used.contains(&uid) {
        uid = uid.wrapping_add(1).max(1);
    }
    uid
}

fn is_our_strip(h: HWND) -> bool {
    unsafe {
        if h.0.is_null() || !IsWindow(Some(h)).as_bool() {
            return false;
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(h, Some(&mut pid));
        let mut class = [0u16; 64];
        let n = GetClassNameW(h, &mut class) as usize;
        pid == std::process::id() && String::from_utf16_lossy(&class[..n]) == "PrayerBar.Strip"
    }
}

fn dbg_log(msg: &str) {
    if std::env::var_os("PB_DEBUG").is_some() {
        use std::io::Write;
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(std::env::temp_dir().join("prayerbar.log")) {
            let _ = writeln!(f, "{msg}");
        }
    }
}

/// The taskbar is set to hide automatically.
fn taskbar_autohides() -> bool {
    use windows::Win32::UI::Shell::{ABM_GETSTATE, APPBARDATA, SHAppBarMessage};
    thread_local!(static SEEN: LastSeen = const { Cell::new(None) });
    recently(&SEEN, || {
        let mut abd = APPBARDATA { cbSize: size_of::<APPBARDATA>() as u32, ..Default::default() };
        unsafe { SHAppBarMessage(ABM_GETSTATE, &mut abd) & 0x1 != 0 } // ABS_AUTOHIDE
    })
}

/// Window that owns the context menu. A right-click on the widget inside a taskbar gives the menu to
/// that widget (a child of the taskbar): the taskbar then is the active window and stays shown while
/// the menu is open, also when it hides itself automatically (it hid and took the menu along when our
/// own window owned it). A copy on another monitor (a window of its own) owns its menu only while the
/// taskbars hide automatically; everything else (tray icon, card) uses our hidden main window.
/// `from` is the window that was right-clicked; the cursor position alone missed the widget where its
/// pixels are transparent.
unsafe fn menu_owner(main: HWND, from: Option<HWND>) -> HWND {
    unsafe {
        let hides = taskbar_autohides();
        let owner = match from {
            Some(h) if !h.0.is_null() && IsWindow(Some(h)).as_bool() => {
                if is_child(h) || hides { h } else { main }
            }
            _ => main,
        };
        dbg_log(&format!("menu: from {from:?} autohide {hides} owner {owner:?} main {main:?}"));
        owner
    }
}

unsafe fn show_menu(from: Option<HWND>) {
    unsafe {
        // One menu at a time. While it is up, `MENU_OPEN` also keeps the widget from popping out
        // (see `place`): a second right-click here would nest menus and leave the flag out of sync.
        let Some(guard) = MenuGuard::enter() else { return };
        let main = with_app(|a| {
            a.hide_tip();
            a.menu_on = from.filter(|h| a.view(*h).is_some()).unwrap_or(a.strip);
            a.main
        })
        .unwrap_or_default();
        let dark = !ui::taskbar_is_light();
        let mut icons = ui::MenuIcons::new(main, dark);
        if let Ok(menu) = CreatePopupMenu() {
            ui::MenuIcons::check_or_icon(menu);
            let _ = AppendMenuW(menu, MF_STRING, ID_SETTINGS, &windows::core::HSTRING::from(tr("Settings…")));
            icons.set(menu, ID_SETTINGS as u32, false, ui::glyph::SETTINGS);
            let busy = UPDATE_BUSY.load(std::sync::atomic::Ordering::Relaxed);
            let label = if busy { tr("Checking for updates...") } else { tr("Check for updates") };
            let _ = AppendMenuW(menu, MF_STRING | if busy { MF_GRAYED } else { MF_ENABLED }, ID_CHECK_UPDATES, &windows::core::HSTRING::from(label));
            icons.set(menu, ID_CHECK_UPDATES as u32, false, ui::glyph::DOWNLOAD);
            let _ = AppendMenuW(menu, MF_STRING, ID_ABOUT, &windows::core::HSTRING::from(tr("About PrayerBar")));
            icons.set(menu, ID_ABOUT as u32, false, ui::glyph::INFO);
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, windows::core::PCWSTR::null());
            let _ = AppendMenuW(menu, MF_STRING, ID_EXIT, &windows::core::HSTRING::from(tr("Exit")));
            icons.set(menu, ID_EXIT as u32, false, ui::glyph::EXIT);
            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            // With an auto-hiding taskbar the menu belongs to the strip under the cursor (a child of
            // the taskbar): the taskbar then stays the active window and stays shown while the menu
            // is open. Owned by our own window instead, the taskbar hid as soon as the mouse left it
            // for the menu, and took the menu with it.
            let mut owner = menu_owner(main, from);
            // The window to activate: the taskbar itself for the strip inside it (a child window can't
            // be the foreground window). With nothing active, StartAllBack's auto-hide hid the
            // taskbar as soon as the mouse left it for the menu and activated its own edge window,
            // which closed the menu.
            let root = GetAncestor(owner, GA_ROOT);
            let active = if root.0.is_null() { owner } else { root };
            let _ = SetForegroundWindow(active);
            if active != main && GetForegroundWindow() != active {
                // Not allowed to activate the taskbar: our own window then, so the menu stays open
                // even if the taskbar hides.
                owner = main;
                let _ = SetForegroundWindow(main);
            }
            dbg_log(&format!("menu: active {active:?} foreground {:?} owner {owner:?}", GetForegroundWindow()));
            // Menu colours follow the taskbar: dark on a dark taskbar, light on a light one.
            ui::set_menu_theme(owner, dark);
            // Drawn like Windows 11's own context menus (rows, icons, highlight, chevrons).
            let modern = ui::ModernMenu::apply(menu, &icons, owner, dark);
            // Arabic: the menu opens mirrored (ui::draw_menu_item lays its rows out right to left).
            let rtl = if prayerbar::i18n::lang().rtl() { TPM_LAYOUTRTL } else { TRACK_POPUP_MENU_FLAGS(0) };
            let cmd = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_BOTTOMALIGN | rtl, pt.x, pt.y, None, owner, None);
            // Whatever the mouse crossed while the menu was open does not open the card.
            with_app(|a| a.hide_tip());
            drop(modern);
            let _ = PostMessageW(Some(main), WM_NULL, WPARAM(0), LPARAM(0));
            let _ = DestroyMenu(menu);
            drop(guard);
            // No MOUSEMOVE arrives if the pointer stayed still during the menu: re-arm the strip so
            // it reacts at once instead of looking switched off for a moment.
            with_app(|a| a.after_menu());
            match cmd.0 as usize {
                ID_EXIT => {
                    let _ = DestroyWindow(main);
                }
                ID_SETTINGS => {
                    with_app(|a| a.open_settings());
                }
                ID_CHECK_UPDATES => check_for_updates(main, false),
                ID_ABOUT => show_about(main),
                _ => {}
            }
        }
    }
}

/// About PrayerBar: name, version, licence and credits.
fn show_about(owner: HWND) {
    let text = trf(
        "PrayerBar {version}\n\nPrayer times on the Windows taskbar.\n\nLicence: GPL-3.0-or-later.\n\nBased on BatteryHub by ferloom (github.com/ferloom/Wireless-Device-Battery-Monitor).\nCity data: GeoNames (geonames.org), CC BY 4.0.",
        &[("version", prayerbar::install::VERSION)],
    );
    message(owner, &text, MB_OK | MB_ICONINFORMATION);
}


/// A copy of a window's region, deleted when dropped.
struct Region(HRGN);

impl Drop for Region {
    fn drop(&mut self) {
        unsafe {
            let _ = DeleteObject(HGDIOBJ(self.0.0));
        }
    }
}

/// Parts of the window `h` are cut away by its region. An ordinary Windows 11 taskbar has a region
/// too, covering all of it.
fn segmented(h: HWND) -> bool {
    let Some(region) = window_region(h) else { return false };
    unsafe {
        let mut r = RECT::default();
        let _ = GetWindowRect(h, &mut r);
        let whole = Region(CreateRectRgn(0, 0, r.right - r.left, r.bottom - r.top));
        CombineRgn(Some(whole.0), Some(whole.0), Some(region.0), RGN_DIFF) != NULLREGION
    }
}

/// The window region of `h`; None when it has none.
fn window_region(h: HWND) -> Option<Region> {
    unsafe {
        let r = Region(CreateRectRgn(0, 0, 0, 0));
        (GetWindowRgn(h, r.0) != RGN_ERROR).then_some(r)
    }
}

/// One line of pixels (0x00RRGGBB) along the taskbar, just inside its top (left when vertical)
/// edge, where there are no icons; empty when it cannot be read.
fn bar_pixels(bar: HWND) -> Vec<u32> {
    let mut out = Vec::new();
    unsafe {
        let mut r = RECT::default();
        if GetWindowRect(bar, &mut r).is_err() {
            return out;
        }
        let (bw, bh) = (r.right - r.left, r.bottom - r.top);
        let (x, y, w, h) = if bh > bw { (r.left + 3, r.top, 1, bh) } else { (r.left, r.top + 3, bw, 1) };
        if w <= 0 || h <= 0 {
            return out;
        }
        let screen = GetDC(None);
        let mem = CreateCompatibleDC(Some(screen));
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: w, biHeight: -h, biPlanes: 1, biBitCount: 32, biCompression: BI_RGB.0, ..Default::default() },
            ..Default::default()
        };
        let mut bits: *mut c_void = std::ptr::null_mut();
        if let Ok(bmp) = CreateDIBSection(Some(mem), &bmi, DIB_RGB_COLORS, &mut bits, None, 0) {
            let old = SelectObject(mem, HGDIOBJ(bmp.0));
            if BitBlt(mem, 0, 0, w, h, Some(screen), x, y, SRCCOPY).is_ok() {
                let _ = GdiFlush();
                out = std::slice::from_raw_parts(bits as *const u32, (w * h) as usize).to_vec();
            }
            SelectObject(mem, old);
            let _ = DeleteObject(HGDIOBJ(bmp.0));
        }
        let _ = DeleteDC(mem);
        ReleaseDC(None, screen);
    }
    out
}

/// The taskbar's colour from a line of its pixels: the median of each channel (icons and widgets
/// are a minority), only when the theme's text stays readable on it.
fn taskbar_tone(px: &[u32], light: bool) -> Option<COLORREF> {
    if px.is_empty() {
        return None;
    }
    let median = |shift: u32| {
        let mut v: Vec<u8> = px.iter().map(|p| (p >> shift) as u8).collect();
        v.sort_unstable();
        v[v.len() / 2]
    };
    let (r, g, b) = (median(16), median(8), median(0));
    let luma = (299 * r as u32 + 587 * g as u32 + 114 * b as u32) / 1000;
    let readable = if light { luma >= 160 } else { luma <= 110 };
    // Pure black is what a failed or covered read gives.
    (readable && (r, g, b) != (0, 0, 0)).then(|| rgb(r, g, b))
}

/// Progress of a glide that started at `t0`, eased out (0 to 1).
fn glide_ease(t0: Instant) -> f32 {
    let p = (t0.elapsed().as_secs_f32() * 1000.0 / GLIDE_MS).min(1.0);
    1.0 - (1.0 - p).powi(3)
}


/// Said when a copy on another monitor has no room.
const SHORT_ROOM_TEXT: &str = n_("PrayerBar is hidden on that taskbar until there is room again.");

/// Said once per start when no taskbar has room: title, text.
const CROWDED_TITLE: &str = n_("Not enough room on the taskbar");
const CROWDED_TEXT: &str = n_("PrayerBar shows the next prayer as an icon in the notification area until there is room on the taskbar again.");

/// Whether to say "Not enough room on the taskbar" now that the room answer settled on `crowded`:
/// the first time in this run only.
fn crowded_notice(said: &mut bool, crowded: bool) -> bool {
    let say = crowded && !*said;
    *said |= say;
    say
}

// ---- window procedures -------------------------------------------------------------------------

/// Windows of the taskbar itself (Windows 10 / 11 / ExplorerPatcher), never treated as widgets.
const TASKBAR_PARTS: [&str; 16] = [
    "Start",
    "TrayNotifyWnd",
    "ReBarWindow32",
    "MSTaskSwWClass",
    "MSTaskListWClass",
    "TrayDummySearchControl",
    "Windows.UI.Composition.DesktopWindowContentBridge",
    "Windows.UI.Core.CoreWindow",
    "Windows.UI.Input.InputSite.WindowClass",
    "WorkerW",
    "ClockButton",
    "TrayClockWClass",
    "TrayButton",
    "TrayShowDesktopButtonWClass",
    "SIBTrayButton",
    "PrayerBar.Strip",
];

/// x ranges (client coordinates of `bar`) of other programs' windows embedded in the taskbar,
/// such as network or CPU meters: direct child windows that are not part of the taskbar.
/// Spans in `bar`'s client x as screen x.
fn screen_spans(bar: HWND, spans: &[(i32, i32)]) -> Vec<(i32, i32)> {
    let mut p = POINT::default();
    unsafe {
        let _ = ClientToScreen(bar, &mut p);
    }
    spans.iter().map(|&(a, b)| (a + p.x, b + p.x)).collect()
}

fn foreign_widgets(bar: HWND) -> Vec<(i32, i32)> {
    let mut out = Vec::new();
    unsafe {
        let mut br = RECT::default();
        let _ = GetClientRect(bar, &mut br);
        let mut after: Option<HWND> = None;
        while let Ok(h) = FindWindowExW(Some(bar), after, None, None) {
            if h.0.is_null() {
                break;
            }
            after = Some(h);
            if !IsWindowVisible(h).as_bool() {
                continue;
            }
            let mut cls = [0u16; 128];
            let n = GetClassNameW(h, &mut cls);
            let name = String::from_utf16_lossy(&cls[..n.max(0) as usize]);
            if TASKBAR_PARTS.contains(&name.as_str()) {
                continue;
            }
            let mut r = RECT::default();
            let _ = GetWindowRect(h, &mut r);
            let mut tl = POINT { x: r.left, y: r.top };
            let _ = ScreenToClient(bar, &mut tl);
            let w = r.right - r.left;
            // Skip empty and taskbar-wide windows (hosts, not widgets).
            if w <= 0 || r.bottom <= r.top || w * 2 > br.right - br.left {
                continue;
            }
            out.push((tl.x, tl.x + w));
        }
    }
    out
}

/// Compact widget, from the pieces (device, height): the tallest icon (a device's first piece)
/// and the tallest piece under one, over the devices that have both. Used by every device, so all
/// levels sit on one line (#845, #821).
fn compact_lines(pieces: &[(Option<usize>, i32)]) -> (i32, i32) {
    let (mut icon, mut row) = (0, 0);
    for (k, &(dev, h)) in pieces.iter().enumerate() {
        if dev.is_none() {
            continue;
        }
        let first = k == 0 || pieces[k - 1].0 != dev;
        if !first {
            row = row.max(h);
        } else if pieces.get(k + 1).is_some_and(|q| q.0 == dev) {
            icon = icon.max(h);
        }
    }
    (icon, row)
}

/// Text shown for an entry in a notification-area icon's tooltip: "PrayerBar: Asr 1h 12m".
fn tip_of(d: &DeviceStatus) -> String {
    format!("{}: {}", d.name, d.level())
}

/// Placed pieces (x, y, shown), total height, device rows (from, to, device).
type ColumnLayout = (Vec<(i32, i32, bool)>, i32, Vec<(i32, i32, usize)>);

/// Lays out strip pieces (device, width, height) as a column `w` wide: per device its first
/// piece (the icon) on one line and the rest (level, bolt) centred on the next; a piece that does
/// not fit beside the level is left out. Pieces of no device get a line of their own. Returns
/// (x, y, shown) per piece, the total height, and the y range of each device (from, to, device).
fn column_layout(pieces: &[(Option<usize>, i32, i32)], w: i32, pad: i32, line_gap: i32, dev_gap: i32, piece_gap: i32) -> ColumnLayout {
    let mut out = vec![(0, 0, false); pieces.len()];
    let mut hits: Vec<(i32, i32, usize)> = Vec::new();
    let mut y = pad;
    let mut i = 0;
    while i < pieces.len() {
        let dev = pieces[i].0;
        let mut j = i + 1;
        while dev.is_some() && j < pieces.len() && pieces[j].0 == dev {
            j += 1;
        }
        let start = y;
        // First line: the icon.
        let (_, iw, ih) = pieces[i];
        out[i] = ((w - iw) / 2, y, true);
        y += ih;
        // Second line: the level and what fits beside it.
        if j > i + 1 {
            y += line_gap;
            let mut line_w = 0;
            let mut last = i + 1;
            #[allow(clippy::needless_range_loop)]
            for k in i + 1..j {
                let add = pieces[k].1 + if k > i + 1 { piece_gap } else { 0 };
                if k > i + 1 && line_w + add > w - 2 {
                    break;
                }
                line_w += add;
                last = k;
            }
            let line_h = (i + 1..=last).map(|k| pieces[k].2).max().unwrap_or(0);
            let mut x = (w - line_w) / 2;
            for k in i + 1..=last {
                out[k] = (x, y + (line_h - pieces[k].2) / 2, true);
                x += pieces[k].1 + piece_gap;
            }
            y += line_h;
        }
        if let Some(d) = dev {
            hits.push((start - dev_gap / 2, y + dev_gap / 2, d));
        }
        i = j;
        if i < pieces.len() {
            y += dev_gap;
        }
    }
    let h = y + pad;
    if let Some(first) = hits.first_mut() {
        first.0 = 0;
    }
    if let Some(last) = hits.last_mut() {
        last.1 = h;
    }
    (out, h, hits)
}

/// Whether the taskbar icons' alignment (`centred`) differs from the one seen before (`last`,
/// updated); the first look only learns it.
fn alignment_changed(last: &mut Option<bool>, centred: bool) -> bool {
    let changed = last.is_some_and(|l| l != centred);
    *last = Some(centred);
    changed
}

/// Where a strip `w` wide that would start at `left` sits clear of `others` (`gap` px from them):
/// moved left past whatever is in its way, but never left of `floor` (the end of the task
/// buttons). When it would have to go further, it stays at `left` and the room check finds no room.
fn clear_spot(left: i32, w: i32, gap: i32, others: &[(i32, i32)], floor: i32) -> i32 {
    let at = shift_left_of(left, w, gap, others);
    if at < floor { left } else { at }
}

/// Moves a strip of width `w` that would start at `left` further left until it overlaps none
/// of `others`, keeping `gap` px between them.
fn shift_left_of(mut left: i32, w: i32, gap: i32, others: &[(i32, i32)]) -> i32 {
    for _ in 0..16 {
        match others.iter().filter(|(a, b)| *a < left + w && *b > left).map(|(a, _)| *a).min() {
            Some(a) => left = a - gap - w,
            None => break,
        }
    }
    left
}

/// The hover card's animation: what it shows, where it ends up, and how far it slides.
#[derive(Default)]
struct CardAnim {
    /// Start of the running fade, None when it is at rest.
    at: Option<Instant>,
    /// Fading in (true) or out.
    showing: bool,
    /// On screen (or fading out).
    visible: bool,
    x: i32,
    y: i32,
    slide: i32,
    content: Option<Rc<CardContent>>,
    /// While switching devices: where the background started (x, width) and the previous card's
    /// content, fading out as the background glides to the new card.
    prev: Option<(i32, i32, Rc<CardContent>)>,
    /// Background drawn in the last frame (screen x, width): the next switch starts there.
    drawn: (i32, i32),
    /// Vertical taskbar: the card sits beside it, switches glide up / down (from `prev_y`, the
    /// screen y drawn when the switch started) and it slides in sideways.
    vertical: bool,
    prev_y: i32,
    drawn_y: i32,
    /// Height drawn when the switch started, and in the last frame: cards of different height
    /// (earbuds have two charts) glide from one height to the other.
    prev_h: i32,
    drawn_h: i32,
    bg: COLORREF,
    border: COLORREF,
    radius: i32,
    /// DPI scale of the monitor the card is on.
    scale: f32,
}

/// The card's bitmap and memory DC, kept while the card is open.
struct Surface {
    dc: HDC,
    bmp: HBITMAP,
    old: HGDIOBJ,
    bits: *mut u32,
    w: i32,
    h: i32,
}

impl Surface {
    fn new(w: i32, h: i32) -> Option<Self> {
        unsafe {
            let dc = CreateCompatibleDC(None);
            let bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w,
                    biHeight: -h,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits: *mut c_void = std::ptr::null_mut();
            match CreateDIBSection(Some(dc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0) {
                Ok(bmp) if !bits.is_null() => {
                    let old = SelectObject(dc, HGDIOBJ(bmp.0));
                    Some(Surface { dc, bmp, old, bits: bits.cast(), w, h })
                }
                _ => {
                    let _ = DeleteDC(dc);
                    None
                }
            }
        }
    }

    fn pixels(&mut self) -> &mut [u32] {
        unsafe { std::slice::from_raw_parts_mut(self.bits, (self.w * self.h) as usize) }
    }

    /// Shows the top-left `size` of the bitmap at `pt` (screen coordinates) with opacity `alpha`.
    fn present(&self, hwnd: HWND, pt: POINT, size: SIZE, alpha: u8) {
        unsafe {
            let _ = GdiFlush();
            let src = POINT::default();
            let bf = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, BlendFlags: 0, SourceConstantAlpha: alpha, AlphaFormat: AC_SRC_ALPHA as u8 };
            let _ = UpdateLayeredWindow(hwnd, None, Some(&pt), Some(&size), Some(self.dc), Some(&src), COLORREF(0), Some(&bf), ULW_ALPHA);
        }
    }
}

impl Drop for Surface {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.old);
            let _ = DeleteObject(HGDIOBJ(self.bmp.0));
            let _ = DeleteDC(self.dc);
        }
    }
}

const CARD_CLASS: windows::core::PCWSTR = w!("PrayerBar.Card");

/// The hover card: a layered, topmost popup owned by the main window. It takes the mouse (to pick
/// an hour on its chart) but is never activated.
fn create_card(owner: HWND) -> HWND {
    unsafe {
        let hinst = GetModuleHandleW(None).unwrap_or_default();
        CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE,
            CARD_CLASS,
            w!(""),
            WS_POPUP,
            0,
            0,
            1,
            1,
            Some(owner),
            None,
            Some(hinst.into()),
            None,
        )
        .unwrap_or_default()
    }
}

extern "system" fn card_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_MOUSEMOVE => {
                with_app(|a| a.card_away = None);
                LRESULT(0)
            }
            WM_RBUTTONUP => {
                show_menu(None);
                LRESULT(0)
            }
            WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}

/// Only for synchronous, same-thread owner-draw callbacks delivered by Win32.
///
/// # Safety
/// After the context checks, the caller relies on Win32 to supply an initialized structure
/// of the corresponding message type for the duration of the callback.
unsafe fn handle_menu_message(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> bool {
    use windows::Win32::UI::Controls::{DRAWITEMSTRUCT, MEASUREITEMSTRUCT, ODT_MENU};
    if wp.0 != 0 || lp.0 == 0 || !ui::owns_modern_menu(hwnd) || unsafe { InSendMessageEx(None) } != ISMEX_NOSEND {
        return false;
    }
    match msg {
        WM_MEASUREITEM => {
            let ptr = lp.0 as *mut MEASUREITEMSTRUCT;
            if !ptr.is_aligned() {
                return false;
            }
            let data = unsafe { &mut *ptr };
            if data.CtlType != ODT_MENU {
                return false;
            }
            if let Some((width, height)) = ui::measure_menu_item(hwnd, data.itemData) {
                data.itemWidth = width;
                data.itemHeight = height;
                return true;
            }
            false
        }
        WM_DRAWITEM => {
            let ptr = lp.0 as *const DRAWITEMSTRUCT;
            ptr.is_aligned() && ui::draw_menu_item(hwnd, unsafe { &*ptr })
        }
        _ => false,
    }
}

extern "system" fn strip_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            // The context menu is owned by the strip with an auto-hiding taskbar (menu_owner).
            WM_MEASUREITEM | WM_DRAWITEM => LRESULT(handle_menu_message(hwnd, msg, wp, lp) as isize),
            WM_MOUSEMOVE => {
                with_app(|a| a.hover(hwnd, (lp.0 & 0xFFFF) as i16 as i32, ((lp.0 >> 16) & 0xFFFF) as i16 as i32));
                LRESULT(0)
            }
            WM_MOUSELEAVE => {
                // Re-ordering or redrawing the strip can report a leave while the mouse is still
                // on it: then keep the card and track again, otherwise close it.
                let mut pt = POINT::default();
                let mut rc = RECT::default();
                let still_over = GetCursorPos(&mut pt).is_ok() && GetWindowRect(hwnd, &mut rc).is_ok() && PtInRect(&rc, pt).as_bool();
                if still_over {
                    with_app(|a| {
                        a.tracking = false;
                        let mut c = pt;
                        let _ = ScreenToClient(hwnd, &mut c);
                        a.tip_for = None;
                        a.hover(hwnd, c.x, c.y);
                    });
                } else {
                    with_app(|a| a.leave_strip());
                }
                LRESULT(0)
            }
            WM_RBUTTONUP => {
                show_menu(Some(hwnd));
                LRESULT(0)
            }
            WM_LBUTTONDOWN => {
                with_app(|a| a.open_settings());
                LRESULT(0)
            }
            WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}

extern "system" fn main_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_CREATE => {
                prayerbar::window_results::open(hwnd);
                LRESULT(0)
            }
            WM_TIMER if wp.0 == TIMER_CARD => {
                with_app(|a| a.card_step());
                LRESULT(0)
            }
            WM_TIMER => {
                with_app(|a| match wp.0 {
                    TIMER_POLL => a.refresh(),
                    TIMER_NOTIFY => a.end_notify(),
                    TIMER_AWAY => a.away_step(),
                    TIMER_SLIDE | TIMER_LEVEL => a.paint(),
                    TIMER_MIRROR_IN => a.mirror_in_step(),
                    TIMER_GLIDE => a.glide_step(),
                    TIMER_LEFT_PROBE => {
                        a.left_probes = a.left_probes.saturating_sub(1);
                        if a.left_probes == 0 {
                            let _ = KillTimer(Some(hwnd), TIMER_LEFT_PROBE);
                        }
                        prayerbar::tray_probe::left_refresh_soon();
                        a.place();
                        for i in 0..a.mirrors.len() {
                            a.place_mirror_at(i);
                        }
                    }
                    TIMER_UPDATED => {
                        let _ = KillTimer(Some(hwnd), TIMER_UPDATED);
                        if let Some(old) = a.updated_from.take() {
                            let text = trf(
                                "Update finished.\n\nPrayerBar was updated:  {old}  ->  {new}\n\nYour settings and autostart were kept.",
                                &[("old", &prayerbar::install::label_of(&old)), ("new", &prayerbar::install::version_label())],
                            );
                            prayerbar::window_results::spawn(hwnd, WM_SHOW_UPDATED, move || text);
                        }
                    }
                    TIMER_AUTO_UPDATE => {
                        let _ = KillTimer(Some(hwnd), TIMER_AUTO_UPDATE);
                        auto_check(hwnd);
                    }
                    _ => a.tick(),
                });
                LRESULT(0)
            }
            WM_FOREGROUND => {
                with_app(|a| {
                    if a.strip_popup {
                        a.place();
                    }
                    if !a.mirrors.is_empty() {
                        a.sync_mirrors();
                    }
                });
                LRESULT(0)
            }
            WM_TRAY_PROBED => {
                with_app(|a| {
                    if a.align_left {
                        a.place();
                    }
                    a.sync_mirrors();
                });
                LRESULT(0)
            }
            WM_SHOW_UPDATED => {
                // Shown outside the timer handler, so the app is not borrowed while the box is open.
                if let Some(text) = prayerbar::window_results::take::<String>(hwnd, msg, wp) {
                    message(hwnd, &text, MB_OK | MB_ICONINFORMATION);
                }
                LRESULT(0)
            }
            WM_AUTO_CHECKED => {
                let Some(code) = prayerbar::window_results::take::<Option<i32>>(hwnd, msg, wp) else { return LRESULT(0) };
                match code {
                    Some(0) => {}
                    Some(2) => check_for_updates(hwnd, true),
                    _ => retry_auto_update(hwnd),
                }
                LRESULT(0)
            }
            WM_UPDATE_CHECKED => {
                if let Some(check) = prayerbar::window_results::take(hwnd, msg, wp) {
                    on_update_checked(hwnd, check);
                }
                LRESULT(0)
            }
            WM_UPDATE_DOWNLOADED => {
                if let Some(result) = prayerbar::window_results::take(hwnd, msg, wp) {
                    on_update_downloaded(hwnd, result);
                }
                LRESULT(0)
            }
            WM_TRAY if wp.0 as u32 & 0xF000_0000 == NOTIFY_UID => {
                // A notification closed or was clicked: its icon goes.
                const NIN_BALLOONHIDE: u32 = 0x403;
                const NIN_BALLOONTIMEOUT: u32 = 0x404;
                const NIN_BALLOONUSERCLICK: u32 = 0x405;
                if matches!((lp.0 & 0xFFFF) as u32, NIN_BALLOONHIDE | NIN_BALLOONTIMEOUT | NIN_BALLOONUSERCLICK) {
                    with_app(|a| {
                        if wp.0 as u32 == a.notify_uid {
                            a.end_notify();
                        }
                    });
                }
                LRESULT(0)
            }
            WM_TRAY => {
                // Explorer *sends* this one. A menu opened inside it has its drawing messages
                // refused as sent ones (handle_menu_message) and comes up empty, so it is
                // opened once this message is done.
                match (lp.0 & 0xFFFF) as u32 {
                    WM_RBUTTONUP | WM_CONTEXTMENU => {
                        let _ = PostMessageW(Some(hwnd), WM_TRAY_MENU, WPARAM(0), LPARAM(0));
                    }
                    WM_LBUTTONUP => {
                        with_app(|a| a.open_settings());
                    }
                    _ => {}
                }
                LRESULT(0)
            }
            WM_TRAY_MENU => {
                show_menu(None);
                LRESULT(0)
            }
            WM_OPEN_SETTINGS => {
                // Modal (its own message loop) with the app not borrowed, so the strip keeps
                // ticking. A second request while it is open brings that one to the front.
                // wParam 1: first run, opened by PrayerBar itself (shown without activation).
                use prayerbar::settings_window::Opened;
                let opened = if wp.0 == 1 { Opened::Automatically } else { Opened::ByUser };
                let current = prayerbar::prefs::load(SETTINGS_KEY);
                if let Some(new) = prayerbar::settings_window::show(hwnd, &current, opened) {
                    prayerbar::prefs::save(SETTINGS_KEY, &new);
                    prayerbar::i18n::set_lang(new.language);
                    // The strip and the card show the new city / method / clock at once. Not
                    // after Exit was chosen while the window was open: the main window (and the
                    // dialog it owned) is gone then.
                    if IsWindow(Some(hwnd)).as_bool() {
                        with_app(|a| a.refresh());
                    }
                }
                LRESULT(0)
            }
            WM_MEASUREITEM | WM_DRAWITEM => LRESULT(handle_menu_message(hwnd, msg, wp, lp) as isize),
            WM_POWERBROADCAST if wp.0 == PBT_APMRESUMEAUTOMATIC => {
                with_app(|a| a.refresh());
                LRESULT(1)
            }
            WM_TIMECHANGE => {
                with_app(|a| a.refresh());
                LRESULT(0)
            }
            WM_SETTINGCHANGE | WM_DISPLAYCHANGE => {
                with_app(|a| {
                    a.refresh_settings(); // light/dark taskbar
                    a.paint(); // or DPI changed
                });
                LRESULT(0)
            }
            WM_DESTROY => {
                prayerbar::window_results::close(hwnd);
                with_app(|a| {
                    a.end_notify();
                    a.tray_space.clear(a.main);
                    if !a.strip.0.is_null() {
                        let _ = DestroyWindow(a.strip);
                    }
                    a.remove_tray();
                });
                PostQuitMessage(0);
                LRESULT(0)
            }
            _ => {
                let (tc, sh) = with_app(|a| (a.taskbar_created, a.shell_msg)).unwrap_or((0, 0));
                if sh != 0 && msg == sh {
                    // A window opened or closed: its task button comes or goes, so with the widget
                    // next to the taskbar icons, look again soon (the button animates in).
                    let code = (wp.0 & 0x7FFF) as u32;
                    if code == HSHELL_WINDOWCREATED || code == HSHELL_WINDOWDESTROYED {
                        with_app(|a| {
                            if !a.vertical && !a.fallback {
                                // A widget beside the icons follows them, so it looks several
                                // times. Next to the clock the buttons matter only if they reach
                                // it: one look, once the new one has animated in.
                                let follows = std::iter::once(a.strip).chain(a.mirrors.iter().map(|m| m.1)).any(|strip| a.layout_of(strip).side != SIDE_RIGHT);
                                let (looks, every) = if follows { (LEFT_PROBES, 200) } else { (1, 900) };
                                a.left_probes = looks;
                                SetTimer(Some(hwnd), TIMER_LEFT_PROBE, every, None);
                            }
                        });
                    }
                    return LRESULT(0);
                }
                if tc != 0 && msg == tc {
                    // Explorer restarted. The 1 s timer may already have put a new strip on the new
                    // taskbar, so the strip is not thrown away blindly (that left a second, orphaned
                    // strip behind): tick() keeps a live one and recreates a dead one. Fallback
                    // icons have to be added again.
                    with_app(|a| {
                        a.last_place = Default::default();
                        a.painted_for = Default::default();
                        a.tray.clear();
                        a.tray_space = Default::default();
                        a.tick();
                        if a.fallback {
                            a.sync_tray();
                        }
                    });
                    return LRESULT(0);
                }
                DefWindowProcW(hwnd, msg, wp, lp)
            }
        }
    }
}

fn main() {
    unsafe {
        // The language of the settings (PrayerPrefs.language), else Windows' own.
        prayerbar::i18n::set_lang(prayerbar::prefs::load(SETTINGS_KEY).language);
        // `--update-check`: the automatic check, in a process that ends right after.
        if std::env::args().any(|a| a == "--update-check") {
            std::process::exit(update_check_code(&prayerbar::update::check()));
        }
        // After a portable update: let the old process end, then delete its renamed exe.
        wait_for_updater();
        prayerbar::update::remove_leftover_old();
        // One instance only. PB_DEBUG (logging) does not change that; only PB_SECOND_INSTANCE, a
        // developer switch for testing a build next to a running copy, lets a second one start.
        // GetLastError must be read right after CreateMutexW: reading an environment variable that
        // is not set overwrites it (ERROR_ENVVAR_NOT_FOUND), which used to let every copy start.
        let _mutex = CreateMutexW(None, true, w!("Local\\PrayerBar"));
        let already_running = GetLastError() == ERROR_ALREADY_EXISTS;
        let second_ok = std::env::var_os("PB_SECOND_INSTANCE").is_some();
        if already_running && !second_ok {
            return;
        }
        watch_memory();
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        // No IME / text services framework: the only text input (the settings window's city
        // search) is typed with plain keyboard layouts (Latin, Arabic).
        let _ = windows::Win32::UI::Input::Ime::ImmDisableIME(u32::MAX);

        let hinst = GetModuleHandleW(None).unwrap_or_default();
        let arrow = LoadCursorW(None, IDC_ARROW).unwrap_or_default();
        for (class, proc_) in
            [(MAIN_CLASS, main_proc as unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT), (STRIP_CLASS, strip_proc), (CARD_CLASS, card_proc)]
        {
            let wc = WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(proc_),
                hInstance: hinst.into(),
                hCursor: arrow,
                lpszClassName: class,
                ..Default::default()
            };
            RegisterClassExW(&wc);
        }
        let Ok(main) = CreateWindowExW(WS_EX_TOOLWINDOW, MAIN_CLASS, w!("PrayerBar"), WS_POPUP, 0, 0, 0, 0, None, None, Some(hinst.into()), None)
        else {
            return;
        };
        let taskbar_created = RegisterWindowMessageW(w!("TaskbarCreated"));
        with_app(|a| {
            a.main = main;
            a.taskbar_created = taskbar_created;
            if RegisterShellHookWindow(main).as_bool() {
                a.shell_msg = RegisterWindowMessageW(w!("SHELLHOOK"));
            }
            a.refresh_settings();
            // PB_FORCE_FALLBACK (diagnostics): start with notification-area icons. Otherwise the
            // fallback is decided by tick() after FALLBACK_AFTER_TICKS, so a taskbar that is not
            // ready yet at sign-in does not make icons flash up for a second.
            if std::env::var_os("PB_FORCE_FALLBACK").is_some() || a.icons_mode {
                a.set_fallback(true);
            } else if a.ensure_strip() {
                // Copies for other monitors right away (not at the first timer tick), so the
                // widget appears on all taskbars together as soon as their places are known.
                a.sync_mirrors();
            }
            a.refresh();
        });
        // First run: no city yet, so the settings window asks for one (once the strip is up),
        // once per start: cancelled, it opens again only from a click or the menu.
        if prayerbar::prefs::load(SETTINGS_KEY).city.is_none() {
            let _ = PostMessageW(Some(main), WM_OPEN_SETTINGS, WPARAM(1), LPARAM(0));
        }
        SetTimer(Some(main), TIMER_POLL, POLL_MS, None);
        SetTimer(Some(main), TIMER_PLACE, 1000, None);
        // Copies hide over full-screen windows at once, not only at the next placement tick.
        let _ = windows::Win32::UI::Accessibility::SetWinEventHook(
            EVENT_SYSTEM_FOREGROUND,
            EVENT_SYSTEM_FOREGROUND,
            None,
            Some(foreground_changed),
            0,
            0,
            WINEVENT_OUTOFCONTEXT,
        );
        if auto_update() {
            SetTimer(Some(main), TIMER_AUTO_UPDATE, AUTO_UPDATE_DELAY_MS, None);
        }
        // Started by the setup after an update: say so once.
        if let Some(old) = prayerbar::util::reg_get_string(SETTINGS_KEY, "UpdatedFrom") {
            prayerbar::util::reg_delete_value(SETTINGS_KEY, "UpdatedFrom");
            if prayerbar::install::label_of(&old) != prayerbar::install::version_label() {
                with_app(|a| a.updated_from = Some(old));
                SetTimer(Some(main), TIMER_UPDATED, 2000, None);
            }
        }

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TAB: char = '\u{9}';

    fn amman() -> PrayerPrefs {
        PrayerPrefs {
            city: Some(prayerbar::prefs::SavedCity { name: "Amman".into(), country: "JO".into(), lat: 31.9539, lon: 35.9106 }),
            method: None,
            asr: None,
            notify: [true, false, true, true, true, true],
            clock24: true,
            language: prayerbar::prefs::Lang::En,
        }
    }

    fn at(y: i32, m: u32, d: u32, h: u32, min: u32) -> DateTime<chrono::FixedOffset> {
        chrono::FixedOffset::east_opt(3 * 3600).unwrap().with_ymd_and_hms(y, m, d, h, min, 0).unwrap()
    }

    #[test]
    fn entry_without_city_says_set_city() {
        let p = PrayerPrefs { city: None, ..amman() };
        let e = prayer_entry_at(&p, at(2026, 12, 2, 14, 0));
        assert_eq!(e.key, "prayer:next");
        assert_eq!(e.level_text, "Set city");
        assert!(e.detail.is_empty());
    }

    #[test]
    fn entry_amman_rows() {
        let e = prayer_entry_at(&amman(), at(2026, 12, 2, 14, 0));
        assert_eq!(e.key, "prayer:next");
        assert_eq!(e.name, "Amman");
        assert!(e.level_text.starts_with("Asr "), "{}", e.level_text);
        let rows: Vec<Vec<&str>> = e.detail.lines().map(|l| l.split(TAB).collect()).collect();
        assert_eq!(rows.len(), 6, "{}", e.detail);
        let names: Vec<&str> = rows.iter().map(|r| r[1]).collect();
        assert_eq!(names, ["Fajr", "Sunrise", "Dhuhr", "Asr", "Maghrib", "Isha"]);
        let flags: Vec<&str> = rows.iter().map(|r| r[0]).collect();
        assert_eq!(flags, ["0", "0", "0", "1", "0", "0"]);
        assert_eq!(rows[3][3], "العصر");
        // 24-hour clock, local time: Amman's Asr on 2 Dec is 15:13 (Task 2's reference table).
        assert_eq!(rows[3][2], "15:13");
        assert_eq!(e.level_text, "Asr 1h 13m");
        assert!(e.via.contains("Jordan"), "{}", e.via);
        // Past Isha the countdown is to tomorrow's Fajr and no row is flagged.
        let late = prayer_entry_at(&amman(), at(2026, 12, 2, 23, 0));
        assert!(late.level_text.starts_with("Fajr "), "{}", late.level_text);
        assert!(!late.detail.lines().any(|l| l.starts_with('1')));
        // 12-hour clock.
        let p12 = PrayerPrefs { clock24: false, ..amman() };
        let e12 = prayer_entry_at(&p12, at(2026, 12, 2, 14, 0));
        let asr = e12.detail.lines().nth(3).unwrap().split(TAB).nth(2).unwrap().to_string();
        assert_eq!(asr, "3:13 PM");
    }

    #[test]
    fn entry_in_arabic() {
        let ar = PrayerPrefs { language: Lang::Ar, ..amman() };
        let e = prayer_entry_at(&ar, at(2026, 12, 2, 14, 0));
        // Arabic words, Western digits.
        assert_eq!(e.level_text, "العصر 1س 13د");
        assert!(e.via.contains("الأردن"), "{}", e.via);
        assert!(e.via.starts_with("طريقة"), "{}", e.via);
        // The rows keep both names; the time stays in Western digits.
        let row: Vec<&str> = e.detail.lines().nth(3).unwrap().split(TAB).collect();
        assert_eq!((row[1], row[2], row[3]), ("Asr", "15:13", "العصر"));
        let p12 = PrayerPrefs { clock24: false, ..ar.clone() };
        let e12 = prayer_entry_at(&p12, at(2026, 12, 2, 14, 0));
        assert_eq!(e12.detail.lines().nth(3).unwrap().split(TAB).nth(2), Some("\u{200F}3:13 م"));
        // Under an hour.
        assert_eq!(prayer_entry_at(&ar, at(2026, 12, 2, 14, 50)).level_text, "العصر 23د");
        let none = prayer_entry_at(&PrayerPrefs { city: None, ..ar }, at(2026, 12, 2, 14, 0));
        assert_eq!(none.level_text, "اختر المدينة");
    }

    #[test]
    fn card_rows_mirror_in_arabic() {
        // 300 wide, padding 16, time column 110; time 40 wide, Arabic name 30 wide.
        assert_eq!(card_row_x(false, 300, 16, 110, 40, 30), [16, 126, 254]);
        // Right to left: Arabic name on the right edge, the time ending 110 from it, English left.
        assert_eq!(card_row_x(true, 300, 16, 110, 40, 30), [16, 134, 254]);
        assert_eq!(card_start_x(false, 300, 16, 50), 16);
        assert_eq!(card_start_x(true, 300, 16, 50), 234);
    }

    /// The card drawn off screen (dark theme): English starts its lines at the left padding, Arabic
    /// ends them at the right padding. In a row, English shows the English name bright on the left
    /// and the Arabic name dim on the right; Arabic the other way round.
    #[test]
    fn card_renders_right_to_left_in_arabic() {
        let d = DeviceStatus {
            key: "prayer:next".into(),
            name: "Amman".into(),
            level_text: "Asr 1h 12m".into(),
            detail: "0\tAsr\t15:13\tالعصر".into(),
            ..Default::default()
        };
        // Ink of the rows from..to: leftmost and rightmost column.
        let ink = |w: i32, px: &[u32], from: i32, to: i32| {
            let (mut lo, mut hi) = (i32::MAX, -1);
            for y in from..to {
                for x in 0..w {
                    if px[(y * w + x) as usize] >> 24 > 128 {
                        lo = lo.min(x);
                        hi = hi.max(x);
                    }
                }
            }
            (lo, hi)
        };
        // Brightest red channel in columns x0..x1 of the rows from..to (255: white, 170: dim).
        let bright = |w: i32, px: &[u32], from: i32, to: i32, x0: i32, x1: i32| {
            (from..to).flat_map(|y| (x0..x1).map(move |x| (y * w + x) as usize)).map(|i| (px[i] >> 16) & 0xFF).max().unwrap_or(0)
        };
        for lang in [Lang::En, Lang::Ar] {
            let mut app = App { lang, ..Default::default() };
            let (w, h, px) = app.render_card(&d);
            assert_eq!((w, px.len()), (300, (w * h) as usize));
            // City name: y 16 to 40. Row of Asr: y 92 to 110.
            let (lo, hi) = ink(w, &px, 16, 40);
            let (row_lo, row_hi) = ink(w, &px, 92, 110);
            assert!(row_hi > 270 && row_lo < 30, "{lang:?}: row ink {row_lo}..{row_hi}");
            let (left, right) = (bright(w, &px, 92, 110, 0, 60), bright(w, &px, 92, 110, 240, 300));
            if lang == Lang::Ar {
                assert!(hi >= 280 && lo > 150, "Arabic: name right-aligned, ink {lo}..{hi}");
                assert!(right > 230 && left < 200, "Arabic: Arabic name bright on the right ({left} / {right})");
            } else {
                assert!(lo <= 20 && hi < 150, "English: name left-aligned, ink {lo}..{hi}");
                assert!(left > 230 && right < 200, "English: English name bright on the left ({left} / {right})");
            }
        }
    }

    #[test]
    fn crowded_notice_once_per_start() {
        let mut said = false;
        assert!(!crowded_notice(&mut said, false));
        assert!(crowded_notice(&mut said, true));
        assert!(!crowded_notice(&mut said, false));
        assert!(!crowded_notice(&mut said, true), "said once per start");
        assert_eq!(tr(CROWDED_TITLE), "Not enough room on the taskbar");
        assert!(!Lang::Ar.tr(CROWDED_TEXT).is_empty() && Lang::Ar.tr(CROWDED_TEXT) != CROWDED_TEXT);
    }

    #[test]
    fn isha_after_midnight_stays_on_the_day_before() {
        // Oslo in late June: the angle-based high-latitude rule puts the 20 June Isha after local
        // midnight. At 00:05 on 21 June it is still the next prayer, on 20 June's card.
        let p = PrayerPrefs {
            city: Some(prayerbar::prefs::SavedCity { name: "Oslo".into(), country: "NO".into(), lat: 59.9127, lon: 10.7461 }),
            ..amman()
        };
        let cest = chrono::FixedOffset::east_opt(2 * 3600).unwrap();
        let now = cest.with_ymd_and_hms(2026, 6, 21, 0, 5, 0).unwrap();
        let (day, (slot, isha)) = prayer_day(p.city.as_ref().unwrap(), p.effective().unwrap().0, p.effective().unwrap().1, &now).unwrap();
        assert_eq!(day.date, NaiveDate::from_ymd_opt(2026, 6, 20).unwrap());
        assert_eq!(slot, prayerbar::prayer::Slot::Isha);
        assert_eq!(isha.with_timezone(&cest).date_naive(), NaiveDate::from_ymd_opt(2026, 6, 21).unwrap(), "Isha {isha}");
        let e = prayer_entry_at(&p, now);
        assert!(e.level_text.starts_with("Isha "), "{}", e.level_text);
        let flags: Vec<&str> = e.detail.lines().map(|l| l.split(TAB).next().unwrap()).collect();
        assert_eq!(flags, ["0", "0", "0", "0", "0", "1"]);
        // Crossing it fires its balloon (once).
        let before = isha - chrono::Duration::seconds(30);
        let after = (isha + chrono::Duration::seconds(30)).with_timezone(&cest);
        let b = balloons_between(&p, before, after);
        assert_eq!(b.len(), 1, "{b:?}");
        assert!(b[0].0.starts_with("Isha"), "{:?}", b[0]);
        assert!(balloons_between(&p, after.with_timezone(&Utc), after + chrono::Duration::seconds(30)).is_empty());
        // Once it has passed, the card is 21 June's and the next prayer is its Fajr.
        let (day, (slot, _)) = prayer_day(p.city.as_ref().unwrap(), p.effective().unwrap().0, p.effective().unwrap().1, &after).unwrap();
        assert_eq!(day.date, NaiveDate::from_ymd_opt(2026, 6, 21).unwrap());
        assert_eq!(slot, prayerbar::prayer::Slot::Fajr);
    }

    #[test]
    fn entry_polar_night_says_no_times() {
        // Longyearbyen in mid-December: the sun never rises. No times, and no panic.
        let p = PrayerPrefs {
            city: Some(prayerbar::prefs::SavedCity { name: "Longyearbyen".into(), country: "SJ".into(), lat: 78.2233, lon: 15.6469 }),
            ..amman()
        };
        let cet = chrono::FixedOffset::east_opt(3600).unwrap();
        for h in [0, 9, 12, 18, 23] {
            let e = prayer_entry_at(&p, cet.with_ymd_and_hms(2026, 12, 15, h, 30, 0).unwrap());
            assert_eq!(e.name, "Longyearbyen");
            assert_eq!(e.level_text, "No times", "at {h}:30");
            assert!(e.detail.is_empty());
        }
    }

    #[test]
    fn a_hidden_taskbar_reaches_outside_its_monitor() {
        let r = |left, top, right, bottom| RECT { left, top, right, bottom };
        let screen = r(-1080, -441, 0, 1479);
        assert!(!off_screen(r(-1080, 1431, 0, 1479), screen)); // shown
        assert!(off_screen(r(-1080, 1450, 0, 1498), screen)); // sliding
        assert!(off_screen(r(-1080, 1477, 0, 1525), screen)); // hidden, 2 px left
    }

    #[test]
    fn hidden_taskbar_edge_is_left_free() {
        let r = |left, top, right, bottom| RECT { left, top, right, bottom };
        // A bottom taskbar, shown and tucked away: the same rows of a full-height widget go.
        for y in [1032, 1078] {
            assert_eq!(reveal_clip(r(1500, y, 1600, y + 48), r(0, y, 1920, y + 48), 4), Some(r(0, 4, 100, 44)));
        }
        // A widget clear of both edges stays whole.
        assert_eq!(reveal_clip(r(1500, 1040, 1600, 1072), r(0, 1032, 1920, 1080), 4), None);
        // A vertical taskbar: the columns at its sides.
        assert_eq!(reveal_clip(r(0, 900, 62, 950), r(0, 0, 62, 1080), 4), Some(r(4, 0, 58, 50)));
    }

    #[test]
    fn a_changing_level_slides_only_what_changed() {
        // Two columns, two rows: the first column stays, the second one changes.
        let old = Mask { w: 2, h: 2, a: vec![9, 0, 9, 200] };
        let new = Mask { w: 2, h: 2, a: vec![9, 100, 9, 0] };
        assert_eq!(slide_mask(&old, &new, true, 0.0).a, old.a);
        assert_eq!(slide_mask(&old, &new, true, 1.0).a, new.a);
        // Half-way up: the old ink a row higher, the new one coming from below.
        assert_eq!(slide_mask(&old, &new, true, 0.5).a, vec![9, 100, 9, 50]);
        assert_eq!(slide_mask(&old, &new, false, 0.5).a, vec![9, 0, 9, 0]);
    }

    #[test]
    fn compact_levels_share_one_line() {
        // An entry with a tall icon and one with a short icon and a third piece beside its text.
        let pieces = [(Some(0), 20), (Some(0), 9), (Some(1), 12), (Some(1), 9), (Some(1), 13), (None, 30)];
        assert_eq!(compact_lines(&pieces), (20, 13));
        assert_eq!(compact_lines(&[(Some(0), 28)]), (0, 0));
    }

    #[test]
    fn card_takes_the_taskbar_colour_only_when_readable() {
        // Mostly the taskbar's blue, a few bright icon pixels.
        let mut px = vec![0x0020_3048u32; 20];
        px.extend([0x00FF_FFFF; 5]);
        assert_eq!(taskbar_tone(&px, false), Some(rgb(0x20, 0x30, 0x48)));
        assert_eq!(taskbar_tone(&px, true), None);
        assert_eq!(taskbar_tone(&[0; 4], false), None);
        assert_eq!(taskbar_tone(&[], true), None);
    }

    #[test]
    fn stale_room_answer_is_forgotten_when_placement_is_skipped() {
        let app = App::default();
        app.rooms.borrow_mut().insert(42, false);
        app.forget_room(HWND(42 as *mut _));
        assert!(app.rooms.borrow().is_empty());
    }

    #[test]
    fn vertical_taskbar_column() {
        // Two devices (icon, level, bolt) and one (icon, level) in a 48 px wide column.
        let pieces = [(Some(0), 16, 16), (Some(0), 26, 14), (Some(0), 8, 11), (Some(1), 16, 16), (Some(1), 30, 14)];
        let (pos, h, hits) = column_layout(&pieces, 48, 8, 2, 12, 2);
        assert_eq!(pos[0], (16, 8, true)); // icon centred on its own line
        assert_eq!(pos[1].1, 8 + 16 + 2); // level on the next line
        assert!(pos[2].2 && pos[2].0 >= pos[1].0 + 26); // bolt beside the level (fits)
        assert!(pos.iter().all(|p| p.0 >= 0 && p.0 < 48));
        assert_eq!(hits.len(), 2);
        assert_eq!((hits[0].0, hits[1].1), (0, h)); // the rows cover the whole column
        assert_eq!(hits[0].1, hits[1].0); // and touch each other
        assert!(pos[3].1 > pos[1].1 + 14); // second device below the first
        // Too narrow for the bolt: it is left out instead of overflowing.
        let (pos, _, _) = column_layout(&pieces[..3], 32, 8, 2, 12, 2);
        assert!(!pos[2].2);
        // The "no devices" glyph alone.
        let (pos, h, hits) = column_layout(&[(None, 16, 16)], 40, 8, 2, 12, 2);
        assert_eq!((pos[0], h, hits.len()), ((12, 8, true), 32, 0));
    }

    /// The strip's pieces for one entry at 100 % scale.
    fn pieces_of(app: &mut App, d: DeviceStatus) -> Vec<Piece> {
        let item = Item { dev: Some(d), vis: Some(0), f: 1.0, p: 1.0 };
        app.pieces(&[item], 1.0)
    }

    #[test]
    fn an_entry_is_its_icon_and_its_text() {
        let mut app = App::default();
        let d = DeviceStatus { key: "prayer:next".into(), level_text: "Asr 1h 12m".into(), ..Default::default() };
        let p = pieces_of(&mut app, d.clone());
        assert_eq!(p.len(), 2);
        let (icons, text) = app.strip_fonts(1.0);
        // The crescent moon for prayer entries.
        assert_eq!(p[0].m.a, mask("\u{E708}", icons, false).a);
        assert_eq!(p[0].m.a, device_icon(&d, icons, false).a);
        assert_eq!(p[1].m.a, mask("Asr 1h 12m", text, false).a);
    }

    #[test]
    fn a_look_keeps_its_switches_in_order() {
        let look = Look { compact: true, ..Default::default() };
        assert_eq!(look.switches(), [true, false]);
        assert_eq!(Look::from_switches(look.switches()), look);
        let look = Look { background: true, ..Default::default() };
        assert_eq!(look.switches(), [false, true]);
        assert_eq!(Look::from_switches(look.switches()), look);
    }

    #[test]
    fn widgets_push_the_strip_left() {
        // Free spot: unchanged.
        assert_eq!(shift_left_of(1500, 100, 4, &[(1300, 1400)]), 1500);
        // Overlaps a meter at 1550..1650: moves left of it.
        assert_eq!(shift_left_of(1560, 100, 4, &[(1550, 1650)]), 1446);
        // Two widgets side by side: ends left of both.
        assert_eq!(shift_left_of(1560, 100, 4, &[(1550, 1650), (1400, 1500)]), 1296);
    }

    /// A Windows 11 taskbar with its icons on the left (Start, task view, 12 task buttons up to
    /// `buttons_end`) and the weather button next to the notification area, which starts at 1598:
    /// the items UI Automation reported on such a taskbar, the weather button's parts included.
    fn left_aligned_bar(buttons_end: i32) -> Vec<(i32, i32)> {
        let mut v: Vec<(i32, i32)> = (0..buttons_end / 44).map(|i| (i * 44, i * 44 + 44)).collect();
        v.extend([(1434, 1586), (1442, 1578), (1442, 1578), (1445, 1469), (1477, 1502), (1477, 1523)]);
        v
    }

    #[test]
    fn taskbar_items_push_the_strip_left_of_them() {
        // 179 px wide, 2 px from the notification area: over the weather button (1434..1586).
        // Plenty of room between the task buttons (to 616) and it: sits right left of it.
        assert_eq!(clear_spot(1417, 179, 4, &left_aligned_bar(616), 616 + 4), 1434 - 4 - 179);
    }

    #[test]
    fn a_free_spot_is_kept() {
        assert_eq!(clear_spot(1200, 179, 4, &left_aligned_bar(616), 616 + 4), 1200);
    }

    #[test]
    fn the_strip_never_jumps_over_the_task_buttons() {
        // The task buttons reach 1320: left of the weather button there are only 114 px. Moving
        // further would put it among or before the task buttons, so it stays (no room there).
        assert_eq!(clear_spot(1417, 179, 4, &left_aligned_bar(1320), 1320 + 4), 1417);
    }

    #[test]
    fn a_new_taskbar_alignment_is_noticed_once() {
        let mut last = None;
        // The first look only learns it.
        assert!(!alignment_changed(&mut last, true));
        assert!(!alignment_changed(&mut last, true));
        // Centred -> left, then left -> centred.
        assert!(alignment_changed(&mut last, false));
        assert!(!alignment_changed(&mut last, false));
        assert!(alignment_changed(&mut last, true));
    }

    #[test]
    fn the_strip_never_jumps_over_centred_task_buttons() {
        // Centred Windows 11 taskbar: the weather button at the left end, 22 centred items up to
        // 1440. The strip next to the clock (1417..1596) overlaps them: it stays (rings next).
        let mut items = vec![(12, 160)];
        items.extend((0..22).map(|i| (472 + i * 44, 516 + i * 44)));
        let floor = prayerbar::tray_probe::task_buttons_end(&items, 0, 48, true) + 4;
        assert_eq!(clear_spot(1417, 179, 4, &items, floor), 1417);
        // The rings (128 px, from 1468) are clear of them as they are.
        assert_eq!(clear_spot(1468, 128, 4, &items, floor), 1468);
    }

    #[test]
    fn drawn_texts_are_kept_until_the_fonts_go() {
        let fonts = Fonts::new(1.0);
        let (mut drawn, key) = (0, (fonts.text.0 as isize, false, "42%".to_string()));
        for _ in 0..3 {
            let m = cached_mask(key.clone(), || {
                drawn += 1;
                draw_mask("42%", fonts.text, false)
            });
            assert_eq!(m.a, mask("42%", fonts.text, false).a);
        }
        assert_eq!(drawn, 1);
        // The cache never grows past its limit.
        for i in 0..2000 {
            mask(&format!("{i}%"), fonts.text, false);
        }
        MASKS.with(|c| assert!(c.borrow().1 <= MASK_CACHE_BYTES));
        drop(fonts);
        MASKS.with(|c| assert!(c.borrow().0.is_empty()));
    }
}
