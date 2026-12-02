//! The settings window (left click on the entry, or "Settings…"): city, calculation method, Asr
//! method, notifications, clock, autostart, update check and language. Native controls in a
//! dialog of its own window class (`PrayerBar.Settings`), themed like the rest of the app.

use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, Ordering};

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::*;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::GetFocus;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, w};

use crate::cities::{self, City};
use crate::gui::{self, Buffer, Fonts, Theme, rect};
use crate::i18n::n_;
use crate::install::{HKCU, TASKBAR, create};
use crate::prayer::{AsrMethod, CalcMethod, Slot, default_method};
use crate::prefs::{Lang, PrayerPrefs, SavedCity};
use crate::ui;
use crate::util::{reg_get_dword, wide};

const CLASS: PCWSTR = w!("PrayerBar.Settings");
const SAVE: u16 = 1;
const CANCEL: u16 = 2;
const LABEL: u16 = 100;
const CITY_NOW: u16 = 101;
const CITY_EDIT: u16 = 102;
const CITY_LIST: u16 = 103;
const METHOD: u16 = 104;
const ASR: u16 = 105;
const LANGUAGE: u16 = 106;
const FIRST_NOTIFY: u16 = 110;
const CLOCK24: u16 = 120;
const AUTOSTART: u16 = 121;
const AUTO_UPDATE: u16 = 122;
/// Most cities listed for one search.
const MAX_RESULTS: usize = 20;
/// Registry value of "Check for updates when PrayerBar starts" (read by the taskbar at start).
const AUTO_UPDATE_VALUE: &str = "AutoCheckUpdates";
const ASR_CHOICES: [&str; 3] = [n_("Automatic"), n_("Standard"), n_("Hanafi")];
const LANGUAGES: [&str; 2] = ["English", "العربية"];

/// One settings window at a time.
static OPEN: AtomicBool = AtomicBool::new(false);

/// Name of a calculation method as the settings window lists it.
pub fn method_label(lang: Lang, m: CalcMethod) -> String {
    lang.tr(m.label())
}

/// First entry of the method list: automatic, naming the method `country` gets.
pub fn auto_label(lang: Lang, country: &str) -> String {
    lang.trf("Automatic ({method})", &[("method", &method_label(lang, default_method(country).0))])
}

/// "Amman, JO".
fn city_label(name: &str, country: &str) -> String {
    if country.is_empty() { name.to_string() } else { format!("{name}, {country}") }
}

/// A search result's line: in the Arabic window the Arabic name leads when there is one
/// ("عمّان - Amman, JO"); the English name stays, as it is what gets saved.
fn result_label(lang: Lang, c: &City) -> String {
    if lang == Lang::Ar && !c.name_ar.is_empty() {
        format!("{} - {}", c.name_ar, city_label(c.name, c.country))
    } else {
        city_label(c.name, c.country)
    }
}

/// What Save hands back: the prefs, and the two switches kept outside them.
#[derive(Clone, PartialEq, Debug)]
struct Choice {
    prefs: PrayerPrefs,
    autostart: bool,
    auto_update: bool,
}

/// How the window comes up.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Opened {
    /// Asked for (click, menu): shown and activated.
    ByUser,
    /// First run, opened by PrayerBar itself: shown without activation (its taskbar button
    /// flashes), so it never takes keystrokes meant for another window.
    Automatically,
    /// Tests: created hidden, never shown or activated.
    #[cfg(test)]
    Hidden,
}

/// The window's state. Win32 calls made while handling one message (SetDlgItemText, CB_*,
/// WM_NEXTDLGCTL, ...) send other messages (WM_CTLCOLORSTATIC, WM_DRAWITEM, ...) straight back
/// into `dialog_proc`. So the painting data is read-only (no borrow needed), and `data` / `fonts`
/// are borrowed only for short spans that make no such call.
struct State {
    opened: Opened,
    /// The language the window is in (the saved one; a new choice applies after Save).
    lang: Lang,
    theme: Theme,
    bg: HBRUSH,
    card: HBRUSH,
    fonts: RefCell<Fonts>,
    data: RefCell<Data>,
}

struct Data {
    current: PrayerPrefs,
    autostart: bool,
    auto_update: bool,
    /// The city chosen so far (the saved one until another is picked).
    city: Option<SavedCity>,
    results: Vec<&'static City>,
    saved: Option<Choice>,
}

impl Drop for State {
    fn drop(&mut self) {
        for brush in [self.bg, self.card] {
            if !brush.is_invalid() {
                let _ = unsafe { DeleteObject(HGDIOBJ(brush.0)) };
            }
        }
    }
}

impl State {
    fn new(current: &PrayerPrefs, autostart: bool, auto_update: bool, opened: Opened) -> Self {
        let theme = Theme::current();
        let (bg, card) = unsafe { (CreateSolidBrush(theme.bg), CreateSolidBrush(theme.card)) };
        State {
            opened,
            lang: current.language,
            theme,
            bg,
            card,
            fonts: RefCell::new(Fonts::default()),
            data: RefCell::new(Data { current: current.clone(), autostart, auto_update, city: current.city.clone(), results: Vec::new(), saved: None }),
        }
    }
}

