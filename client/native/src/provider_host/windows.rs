use std::{
    borrow::Cow,
    cell::RefCell,
    io::Read,
    path::PathBuf,
    process::{Command, Stdio},
};
#[cfg(all(target_env = "gnu", target_arch = "x86_64"))]
mod loader;
use url::Url;
use webview2_com::{
    LaunchingExternalUriSchemeEventHandler, Microsoft::Web::WebView2::Win32::ICoreWebView2_18,
    WindowCloseRequestedEventHandler,
};
use windows_core::Interface;
use winit::event_loop::EventLoopProxy;
use winit::{
    application::ApplicationHandler,
    dpi::LogicalSize,
    event::WindowEvent,
    event_loop::{ActiveEventLoop, EventLoop},
    window::{Window, WindowId},
};
use wry::{
    http::Response, WebContext, WebView, WebViewBuilder, WebViewBuilderExtWindows,
    WebViewExtWindows,
};

const ASSETS: &[(&str, &[u8])] = include!(concat!(env!("OUT_DIR"), "/provider_assets.rs"));
const LOCAL: &str = "https://qingzhou.assets";
const ENTRY: &str = "/providers/nodes/index.html";
fn valid(key: &str) -> bool {
    matches!(key, "crossdesk" | "osmium")
}

pub fn open(key: &str) -> Result<(), String> {
    if !valid(key) {
        return Err("未知的第三方服务".into());
    }
    let mut child = Command::new(std::env::current_exe().map_err(|e| e.to_string())?)
        .args(["--provider-window", key])
        .stdin(Stdio::piped())
        .spawn()
        .map_err(|e| e.to_string())?;
    // EOF closes the session even when the main application exits unexpectedly.
    let lifetime = child.stdin.take();
    std::thread::spawn(move || {
        let _ = child.wait();
        drop(lifetime);
    });
    Ok(())
}

pub fn run_child() -> Option<Result<(), String>> {
    let mut args = std::env::args_os().skip(1);
    if args.next()?.to_str()? != "--provider-window" {
        return None;
    }
    let key = args
        .next()
        .and_then(|v| v.into_string().ok())
        .unwrap_or_default();
    Some(if valid(&key) {
        run(key)
    } else {
        Err("未知的第三方服务".into())
    })
}

fn run(key: String) -> Result<(), String> {
    #[cfg(all(target_env = "gnu", target_arch = "x86_64"))]
    loader::initialize().map_err(|e| format!("无法载入微软 WebView2 加载器：{e}"))?;
    let events = EventLoop::<()>::with_user_event()
        .build()
        .map_err(|e| e.to_string())?;
    let proxy = events.create_proxy();
    std::thread::spawn(move || {
        let _ = std::io::stdin().read(&mut [0]);
        let _ = proxy.send_event(());
    });
    let mut app = Session {
        close: events.create_proxy(),
        key,
        web: None,
        window: None,
        error: None,
    };
    events.run_app(&mut app).map_err(|e| e.to_string())?;
    app.error.map_or(Ok(()), Err)
}

