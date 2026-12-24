<p align="center">
  <a href="https://wattglass.voidflare.app">
    <img src="docs/img/logo.svg" alt="Wattglass by voidflare" width="360">
  </a>
</p>

<h3 align="center">How much your PC is drawing, written on your desktop.</h3>

<p align="center"><b>A glass widget for Windows and Linux: the watts right now, the kWh and euros of today and of the month, at the price taken from your electricity bill.</b></p>

<p align="center"><sub>This repository and <a href="https://wattglass.voidflare.app">wattglass.voidflare.app</a> are Wattglass's only official homes.</sub></p>

<p align="center">
  <!-- The project -->
  <a href="https://github.com/Flaeren/wattglass/releases/latest"><img src="https://img.shields.io/github/v/release/Flaeren/wattglass?sort=semver&color=1d8fe0" alt="Latest release"></a>
  <a href="https://github.com/Flaeren/wattglass/actions/workflows/ci.yml"><img src="https://github.com/Flaeren/wattglass/actions/workflows/ci.yml/badge.svg?branch=main" alt="Build and tests"></a>
  <img src="https://img.shields.io/badge/platform-Windows%2011%20%7C%20Linux-1f2937.svg" alt="Platform: Windows 11, Linux">
  <img src="https://img.shields.io/badge/made%20with-Rust%20%2B%20Tauri-1f2937.svg" alt="Made with Rust and Tauri">
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-1d8fe0.svg" alt="License: MIT"></a>
  <br>
  <!-- What it promises -->
  <img src="https://img.shields.io/badge/telemetry-none-0f766e.svg" alt="No telemetry">
  <img src="https://img.shields.io/badge/account-none-0f766e.svg" alt="No account">
  <img src="https://img.shields.io/badge/your%20data-stays%20on%20your%20PC-0f766e.svg" alt="Your data stays on your PC">
</p>

<p align="center">
  <a href="#principles">Principles</a> ·
  <a href="#quick-start">Quick start</a> ·
  <a href="#what-it-shows">What it shows</a> ·
  <a href="#how-accurate-it-is">How accurate it is</a> ·
  <a href="#how-it-works">How it works</a> ·
  <a href="#roadmap">Roadmap</a> ·
  <a href="#system-requirements">Requirements</a> ·
  <a href="#build-from-source">Build</a> ·
  <a href="#contributing">Contributing</a> ·
  <a href="#licence">Licence</a>
</p>

<p align="center">
  <img src="docs/img/widget.png" alt="The Wattglass widget: processor, graphics card and memory above; 212 watts, today's and this month's kWh and euros below (example figures)" width="432">
</p>

**Wattglass** (by voidflare) sits on your desktop and tells you how much your computer draws while you use it. It adds up processor, graphics card, monitors and the rest of the PC, keeps a day-by-day history and turns it into money using what one more kWh costs on your bill. It is written in Rust with Tauri.

<p align="center">
  <img src="docs/img/memory.gif" alt="Clicking Memory opens the list of programs using it; the red cross asks Close?, and Force close? if the program stays open (example figures)" width="432">
</p>

> **Status:** young. The interface is in **Italian and English**; bill reading is made for **Italian electricity bills**. The programs are not code-signed yet, so Windows SmartScreen may warn on first run (see Quick start). The pictures on this page use example figures.

## Principles

- **Your data stays on your PC.** Bill, history and settings never leave the computer. No account, no telemetry.
- **Network requests are declared.** Wattglass asks GitHub whether there is a new version (shortly after start and every six hours) and, if there is one, installs it by itself. If you set up a smart plug, it queries it on your home network. Nothing else.
- **Updates are signed.** An update that fails the signature check is not installed.
- **An estimate is called an estimate.** What is measured and what is calculated is spelled out below.
- **It has to be cheap to run.** No endless animations in the widget.

## Quick start

1. Download `Wattglass_<version>_x64-setup.exe` from the [Releases](../../releases/latest) page.
2. Run it. If SmartScreen warns you: *More info*, then *Run anyway*. It installs for your user only.
3. The widget appears at the bottom right. The icon in the notification area opens the settings.
4. In *Impostazioni* (settings), load your bill (PDF, photo, or Italian electronic invoice XML/P7M) or type the price by hand.

Updates arrive on their own: the widget closes, updates and starts again. You can check by hand in the settings, under *Updates*.

### On Linux

1. Download `Wattglass_<version>_amd64.AppImage`, make it executable and run it.
2. To read scanned or photographed bills: `sudo apt install tesseract-ocr tesseract-ocr-ita poppler-utils`.
3. For real processor watts the RAPL sensor must be readable: instructions in [`linux/99-wattglass-rapl.rules`](linux/99-wattglass-rapl.rules). Without it the processor is estimated.