fn run_value() -> &'static str {
    TASKBAR.run_value.unwrap_or(TASKBAR.name)
}

/// Opens the settings window (modal, owned by `owner`) on `current`. Some(prefs) after Save (the
/// caller stores them); None on Cancel, or when a settings window is already open (that one is
/// brought to the front). Start with Windows and the update check are applied here on Save.
pub fn show(owner: HWND, current: &PrayerPrefs, opened: Opened) -> Option<PrayerPrefs> {
    if OPEN.swap(true, Ordering::SeqCst) {
        unsafe {
            if let Ok(open) = FindWindowW(CLASS, PCWSTR::null()) {
                let _ = ShowWindow(open, SW_RESTORE);
                let _ = SetForegroundWindow(open);
            }
        }
        return None;
    }
    struct Closed;
    impl Drop for Closed {
        fn drop(&mut self) {
            OPEN.store(false, Ordering::SeqCst);
        }
    }
    let _closed = Closed;
    register_class();
    let autostart = ui::autostart_enabled(run_value());
    let auto_update = reg_get_dword(TASKBAR.settings_key, AUTO_UPDATE_VALUE).unwrap_or(0) != 0;
    let state = State::new(current, autostart, auto_update, opened);
    let template = template(true, current.language);
    unsafe {
        DialogBoxIndirectParamW(
            GetModuleHandleW(None).ok().map(Into::into),
            template.as_ptr().cast(),
            Some(owner),
            Some(dialog_proc),
            LPARAM((&raw const state) as isize),
        );
    }
    let choice = state.data.borrow_mut().saved.take()?;
    if choice.autostart != autostart {
        ui::set_autostart(run_value(), choice.autostart);
    }
    if choice.auto_update != auto_update
        && let Some(k) = create(HKCU, TASKBAR.settings_key)
    {
        k.set_dword(AUTO_UPDATE_VALUE, choice.auto_update as u32);
    }
    Some(choice.prefs)
}

/// The window class: a dialog (DefDlgProc, DLGWINDOWEXTRA) with its own name and the app icon.
fn register_class() {
    unsafe extern "system" fn class_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        unsafe { DefDlgProcW(hwnd, msg, wp, lp) }
    }
    static DONE: std::sync::Once = std::sync::Once::new();
    DONE.call_once(|| unsafe {
        let hinst = GetModuleHandleW(None).unwrap_or_default();
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(class_proc),
            cbWndExtra: DLGWINDOWEXTRA as i32,
            hInstance: hinst.into(),
            hIcon: LoadIconW(Some(hinst.into()), PCWSTR(1 as _)).unwrap_or_default(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            lpszClassName: CLASS,
            ..Default::default()
        };
        RegisterClassExW(&wc);
    });
}

fn send(hwnd: HWND, id: u16, msg: u32, wp: usize, lp: isize) -> isize {
    unsafe { SendDlgItemMessageW(hwnd, id.into(), msg, WPARAM(wp), LPARAM(lp)).0 }
}

fn add_string(hwnd: HWND, id: u16, msg: u32, text: &str) {
    let w = wide(text);
    send(hwnd, id, msg, 0, w.as_ptr() as isize);
}

fn set_text(hwnd: HWND, id: u16, text: &str) {
    let w = wide(text);
    let _ = unsafe { SetDlgItemTextW(hwnd, id.into(), PCWSTR(w.as_ptr())) };
}

fn text_of(hwnd: HWND, id: u16) -> String {
    let mut buf = [0u16; 256];
    let n = unsafe { GetDlgItemTextW(hwnd, id.into(), &mut buf) } as usize;
    String::from_utf16_lossy(&buf[..n.min(buf.len())])
}

fn checked(hwnd: HWND, id: u16) -> bool {
    unsafe { IsDlgButtonChecked(hwnd, id.into()) == BST_CHECKED.0 }
}

fn check(hwnd: HWND, id: u16, on: bool) {
    let _ = unsafe { CheckDlgButton(hwnd, id.into(), if on { BST_CHECKED } else { BST_UNCHECKED }) };
}

fn is_check(id: u16) -> bool {
    (FIRST_NOTIFY..FIRST_NOTIFY + 6).contains(&id) || matches!(id, CLOCK24 | AUTOSTART | AUTO_UPDATE)
}

