//! PDF support using the Windows built-in PDF renderer (`Windows.Data.Pdf`), so no extra
//! libraries or downloads are needed. Pages are rendered to PNG files that the output window
//! shows like any other image, which makes every page fit the screen.

use anyhow::{Result, bail};
use std::path::{Path, PathBuf};

#[cfg(windows)]
mod imp {
    use anyhow::{Context, Result, anyhow};
    use windows::Data::Pdf::{PdfDocument, PdfPageRenderOptions};
    use windows::Storage::Streams::{DataReader, InMemoryRandomAccessStream};
    use windows::Storage::StorageFile;
    use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize};
    use windows::core::HSTRING;

    /// WinRT calls are made on a dedicated multi-threaded-apartment thread.
    fn on_mta<T: Send + 'static>(f: impl FnOnce() -> Result<T> + Send + 'static) -> Result<T> {
        std::thread::spawn(move || {
            unsafe {
                let _ = RoInitialize(RO_INIT_MULTITHREADED);
            }
            f()
        })
        .join()
        .map_err(|_| anyhow!("the PDF renderer crashed"))?
    }

    fn open(path: &str) -> Result<PdfDocument> {
        // StorageFile wants a plain absolute Windows path.
        let p = path.replace('/', "\\");
        let file = StorageFile::GetFileFromPathAsync(&HSTRING::from(p.as_str()))
            .and_then(|op| op.join())
            .with_context(|| format!("cannot open {path}"))?;
        PdfDocument::LoadFromFileAsync(&file)
            .and_then(|op| op.join())
            .with_context(|| format!("{path} is not a readable PDF (it may be password protected)"))
    }

    pub fn page_count(path: &str) -> Result<u32> {
        let path = path.to_string();
        on_mta(move || Ok(open(&path)?.PageCount()?))
    }

    /// Render one page (1-based) to PNG bytes `width` pixels wide.
    pub fn render_png(path: &str, page: u32, width: u32) -> Result<Vec<u8>> {
        let path = path.to_string();
        on_mta(move || {
            let doc = open(&path)?;
            let p = doc.GetPage(page.saturating_sub(1)).context("no such page")?;
            let opts = PdfPageRenderOptions::new()?;
            opts.SetDestinationWidth(width)?;
            let stream = InMemoryRandomAccessStream::new()?;
            p.RenderWithOptionsToStreamAsync(&stream, &opts)?.join()?;
            let size = stream.Size()? as u32;
            let reader = DataReader::CreateDataReader(&stream.GetInputStreamAt(0)?)?;
            reader.LoadAsync(size)?.join()?;
            let mut buf = vec![0u8; size as usize];
            reader.ReadBytes(&mut buf)?;
            Ok(buf)
        })
    }
}

#[cfg(not(windows))]
mod imp {
    //! macOS and Linux: the pure-Rust `hayro` rasterizer.
    use anyhow::{Context, Result, anyhow};
    use hayro::hayro_interpret::InterpreterSettings;
    use hayro::hayro_syntax::Pdf;
    use hayro::vello_cpu::color::palette::css::WHITE;
    use hayro::{PixmapSettings, RenderCache, RenderSettings, render};

    fn load(path: &str) -> Result<Pdf> {
        let data = std::fs::read(path).with_context(|| format!("cannot open {path}"))?;
        Pdf::new(data).map_err(|e| anyhow!("{path} is not a readable PDF ({e:?})"))
    }

    pub fn page_count(path: &str) -> Result<u32> {
        Ok(load(path)?.pages().len() as u32)
    }

    /// Render one page (1-based) to PNG bytes `width` pixels wide.
    pub fn render_png(path: &str, page: u32, width: u32) -> Result<Vec<u8>> {
        let pdf = load(path)?;
        let pages = pdf.pages();
        let p = pages.get(page.saturating_sub(1) as usize).context("no such page")?;
        let (w, _) = p.render_dimensions();
        let scale = (width as f32 / w.max(1.0)).clamp(0.1, 8.0);
        let cache = RenderCache::new();
        let px = render(
            p,
            &cache,
            &InterpreterSettings::default(),
            &RenderSettings::default(),
            &PixmapSettings { x_scale: scale, y_scale: scale, bg_color: WHITE },
        );
        px.into_png().map_err(|e| anyhow!("PNG encode failed: {e:?}"))
    }
}