struct Session {
    close: EventLoopProxy<()>,
    key: String,
    web: Option<WebView>,
    window: Option<Window>,
    error: Option<String>,
}
impl Session {
    fn start(&mut self, events: &ActiveEventLoop) -> Result<(), Box<dyn std::error::Error>> {
        let name = if self.key == "crossdesk" {
            "CrossDesk"
        } else {
            "Osmium"
        };
        let window = events.create_window(
            Window::default_attributes()
                .with_title(format!("轻舟远程 · {name}"))
                .with_inner_size(LogicalSize::new(1080, 740)),
        )?;
        let profile = PathBuf::from(std::env::var_os("LOCALAPPDATA").ok_or("缺少本机用户目录")?)
            .join("QingzhouRemote")
            .join("ProviderProfiles")
            .join(&self.key);
        let mut context = WebContext::new(Some(profile));
        let key = self.key.clone();
        let selected = RefCell::new(None);
        let close = self.close.clone();
        let web = WebViewBuilder::with_web_context(&mut context).with_https_scheme(true)
            .with_custom_protocol("qingzhou".into(), |_, req| {
                let path = req.uri().path();
                let asset = ASSETS.iter().find(|(name, _)| req.uri().authority().is_some_and(|host| host.as_str() == "assets")
                    && req.method() == wry::http::Method::GET && *name == path);
                let mime = match path.rsplit('.').next() { Some("css") => "text/css", Some("html") => "text/html; charset=utf-8", Some("js" | "mjs") => "application/javascript", Some("png") => "image/png", _ => "text/plain; charset=utf-8" };
                let (status, body) = match asset {
                    Some((_, packed)) => match miniz_oxide::inflate::decompress_to_vec(packed) {
                        Ok(bytes) => (200, Cow::Owned(bytes)),
                        Err(_) => (500, Cow::Borrowed(&[][..])),
                    },
                    None => (404, Cow::Borrowed(&[][..])),
                };
                Response::builder().status(status).header("Content-Type", mime)
                    .header("Content-Security-Policy", if path.starts_with("/providers/nodes/") {
                        "default-src 'self'; connect-src 'none'; object-src 'none'; frame-ancestors 'none'; base-uri 'none'"
                    } else { "object-src 'none'; frame-ancestors 'none'; base-uri 'none'" })
                    .header("X-Content-Type-Options", "nosniff").header("Referrer-Policy", "no-referrer")
                    .body(body).unwrap()
            }).with_navigation_handler(move |raw| {
                if key == "crossdesk" && raw == "https://qingzhou.assets/viewer" { let _ = close.send_event(()); return false; }
                navigation(&key, &raw, &mut selected.borrow_mut())
            })
            .with_new_window_req_handler(|_| false).with_browser_extensions_enabled(false)
            .with_browser_accelerator_keys(false).with_devtools(false).build(&window)?;
        // Disable WebView2's privileged host channels before the first page loads.
        unsafe {
            let core = web.controller().CoreWebView2()?;
            let mut token = 0;
            core.cast::<ICoreWebView2_18>()?
                .add_LaunchingExternalUriScheme(
                    &LaunchingExternalUriSchemeEventHandler::create(Box::new(|_, args| {
                        if let Some(args) = args {
                            args.SetCancel(true)?;
                        }
                        Ok(())
                    })),
                    &mut token,
                )?;
            let close = self.close.clone();
            core.add_WindowCloseRequested(
                &WindowCloseRequestedEventHandler::create(Box::new(move |_, _| {
                    let _ = close.send_event(());
                    Ok(())
                })),
                &mut token,
            )?;
            let settings = core.Settings()?;
            settings.SetAreHostObjectsAllowed(false)?;
            settings.SetIsWebMessageEnabled(false)?;
            settings.SetAreDefaultContextMenusEnabled(false)?;
        }
        web.load_url(&format!("{LOCAL}{ENTRY}#{}", self.key))?;
        self.web = Some(web);
        self.window = Some(window);
        Ok(())
    }
}

fn navigation(key: &str, raw: &str, selected: &mut Option<String>) -> bool {
    let Ok(url) = Url::parse(raw) else {
        return false;
    };
    if url.scheme() != "https" || !url.username().is_empty() || url.password().is_some() {
        return false;
    }
    let origin = url.origin().ascii_serialization();
    if let Some(locked) = selected.as_ref() {
        return &origin == locked;
    }
    if origin == LOCAL {
        return url.path() == ENTRY
            || (key == "crossdesk" && url.path() == "/providers/crossdesk/index.html");
    }
    // Only the embedded Osmium node picker may choose the first remote origin.
    if key != "osmium" {
        return false;
    }
    *selected = Some(origin);
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn provider_windows_keep_navigation_within_the_selected_service() {
        let mut selected = None;
        for bad in [
            "file:///C:/",
            "javascript:void(0)",
            "mailto:test@example.com",
            "https://user@host.test",
            "http://host.test",
        ] {
            assert!(!navigation("osmium", bad, &mut selected));
        }
        let local = format!("{LOCAL}{ENTRY}#osmium");
        assert!(navigation("osmium", &local, &mut selected));
        assert!(!navigation(
            "crossdesk",
            "https://other.test",
            &mut selected
        ));
        assert!(navigation(
            "osmium",
            "https://node.test:9443/login",
            &mut selected
        ));
        assert!(navigation(
            "osmium",
            "https://node.test:9443/control",
            &mut selected
        ));
        for other in ["https://node.test/control", "https://other.test", &local] {
            assert!(!navigation("osmium", other, &mut selected));
        }
    }
}

impl ApplicationHandler<()> for Session {
    fn resumed(&mut self, events: &ActiveEventLoop) {
        if self.window.is_none() {
            if let Err(e) = self.start(events) {
                self.error = Some(format!(
                    "无法打开控制窗口。请确认已安装 Microsoft Edge WebView2 Runtime。\n{e}"
                ));
                events.exit();
            }
        }
    }
    fn user_event(&mut self, events: &ActiveEventLoop, _: ()) {
        events.exit();
    }
    fn window_event(&mut self, events: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        if event == WindowEvent::CloseRequested {
            events.exit();
        }
    }
    fn exiting(&mut self, _: &ActiveEventLoop) {
        self.web.take();
        self.window.take();
    }
}