/// Fills the controls from the state (WM_INITDIALOG).
fn init(hwnd: HWND, s: &State) {
    let (current, autostart, auto_update, city) = {
        let d = s.data.borrow();
        (d.current.clone(), d.autostart, d.auto_update, d.city.clone())
    };
    let lang = s.lang;
    // Entry 0 is "Automatic (…)" (its text set by show_city), then every method.
    add_string(hwnd, METHOD, CB_ADDSTRING, &lang.tr("Automatic"));
    for m in CalcMethod::ALL {
        add_string(hwnd, METHOD, CB_ADDSTRING, &method_label(lang, m));
    }
    let method = current.method.and_then(|m| CalcMethod::ALL.iter().position(|x| *x == m)).map_or(0, |i| i + 1);
    send(hwnd, METHOD, CB_SETCURSEL, method, 0);
    show_city(hwnd, lang, city.as_ref());
    for label in ASR_CHOICES {
        add_string(hwnd, ASR, CB_ADDSTRING, &lang.tr(label));
    }
    let asr = match current.asr {
        None => 0,
        Some(AsrMethod::Standard) => 1,
        Some(AsrMethod::Hanafi) => 2,
    };
    send(hwnd, ASR, CB_SETCURSEL, asr, 0);
    for label in LANGUAGES {
        add_string(hwnd, LANGUAGE, CB_ADDSTRING, label);
    }
    send(hwnd, LANGUAGE, CB_SETCURSEL, (current.language == Lang::Ar) as usize, 0);
    for (i, on) in current.notify.iter().enumerate() {
        check(hwnd, FIRST_NOTIFY + i as u16, *on);
    }
    check(hwnd, CLOCK24, current.clock24);
    check(hwnd, AUTOSTART, autostart);
    check(hwnd, AUTO_UPDATE, auto_update);
    let cue = wide(&lang.tr("Search for a city"));
    send(hwnd, CITY_EDIT, EM_SETCUEBANNER, 1, cue.as_ptr() as isize);
}

/// The chosen city's label and the method list's "Automatic (…)" entry for its country.
fn show_city(hwnd: HWND, lang: Lang, city: Option<&SavedCity>) {
    let (now, auto) = match city {
        Some(c) => (city_label(&c.name, &c.country), auto_label(lang, &c.country)),
        None => (lang.tr("No city chosen"), lang.tr("Automatic")),
    };
    set_text(hwnd, CITY_NOW, &now);
    let sel = send(hwnd, METHOD, CB_GETCURSEL, 0, 0);
    send(hwnd, METHOD, CB_DELETESTRING, 0, 0);
    let w = wide(&auto);
    send(hwnd, METHOD, CB_INSERTSTRING, 0, w.as_ptr() as isize);
    send(hwnd, METHOD, CB_SETCURSEL, sel.max(0) as usize, 0);
}

/// The search box changed: lists the matching cities.
fn search(hwnd: HWND, s: &State) {
    let results = cities::search(&text_of(hwnd, CITY_EDIT), MAX_RESULTS);
    let labels: Vec<String> = results.iter().map(|c| result_label(s.lang, c)).collect();
    s.data.borrow_mut().results = results;
    send(hwnd, CITY_LIST, LB_RESETCONTENT, 0, 0);
    for label in labels {
        add_string(hwnd, CITY_LIST, LB_ADDSTRING, &label);
    }
}

/// A city was picked in the list.
fn pick(hwnd: HWND, s: &State) {
    let i = send(hwnd, CITY_LIST, LB_GETCURSEL, 0, 0);
    let city = {
        let mut d = s.data.borrow_mut();
        let Some(c) = usize::try_from(i).ok().and_then(|i| d.results.get(i).copied()) else { return };
        d.city = Some(SavedCity { name: c.name.to_string(), country: c.country.to_string(), lat: c.lat, lon: c.lon });
        d.city.clone()
    };
    show_city(hwnd, s.lang, city.as_ref());
}

/// What the controls say now.
fn collect(hwnd: HWND, city: Option<SavedCity>) -> Choice {
    let sel = |id| usize::try_from(send(hwnd, id, CB_GETCURSEL, 0, 0)).unwrap_or(0);
    let method = sel(METHOD).checked_sub(1).and_then(|i| CalcMethod::ALL.get(i).copied());
    let asr = match sel(ASR) {
        1 => Some(AsrMethod::Standard),
        2 => Some(AsrMethod::Hanafi),
        _ => None,
    };
    let prefs = PrayerPrefs {
        city,
        method,
        asr,
        notify: std::array::from_fn(|i| checked(hwnd, FIRST_NOTIFY + i as u16)),
        clock24: checked(hwnd, CLOCK24),
        language: if sel(LANGUAGE) == 1 { Lang::Ar } else { Lang::En },
    };
    Choice { prefs, autostart: checked(hwnd, AUTOSTART), auto_update: checked(hwnd, AUTO_UPDATE) }
}

/// Frame drawn around a borderless control (client coordinates of the dialog).
fn frame_of(hwnd: HWND, ctl: HWND, scale: f32) -> RECT {
    let mut r = RECT::default();
    unsafe {
        let _ = GetWindowRect(ctl, &mut r);
        let mut points = [POINT { x: r.left, y: r.top }, POINT { x: r.right, y: r.bottom }];
        MapWindowPoints(None, Some(hwnd), &mut points);
        r = RECT { left: points[0].x, top: points[0].y, right: points[1].x, bottom: points[1].y };
        let _ = InflateRect(&mut r, (5.0 * scale).round() as i32, (3.0 * scale).round() as i32);
    }
    r
}

