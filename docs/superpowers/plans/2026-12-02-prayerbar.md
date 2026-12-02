# PrayerBar Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A Windows taskbar widget showing the next prayer + countdown, a hover card with today's prayers, a settings window on click, and prayer-time notifications — shipped as `PrayerBar.exe` (portable) and `PrayerBar-Setup-vX.Y.exe`.

**Architecture:** Fork BatteryHub v2.2 (Rust, GPL-3.0). Keep its taskbar strip, hover card rendering, installer, updater and i18n; delete every device/battery module. Feed the strip one synthetic `DeviceStatus` entry built from a new pure `prayer` module (wrapping the `salah` crate), exactly as the approved spike did (the sibling `prayerbar-spike` checkout, see `demo_devices()` and `render_prayer_card` in `src/bin/taskbar.rs`).

**Tech Stack:** Rust 2024 (MSVC), `windows` 0.62, `salah` 0.7.6, `chrono` 0.4, GeoNames `cities15000` (CC-BY 4.0), GitHub Actions.

**Spec:** `docs/superpowers/specs/2026-12-01-prayerbar-design.md`

## Global Constraints

- License **GPL-3.0-or-later**; keep BatteryHub's LICENSE and copyright notices; README credits `ferloom/Wireless-Device-Battery-Monitor`.
- Product name **PrayerBar**; exe `prayerbar.exe`; release assets `PrayerBar.exe`, `PrayerBar-Setup-vX.Y.exe`, `SHA256SUMS.txt`.
- **Must run side by side with an installed BatteryHub**: no shared mutex, window class, registry key, folder or Run value.
- No network use except the update check against GitHub. No telemetry; location never leaves the PC.
- Scope: taskbar = next prayer + countdown; hover = today's prayers; click = settings window (configs only). Nothing battery-related remains.
- Languages: English and Arabic only (RTL for Arabic).
- Countdown text: `Asr 1h 12m`; under an hour `Asr 42m`. Icon: crescent U+E708 (Segoe Fluent/MDL2).
- Prayer times within **±2 min** of the reference table in Task 2.
- Idle memory/CPU in BatteryHub's class (low single-digit MB working set).
- Build env: the build machine's system drive is full, so RUSTUP_HOME, CARGO_HOME, TMP and TEMP all point to folders on its D: drive, and cargo is called by its full path. Commands below write `cargo` for short.
- GitHub repo not created yet: use the constant `REPO = "mohamadhammdancs/Prayer-Times-TaskBar-Shortcut"`; Task 11 leaves it for Hammdan to fill in.

## Review Focus

1. **After Isha / midnight rollover** — countdown must point to *tomorrow's* Fajr and the card must switch to the new day at local midnight. Test: Task 2 `next_after_isha_is_tomorrows_fajr`.
2. **PC wakes from sleep past a prayer** — no burst of late notifications; times recomputed. Test: Task 8 `no_late_notification_after_sleep`.
3. **No city chosen yet** (first run, portable exe on a new PC) — strip shows `Set city`, click opens settings, nothing panics. Test: Task 5 `entry_without_city_says_set_city`.
4. **High latitude in summer** (Fajr/Isha angle never reached) — still six ordered times, no panic. Test: Task 2 `high_latitude_summer_has_ordered_times`.
5. **Both apps at once** — PrayerBar and BatteryHub visible in the taskbar together. Check: Task 1 Step 6 and Task 4 Step 6 (manual).

---

### Task 1: Import BatteryHub and give PrayerBar its own identity

