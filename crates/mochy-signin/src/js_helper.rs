//! `mochy-signin --js-helper [--data <dir>]` — the hidden JavaScript runtime
//! of mochy-innertube's stream walk (signature/`n` challenges and BotGuard
//! PoTokens). The desktop counterpart of Android's `CipherWebView`,
//! `EjsNTransformSolver` and `PoTokenWebView`.
//!
//! * A never-shown window holds one WebView2 (InPrivate, own data folder).
//! * Requests arrive as JSON lines on stdin (see
//!   `mochy_innertube::js::protocol`) and are forwarded into the page; the
//!   page answers through `window.ipc.postMessage` and each answer is
//!   printed as one line on stdout. stdin closing (mochy-app gone) or `quit`
//!   ends the process.
//!
//! Security: the page is served by this process at `https://www.youtube.com/`
//! (BotGuard expects that origin, Android loads it the same way) from an
//! intercept-everything resource handler: the helper page, the three solver
//! scripts and the cached player script are the only answers, every other
//! request gets a 403. On top of that DNS resolution is disabled for the
//! WebView's browser process, the page has a strict CSP, navigation away and
//! new windows are refused, and the only host object is wry's `ipc` channel.
//! The BotGuard service calls are made by mochy-innertube, not by the page.

use std::cell::RefCell;
use std::io::{BufRead, Write};
use std::path::PathBuf;
use std::rc::Rc;

use mochy_innertube::js::protocol::{MAX_PLAYER_JS_BYTES, Op, Request, Response};
use webview2_com::Microsoft::Web::WebView2::Win32::COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL;
use webview2_com::WebResourceRequestedEventHandler;
use windows::Win32::UI::Shell::SHCreateMemStream;
use windows::core::{HSTRING, PWSTR};
use winit::application::ApplicationHandler;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::window::{Window, WindowId};
use wry::WebViewExtWindows;

const ORIGIN: &str = "https://www.youtube.com";
const PAGE_URL: &str = "https://www.youtube.com/";
const ASSET_PREFIX: &str = "https://www.youtube.com/mochy-helper/";

const PAGE_HTML: &str = include_str!("../assets/js_helper.html");
/// yt-dlp/ejs solver bundled with meriyah + astring (assets/solver/LICENSES.txt).
const SOLVER_JS: &str = include_str!("../assets/solver/yt.solver.js");

/// Scripts may only come from the page itself (inline + its own origin,
/// which is fully intercepted); BotGuard and the solver need `eval`.
const CSP: &str = "default-src 'none'; script-src 'self' 'unsafe-inline' 'unsafe-eval'; connect-src 'self'; \
                   base-uri 'none'; form-action 'none'; frame-src 'none'; worker-src 'none'";

/// wry's own defaults, plus: no DNS at all (nothing intercepted can reach
/// the network) and no background networking.
const BROWSER_ARGS: &str = "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection \
                            --disable-background-networking --no-pings \
                            --host-resolver-rules=\"MAP * ~NOTFOUND\"";

enum HostEvent {
    Line(String),
    StdinClosed,
    Ipc(String),
}

/// What one intercepted request is answered with.
#[derive(Debug, PartialEq)]
struct Served {
    status: i32,
    content_type: &'static str,
    body: Vec<u8>,
}

/// Route an intercepted URL (pure; unit-tested).
fn route(uri: &str, player: Option<&[u8]>) -> Served {
    let forbidden = Served { status: 403, content_type: "text/plain", body: Vec::new() };
    let path = uri.split(['?', '#']).next().unwrap_or(uri);
    if path == PAGE_URL || path == ORIGIN {
        return Served { status: 200, content_type: "text/html; charset=utf-8", body: PAGE_HTML.as_bytes().to_vec() };
    }
    let Some(name) = path.strip_prefix(ASSET_PREFIX) else { return forbidden };
    let js = "application/javascript; charset=utf-8";
    match name {
        "yt.solver.js" => Served { status: 200, content_type: js, body: SOLVER_JS.as_bytes().to_vec() },
        "player.js" => match player {
            Some(bytes) => Served { status: 200, content_type: js, body: bytes.to_vec() },
            None => Served { status: 404, content_type: "text/plain", body: Vec::new() },
        },
        _ => forbidden,
    }
}

/// Only `.js` files of sane size are read for `load_player`.
fn read_player(path: &str) -> Result<Vec<u8>, String> {
    let p = PathBuf::from(path);
    if p.extension().and_then(|e| e.to_str()) != Some("js") {
        return Err("player path must be a .js file".into());
    }
    let len = std::fs::metadata(&p).map_err(|e| format!("player script: {e}"))?.len();
    if len > MAX_PLAYER_JS_BYTES {
        return Err("player script too large".into());
    }
    std::fs::read(&p).map_err(|e| format!("player script: {e}"))
}

fn emit(resp: &Response) {
    let mut out = std::io::stdout().lock();
    if writeln!(out, "{}", resp.encode()).and_then(|_| out.flush()).is_err() {
        // The app is gone.
        std::process::exit(0);
    }
}