impl State {
    fn paint_background(&self, hwnd: HWND, dc: HDC, scale: f32) -> bool {
        let mut area = RECT::default();
        let _ = unsafe { GetClientRect(hwnd, &mut area) };
        let Some(mut buffer) = Buffer::new(area.right, area.bottom) else { return false };
        buffer.clear(self.theme.bg);
        let focus = unsafe { GetFocus() };
        for id in [CITY_EDIT, CITY_LIST] {
            let Ok(ctl) = (unsafe { GetDlgItem(Some(hwnd), id.into()) }) else { continue };
            let r = frame_of(hwnd, ctl, scale);
            let stroke = if ctl == focus && id == CITY_EDIT { self.theme.accent } else { self.theme.stroke };
            buffer.card(r.left as f32, r.top as f32, (r.right - r.left) as f32, (r.bottom - r.top) as f32, 5.0 * scale, self.theme.card, stroke);
        }
        buffer.blit(dc);
        true
    }

    /// Checkboxes (custom draw) and Save / Cancel (owner draw), in the app's colours.
    fn paint_button(&self, hwnd: HWND, id: u16, dc: HDC, area: RECT, focused: bool, hot: bool) -> bool {
        let scale = (unsafe { GetDpiForWindow(hwnd) }).max(96) as f32 / 96.0;
        let px = |n: f32| (n * scale).round() as i32;
        let (width, height) = (area.right, area.bottom);
        let Some(mut buffer) = Buffer::new(width, height) else { return false };
        let t = self.theme;
        buffer.clear(t.bg);
        // Right to left (Arabic) the control's DC is mirrored: the picture is laid out right to
        // left here and shown unmirrored, so its text is not flipped.
        let rtl = unsafe { GetLayout(dc) } & LAYOUT_RTL.0 != 0;
        if is_check(id) {
            let on = checked(hwnd, id);
            let side = px(16.0) as f32;
            let top = ((height as f32 - side) / 2.0).round();
            let inset = px(2.0) as f32;
            let [ring, box_x, label_x] = check_layout(rtl, width, side, inset, px(25.0));
            if focused {
                buffer.card(ring, top - inset, side + 2.0 * inset, side + 2.0 * inset, 6.0 * scale, t.bg, t.accent);
            }
            if on {
                buffer.rrect(box_x, top, side, side, 4.0 * scale, t.accent, 1.0);
                // Short borrows of the fonts: only GDI calls while they are held (no messages).
                let Ok(mut fonts) = self.fonts.try_borrow_mut() else { return false };
                let icon = fonts.get(px(11.0), 400, gui::Face::Icons);
                buffer.text("\u{E73E}", icon, t.on_accent, rect(box_x as i32, top as i32, side as i32, side as i32), DT_CENTER | DT_VCENTER | DT_SINGLELINE);
            } else {
                let fill = if hot { t.card_hover } else { t.card };
                buffer.card(box_x, top, side, side, 4.0 * scale, fill, t.faint);
            }
            // The dialog's own font (scaled by Windows with the DPI).
            let font = HFONT(unsafe { SendMessageW(hwnd, WM_GETFONT, None, None) }.0 as *mut _);
            let label = text_of(hwnd, id);
            let align = if rtl { DT_RIGHT | DT_RTLREADING } else { DT_LEFT };
            let area = rect(label_x as i32, 0, width - px(25.0), height);
            buffer.text(&label, font, t.text, area, align | DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS | DT_NOPREFIX);
        } else {
            let face = if focused {
                buffer.card(0.0, 0.0, width as f32, height as f32, 6.0 * scale, t.bg, t.accent);
                let inset = px(3.0);
                rect(inset, inset, width - 2 * inset, height - 2 * inset)
            } else {
                area
            };
            let label = text_of(hwnd, id); // "Save" / "Cancel" in the window's language
            let Ok(mut fonts) = self.fonts.try_borrow_mut() else { return false };
            gui::button(&mut buffer, &mut fonts, &t, scale, face, &label, id == SAVE, u8::from(hot) as f32, true);
        }
        buffer.blit_unmirrored(dc);
        true
    }
}