The AppImage is built on Ubuntu 22.04 and updates itself; a copy you compile yourself only tells you that a new version is out. The widget has been tried on Linux Mint, compiled on that machine; the AppImage has not been tried there yet.

## What it shows

| Panel | What is in it |
|---|---|
| Power | Watts right now, recent graph, cost per hour and price per kWh |
| Today and month | kWh and euros; share of your monthly budget, if you set one |
| Outlook | End-of-month projection, peak day, energy used with the screens off |
| Performance | Processor load and clock, graphics card load and temperature, memory |
| Memory and CPU | Click *Memoria* or *CPU*: the programs using the most of it. On Windows with a cross to close them |
| History | Last 14 days in the settings, CSV export |

**Closing a program.** The cross asks for confirmation, then sends the normal close request, so the program can let you save. If it stays open, *Forza chiusura?* (force close) appears: forcing it loses unsaved work. System programs have no cross.

## How accurate it is

| Component | Where the number comes from |
|---|---|
| NVIDIA graphics card | Watts read from the card |
| AMD graphics card (Linux) | Read from the system, if the card exposes them |
| Processor, Linux | Read from the RAPL sensor, with the rule installed |
| Processor, Windows | Estimated from model and load |
| Monitors | Estimated from the declared size; you can type the real watts |
| Motherboard, memory, disks | A fixed value you can change |

Without accessories the typical error is 20–30%. For a measured number you need a smart plug: only **Shelly** plugs are supported for now (Gen1, Gen2, Gen3, Mini PM). If the plug does not answer, Wattglass falls back to the estimate and says so.

**The price.** From your bill Wattglass works out what one more kWh costs: energy charge, excise duty and VAT. Fixed charges are paid even with the PC off, so they are left out. Different prices for the Italian time bands F1, F2 and F3 are supported. Bill reading has been tried live on an Enel bill: with other suppliers check the figures, which you can correct before using them.

## How it works

- **One reading per second.** If more than five seconds pass between two readings the PC was asleep, and that time is not counted.
- **The glass** is not a system effect: it is your desktop wallpaper, blurred and rebuilt by the widget. With *always on top* it turns solid dark.
- **Your data** is in `%APPDATA%\Wattglass\` (Linux: `~/.config/Wattglass/`).
- **Updates.** The widget reads `latest.json` from the latest release of this repository, downloads the new version, verifies its signature, saves your history, installs and restarts.

## Roadmap

| Done | Next |
|---|---|
| ✅ Windows and Linux | 🔜 More languages |
| ✅ Price taken from the bill | 🔜 Code signing, so Windows stops warning |
| ✅ Memory and CPU lists, closing programs | 🔜 Trying the AppImage on Linux Mint |
| ✅ Projection, budget, CSV export |  |
| ✅ Automatic updates |  |
| ✅ Italian and English interface |  |

## System requirements

- Windows 11, 64-bit (not tried on Windows 10), with WebView2, normally already there.
- Or Linux, 64-bit x86, Ubuntu 22.04 / Linux Mint 21 or newer.
- A few MB of disk space (the Windows installer is about 3.5 MB).

## Build from source

You need the Rust toolchain. On Linux also the packages listed in [`.github/workflows/ci.yml`](.github/workflows/ci.yml).

```sh
cd src-tauri
cargo test
cargo build --release
```

```
src-tauri/
  src/
    engine.rs     one sample per second, estimate, kWh and euros
    sensors/      processor, graphics card, memory, monitors (Windows and Linux)
    tariff.rs     time bands and bill reading
    invoice.rs    Italian electronic invoices (XML, P7M)
    ocr/          scanned and photographed bills
    backdrop/     the glass: the blurred wallpaper
    memory.rs     who is using the memory
    cpu.rs        who is using the processor
    close.rs      what may be closed, and how
    shelly.rs     smart plug
    updater.rs    automatic updates
    platform/     what differs between Windows and Linux
ui/               the widget and the settings, plain HTML, CSS and JavaScript
linux/            the rule for the processor power sensor
docs/             pictures for this page, and the script that makes them
```

Releases are built by [`.github/workflows/release.yml`](.github/workflows/release.yml) when a `v*` tag is pushed.

## Contributing

Bug reports, readings of bills from other suppliers and tests on different hardware are welcome. See [CONTRIBUTING.md](CONTRIBUTING.md); for security issues, [SECURITY.md](SECURITY.md). **Never attach your bill to a public report.** If Wattglass is useful to you, a star on GitHub helps other people find it.

## Licence

[MIT](LICENSE).

---

<p align="center"><sub>Made by Gabriele Denaro · <a href="https://github.com/Flaeren">GitHub: Flaeren</a> · <a href="https://gabrieledenaro.com">gabrieledenaro.com</a><br>Made with Rust and Tauri</sub></p>
