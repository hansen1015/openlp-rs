//! A tiny loopback HTTP server used by the output window on macOS and Linux.
//!
//! WKWebView and WebKitGTK restrict `file://` pages (and do not stream video from custom URL
//! schemes reliably), so the output page and any local image/audio/video file are served over
//! plain HTTP with `Range` support from `127.0.0.1`. Every URL carries a random token, so other
//! pages or programs cannot read files through it. Windows loads `file://` URLs directly.

use anyhow::{Result, anyhow};
use serde_json::Value;
use std::io::{Read, Seek, SeekFrom};
use tiny_http::{Header, Response, Server as Http, StatusCode};

pub struct Server {
    /// `http://127.0.0.1:PORT/TOKEN`
    pub base: String,
}

/// Percent-encode everything except unreserved characters.
pub fn pct_encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

pub fn pct_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%'
            && let Some(v) = s.get(i + 1..i + 3).and_then(|h| u8::from_str_radix(h, 16).ok())
        {
            out.push(v);
            i += 3;
            continue;
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Turn a `file:///...` URL (as produced by `output::file_url`) back into a local path.
pub fn url_to_path(url: &str) -> Option<String> {
    let rest = url.strip_prefix("file:///")?;
    let rest = rest.split(['#', '?']).next().unwrap_or("");
    let path = pct_decode(rest);
    let drive = path.as_bytes().get(1) == Some(&b':');
    Some(if drive { path } else { format!("/{path}") })
}

/// Replace every `file:///` string inside a JSON value with a URL served by `base`.
pub fn rewrite_urls(v: &mut Value, base: &str) {
    match v {
        Value::String(s) => {
            if let Some(p) = url_to_path(s) {
                *s = format!("{base}/f?p={}", pct_encode(&p));
            }
        }
        Value::Array(a) => a.iter_mut().for_each(|x| rewrite_urls(x, base)),
        Value::Object(o) => o.values_mut().for_each(|x| rewrite_urls(x, base)),
        _ => {}
    }
}

fn mime(path: &str) -> &'static str {
    let ext = path.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "bmp" => "image/bmp",
        "svg" => "image/svg+xml",
        "mp4" | "m4v" => "video/mp4",
        "mov" => "video/quicktime",
        "webm" => "video/webm",
        "ogv" => "video/ogg",
        "mkv" => "video/x-matroska",
        "mp3" => "audio/mpeg",
        "m4a" | "aac" => "audio/mp4",
        "wav" => "audio/wav",
        "ogg" | "oga" | "opus" => "audio/ogg",
        "flac" => "audio/flac",
        _ => "application/octet-stream",
    }
}

fn header(k: &str, v: &str) -> Header {
    Header::from_bytes(k.as_bytes(), v.as_bytes()).expect("valid header")
}

/// Parse `Range: bytes=a-b` (single range) against a file of `len` bytes.
pub fn parse_range(h: &str, len: u64) -> Option<(u64, u64)> {
    let spec = h.trim().strip_prefix("bytes=")?;
    let (a, b) = spec.split_once('-')?;
    if len == 0 {
        return None;
    }
    let (start, end) = if a.is_empty() {
        let n: u64 = b.parse().ok()?;
        (len.saturating_sub(n), len - 1)
    } else {
        let s: u64 = a.parse().ok()?;
        let e = if b.is_empty() { len - 1 } else { b.parse::<u64>().ok()?.min(len - 1) };
        (s, e)
    };
    (start <= end && start < len).then_some((start, end))
}

fn handle(req: tiny_http::Request, token: &str, page: &str) {
    let url = req.url().to_string();
    let (path, query) = url.split_once('?').unwrap_or((url.as_str(), ""));
    let prefix = format!("/{token}/");
    let Some(route) = path.strip_prefix(&prefix) else {
        let _ = req.respond(Response::empty(404));
        return;
    };
    match route {
        "page.html" => {
            let _ = req.respond(
                Response::from_string(page)
                    .with_header(header("Content-Type", "text/html; charset=utf-8"))
                    .with_header(header("Cache-Control", "no-store")),
            );
        }
        "f" => {
            let file = query
                .split('&')
                .find_map(|kv| kv.strip_prefix("p="))
                .map(pct_decode)
                .filter(|p| !p.is_empty());
            let Some(file) = file else {
                let _ = req.respond(Response::empty(400));
                return;
            };
            let Ok(mut f) = std::fs::File::open(&file) else {
                let _ = req.respond(Response::empty(404));
                return;
            };
            let Ok(len) = f.metadata().map(|m| m.len()) else {
                let _ = req.respond(Response::empty(500));
                return;
            };
            let range = req
                .headers()
                .iter()
                .find(|h| h.field.equiv("Range"))
                .and_then(|h| parse_range(h.value.as_str(), len));
            let ct = header("Content-Type", mime(&file));
            let ar = header("Accept-Ranges", "bytes");
            match range {
                Some((s, e)) => {
                    let n = e - s + 1;
                    if f.seek(SeekFrom::Start(s)).is_err() {
                        let _ = req.respond(Response::empty(500));
                        return;
                    }
                    let resp = Response::new(
                        StatusCode(206),
                        vec![ct, ar, header("Content-Range", &format!("bytes {s}-{e}/{len}"))],
                        f.take(n),
                        Some(n as usize),
                        None,
                    );
                    let _ = req.respond(resp);
                }
                None => {
                    let resp = Response::new(StatusCode(200), vec![ct, ar], f, Some(len as usize), None);
                    let _ = req.respond(resp);
                }
            }
        }
        _ => {
            let _ = req.respond(Response::empty(404));
        }
    }
}

