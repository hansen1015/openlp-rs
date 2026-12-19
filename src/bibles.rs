//! Bibles: book table, reference parsing, passage lookup, text search, importers.

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

/// (name, OSIS id)
pub const BOOKS: [(&str, &str); 66] = [
    ("Genesis", "Gen"), ("Exodus", "Exod"), ("Leviticus", "Lev"), ("Numbers", "Num"),
    ("Deuteronomy", "Deut"), ("Joshua", "Josh"), ("Judges", "Judg"), ("Ruth", "Ruth"),
    ("1 Samuel", "1Sam"), ("2 Samuel", "2Sam"), ("1 Kings", "1Kgs"), ("2 Kings", "2Kgs"),
    ("1 Chronicles", "1Chr"), ("2 Chronicles", "2Chr"), ("Ezra", "Ezra"), ("Nehemiah", "Neh"),
    ("Esther", "Esth"), ("Job", "Job"), ("Psalms", "Ps"), ("Proverbs", "Prov"),
    ("Ecclesiastes", "Eccl"), ("Song of Solomon", "Song"), ("Isaiah", "Isa"), ("Jeremiah", "Jer"),
    ("Lamentations", "Lam"), ("Ezekiel", "Ezek"), ("Daniel", "Dan"), ("Hosea", "Hos"),
    ("Joel", "Joel"), ("Amos", "Amos"), ("Obadiah", "Obad"), ("Jonah", "Jonah"),
    ("Micah", "Mic"), ("Nahum", "Nah"), ("Habakkuk", "Hab"), ("Zephaniah", "Zeph"),
    ("Haggai", "Hag"), ("Zechariah", "Zech"), ("Malachi", "Mal"), ("Matthew", "Matt"),
    ("Mark", "Mark"), ("Luke", "Luke"), ("John", "John"), ("Acts", "Acts"),
    ("Romans", "Rom"), ("1 Corinthians", "1Cor"), ("2 Corinthians", "2Cor"), ("Galatians", "Gal"),
    ("Ephesians", "Eph"), ("Philippians", "Phil"), ("Colossians", "Col"), ("1 Thessalonians", "1Thess"),
    ("2 Thessalonians", "2Thess"), ("1 Timothy", "1Tim"), ("2 Timothy", "2Tim"), ("Titus", "Titus"),
    ("Philemon", "Phlm"), ("Hebrews", "Heb"), ("James", "Jas"), ("1 Peter", "1Pet"),
    ("2 Peter", "2Pet"), ("1 John", "1John"), ("2 John", "2John"), ("3 John", "3John"),
    ("Jude", "Jude"), ("Revelation", "Rev"),
];

/// Books with a single chapter (Obadiah, Philemon, 2 John, 3 John, Jude): "Jude 5" means verse 5.
const SINGLE_CHAPTER: [u8; 5] = [31, 57, 63, 64, 65];

fn norm(s: &str) -> String {
    s.chars().filter(|c| c.is_alphanumeric()).collect::<String>().to_lowercase()
}

/// Resolve a user supplied book name/abbreviation to a 1-based book number.
pub fn find_book(name: &str) -> Option<u8> {
    let n = norm(name);
    if n.len() < 2 {
        return None;
    }
    let aliases: [(&str, u8); 10] = [
        ("jn", 43), ("ps", 19), ("psalm", 19), ("song", 22), ("songofsongs", 22),
        ("sos", 22), ("rev", 66), ("revelations", 66), ("php", 50), ("jas", 59),
    ];
    if let Some((_, b)) = aliases.iter().find(|(a, _)| *a == n) {
        return Some(*b);
    }
    for (i, (full, osis)) in BOOKS.iter().enumerate() {
        if norm(full) == n || norm(osis) == n {
            return Some(i as u8 + 1);
        }
    }
    for (i, (full, _)) in BOOKS.iter().enumerate() {
        if norm(full).starts_with(&n) {
            return Some(i as u8 + 1);
        }
    }
    None
}

pub fn book_name(book: u8) -> &'static str {
    BOOKS.get(book.wrapping_sub(1) as usize).map(|b| b.0).unwrap_or("?")
}

