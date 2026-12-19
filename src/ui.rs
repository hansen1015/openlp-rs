//! egui control window.

use eframe::egui::{self, Align, Align2, Color32, FontId, Rect, RichText, Sense, Vec2};
use openlp_rs::bibles::{self, BVerse};
use openlp_rs::core::{Blank, Core, CustomSlide, Kind, OutputState, ServiceItem};
use openlp_rs::output;
use openlp_rs::pdf;
use openlp_rs::songs::{self, Song};
use openlp_rs::storage;
use std::collections::HashMap;
use std::io::{BufRead, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

pub fn run() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_inner_size([1400.0, 820.0]).with_title("OpenLP-rs"),
        ..Default::default()
    };
    eframe::run_native(
        "OpenLP-rs",
        options,
        Box::new(|cc| {
            let _ = cc;
            Ok(Box::new(App::with_args(std::env::args().skip(1).collect())))
        }),
    )
}

// ------------------------------------------------------------------ preview rendering

fn rgb(c: [u8; 3]) -> Color32 {
    Color32::from_rgb(c[0], c[1], c[2])
}

fn layout_centered(painter: &egui::Painter, text: &str, size: f32, color: Color32, wrap: f32) -> std::sync::Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::simple(text.to_string(), FontId::proportional(size), color, wrap);
    job.halign = Align::Center;
    painter.layout_job(job)
}

/// Draw a small preview of an output frame. Video and PDF content is shown as a placeholder;
/// the real output window renders them.
fn draw_frame(ui: &mut egui::Ui, rect: Rect, st: &OutputState, tex: Option<(egui::TextureId, Vec2)>) {
    let painter = ui.painter_at(rect);
    let fill = match st.blank {
        Blank::Black => Color32::BLACK,
        Blank::Desktop => Color32::from_gray(35),
        _ => rgb(st.settings.bg_color),
    };
    painter.rect_filled(rect, 0.0, fill);
    let scale = rect.height() / 1080.0;
    let color = rgb(st.settings.text_color);
    if st.blank == Blank::Off {
        if let Some((id, size)) = tex {
            let k = (rect.width() / size.x).min(rect.height() / size.y);
            let fit = Rect::from_center_size(rect.center(), size * k);
            painter.image(id, fit, Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), Color32::WHITE);
        }
        let placeholder = match (&st.media, &st.pdf) {
            (Some(m), _) => Some(format!("VIDEO / AUDIO\n{}", m.rsplit(['\\', '/']).next().unwrap_or(m))),
            (_, Some((p, n))) => Some(format!("PDF page {n}\n{}", p.rsplit(['\\', '/']).next().unwrap_or(p))),
            _ => None,
        };
        if let Some(t) = placeholder {
            painter.text(rect.center(), Align2::CENTER_CENTER, t, FontId::proportional(rect.height() * 0.1), Color32::LIGHT_GRAY);
        }
        if !st.text.is_empty() {
            let mut size = st.settings.font_size * scale;
            let galley = loop {
                let g = layout_centered(&painter, &st.text, size, color, rect.width() * 0.9);
                if g.rect.height() <= rect.height() * 0.8 || size < 5.0 {
                    break g;
                }
                size *= 0.9;
            };
            painter.galley(rect.center() - galley.rect.center().to_vec2(), galley, color);
        }
        if !st.footer.is_empty() {
            let g = layout_centered(&painter, &st.footer, (st.settings.font_size * 0.4).max(14.0) * scale, color.gamma_multiply(0.8), rect.width() * 0.95);
            let anchor = egui::pos2(rect.center().x, rect.bottom() - 10.0 * scale.max(0.3));
            painter.galley(anchor - egui::vec2(g.rect.center().x, g.rect.bottom()), g, color);
        }
    }
    if let Some(alert) = &st.alert {
        let bar = Rect::from_min_size(rect.min, Vec2::new(rect.width(), (rect.height() * 0.12).max(16.0)));
        painter.rect_filled(bar, 0.0, Color32::from_rgb(180, 30, 30));
        painter.text(bar.center(), Align2::CENTER_CENTER, alert, FontId::proportional(bar.height() * 0.55), Color32::WHITE);
    }
}

fn aspect_rect(ui: &mut egui::Ui, width: f32) -> Rect {
    ui.allocate_exact_size(Vec2::new(width, width * 9.0 / 16.0), Sense::hover()).0
}

// ------------------------------------------------------------------ output process

struct MediaStatus {
    time: f64,
    duration: f64,
    paused: bool,
    volume: f64,
    looping: bool,
    at: Instant,
}

struct OutputProc {
    child: Child,
    stdin: ChildStdin,
    rx: Receiver<String>,
}

