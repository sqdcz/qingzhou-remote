//! Embedded CrossDesk browser provider, scoped to its own response policy.
pub(super) const HEADERS: &str = concat!(
    "Content-Security-Policy: default-src 'none'; script-src 'self'; style-src 'self' 'unsafe-inline'; ",
    "connect-src 'self' wss:; worker-src 'self'; media-src 'self' blob:; img-src 'self' data: blob:; ",
    "frame-ancestors 'none'; base-uri 'none'; form-action 'none'\r\n",
    "Permissions-Policy: camera=(), microphone=(), display-capture=()\r\n",
    "Referrer-Policy: no-referrer\r\nX-Content-Type-Options: nosniff\r\n",
);

pub(super) fn asset(path: &str) -> Option<(&'static str, &'static [u8])> {
    const JS: &str = "text/javascript; charset=utf-8";
    macro_rules! resource {
        ($mime:expr, $name:literal) => {
            ($mime, include_bytes!(concat!("../../../web/providers/crossdesk/", $name)))
        };
    }
    Some(match path.strip_prefix("/providers/crossdesk/")? {
        "LICENSE" => resource!("text/plain; charset=utf-8", "LICENSE"),
        "clipboard.js" => resource!(JS, "clipboard.js"),
        "control.js" => resource!(JS, "control.js"),
        "display_resolutions.js" => resource!(JS, "display_resolutions.js"),
        "file_browser.js" => resource!(JS, "file_browser.js"),
        "file_download.js" => resource!(JS, "file_download.js"),
        "file_download_sw.js" => resource!(JS, "file_download_sw.js"),
        "file_manager.css" => resource!("text/css; charset=utf-8", "file_manager.css"),
        "file_manager.js" => resource!(JS, "file_manager.js"),
        "file_transfer.js" => resource!(JS, "file_transfer.js"),
        "icons/crossdesk-180-circle.png" => resource!("image/png", "icons/crossdesk-180-circle.png"),
        "" | "index.html" => resource!("text/html; charset=utf-8", "index.html"),
        "provider.js" => resource!(JS, "provider.js"),
        "session_controls.js" => resource!(JS, "session_controls.js"),
        "styles.css" => resource!("text/css; charset=utf-8", "styles.css"),
        "turn_credentials.js" => resource!(JS, "turn_credentials.js"),
        "web_client.js" => resource!(JS, "web_client.js"),
        "NOTICE.md" => resource!("text/plain; charset=utf-8", "NOTICE.md"),
        "COPYING" => resource!("text/plain; charset=utf-8", "COPYING"),
        _ => return None,
    })
}
