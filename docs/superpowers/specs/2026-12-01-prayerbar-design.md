# PrayerBar — Design

Date: 2026-12-01 · Owner: Hammdan · Status: draft for approval

## Intent

A free, open-source Windows app that shows Islamic prayer times **inside the
taskbar**, the way BatteryHub (`ferloom/Wireless-Device-Battery-Monitor`)
shows wireless-device batteries. Built for Hammdan and colleagues first, but
released publicly on GitHub for anyone to download as a setup `.exe`.

Why BatteryHub as the base: it already solves the hard Windows part —
a light widget embedded in the Windows 11 taskbar, a hover card, a small
installer, self-update from GitHub Releases, 22 languages, ~1 MB memory.

## Scope in one line (Hammdan, 2026-12-02)
"Pretty simple, just prayer times": **taskbar = next prayer + countdown;
hover = popup with all of today's prayers; click = settings window, configs
only.** Nothing else. Must run side by side with an installed BatteryHub.

## Goals

1. Taskbar widget shows the **next prayer and countdown**, e.g. `Asr · 1:12`.
2. Hovering shows a card with today's **Fajr, Sunrise, Dhuhr, Asr, Maghrib,
   Isha** for the chosen city, plus the city name and the method in use.
3. A **Windows toast notification** at each prayer time; each prayer can be
   switched on/off. (Sunrise off by default — it isn't a prayer.)
4. **Location chosen from a city list** at setup; changeable in settings.
5. **Calculation method picked from the country** automatically, with a manual
   override, plus Asr juristic method (Shafi'i/standard or Hanafi).
6. **Works offline** — times are computed locally; no network needed after
   install except for update checks.
7. Distributed as **both** a portable single-file `PrayerBar.exe` (run from
   anywhere, self-replacing update) and `PrayerBar-Setup-vX.Y.exe`, on GitHub Releases, **built by
   GitHub Actions** (not uploaded from a personal PC), with `SHA256SUMS.txt`,
   and the app updates itself the way BatteryHub does.
8. *(Claude's call, trimmed for simplicity)* **English and Arabic only**,
   with right-to-left layout working. BatteryHub's other 21 language files
   are dropped.
9. **Clicking the entry opens the settings window** (the "dashboard"):
   configs only — no timetable, history or charts.

## Non-goals (for v1)

Adhan audio, Qibla direction, Hijri date, Ramadan/imsak extras, mosque
iqamah times, mobile or macOS versions. Any could come later.

## Anti-goals (failure even if it "works")

- Wrong times. A prayer time off by more than ~1–2 minutes versus the
  official authority for that country is a bug, not a rounding issue.
- Heavy app. It must stay in BatteryHub's weight class (low single-digit MB
  of memory, near-zero CPU while idle).
- Phoning home. No telemetry, no location sent anywhere, no online prayer
  API dependency.
- Leftover BatteryHub behaviour: no device scanning, HID/Bluetooth access, or
  BatteryHub branding/links (Discord, donation, issue URLs) left in.

## Constraints

- **License: GPL-3.0-or-later.** We fork GPL code, so PrayerBar is GPL-3.0
  and its source is public. Keep BatteryHub's copyright notices and credit
  the fork in the README.
- Language/toolchain: Rust, `windows` crate, MSVC — same as upstream.
- Windows 10 and 11. Upstream's in-taskbar strip already works on both; its
  notification-area icons remain an option, not a required fallback.
- Prayer math: the `salah` crate (MIT, v0.7.x) — compatible with GPL.
- City data must be offline and openly licensed: GeoNames `cities15000`
  (CC-BY 4.0), trimmed to name, Arabic name, country, lat, lon, timezone,
  embedded in the binary. Attribution in About + README.

## Approaches considered

1. **Fork BatteryHub, replace the device layer with prayer times — chosen.**
   Keeps the proven taskbar widget, card, installer, updater, i18n. Costs:
   must be GPL-3.0; must carefully strip a large device/driver codebase.
2. Fresh Rust app using BatteryHub only as reference. Free license choice,
   cleaner code, but we re-solve taskbar embedding — the most fragile part.
   Slower.
3. C#/.NET app. Easier to write but heavier memory and download; not the
   BatteryHub approach Hammdan asked for. Dropped.

Hammdan picked the BatteryHub approach ("same implementation as the other
one"); option 1 is the recommendation he accepted.

## Design

### What gets kept from BatteryHub
Taskbar widget + placement logic (incl. `tray_space`), hover card rendering
(`cardfx`, `gui`, `ui`), settings storage, i18n system (`lang/*.txt`),
installer crate, updater (`update.rs`, retargeted to the PrayerBar repo with
its URL validation intact), CI workflow.

### What gets removed
All of `src/drivers/`, `hid`, `ble`, `device`, `listen`, `history`, `stats`,
`sysmon` (CPU/GPU widget), `dashboard`, `rename`, `custom_icon`, device
report windows, `batteryhub-json`, `bench/`, `examples/`, device-related
settings and strings, and BatteryHub's Discord/donation/report links.
Removed `windows` crate features that only devices needed.

### New pieces
- **`prayer` module** — wraps `salah`: given city (lat/lon/tz), date, method,
  Asr method and high-latitude rule → six times. Pure, unit-tested.
- **Country → method table** — e.g. AE→Dubai/UAE, SA→Umm al-Qura,
  EG→Egyptian, PK/IN/BD→Karachi, TR→Turkey (Diyanet), MY/ID/SG→Singapore/
  MUIS-style, IR→Tehran, KW→Kuwait, QA→Qatar, US/CA→ISNA, GB/EU→MWL default.
  JO→Jordan Awqaf (custom: Fajr 18°, Isha 18°, Maghrib +5 min — no `salah`
  preset; used in the spike and accepted by Hammdan, who is in Amman).
  Unknown country → MWL. The builder should confirm each entry against
  `salah`'s presets.
  *(Claude's call)* **The official authority wins over any rule of thumb.**
  Asr default is whatever the country's authority publishes: Hanafi for
  PK/IN/BD/AF only if their main authority uses it; TR uses standard Asr
  (Diyanet). Each table entry may carry **per-prayer minute adjustments**
  (e.g. Diyanet's offsets) on top of the `salah` preset, so presets can be
  tuned to match official timetables.
- *(Claude's call)* **Saudi Ramadan Isha** — Umm al-Qura uses Isha =
  Maghrib + 120 min in Ramadan (90 otherwise). Add a small internal
  Umm al-Qura Hijri-month calculation used **only** for this; no Hijri date is
  shown in the UI (still a non-goal).
- **City picker** — searchable list (English + Arabic names) over embedded
  GeoNames data; shown in setup and in settings.
- **Scheduler** — computes today's times at start, after resume from sleep,
  at midnight local, and when timezone/settings change; drives the countdown
  and fires notifications.
- **Notifications** — *(Claude's call)* reuse upstream's existing mechanism
  (notification-area balloon, which Windows shows as a toast). No WinRT
  toast stack, no installer app-ID work — lighter and works without the
  installer. Per-prayer on/off in settings. No toast is fired for a time that already
  passed while the PC was asleep.
- **Arabic** — `lang/ar.txt`, RTL layout for card and settings windows, and
  Arabic prayer names shown alongside English names in the card.

### Widget text
`Asr 1h 12m` (validated in the spike; `1:12` read like a clock time). Under
one hour: `Asr 42m`. Icon: a crescent/mosque glyph, not a battery.
After Isha: countdown to tomorrow's Fajr.
*(Claude's call)* Sunrise **does** count as "next" after Fajr
(`Sunrise · 1:10`), because it marks the end of Fajr's time; it gets no
notification by default.

### Hover card
```
 PrayerBar — Dubai, UAE
 ───────────────────────────
 Fajr      الفجر     05:31
 Sunrise   الشروق    06:49
 Dhuhr     الظهر     12:16
▶Asr       العصر     15:15   in 1:12
 Maghrib   المغرب    17:37
 Isha      العشاء    18:55
 ───────────────────────────
 Method: UAE (Dubai) · Asr: Standard
```

### Settings
City, method (auto/override), Asr method, high-latitude rule, per-prayer
notifications, 12h/24h time, language, start with Windows, check for updates.

### Release
GitHub Actions builds the app and installer on a version tag, attaches
`PrayerBar-Setup-vX.Y.exe` and `SHA256SUMS.txt` to the release. Code signing
is out of scope for v1 (SmartScreen warning expected; note it in README).

## Testing / acceptance
- Unit tests of the prayer module against the official authority's published
  timetable for Dubai & Abu Dhabi (IACAD/Awqaf), Makkah (Umm al-Qura),
  Cairo (Egyptian General Authority of Survey), Karachi (Univ. of Islamic
  Sciences), Istanbul (Diyanet): each time within ±2 min, including one
  Ramadan date for Makkah.
- *(Claude's call)* Places with no single authority (e.g. London) are tested
  only for matching the chosen method's math (MWL + high-latitude rule), not a
  mosque timetable; the README says users there may need to pick the method
  their mosque uses.
- Widget appears in the Win11 taskbar, survives explorer restart, multi-
  monitor, auto-hide taskbar (BatteryHub behaviours, retested).
- Toast fires at prayer time; not fired late after sleep.
- Idle memory and CPU comparable to BatteryHub.
- Arabic UI reads correctly right-to-left.
- `grep` finds no BatteryHub device code, links, or branding left.

## Learnings from the spike (2026-12-02)
- Spike at `D:\Projects\prayerbar-spike`: BatteryHub's `demo_devices()` hook
  + a `render_prayer_card` built on `render_sensor_card` was enough to show
  the entry and card. Hammdan approved the look ("love it").
- Arabic names render correctly in the card with the existing fonts.
- **Must not collide with an installed BatteryHub**: the spike exited silently
  because BatteryHub's single-instance check saw the real BatteryHub running.
  PrayerBar needs its own mutex/window class names, registry key, app folder
  and Run-key value so both apps run side by side.
- Times are computed for the city and shown in the PC's local timezone; the
  city's own timezone should be stored with the city so a mismatch can warn.

- Clicking the entry must not open anything battery-related; BatteryHub's
  dashboard, rename, alerts and device menus are removed entirely (Hammdan:
  "irrelevant for me").

## Left to the builder
Exact module boundaries during the strip-down, how to trim the GeoNames file,
icon/visual style of the widget (keep BatteryHub's look as the starting
point), settings storage format details, and the order of work.
