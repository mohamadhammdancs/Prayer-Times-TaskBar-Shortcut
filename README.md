<p align="center"><img src="res/prayerbar.png" width="112" alt="PrayerBar icon"></p>

<h1 align="center">PrayerBar</h1>

<p align="center"><b>Prayer times on the Windows taskbar.</b><br>
The next prayer and a countdown, right next to the notification area. Hover for today's prayers, click for settings.</p>

## Download

Get the latest files from the [Releases page](https://github.com/mohamadhammdancs/Prayer-Times-TaskBar-Shortcut/releases):

- **PrayerBar-Setup-v<version>.exe**: installs for your user (no admin needed), adds a Start-menu entry and an uninstall entry in Settings > Apps.
- **PrayerBar.exe**: portable, just run it from any folder. Nothing is installed.
- **SHA256SUMS.txt**: checksums of both files.

<!-- Screenshots: to be added. -->

## Setting your city

Click the strip to open the settings (or right-click it and choose **Settings…**), search for your city by its English or Arabic name, and press **Save**. Times are calculated on your PC from the city's coordinates, so no internet connection is needed.

- **Clock and time zone:** times follow your PC's clock and time zone. Set Windows to the city's time zone, otherwise the times are off by the difference.
- **Calculation method:** the automatic choice follows the city's country. Where there is no single authority (for example London), pick the method your mosque uses.

## Languages

English and Arabic (right-to-left). Pick the language in the settings.

## Credit and license

PrayerBar is a derivative work of [BatteryHub](https://github.com/ferloom/Wireless-Device-Battery-Monitor)
(`ferloom/Wireless-Device-Battery-Monitor`), itself a Rust recode of the C++ BatteryHub by krisgfx9.
The taskbar strip, hover card, installer and updater come from that project.

Licensed under the **GNU General Public License v3.0 or later** (see `LICENSE`). BatteryHub's copyright notices are kept.

## Data

City data is derived from [GeoNames](https://www.geonames.org/), licensed CC BY 4.0.

No telemetry. Your location never leaves your PC. PrayerBar goes online only to check GitHub for updates: when you choose **Check for updates**, or at start if you turned on the automatic check (off by default). With the automatic check off, the app does not use the network at all.

Release signing is off for v1: releases are checked against `SHA256SUMS.txt` from the same GitHub release, not against a signature.

## Windows SmartScreen

PrayerBar is not code-signed, so Windows SmartScreen may show "Windows protected your PC" on first run. Choose **More info**, then **Run anyway**. Download only from this project's GitHub releases and compare the file with `SHA256SUMS.txt`.

## Side by side with BatteryHub

PrayerBar uses its own window classes, mutex, registry key, folders and autostart entry, so it runs next to an installed BatteryHub without interfering.

## Build from source

Needs Windows and Rust (MSVC toolchain).

```
cargo build --release
set PB_PAYLOAD_DIR=%CD%\target\release
cargo build --release --manifest-path installer/Cargo.toml
```

The program is `target\release\prayerbar.exe`; the setup is `installer\target\release\PrayerBar-Setup.exe`. Tests: `cargo test --release --lib --bins`. Pushing a `v*` tag runs the release workflow, which publishes `PrayerBar.exe`, `PrayerBar-Setup-v<version>.exe` and `SHA256SUMS.txt`. The tag must equal the `VERSION` file with trailing `.0` parts removed (`0.1.0.0` is tagged `v0.1`), digits and dots only; the workflow fails otherwise.

## Diagnostics

- `PB_DEBUG` (any value): PrayerBar writes a diagnostic log to `%TEMP%\prayerbar.log`.
- `PB_SECOND_INSTANCE` (developers only): lets a second copy start next to a running one, for testing a build. Normally only one copy runs.

## Credits

- [BatteryHub](https://github.com/ferloom/Wireless-Device-Battery-Monitor) by ferloom, GPL-3.0-or-later (the base of this program).
- City data: GeoNames (geonames.org), CC BY 4.0.
- Prayer-time calculation: the `salah` crate, MIT, vendored in `vendor/salah`.
