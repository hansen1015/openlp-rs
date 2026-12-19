//! Application core: library store, service list, live/preview controller, alerts, song usage.
//! Platform independent (no I/O) so it can be unit tested.

use crate::bibles::{self, Bible, Reference};
use crate::songs::{self, Song};
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Blank {
    #[default]
    Off,
    Black,
    Theme,
    /// Hide the output window so the desktop shows.
    Desktop,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Settings {
    pub bg_color: [u8; 3],
    pub text_color: [u8; 3],
    pub font_size: f32,
    pub max_lines: usize,
    pub bible_chars_per_slide: usize,
    pub show_footer: bool,
    pub alert_seconds: u32,
    /// Index of the monitor used for the output window.
    pub output_monitor: usize,
    pub output_fullscreen: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            bg_color: [0, 0, 0],
            text_color: [255, 255, 255],
            font_size: 56.0,
            max_lines: 0,
            bible_chars_per_slide: 280,
            show_footer: true,
            alert_seconds: 10,
            output_monitor: 0,
            output_fullscreen: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct CustomSlide {
    pub id: i64,
    pub title: String,
    /// Slides separated by a line containing `[===]`.
    pub text: String,
    pub credits: String,
}

pub const CUSTOM_BREAK: &str = "[===]";

impl CustomSlide {
    pub fn slides(&self) -> Vec<String> {
        let mut out = vec![String::new()];
        for line in self.text.lines() {
            if line.trim() == CUSTOM_BREAK {
                out.push(String::new());
            } else {
                let cur = out.last_mut().unwrap();
                if !cur.is_empty() {
                    cur.push('\n');
                }
                cur.push_str(line);
            }
        }
        out.into_iter().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UsageRecord {
    pub when: String,
    pub title: String,
    pub authors: String,
    pub copyright: String,
    pub ccli: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Song,
    Bible,
    Custom,
    Image,
    Media,
    Pdf,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct Slide {
    /// Short label shown in the slide list (verse tag, passage reference, ...).
    pub label: String,
    pub text: String,
    /// Path of an image file.
    #[serde(default)]
    pub image: Option<String>,
    /// Path of an audio/video file.
    #[serde(default)]
    pub media: Option<String>,
    /// PDF path and 1-based page number.
    #[serde(default)]
    pub pdf: Option<(String, u32)>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ServiceItem {
    pub kind: Kind,
    pub title: String,
    pub footer: String,
    pub slides: Vec<Slide>,
    #[serde(default)]
    pub notes: String,
    /// Song details for usage tracking (songs only).
    #[serde(default)]
    pub usage: Option<UsageRecord>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Library {
    pub songs: Vec<Song>,
    pub next_song_id: i64,
    pub custom: Vec<CustomSlide>,
    pub next_custom_id: i64,
    pub alerts: Vec<String>,
    pub usage: Vec<UsageRecord>,
    pub settings: Settings,
    pub service: Vec<ServiceItem>,
}

#[derive(Debug, Clone)]
pub struct Live {
    pub item: ServiceItem,
    pub slide: usize,
    /// Index in the service when the item came from it.
    pub service_index: Option<usize>,
}

/// Everything the output (projector) window needs to draw a frame.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct OutputState {
    pub blank: Blank,
    pub text: String,
    pub footer: String,
    pub image: Option<String>,
    pub media: Option<String>,
    pub pdf: Option<(String, u32)>,
    pub alert: Option<String>,
    pub settings: Settings,
}

#[derive(Default)]
pub struct Core {
    pub lib: Library,
    pub bibles: Vec<Bible>,
    pub live: Option<Live>,
    pub preview: Option<Live>,
    pub blank: Blank,
    alert: Option<(String, f64)>,
    /// Refreshed by the UI every frame.
    pub now_ms: f64,
    pub now_text: String,
    /// Bumped on every change so observers know when to re-sync / save.
    pub revision: u64,
}

fn file_title(path: &str) -> String {
    std::path::Path::new(path).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| path.to_string())
}

impl Core {
    pub fn new() -> Core {
        Core { lib: Library { next_song_id: 1, next_custom_id: 1, ..Default::default() }, ..Default::default() }
    }

    pub fn tick(&mut self, now_ms: f64, now_text: String) {
        self.now_ms = now_ms;
        self.now_text = now_text;
        if let Some((_, until)) = &self.alert {
            if now_ms >= *until {
                self.alert = None;
                self.revision += 1;
            }
        }
    }

    pub fn touch(&mut self) {
        self.revision += 1;
    }

    // ------------------------------------------------------------ songs

    pub fn save_song(&mut self, mut song: Song) -> Result<i64> {
        if song.title.trim().is_empty() {
            bail!("A song needs a title");
        }
        if song.verses().is_empty() {
            bail!("A song needs lyrics");
        }
        song.title = song.title.trim().to_string();
        if let Some(existing) = self.lib.songs.iter_mut().find(|s| s.id == song.id && song.id != 0) {
            *existing = song.clone();
            self.touch();
            return Ok(song.id);
        }
        song.id = self.lib.next_song_id.max(1);
        self.lib.next_song_id = song.id + 1;
        let id = song.id;
        self.lib.songs.push(song);
        self.touch();
        Ok(id)
    }

    pub fn delete_song(&mut self, id: i64) {
        self.lib.songs.retain(|s| s.id != id);
        self.touch();
    }

    pub fn song(&self, id: i64) -> Option<&Song> {
        self.lib.songs.iter().find(|s| s.id == id)
    }

    pub fn search_songs(&self, q: &str) -> Vec<&Song> {
        let q = q.trim().to_lowercase();
        let mut v: Vec<&Song> = self
            .lib
            .songs
            .iter()
            .filter(|s| {
                q.is_empty()
                    || s.title.to_lowercase().contains(&q)
                    || s.alternate_title.to_lowercase().contains(&q)
                    || s.authors.iter().any(|a| a.to_lowercase().contains(&q))
                    || s.lyrics.to_lowercase().contains(&q)
            })
            .collect();
        v.sort_by_key(|s| s.title.to_lowercase());
        v
    }

    /// Import OpenLyrics/OpenSong XML text; returns the new song id.
    pub fn import_song(&mut self, xml: &str) -> Result<i64> {
        let mut s = songs::import_song_xml(xml)?;
        s.id = 0;
        self.save_song(s)
    }

    pub fn song_item(&self, id: i64) -> Result<ServiceItem> {
        let s = self.song(id).context("song not found")?;
        let slides: Vec<Slide> = s
            .slides(self.lib.settings.max_lines)
            .into_iter()
            .map(|(tag, text)| Slide { label: songs::tag_label(&tag), text, ..Default::default() })
            .collect();
        if slides.is_empty() {
            bail!("song has no slides");
        }
        Ok(ServiceItem {
            kind: Kind::Song,
            title: s.title.clone(),
            footer: s.footer(),
            slides,
            notes: String::new(),
            usage: Some(UsageRecord {
                when: String::new(),
                title: s.title.clone(),
                authors: s.authors.join(", "),
                copyright: s.copyright.clone(),
                ccli: s.ccli_number.clone(),
            }),
        })
    }

    // ------------------------------------------------------------ bibles

    pub fn add_bible(&mut self, bible: Bible) {
        self.bibles.retain(|b| b.name != bible.name);
        self.bibles.push(bible);
        self.touch();
    }

    pub fn delete_bible(&mut self, name: &str) {
        self.bibles.retain(|b| b.name != name);
        self.touch();
    }

    pub fn bible(&self, name: &str) -> Option<&Bible> {
        self.bibles.iter().find(|b| b.name == name)
    }

    pub fn bible_item(&self, bible: &str, reference: &str) -> Result<ServiceItem> {
        let b = self.bible(bible).context("bible not found")?;
        let r: Reference = bibles::parse_reference(reference).context("could not understand that reference")?;
        let verses = b.passage(&r);
        if verses.is_empty() {
            bail!("{} not found in {}", r.label(), b.name);
        }
        let label = r.label();
        let slides = bibles::passage_slides(&verses, self.lib.settings.bible_chars_per_slide)
            .into_iter()
            .map(|text| Slide { label: label.clone(), text, ..Default::default() })
            .collect();
        Ok(ServiceItem {
            kind: Kind::Bible,
            title: label.clone(),
            footer: format!("{label} ({})", b.name),
            slides,
            notes: String::new(),
            usage: None,
        })
    }

    /// Build a bible item from a verse found by a text search.
    pub fn bible_verse_item(&self, bible: &str, v: &bibles::BVerse) -> ServiceItem {
        let label = format!("{} {}:{}", bibles::book_name(v.book), v.chapter, v.verse);
        ServiceItem {
            kind: Kind::Bible,
            title: label.clone(),
            footer: format!("{label} ({bible})"),
            slides: vec![Slide { label: label.clone(), text: format!("{} {}", v.verse, v.text), ..Default::default() }],
            notes: String::new(),
            usage: None,
        }
    }

    // ------------------------------------------------------------ custom slides

    pub fn save_custom(&mut self, mut c: CustomSlide) -> Result<i64> {
        if c.title.trim().is_empty() {
            bail!("A custom slide needs a title");
        }
        if c.slides().is_empty() {
            bail!("A custom slide needs some text");
        }
        if let Some(e) = self.lib.custom.iter_mut().find(|x| x.id == c.id && c.id != 0) {
            *e = c.clone();
            self.touch();
            return Ok(c.id);
        }
        c.id = self.lib.next_custom_id.max(1);
        self.lib.next_custom_id = c.id + 1;
        let id = c.id;
        self.lib.custom.push(c);
        self.touch();
        Ok(id)
    }

    pub fn delete_custom(&mut self, id: i64) {
        self.lib.custom.retain(|c| c.id != id);
        self.touch();
    }

    pub fn custom_item(&self, id: i64) -> Result<ServiceItem> {
        let c = self.lib.custom.iter().find(|c| c.id == id).context("custom slide not found")?;
        Ok(ServiceItem {
            kind: Kind::Custom,
            title: c.title.clone(),
            footer: c.credits.clone(),
            slides: c.slides().into_iter().map(|t| Slide { label: c.title.clone(), text: t, ..Default::default() }).collect(),
            notes: String::new(),
            usage: None,
        })
    }

    // ------------------------------------------------------------ images, media, pdf

    pub fn image_item(&self, path: &str) -> ServiceItem {
        let name = file_title(path);
        ServiceItem {
            kind: Kind::Image,
            title: name.clone(),
            footer: String::new(),
            slides: vec![Slide { label: name, image: Some(path.to_string()), ..Default::default() }],
            notes: String::new(),
            usage: None,
        }
    }

    pub fn media_item(&self, path: &str) -> ServiceItem {
        let name = file_title(path);
        ServiceItem {
            kind: Kind::Media,
            title: name.clone(),
            footer: String::new(),
            slides: vec![Slide { label: name, media: Some(path.to_string()), ..Default::default() }],
            notes: String::new(),
            usage: None,
        }
    }

    /// One slide per PDF page.
    pub fn pdf_item(&self, path: &str, pages: u32) -> Result<ServiceItem> {
        if pages == 0 {
            bail!("the PDF has no pages");
        }
        let slides = (1..=pages)
            .map(|p| Slide { label: format!("Page {p}"), pdf: Some((path.to_string(), p)), ..Default::default() })
            .collect();
        Ok(ServiceItem { kind: Kind::Pdf, title: file_title(path), footer: String::new(), slides, notes: String::new(), usage: None })
    }

    // ------------------------------------------------------------ service

    pub fn service_add(&mut self, item: ServiceItem) -> usize {
        self.lib.service.push(item);
        self.touch();
        self.lib.service.len() - 1
    }

    pub fn service_remove(&mut self, i: usize) {
        if i < self.lib.service.len() {
            self.lib.service.remove(i);
            if let Some(l) = &mut self.live {
                l.service_index = match l.service_index {
                    Some(x) if x == i => None,
                    Some(x) if x > i => Some(x - 1),
                    o => o,
                };
            }
            self.touch();
        }
    }

    pub fn service_move(&mut self, i: usize, down: bool) -> usize {
        let n = self.lib.service.len();
        let j = if down { i + 1 } else { i.wrapping_sub(1) };
        if i < n && j < n {
            self.lib.service.swap(i, j);
            if let Some(l) = &mut self.live {
                if l.service_index == Some(i) {
                    l.service_index = Some(j);
                } else if l.service_index == Some(j) {
                    l.service_index = Some(i);
                }
            }
            self.touch();
            j
        } else {
            i
        }
    }

    pub fn service_clear(&mut self) {
        self.lib.service.clear();
        if let Some(l) = &mut self.live {
            l.service_index = None;
        }
        self.touch();
    }

    pub fn service_to_json(&self) -> String {
        serde_json::to_string_pretty(&serde_json::json!({ "openlp_rs_service": 1, "items": self.lib.service })).unwrap_or_default()
    }

    pub fn service_from_json(&mut self, json: &str) -> Result<usize> {
        let v: serde_json::Value = serde_json::from_str(json).context("not a valid service file")?;
        if v.get("openlp_rs_service").is_none() {
            bail!("not an OpenLP-rs service file");
        }
        let items: Vec<ServiceItem> =
            serde_json::from_value(v.get("items").cloned().unwrap_or_default()).context("service items are damaged")?;
        let n = items.len();
        self.lib.service = items;
        if let Some(l) = &mut self.live {
            l.service_index = None;
        }
        self.touch();
        Ok(n)
    }

    // ------------------------------------------------------------ live / preview

    pub fn set_preview(&mut self, index: usize) {
        if let Some(item) = self.lib.service.get(index) {
            self.preview = Some(Live { item: item.clone(), slide: 0, service_index: Some(index) });
            self.touch();
        }
    }

    pub fn go_live_item(&mut self, item: ServiceItem, service_index: Option<usize>, slide: usize) {
        if item.slides.is_empty() {
            return;
        }
        let slide = slide.min(item.slides.len() - 1);
        self.log_usage(&item);
        self.live = Some(Live { item, slide, service_index });
        self.blank = Blank::Off;
        self.touch();
    }

    pub fn go_live_service(&mut self, index: usize) {
        if let Some(item) = self.lib.service.get(index).cloned() {
            self.go_live_item(item, Some(index), 0);
        }
    }

    fn log_usage(&mut self, item: &ServiceItem) {
        if let Some(u) = &item.usage {
            let mut rec = u.clone();
            rec.when = self.now_text.clone();
            self.lib.usage.push(rec);
        }
    }

    pub fn set_slide(&mut self, i: usize) {
        if let Some(l) = &mut self.live {
            if i < l.item.slides.len() {
                l.slide = i;
                self.blank = Blank::Off;
                self.touch();
            }
        }
    }

    pub fn next(&mut self) {
        let Some(l) = &mut self.live else { return };
        if l.slide + 1 < l.item.slides.len() {
            l.slide += 1;
            self.touch();
        } else if let Some(i) = l.service_index {
            if i + 1 < self.lib.service.len() {
                self.go_live_service(i + 1);
            }
        }
    }

    pub fn previous(&mut self) {
        let Some(l) = &mut self.live else { return };
        if l.slide > 0 {
            l.slide -= 1;
            self.touch();
        } else if let Some(i) = l.service_index {
            if i > 0 {
                self.go_live_service(i - 1);
                if let Some(l) = &mut self.live {
                    l.slide = l.item.slides.len() - 1;
                }
            }
        }
    }

    pub fn set_blank(&mut self, b: Blank) {
        self.blank = b;
        self.touch();
    }

    /// Pressing the same blank mode again un-blanks.
    pub fn toggle_blank(&mut self, b: Blank) {
        self.blank = if self.blank == b { Blank::Off } else { b };
        self.touch();
    }

    // ------------------------------------------------------------ alerts

    pub fn show_alert(&mut self, text: &str) {
        let text = text.trim();
        if text.is_empty() {
            return;
        }
        self.alert = Some((text.to_string(), self.now_ms + self.lib.settings.alert_seconds as f64 * 1000.0));
        self.touch();
    }

    pub fn clear_alert(&mut self) {
        self.alert = None;
        self.touch();
    }

    pub fn active_alert(&self) -> Option<&str> {
        self.alert.as_ref().map(|(t, _)| t.as_str())
    }

    pub fn add_saved_alert(&mut self, text: &str) {
        let t = text.trim();
        if !t.is_empty() && !self.lib.alerts.iter().any(|a| a == t) {
            self.lib.alerts.push(t.to_string());
            self.touch();
        }
    }

    // ------------------------------------------------------------ usage

    pub fn usage_csv(&self) -> String {
        let mut w = csv::Writer::from_writer(Vec::new());
        let _ = w.write_record(["Date", "Title", "Authors", "Copyright", "CCLI"]);
        for u in &self.lib.usage {
            let _ = w.write_record([&u.when, &u.title, &u.authors, &u.copyright, &u.ccli]);
        }
        String::from_utf8(w.into_inner().unwrap_or_default()).unwrap_or_default()
    }

    // ------------------------------------------------------------ output

    pub fn output_state(&self) -> OutputState {
        self.output_for(self.live.as_ref(), self.blank, true)
    }

    /// Build the frame for any live/preview slot. `with_alert` is only wanted for the real output.
    pub fn output_for(&self, live: Option<&Live>, blank: Blank, with_alert: bool) -> OutputState {
        let mut o = OutputState {
            blank,
            alert: if with_alert { self.alert.as_ref().map(|(t, _)| t.clone()) } else { None },
            settings: self.lib.settings.clone(),
            ..Default::default()
        };
        if let Some(l) = live {
            if let Some(s) = l.item.slides.get(l.slide) {
                o.text = s.text.clone();
                o.image = s.image.clone();
                o.media = s.media.clone();
                o.pdf = s.pdf.clone();
                if self.lib.settings.show_footer {
                    o.footer = l.item.footer.clone();
                }
            }
        }
        o
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn song(title: &str) -> Song {
        Song {
            title: title.into(),
            authors: vec!["Me".into()],
            lyrics: "[V1]\nline a\nline b\n[C]\nchorus".into(),
            verse_order: "V1 C".into(),
            ..Default::default()
        }
    }

    fn core_with_two() -> Core {
        let mut c = Core::new();
        let a = c.save_song(song("Alpha")).unwrap();
        let b = c.save_song(song("Beta")).unwrap();
        let ia = c.song_item(a).unwrap();
        let ib = c.song_item(b).unwrap();
        c.service_add(ia);
        c.service_add(ib);
        c
    }

    #[test]
    fn song_crud_and_search() {
        let mut c = Core::new();
        let id = c.save_song(song("Alpha")).unwrap();
        assert!(c.save_song(Song::default()).is_err());
        assert_eq!(c.search_songs("alp").len(), 1);
        assert_eq!(c.search_songs("chorus").len(), 1);
        assert_eq!(c.search_songs("me").len(), 1);
        assert_eq!(c.search_songs("zzz").len(), 0);
        let mut s = c.song(id).unwrap().clone();
        s.title = "Alpha 2".into();
        assert_eq!(c.save_song(s).unwrap(), id);
        assert_eq!(c.lib.songs.len(), 1);
        c.delete_song(id);
        assert!(c.lib.songs.is_empty());
    }

    #[test]
    fn navigation_crosses_items() {
        let mut c = core_with_two();
        c.go_live_service(0);
        assert_eq!(c.live.as_ref().unwrap().item.title, "Alpha");
        c.next();
        assert_eq!(c.live.as_ref().unwrap().slide, 1);
        c.next();
        assert_eq!(c.live.as_ref().unwrap().item.title, "Beta");
        assert_eq!(c.live.as_ref().unwrap().slide, 0);
        c.previous();
        let l = c.live.as_ref().unwrap();
        assert_eq!((l.item.title.as_str(), l.slide), ("Alpha", 1));
        c.go_live_service(1);
        c.next();
        c.next();
        assert_eq!(c.live.as_ref().unwrap().slide, 1);
    }

    #[test]
    fn blank_behaviour() {
        let mut c = core_with_two();
        c.go_live_service(0);
        c.toggle_blank(Blank::Black);
        assert_eq!(c.blank, Blank::Black);
        c.toggle_blank(Blank::Black);
        assert_eq!(c.blank, Blank::Off);
        c.set_blank(Blank::Theme);
        c.set_slide(1);
        assert_eq!(c.blank, Blank::Off);
    }

    #[test]
    fn usage_logged_for_songs_only() {
        let mut c = core_with_two();
        c.tick(0.0, "2026-01-01 10:00".into());
        c.go_live_service(0);
        assert_eq!(c.lib.usage.len(), 1);
        assert_eq!(c.lib.usage[0].when, "2026-01-01 10:00");
        assert!(c.usage_csv().contains("Alpha"));
        let id = c.save_custom(CustomSlide { title: "Welcome".into(), text: "Hi".into(), ..Default::default() }).unwrap();
        let item = c.custom_item(id).unwrap();
        c.go_live_item(item, None, 0);
        assert_eq!(c.lib.usage.len(), 1);
    }

    #[test]
    fn service_edit_keeps_live_index() {
        let mut c = core_with_two();
        c.go_live_service(1);
        c.service_move(1, false);
        assert_eq!(c.live.as_ref().unwrap().service_index, Some(0));
        assert_eq!(c.lib.service[0].title, "Beta");
        c.service_remove(0);
        assert_eq!(c.live.as_ref().unwrap().service_index, None);
        assert_eq!(c.service_move(5, true), 5);
    }

    #[test]
    fn service_roundtrip_with_media() {
        let mut c = core_with_two();
        let m = c.media_item("C:/media/clip.mp4");
        c.service_add(m);
        let p = c.pdf_item("C:/docs/deck.pdf", 3).unwrap();
        c.service_add(p);
        let img = c.image_item("C:/pics/a.png");
        c.service_add(img);
        let json = c.service_to_json();
        let mut d = Core::new();
        assert_eq!(d.service_from_json(&json).unwrap(), 5);
        assert_eq!(d.lib.service, c.lib.service);
        assert!(d.service_from_json("{}").is_err());
        assert!(d.service_from_json("nope").is_err());
    }

    #[test]
    fn custom_slides_split() {
        let c = CustomSlide { title: "t".into(), text: "one\n[===]\ntwo\nlines\n[===]\n\n".into(), ..Default::default() };
        assert_eq!(c.slides(), ["one", "two\nlines"]);
    }

    #[test]
    fn bible_items() {
        let mut c = Core::new();
        c.add_bible(bibles::import_csv("KJV", "John,3,16,For God so loved\nJohn,3,17,Not condemn\n").unwrap());
        let item = c.bible_item("KJV", "john 3:16-17").unwrap();
        assert_eq!(item.title, "John 3:16-17");
        assert_eq!(item.footer, "John 3:16-17 (KJV)");
        assert!(c.bible_item("KJV", "Gen 1:1").is_err());
        assert!(c.bible_item("KJV", "garbage").is_err());
        assert!(c.bible_item("NIV", "John 3:16").is_err());
    }

    #[test]
    fn alerts_expire() {
        let mut c = Core::new();
        c.tick(1000.0, String::new());
        c.show_alert("  Fire drill ");
        assert_eq!(c.active_alert(), Some("Fire drill"));
        assert_eq!(c.output_state().alert.as_deref(), Some("Fire drill"));
        c.tick(1000.0 + 10_001.0, String::new());
        assert_eq!(c.active_alert(), None);
        c.show_alert("   ");
        assert_eq!(c.active_alert(), None);
    }

    #[test]
    fn output_state_reflects_live() {
        let mut c = core_with_two();
        assert_eq!(c.output_state().text, "");
        c.go_live_service(0);
        let o = c.output_state();
        assert_eq!(o.text, "line a\nline b");
        assert!(o.footer.contains("Alpha"));
        c.lib.settings.show_footer = false;
        assert_eq!(c.output_state().footer, "");
    }

    #[test]
    fn media_pdf_image_output() {
        let mut c = Core::new();
        let m = c.media_item("C:/media/clip.mp4");
        assert_eq!(m.title, "clip.mp4");
        c.go_live_item(m, None, 0);
        assert_eq!(c.output_state().media.as_deref(), Some("C:/media/clip.mp4"));
        let p = c.pdf_item("C:/docs/deck.pdf", 3).unwrap();
        assert_eq!(p.slides.len(), 3);
        assert_eq!(p.slides[2].label, "Page 3");
        c.go_live_item(p, None, 2);
        let o = c.output_state();
        assert_eq!(o.pdf, Some(("C:/docs/deck.pdf".to_string(), 3)));
        assert!(o.media.is_none());
        assert!(c.pdf_item("x.pdf", 0).is_err());
        let i = c.image_item("C:/pics/a.png");
        c.go_live_item(i, None, 0);
        assert_eq!(c.output_state().image.as_deref(), Some("C:/pics/a.png"));
        assert!(c.output_state().pdf.is_none());
    }

    #[test]
    fn output_state_json_roundtrip() {
        let mut c = core_with_two();
        c.go_live_service(0);
        let s = c.output_state();
        let back: OutputState = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert_eq!(s, back);
    }
}