struct App {
    proxy: EventLoopProxy<HostEvent>,
    data_dir: PathBuf,
    context: Option<wry::WebContext>,
    window: Option<Window>,
    webview: Option<wry::WebView>,
    player: Rc<RefCell<Option<Vec<u8>>>>,
    ready: bool,
    queue: Vec<Request>,
}

impl App {
    fn start(&mut self, el: &ActiveEventLoop) -> Result<(), String> {
        let attrs = Window::default_attributes().with_title("Mochy JS helper").with_visible(false);
        let window = el.create_window(attrs).map_err(|e| format!("window: {e}"))?;
        let _ = std::fs::create_dir_all(&self.data_dir);
        let context = self.context.insert(wry::WebContext::new(Some(self.data_dir.clone())));
        let proxy = self.proxy.clone();
        let navigated = std::cell::Cell::new(false);
        let webview = {
            use wry::WebViewBuilderExtWindows;
            wry::WebViewBuilder::new_with_web_context(context)
                .with_incognito(true)
                .with_devtools(false)
                .with_hotkeys_zoom(false)
                .with_autoplay(false)
                .with_background_throttling(wry::BackgroundThrottlingPolicy::Disabled)
                .with_additional_browser_args(BROWSER_ARGS)
                .with_browser_accelerator_keys(false)
                .with_default_context_menus(false)
                // Exactly one navigation: the initial load of the helper page.
                // Later ones are refused too, even to the page itself — the
                // solver's setup code assigns `location`, which would reload
                // the page and drop the loaded player.
                .with_navigation_handler(move |url| {
                    let allowed = url == PAGE_URL && !navigated.replace(true);
                    if !allowed {
                        eprintln!("js-helper: navigation refused");
                    }
                    allowed
                })
                .with_new_window_req_handler(|_, _| wry::NewWindowResponse::Deny)
                .with_download_started_handler(|_, _| false)
                .with_ipc_handler(move |req| {
                    let _ = proxy.send_event(HostEvent::Ipc(req.body().clone()));
                })
                .build(&window)
                .map_err(|e| format!("WebView2: {e}"))?
        };
        self.intercept(&webview).map_err(|e| format!("WebView2 intercept: {e}"))?;
        webview.load_url(PAGE_URL).map_err(|e| format!("load: {e}"))?;
        self.window = Some(window);
        self.webview = Some(webview);
        Ok(())
    }

    /// Answer every request of the WebView from here (see module docs).
    fn intercept(&self, webview: &wry::WebView) -> windows::core::Result<()> {
        let core = webview.webview();
        let env = webview.environment();
        let player = self.player.clone();
        let mut token: i64 = 0;
        unsafe {
            core.AddWebResourceRequestedFilter(&HSTRING::from("*"), COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL)?;
            core.add_WebResourceRequested(
                &WebResourceRequestedEventHandler::create(Box::new(move |_, args| {
                    let Some(args) = args else { return Ok(()) };
                    let request = args.Request()?;
                    let mut uri = PWSTR::null();
                    request.Uri(&mut uri)?;
                    let uri = webview2_com::take_pwstr(uri);
                    let served = route(&uri, player.borrow().as_deref());
                    if served.status != 200 {
                        eprintln!("js-helper: refused {} ({})", uri.split('?').next().unwrap_or(""), served.status);
                    }
                    let stream = if served.body.is_empty() { None } else { SHCreateMemStream(Some(&served.body)) };
                    let mut headers = format!("Content-Type: {}\r\nCache-Control: no-store", served.content_type);
                    if served.content_type.starts_with("text/html") {
                        headers.push_str(&format!("\r\nContent-Security-Policy: {CSP}"));
                    }
                    let reason = if served.status == 200 { "OK" } else { "Forbidden" };
                    let response = env.CreateWebResourceResponse(
                        stream.as_ref(),
                        served.status,
                        &HSTRING::from(reason),
                        &HSTRING::from(headers),
                    )?;
                    args.SetResponse(&response)?;
                    Ok(())
                })),
                &mut token,
            )?;
        }
        Ok(())
    }

    fn forward(&mut self, req: Request) {
        if !self.ready {
            self.queue.push(req);
            return;
        }
        let Some(webview) = &self.webview else { return };
        // Re-serialized from the parsed request: pure JSON data, never code.
        let script = format!("window.__mochy.handle({});", req.encode());
        if let Err(e) = webview.evaluate_script(&script) {
            emit(&Response::err(req.id, format!("evaluate: {e}")));
        }
    }

    fn on_line(&mut self, el: &ActiveEventLoop, line: &str) {
        if line.trim().is_empty() {
            return;
        }
        let req = match Request::decode(line) {
            Ok(r) => r,
            Err(e) => {
                eprintln!("js-helper: {e}");
                return;
            }
        };
        match &req.op {
            Op::Quit => el.exit(),
            Op::LoadPlayer { path, .. } => match read_player(path) {
                Ok(bytes) => {
                    *self.player.borrow_mut() = Some(bytes);
                    self.forward(req);
                }
                Err(e) => emit(&Response::err(req.id, e)),
            },
            _ => self.forward(req),
        }
    }