unsafe extern "system" fn dialog_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> isize {
    unsafe {
        if msg == WM_INITDIALOG {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, lp.0);
        }
        // Shared, never mutably borrowed as a whole: the handlers below re-enter this procedure
        // (see State).
        let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const State;
        let Some(s) = ptr.as_ref() else { return 0 };
        let scale = GetDpiForWindow(hwnd).max(96) as f32 / 96.0;
        let id = wp.0 as u16;
        let code = ((wp.0 >> 16) & 0xFFFF) as u32;
        match msg {
            WM_INITDIALOG => {
                gui::style_frame(hwnd, &s.theme);
                ui::set_menu_theme(hwnd, s.theme.dark);
                let dark = s.theme.dark;
                for id in [CITY_EDIT, METHOD, ASR, LANGUAGE] {
                    if let Ok(ctl) = GetDlgItem(Some(hwnd), id.into()) {
                        let _ = SetWindowTheme(ctl, if dark { w!("DarkMode_CFD") } else { w!("CFD") }, PCWSTR::null());
                    }
                }
                if let Ok(list) = GetDlgItem(Some(hwnd), CITY_LIST.into()) {
                    let _ = SetWindowTheme(list, if dark { w!("DarkMode_Explorer") } else { w!("Explorer") }, PCWSTR::null());
                }
                init(hwnd, s);
                SendMessageW(hwnd, DM_SETDEFID, Some(WPARAM(SAVE.into())), None);
                match s.opened {
                    Opened::ByUser => {
                        let _ = SetForegroundWindow(hwnd);
                    }
                    Opened::Automatically => {
                        // Shown now, so the dialog manager does not show (and activate) it later;
                        // FALSE below keeps it from setting the focus, which would activate it.
                        // The keyboard focus goes to the search box once the user clicks it.
                        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                        let flash = FLASHWINFO {
                            cbSize: size_of::<FLASHWINFO>() as u32,
                            hwnd,
                            dwFlags: FLASHW_TRAY | FLASHW_TIMERNOFG,
                            uCount: 3,
                            dwTimeout: 0,
                        };
                        let _ = FlashWindowEx(&flash);
                        return 0;
                    }
                    #[cfg(test)]
                    Opened::Hidden => return 0,
                }
            }
            WM_DPICHANGED => {
                if let Ok(mut fonts) = s.fonts.try_borrow_mut() {
                    fonts.clear();
                }
                return 0; // Windows scales the dialog and its controls.
            }
            WM_ERASEBKGND => return s.paint_background(hwnd, HDC(wp.0 as *mut _), scale) as isize,
            WM_NOTIFY => {
                let Some(header) = (lp.0 as *const NMHDR).as_ref() else { return 0 };
                if header.code == NM_CUSTOMDRAW && is_check(header.idFrom as u16) {
                    let draw = &*(lp.0 as *const NMCUSTOMDRAW);
                    if draw.dwDrawStage == CDDS_PREPAINT
                        && s.paint_button(
                            hwnd,
                            header.idFrom as u16,
                            draw.hdc,
                            draw.rc,
                            draw.uItemState.0 & CDIS_FOCUS.0 != 0,
                            draw.uItemState.0 & CDIS_HOT.0 != 0,
                        )
                    {
                        SetWindowLongPtrW(hwnd, WINDOW_LONG_PTR_INDEX(0), CDRF_SKIPDEFAULT as isize);
                        return 1;
                    }
                }
                return 0;
            }
            WM_DRAWITEM => {
                let Some(draw) = (lp.0 as *const DRAWITEMSTRUCT).as_ref() else { return 0 };
                return s.paint_button(
                    hwnd,
                    draw.CtlID as u16,
                    draw.hDC,
                    draw.rcItem,
                    draw.itemState.0 & ODS_FOCUS.0 != 0,
                    draw.itemState.0 & (ODS_HOTLIGHT.0 | ODS_SELECTED.0) != 0,
                ) as isize;
            }
            WM_CTLCOLORDLG | WM_CTLCOLORSTATIC | WM_CTLCOLORBTN | WM_CTLCOLOREDIT | WM_CTLCOLORLISTBOX => return ctl_color(s, msg, wp, lp),
            WM_COMMAND if id == CITY_EDIT && matches!(code, EN_SETFOCUS | EN_KILLFOCUS) => {
                let r = frame_of(hwnd, HWND(lp.0 as *mut _), scale);
                let _ = InvalidateRect(Some(hwnd), Some(&r), true);
            }
            WM_COMMAND if id == CITY_EDIT && code == EN_CHANGE => search(hwnd, s),
            WM_COMMAND if id == CITY_LIST && code == LBN_SELCHANGE => pick(hwnd, s),
            WM_COMMAND if id == SAVE => {
                let city = s.data.borrow().city.clone();
                if city.is_none() {
                    set_text(hwnd, CITY_NOW, &s.lang.tr("Choose your city in the list first"));
                    if let Ok(edit) = GetDlgItem(Some(hwnd), CITY_EDIT.into()) {
                        SendMessageW(hwnd, WM_NEXTDLGCTL, Some(WPARAM(edit.0 as usize)), Some(LPARAM(1)));
                    }
                    return 1;
                }
                let choice = collect(hwnd, city);
                s.data.borrow_mut().saved = Some(choice);
                let _ = EndDialog(hwnd, SAVE as isize);
            }
            WM_CLOSE => {
                let _ = EndDialog(hwnd, 0);
            }
            WM_COMMAND if id == CANCEL => {
                let _ = EndDialog(hwnd, 0);
            }
            _ => return 0,
        }
    }
    1
}

/// WM_CTLCOLOR*: the app's colours. Uses only the read-only painting data, so it answers also
/// while another handler of this window is running (it is sent from inside SetDlgItemText etc.).
fn ctl_color(s: &State, msg: u32, wp: WPARAM, lp: LPARAM) -> isize {
    let ctl = unsafe { GetDlgCtrlID(HWND(lp.0 as *mut _)) } as u16;
    // The search box and the city list sit in their drawn frames; combo lists are card-coloured too.
    let on_card = matches!(msg, WM_CTLCOLOREDIT | WM_CTLCOLORLISTBOX);
    let (color, brush) = if on_card { (s.theme.card, s.card) } else { (s.theme.bg, s.bg) };
    let fg = if ctl == CITY_NOW { s.theme.dim } else { s.theme.text };
    let dc = HDC(wp.0 as *mut _);
    unsafe {
        SetTextColor(dc, fg);
        SetBkColor(dc, color);
    }
    brush.0 as isize
}