/// Start the server on a random loopback port, serving `page` at `<base>/page.html`.
pub fn start(page: &'static str) -> Result<Server> {
    let http = Http::http("127.0.0.1:0").map_err(|e| anyhow!("cannot start the local media server: {e}"))?;
    let port = http.server_addr().to_ip().map(|a| a.port()).ok_or_else(|| anyhow!("no port"))?;
    let token = {
        use std::hash::{BuildHasher, Hasher};
        let mut h = std::collections::hash_map::RandomState::new().build_hasher();
        h.write_u128(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0));
        h.write_u32(std::process::id());
        format!("{:016x}{:016x}", h.finish(), std::collections::hash_map::RandomState::new().build_hasher().finish())
    };
    let t = token.clone();
    std::thread::spawn(move || {
        for req in http.incoming_requests() {
            let t = t.clone();
            // One thread per request: a video keeps a connection open while the next request
            // (a seek) arrives.
            std::thread::spawn(move || handle(req, &t, page));
        }
    });
    Ok(Server { base: format!("http://127.0.0.1:{port}/{token}") })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn urls_round_trip() {
        assert_eq!(url_to_path("file:///home/me/My%20Videos/a%20b.mp4").unwrap(), "/home/me/My Videos/a b.mp4");
        assert_eq!(url_to_path("file:///C:/Pics/caf%C3%A9.png").unwrap(), "C:/Pics/café.png");
        assert_eq!(url_to_path("https://x/y"), None);
        assert_eq!(pct_decode(&pct_encode("/a b/é#1.png")), "/a b/é#1.png");
        assert_eq!(pct_decode("100%"), "100%");
        assert_eq!(pct_decode("%zz%4"), "%zz%4");
    }

    #[test]
    fn rewrites_nested_urls() {
        let mut v = serde_json::json!({"image_url":"file:///tmp/a%20b.png","text":"file:// no","list":["file:///x.mp4"]});
        rewrite_urls(&mut v, "http://h/t");
        assert_eq!(v["image_url"], "http://h/t/f?p=%2Ftmp%2Fa%20b.png");
        assert_eq!(v["text"], "file:// no");
        assert_eq!(v["list"][0], "http://h/t/f?p=%2Fx.mp4");
    }

    #[test]
    fn range_parsing() {
        assert_eq!(parse_range("bytes=0-9", 100), Some((0, 9)));
        assert_eq!(parse_range("bytes=90-", 100), Some((90, 99)));
        assert_eq!(parse_range("bytes=-10", 100), Some((90, 99)));
        assert_eq!(parse_range("bytes=0-999", 100), Some((0, 99)));
        assert_eq!(parse_range("bytes=100-", 100), None);
        assert_eq!(parse_range("bytes=5-2", 100), None);
        assert_eq!(parse_range("items=0-1", 100), None);
    }

    fn get(url: &str, range: Option<&str>) -> (u16, Vec<u8>, String) {
        use std::io::{BufRead, BufReader};
        let rest = url.strip_prefix("http://").unwrap();
        let (host, path) = rest.split_once('/').unwrap();
        let mut s = std::net::TcpStream::connect(host).unwrap();
        let r = range.map(|r| format!("Range: {r}\r\n")).unwrap_or_default();
        write!(s, "GET /{path} HTTP/1.1\r\nHost: {host}\r\n{r}Connection: close\r\n\r\n").unwrap();
        let mut rd = BufReader::new(s);
        let mut line = String::new();
        rd.read_line(&mut line).unwrap();
        let code: u16 = line.split(' ').nth(1).unwrap().parse().unwrap();
        let mut headers = String::new();
        loop {
            line.clear();
            rd.read_line(&mut line).unwrap();
            if line == "\r\n" || line.is_empty() {
                break;
            }
            headers.push_str(&line.to_ascii_lowercase());
        }
        let mut body = Vec::new();
        rd.read_to_end(&mut body).unwrap();
        (code, body, headers)
    }

    #[test]
    fn serves_page_files_and_ranges() {
        let srv = start("<html>hi</html>").unwrap();
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("my clip.mp4");
        std::fs::write(&f, (0u8..=99).collect::<Vec<_>>()).unwrap();
        let furl = format!("{}/f?p={}", srv.base, pct_encode(&f.to_string_lossy().replace('\\', "/")));

        let (code, body, h) = get(&format!("{}/page.html", srv.base), None);
        assert_eq!((code, body.as_slice()), (200, b"<html>hi</html>".as_slice()));
        assert!(h.contains("text/html"));

        let (code, body, h) = get(&furl, None);
        assert_eq!((code, body.len()), (200, 100));
        assert!(h.contains("video/mp4") && h.contains("accept-ranges: bytes"));

        let (code, body, h) = get(&furl, Some("bytes=10-19"));
        assert_eq!(code, 206);
        assert_eq!(body, (10u8..=19).collect::<Vec<_>>());
        assert!(h.contains("content-range: bytes 10-19/100"));

        // wrong token and missing file are refused
        let bad = srv.base.rsplit_once('/').unwrap().0.to_string() + "/nope/page.html";
        assert_eq!(get(&bad, None).0, 404);
        let (code, _, _) = get(&format!("{}/f?p={}", srv.base, pct_encode("/no/such/file.png")), None);
        assert_eq!(code, 404);
    }
}