    fn on_ipc(&mut self, body: &str) {
        let Ok(resp) = Response::decode(body) else {
            eprintln!("js-helper: page sent a non-protocol message");
            return;
        };
        if resp.event.as_deref() == Some("ready") {
            if self.ready {
                // The page started over: whatever it held (player, minter) is gone.
                eprintln!("js-helper: page reloaded, exiting so the app starts a fresh helper");
                std::process::exit(3);
            }
            self.ready = true;
            if !body.contains("\"solver\":true") {
                eprintln!("js-helper: solver scripts did not load");
            }
            emit(&Response::event("ready"));
            for req in std::mem::take(&mut self.queue) {
                self.forward(req);
            }
            return;
        }
        if resp.id.is_some() {
            emit(&resp);
        }
    }
}

impl ApplicationHandler<HostEvent> for App {
    fn resumed(&mut self, el: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        if let Err(e) = self.start(el) {
            eprintln!("js-helper: {e}");
            std::process::exit(1);
        }
    }

    fn window_event(&mut self, el: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        if let WindowEvent::CloseRequested = event {
            el.exit();
        }
    }

    fn user_event(&mut self, el: &ActiveEventLoop, event: HostEvent) {
        match event {
            HostEvent::Line(line) => self.on_line(el, &line),
            HostEvent::StdinClosed => el.exit(),
            HostEvent::Ipc(body) => self.on_ipc(&body),
        }
    }
}

/// Run the helper until `quit` or stdin closes.
pub fn run(args: &[String]) -> ! {
    let mut data_dir = std::env::temp_dir().join("mochy-js-helper");
    let mut it = args.iter();
    while let Some(a) = it.next() {
        if a == "--data"
            && let Some(d) = it.next()
        {
            data_dir = PathBuf::from(d);
        }
    }
    let event_loop = match EventLoop::<HostEvent>::with_user_event().build() {
        Ok(el) => el,
        Err(e) => {
            eprintln!("js-helper: event loop: {e}");
            std::process::exit(1);
        }
    };
    event_loop.set_control_flow(ControlFlow::Wait);
    let proxy = event_loop.create_proxy();
    {
        let proxy = proxy.clone();
        std::thread::Builder::new()
            .name("js-helper-stdin".into())
            .spawn(move || {
                let stdin = std::io::stdin();
                for line in stdin.lock().lines() {
                    let Ok(line) = line else { break };
                    if proxy.send_event(HostEvent::Line(line)).is_err() {
                        return;
                    }
                }
                let _ = proxy.send_event(HostEvent::StdinClosed);
            })
            .expect("stdin thread");
    }
    let mut app = App {
        proxy,
        data_dir,
        context: None,
        window: None,
        webview: None,
        player: Rc::new(RefCell::new(None)),
        ready: false,
        queue: Vec::new(),
    };
    let result = event_loop.run_app(&mut app);
    drop(app.webview.take());
    if let Err(e) = result {
        eprintln!("js-helper: {e}");
        std::process::exit(1);
    }
    std::process::exit(0);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn routes_only_local_content() {
        let page = route("https://www.youtube.com/", None);
        assert_eq!(page.status, 200);
        assert!(page.content_type.starts_with("text/html"));
        assert_eq!(route("https://www.youtube.com/mochy-helper/yt.solver.js?x=1", None).status, 200);
        assert_eq!(route("https://www.youtube.com/mochy-helper/meriyah.js", None).status, 403);
        assert_eq!(route("https://www.youtube.com/mochy-helper/player.js?h=abc", None).status, 404);
        let p = route("https://www.youtube.com/mochy-helper/player.js?h=abc", Some(b"var a"));
        assert_eq!((p.status, p.body.as_slice()), (200, b"var a".as_slice()));
        for url in [
            "https://www.youtube.com/favicon.ico",
            "https://www.youtube.com/mochy-helper/../secret",
            "https://www.youtube.com/mochy-helper/other.js",
            "https://www.google.com/",
            "https://evil.example/mochy-helper/meriyah.js",
            "http://www.youtube.com/",
            "https://www.youtube.com.evil/",
        ] {
            assert_eq!(route(url, Some(b"x")).status, 403, "{url}");
        }
    }

    #[test]
    fn player_reads_are_restricted() {
        assert!(read_player("C:/Windows/win.ini").unwrap_err().contains(".js"));
        assert!(read_player("Z:/missing/player_x.js").is_err());
        let p = std::env::temp_dir().join(format!("mochy-js-helper-test-{}.js", std::process::id()));
        std::fs::write(&p, "var x = 1;").unwrap();
        assert_eq!(read_player(&p.to_string_lossy()).unwrap(), b"var x = 1;");
        let _ = std::fs::remove_file(p);
    }

    #[test]
    fn page_wires_the_protocol() {
        assert!(PAGE_HTML.contains("/mochy-helper/yt.solver.js"));
        assert!(PAGE_HTML.contains("window.__mochy"));
        assert!(PAGE_HTML.contains("window.ipc.postMessage"));
        assert!(SOLVER_JS.contains("SPDX-License-Identifier: Unlicense"));
        assert!(SOLVER_JS.starts_with("/*!"), "license banner first");
    }
}
