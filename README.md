# OpenLP-rs

A Rust rewrite of the core of [OpenLP](https://gitlab.com/openlp/openlp) (church presentation software), for **Windows**.

## Features
- **Songs**: library with search; editor (`[V1]`/`[C]` markup, `[---]` slide breaks, verse order); import OpenLyrics and OpenSong, export OpenLyrics
- **Bibles**: import OSIS / OpenSong XML / CSV; look up references ("1 Cor 13:4-7", "Jude 5", "Gen 1:1-2:3") or search by text
- **Custom slides**, **Alerts**, **Images**, **Song usage** log (CSV export)
- **Audio and video**: plays in the output window (mp4, mkv, webm, mov, wmv, mp3, wav, ogg, ... whatever Windows/WebView2 can decode) with play / pause / stop / seek / volume / loop controls
- **PDF**: each page becomes a slide, rendered with Windows' built-in PDF renderer and fitted to the screen
- **Service list**: reorder, save/load as JSON, next/previous run across items
- **Output window**: a separate fullscreen window for the projector on the monitor you choose; blank to black / theme / desktop; alerts
- Library is stored in `%APPDATA%\OpenLP-rs`

Keys: Left/Right (or PageUp/PageDown) change slides, `B` black, `T` theme, `D` desktop.
Command line: `openlp-rs [service.json] [--open-output] [--live N]`.

Not ported: PowerPoint/Impress presentations, OBS and Planning Center integration, projector (PJLink) control, the remote HTTP API, the theme editor.

## How it works
The control window is [egui](https://github.com/emilk/egui). The output window runs as a second process (`openlp-rs --output`) that hosts a WebView2 page (the Edge engine that ships with Windows 11 / Edge), which provides the media playback. The two talk over stdin/stdout.

## Build
```
cargo test --lib
cargo build --release      # target/release/openlp-rs.exe
```
Needs the Microsoft WebView2 runtime (preinstalled on Windows 11).

## Layout
- `src/songs.rs`, `src/bibles.rs`, `src/core.rs` - data model and logic (unit tested)
- `src/storage.rs` - saving the library
- `src/pdf.rs` - PDF page counting and rendering (Windows.Data.Pdf)
- `src/output.rs` - output window process and its protocol
- `src/ui.rs` - control window
