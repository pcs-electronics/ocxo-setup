# PCS Electronics OCXO

Desktop application to set up the PCS Electronics OCXO.

Repository: https://github.com/pcs-electronics/ocxo-setup

Prebuilt Windows and Linux binaries are available from the [latest release](https://github.com/pcs-electronics/ocxo-setup/releases/latest).

Note: this program was created with GPT-5.4.

## Overview

This repository contains a native Rust desktop controller for the PCS Electronics OCXO.

The application connects to the device over its CH552 virtual USB serial port, reads both saved profiles, edits three output frequencies for each profile, optionally edits the shared `OCXO module` frequency and both `PLL mult` values, selects which profile should be active after programming, and can reset the device to factory defaults.

It is built with:

- a native `eframe` window
- an immediate-mode `egui` interface
- Tokio for background async work
- `tokio-serial` for host-side USB serial transport

## Screenshots

### Linux

![Linux screenshot](images/screenshot-linux.png)

### Windows

![Windows screenshot](images/screenshot-windows.jpeg)

## Device Notes

- The target hardware is a low-noise, oven-stabilized 3-channel clock source covering roughly `330 kHz` to `330 MHz`.
- The device provides three independent PLL-synthesized outputs and an auxiliary `10 MHz` output.
- Outputs are `3.3 V CMOS` on SMA connectors.
- Power is supplied externally at `9-15 V DC`, around `1 A`; the device is not powered from USB.
- The control interface is a `USB 2.0 Type-C` virtual serial port and is described as compatible with Windows, macOS, and Linux.
- The controller application uses a fixed serial baud rate of `115200`.
- The hardware supports two saved frequency profiles that can also be switched with the device button.
- Factory default output frequencies are `40 MHz`, `25 MHz`, and `24 MHz`.
- Frequency settings are stored in non-volatile memory, so the device does not need a permanent PC connection after configuration.
- This app does not expose serial settings in the UI; it connects using the fixed device baud rate.

## Features

- Native `eframe` application shell
- `egui` interface with port selection and profile editors
- Tokio multi-thread runtime owned by the app
- Windows builds force the `wgpu` renderer backend for better driver compatibility
- Virtual USB serial port discovery through `tokio-serial`
- Auto-selects the CH55xduino USB serial device (`VID:1209 PID:c550`) after startup and refresh, and auto-connects to it on startup when detected
- Connect and disconnect from the device virtual serial port
- Shows the latest serial error text directly in the connection block for diagnostics
- Automatically reads the device profile data after a successful connection
- Two profile editors with three output-frequency inputs each
- Optional advanced view with editable global `OCXO module` frequency and per-profile `PLL mult` fields
- `Read` loads the two saved profiles from the device into the UI
- `Save` uploads both profiles and then issues `load`
- `Reset to factory defaults` restores the device factory defaults after a confirmation step
- Shared state updates pushed back to the UI with Tokio channels

## Tech Stack

- Rust 2024 edition
- Tokio
- tokio-serial
- egui
- eframe

## Quick Start

Requirements:

- Rust toolchain with Cargo
- On Linux, the native windowing stack required by `eframe`
- External `9-15 V` power for the device
- USB-C data connection to the CH552 virtual serial port

Run the app:

```bash
cargo run --bin ocxo-setup
```

Build a Linux release binary:

```bash
./build-linux.sh
```

Linux release output:

- `target/release/ocxo-setup`

Build a Windows release binary from Linux:

```bash
./build-windows.sh
```

Windows release output:

- `target/x86_64-pc-windows-gnu/release/ocxo-setup.exe`

Windows build prerequisites on Linux:

- Rust with the `x86_64-pc-windows-gnu` target available; the helper runs `rustup target add` automatically
- A MinGW-w64 GNU cross-toolchain
- On Ubuntu/Debian, the verified package set is `binutils-mingw-w64-x86-64`, `gcc-mingw-w64-x86-64-posix`, `mingw-w64-x86-64-dev`, `gcc-mingw-w64-base`, `gcc-mingw-w64-x86-64-posix-runtime`, and `mingw-w64-common`

This helper uses the `x86_64-pc-windows-gnu` target by default and expects MinGW-w64 to be available on the build machine `PATH`.

Common development commands:

```bash
cargo fmt
cargo check
cargo test
```

Typical device workflow:

1. Power the OCXO from its external supply.
2. Connect the device to the computer over USB-C.
3. Open this app. If the CH55xduino virtual serial device is present, it is selected automatically and the app attempts to connect to it on startup.
4. Press `Read` to fetch the currently stored profile frequencies from the device.
5. If needed, enable advanced settings to inspect or edit the `OCXO module` frequency and both profile `PLL mult` values.
6. Edit the six profile frequencies in the UI as needed.
7. Choose which saved profile should be active after programming.
8. Press `Save`.
9. The app uploads both profiles and issues `load`, after which the settings remain stored on the device.

## Architecture

The app currently follows a straightforward split:

- `src/main.rs` boots the native window and creates the app
- `src/app.rs` owns the structured profile editor UI and user-facing serial controls
- `src/serial.rs` owns serial port discovery, connection lifecycle, IO, and readback parsing
- The native binary target name is `ocxo-setup`
- Tokio tasks publish snapshots through `watch`
- UI actions send connection and command requests into Tokio through `mpsc`
- `Read` uses the device `dump` command and parses DataFlash to reconstruct the shared `OCXO module` frequency, both saved profiles, and both profile multipliers
- `Save` updates the shared `OCXO module` frequency, both profile multipliers, all six output frequencies, selects the requested active profile, and then issues `load`
- `Reset to factory defaults` sends `fact`, `load`, and `dump` after confirmation
- On Windows, the serial open path asserts `DTR`, keeps `RTS` best-effort, and tolerates transient overlapped-read `os error 995` instead of dropping the connection immediately

This keeps the `egui` update loop responsive while USB serial IO continues independently.

## Project Layout

```text
.
├── AGENTS.md
├── Cargo.lock
├── Cargo.toml
├── LICENSE
├── README.md
├── build-linux.sh
├── build-windows.sh
├── docs/
│   └── serial-protocol.md
└── src/
    ├── app.rs
    ├── main.rs
    └── serial.rs
```

## Roadmap

- Replace demo runtime state with real application state
- Move async services into dedicated modules
- Add configuration and persistence where needed
- Add tests around state transitions and service logic

## Development Notes

- `Cargo.lock` is tracked for reproducible application builds
- Keep UI code and async service code separated as the project grows
- See `docs/serial-protocol.md` for the CH552-derived serial command reference
- Hardware background source: https://www.pcs-electronics.com/shop/rigexpert-products/other-reu-rigexpert-products/ocxo-for-qo-100-3x-user-defined-frequencies-330khz-330mhz/
- Update this README when setup, architecture, or developer workflow changes

## License

MIT. See [LICENSE](LICENSE).
