<p align="center"><img src="res/prayerbar.png" width="112" alt="PrayerBar icon"></p>

<h1 align="center">PrayerBar</h1>

<p align="center"><b>Prayer times on the Windows taskbar.</b><br>
The next prayer and a countdown, right next to the notification area. Hover for today's prayers, click for settings.</p>

## Status

Work in progress. This is the first import: the program still contains BatteryHub's device code, which is being removed and replaced by prayer-time features.

## Credit and license

PrayerBar is a derivative work of [BatteryHub](https://github.com/ferloom/Wireless-Device-Battery-Monitor)
(`ferloom/Wireless-Device-Battery-Monitor`), itself a Rust recode of the C++ BatteryHub by krisgfx9.
The taskbar strip, hover card, installer and updater come from that project.

Licensed under the **GNU General Public License v3.0 or later** (see `LICENSE`). BatteryHub's copyright notices are kept.

## Data

City data (planned): derived from [GeoNames](https://www.geonames.org/), licensed CC BY 4.0. *(Attribution placeholder, to be completed when the data is bundled.)*

No telemetry. Your location never leaves your PC. The only network use is the optional update check against GitHub.

## Windows SmartScreen

PrayerBar is not code-signed, so Windows SmartScreen may show "Windows protected your PC" on first run. Choose **More info**, then **Run anyway**. Download only from this project's GitHub releases and compare the file with `SHA256SUMS.txt`.

## Side by side with BatteryHub

PrayerBar uses its own window classes, mutex, registry key, folders and autostart entry, so it runs next to an installed BatteryHub without interfering.

## Attributions

City data © GeoNames (geonames.org), CC BY 4.0.
