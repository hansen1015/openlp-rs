//! The projector output window.
//!
//! It runs as a separate process (`openlp-rs --output`) so that it can own its own native event
//! loop. The window hosts a system web view (WebView2 on Windows, WKWebView on macOS, WebKitGTK on
//! Linux), which gives us video/audio playback and images with no extra codecs or libraries.
//!
//! Protocol (one JSON object per line):
//! * control -> output on stdin: `{"type":"state",..}`, `{"type":"cmd","cmd":"play","val":0}`,
//!   `{"type":"place","monitor":0,"fullscreen":true}`
//! * output -> control on stdout: `{"type":"monitors","names":[..]}`,
//!   `{"type":"status","time":..,"duration":..,"paused":..,"volume":..,"loop":..}`,
//!   `{"type":"fullscreen","on":..}`

use crate::core::{Blank, OutputState};
use serde_json::json;

/// Convert a local path into a `file:///` URL.
pub fn file_url(path: &str) -> String {
    let p = path.replace('\\', "/");
    let mut out = String::from("file:///");
    let p = p.trim_start_matches('/');
    for (i, b) in p.bytes().enumerate() {
        let keep = b.is_ascii_alphanumeric()
            || matches!(b, b'-' | b'_' | b'.' | b'~' | b'/')
            || (b == b':' && i == 1); // drive letter colon
        if keep {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn hex(c: [u8; 3]) -> String {
    format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2])
}

/// The JSON line the control window sends for a given state.
pub fn state_message(s: &OutputState) -> String {
    json!({
        "type": "state",
        "blank": match s.blank { Blank::Off => "off", Blank::Black => "black", Blank::Theme => "theme", Blank::Desktop => "desktop" },
        "text": s.text,
        "footer": s.footer,
        "image_url": s.image.as_deref().map(file_url),
        "media_url": s.media.as_deref().map(file_url),
        "pdf_url": s.pdf.as_ref().map(|(p, n)| format!("{}#page={n}&toolbar=0&navpanes=0&scrollbar=0&view=Fit", file_url(p))),
        "alert": s.alert,
        "bg": hex(s.settings.bg_color),
        "fg": hex(s.settings.text_color),
        "font": s.settings.font_size,
    })
    .to_string()
}

pub fn cmd_message(cmd: &str, val: f64) -> String {
    json!({ "type": "cmd", "cmd": cmd, "val": val }).to_string()
}

pub fn place_message(monitor: usize, fullscreen: bool) -> String {
    json!({ "type": "place", "monitor": monitor, "fullscreen": fullscreen }).to_string()
}

const PAGE: &str = r##"<!doctype html>
<html><head><meta charset="utf-8"><title>OpenLP-rs output</title>
<style>
html,body{margin:0;height:100%;overflow:hidden;background:#000;font-family:'Segoe UI',Arial,sans-serif;cursor:none;user-select:none}
#text{position:fixed;left:4%;right:4%;top:3%;bottom:11%;display:flex;align-items:center;justify-content:center;text-align:center;white-space:pre-wrap;line-height:1.25;font-weight:600;overflow:hidden}
#footer{position:fixed;left:2%;right:2%;bottom:1.5vh;text-align:center;opacity:.8;font-size:3vh}
#img{position:fixed;inset:0;width:100%;height:100%;object-fit:contain;display:none}
#vid{position:fixed;inset:0;width:100%;height:100%;object-fit:contain;background:#000;display:none;z-index:5}
#pdfbox{position:fixed;inset:0;background:#fff;display:none;z-index:4}
#pdfbox iframe{width:100%;height:100%;border:0}
#alert{position:fixed;left:0;right:0;top:0;padding:1.5vh 2vw;background:#b41e1e;color:#fff;text-align:center;font-size:5vh;font-weight:600;display:none;z-index:9}
</style></head><body>
<img id="img"><div id="pdfbox"></div><div id="text"></div><div id="footer"></div><video id="vid" playsinline></video><div id="alert"></div>
<script>
let lastErr='', dbl=false;
window.addEventListener('error',e=>{lastErr=String(e.message)+' @'+e.lineno;});
const $=id=>document.getElementById(id);
const vid=$('vid'), pdfbox=$('pdfbox'), img=$('img'), text=$('text');
let wasPlaying=false, mediaUrl=null, pdfUrl=null, fontVh=5.2;
function fit(){
  let size=fontVh; text.style.fontSize=size+'vh';
  while(size>1.5 && (text.scrollHeight>text.clientHeight+1 || text.scrollWidth>text.clientWidth+1)){size*=0.93; text.style.fontSize=size+'vh';}
}
function setState(s){
  const blank=s.blank!=='off';
  document.body.style.background=s.blank==='black'?'#000':s.bg;
  text.style.color=s.fg; $('footer').style.color=s.fg;
  fontVh=s.font/1080*100;
  text.textContent=blank?'':s.text; $('footer').textContent=blank?'':s.footer;
  if(!blank) fit();
  // image
  if(!blank&&s.image_url){ if(img.getAttribute('src')!==s.image_url) img.src=s.image_url; img.style.display='block'; } else { img.style.display='none'; }
  // pdf: show the container first, then (re)create the viewer so it gets a real size and honours #page=N
  if(!blank&&s.pdf_url){
    pdfbox.style.display='block';
    if(pdfUrl!==s.pdf_url){ pdfUrl=s.pdf_url; pdfbox.innerHTML=''; const f=document.createElement('iframe'); f.src=s.pdf_url; pdfbox.appendChild(f); }
  } else { pdfbox.style.display='none'; if(!s.pdf_url){ pdfbox.innerHTML=''; pdfUrl=null; } }
  // media
  const base=s.media_url;
  if(base!==mediaUrl){ mediaUrl=base; wasPlaying=!!base; if(base){vid.src=base; vid.play().catch(()=>{});} else {vid.pause(); vid.removeAttribute('src'); vid.load();} }
  if(!blank&&base){ if(vid.style.display!=='block'){vid.style.display='block'; if(wasPlaying) vid.play().catch(()=>{});} }
  else if(vid.style.display!=='none'){ wasPlaying=!vid.paused; vid.pause(); vid.style.display='none'; }
  const a=$('alert'); if(s.alert){a.textContent=s.alert;a.style.display='block';} else a.style.display='none';
}
function cmd(c,v){
  switch(c){
    case 'play': vid.play().catch(()=>{}); wasPlaying=true; break;
    case 'pause': vid.pause(); wasPlaying=false; break;
    case 'stop': vid.pause(); vid.currentTime=0; wasPlaying=false; break;
    case 'seek': vid.currentTime=v; break;
    case 'volume': vid.volume=Math.max(0,Math.min(1,v)); break;
    case 'loop': vid.loop=!!v; break;
  }
}
// Rust polls this (page -> Rust messaging via window.ipc is unavailable for file:// pages).
function poll(){ const st = mediaUrl ? {time:vid.currentTime||0,duration:isFinite(vid.duration)?vid.duration:0,paused:vid.paused,volume:vid.volume,loop:vid.loop,ended:vid.ended} : null; const d=dbl; dbl=false; return JSON.stringify({status:st,dbl:d,err:lastErr}); }
document.addEventListener('dblclick',()=>{dbl=true;});
window.addEventListener('resize',fit);

</script></body></html>"##;

pub fn run() {
    use std::io::{BufRead, Write};
    use tao::dpi::{LogicalSize, PhysicalPosition};
    use tao::event::{Event, WindowEvent};
    use tao::event_loop::{ControlFlow, EventLoopBuilder};
    use tao::window::{Fullscreen, WindowBuilder};
    use wry::WebViewBuilder;
    #[cfg(windows)]
    use wry::WebViewBuilderExtWindows;
    #[cfg(target_os = "linux")]
    use tao::platform::unix::WindowExtUnix;
    #[cfg(target_os = "linux")]
    use wry::WebViewBuilderExtUnix;

    #[derive(Debug)]
    enum Msg {
        Line(String),
        ToggleFullscreen,
        Poll,
        Exit,
    }

    // Windows loads the page from disk. macOS and Linux serve it (and local media) over loopback
    // HTTP, because their web views restrict file:// pages.
    #[cfg(windows)]
    let (page_url, media_base): (String, Option<String>) = {
        let dir = std::env::temp_dir().join("openlp-rs");
        let _ = std::fs::create_dir_all(&dir);
        let page_path = dir.join("output.html");
        if let Err(e) = std::fs::write(&page_path, PAGE) {
            eprintln!("cannot write output page: {e}");
            return;
        }
        (file_url(&page_path.to_string_lossy()), None)
    };
    #[cfg(not(windows))]
    let (page_url, media_base): (String, Option<String>) = match crate::serve::start(PAGE) {
        Ok(s) => (format!("{}/page.html", s.base), Some(s.base)),
        Err(e) => {
            eprintln!("{e:#}");
            return;
        }
    };

    let event_loop = EventLoopBuilder::<Msg>::with_user_event().build();
    let proxy = event_loop.create_proxy();
    let window = WindowBuilder::new()
        .with_title("OpenLP-rs Output")
        .with_inner_size(LogicalSize::new(1024.0, 576.0))
        .build(&event_loop)
        .expect("create output window");

    let builder = WebViewBuilder::new().with_url(page_url);
    #[cfg(windows)]
    let builder = builder
        .with_additional_browser_args("--autoplay-policy=no-user-gesture-required --allow-file-access-from-files");
    #[cfg(any(windows, target_os = "macos"))]
    let webview = builder
        .build(&window)
        .expect("create webview (on Windows, is the Microsoft WebView2 runtime installed?)");
    #[cfg(target_os = "linux")]
    let webview = builder
        .build_gtk(window.default_vbox().expect("gtk window"))
        .expect("create webview (is libwebkit2gtk-4.1 installed?)");

    // The page cannot post messages to us (wry's IPC rejects file:// origins), so poll it.
    let poll_proxy = proxy.clone();
    std::thread::spawn(move || {
        loop {
            std::thread::sleep(std::time::Duration::from_millis(500));
            if poll_proxy.send_event(Msg::Poll).is_err() {
                break;
            }
        }
    });
    let cb_proxy = proxy.clone();
    let names: Vec<String> = window
        .available_monitors()
        .enumerate()
        .map(|(i, m)| format!("{}: {} ({}x{})", i + 1, m.name().unwrap_or_default(), m.size().width, m.size().height))
        .collect();
    {
        let mut out = std::io::stdout().lock();
        let _ = writeln!(out, "{}", json!({ "type": "monitors", "names": names }));
        let _ = out.flush();
    }

    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines() {
            match line {
                Ok(l) => {
                    let _ = proxy.send_event(Msg::Line(l));
                }
                Err(_) => break,
            }
        }
        let _ = proxy.send_event(Msg::Exit);
    });

    let place = |window: &tao::window::Window, monitor: usize, fullscreen: bool| {
        let mons: Vec<_> = window.available_monitors().collect();
        let mon = mons.get(monitor).or(mons.first()).cloned();
        if fullscreen {
            window.set_fullscreen(Some(Fullscreen::Borderless(mon)));
        } else {
            window.set_fullscreen(None);
            if let Some(m) = mon {
                let p = m.position();
                window.set_outer_position(PhysicalPosition::new(p.x + 60, p.y + 60));
            }
        }
    };

    event_loop.run(move |event, _, flow| {
        *flow = ControlFlow::Wait;
        match event {
            Event::UserEvent(Msg::Line(line)) => {
                let Ok(v) = serde_json::from_str::<serde_json::Value>(&line) else { return };
                match v.get("type").and_then(|t| t.as_str()) {
                    Some("state") => {
                        let hide = v.get("blank").and_then(|b| b.as_str()) == Some("desktop");
                        window.set_visible(!hide);
                        let mut v = v.clone();
                        if let Some(base) = &media_base {
                            crate::serve::rewrite_urls(&mut v, base);
                        }
                        let _ = webview.evaluate_script(&format!("setState({v})"));
                    }
                    Some("cmd") => {
                        let c = v.get("cmd").and_then(|c| c.as_str()).unwrap_or("");
                        let val = v.get("val").and_then(|c| c.as_f64()).unwrap_or(0.0);
                        let _ = webview.evaluate_script(&format!("cmd({},{})", json!(c), val));
                    }
                    Some("place") => {
                        let m = v.get("monitor").and_then(|m| m.as_u64()).unwrap_or(0) as usize;
                        let f = v.get("fullscreen").and_then(|f| f.as_bool()).unwrap_or(false);
                        place(&window, m, f);
                    }
                    _ => {}
                }
            }
            Event::UserEvent(Msg::Poll) => {
                let proxy = cb_proxy.clone();
                let _ = webview.evaluate_script_with_callback("poll()", move |res| {
                    // `res` is the JSON encoding of the string returned by poll().
                    let Ok(inner) = serde_json::from_str::<String>(&res) else { return };
                    let Ok(v) = serde_json::from_str::<serde_json::Value>(&inner) else { return };
                    if v["dbl"].as_bool() == Some(true) {
                        let _ = proxy.send_event(Msg::ToggleFullscreen);
                    }
                    let mut out = std::io::stdout().lock();
                    if let Some(st) = v.get("status").filter(|s| !s.is_null()) {
                        let mut st = st.clone();
                        st["type"] = json!("status");
                        let _ = writeln!(out, "{st}");
                    }
                    if let Some(e) = v["err"].as_str().filter(|e| !e.is_empty()) {
                        let _ = writeln!(out, "{}", json!({ "type": "jserror", "message": e }));
                    }
                    let _ = out.flush();
                });
            }
            Event::UserEvent(Msg::ToggleFullscreen) => {
                let on = window.fullscreen().is_none();
                let cur = window.current_monitor();
                if on {
                    window.set_fullscreen(Some(Fullscreen::Borderless(cur)));
                } else {
                    window.set_fullscreen(None);
                }
                let mut out = std::io::stdout().lock();
                let _ = writeln!(out, "{}", json!({ "type": "fullscreen", "on": on }));
                let _ = out.flush();
            }
            Event::UserEvent(Msg::Exit)
            | Event::WindowEvent { event: WindowEvent::CloseRequested, .. } => *flow = ControlFlow::Exit,
            _ => {}
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_urls() {
        assert_eq!(file_url("C:\\Users\\me\\My Videos\\a b.mp4"), "file:///C:/Users/me/My%20Videos/a%20b.mp4");
        assert_eq!(file_url("D:/x/y#1.pdf"), "file:///D:/x/y%231.pdf");
        assert_eq!(file_url("C:\\Pics\\caf\u{e9}.png"), "file:///C:/Pics/caf%C3%A9.png");
    }

    #[test]
    fn state_message_shape() {
        let mut s = OutputState { text: "Hello".into(), ..Default::default() };
        s.pdf = Some(("C:/d.pdf".into(), 4));
        s.alert = Some("Hi".into());
        let v: serde_json::Value = serde_json::from_str(&state_message(&s)).unwrap();
        assert_eq!(v["type"], "state");
        assert_eq!(v["blank"], "off");
        assert_eq!(v["text"], "Hello");
        assert_eq!(v["bg"], "#000000");
        assert_eq!(v["fg"], "#ffffff");
        assert!(v["pdf_url"].as_str().unwrap().starts_with("file:///C:/d.pdf#page=4"));
        assert!(v["media_url"].is_null());
        assert_eq!(v["alert"], "Hi");
        let c: serde_json::Value = serde_json::from_str(&cmd_message("seek", 12.5)).unwrap();
        assert_eq!((c["cmd"].as_str().unwrap(), c["val"].as_f64().unwrap()), ("seek", 12.5));
    }
}