pub fn page_count(path: &str) -> Result<u32> {
    let n = imp::page_count(path)?;
    if n == 0 {
        bail!("the PDF has no pages");
    }
    Ok(n)
}

/// Render a page to a cached PNG in `cache_dir` and return its path. The cache key includes the
/// file's size and modification time, so edits to the PDF are picked up.
pub fn render_page(path: &str, page: u32, width: u32, cache_dir: &Path) -> Result<PathBuf> {
    use std::hash::{Hash, Hasher};
    let meta = std::fs::metadata(path)?;
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (path, meta.len(), meta.modified().ok(), page, width).hash(&mut h);
    std::fs::create_dir_all(cache_dir)?;
    let out = cache_dir.join(format!("pdf-{:016x}.png", h.finish()));
    if !out.exists() {
        let png = imp::render_png(path, page, width)?;
        let tmp = out.with_extension("tmp");
        std::fs::write(&tmp, png)?;
        std::fs::rename(&tmp, &out)?;
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_pdf(pages: usize) -> Vec<u8> {
        let mut body = String::from("%PDF-1.4\n");
        let mut offs: Vec<usize> = Vec::new();
        let mut add = |body: &mut String, s: String| {
            offs.push(body.len());
            body.push_str(&format!("{} 0 obj\n{}\nendobj\n", offs.len(), s));
        };
        add(&mut body, "<< /Type /Catalog /Pages 2 0 R >>".into());
        let kids: Vec<String> = (0..pages).map(|i| format!("{} 0 R", 3 + i * 2)).collect();
        add(&mut body, format!("<< /Type /Pages /Kids [{}] /Count {} >>", kids.join(" "), pages));
        let font_id = 3 + pages * 2;
        for i in 0..pages {
            let c = format!("BT /F1 60 Tf 100 380 Td (PAGE {}) Tj ET", i + 1);
            add(&mut body, format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents {} 0 R /Resources << /Font << /F1 {} 0 R >> >> >>", 4 + i * 2, font_id));
            add(&mut body, format!("<< /Length {} >>\nstream\n{}\nendstream", c.len(), c));
        }
        add(&mut body, "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".into());
        let xref = body.len();
        body.push_str(&format!("xref\n0 {}\n0000000000 65535 f \n", offs.len() + 1));
        for o in &offs {
            body.push_str(&format!("{o:010} 00000 n \n"));
        }
        body.push_str(&format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n", offs.len() + 1));
        body.into_bytes()
    }

    #[test]
    fn counts_and_renders_pages() {
        let dir = tempfile::tempdir().unwrap();
        let pdf = dir.path().join("my deck.pdf");
        std::fs::write(&pdf, make_pdf(3)).unwrap();
        let path = pdf.to_string_lossy().to_string();
        assert_eq!(page_count(&path).unwrap(), 3);
        let png = render_page(&path, 2, 800, &dir.path().join("cache")).unwrap();
        let bytes = std::fs::read(&png).unwrap();
        assert_eq!(&bytes[..8], b"\x89PNG\r\n\x1a\n");
        let img = image::load_from_memory(&bytes).unwrap();
        assert_eq!(img.width(), 800);
        assert!(img.height() > 900, "portrait page should be taller than wide");
        // cached: second call returns the same file
        assert_eq!(render_page(&path, 2, 800, &dir.path().join("cache")).unwrap(), png);
        // different page -> different file
        assert_ne!(render_page(&path, 3, 800, &dir.path().join("cache")).unwrap(), png);
    }

    #[test]
    fn bad_files_are_errors() {
        let dir = tempfile::tempdir().unwrap();
        let junk = dir.path().join("junk.pdf");
        std::fs::write(&junk, b"not a pdf").unwrap();
        assert!(page_count(&junk.to_string_lossy()).is_err());
        assert!(page_count(&dir.path().join("missing.pdf").to_string_lossy()).is_err());
    }
}
