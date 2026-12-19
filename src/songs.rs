//! Songs: lyric markup, slide splitting, OpenLyrics + OpenSong import/export.

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Song {
    pub id: i64,
    pub title: String,
    pub alternate_title: String,
    pub authors: Vec<String>,
    pub copyright: String,
    pub ccli_number: String,
    /// Lyrics markup: `[V1]` style tag lines start a verse, `[---]` forces a slide break.
    pub lyrics: String,
    /// Space separated verse tags, e.g. "V1 C V2 C". Empty means natural order.
    pub verse_order: String,
    pub comments: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Verse {
    pub tag: String,
    pub text: String,
}

pub const SLIDE_BREAK: &str = "[---]";

fn tag_of(line: &str) -> Option<String> {
    let t = line.trim();
    let inner = t.strip_prefix('[')?.strip_suffix(']')?;
    if inner.is_empty() || !inner.chars().all(|c| c.is_ascii_alphanumeric()) {
        return None;
    }
    if !inner.chars().next()?.is_ascii_alphabetic() {
        return None;
    }
    Some(inner.to_uppercase())
}

/// Split lyrics markup into verses.
pub fn parse_lyrics(lyrics: &str) -> Vec<Verse> {
    let has_tags = lyrics.lines().any(|l| tag_of(l).is_some());
    let mut out: Vec<Verse> = Vec::new();
    if !has_tags {
        // Paragraphs separated by blank lines become V1, V2...
        let mut cur: Vec<&str> = Vec::new();
        let flush = |cur: &mut Vec<&str>, out: &mut Vec<Verse>| {
            let text = cur.join("\n").trim().to_string();
            if !text.is_empty() {
                out.push(Verse { tag: format!("V{}", out.len() + 1), text });
            }
            cur.clear();
        };
        for l in lyrics.lines() {
            if l.trim().is_empty() {
                flush(&mut cur, &mut out);
            } else {
                cur.push(l.trim_end());
            }
        }
        flush(&mut cur, &mut out);
        return out;
    }
    let mut tag = "V1".to_string();
    let mut buf: Vec<&str> = Vec::new();
    let mut started = false;
    let finish = |tag: &str, buf: &mut Vec<&str>, out: &mut Vec<Verse>| {
        let text = buf.join("\n").trim().to_string();
        if !text.is_empty() {
            out.push(Verse { tag: tag.to_string(), text });
        }
        buf.clear();
    };
    for l in lyrics.lines() {
        if let Some(t) = tag_of(l) {
            if started {
                finish(&tag, &mut buf, &mut out);
            }
            tag = t;
            started = true;
        } else {
            started = true;
            buf.push(l.trim_end());
        }
    }
    finish(&tag, &mut buf, &mut out);
    out
}

/// Human readable verse label: V1 -> "Verse 1".
pub fn tag_label(tag: &str) -> String {
    let (letter, num) = tag.split_at(tag.find(|c: char| c.is_ascii_digit()).unwrap_or(tag.len()));
    let name = match letter.to_uppercase().as_str() {
        "V" => "Verse",
        "C" => "Chorus",
        "B" => "Bridge",
        "P" => "Pre-Chorus",
        "I" => "Intro",
        "E" => "Ending",
        "O" => "Other",
        _ => return tag.to_string(),
    };
    if num.is_empty() { name.to_string() } else { format!("{name} {num}") }
}

impl Song {
    pub fn verses(&self) -> Vec<Verse> {
        parse_lyrics(&self.lyrics)
    }

    /// Verses in presentation order (honouring `verse_order`).
    pub fn ordered_verses(&self) -> Vec<Verse> {
        let verses = self.verses();
        let mut out = Vec::new();
        for tok in self.verse_order.split_whitespace() {
            if let Some(v) = verses.iter().find(|v| v.tag.eq_ignore_ascii_case(tok)) {
                out.push(v.clone());
            }
        }
        if out.is_empty() { verses } else { out }
    }

    /// Slides as `(tag, text)`. `max_lines == 0` means unlimited lines per slide.
    pub fn slides(&self, max_lines: usize) -> Vec<(String, String)> {
        let mut out = Vec::new();
        for v in self.ordered_verses() {
            let mut chunks: Vec<Vec<&str>> = vec![Vec::new()];
            for line in v.text.lines() {
                if line.trim() == SLIDE_BREAK {
                    chunks.push(Vec::new());
                } else {
                    chunks.last_mut().unwrap().push(line);
                }
            }
            for chunk in chunks {
                if chunk.is_empty() {
                    continue;
                }
                if max_lines == 0 || chunk.len() <= max_lines {
                    out.push((v.tag.clone(), chunk.join("\n")));
                } else {
                    for part in chunk.chunks(max_lines) {
                        out.push((v.tag.clone(), part.join("\n")));
                    }
                }
            }
        }
        out
    }

    pub fn footer(&self) -> String {
        let mut parts = vec![self.title.clone()];
        if !self.authors.is_empty() {
            parts.push(self.authors.join(", "));
        }
        if !self.copyright.is_empty() {
            parts.push(format!("\u{a9} {}", self.copyright));
        }
        if !self.ccli_number.is_empty() {
            parts.push(format!("CCLI {}", self.ccli_number));
        }
        parts.join(" | ")
    }
}

// ---------------------------------------------------------------- OpenLyrics

fn esc(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

pub fn to_openlyrics(song: &Song) -> String {
    let mut x = String::new();
    x.push_str("<?xml version='1.0' encoding='UTF-8'?>\n");
    x.push_str("<song xmlns=\"http://openlyrics.info/namespace/2009/song\" version=\"0.8\" createdIn=\"OpenLP-rs\">\n");
    x.push_str("  <properties>\n    <titles>\n");
    x.push_str(&format!("      <title>{}</title>\n", esc(&song.title)));
    if !song.alternate_title.is_empty() {
        x.push_str(&format!("      <title>{}</title>\n", esc(&song.alternate_title)));
    }
    x.push_str("    </titles>\n");
    if !song.verse_order.trim().is_empty() {
        x.push_str(&format!("    <verseOrder>{}</verseOrder>\n", esc(&song.verse_order.to_lowercase())));
    }
    if !song.copyright.is_empty() {
        x.push_str(&format!("    <copyright>{}</copyright>\n", esc(&song.copyright)));
    }
    if !song.ccli_number.is_empty() {
        x.push_str(&format!("    <ccliNo>{}</ccliNo>\n", esc(&song.ccli_number)));
    }
    if !song.authors.is_empty() {
        x.push_str("    <authors>\n");
        for a in &song.authors {
            x.push_str(&format!("      <author>{}</author>\n", esc(a)));
        }
        x.push_str("    </authors>\n");
    }
    if !song.comments.is_empty() {
        x.push_str(&format!("    <comments><comment>{}</comment></comments>\n", esc(&song.comments)));
    }
    x.push_str("  </properties>\n  <lyrics>\n");
    for v in song.verses() {
        x.push_str(&format!("    <verse name=\"{}\">\n      <lines>", esc(&v.tag.to_lowercase())));
        let lines: Vec<String> = v.text.lines().map(esc).collect();
        x.push_str(&lines.join("<br/>"));
        x.push_str("</lines>\n    </verse>\n");
    }
    x.push_str("  </lyrics>\n</song>\n");
    x
}

fn collect_text(node: roxmltree::Node, out: &mut String) {
    for c in node.children() {
        if c.is_text() {
            out.push_str(c.text().unwrap_or(""));
        } else if c.is_element() {
            match c.tag_name().name() {
                "br" => out.push('\n'),
                "chord" => {}
                _ => collect_text(c, out),
            }
        }
    }
}

fn child_text(node: roxmltree::Node, name: &str) -> Option<String> {
    node.descendants()
        .find(|n| n.is_element() && n.tag_name().name() == name)
        .map(|n| {
            let mut s = String::new();
            collect_text(n, &mut s);
            s.trim().to_string()
        })
}

pub fn from_openlyrics(xml: &str) -> Result<Song> {
    let doc = roxmltree::Document::parse(xml).context("invalid OpenLyrics XML")?;
    let root = doc.root_element();
    if root.tag_name().name() != "song" {
        bail!("not an OpenLyrics song (root element is <{}>)", root.tag_name().name());
    }
    let mut song = Song::default();
    let titles: Vec<String> = root
        .descendants()
        .filter(|n| n.is_element() && n.tag_name().name() == "title")
        .map(|n| {
            let mut s = String::new();
            collect_text(n, &mut s);
            s.trim().to_string()
        })
        .filter(|s| !s.is_empty())
        .collect();
    song.title = titles.first().cloned().unwrap_or_default();
    song.alternate_title = titles.get(1).cloned().unwrap_or_default();
    if song.title.is_empty() {
        bail!("song has no title");
    }
    song.authors = root
        .descendants()
        .filter(|n| n.is_element() && n.tag_name().name() == "author")
        .map(|n| {
            let mut s = String::new();
            collect_text(n, &mut s);
            s.trim().to_string()
        })
        .filter(|s| !s.is_empty())
        .collect();
    song.copyright = child_text(root, "copyright").unwrap_or_default();
    song.ccli_number = child_text(root, "ccliNo").unwrap_or_default();
    song.verse_order = child_text(root, "verseOrder").unwrap_or_default().to_uppercase();
    song.comments = child_text(root, "comment").unwrap_or_default();

    let lyrics_el = root
        .descendants()
        .find(|n| n.is_element() && n.tag_name().name() == "lyrics")
        .context("song has no <lyrics>")?;
    let mut out = String::new();
    for verse in lyrics_el.children().filter(|n| n.is_element() && n.tag_name().name() == "verse") {
        let name = verse.attribute("name").unwrap_or("v1").to_uppercase();
        let mut text = String::new();
        for lines in verse.children().filter(|n| n.is_element() && n.tag_name().name() == "lines") {
            let mut t = String::new();
            collect_text(lines, &mut t);
            if !text.is_empty() {
                text.push('\n');
            }
            text.push_str(&t.lines().map(|l| l.trim()).collect::<Vec<_>>().join("\n"));
        }
        out.push_str(&format!("[{}]\n{}\n\n", name, text.trim()));
    }
    song.lyrics = out.trim_end().to_string();
    Ok(song)
}

// ------------------------------------------------------------------ OpenSong

pub fn from_opensong(xml: &str) -> Result<Song> {
    let doc = roxmltree::Document::parse(xml).context("invalid OpenSong XML")?;
    let root = doc.root_element();
    if root.tag_name().name() != "song" {
        bail!("not an OpenSong song");
    }
    let get = |n: &str| child_text(root, n).unwrap_or_default();
    let mut song = Song {
        title: get("title"),
        authors: get("author")
            .split([',', ';'])
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect(),
        copyright: get("copyright"),
        ccli_number: get("ccli"),
        verse_order: get("presentation").to_uppercase(),
        comments: get("user1"),
        ..Default::default()
    };
    if song.title.is_empty() {
        bail!("song has no title");
    }
    let raw = root
        .descendants()
        .find(|n| n.is_element() && n.tag_name().name() == "lyrics")
        .and_then(|n| n.text())
        .unwrap_or("");
    let mut out = String::new();
    for line in raw.lines() {
        let t = line.trim_end();
        if t.starts_with('.') || t.starts_with(';') {
            continue; // chord / comment line
        }
        if tag_of(t).is_some() {
            out.push_str(&format!("\n{}\n", t.trim().to_uppercase()));
        } else if t.trim() == "---" {
            out.push_str(SLIDE_BREAK);
            out.push('\n');
        } else {
            // lyric lines begin with a single space (optionally prefixed with a verse number)
            let l = t.strip_prefix(' ').unwrap_or(t);
            let l = if l.len() > 1 && l.as_bytes()[0].is_ascii_digit() && l.as_bytes()[1] == b' ' {
                &l[2..]
            } else {
                l
            };
            out.push_str(&l.replace("||", "\n"));
            out.push('\n');
        }
    }
    song.lyrics = out.trim().to_string();
    Ok(song)
}

/// Import a song file in either OpenLyrics or OpenSong format (auto-detected).
pub fn import_song_xml(xml: &str) -> Result<Song> {
    if xml.contains("openlyrics.info") || xml.contains("<lyrics>") && xml.contains("<verse") {
        from_openlyrics(xml)
    } else {
        from_opensong(xml)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Song {
        Song {
            title: "Amazing Grace".into(),
            authors: vec!["John Newton".into()],
            copyright: "Public Domain".into(),
            lyrics: "[V1]\nAmazing grace how sweet the sound\nThat saved a wretch like me\n[---]\nI once was lost\nBut now am found\n[C]\nChorus line\n[V2]\nSecond verse".into(),
            verse_order: "V1 C V2 C".into(),
            ..Default::default()
        }
    }

    #[test]
    fn parses_verses() {
        let v = sample().verses();
        assert_eq!(v.iter().map(|v| v.tag.as_str()).collect::<Vec<_>>(), ["V1", "C", "V2"]);
    }

    #[test]
    fn untagged_lyrics_split_on_blank_lines() {
        let v = parse_lyrics("a\nb\n\nc\nd");
        assert_eq!(v.len(), 2);
        assert_eq!(v[1].tag, "V2");
    }

    #[test]
    fn slides_follow_verse_order_and_breaks() {
        let s = sample().slides(0);
        let tags: Vec<_> = s.iter().map(|x| x.0.as_str()).collect();
        assert_eq!(tags, ["V1", "V1", "C", "V2", "C"]);
        assert_eq!(s[1].1, "I once was lost\nBut now am found");
    }

    #[test]
    fn max_lines_splits() {
        let mut song = sample();
        song.lyrics = "[V1]\n1\n2\n3\n4\n5".into();
        song.verse_order.clear();
        let s = song.slides(2);
        assert_eq!(s.len(), 3);
        assert_eq!(s[2].1, "5");
    }

    #[test]
    fn openlyrics_roundtrip() {
        let song = sample();
        let xml = to_openlyrics(&song);
        let back = from_openlyrics(&xml).unwrap();
        assert_eq!(back.title, song.title);
        assert_eq!(back.authors, song.authors);
        assert_eq!(back.copyright, song.copyright);
        assert_eq!(back.verse_order, "V1 C V2 C");
        assert_eq!(back.slides(0), song.slides(0));
    }

    #[test]
    fn opensong_import() {
        let xml = "<song><title>Test &amp; Song</title><author>A, B</author><presentation>V1 C</presentation>\
<lyrics>[V1]\n.C   G\n First line\n Second line\n[C]\n Chorus</lyrics></song>";
        let s = import_song_xml(xml).unwrap();
        assert_eq!(s.title, "Test & Song");
        assert_eq!(s.authors, ["A", "B"]);
        assert_eq!(s.slides(0)[0].1, "First line\nSecond line");
        assert_eq!(s.slides(0)[1].0, "C");
    }

    #[test]
    fn rejects_garbage() {
        assert!(import_song_xml("<x/>").is_err());
        assert!(import_song_xml("not xml").is_err());
    }

    #[test]
    fn labels() {
        assert_eq!(tag_label("V2"), "Verse 2");
        assert_eq!(tag_label("C"), "Chorus");
    }
}