**Files:**
- Create: everything from the sibling `prayerbar-spike` checkout at upstream commit `e4d771a` (use `git -C ../prayerbar-spike archive e4d771a`, i.e. *without* the spike edits), excluding `bench/`, `examples/`, `.github/FUNDING.yml`, `.github/workflows/close-confirmed.yml`.
- Modify: `Cargo.toml` (package `prayerbar`, `default-run = "prayerbar"`, single `[[bin]] name = "prayerbar" path = "src/bin/taskbar.rs"`; drop the `batteryhub-json` bin; lib name `prayerbar`), `installer/Cargo.toml`, `VERSION` → `0.1.0.0`
- Modify: `src/install.rs` (`PRODUCT = "PrayerBar"`; `TASKBAR` edition: name `"PrayerBar"`, short `"PrayerBar"`, exe `"prayerbar.exe"`, settings_key `r"Software\PrayerBar"`, window_class `"PrayerBar.Main"`, run_value `Some("PrayerBar")`, description `"Prayer times on the taskbar"`), `root_dir()` → `%LOCALAPPDATA%\Programs\PrayerBar`
- Modify: `src/bin/taskbar.rs` class constants → `PrayerBar.Main`, `PrayerBar.Strip`, `PrayerBar.Card`; mutex `Local\PrayerBar`; main window title `PrayerBar`; tray tip `PrayerBar`
- Modify: `src/i18n.rs:106` folder → `PrayerBar`; `src/tray_probe.rs:537` → skip classes starting with `"PrayerBar"` **or** `"BatteryHub"` (so neither strip mistakes the other for tray content)
- Modify: `res/` icon → crescent icon (`prayerbar.ico`), `build.rs` description `"PrayerBar - prayer times on the taskbar"`
- Modify: `src/update.rs:25` `REPO = "mohamadhammdancs/Prayer-Times-TaskBar-Shortcut"`
- Create: `README.md` (what it is, credit + GPL, GeoNames attribution placeholder, SmartScreen note)

**Interfaces:**
- Produces: crate `prayerbar` (replace every `batteryhub::` path), `prayerbar::install::TASKBAR.settings_key == r"Software\PrayerBar"`.

