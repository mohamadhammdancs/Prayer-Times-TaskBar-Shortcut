//! Win32 / GDI helpers (fonts, colours, autostart, menus).
use std::ffi::c_void;

use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::{
    ANTIALIASED_QUALITY, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CLIP_DEFAULT_PRECIS, CreateBitmap, CreateCompatibleDC, CreateDIBSection, CreateFontW,
    DEFAULT_CHARSET, DIB_RGB_COLORS, DT_CENTER, DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER, DeleteDC, DeleteObject, DrawTextW, GetTextExtentPoint32W, HDC, HFONT,
    HGDIOBJ, OUT_DEFAULT_PRECIS, SelectObject, SetBkMode, SetTextColor, TRANSPARENT,
};
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
use windows::Win32::UI::WindowsAndMessaging::{CreateIconIndirect, HICON, ICONINFO};
use windows::core::{HSTRING, PCWSTR};

use crate::util;

/// Windows "apps / taskbar use light theme" setting.
pub fn light_theme(value: &str) -> bool {
    let mut v: u32 = 0;
    let mut size = 4u32;
    let r = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            &HSTRING::from("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
            &HSTRING::from(value),
            RRF_RT_REG_DWORD,
            None,
            Some(&mut v as *mut u32 as *mut c_void),
            Some(&mut size),
        )
    };
    r.is_ok() && v != 0
}

pub fn taskbar_is_light() -> bool {
    light_theme("SystemUsesLightTheme")
}

pub fn apps_are_light() -> bool {
    light_theme("AppsUseLightTheme")
}

pub const fn rgb(r: u8, g: u8, b: u8) -> COLORREF {
    COLORREF(r as u32 | (g as u32) << 8 | (b as u32) << 16)
}

pub fn split(c: COLORREF) -> (u8, u8, u8) {
    (c.0 as u8, (c.0 >> 8) as u8, (c.0 >> 16) as u8)
}

pub fn font(height: i32, weight: i32, face: &str) -> HFONT {
    unsafe {
        CreateFontW(-height, 0, 0, 0, weight, 0, 0, 0, DEFAULT_CHARSET, OUT_DEFAULT_PRECIS, CLIP_DEFAULT_PRECIS, ANTIALIASED_QUALITY, 0, &HSTRING::from(face))
    }
}

pub fn text_width(dc: HDC, text: &str) -> i32 {
    let w: Vec<u16> = text.encode_utf16().collect();
    let mut sz = SIZE::default();
    unsafe {
        let _ = GetTextExtentPoint32W(dc, &w, &mut sz);
    }
    sz.cx
}

/// Draws `text` with DrawTextW into `rc`.
pub fn draw_text(dc: HDC, text: &str, rc: &mut RECT, flags: windows::Win32::Graphics::Gdi::DRAW_TEXT_FORMAT) {
    let mut w: Vec<u16> = text.encode_utf16().collect();
    unsafe {
        DrawTextW(dc, &mut w, rc, flags | DT_NOPREFIX);
    }
}

