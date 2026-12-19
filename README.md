# OpenLP-rs

A Rust rewrite of the core of [OpenLP](https://gitlab.com/openlp/openlp) (church presentation software) for **Windows, macOS and Linux**.

## Install
Download the file for your system from the [latest release](https://github.com/hansen1015/openlp-rs/releases/latest):

| System | File | How to run |
|---|---|---|
| Windows 10/11 | `openlp-rs-windows-x64.zip` | Unzip, double-click `openlp-rs.exe`. Needs the Microsoft WebView2 runtime (preinstalled on Windows 11). SmartScreen may warn because the app is unsigned: More info, then Run anyway. |
| macOS, Apple Silicon | `openlp-rs-macos-arm64.zip` | Unzip, drag `OpenLP-rs.app` to Applications. The app is unsigned, so the first time right-click it, choose Open, then Open (or run `xattr -dr com.apple.quarantine OpenLP-rs.app`). |
| macOS, Intel | `openlp-rs-macos-x64.zip` | Same as above. |
| Linux x64 | `openlp-rs-linux-x64.tar.gz` | `tar xzf openlp-rs-linux-x64.tar.gz`, then run `openlp-rs/openlp-rs`. Needs GTK 3 and WebKitGTK 4.1: on Debian/Ubuntu `sudo apt install libgtk-3-0 libwebkit2gtk-4.1-0`. |

Or build from source with a recent Rust toolchain: `cargo install --git https://github.com/hansen1015/openlp-rs` (Linux also needs the dev packages listed under Build).

## Features
- **Songs**: library with search; editor (`[V1]`/`[C]` markup, `[---]` slide breaks, verse order); import OpenLyrics and OpenSong, export OpenLyrics
- **Bibles**: import OSIS / OpenSong XML / CSV; look up references ("1 Cor 13:4-7", "Jude 5", "Gen 1:1-2:3") or search by text
- **Custom slides**, **Alerts**, **Images**, **Song usage** log (CSV export)
- **Audio and video**: plays in the output window (whatever the system web view can decode: mp4, webm, mov, mp3, wav, ogg and more; codec support differs per OS) with play / pause / stop / seek / volume / loop controls
- **PDF**: each page becomes a slide, rendered to an image (Windows' built-in PDF renderer on Windows, the pure-Rust `hayro` renderer on macOS and Linux) and fitted to the screen
- **Service list**: reorder, save/load as JSON, next/previous run across items
- **Output window**: a separate fullscreen window for the projector on the monitor you choose; blank to black / theme / desktop; alerts
- Library is stored in `%APPDATA%\OpenLP-rs` (Windows), `~/Library/Application Support/OpenLP-rs` (macOS) or `~/.local/share/OpenLP-rs` (Linux); set `OPENLP_RS_DATA` to use another folder

Keys: Left/Right (or PageUp/PageDown) change slides, `B` black, `T` theme, `D` desktop.
Command line: `openlp-rs [service.json] [--open-output] [--live N]`.

Not ported: PowerPoint/Impress presentations, OBS and Planning Center integration, projector (PJLink) control, the remote HTTP API, the theme editor.

## How it works
The control window is [egui](https://github.com/emilk/egui). The output window runs as a second process (`openlp-rs --output`) that hosts the system web view (WebView2 on Windows, WKWebView on macOS, WebKitGTK on Linux), which provides the media playback. On macOS and Linux the page and local media are served from a loopback HTTP server (`src/serve.rs`). The two talk over stdin/stdout.

## Build
```
cargo test --lib
cargo build --release      # target/release/openlp-rs (.exe on Windows)
```
Linux build packages (Debian/Ubuntu): `sudo apt install build-essential libwebkit2gtk-4.1-dev libgtk-3-dev libxkbcommon-dev libxkbcommon-x11-dev libwayland-dev libgl1-mesa-dev`.

Releases are built by GitHub Actions: pushing a tag like `v0.1.0` builds all platforms and publishes the release.

## Layout
- `src/songs.rs`, `src/bibles.rs`, `src/core.rs` - data model and logic (unit tested)
- `src/storage.rs` - saving the library
- `src/pdf.rs` - PDF page counting and rendering (Windows.Data.Pdf / hayro)
- `src/serve.rs` - loopback media server for macOS and Linux
- `src/output.rs` - output window process and its protocol
- `src/ui.rs` - control window