impl OutputProc {
    fn start() -> std::io::Result<OutputProc> {
        let mut child = Command::new(std::env::current_exe()?)
            .arg("--output")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        let stdin = child.stdin.take().expect("piped stdin");
        let stdout = child.stdout.take().expect("piped stdout");
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            for line in std::io::BufReader::new(stdout).lines().map_while(Result::ok) {
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
        Ok(OutputProc { child, stdin, rx })
    }

    fn send(&mut self, line: &str) -> bool {
        writeln!(self.stdin, "{line}").and_then(|_| self.stdin.flush()).is_ok()
    }

    fn alive(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }
}

impl Drop for OutputProc {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

// ------------------------------------------------------------------ app

#[derive(PartialEq, Clone, Copy)]
enum Tab {
    Songs,
    Bibles,
    Custom,
    Media,
    Alerts,
    Usage,
    Settings,
}

enum BibleResult {
    None,
    Passage(ServiceItem),
    Verses(Vec<BVerse>),
}

struct App {
    core: Core,
    dir: PathBuf,
    saved_rev: u64,
    last_save: Instant,
    output: Option<OutputProc>,
    last_sent: u64,
    monitors: Vec<String>,
    media: Option<MediaStatus>,
    tab: Tab,
    status: String,
    song_search: String,
    selected_song: Option<i64>,
    song_edit: Option<Song>,
    authors_text: String,
    bible_sel: String,
    bible_query: String,
    bible_import_name: String,
    bible_result: BibleResult,
    custom_edit: Option<CustomSlide>,
    selected_custom: Option<i64>,
    selected_service: Option<usize>,
    alert_text: String,
    /// Rendered PDF pages: (path, page) -> PNG path (None if rendering failed).
    pdf_cache: HashMap<(String, u32), Option<String>>,
    /// Preview textures for image files (None if the file could not be decoded).
    textures: HashMap<String, Option<egui::TextureHandle>>,
}

fn pick_one(filter_name: &str, exts: &[&str]) -> Option<PathBuf> {
    rfd::FileDialog::new().add_filter(filter_name, exts).pick_file()
}

fn pick_many(filter_name: &str, exts: &[&str]) -> Vec<PathBuf> {
    rfd::FileDialog::new().add_filter(filter_name, exts).pick_files().unwrap_or_default()
}

fn read_text(p: &std::path::Path) -> Result<String, String> {
    let bytes = std::fs::read(p).map_err(|e| format!("{}: {e}", p.display()))?;
    Ok(String::from_utf8_lossy(&bytes).trim_start_matches('\u{feff}').to_string())
}

fn stem(p: &std::path::Path) -> String {
    p.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default()
}

impl App {
    /// Command line: `openlp-rs [service.json] [--open-output] [--live N]` (N is 1-based).
    fn with_args(args: Vec<String>) -> App {
        let mut app = App::new();
        let mut live: Option<usize> = None;
        let mut open_output = false;
        let mut it = args.into_iter();
        while let Some(a) = it.next() {
            match a.as_str() {
                "--open-output" => open_output = true,
                "--live" => live = it.next().and_then(|n| n.parse().ok()),
                path if !path.starts_with("--") => {
                    match read_text(std::path::Path::new(path)).and_then(|t| app.core.service_from_json(&t).map_err(|e| format!("{e:#}"))) {
                        Ok(n) => app.status = format!("Opened {path} ({n} items)."),
                        Err(e) => app.status = format!("Could not open {path}: {e}"),
                    }
                }
                _ => {}
            }
        }
        if open_output {
            app.open_output();
        }
        if let Some(n) = live.filter(|n| *n >= 1) {
            app.core.go_live_service(n - 1);
            app.selected_service = Some(n - 1);
        }
        app
    }

    fn new() -> App {
        let dir = storage::data_dir();
        let mut core = Core::new();
        let mut status = "Welcome to OpenLP-rs. Add songs or import a Bible to get started.".to_string();
        match storage::load(&dir, &mut core) {
            Ok(()) => {
                if !core.lib.songs.is_empty() || !core.bibles.is_empty() {
                    status = format!("Library loaded from {}", dir.display());
                }
            }
            Err(e) => status = format!("Could not load the library: {e:#}"),
        }
        let bible_sel = core.bibles.first().map(|b| b.name.clone()).unwrap_or_default();
        let saved_rev = core.revision;
        App {
            core,
            dir,
            saved_rev,
            last_save: Instant::now(),
            output: None,
            last_sent: u64::MAX,
            monitors: Vec::new(),
            media: None,
            tab: Tab::Songs,
            status,
            song_search: String::new(),
            selected_song: None,
            song_edit: None,
            authors_text: String::new(),
            bible_sel,
            bible_query: String::new(),
            bible_import_name: String::new(),
            bible_result: BibleResult::None,
            custom_edit: None,
            selected_custom: None,
            selected_service: None,
            alert_text: String::new(),
            pdf_cache: HashMap::new(),
            textures: HashMap::new(),
        }
    }

    /// Load (and cache) a downscaled preview texture for an image file.
    fn texture(&mut self, ctx: &egui::Context, path: &Option<String>) -> Option<(egui::TextureId, Vec2)> {
        let path = path.as_ref()?;
        if !self.textures.contains_key(path) {
            if self.textures.len() > 40 {
                self.textures.clear();
            }
            let tex = match image::open(path) {
                Ok(img) => {
                    let img = img.thumbnail(960, 540).to_rgba8();
                    let size = [img.width() as usize, img.height() as usize];
                    let color = egui::ColorImage::from_rgba_unmultiplied(size, img.as_raw());
                    Some(ctx.load_texture(path.clone(), color, egui::TextureOptions::LINEAR))
                }
                Err(e) => {
                    self.status = format!("Cannot show image {path}: {e}");
                    None
                }
            };
            self.textures.insert(path.clone(), tex);
        }
        self.textures.get(path)?.as_ref().map(|t| (t.id(), t.resolution_vec2()))
    }

