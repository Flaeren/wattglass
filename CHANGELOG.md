# Changelog

All notable changes to Wattglass are listed here. The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/).

## [Unreleased]

## [0.4.1] - 2026-12-24

### Added

- After an update the widget says which version it moved to, for a few seconds, in place of the hourly cost.
- If checking or installing has been failing for seven days or more, the widget says so once after start and points to the settings.

## [0.4.0] - 2026-12-24

### Added

- English interface, next to Italian. Wattglass follows the language of the system; you can fix it in the settings. Bill reading is still made for Italian bills.
- *Updates* in the settings: the version you are running, the result of the last check and a *Check now* button. A notice appears on the widget while a new version is being installed or is waiting.
- The CSV export follows the language (`,` and decimal point in English).

### Changed

- On Linux only the AppImage updates itself. A copy compiled by hand is no longer overwritten: it tells you there is a new version and opens the download page.
- The Windows installer speaks Italian and English.

## [0.3.0] - 2026-12-09

### Added

- Click *CPU* in the widget: the programs using the processor right now, in percent of all cores, as in Task Manager. Same list as the memory one, with the cross to close them on Windows.

## [0.2.1] - 2026-12-05

First update delivered automatically. No changes in the widget.

## [0.2.0] - 2026-12-05

First public release.

### Added

- Automatic, signed updates from GitHub releases.
- Windows installer and Linux AppImage.

### Fixed

- Clicking the red cross in the memory list closed the list instead of asking to close the program.