/// Renders a square tray icon: the level number (or `?`) in `color`, with a thin level bar below.
/// GDI text has no alpha, so it is drawn white-on-black and the luminance becomes the alpha.
pub fn number_icon(text: &str, color: COLORREF, level: i32, size: i32, light: bool) -> Option<HICON> {
    unsafe {
        let dc = CreateCompatibleDC(None);
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: size,
                biHeight: -size, // top-down
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits: *mut c_void = std::ptr::null_mut();
        let Ok(bmp) = CreateDIBSection(Some(dc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0) else {
            let _ = DeleteDC(dc);
            return None;
        };
        let old = SelectObject(dc, HGDIOBJ(bmp.0));
        let px = std::slice::from_raw_parts_mut(bits as *mut u32, (size * size) as usize);
        px.fill(0);

        // Leave room for the level bar at the bottom.
        let bar_h = (size / 8).max(2);
        let text_h = size - bar_h - 1;
        let mut height = text_h + size / 6;
        let mut f = font(height, 700, "Segoe UI");
        let mut prev = SelectObject(dc, HGDIOBJ(f.0));
        while height > 6 && text_width(dc, text) > size {
            SelectObject(dc, prev);
            let _ = DeleteObject(HGDIOBJ(f.0));
            height -= 1;
            f = font(height, 700, "Segoe UI");
            prev = SelectObject(dc, HGDIOBJ(f.0));
        }
        SetBkMode(dc, TRANSPARENT);
        SetTextColor(dc, rgb(255, 255, 255));
        let mut rc = RECT { left: -2, top: -1, right: size + 2, bottom: text_h };
        draw_text(dc, text, &mut rc, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
        SelectObject(dc, prev);
        let _ = DeleteObject(HGDIOBJ(f.0));

        let (r, g, b) = split(color);
        for p in px.iter_mut() {
            let a = (*p & 0xFF).max((*p >> 8) & 0xFF).max((*p >> 16) & 0xFF);
            *p = premul(r, g, b, a as u8);
        }
        // Level bar: faint track plus a filled part.
        if level >= 0 {
            let track = if light { (0u8, 0u8, 0u8, 70u8) } else { (255, 255, 255, 70) };
            let fill_w = ((size - 2) * level.clamp(0, 100) + 50) / 100;
            for y in size - bar_h..size {
                for x in 1..size - 1 {
                    px[(y * size + x) as usize] = if x - 1 < fill_w.max(1) { premul(r, g, b, 255) } else { premul(track.0, track.1, track.2, track.3) };
                }
            }
        }
        SelectObject(dc, old);
        let _ = DeleteDC(dc);

        let mask = CreateBitmap(size, size, 1, 1, None);
        let info = ICONINFO { fIcon: true.into(), hbmColor: bmp, hbmMask: mask, ..Default::default() };
        let icon = CreateIconIndirect(&info).ok();
        let _ = DeleteObject(HGDIOBJ(bmp.0));
        let _ = DeleteObject(HGDIOBJ(mask.0));
        icon
    }
}

fn premul(r: u8, g: u8, b: u8, a: u8) -> u32 {
    let m = |c: u8| (c as u32 * a as u32 / 255) & 0xFF;
    (a as u32) << 24 | m(r) << 16 | m(g) << 8 | m(b)
}

// ---- dark / light menus and tooltips --------------------------------------------------------

type SetPreferredAppMode = unsafe extern "system" fn(i32) -> i32;
type FlushMenuThemes = unsafe extern "system" fn();
type AllowDarkModeForWindow = unsafe extern "system" fn(HWND, i32) -> i32;

struct UxTheme {
    set_mode: Option<SetPreferredAppMode>,
    flush: Option<FlushMenuThemes>,
    allow_window: Option<AllowDarkModeForWindow>,
}

/// uxtheme.dll's unnamed exports (ordinals 133, 135, 136) that Explorer itself uses for dark
/// context menus (Windows 10 1903 and later). Missing ones are simply skipped.
fn uxtheme() -> &'static UxTheme {
    static UX: std::sync::OnceLock<UxTheme> = std::sync::OnceLock::new();
    UX.get_or_init(|| unsafe {
        use windows::Win32::System::LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW};
        let Ok(m) = LoadLibraryExW(windows::core::w!("uxtheme.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32) else {
            return UxTheme { set_mode: None, flush: None, allow_window: None };
        };
        let ord = |n: usize| GetProcAddress(m, windows::core::PCSTR(n as *const u8));
        UxTheme {
            allow_window: ord(133).map(|f| std::mem::transmute::<_, AllowDarkModeForWindow>(f)),
            set_mode: ord(135).map(|f| std::mem::transmute::<_, SetPreferredAppMode>(f)),
            flush: ord(136).map(|f| std::mem::transmute::<_, FlushMenuThemes>(f)),
        }
    })
}

/// Makes the process's popup menus dark or light (to match the taskbar they open from).
pub fn set_menu_theme(owner: HWND, dark: bool) {
    let ux = uxtheme();
    unsafe {
        if let Some(f) = ux.allow_window {
            f(owner, dark as i32);
        }
        if let Some(f) = ux.set_mode {
            f(if dark { 2 } else { 3 }); // ForceDark / ForceLight
        }
        if let Some(f) = ux.flush {
            f();
        }
    }
}

/// Dark or light tooltip (the "DarkMode_Explorer" theme class Explorer uses).
pub fn set_tooltip_theme(tip: HWND, dark: bool) {
    unsafe {
        let theme = if dark { windows::core::w!("DarkMode_Explorer") } else { windows::core::w!("Explorer") };
        let _ = windows::Win32::UI::Controls::SetWindowTheme(tip, theme, PCWSTR::null());
    }
}

// ---- autostart ---------------------------------------------------------------------------------

const RUN_KEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";

pub fn exe_path() -> String {
    let mut buf = [0u16; 1024];
    let n = unsafe { windows::Win32::System::LibraryLoader::GetModuleFileNameW(None, &mut buf) } as usize;
    String::from_utf16_lossy(&buf[..n])
}

pub fn autostart_enabled(name: &str) -> bool {
    util::reg_get_string(RUN_KEY, name).is_some_and(|v| v.to_lowercase().contains(&exe_path().to_lowercase()))
}

pub fn set_autostart(name: &str, on: bool) {
    if on {
        util::reg_set_string(RUN_KEY, name, &format!("\"{}\"", exe_path()));
    } else {
        util::reg_delete_value(RUN_KEY, name);
    }
}

pub fn wstr(s: &str) -> HSTRING {
    HSTRING::from(s)
}

pub fn pcw(h: &HSTRING) -> PCWSTR {
    PCWSTR(h.as_ptr())
}

/// Copies `s` into a fixed UTF-16 buffer (truncating), as NOTIFYICONDATAW wants.
pub fn fill_wide<const N: usize>(dst: &mut [u16; N], s: &str) {
    dst.fill(0);
    for (i, c) in s.encode_utf16().take(N - 1).enumerate() {
        dst[i] = c;
    }
}

// ---- menu icons --------------------------------------------------------------------------------

/// Segoe Fluent Icons code points used in the menus (one icon set, the one Windows 11 uses).
pub mod glyph {
    pub const HISTORY: char = '\u{E81C}';
    pub const SYNC: char = '\u{E895}';
    pub const SETTINGS: char = '\u{E713}';
    pub const MONITOR: char = '\u{E7F4}';
    pub const POWER: char = '\u{E7E8}';
    pub const DOWNLOAD: char = '\u{E896}';
    pub const EXIT: char = '\u{E8BB}';
    pub const INFO: char = '\u{E946}';
    pub const LANGUAGE: char = '\u{E774}';
    pub const VIEW: char = '\u{E890}';
    pub const LEFT: char = '\u{E76B}';
    pub const RIGHT: char = '\u{E76C}';
    pub const UP: char = '\u{E70E}';
    pub const DOWN: char = '\u{E70D}';
    pub const CHECK: char = '\u{E73E}';
    pub const COPY: char = '\u{E8C8}';
    pub const PICTURE: char = '\u{E91B}';
    pub const SHRINK: char = '\u{E73F}';
    pub const TRAY: char = '\u{E90E}';
    pub const SILENT: char = '\u{E74F}';
    pub const ADD: char = '\u{E710}';
    pub const FOLDER: char = '\u{E8B7}';
}

/// Whether Segoe Fluent Icons is installed (Windows 11); otherwise Segoe MDL2 Assets is used.
pub fn has_fluent_icons() -> bool {
    static HAS: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *HAS.get_or_init(|| unsafe {
        use windows::Win32::Graphics::Gdi::GetTextFaceW;
        let f = font(16, 400, "Segoe Fluent Icons");
        let dc = CreateCompatibleDC(None);
        let old = SelectObject(dc, HGDIOBJ(f.0));
        let mut face = [0u16; 64];
        GetTextFaceW(dc, Some(&mut face));
        SelectObject(dc, old);
        let _ = DeleteDC(dc);
        let _ = DeleteObject(HGDIOBJ(f.0));
        util::from_wide(&face).eq_ignore_ascii_case("Segoe Fluent Icons")
    })
}

pub fn icon_font_face() -> &'static str {
    if has_fluent_icons() { "Segoe Fluent Icons" } else { "Segoe MDL2 Assets" }
}