    /// Turn a PDF page into an image so it can be previewed and shown fitted on the output.
    fn resolve_pdf(&mut self, st: &mut OutputState) {
        let Some((path, page)) = st.pdf.clone() else { return };
        let key = (path.clone(), page);
        if !self.pdf_cache.contains_key(&key) {
            let dir = std::env::temp_dir().join("openlp-rs").join("pdf");
            let res = pdf::render_page(&path, page, 1920, &dir);
            if let Err(e) = &res {
                self.status = format!("Could not render PDF page {page}: {e:#}");
            }
            self.pdf_cache.insert(key.clone(), res.ok().map(|p| p.to_string_lossy().to_string()));
        }
        if let Some(Some(png)) = self.pdf_cache.get(&key) {
            st.image = Some(png.clone());
            st.pdf = None;
        }
    }

    fn save_now(&mut self) {
        match storage::save(&self.dir, &self.core) {
            Ok(()) => self.saved_rev = self.core.revision,
            Err(e) => self.status = format!("Saving failed: {e:#}"),
        }
        self.last_save = Instant::now();
    }

    // ---------------------------------------------------------------- output window

    fn open_output(&mut self) {
        if self.output.as_mut().is_some_and(|o| o.alive()) {
            return;
        }
        match OutputProc::start() {
            Ok(mut o) => {
                let s = &self.core.lib.settings;
                o.send(&output::place_message(s.output_monitor, s.output_fullscreen));
                self.output = Some(o);
                self.last_sent = u64::MAX;
                self.status = "Output window opened. Double-click it to toggle fullscreen.".into();
            }
            Err(e) => self.status = format!("Could not start the output window: {e}"),
        }
    }

    fn close_output(&mut self) {
        self.output = None;
        self.media = None;
    }

    fn send_cmd(&mut self, cmd: &str, val: f64) {
        if let Some(o) = &mut self.output {
            o.send(&output::cmd_message(cmd, val));
        }
    }