/// Left edges of a checkbox's focus ring, box and label in a control `width` wide: the box on the
/// left, or (right to left) on the right with the label right-aligned before it.
fn check_layout(rtl: bool, width: i32, side: f32, inset: f32, label: i32) -> [f32; 3] {
    if rtl {
        let ring = width as f32 - side - 2.0 * inset;
        [ring, ring + inset, 0.0]
    } else {
        [0.0, inset, label as f32]
    }
}

// Win32 standard dialog template. Coordinates are dialog units scaled by Windows for the font/DPI.
const BUTTON: u16 = 0x80;
const EDIT: u16 = 0x81;
const STATIC: u16 = 0x82;
const LISTBOX: u16 = 0x83;
const COMBOBOX: u16 = 0x85;
const SS_RIGHT: u32 = 0x2;
const SS_NOPREFIX: u32 = 0x80;
const SS_ENDELLIPSIS: u32 = 0x4000;
const WIDTH: u16 = 260;
const HEIGHT: u16 = 278;

/// The dialog template in `lang`; `own_class` names the window class (false: the system dialog
/// class, for tests that create it without registering it). Arabic: mirrored (right to left), the
/// controls read right to left.
fn template(own_class: bool, lang: Lang) -> Vec<u32> {
    let style = (WS_POPUP | WS_CAPTION | WS_SYSMENU).0 | (DS_CENTER | DS_MODALFRAME | DS_SETFONT) as u32;
    let rtl = lang.rtl();
    // A taskbar button of its own: its owner, the main window, is hidden.
    let ex = WS_EX_APPWINDOW.0 | if rtl { WS_EX_LAYOUTRTL.0 } else { 0 };
    // The dialog manager does not pass the mirroring on to the controls: each gets it itself.
    let item_ex = if rtl { WS_EX_LAYOUTRTL.0 | WS_EX_RTLREADING.0 } else { 0 };
    let mut data = vec![style as u16, (style >> 16) as u16, ex as u16, (ex >> 16) as u16, 0, 0, 0, WIDTH, HEIGHT, 0];
    if own_class {
        data.extend("PrayerBar.Settings".encode_utf16().chain([0]));
    } else {
        data.push(0);
    }
    data.extend(lang.tr("PrayerBar settings").encode_utf16().chain([0, 9]));
    data.extend("Segoe UI".encode_utf16().chain([0]));
    let mut count = 0;
    let mut item = |class, id, style: u32, [x, y, w, h]: [u16; 4], text: &str| {
        if data.len() % 2 != 0 {
            data.push(0);
        }
        let style = style | (WS_CHILD | WS_VISIBLE).0;
        data.extend([style as u16, (style >> 16) as u16, item_ex as u16, (item_ex >> 16) as u16, x, y, w, h, id, 0xFFFF, class]);
        data.extend(text.encode_utf16().chain([0, 0]));
        count += 1;
    };
    let tab = WS_TABSTOP.0;
    let check = tab | BS_AUTOCHECKBOX as u32;
    let combo = tab | WS_VSCROLL.0 | CBS_DROPDOWNLIST as u32;
    let owner = tab | BS_OWNERDRAW as u32;
    item(STATIC, LABEL, 0, [12, 8, 60, 10], &lang.tr("City"));
    item(STATIC, CITY_NOW, SS_RIGHT | SS_ENDELLIPSIS | SS_NOPREFIX, [72, 8, 176, 10], "");
    item(EDIT, CITY_EDIT, tab | ES_AUTOHSCROLL as u32, [16, 23, 228, 10], "");
    item(LISTBOX, CITY_LIST, tab | WS_VSCROLL.0 | (LBS_NOTIFY | LBS_NOINTEGRALHEIGHT) as u32, [16, 42, 228, 54], "");
    item(STATIC, LABEL, 0, [12, 108, 96, 10], &lang.tr("Calculation method"));
    item(COMBOBOX, METHOD, combo, [110, 106, 138, 160], "");
    item(STATIC, LABEL, 0, [12, 126, 96, 10], &lang.tr("Asr"));
    item(COMBOBOX, ASR, combo, [110, 124, 138, 60], "");
    item(STATIC, LABEL, 0, [12, 144, 96, 10], &lang.tr("Language"));
    item(COMBOBOX, LANGUAGE, combo, [110, 142, 138, 50], "");
    item(STATIC, LABEL, 0, [12, 164, 236, 10], &lang.tr("Notifications"));
    for (i, slot) in Slot::ALL.into_iter().enumerate() {
        let (col, row) = (i as u16 % 3, i as u16 / 3);
        item(BUTTON, FIRST_NOTIFY + i as u16, check, [12 + col * 80, 176 + row * 14, 76, 12], lang.prayer(slot));
    }
    item(BUTTON, CLOCK24, check, [12, 208, 236, 12], &lang.tr("24-hour clock"));
    item(BUTTON, AUTOSTART, check, [12, 222, 236, 12], &lang.tr("Start with Windows"));
    item(BUTTON, AUTO_UPDATE, check, [12, 236, 236, 12], &lang.tr("Check for updates when PrayerBar starts"));
    item(BUTTON, SAVE, owner, [130, 256, 56, 16], &lang.tr("Save"));
    item(BUTTON, CANCEL, owner, [192, 256, 56, 16], &lang.tr("Cancel"));
    data[4] = count;
    if data.len() % 2 != 0 {
        data.push(0);
    }
    // The Win32 template pointer and each item must be aligned on a DWORD boundary.
    data.chunks_exact(2).map(|v| u32::from(v[0]) | (u32::from(v[1]) << 16)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::prayer::CalcMethod;

    #[test]
    fn method_label_all_variants_non_empty() {
        for m in CalcMethod::ALL {
            assert!(!method_label(Lang::En, m).trim().is_empty(), "{m:?}");
            assert!(!method_label(Lang::Ar, m).trim().is_empty(), "{m:?}");
            assert_ne!(method_label(Lang::Ar, m), m.label(), "{m:?} in Arabic");
        }
    }

    #[test]
    fn auto_label_uses_country() {
        let jo = auto_label(Lang::En, "JO");
        assert!(jo.starts_with("Automatic ("), "{jo}");
        assert!(jo.contains("Jordan"), "{jo}");
        assert!(auto_label(Lang::En, "AE").contains("Dubai"));
        assert!(auto_label(Lang::En, "").contains("Muslim World League"));
        let ar = auto_label(Lang::Ar, "JO");
        assert!(ar.starts_with("تلقائي ("), "{ar}");
        assert!(ar.contains("الأردن"), "{ar}");
    }

    fn amman() -> PrayerPrefs {
        PrayerPrefs {
            city: Some(SavedCity { name: "Amman".into(), country: "JO".into(), lat: 31.9539, lon: 35.9106 }),
            method: None,
            asr: Some(AsrMethod::Hanafi),
            notify: [true, false, true, false, true, true],
            clock24: false,
            language: Lang::Ar,
        }
    }

    /// The real native controls, created hidden (the template has no WS_VISIBLE) and without the
    /// window procedure, filled the way WM_INITDIALOG fills them: reading them back gives what
    /// went in; searching and picking a city changes the city and the automatic method's label.
    #[test]
    fn win32_controls_round_trip_the_prefs() {
        let template = template(false, Lang::En);
        unsafe {
            let hwnd = CreateDialogIndirectParamW(GetModuleHandleW(None).ok().map(Into::into), template.as_ptr().cast(), None, None, LPARAM(0)).unwrap();
            let tehran = PrayerPrefs { method: Some(CalcMethod::Tehran), asr: None, language: Lang::En, clock24: true, ..amman() };
            for (prefs, autostart, auto_update) in [(amman(), true, false), (tehran, false, true)] {
                let s = State::new(&prefs, autostart, auto_update, Opened::Hidden);
                for id in [METHOD, ASR, LANGUAGE] {
                    send(hwnd, id, CB_RESETCONTENT, 0, 0);
                }
                init(hwnd, &s);
                assert_eq!(send(hwnd, METHOD, CB_GETCOUNT, 0, 0), 1 + CalcMethod::ALL.len() as isize);
                assert_eq!(send(hwnd, ASR, CB_GETCOUNT, 0, 0), 3);
                assert_eq!(text_of(hwnd, CITY_NOW), "Amman, JO");
                assert_eq!(collect(hwnd, s.data.borrow().city.clone()), Choice { prefs: prefs.clone(), autostart, auto_update });

                set_text(hwnd, CITY_EDIT, "dubai");
                search(hwnd, &s);
                let i = s.data.borrow().results.iter().position(|c| c.name == "Dubai" && c.country == "AE").unwrap();
                send(hwnd, CITY_LIST, LB_SETCURSEL, i, 0);
                pick(hwnd, &s);
                assert_eq!(text_of(hwnd, CITY_NOW), "Dubai, AE");
                let mut label = [0u16; 128];
                let n = send(hwnd, METHOD, CB_GETLBTEXT, 0, label.as_mut_ptr() as isize) as usize;
                assert_eq!(String::from_utf16_lossy(&label[..n]), auto_label(s.lang, "AE"));
                let back = collect(hwnd, s.data.borrow().city.clone());
                assert_eq!(back.prefs.city.as_ref().map(|c| (c.name.as_str(), c.country.as_str())), Some(("Dubai", "AE")));
                assert_eq!(back.prefs.method, prefs.method, "the method choice stays as it was");
            }
            DestroyWindow(hwnd).unwrap();
        }
    }

    /// Through the real window procedure (created hidden, never activated): messages sent back
    /// into it while one of its handlers runs (WM_CTLCOLORSTATIC from SetDlgItemText, ...) still
    /// get the app's colours, even while the state is borrowed; typing, picking and Save work.
    #[test]
    fn win32_dialog_proc_reenters_and_saves() {
        let template = template(false, Lang::Ar);
        let state = State::new(&amman(), false, false, Opened::Hidden);
        unsafe {
            let hwnd = CreateDialogIndirectParamW(
                GetModuleHandleW(None).ok().map(Into::into),
                template.as_ptr().cast(),
                None,
                Some(dialog_proc),
                LPARAM((&raw const state) as isize),
            )
            .unwrap();
            assert!(!IsWindowVisible(hwnd).as_bool());
            assert_ne!(GetForegroundWindow(), hwnd);
            assert_eq!(text_of(hwnd, CITY_NOW), "Amman, JO");
            let label = GetDlgItem(Some(hwnd), CITY_NOW.into()).unwrap();
            let dc = GetDC(Some(hwnd));
            {
                let _held = state.data.borrow_mut();
                let _fonts = state.fonts.borrow_mut();
                let brush = SendMessageW(hwnd, WM_CTLCOLORSTATIC, Some(WPARAM(dc.0 as usize)), Some(LPARAM(label.0 as isize)));
                assert_eq!(brush.0, state.bg.0 as isize, "colours while a handler holds the state");
            }
            ReleaseDC(Some(hwnd), dc);
            set_text(hwnd, CITY_EDIT, "mecca"); // EN_CHANGE: search
            send(hwnd, CITY_LIST, LB_SETCURSEL, 0, 0);
            let list = GetDlgItem(Some(hwnd), CITY_LIST.into()).unwrap();
            SendMessageW(hwnd, WM_COMMAND, Some(WPARAM(((LBN_SELCHANGE as usize) << 16) | CITY_LIST as usize)), Some(LPARAM(list.0 as isize)));
            assert_eq!(text_of(hwnd, CITY_NOW), "Makkah, SA");
            SendMessageW(hwnd, WM_COMMAND, Some(WPARAM(SAVE as usize)), Some(LPARAM(0)));
            let saved = state.data.borrow_mut().saved.take().unwrap();
            assert_eq!(saved.prefs.city.map(|c| (c.name, c.country)), Some(("Makkah".to_string(), "SA".to_string())));
            assert_eq!(saved.prefs.asr, Some(AsrMethod::Hanafi));
            DestroyWindow(hwnd).unwrap();
        }
    }

    /// Arabic: the window is mirrored (right to left), its controls read right to left and carry
    /// the Arabic texts; English is left to right.
    #[test]
    fn win32_arabic_window_is_right_to_left() {
        for (lang, title, notify, save) in [(Lang::Ar, "إعدادات PrayerBar", "الفجر", "حفظ"), (Lang::En, "PrayerBar settings", "Fajr", "Save")] {
            let template = template(false, lang);
            unsafe {
                let hwnd = CreateDialogIndirectParamW(GetModuleHandleW(None).ok().map(Into::into), template.as_ptr().cast(), None, None, LPARAM(0)).unwrap();
                let ex = |h: HWND| GetWindowLongW(h, GWL_EXSTYLE) as u32;
                let rtl = lang == Lang::Ar;
                assert_eq!(ex(hwnd) & WS_EX_LAYOUTRTL.0 != 0, rtl, "{lang:?}: window layout");
                for id in [CITY_NOW, CITY_LIST, METHOD, ASR, LANGUAGE, FIRST_NOTIFY, SAVE] {
                    let ctl = ex(GetDlgItem(Some(hwnd), id.into()).unwrap());
                    assert_eq!(ctl & WS_EX_LAYOUTRTL.0 != 0, rtl, "{lang:?}: control {id} mirrored");
                    assert_eq!(ctl & WS_EX_RTLREADING.0 != 0, rtl, "{lang:?}: control {id} reads right to left");
                }
                // An edit control turns mirroring into right alignment (and a left scroll bar).
                let edit = ex(GetDlgItem(Some(hwnd), CITY_EDIT.into()).unwrap());
                assert_eq!(edit & WS_EX_RIGHT.0 != 0, rtl, "{lang:?}: search box right-aligned");
                let mut buf = [0u16; 64];
                let n = GetWindowTextW(hwnd, &mut buf) as usize;
                assert_eq!(String::from_utf16_lossy(&buf[..n]), title);
                assert_eq!(text_of(hwnd, FIRST_NOTIFY), notify);
                assert_eq!(text_of(hwnd, SAVE), save);
                // Mirrored: the method list (logical right half) is on the left, the "City" label
                // (logical left) on the right.
                let (mut wr, mut mr) = (RECT::default(), RECT::default());
                GetWindowRect(hwnd, &mut wr).unwrap();
                GetWindowRect(GetDlgItem(Some(hwnd), METHOD.into()).unwrap(), &mut mr).unwrap();
                let left_gap = mr.left - wr.left;
                let right_gap = wr.right - mr.right;
                assert_eq!(left_gap < right_gap, rtl, "{lang:?}: method list gaps {left_gap} / {right_gap}");
                DestroyWindow(hwnd).unwrap();
            }
        }
    }

    #[test]
    fn checkbox_layout_mirrors() {
        // Left to right: ring at 0, box inset, label after the box.
        assert_eq!(check_layout(false, 200, 16.0, 2.0, 25), [0.0, 2.0, 25.0]);
        // Right to left: the box hugs the right edge, the label (right-aligned) runs from 0.
        let [ring, box_x, label] = check_layout(true, 200, 16.0, 2.0, 25);
        assert_eq!((ring, box_x, label), (180.0, 182.0, 0.0));
        assert_eq!(box_x + 16.0 + 2.0, 200.0);
    }
}