- [ ] **Step 1:** Copy the upstream tree (archive, not the spike's working copy) into this repository's root, keeping `docs/`.
- [ ] **Step 2:** Apply the renames above; `grep -rn "batteryhub::" src installer` → 0 hits.
- [ ] **Step 3:** Run `cargo build --release` and `cargo test --release --lib --bins`. Expected: both succeed (upstream tests still pass; fix any test that asserted old names/URLs to the new ones).
- [ ] **Step 4:** Run `grep -rniE "BatteryHub|ferloom" src installer/src res Cargo.toml` — only allowed hits: the `tray_probe` skip, copyright headers, README credit.
- [ ] **Step 5:** Commit: `feat: import BatteryHub v2.2 as PrayerBar with its own identity`.
- [ ] **Step 6 (manual, Review Focus 5):** With the installed BatteryHub running, start `target\release\prayerbar.exe`. Expected: both processes stay alive and both strips appear (PrayerBar still shows devices at this point).

---

### Task 2: `prayer` module — times, methods, countdown (pure, TDD)

**Files:**
- Create: `src/prayer.rs`, register `pub mod prayer;` in `src/lib.rs`
- Modify: `Cargo.toml` — add `salah = "0.7.6"`, `chrono = { version = "0.4", default-features = false, features = ["clock", "std"] }`

**Interfaces:**
- Produces:
  ```rust
  #[derive(Clone, Copy, PartialEq, Eq, Debug)] pub enum Slot { Fajr, Sunrise, Dhuhr, Asr, Maghrib, Isha }
  impl Slot { pub const ALL: [Slot; 6]; pub fn en(self) -> &'static str; pub fn ar(self) -> &'static str; }
  #[derive(Clone, Copy, PartialEq, Eq, Debug)] pub enum CalcMethod { Jordan, Dubai, UmmAlQura, Egyptian, Karachi, Turkey, MuslimWorldLeague, NorthAmerica, Kuwait, Qatar, Singapore, Tehran, MoonsightingCommittee }
  #[derive(Clone, Copy, PartialEq, Eq, Debug)] pub enum AsrMethod { Standard, Hanafi }
  pub fn default_method(country: &str) -> (CalcMethod, AsrMethod);   // ISO-3166 alpha-2, upper case
  pub struct DayTimes { pub date: NaiveDate, pub times: [(Slot, DateTime<Utc>); 6] }
  pub fn day_times(lat: f64, lon: f64, date: NaiveDate, method: CalcMethod, asr: AsrMethod, ramadan: bool) -> Option<DayTimes>;
  pub fn next_slot(now: DateTime<Utc>, today: &DayTimes, tomorrow: &DayTimes) -> (Slot, DateTime<Utc>);
  pub fn countdown_text(slot: Slot, minutes_left: i64) -> String;  // "Asr 1h 12m" / "Asr 42m"
  ```

Method rules (from the spec): `Jordan` = Fajr 18°, Isha 18°, Maghrib +5 min (custom `Configuration::new(18.0, 18.0)` + `method_adjustments`). Other variants map to `salah::Method` presets. `UmmAlQura` with `ramadan == true` → Isha = Maghrib + 120 min. Each method may carry per-prayer minute adjustments so the reference table passes — tune adjustments **per method**, never per test city. Country table: JO→Jordan, AE→Dubai, SA→UmmAlQura, EG→Egyptian, PK/IN/BD/AF→Karachi, TR→Turkey, KW→Kuwait, QA→Qatar, MY/ID/SG→Singapore, IR→Tehran, US/CA→NorthAmerica, GB→MoonsightingCommittee, anything else→MuslimWorldLeague. Asr: Hanafi for PK/IN/BD/AF, Standard everywhere else (TR stays Standard — official authority wins).

- [ ] **Step 1: Write the failing tests** in `src/prayer.rs` `#[cfg(test)] mod tests`. Reference table (local times, from Aladhan with the same method; convert with the fixed UTC offset given; each of the 6 times must be within ±2 min):

  | test | lat, lon | date | method, asr, ramadan | UTC offset | Fajr Sunrise Dhuhr Asr Maghrib Isha |
  |---|---|---|---|---|---|
  | `amman_jordan` | 31.9539, 35.9106 | 2026-12-02 | Jordan, Std, no | +3 | 05:53 07:19 12:26 15:13 17:37 18:58 |
  | `dubai_uae` | 25.2048, 55.2708 | 2026-12-02 | Dubai, Std, no | +4 | 05:26 06:48 12:11 15:09 17:32 18:50 |
  | `makkah_umm_al_qura` | 21.4225, 39.8262 | 2026-12-02 | UmmAlQura, Std, no | +3 | 05:22 06:42 12:10 15:17 17:38 19:08 |
  | `makkah_ramadan_isha` | 21.4225, 39.8262 | 2026-03-01 | UmmAlQura, Std, **yes** | +3 | 05:25 06:41 12:33 15:54 18:25 20:25 |
  | `cairo_egyptian` | 30.0444, 31.2357 | 2026-12-02 | Egyptian, Std, no | +2 | 05:02 06:34 11:44 14:36 16:55 18:17 |
  | `karachi_hanafi` | 24.8607, 67.0011 | 2026-12-02 | Karachi, Hanafi, no | +5 | 05:40 07:00 12:21 16:07 17:42 19:03 |
  | `istanbul_turkey` | 41.0082, 28.9784 | 2026-12-02 | Turkey, Std, no | +3 | 06:32 08:03 12:58 15:22 17:43 19:09 |
  | `london_mwl` | 51.5074, -0.1278 | 2026-12-02 | MuslimWorldLeague, Std, no | +0 | 05:43 07:45 11:50 13:38 15:54 17:50 |

  Plus:
  - `default_method_table`: `default_method("JO") == (Jordan, Standard)`, `("TR") == (Turkey, Standard)`, `("PK") == (Karachi, Hanafi)`, `("ZZ") == (MuslimWorldLeague, Standard)`.
  - `next_after_isha_is_tomorrows_fajr`: Amman 2026-12-02 at 20:00 local → `(Fajr, <2026-12-03 Fajr>)`.
  - `next_before_fajr_is_todays_fajr` and `sunrise_counts_as_next_after_fajr` (06:30 local Amman → `Sunrise`).
  - `countdown_text_formats`: `(Asr, 72) == "Asr 1h 12m"`, `(Asr, 42) == "Asr 42m"`, `(Fajr, 60) == "Fajr 1h 00m"`, `(Isha, 0) == "Isha 0m"`.
  - `high_latitude_summer_has_ordered_times`: lat 64.1466, lon -21.9426, 2026-06-21, MWL → `Some`, times strictly increasing.
- [ ] **Step 2:** `cargo test --release --lib prayer` → FAIL (module empty).
- [ ] **Step 3:** Implement the interfaces above. Note from the spike: salah's `Dubai` preset gave Sunrise 4 min early vs the reference — expect to add a Sunrise adjustment to that method.
- [ ] **Step 4:** `cargo test --release --lib prayer` → all PASS.
- [ ] **Step 5:** Commit: `feat: prayer time calculation with per-country methods`.

---

### Task 3: Ramadan detection and city search

**Files:**
- Create: `src/hijri.rs`, `src/cities.rs`, `tools/make_cities.py`, `res/cities.tsv`
- Modify: `src/lib.rs`, `Cargo.toml` (`windows` features `Globalization` if needed)

**Interfaces:**
- Produces:
  ```rust
  // hijri.rs — uses Windows.Globalization.Calendar with "UmAlQuraCalendar" (no extra crate)
  pub fn is_ramadan(date: NaiveDate) -> bool;
  // cities.rs — data embedded with include_str!("../res/cities.tsv"), parsed once (OnceLock)
  pub struct City { pub name: &'static str, pub country: &'static str, pub lat: f64, pub lon: f64, pub population: u32 }
  pub fn all() -> &'static [City];
  pub fn search(query: &str, limit: usize) -> Vec<&'static City>;  // case-insensitive; prefix matches first, then substring; each group by population desc; empty query → empty
  ```
- `tools/make_cities.py <cities15000.txt> <out.tsv>`: columns `name, ascii_name, country, lat (4 dp), lon (4 dp), population`, UTF-8, sorted by population desc. Source: `https://download.geonames.org/export/dump/cities15000.zip`. Run it with `python -I`. Add the CC-BY 4.0 attribution line to README.

- [ ] **Step 1: Failing tests:** `ramadan_1447` (`2026-03-01` true), `not_ramadan` (`2026-12-02` false, `2026-02-10` false), `ramadan_1448` (`2027-02-20` true); `search_amman` (`search("amman",5)[0]` is name `Amman`, country `JO`), `search_prefix_before_substring` (`search("dub",10)` contains `Dubai`/`AE`, and every prefix match precedes every substring match), `search_empty` (`search("",5).is_empty()`), `search_case_insensitive` (`search("CAIRO",1)[0].country == "EG"`).
- [ ] **Step 2:** `cargo test --release --lib hijri cities` → FAIL.
- [ ] **Step 3:** Generate `res/cities.tsv`, implement both modules.
- [ ] **Step 4:** Tests PASS; release exe grows by less than ~3 MB.
- [ ] **Step 5:** Commit: `feat: offline city search and Umm al-Qura Ramadan check`.

---

### Task 4: Strip everything battery/device related

**Files:**
- Delete: `src/drivers/`, `src/hid.rs`, `src/ble.rs`, `src/listen.rs`, `src/history.rs`, `src/stats.rs`, `src/sysmon.rs`, `src/dashboard.rs`, `src/rename.rs`, `src/custom_icon.rs`, `src/report.rs`, `src/report_window.rs`, `src/alerts.rs`, `src/alerts_dialog.rs`, `src/bin/json.rs`, and `src/audio.rs` / `src/window_results.rs` if nothing left uses them
- Modify: `src/device.rs` → keep only `DeviceStatus`, `DeviceKind` and helpers the strip/card still call; delete `poll_devices` and everything driver-facing
- Modify: `src/bin/taskbar.rs` → remove polling (`start_poll`, `ui::poll_async`, `WM_POLL_DONE`, `TIMER_BTWATCH`, device-change listening), history/alerts/vibration, sensors widget, device submenus, dashboard/rename/report actions, `FREE_NOTICE`, donation/Discord links and their menu items; `settings.rs` → drop device-only settings
- Modify: `Cargo.toml` → remove `windows` features only devices used (HID, Bluetooth, DeviceAndDriverInstallation, Communication, WinSock, Audio, Direct3D…) — keep whatever still compiles in use

**Interfaces:**
- Produces in `taskbar.rs`: `fn refresh(&mut self)` that sets `self.devices` from `fn entries() -> Vec<DeviceStatus>` (for now returns one hard-coded entry `key: "prayer:next"`, `level_text: "PrayerBar"`, `percent: -1`), called at start and by `TIMER_POLL`.

- [ ] **Step 1:** Delete the modules; let the compiler list call sites; remove them (don't stub them).
- [ ] **Step 2:** `cargo build --release` → no errors and no `dead_code` warnings from leftovers.
- [ ] **Step 3:** `cargo test --release --lib --bins` → PASS.
- [ ] **Step 4:** `grep -rniE "battery|charg|hid::|ble::|drivers::|discord|revolut|dashboard" src` → no hits outside generic words in kept rendering code (list any survivors in the commit message with a reason).
- [ ] **Step 5:** Commit: `refactor: remove all device and battery code`.
- [ ] **Step 6 (manual, Review Focus 5):** Run next to the installed BatteryHub: PrayerBar shows only its one entry, BatteryHub still shows the mouse.

---

### Task 5: Prayer entry, hover card, refresh

**Files:**
- Create: `src/prefs.rs`
- Modify: `src/bin/taskbar.rs` (`entries()`, `render_prayer_card`, `device_icon`, timers, click/right-click)

**Interfaces:**
- Consumes: Task 2 `day_times`, `next_slot`, `countdown_text`, `default_method`; Task 3 `is_ramadan`.
- Produces:
  ```rust
  // prefs.rs — stored under install::TASKBAR.settings_key via util::reg_* helpers
  pub struct PrayerPrefs {
      pub city: Option<SavedCity>,                 // None until chosen
      pub method: Option<CalcMethod>,              // None = automatic from country
      pub asr: Option<AsrMethod>,                  // None = automatic
      pub notify: [bool; 6],                       // Slot::ALL order; default [true,false,true,true,true,true]
      pub clock24: bool,                           // default true
      pub language: Lang,                          // En | Ar, default from Windows UI language (ar* → Ar)
  }
  pub struct SavedCity { pub name: String, pub country: String, pub lat: f64, pub lon: f64 }
  pub fn load(key: &str) -> PrayerPrefs; pub fn save(key: &str, p: &PrayerPrefs);
  impl PrayerPrefs { pub fn effective(&self) -> Option<(CalcMethod, AsrMethod)>; }  // None when no city
  // taskbar.rs
  fn prayer_entry(p: &PrayerPrefs, now: DateTime<Local>) -> DeviceStatus;
  ```
- Entry: `key "prayer:next"`, `name "<City>"`, `level_text` = `countdown_text`, `detail` = six rows `"<1|0>\t<en>\t<HH:MM or h:MM AM>\t<ar>"` (format as in the spike), `via` = method label + Asr label. Without a city: `level_text "Set city"`, empty `detail`.
- Card: port the spike's `render_prayer_card` (header = city, big countdown in accent, six rows, next row highlighted, footer method). Icon: U+E708 for `prayer:` keys.
- Refresh: `TIMER_POLL` every 30 000 ms; also refresh on `WM_POWERBROADCAST`/`PBT_APMRESUMEAUTOMATIC`, `WM_TIMECHANGE`, and after settings are saved. Card signature must include `detail`.
- Left click: open settings (Task 6; until then no-op). Right-click menu: `Settings…`, `Check for updates`, `About PrayerBar`, `Exit` — nothing else.

- [ ] **Step 1: Failing tests:** `prefs_round_trip` (save then load under `Software\PrayerBar\Test`, then delete the key), `prefs_defaults` (fresh key → `city None`, notify default array, `clock24 true`), `entry_without_city_says_set_city`, `entry_amman_rows` (Amman prefs at 2026-12-02 14:00 local +3 → 6 detail rows, Asr row flagged `1`, `level_text` starts with `"Asr "`).
- [ ] **Step 2:** Run them → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Tests PASS; `cargo build --release`.
- [ ] **Step 5 (manual):** With Amman set in the registry by hand: moon + `Asr 1h 12m`-style text in the taskbar; hover shows the card; leaving it running past a prayer flips to the next one within 30 s.
- [ ] **Step 6:** Commit: `feat: prayer entry, hover card and refresh`.

---

### Task 6: Settings window (the click "dashboard")

**Files:**
- Create: `src/settings_window.rs` (native controls; use `alerts_dialog.rs` from upstream git history as the pattern for window class, theme via `gui::style_frame`, fonts, Save/Cancel)

**Interfaces:**
- Consumes: Task 3 `cities::search`, Task 5 `PrayerPrefs`, `ui::set_autostart(name, on)` / `ui::autostart_enabled(name)`.
- Produces: `pub fn show(owner: HWND, current: &PrayerPrefs) -> Option<PrayerPrefs>` (modal; `None` on Cancel); `pub fn method_label(m: CalcMethod) -> &'static str`.
- Controls, top to bottom: City (search edit + results list, max 20 via `cities::search`, shows `Name, CC`); Calculation method (combo: `Automatic (<label of default_method(country)>)` then every `CalcMethod`); Asr (combo: Automatic / Standard / Hanafi); Notifications (6 checkboxes in `Slot::ALL` order); `24-hour clock`; `Start with Windows`; Language (English / العربية). Window class `PrayerBar.Settings`.
- First run: if `prefs.city.is_none()` at startup, open it automatically.

- [ ] **Step 1: Failing tests:** `method_label_all_variants_non_empty`, `auto_label_uses_country` (helper `fn auto_label(country) -> String` → contains `"Jordan"` for `"JO"`).
- [ ] **Step 2:** Run → FAIL. **Step 3:** Implement. **Step 4:** PASS + build.
- [ ] **Step 5 (manual):** Click the entry → window opens; pick Dubai → Save → card shows Dubai within a second; reopen → choices persisted; toggling Start with Windows adds/removes `HKCU\...\Run\PrayerBar`.
- [ ] **Step 6:** Commit: `feat: settings window`.

---

### Task 7: Arabic and English only

**Files:**
- Delete: every `lang/*.txt` except `en.txt`
- Create: `lang/ar.txt`
- Modify: `lang/en.txt` (only strings still used), `src/i18n.rs` (two languages; language from `PrayerPrefs.language`), card + settings window RTL when Arabic (`WS_EX_LAYOUTRTL` for the window; card rows mirrored: Arabic name left-aligned → right, times stay LTR digits)

**Interfaces:**
- Consumes: Task 5 `Lang`.

- [ ] **Step 1: Failing test:** `ar_covers_every_en_key` (every key in `en.txt` has a non-empty entry in `ar.txt`), `no_unused_strings` (every `en.txt` key appears in `src/` via `tr(`/`trf(`/`n_(`).
- [ ] **Step 2:** FAIL. **Step 3:** Implement + translate. **Step 4:** PASS.
- [ ] **Step 5 (manual):** Switch language to العربية → card and settings read right-to-left, prayer names in Arabic.
- [ ] **Step 6:** Commit: `feat: Arabic UI with right-to-left layout`.

---

### Task 8: Prayer notifications

**Files:**
- Create: `src/notify.rs`
- Modify: `src/bin/taskbar.rs` (reuse upstream's balloon mechanism — the `notify_low` pattern: temporary notification-area icon with `NIF_INFO`; adapt to `notify_prayer(slot, time)`)

**Interfaces:**
- Consumes: Task 2 `DayTimes`, `Slot`; Task 5 `PrayerPrefs.notify`.
- Produces: `pub fn due(prev_check: DateTime<Utc>, now: DateTime<Utc>, today: &DayTimes, notify: [bool; 6]) -> Vec<Slot>` — slots whose time is in `(prev_check, now]` **and** `now - time <= 2 min`. Taskbar keeps `last_check` and calls `due` on every refresh; the balloon title is `"<En> · <Ar>"`, text `"It's time for <En> (<HH:MM>)"` (translated).

- [ ] **Step 1: Failing tests:** `fires_once_at_time` (prev 15:12:30, now 15:13:10, Asr 15:13 → `[Asr]`; next call prev 15:13:10 → `[]`), `no_late_notification_after_sleep` (prev 05:00, now 07:00, Fajr 05:53 → `[]`), `sunrise_off_by_default` (default notify array, Sunrise crossed → `[]`), `disabled_slot_skipped`.
- [ ] **Step 2:** FAIL. **Step 3:** Implement. **Step 4:** PASS.
- [ ] **Step 5 (manual):** Temporarily set a method adjustment so a prayer is 1 min away → toast appears once; revert.
- [ ] **Step 6:** Commit: `feat: prayer time notifications`.

---

### Task 9: Portable exe self-update

**Files:**
- Modify: `src/update.rs`

**Interfaces:**
- Produces: `pub enum Flavor { Installed, Portable }`, `pub fn flavor() -> Flavor` (Installed when the running exe's folder equals `install::TASKBAR.default_dir()`), `pub fn pick_asset(flavor: Flavor, version: &str, assets: &[Asset]) -> Option<&Asset>` (Installed → `PrayerBar-Setup-v{version}.exe`, Portable → `PrayerBar.exe`). Portable update: download to `<exe>.new`, verify SHA-256 against `SHA256SUMS.txt` (upstream code), rename running exe to `<exe>.old`, rename `.new` to the exe, relaunch, exit; on every start delete a leftover `<exe>.old`. Keep upstream URL validation (only `github.com/<REPO>/releases/download/...`).

- [ ] **Step 1: Failing tests:** `pick_setup_when_installed`, `pick_portable_when_portable`, `pick_none_when_missing`, existing upstream URL-validation tests retargeted to `mohamadhammdancs/Prayer-Times-TaskBar-Shortcut` (asset names `PrayerBar-Setup-v9.exe`, `PrayerBar.exe`).
- [ ] **Step 2:** FAIL. **Step 3:** Implement. **Step 4:** PASS.
- [ ] **Step 5:** Commit: `feat: self-update for the portable exe`.

---

### Task 10: Installer and release workflow

**Files:**
- Modify: `installer/` (payload `prayerbar.exe`, `PB_PAYLOAD_DIR` env kept or renamed `PB_PAYLOAD_DIR`, title `PrayerBar Setup`, output `PrayerBar-Setup.exe`), `.github/workflows/ci.yml` (names)
- Create: `.github/workflows/release.yml` — on tag `v*`: `cargo test`, build app + installer, copy to `dist/PrayerBar.exe` and `dist/PrayerBar-Setup-v<tag>.exe`, write `dist/SHA256SUMS.txt` (`sha256sum` format, both files), `gh release create` with the three files. Pin actions by SHA as upstream does. `permissions: contents: write` only on this job.
- Modify: `README.md` — download section (portable vs setup), screenshots placeholder, SmartScreen note, credits.

- [ ] **Step 1:** Local dry run: `PB_PAYLOAD_DIR=target\release cargo build --release --manifest-path installer/Cargo.toml` → `PrayerBar-Setup.exe` exists.
- [ ] **Step 2 (manual):** Run the setup → installs to `%LOCALAPPDATA%\Programs\PrayerBar`, Start-menu entry, app starts; uninstall removes it and the Run value; BatteryHub untouched.
- [ ] **Step 3:** Run the portable `target\release\prayerbar.exe` from a temp folder on D: → works without install.
- [ ] **Step 4:** Commit: `build: PrayerBar installer and release workflow`.

---

### Task 11: Hand-off checks (no code)

- [ ] Final `grep -rniE "batteryhub|ferloom" src installer/src` — only credit/copyright/tray_probe.
- [ ] Memory check: idle working set after 10 min ≤ BatteryHub's on the same PC.
- [ ] List for Hammdan: set `REPO` in `src/update.rs` once the GitHub account exists; decide on release signing (upstream `release-signing.pub` mechanism) before the first public tag.

---

**Not in this plan (spec says later or builder's call):** adhan audio, Qibla, Hijri date display, city-timezone mismatch warning (times are shown in the PC's clock; noted in README), code signing certificate.