    fn pump_output(&mut self) {
        let mut dead = false;
        let mut lines = Vec::new();
        if let Some(o) = &mut self.output {
            if !o.alive() {
                dead = true;
            }
            while let Ok(l) = o.rx.try_recv() {
                lines.push(l);
            }
        }
        for l in lines {
            let Ok(v) = serde_json::from_str::<serde_json::Value>(&l) else { continue };
            match v["type"].as_str() {
                Some("monitors") => {
                    self.monitors = v["names"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default();
                }
                Some("status") => {
                    self.media = Some(MediaStatus {
                        time: v["time"].as_f64().unwrap_or(0.0),
                        duration: v["duration"].as_f64().unwrap_or(0.0),
                        paused: v["paused"].as_bool().unwrap_or(true),
                        volume: v["volume"].as_f64().unwrap_or(1.0),
                        looping: v["loop"].as_bool().unwrap_or(false),
                        at: Instant::now(),
                    });
                }
                Some("fullscreen") => {
                    self.core.lib.settings.output_fullscreen = v["on"].as_bool().unwrap_or(false);
                }
                _ => {}
            }
        }
        if dead {
            self.close_output();
            self.status = "Output window closed.".into();
        }
        if let Some(m) = &self.media {
            if m.at.elapsed() > Duration::from_secs(2) {
                self.media = None;
            }
        }
        if self.core.revision != self.last_sent {
            let mut st = self.core.output_state();
            self.resolve_pdf(&mut st);
            let msg = output::state_message(&st);
            if let Some(o) = &mut self.output {
                o.send(&msg);
            }
            self.last_sent = self.core.revision;
        }
    }

    // ---------------------------------------------------------------- helpers

    fn add_item(&mut self, item: anyhow::Result<ServiceItem>, live: bool) {
        match item {
            Ok(it) => {
                let title = it.title.clone();
                let idx = self.core.service_add(it);
                self.selected_service = Some(idx);
                if live {
                    self.core.go_live_service(idx);
                } else {
                    self.core.set_preview(idx);
                }
                self.status = format!("Added '{title}' to the service.");
            }
            Err(e) => self.status = format!("{e:#}"),
        }
    }

    fn keyboard(&mut self, ctx: &egui::Context) {
        if ctx.egui_wants_keyboard_input() {
            return;
        }
        use egui::Key::*;
        let (next, prev, black, theme, desktop) = ctx.input(|i| {
            (
                i.key_pressed(ArrowRight) || i.key_pressed(PageDown) || i.key_pressed(ArrowDown),
                i.key_pressed(ArrowLeft) || i.key_pressed(PageUp) || i.key_pressed(ArrowUp),
                i.key_pressed(B) || i.key_pressed(Period),
                i.key_pressed(T),
                i.key_pressed(D),
            )
        });
        if next {
            self.core.next();
        }
        if prev {
            self.core.previous();
        }
        if black {
            self.core.toggle_blank(Blank::Black);
        }
        if theme {
            self.core.toggle_blank(Blank::Theme);
        }
        if desktop {
            self.core.toggle_blank(Blank::Desktop);
        }
    }

    fn open_service(&mut self) {
        if let Some(p) = pick_one("Service", &["json", "osj"]) {
            match read_text(&p).and_then(|t| self.core.service_from_json(&t).map_err(|e| format!("{e:#}"))) {
                Ok(n) => self.status = format!("Loaded service with {n} item(s)."),
                Err(e) => self.status = format!("Could not open service: {e}"),
            }
        }
    }

    fn save_service(&mut self) {
        if let Some(p) = rfd::FileDialog::new().add_filter("Service", &["json"]).set_file_name("service.json").save_file() {
            self.status = match std::fs::write(&p, self.core.service_to_json()) {
                Ok(()) => format!("Saved service to {}", p.display()),
                Err(e) => format!("Could not save service: {e}"),
            };
        }
    }

    // ---------------------------------------------------------------- top bar

    fn top_bar(&mut self, ui: &mut egui::Ui) {
        egui::Panel::top("top").show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.heading("OpenLP-rs");
                ui.separator();
                if ui.button("New service").clicked() {
                    self.core.service_clear();
                    self.selected_service = None;
                }
                if ui.button("Open service...").clicked() {
                    self.open_service();
                }
                if ui.button("Save service...").clicked() {
                    self.save_service();
                }
                ui.separator();
                let running = self.output.is_some();
                if ui.button(if running { "Close output window" } else { "Open output window" }).clicked() {
                    if running {
                        self.close_output();
                    } else {
                        self.open_output();
                    }
                }
                ui.separator();
                ui.label("Keys: Left/Right slides, B black, T theme, D desktop");
            });
        });
        egui::Panel::bottom("status").show(ui, |ui| {
            ui.label(&self.status);
        });
    }

    // ---------------------------------------------------------------- library

    fn library(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            for (t, name) in [
                (Tab::Songs, "Songs"),
                (Tab::Bibles, "Bibles"),
                (Tab::Custom, "Custom"),
                (Tab::Media, "Media/PDF"),
                (Tab::Alerts, "Alerts"),
                (Tab::Usage, "Song usage"),
                (Tab::Settings, "Settings"),
            ] {
                ui.selectable_value(&mut self.tab, t, name);
            }
        });
        ui.separator();
        match self.tab {
            Tab::Songs => self.songs_tab(ui),
            Tab::Bibles => self.bibles_tab(ui),
            Tab::Custom => self.custom_tab(ui),
            Tab::Media => self.media_tab(ui),
            Tab::Alerts => self.alerts_tab(ui),
            Tab::Usage => self.usage_tab(ui),
            Tab::Settings => self.settings_tab(ui),
        }
    }

    fn media_tab(&mut self, ui: &mut egui::Ui) {
        ui.label("Audio and video play in the output window. PDFs show one page per slide.");
        ui.add_space(6.0);
        let mut add: Option<anyhow::Result<ServiceItem>> = None;
        if ui.button("Add audio / video...").clicked() {
            let files = pick_many("Media", &["mp4", "m4v", "mkv", "webm", "mov", "avi", "wmv", "mp3", "wav", "ogg", "m4a", "flac", "aac"]);
            for f in files {
                let item = self.core.media_item(&f.to_string_lossy());
                self.add_item(Ok(item), false);
            }
        }
        if ui.button("Add PDF...").clicked() {
            if let Some(f) = pick_one("PDF", &["pdf"]) {
                match pdf::page_count(&f.to_string_lossy()) {
                    Ok(n) => add = Some(self.core.pdf_item(&f.to_string_lossy(), n)),
                    Err(e) => self.status = format!("Could not read the PDF: {e:#}"),
                }
            }
        }
        if ui.button("Add images...").clicked() {
            for f in pick_many("Images", &["png", "jpg", "jpeg", "gif", "webp", "bmp"]) {
                let item = self.core.image_item(&f.to_string_lossy());
                self.add_item(Ok(item), false);
            }
        }
        if let Some(item) = add {
            self.add_item(item, false);
        }
    }

    fn songs_tab(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.add(egui::TextEdit::singleline(&mut self.song_search).hint_text("Search title, author or lyrics").desired_width(180.0));
            if ui.button("New").clicked() {
                self.authors_text.clear();
                self.song_edit = Some(Song { lyrics: "[V1]\n".into(), ..Default::default() });
            }
            if ui.button("Import...").on_hover_text("OpenLyrics or OpenSong XML files").clicked() {
                let (mut ok, mut bad) = (0, Vec::new());
                for f in pick_many("Song files", &["xml", "ol", "txt"]) {
                    match read_text(&f).and_then(|t| self.core.import_song(&t).map_err(|e| format!("{e:#}"))) {
                        Ok(_) => ok += 1,
                        Err(e) => bad.push(format!("{}: {e}", f.file_name().unwrap_or_default().to_string_lossy())),
                    }
                }
                self.status = format!("Imported {ok} song(s).{}", if bad.is_empty() { String::new() } else { format!(" Failed: {}", bad.join("; ")) });
            }
        });
        let results: Vec<(i64, String)> = self
            .core
            .search_songs(&self.song_search)
            .iter()
            .map(|s| (s.id, format!("{}{}", s.title, if s.authors.is_empty() { String::new() } else { format!("  -  {}", s.authors.join(", ")) })))
            .collect();
        let mut add: Option<(i64, bool)> = None;
        egui::ScrollArea::vertical().id_salt("songs").max_height((ui.available_height() - 70.0).max(80.0)).show(ui, |ui| {
            for (id, label) in &results {
                let r = ui.selectable_label(self.selected_song == Some(*id), label);
                if r.clicked() {
                    self.selected_song = Some(*id);
                }
                if r.double_clicked() {
                    add = Some((*id, false));
                }
            }
            if results.is_empty() {
                ui.weak("No songs. Create one with New or import OpenLyrics/OpenSong files.");
            }
        });
        ui.horizontal_wrapped(|ui| {
            let sel = self.selected_song;
            ui.add_enabled_ui(sel.is_some(), |ui| {
                if ui.button("Add to service").clicked() {
                    add = sel.map(|i| (i, false));
                }
                if ui.button("Go live").clicked() {
                    add = sel.map(|i| (i, true));
                }
                if ui.button("Edit").clicked() {
                    if let Some(s) = sel.and_then(|i| self.core.song(i)).cloned() {
                        self.authors_text = s.authors.join(", ");
                        self.song_edit = Some(s);
                    }
                }
                if ui.button("Export").clicked() {
                    if let Some(s) = sel.and_then(|i| self.core.song(i)).cloned() {
                        if let Some(p) = rfd::FileDialog::new().set_file_name(format!("{}.xml", s.title)).save_file() {
                            self.status = match std::fs::write(&p, songs::to_openlyrics(&s)) {
                                Ok(()) => format!("Exported to {}", p.display()),
                                Err(e) => format!("Export failed: {e}"),
                            };
                        }
                    }
                }
                if ui.button("Delete").clicked() {
                    if let Some(i) = sel {
                        self.core.delete_song(i);
                        self.selected_song = None;
                    }
                }
            });
        });
        if let Some((id, live)) = add {
            let item = self.core.song_item(id);
            self.add_item(item, live);
        }
    }

    fn song_editor(&mut self, ctx: &egui::Context) {
        let Some(mut song) = self.song_edit.take() else { return };
        let mut keep = true;
        let mut save = false;
        egui::Window::new("Song editor").collapsible(false).default_width(480.0).show(ctx, |ui| {
            egui::Grid::new("song_grid").num_columns(2).show(ui, |ui| {
                ui.label("Title");
                ui.text_edit_singleline(&mut song.title);
                ui.end_row();
                ui.label("Alternate title");
                ui.text_edit_singleline(&mut song.alternate_title);
                ui.end_row();
                ui.label("Authors");
                ui.text_edit_singleline(&mut self.authors_text);
                ui.end_row();
                ui.label("Copyright");
                ui.text_edit_singleline(&mut song.copyright);
                ui.end_row();
                ui.label("CCLI number");
                ui.text_edit_singleline(&mut song.ccli_number);
                ui.end_row();
                ui.label("Verse order");
                ui.text_edit_singleline(&mut song.verse_order).on_hover_text("e.g. V1 C V2 C. Leave empty for the natural order.");
                ui.end_row();
            });
            ui.label("Lyrics - start each section with [V1], [C], [B]... and use [---] for a slide break:");
            ui.add(egui::TextEdit::multiline(&mut song.lyrics).desired_rows(14).desired_width(f32::INFINITY));
            ui.horizontal(|ui| {
                if ui.button("Save").clicked() {
                    save = true;
                }
                if ui.button("Cancel").clicked() {
                    keep = false;
                }
            });
        });
        if save {
            song.authors = self.authors_text.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
            match self.core.save_song(song.clone()) {
                Ok(id) => {
                    self.selected_song = Some(id);
                    self.status = format!("Saved '{}'.", song.title);
                    keep = false;
                }
                Err(e) => self.status = format!("{e:#}"),
            }
        }
        if keep {
            self.song_edit = Some(song);
        }
    }

    fn bibles_tab(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            egui::ComboBox::from_id_salt("bible_sel")
                .selected_text(if self.bible_sel.is_empty() { "(no bibles)" } else { &self.bible_sel })
                .show_ui(ui, |ui| {
                    for b in &self.core.bibles {
                        ui.selectable_value(&mut self.bible_sel, b.name.clone(), &b.name);
                    }
                });
            if ui.add_enabled(!self.bible_sel.is_empty(), egui::Button::new("Delete")).clicked() {
                self.core.delete_bible(&self.bible_sel.clone());
                self.bible_sel = self.core.bibles.first().map(|b| b.name.clone()).unwrap_or_default();
                self.bible_result = BibleResult::None;
            }
        });
        let mut go = false;
        ui.horizontal(|ui| {
            let r = ui.add(egui::TextEdit::singleline(&mut self.bible_query).hint_text("John 3:16-18  or  words to search").desired_width(220.0));
            if (r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter))) || ui.button("Find").clicked() {
                go = true;
            }
        });
        if go {
            self.bible_result = BibleResult::None;
            if self.core.bible(&self.bible_sel).is_none() {
                self.status = "Import a Bible first.".into();
            } else if bibles::parse_reference(&self.bible_query).is_some() {
                match self.core.bible_item(&self.bible_sel, &self.bible_query) {
                    Ok(it) => self.bible_result = BibleResult::Passage(it),
                    Err(e) => self.status = format!("{e:#}"),
                }
            } else {
                let found: Vec<BVerse> = self.core.bible(&self.bible_sel).map(|b| b.search(&self.bible_query, 200).into_iter().cloned().collect()).unwrap_or_default();
                if found.is_empty() {
                    self.status = format!("Nothing found for '{}'.", self.bible_query);
                }
                self.bible_result = BibleResult::Verses(found);
            }
        }
        let mut add: Option<(ServiceItem, bool)> = None;
        egui::ScrollArea::vertical().id_salt("bible_res").max_height((ui.available_height() - 90.0).max(80.0)).show(ui, |ui| match &self.bible_result {
            BibleResult::None => {
                ui.weak("Type a reference (e.g. \"1 Cor 13:4-7\") or search words, then press Enter.");
            }
            BibleResult::Passage(item) => {
                ui.strong(&item.footer);
                for s in &item.slides {
                    ui.label(&s.text);
                    ui.separator();
                }
                ui.horizontal(|ui| {
                    if ui.button("Add to service").clicked() {
                        add = Some((item.clone(), false));
                    }
                    if ui.button("Go live").clicked() {
                        add = Some((item.clone(), true));
                    }
                });
            }
            BibleResult::Verses(vs) => {
                for v in vs {
                    ui.horizontal_wrapped(|ui| {
                        if ui.small_button("+").on_hover_text("Add to service").clicked() {
                            add = Some((self.core.bible_verse_item(&self.bible_sel, v), false));
                        }
                        ui.label(RichText::new(format!("{} {}:{}", bibles::book_name(v.book), v.chapter, v.verse)).strong());
                        ui.label(&v.text);
                    });
                }
            }
        });
        ui.separator();
        ui.label("Import a Bible (OSIS XML, OpenSong XML, or CSV: book,chapter,verse,text)");
        ui.horizontal(|ui| {
            ui.add(egui::TextEdit::singleline(&mut self.bible_import_name).hint_text("Name (optional)").desired_width(130.0));
            if ui.button("Import file...").clicked() {
                if let Some(f) = pick_one("Bible", &["xml", "csv", "txt", "osis"]) {
                    let label = if self.bible_import_name.trim().is_empty() { stem(&f) } else { self.bible_import_name.trim().to_string() };
                    match read_text(&f).and_then(|t| bibles::import_auto(&label, &t).map_err(|e| format!("{e:#}"))) {
                        Ok(b) => {
                            self.status = format!("Imported bible '{}' ({} verses).", b.name, b.verses.len());
                            self.bible_sel = b.name.clone();
                            self.core.add_bible(b);
                            self.bible_import_name.clear();
                        }
                        Err(e) => self.status = format!("Bible import failed: {e}"),
                    }
                }
            }
        });
        if let Some((item, live)) = add {
            self.add_item(Ok(item), live);
        }
    }

    fn custom_tab(&mut self, ui: &mut egui::Ui) {
        if ui.button("New").clicked() {
            self.custom_edit = Some(CustomSlide::default());
        }
        let list: Vec<(i64, String)> = self.core.lib.custom.iter().map(|c| (c.id, c.title.clone())).collect();
        egui::ScrollArea::vertical().id_salt("custom").max_height(110.0).show(ui, |ui| {
            for (id, t) in &list {
                if ui.selectable_label(self.selected_custom == Some(*id), t).clicked() {
                    self.selected_custom = Some(*id);
                    self.custom_edit = self.core.lib.custom.iter().find(|c| c.id == *id).cloned();
                }
            }
        });
        ui.separator();
        let mut action = None;
        if let Some(c) = &mut self.custom_edit {
            ui.horizontal(|ui| {
                ui.label("Title");
                ui.text_edit_singleline(&mut c.title);
            });
            ui.horizontal(|ui| {
                ui.label("Credits");
                ui.text_edit_singleline(&mut c.credits);
            });
            ui.label("Text - put [===] on its own line between slides:");
            ui.add(egui::TextEdit::multiline(&mut c.text).desired_rows(8).desired_width(f32::INFINITY));
            ui.horizontal_wrapped(|ui| {
                if ui.button("Save").clicked() {
                    action = Some(0);
                }
                if ui.button("Add to service").clicked() {
                    action = Some(1);
                }
                if ui.button("Go live").clicked() {
                    action = Some(2);
                }
                if ui.button("Delete").clicked() {
                    action = Some(3);
                }
            });
        } else {
            ui.weak("Select or create a custom slide.");
        }
        if let Some(a) = action {
            let c = self.custom_edit.clone().unwrap();
            if a == 3 {
                self.core.delete_custom(c.id);
                self.custom_edit = None;
                self.selected_custom = None;
            } else {
                match self.core.save_custom(c) {
                    Ok(id) => {
                        self.selected_custom = Some(id);
                        self.custom_edit = self.core.lib.custom.iter().find(|c| c.id == id).cloned();
                        if a > 0 {
                            let item = self.core.custom_item(id);
                            self.add_item(item, a == 2);
                        } else {
                            self.status = "Saved custom slide.".into();
                        }
                    }
                    Err(e) => self.status = format!("{e:#}"),
                }
            }
        }
    }

    fn alerts_tab(&mut self, ui: &mut egui::Ui) {
        ui.add(egui::TextEdit::multiline(&mut self.alert_text).desired_rows(2).desired_width(f32::INFINITY).hint_text("Alert text, e.g. \"Please move your car\""));
        ui.horizontal(|ui| {
            if ui.button("Display").clicked() {
                self.core.show_alert(&self.alert_text.clone());
            }
            if ui.button("Save").clicked() {
                self.core.add_saved_alert(&self.alert_text.clone());
            }
            if ui.button("Clear alert").clicked() {
                self.core.clear_alert();
            }
        });
        ui.separator();
        let mut remove = None;
        let mut show = None;
        for (i, a) in self.core.lib.alerts.iter().enumerate() {
            ui.horizontal(|ui| {
                if ui.small_button("Show").clicked() {
                    show = Some(a.clone());
                }
                if ui.small_button("x").on_hover_text("Delete").clicked() {
                    remove = Some(i);
                }
                if ui.label(a).clicked() {
                    self.alert_text = a.clone();
                }
            });
        }
        if let Some(a) = show {
            self.core.show_alert(&a);
        }
        if let Some(i) = remove {
            self.core.lib.alerts.remove(i);
            self.core.touch();
        }
    }

    fn usage_tab(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label(format!("{} recorded uses", self.core.lib.usage.len()));
            if ui.button("Export CSV").clicked() {
                if let Some(p) = rfd::FileDialog::new().set_file_name("song_usage.csv").save_file() {
                    self.status = match std::fs::write(&p, self.core.usage_csv()) {
                        Ok(()) => format!("Exported to {}", p.display()),
                        Err(e) => format!("Export failed: {e}"),
                    };
                }
            }
            if ui.button("Clear").clicked() {
                self.core.lib.usage.clear();
                self.core.touch();
            }
        });
        egui::ScrollArea::vertical().id_salt("usage").show(ui, |ui| {
            for u in self.core.lib.usage.iter().rev().take(300) {
                ui.label(format!("{}  {}  ({})", u.when, u.title, u.authors));
            }
        });
    }

    fn settings_tab(&mut self, ui: &mut egui::Ui) {
        let before = self.core.lib.settings.clone();
        let monitors = self.monitors.clone();
        let s = &mut self.core.lib.settings;
        egui::Grid::new("settings").num_columns(2).show(ui, |ui| {
            ui.label("Background");
            ui.color_edit_button_srgb(&mut s.bg_color);
            ui.end_row();
            ui.label("Text colour");
            ui.color_edit_button_srgb(&mut s.text_color);
            ui.end_row();
            ui.label("Font size");
            ui.add(egui::Slider::new(&mut s.font_size, 20.0..=120.0));
            ui.end_row();
            ui.label("Max lines per song slide");
            ui.add(egui::DragValue::new(&mut s.max_lines).range(0..=12)).on_hover_text("0 = whole verse. Applies to songs added after the change.");
            ui.end_row();
            ui.label("Bible characters per slide");
            ui.add(egui::DragValue::new(&mut s.bible_chars_per_slide).range(60..=2000));
            ui.end_row();
            ui.label("Show footer (credits)");
            ui.checkbox(&mut s.show_footer, "");
            ui.end_row();
            ui.label("Alert duration (s)");
            ui.add(egui::DragValue::new(&mut s.alert_seconds).range(1..=120));
            ui.end_row();
            ui.label("Output monitor");
            let n = monitors.len().max(2);
            egui::ComboBox::from_id_salt("mon").selected_text(monitors.get(s.output_monitor).cloned().unwrap_or_else(|| format!("Monitor {}", s.output_monitor + 1))).show_ui(ui, |ui| {
                for i in 0..n {
                    let label = monitors.get(i).cloned().unwrap_or_else(|| format!("Monitor {}", i + 1));
                    ui.selectable_value(&mut s.output_monitor, i, label);
                }
            });
            ui.end_row();
            ui.label("Output fullscreen");
            ui.checkbox(&mut s.output_fullscreen, "");
            ui.end_row();
        });
        let after = self.core.lib.settings.clone();
        if after != before {
            self.core.touch();
            if (after.output_monitor, after.output_fullscreen) != (before.output_monitor, before.output_fullscreen) {
                let msg = output::place_message(after.output_monitor, after.output_fullscreen);
                if let Some(o) = &mut self.output {
                    o.send(&msg);
                }
            }
        }
        ui.separator();
        ui.small(format!("Library folder: {}", self.dir.display()));
    }

    // ---------------------------------------------------------------- service

    fn service_panel(&mut self, ui: &mut egui::Ui) {
        ui.heading("Service");
        let n = self.core.lib.service.len();
        let live_idx = self.core.live.as_ref().and_then(|l| l.service_index);
        let mut live: Option<usize> = None;
        let mut preview: Option<usize> = None;
        let mut remove = None;
        egui::ScrollArea::vertical().id_salt("service").max_height((ui.available_height() - 40.0).max(80.0)).show(ui, |ui| {
            for i in 0..n {
                let it = &self.core.lib.service[i];
                let icon = match it.kind {
                    Kind::Song => "[Song]",
                    Kind::Bible => "[Bible]",
                    Kind::Custom => "[Slide]",
                    Kind::Image => "[Image]",
                    Kind::Media => "[Media]",
                    Kind::Pdf => "[PDF]",
                };
                let mut text = RichText::new(format!("{icon}  {}", it.title));
                if live_idx == Some(i) {
                    text = text.strong().color(Color32::from_rgb(230, 80, 80));
                }
                let r = ui.selectable_label(self.selected_service == Some(i), text);
                if r.clicked() {
                    self.selected_service = Some(i);
                    preview = Some(i);
                }
                if r.double_clicked() {
                    live = Some(i);
                }
                r.context_menu(|ui| {
                    if ui.button("Remove").clicked() {
                        remove = Some(i);
                        ui.close();
                    }
                });
            }
            if n == 0 {
                ui.weak("The service is empty. Add songs, Bible passages, slides, media, PDFs or images from the library.");
            }
        });
        let sel = self.selected_service.filter(|i| *i < n);
        ui.horizontal_wrapped(|ui| {
            ui.add_enabled_ui(sel.is_some(), |ui| {
                if ui.button("Up").clicked() {
                    self.selected_service = sel.map(|i| self.core.service_move(i, false));
                }
                if ui.button("Down").clicked() {
                    self.selected_service = sel.map(|i| self.core.service_move(i, true));
                }
                if ui.button("Remove").clicked() {
                    remove = sel;
                }
                if ui.button("Go live").clicked() {
                    live = sel;
                }
            });
        });
        if let Some(i) = preview {
            self.core.set_preview(i);
        }
        if let Some(i) = live {
            self.core.go_live_service(i);
        }
        if let Some(i) = remove {
            self.core.service_remove(i);
            self.selected_service = None;
        }
    }

    // ---------------------------------------------------------------- preview + live

    fn media_controls(&mut self, ui: &mut egui::Ui) {
        ui.separator();
        if self.output.is_none() {
            ui.colored_label(Color32::from_rgb(230, 160, 60), "Open the output window to play this media.");
            return;
        }
        let Some(m) = &self.media else {
            ui.weak("Waiting for the player...");
            return;
        };
        let (time, duration, paused, volume, looping) = (m.time, m.duration, m.paused, m.volume, m.looping);
        let fmt = |t: f64| format!("{}:{:02}", (t / 60.0) as u32, (t % 60.0) as u32);
        let mut cmds: Vec<(&str, f64)> = Vec::new();
        ui.horizontal(|ui| {
            if ui.button(if paused { "Play" } else { "Pause" }).clicked() {
                cmds.push((if paused { "play" } else { "pause" }, 0.0));
            }
            if ui.button("Stop").clicked() {
                cmds.push(("stop", 0.0));
            }
            ui.label(format!("{} / {}", fmt(time), fmt(duration)));
        });
        let mut t = time;
        if duration > 0.0 {
            let r = ui.add(egui::Slider::new(&mut t, 0.0..=duration).show_value(false));
            if r.drag_stopped() || (r.changed() && !r.dragged()) {
                cmds.push(("seek", t));
            }
        }
        ui.horizontal(|ui| {
            ui.label("Volume");
            let mut v = volume;
            if ui.add(egui::Slider::new(&mut v, 0.0..=1.0).show_value(false)).changed() {
                cmds.push(("volume", v));
            }
            let mut l = looping;
            if ui.checkbox(&mut l, "Loop").changed() {
                cmds.push(("loop", if l { 1.0 } else { 0.0 }));
            }
        });
        for (c, v) in cmds {
            self.send_cmd(c, v);
        }
    }

    fn controllers(&mut self, ui: &mut egui::Ui) {
        let w = ui.available_width().min(420.0);
        ui.strong("Preview");
        let pv = self.core.preview.clone();
        let mut st = self.core.output_for(pv.as_ref(), Blank::Off, false);
        self.resolve_pdf(&mut st);
        let rect = aspect_rect(ui, w * 0.6);
        let tex = self.texture(&ui.ctx().clone(), &st.image);
        draw_frame(ui, rect, &st, tex);
        let mut go_live: Option<usize> = None;
        if let Some(p) = &pv {
            egui::ScrollArea::vertical().id_salt("pv_slides").max_height(120.0).show(ui, |ui| {
                for (i, s) in p.item.slides.iter().enumerate() {
                    let first = s.text.lines().next().unwrap_or(&s.label);
                    let r = ui.selectable_label(i == p.slide, format!("{}: {first}", s.label));
                    if r.clicked() {
                        if let Some(pp) = &mut self.core.preview {
                            pp.slide = i;
                        }
                    }
                    if r.double_clicked() {
                        go_live = Some(i);
                    }
                }
            });
            if ui.button("Send to live").clicked() {
                go_live = Some(p.slide);
            }
        }
        if let (Some(i), Some(p)) = (go_live, &pv) {
            self.core.go_live_item(p.item.clone(), p.service_index, i);
        }
        ui.separator();
        ui.strong("Live");
        let lv = self.core.live.clone();
        let mut st = self.core.output_for(lv.as_ref(), self.core.blank, true);
        self.resolve_pdf(&mut st);
        let rect = aspect_rect(ui, w * 0.6);
        let tex = self.texture(&ui.ctx().clone(), &st.image);
        draw_frame(ui, rect, &st, tex);
        ui.horizontal_wrapped(|ui| {
            if ui.button("Prev").clicked() {
                self.core.previous();
            }
            if ui.button("Next").clicked() {
                self.core.next();
            }
            for (b, name) in [(Blank::Black, "Black"), (Blank::Theme, "Theme"), (Blank::Desktop, "Desktop")] {
                if ui.selectable_label(self.core.blank == b, name).clicked() {
                    self.core.toggle_blank(b);
                }
            }
        });
        if st.media.is_some() {
            self.media_controls(ui);
        }
        let mut set = None;
        if let Some(l) = &lv {
            ui.label(RichText::new(&l.item.title).strong());
            egui::ScrollArea::vertical().id_salt("live_slides").show(ui, |ui| {
                for (i, s) in l.item.slides.iter().enumerate() {
                    let first = s.text.lines().next().unwrap_or(&s.label);
                    if ui.selectable_label(i == l.slide, format!("{}: {first}", s.label)).clicked() {
                        set = Some(i);
                    }
                }
            });
        } else {
            ui.weak("Nothing is live.");
        }
        if let Some(i) = set {
            self.core.set_slide(i);
        }
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let now = chrono::Local::now();
        self.core.tick(now.timestamp_millis() as f64, now.format("%Y-%m-%d %H:%M").to_string());
        self.keyboard(&ctx);
        self.top_bar(ui);
        egui::Panel::left("library").default_size(380.0).show(ui, |ui| self.library(ui));
        egui::Panel::right("controllers").default_size(400.0).show(ui, |ui| self.controllers(ui));
        egui::CentralPanel::default().show(ui, |ui| self.service_panel(ui));
        self.song_editor(&ctx);

        self.pump_output();
        if self.core.revision != self.saved_rev && self.last_save.elapsed() > Duration::from_secs(3) {
            self.save_now();
        }
        ctx.request_repaint_after(Duration::from_millis(250));
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.save_now();
        self.close_output();
    }
}
