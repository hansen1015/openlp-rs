//! Saving and loading the library on disk (`%APPDATA%\OpenLP-rs` on Windows, `~/Library/Application Support/OpenLP-rs` on macOS, `~/.local/share/OpenLP-rs` on Linux).

use crate::bibles::Bible;
use crate::core::{Core, Library};
use anyhow::{Context, Result};
use std::path::{Path, PathBuf};

pub fn data_dir() -> PathBuf {
    let home = || std::env::var_os("HOME").map(PathBuf::from);
    let base = if cfg!(windows) {
        std::env::var_os("APPDATA").map(PathBuf::from)
    } else if cfg!(target_os = "macos") {
        home().map(|h| h.join("Library").join("Application Support"))
    } else {
        std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .or_else(|| home().map(|h| h.join(".local").join("share")))
    };
    // OPENLP_RS_DATA overrides the location (handy for portable use and testing).
    if let Some(d) = std::env::var_os("OPENLP_RS_DATA") {
        return PathBuf::from(d);
    }
    base.unwrap_or_else(|| PathBuf::from(".")).join("OpenLP-rs")
}

fn safe_name(name: &str) -> String {
    let s: String = name.chars().map(|c| if c.is_alphanumeric() || c == '-' || c == '_' || c == ' ' { c } else { '_' }).collect();
    format!("{}.tsv", s.trim())
}

/// Write atomically: temp file, then rename.
fn write_atomic(path: &Path, data: &[u8]) -> Result<()> {
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, data).with_context(|| format!("writing {}", tmp.display()))?;
    std::fs::rename(&tmp, path).with_context(|| format!("replacing {}", path.display()))?;
    Ok(())
}

pub fn save(dir: &Path, core: &Core) -> Result<()> {
    let bdir = dir.join("bibles");
    std::fs::create_dir_all(&bdir)?;
    write_atomic(&dir.join("library.json"), serde_json::to_string_pretty(&core.lib)?.as_bytes())?;
    let mut keep = Vec::new();
    for b in &core.bibles {
        let file = safe_name(&b.name);
        let path = bdir.join(&file);
        // Bibles are large and rarely change: only rewrite when missing or the size differs.
        let data = format!("#name\t{}\n{}", b.name, b.to_compact());
        let same = std::fs::metadata(&path).map(|m| m.len() == data.len() as u64).unwrap_or(false);
        if !same {
            write_atomic(&path, data.as_bytes())?;
        }
        keep.push(file);
    }
    for e in std::fs::read_dir(&bdir)?.flatten() {
        let n = e.file_name().to_string_lossy().to_string();
        if n.ends_with(".tsv") && !keep.contains(&n) {
            let _ = std::fs::remove_file(e.path());
        }
    }
    Ok(())
}

pub fn load(dir: &Path, core: &mut Core) -> Result<()> {
    let lib_path = dir.join("library.json");
    if lib_path.exists() {
        let text = std::fs::read_to_string(&lib_path).context("reading library.json")?;
        let mut lib: Library = serde_json::from_str(&text).context("library.json is damaged")?;
        lib.next_song_id = lib.next_song_id.max(lib.songs.iter().map(|s| s.id + 1).max().unwrap_or(1));
        lib.next_custom_id = lib.next_custom_id.max(lib.custom.iter().map(|c| c.id + 1).max().unwrap_or(1));
        core.lib = lib;
    }
    let bdir = dir.join("bibles");
    if let Ok(rd) = std::fs::read_dir(&bdir) {
        let mut files: Vec<_> = rd.flatten().filter(|e| e.file_name().to_string_lossy().ends_with(".tsv")).collect();
        files.sort_by_key(|e| e.file_name());
        for e in files {
            let text = std::fs::read_to_string(e.path())?;
            if let Some((first, rest)) = text.split_once('\n') {
                if let Some(name) = first.strip_prefix("#name\t") {
                    core.bibles.push(Bible::from_compact(name, rest));
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bibles::import_csv;
    use crate::songs::Song;

    #[test]
    fn save_and_load_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let mut c = Core::new();
        c.save_song(Song { title: "A".into(), lyrics: "[V1]\nx".into(), ..Default::default() }).unwrap();
        c.add_bible(import_csv("My/Bible:1", "John,3,16,For God\n").unwrap());
        c.lib.settings.font_size = 70.0;
        let item = c.song_item(1).unwrap();
        c.service_add(item);
        save(dir.path(), &c).unwrap();

        let mut d = Core::new();
        load(dir.path(), &mut d).unwrap();
        assert_eq!(d.lib.songs.len(), 1);
        assert_eq!(d.lib.settings.font_size, 70.0);
        assert_eq!(d.lib.service.len(), 1);
        assert_eq!(d.bibles.len(), 1);
        assert_eq!(d.bibles[0].name, "My/Bible:1");
        assert_eq!(d.bibles[0].verses.len(), 1);
        // new songs continue the id sequence
        let id = d.save_song(Song { title: "B".into(), lyrics: "[V1]\ny".into(), ..Default::default() }).unwrap();
        assert_eq!(id, 2);

        // removing a bible removes its file
        c.delete_bible("My/Bible:1");
        save(dir.path(), &c).unwrap();
        let mut e = Core::new();
        load(dir.path(), &mut e).unwrap();
        assert!(e.bibles.is_empty());
    }

    #[test]
    fn load_missing_dir_is_ok_and_corrupt_is_error() {
        let dir = tempfile::tempdir().unwrap();
        let mut c = Core::new();
        load(&dir.path().join("nothing"), &mut c).unwrap();
        std::fs::write(dir.path().join("library.json"), "{ not json").unwrap();
        assert!(load(dir.path(), &mut c).is_err());
    }
}