fn find_book_by_osis(code: &str) -> Option<u8> {
    BOOKS.iter().position(|(_, o)| o.eq_ignore_ascii_case(code)).map(|i| i as u8 + 1)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Reference {
    pub book: u8,
    pub ch_start: u32,
    pub v_start: Option<u32>,
    pub ch_end: u32,
    pub v_end: Option<u32>,
}

impl Reference {
    pub fn label(&self) -> String {
        let b = book_name(self.book);
        match (self.v_start, self.v_end) {
            (None, _) if self.ch_start == self.ch_end => format!("{b} {}", self.ch_start),
            (None, _) => format!("{b} {}-{}", self.ch_start, self.ch_end),
            (Some(vs), Some(ve)) if self.ch_start == self.ch_end && vs == ve => {
                format!("{b} {}:{vs}", self.ch_start)
            }
            (Some(vs), Some(ve)) if self.ch_start == self.ch_end => format!("{b} {}:{vs}-{ve}", self.ch_start),
            (Some(vs), Some(ve)) => format!("{b} {}:{vs}-{}:{ve}", self.ch_start, self.ch_end),
            (Some(vs), None) => format!("{b} {}:{vs}", self.ch_start),
        }
    }
}

/// Parse things like "John 3:16", "1 Cor 13:4-7", "Ps 23", "Gen 1:1-2:3", "Jude 5", "Rom 1-3".
pub fn parse_reference(input: &str) -> Option<Reference> {
    let s = input.trim();
    let pos = s.rfind(|c: char| c.is_alphabetic() || c == '.')?;
    let split = pos + s[pos..].chars().next()?.len_utf8();
    let book = find_book(&s[..split])?;
    let rest: String = s[split..].chars().filter(|c| !c.is_whitespace()).collect();
    if rest.is_empty() {
        return None;
    }
    let num = |t: &str| t.parse::<u32>().ok().filter(|n| *n > 0);
    let (left, right) = match rest.split_once('-') {
        Some((l, r)) => (l.to_string(), Some(r.to_string())),
        None => (rest.clone(), None),
    };
    let single = SINGLE_CHAPTER.contains(&book);
    if let Some((c, v)) = left.split_once(':') {
        let (c, v) = (num(c)?, num(v)?);
        return Some(match right {
            None => Reference { book, ch_start: c, v_start: Some(v), ch_end: c, v_end: Some(v) },
            Some(r) => match r.split_once(':') {
                Some((c2, v2)) => {
                    let (c2, v2) = (num(c2)?, num(v2)?);
                    if (c2, v2) < (c, v) {
                        return None;
                    }
                    Reference { book, ch_start: c, v_start: Some(v), ch_end: c2, v_end: Some(v2) }
                }
                None => {
                    let v2 = num(&r)?;
                    if v2 < v {
                        return None;
                    }
                    Reference { book, ch_start: c, v_start: Some(v), ch_end: c, v_end: Some(v2) }
                }
            },
        });
    }
    let a = num(&left)?;
    if single {
        let b = match &right {
            Some(r) => num(r)?,
            None => a,
        };
        if b < a {
            return None;
        }
        return Some(Reference { book, ch_start: 1, v_start: Some(a), ch_end: 1, v_end: Some(b) });
    }
    let b = match &right {
        Some(r) => num(r)?,
        None => a,
    };
    if b < a {
        return None;
    }
    Some(Reference { book, ch_start: a, v_start: None, ch_end: b, v_end: None })
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BVerse {
    pub book: u8,
    pub chapter: u32,
    pub verse: u32,
    pub text: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Bible {
    pub name: String,
    pub verses: Vec<BVerse>,
}

impl Bible {
    pub fn new(name: &str, mut verses: Vec<BVerse>) -> Bible {
        verses.sort_by_key(|v| (v.book, v.chapter, v.verse));
        Bible { name: name.to_string(), verses }
    }

    pub fn passage(&self, r: &Reference) -> Vec<&BVerse> {
        let lo = (r.ch_start, r.v_start.unwrap_or(0));
        let hi = (r.ch_end, r.v_end.unwrap_or(u32::MAX));
        self.verses
            .iter()
            .filter(|v| v.book == r.book && (v.chapter, v.verse) >= lo && (v.chapter, v.verse) <= hi)
            .collect()
    }

    /// Case-insensitive text search; every whitespace separated word must match.
    pub fn search(&self, query: &str, limit: usize) -> Vec<&BVerse> {
        let words: Vec<String> = query.split_whitespace().map(|w| w.to_lowercase()).collect();
        if words.is_empty() {
            return vec![];
        }
        self.verses
            .iter()
            .filter(|v| {
                let t = v.text.to_lowercase();
                words.iter().all(|w| t.contains(w.as_str()))
            })
            .take(limit)
            .collect()
    }

    /// Compact text form used for persistence.
    pub fn to_compact(&self) -> String {
        let mut s = String::with_capacity(self.verses.len() * 80);
        for v in &self.verses {
            s.push_str(&format!("{}\t{}\t{}\t{}\n", v.book, v.chapter, v.verse, v.text.replace(['\t', '\n'], " ")));
        }
        s
    }

    pub fn from_compact(name: &str, data: &str) -> Bible {
        let verses = data
            .lines()
            .filter_map(|l| {
                let mut p = l.splitn(4, '\t');
                Some(BVerse {
                    book: p.next()?.parse().ok()?,
                    chapter: p.next()?.parse().ok()?,
                    verse: p.next()?.parse().ok()?,
                    text: p.next()?.to_string(),
                })
            })
            .collect();
        Bible { name: name.to_string(), verses }
    }
}

/// Group verses into slides of at most `max_chars` characters (at least one verse each).
pub fn passage_slides(verses: &[&BVerse], max_chars: usize) -> Vec<String> {
    let mut slides = Vec::new();
    let mut cur = String::new();
    for v in verses {
        let piece = format!("{} {}", v.verse, v.text.trim());
        if !cur.is_empty() && max_chars > 0 && cur.chars().count() + piece.chars().count() + 1 > max_chars {
            slides.push(std::mem::take(&mut cur));
        }
        if !cur.is_empty() {
            cur.push(' ');
        }
        cur.push_str(&piece);
    }
    if !cur.is_empty() {
        slides.push(cur);
    }
    slides
}

// ------------------------------------------------------------------ importers

/// CSV with columns: book, chapter, verse, text. Book is a name/abbreviation or 1-66.
/// An optional header row is skipped.
pub fn import_csv(name: &str, data: &str) -> Result<Bible> {
    let mut rdr = csv::ReaderBuilder::new().has_headers(false).flexible(true).from_reader(data.as_bytes());
    let mut verses = Vec::new();
    for (i, rec) in rdr.records().enumerate() {
        let rec = rec.with_context(|| format!("CSV row {}", i + 1))?;
        if rec.len() < 4 {
            bail!("CSV row {} has {} columns, expected 4 (book,chapter,verse,text)", i + 1, rec.len());
        }
        let (Ok(ch), Ok(vs)) = (rec[1].trim().parse::<u32>(), rec[2].trim().parse::<u32>()) else {
            if i == 0 {
                continue; // header
            }
            bail!("CSV row {}: chapter/verse are not numbers", i + 1);
        };
        let b = rec[0].trim();
        let book = match b.parse::<u8>() {
            Ok(n) if (1..=66).contains(&n) => n,
            _ => find_book(b).with_context(|| format!("CSV row {}: unknown book '{b}'", i + 1))?,
        };
        verses.push(BVerse { book, chapter: ch, verse: vs, text: rec[3].trim().to_string() });
    }
    if verses.is_empty() {
        bail!("no verses found");
    }
    Ok(Bible::new(name, verses))
}

/// OpenSong bible XML: <bible><b n="Genesis"><c n="1"><v n="1">text</v>...
pub fn import_opensong(name: &str, xml: &str) -> Result<Bible> {
    let doc = roxmltree::Document::parse(xml).context("invalid XML")?;
    if doc.root_element().tag_name().name() != "bible" {
        bail!("not an OpenSong bible");
    }
    let mut verses = Vec::new();
    for b in doc.descendants().filter(|n| n.has_tag_name("b")) {
        let bname = b.attribute("n").unwrap_or("");
        let Some(book) = find_book(bname) else { continue };
        for c in b.children().filter(|n| n.has_tag_name("c")) {
            let Some(ch) = c.attribute("n").and_then(|x| x.parse().ok()) else { continue };
            for v in c.children().filter(|n| n.has_tag_name("v")) {
                let Some(vs) = v.attribute("n").and_then(|x| x.parse().ok()) else { continue };
                let text: String = v.descendants().filter(|n| n.is_text()).filter_map(|n| n.text()).collect();
                verses.push(BVerse { book, chapter: ch, verse: vs, text: text.trim().to_string() });
            }
        }
    }
    if verses.is_empty() {
        bail!("no verses found");
    }
    Ok(Bible::new(name, verses))
}

fn parse_osis_id(id: &str) -> Option<(u8, u32, u32)> {
    let id = id.split_whitespace().next()?;
    let mut p = id.split('.');
    let book = find_book_by_osis(p.next()?)?;
    Some((book, p.next()?.parse().ok()?, p.next()?.parse().ok()?))
}

/// OSIS XML, both container (`<verse osisID>..</verse>`) and milestone (`sID`/`eID`) styles.
pub fn import_osis(name: &str, xml: &str) -> Result<Bible> {
    let opts = roxmltree::ParsingOptions { allow_dtd: true, ..Default::default() };
    let doc = roxmltree::Document::parse_with_options(xml, opts).context("invalid XML")?;
    let mut verses = Vec::new();
    let in_note = |n: roxmltree::Node| {
        n.ancestors().any(|a| a.is_element() && matches!(a.tag_name().name(), "note" | "rdg"))
    };
    let mut current: Option<(u8, u32, u32, String)> = None;
    for node in doc.descendants() {
        if node.is_element() && node.tag_name().name() == "verse" {
            if node.attribute("sID").is_some() {
                if let Some((b, c, v, t)) = current.take() {
                    verses.push(BVerse { book: b, chapter: c, verse: v, text: t.trim().to_string() });
                }
                current = node.attribute("osisID").and_then(parse_osis_id).map(|(b, c, v)| (b, c, v, String::new()));
            } else if node.attribute("eID").is_some() {
                if let Some((b, c, v, t)) = current.take() {
                    verses.push(BVerse { book: b, chapter: c, verse: v, text: t.trim().to_string() });
                }
            } else if let Some((b, c, v)) = node.attribute("osisID").and_then(parse_osis_id) {
                let text: String = node
                    .descendants()
                    .filter(|n| n.is_text() && !in_note(*n))
                    .filter_map(|n| n.text())
                    .collect();
                let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
                verses.push(BVerse { book: b, chapter: c, verse: v, text });
            }
        } else if node.is_text() && !in_note(node) {
            if let Some((_, _, _, t)) = current.as_mut() {
                t.push_str(node.text().unwrap_or(""));
            }
        }
    }
    for v in &mut verses {
        v.text = v.text.split_whitespace().collect::<Vec<_>>().join(" ");
    }
    verses.retain(|v| !v.text.is_empty());
    if verses.is_empty() {
        bail!("no verses found");
    }
    Ok(Bible::new(name, verses))
}

/// Import a bible file, detecting OSIS / OpenSong / CSV.
pub fn import_auto(name: &str, data: &str) -> Result<Bible> {
    let t = data.trim_start();
    if t.starts_with('<') {
        if t.contains("<osis") {
            import_osis(name, data)
        } else {
            import_opensong(name, data)
        }
    } else {
        import_csv(name, data)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tiny() -> Bible {
        import_csv(
            "T",
            "book,chapter,verse,text\nJohn,3,16,For God so loved the world\nJohn,3,17,For God sent not his Son\nJohn,4,1,Next chapter\n1 Corinthians,13,4,Love is patient\n",
        )
        .unwrap()
    }

    #[test]
    fn book_lookup() {
        assert_eq!(find_book("John"), Some(43));
        assert_eq!(find_book("1 Cor"), Some(46));
        assert_eq!(find_book("1cor."), Some(46));
        assert_eq!(find_book("ps"), Some(19));
        assert_eq!(find_book("Phil"), Some(50));
        assert_eq!(find_book("Philem"), Some(57));
        assert_eq!(find_book("Jude"), Some(65));
        assert_eq!(find_book("Judg"), Some(7));
        assert_eq!(find_book("Rev"), Some(66));
        assert_eq!(find_book("xyz"), None);
    }

    #[test]
    fn reference_parsing() {
        let r = parse_reference("John 3:16").unwrap();
        assert_eq!((r.book, r.ch_start, r.v_start, r.ch_end, r.v_end), (43, 3, Some(16), 3, Some(16)));
        let r = parse_reference("1 Cor 13:4-7").unwrap();
        assert_eq!((r.book, r.v_start, r.v_end), (46, Some(4), Some(7)));
        let r = parse_reference("Ps 23").unwrap();
        assert_eq!((r.book, r.ch_start, r.v_start, r.ch_end), (19, 23, None, 23));
        let r = parse_reference("Gen 1:1-2:3").unwrap();
        assert_eq!((r.ch_start, r.ch_end, r.v_end), (1, 2, Some(3)));
        let r = parse_reference("Jude 5").unwrap();
        assert_eq!((r.book, r.ch_start, r.v_start), (65, 1, Some(5)));
        let r = parse_reference("Rom 1-3").unwrap();
        assert_eq!((r.ch_start, r.ch_end, r.v_start), (1, 3, None));
        assert!(parse_reference("John").is_none());
        assert!(parse_reference("John 3:16-2").is_none());
        assert!(parse_reference("Nope 3:1").is_none());
        assert_eq!(parse_reference("john 3:16-18").unwrap().label(), "John 3:16-18");
    }

    #[test]
    fn passage_and_search() {
        let b = tiny();
        let p = b.passage(&parse_reference("John 3:16-17").unwrap());
        assert_eq!(p.len(), 2);
        assert_eq!(b.passage(&parse_reference("John 3:17-4:1").unwrap()).len(), 2);
        assert_eq!(b.passage(&parse_reference("John 3").unwrap()).len(), 2);
        assert_eq!(b.search("god LOVED", 10).len(), 1);
        assert!(b.search("", 10).is_empty());
    }

    #[test]
    fn slide_grouping() {
        let b = tiny();
        let p = b.passage(&parse_reference("John 3").unwrap());
        assert_eq!(passage_slides(&p, 0).len(), 1);
        assert_eq!(passage_slides(&p, 30).len(), 2);
        assert!(passage_slides(&p, 30)[0].starts_with("16 For God"));
    }

    #[test]
    fn compact_roundtrip() {
        let b = tiny();
        let back = Bible::from_compact("T", &b.to_compact());
        assert_eq!(back.verses, b.verses);
    }

    #[test]
    fn opensong_and_osis() {
        let os = "<bible><b n=\"Genesis\"><c n=\"1\"><v n=\"1\">In the beginning</v><v n=\"2\">Void</v></c></b></bible>";
        let b = import_auto("O", os).unwrap();
        assert_eq!(b.verses.len(), 2);
        let osis = "<osis><osisText><div type=\"book\" osisID=\"Gen\"><chapter osisID=\"Gen.1\">\
<verse osisID=\"Gen.1.1\">In the <note>skip</note>beginning</verse>\
<verse sID=\"Gen.1.2\" osisID=\"Gen.1.2\"/>And the earth<verse eID=\"Gen.1.2\"/></chapter></div></osisText></osis>";
        let b = import_auto("X", osis).unwrap();
        assert_eq!(b.verses.len(), 2);
        assert_eq!(b.verses[0].text, "In the beginning");
        assert_eq!(b.verses[1].text, "And the earth");
    }

    #[test]
    fn csv_errors() {
        assert!(import_csv("x", "Nope,1,1,t").is_err());
        assert!(import_csv("x", "").is_err());
        assert!(import_csv("x", "John,1").is_err());
    }
}