/// A glyph as a 32-bit premultiplied bitmap of `size` px for a menu item (white on dark menus,
/// black on light ones). The caller deletes it after the menu closed.
pub fn glyph_bitmap(g: char, size: i32, dark: bool) -> Option<windows::Win32::Graphics::Gdi::HBITMAP> {
    unsafe {
        let dc = CreateCompatibleDC(None);
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: size,
                biHeight: -size,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits: *mut c_void = std::ptr::null_mut();
        let bmp = CreateDIBSection(Some(dc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0).ok()?;
        let f = font(size, 400, icon_font_face());
        let old_b = SelectObject(dc, HGDIOBJ(bmp.0));
        let old_f = SelectObject(dc, HGDIOBJ(f.0));
        let px = std::slice::from_raw_parts_mut(bits as *mut u32, (size * size) as usize);
        px.fill(0);
        SetBkMode(dc, TRANSPARENT);
        SetTextColor(dc, rgb(255, 255, 255));
        let mut rc = RECT { left: 0, top: 0, right: size, bottom: size };
        draw_text(dc, &g.to_string(), &mut rc, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
        let _ = windows::Win32::Graphics::Gdi::GdiFlush();
        let (r, gg, b) = if dark { (255, 255, 255) } else { (0, 0, 0) };
        for p in px.iter_mut() {
            let a = (((*p & 0xFF) + ((*p >> 8) & 0xFF) + ((*p >> 16) & 0xFF)) / 3) as u8;
            *p = premul(r, gg, b, a);
        }
        SelectObject(dc, old_f);
        SelectObject(dc, old_b);
        let _ = DeleteObject(HGDIOBJ(f.0));
        let _ = DeleteDC(dc);
        Some(bmp)
    }
}

/// Icons of one popup menu and its submenus: set while building, deleted on drop (after
/// TrackPopupMenu returned).
pub struct MenuIcons {
    size: i32,
    dark: bool,
    bitmaps: Vec<windows::Win32::Graphics::Gdi::HBITMAP>,
    /// (menu, item, by position, glyph): the icons again, for ModernMenu.
    glyphs: Vec<(usize, u32, bool, char)>,
}

impl MenuIcons {
    pub fn new(owner: HWND, dark: bool) -> Self {
        use windows::Win32::UI::HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi};
        use windows::Win32::UI::WindowsAndMessaging::SM_CXSMICON;
        let dpi = unsafe { GetDpiForWindow(owner) }.max(96);
        let size = unsafe { GetSystemMetricsForDpi(SM_CXSMICON, dpi) }.max(16);
        MenuIcons { size, dark, bitmaps: Vec::new(), glyphs: Vec::new() }
    }

    /// Gives menu item `item` (a command id, or a position when `by_pos`) the icon `g`.
    pub fn set(&mut self, menu: windows::Win32::UI::WindowsAndMessaging::HMENU, item: u32, by_pos: bool, g: char) {
        self.glyphs.push((menu.0 as usize, item, by_pos, g));
        use windows::Win32::UI::WindowsAndMessaging::{MENUITEMINFOW, MIIM_BITMAP, SetMenuItemInfoW};
        let Some(bmp) = glyph_bitmap(g, self.size, self.dark) else { return };
        let mii = MENUITEMINFOW { cbSize: size_of::<MENUITEMINFOW>() as u32, fMask: MIIM_BITMAP, hbmpItem: bmp, ..Default::default() };
        unsafe {
            let _ = SetMenuItemInfoW(menu, item, by_pos, &mii);
        }
        self.bitmaps.push(bmp);
    }

    /// The icon given to the item at `pos` (command id `id`) of `menu`.
    fn glyph_of(&self, menu: windows::Win32::UI::WindowsAndMessaging::HMENU, pos: u32, id: u32) -> Option<char> {
        let m = menu.0 as usize;
        self.glyphs.iter().rev().find(|(mm, item, by_pos, _)| *mm == m && if *by_pos { *item == pos } else { *item == id && id != 0 }).map(|g| g.3)
    }

    /// A checked item shows its check mark instead of its icon (no overlap in the gutter).
    pub fn check_or_icon(menu: windows::Win32::UI::WindowsAndMessaging::HMENU) {
        use windows::Win32::UI::WindowsAndMessaging::{MENUINFO, MIM_STYLE, MNS_CHECKORBMP, SetMenuInfo};
        let mi = MENUINFO { cbSize: size_of::<MENUINFO>() as u32, fMask: MIM_STYLE, dwStyle: MNS_CHECKORBMP, ..Default::default() };
        unsafe {
            let _ = SetMenuInfo(menu, &mi);
        }
    }
}

impl Drop for MenuIcons {
    fn drop(&mut self) {
        for b in self.bitmaps.drain(..) {
            unsafe {
                let _ = DeleteObject(HGDIOBJ(b.0));
            }
        }
    }
}

// ---- Windows 11 style menus --------------------------------------------------------------------

/// What an owner-drawn menu item shows.
struct MenuItemData {
    menu: usize,
    text: String,
    glyph: Option<char>,
    popup: bool,
    separator: bool,
}

/// Colours, sizes and fonts of the open menu (one menu is open at a time).
struct MenuStyle {
    owner: HWND,
    items: std::collections::BTreeMap<usize, MenuItemData>,
    s: f32,
    font: HFONT,
    icons: HFONT,
    chevron: HFONT,
    bg: COLORREF,
    hover: COLORREF,
    text: COLORREF,
    disabled: COLORREF,
    line: COLORREF,
}

thread_local! {
    static MENU_STYLE: std::cell::RefCell<Option<MenuStyle>> = const { std::cell::RefCell::new(None) };
    static NEXT_MENU_ITEM: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// A popup menu (and its submenus) drawn like Windows 11's own context menus: taller rows,
/// Fluent icons, a rounded highlight, check marks in the icon column and a chevron for
/// submenus. Built over a normal menu, so keyboard use and submenus stay Windows' own. Keep it
/// until TrackPopupMenu returned; it frees its fonts and brush on drop.
pub struct ModernMenu {
    /// Rounds the corners of the menu windows (#32768) while this menu is open.
    hook: Option<windows::Win32::UI::WindowsAndMessaging::HHOOK>,
    brush: windows::Win32::Graphics::Gdi::HBRUSH,
}

impl ModernMenu {
    pub fn apply(menu: windows::Win32::UI::WindowsAndMessaging::HMENU, icons: &MenuIcons, owner: HWND, dark: bool) -> Self {
        use windows::Win32::Graphics::Gdi::{CLEARTYPE_QUALITY, CreateSolidBrush};
        use windows::Win32::UI::HiDpi::GetDpiForWindow;
        use windows::Win32::UI::WindowsAndMessaging::{MENUINFO, MIM_APPLYTOSUBMENUS, MIM_BACKGROUND, SetMenuInfo};
        let s = unsafe { GetDpiForWindow(owner) }.max(96) as f32 / 96.0;
        let px = |v: f32| (v * s).round() as i32;
        let face = crate::gui::text_face(false);
        let text_font = unsafe {
            CreateFontW(-px(12.0), 0, 0, 0, 400, 0, 0, 0, DEFAULT_CHARSET, OUT_DEFAULT_PRECIS, CLIP_DEFAULT_PRECIS, CLEARTYPE_QUALITY, 0, &HSTRING::from(face))
        };
        let (bg, hover, text, disabled, line) = if dark {
            (rgb(44, 44, 44), rgb(61, 61, 61), rgb(255, 255, 255), rgb(120, 120, 120), rgb(64, 64, 64))
        } else {
            (rgb(249, 249, 249), rgb(234, 234, 234), rgb(26, 26, 26), rgb(160, 160, 160), rgb(226, 226, 226))
        };
        let style = MenuStyle {
            owner,
            items: std::collections::BTreeMap::new(),
            s,
            font: text_font,
            icons: font(px(14.0), 400, icon_font_face()),
            chevron: font(px(8.0), 400, icon_font_face()),
            bg,
            hover,
            text,
            disabled,
            line,
        };
        MENU_STYLE.with(|m| {
            if let Some(old) = m.borrow_mut().replace(style) {
                free_style(old);
            }
        });
        let brush = unsafe { CreateSolidBrush(bg) };
        let mi = MENUINFO { cbSize: size_of::<MENUINFO>() as u32, fMask: MIM_BACKGROUND | MIM_APPLYTOSUBMENUS, hbrBack: brush, ..Default::default() };
        unsafe {
            let _ = SetMenuInfo(menu, &mi);
        }
        let hook = unsafe {
            windows::Win32::UI::WindowsAndMessaging::SetWindowsHookExW(
                windows::Win32::UI::WindowsAndMessaging::WH_CALLWNDPROC,
                Some(round_menu_windows),
                None,
                windows::Win32::System::Threading::GetCurrentThreadId(),
            )
            .ok()
        };
        Self::convert(menu, icons);
        ModernMenu { hook, brush }
    }

    fn convert(menu: windows::Win32::UI::WindowsAndMessaging::HMENU, icons: &MenuIcons) {
        use windows::Win32::UI::WindowsAndMessaging::*;
        let n = unsafe { GetMenuItemCount(Some(menu)) };
        for pos in 0..n.max(0) as u32 {
            let mut buf = [0u16; 512];
            let mut mii = MENUITEMINFOW {
                cbSize: size_of::<MENUITEMINFOW>() as u32,
                fMask: MIIM_FTYPE | MIIM_ID | MIIM_SUBMENU | MIIM_STRING,
                dwTypeData: windows::core::PWSTR(buf.as_mut_ptr()),
                cch: buf.len() as u32 - 1,
                ..Default::default()
            };
            if unsafe { GetMenuItemInfoW(menu, pos, true, &mut mii) }.is_err() {
                continue;
            }
            let separator = mii.fType.0 & MFT_SEPARATOR.0 != 0;
            let popup = !mii.hSubMenu.0.is_null();
            let text = util::from_wide(&buf[..(mii.cch as usize).min(buf.len())]);
            let glyph = icons.glyph_of(menu, pos, mii.wID);
            let id = NEXT_MENU_ITEM.with(|next| {
                let id = next.get().checked_add(1).expect("menu item IDs exhausted");
                next.set(id);
                id
            });
            let data = MenuItemData { menu: menu.0 as usize, text, glyph, popup, separator };
            MENU_STYLE.with(|m| {
                if let Some(style) = m.borrow_mut().as_mut() {
                    style.items.insert(id, data);
                }
            });
            let set = MENUITEMINFOW {
                cbSize: size_of::<MENUITEMINFOW>() as u32,
                fMask: MIIM_FTYPE | MIIM_DATA | MIIM_BITMAP,
                fType: MENU_ITEM_TYPE(mii.fType.0 | MFT_OWNERDRAW.0),
                dwItemData: id,
                hbmpItem: windows::Win32::Graphics::Gdi::HBITMAP::default(),
                ..Default::default()
            };
            unsafe {
                let _ = SetMenuItemInfoW(menu, pos, true, &set);
            }
            if popup {
                Self::convert(mii.hSubMenu, icons);
            }
        }
    }
}

/// WH_CALLWNDPROC hook: a menu window being created gets Windows 11's rounded corners.
unsafe extern "system" fn round_menu_windows(code: i32, wp: WPARAM, lp: LPARAM) -> windows::Win32::Foundation::LRESULT {
    use windows::Win32::UI::WindowsAndMessaging::{CWPSTRUCT, CallNextHookEx, GetClassNameW, HHOOK, WM_CREATE};
    unsafe {
        if code >= 0 {
            let m = &*(lp.0 as *const CWPSTRUCT);
            if m.message == WM_CREATE {
                let mut class = [0u16; 16];
                let n = GetClassNameW(m.hwnd, &mut class) as usize;
                if &class[..n] == "#32768".encode_utf16().collect::<Vec<u16>>().as_slice() {
                    let round: i32 = 2; // DWMWCP_ROUND
                    let _ = windows::Win32::Graphics::Dwm::DwmSetWindowAttribute(
                        m.hwnd,
                        windows::Win32::Graphics::Dwm::DWMWINDOWATTRIBUTE(33),
                        &round as *const i32 as *const c_void,
                        4,
                    );
                }
            }
        }
        CallNextHookEx(Some(HHOOK::default()), code, wp, lp)
    }
}

fn free_style(st: MenuStyle) {
    unsafe {
        for f in [st.font, st.icons, st.chevron] {
            let _ = DeleteObject(HGDIOBJ(f.0));
        }
    }
}

impl Drop for ModernMenu {
    fn drop(&mut self) {
        if let Some(h) = self.hook.take() {
            unsafe {
                let _ = windows::Win32::UI::WindowsAndMessaging::UnhookWindowsHookEx(h);
            }
        }
        MENU_STYLE.with(|m| {
            if let Some(st) = m.borrow_mut().take() {
                free_style(st);
            }
        });
        unsafe {
            let _ = DeleteObject(HGDIOBJ(self.brush.0));
        }
    }
}

/// Whether this is the owner of the active owner-drawn menu.
pub fn owns_modern_menu(owner: HWND) -> bool {
    MENU_STYLE.with(|m| m.borrow().as_ref().is_some_and(|style| style.owner == owner))
}

fn menu_item_size(
    items: &std::collections::BTreeMap<usize, MenuItemData>,
    id: usize,
    scale: f32,
    text_width: impl FnOnce(&str) -> (i32, i32),
) -> Option<(u32, u32)> {
    let item = items.get(&id)?;
    let px = |v: f32| (v * scale).round() as i32;
    if item.separator {
        return Some((px(16.0) as u32, px(7.0) as u32));
    }
    let (width, check) = text_width(&item.text);
    // Windows adds the check-mark column itself.
    Some(((px(34.0) + width + px(30.0) - check).max(px(120.0)) as u32, px(24.0) as u32))
}

#[cfg(test)]
#[test]
fn menu_measurement_requires_a_registered_item() {
    let item = MenuItemData { menu: 1, text: "Settings".into(), glyph: None, popup: false, separator: false };
    let separator = MenuItemData { menu: 1, text: String::new(), glyph: None, popup: false, separator: true };
    let items = std::collections::BTreeMap::from([(10, item), (20, separator)]);
    assert_eq!(menu_item_size(&items, 30, 1.0, |_| panic!("unknown item")), None);
    assert_eq!(menu_item_size(&items, 20, 1.5, |_| panic!("separator has no text")), Some((24, 11)));
    assert_eq!(
        menu_item_size(&items, 10, 1.0, |text| {
            assert_eq!(text, "Settings");
            (80, 16)
        }),
        Some((128, 24)),
    );
}

#[cfg(test)]
#[test]
fn menu_rows_mirror_right_to_left() {
    let ltr = menu_columns(false, 200, 9, 16, 22, 34);
    assert_eq!(ltr, MenuColumns { icon: (9, 25), text: (34, 178), chevron: (178, 191) });
    // Right to left: icon on the right, text up to it, chevron on the left.
    let rtl = menu_columns(true, 200, 9, 16, 22, 34);
    assert_eq!(rtl, MenuColumns { icon: (175, 191), text: (22, 166), chevron: (9, 22) });
}

/// Measures an item registered on the active owner-drawn menu.
///
/// ```compile_fail,E0308
/// use prayerbar::ui::measure_menu_item;
/// use windows::Win32::Foundation::{HWND, LPARAM};
/// measure_menu_item(HWND::default(), LPARAM(0));
/// ```
pub fn measure_menu_item(owner: HWND, id: usize) -> Option<(u32, u32)> {
    MENU_STYLE.with(|m| {
        let m = m.borrow();
        let style = m.as_ref().filter(|style| style.owner == owner)?;
        menu_item_size(&style.items, id, style.s, |text| unsafe {
            let dc = CreateCompatibleDC(None);
            let old = SelectObject(dc, HGDIOBJ(style.font.0));
            let width = text_width(dc, text);
            SelectObject(dc, old);
            let _ = DeleteDC(dc);
            let check = windows::Win32::UI::WindowsAndMessaging::GetSystemMetrics(windows::Win32::UI::WindowsAndMessaging::SM_CXMENUCHECK);
            (width, check)
        })
    })
}

/// Columns (left, right) of a menu row `w` wide: icon, text and submenu chevron.
#[derive(Debug, PartialEq)]
struct MenuColumns {
    icon: (i32, i32),
    text: (i32, i32),
    chevron: (i32, i32),
}

/// The row's columns: icon `inset` from the edge and `icon` wide, text from `text_start`, the
/// chevron in the last `chevron` px. Right to left everything is mirrored.
fn menu_columns(rtl: bool, w: i32, inset: i32, icon: i32, chevron: i32, text_start: i32) -> MenuColumns {
    let ltr = MenuColumns { icon: (inset, inset + icon), text: (text_start, w - chevron), chevron: (w - chevron, w - inset) };
    if !rtl {
        return ltr;
    }
    let flip = |(a, b): (i32, i32)| (w - b, w - a);
    MenuColumns { icon: flip(ltr.icon), text: flip(ltr.text), chevron: flip(ltr.chevron) }
}

/// Draws an item registered on the active owner-drawn menu.
pub fn draw_menu_item(owner: HWND, dis: &windows::Win32::UI::Controls::DRAWITEMSTRUCT) -> bool {
    use windows::Win32::Graphics::Gdi::{BitBlt, ExcludeClipRect, SRCCOPY};
    use windows::Win32::UI::Controls::{ODS_CHECKED, ODS_DISABLED, ODS_GRAYED, ODS_SELECTED, ODT_MENU};
    if dis.CtlType != ODT_MENU || dis.hDC.is_invalid() {
        return false;
    }
    MENU_STYLE.with(|m| {
        let m = m.borrow();
        let Some(st) = m.as_ref().filter(|style| style.owner == owner) else { return false };
        let Some(item) = st.items.get(&dis.itemData).filter(|item| item.menu == dis.hwndItem.0 as usize) else { return false };
        let px = |v: f32| (v * st.s).round() as i32;
        let rc = dis.rcItem;
        let (Some(w), Some(h)) = (rc.right.checked_sub(rc.left), rc.bottom.checked_sub(rc.top)) else { return false };
        if w <= 0 || h <= 0 {
            return true;
        }
        let disabled = dis.itemState.0 & (ODS_DISABLED.0 | ODS_GRAYED.0) != 0;
        let selected = dis.itemState.0 & ODS_SELECTED.0 != 0 && !disabled && !item.separator;
        let checked = dis.itemState.0 & ODS_CHECKED.0 != 0;
        // A menu opened with TPM_LAYOUTRTL (Arabic) has a mirrored DC: the row is laid out right
        // to left here and copied unmirrored, so its text is not flipped.
        let rtl = unsafe { windows::Win32::Graphics::Gdi::GetLayout(dis.hDC) } & windows::Win32::Graphics::Gdi::LAYOUT_RTL.0 != 0;
        let cols = menu_columns(rtl, w, px(9.0), px(16.0), px(22.0), px(34.0));
        let Some(mut buffer) = crate::gui::Buffer::new(w, h) else { return false };
        let dc = buffer.dc;
        let pix = buffer.px();
        unsafe {
            let bgr = |c: COLORREF| {
                let (r, g, b) = split(c);
                (r as u32) << 16 | (g as u32) << 8 | b as u32
            };
            pix.fill(bgr(st.bg));
            if item.separator {
                let y = h / 2;
                let c = bgr(st.line);
                for x in px(1.0)..w - px(1.0) {
                    pix[(y * w + x) as usize] = c;
                }
            } else if selected {
                // Rounded highlight, 4 px in from the sides and 1 px from the rows around it.
                let (x0, y0, x1, y1) = (px(4.0) as f32, px(1.0) as f32, (w - px(4.0)) as f32, (h - px(1.0)) as f32);
                let r = 4.0 * st.s;
                let (br, bg_, bb) = split(st.bg);
                let (hr, hg, hb) = split(st.hover);
                for y in 0..h {
                    for x in 0..w {
                        let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
                        let qx = (x0 + r - fx).max(fx - (x1 - r)).max(0.0);
                        let qy = (y0 + r - fy).max(fy - (y1 - r)).max(0.0);
                        let outside = (qx * qx + qy * qy).sqrt() - r;
                        let inside = (x0 - fx).max(fx - x1).max(y0 - fy).max(fy - y1);
                        let d = if qx > 0.0 && qy > 0.0 { outside } else { inside };
                        let a = (0.5 - d).clamp(0.0, 1.0);
                        if a > 0.0 {
                            let mixc = |b: u8, f: u8| (b as f32 + (f as f32 - b as f32) * a).round() as u32;
                            pix[(y * w + x) as usize] = mixc(br, hr) << 16 | mixc(bg_, hg) << 8 | mixc(bb, hb);
                        }
                    }
                }
            }
            if !item.separator {
                SetBkMode(dc, TRANSPARENT);
                let fg = if disabled { st.disabled } else { st.text };
                SetTextColor(dc, fg);
                // Icon column: the check mark when checked, else the item's icon.
                let mark = if checked { Some(glyph::CHECK) } else { item.glyph };
                if let Some(g) = mark {
                    let old = SelectObject(dc, HGDIOBJ(st.icons.0));
                    let mut r = RECT { left: cols.icon.0, top: 0, right: cols.icon.1, bottom: h };
                    draw_text(dc, &g.to_string(), &mut r, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
                    SelectObject(dc, old);
                }
                let old = SelectObject(dc, HGDIOBJ(st.font.0));
                let mut r = RECT { left: cols.text.0, top: 0, right: cols.text.1, bottom: h };
                let dir = crate::gui::text_flags(windows::Win32::Graphics::Gdi::DT_LEFT, rtl);
                draw_text(dc, &item.text, &mut r, dir | DT_VCENTER | DT_SINGLELINE | windows::Win32::Graphics::Gdi::DT_END_ELLIPSIS);
                SelectObject(dc, old);
                if item.popup {
                    let old = SelectObject(dc, HGDIOBJ(st.chevron.0));
                    let mut r = RECT { left: cols.chevron.0, top: 0, right: cols.chevron.1, bottom: h };
                    let (chevron, side) = if rtl { (glyph::LEFT, windows::Win32::Graphics::Gdi::DT_LEFT) } else { (glyph::RIGHT, windows::Win32::Graphics::Gdi::DT_RIGHT) };
                    draw_text(dc, &chevron.to_string(), &mut r, side | DT_VCENTER | DT_SINGLELINE);
                    SelectObject(dc, old);
                }
            }
            let _ = windows::Win32::Graphics::Gdi::GdiFlush();
            let rop = if rtl { windows::Win32::Graphics::Gdi::ROP_CODE(SRCCOPY.0 | windows::Win32::Graphics::Gdi::NOMIRRORBITMAP.0) } else { SRCCOPY };
            let _ = BitBlt(dis.hDC, rc.left, rc.top, w, h, Some(dc), 0, 0, rop);
            // Keeps Windows from drawing its own submenu arrow over ours.
            ExcludeClipRect(dis.hDC, rc.left, rc.top, rc.right, rc.bottom);
        }
        true
    })
}
