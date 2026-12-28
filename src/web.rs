//! The built UI: embedded in the binary at build time, or read from a
//! folder on disk when `ASTER_WEB_DIR` names one.

use std::borrow::Cow;
use std::path::{Component, Path, PathBuf};
use std::sync::OnceLock;

use axum::http::{Uri, header};
use axum::response::{IntoResponse, Response};

/// The built UI, `web/dist` (see build.rs).
#[derive(rust_embed::RustEmbed)]
#[folder = "$ASTER_WEB_DIST"]
struct Embedded;

/// Shown when the binary was built before the UI.
fn placeholder() -> String {
    let app = crate::APP;
    format!(
        "<!doctype html><meta charset=utf-8><title>{app}</title>\
<p style=\"font-family:system-ui;margin:3em\">{app}: the UI isn't built. Run <code>sh start.sh</code>.</p>"
    )
}

/// The UI's folder when `ASTER_WEB_DIR` names one that has an
/// `index.html`, read once. `start.sh` sets it after a UI-only rebuild: the
/// new UI is served from `web/dist` on disk, so a UI change doesn't re-embed
/// the UI and recompile the binary (about ten seconds). Unset, the embedded
/// copy is served, as a shipped binary does.
fn web_dir() -> Option<&'static Path> {
    static DIR: OnceLock<Option<PathBuf>> = OnceLock::new();
    DIR.get_or_init(|| {
        let dir = PathBuf::from(std::env::var_os("ASTER_WEB_DIR")?);
        dir.join("index.html").is_file().then_some(dir)
    })
    .as_deref()
}

/// A file of the UI; any other path is the app itself (index.html), which
/// does its own routing.
pub async fn serve(uri: Uri, headers: axum::http::HeaderMap) -> Response {
    let path = uri.path().trim_start_matches('/');
    let path = if path.is_empty() { "index.html" } else { path };
    if web_dir().is_none()
        && matches!(path.rsplit_once('.'), Some((_, "js" | "mjs" | "css")))
        && let Some(asset) = Embedded::get(&format!("{path}.gz"))
    {
        let gzip = headers
            .get(header::ACCEPT_ENCODING)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v.split(',').any(|s| s.trim().eq_ignore_ascii_case("gzip")));
        let bytes = if gzip {
            asset.data
        } else {
            use std::io::Read;
            let mut decoded = Vec::new();
            if flate2::read::GzDecoder::new(asset.data.as_ref())
                .read_to_end(&mut decoded)
                .is_err()
            {
                return axum::http::StatusCode::INTERNAL_SERVER_ERROR.into_response();
            }
            Cow::Owned(decoded)
        };
        let mut result = (
            [
                (
                    header::CONTENT_TYPE,
                    mime_guess::from_path(path)
                        .first_or_octet_stream()
                        .to_string(),
                ),
                (header::CACHE_CONTROL, cache_control(path).to_string()),
                (header::VARY, "Accept-Encoding".to_owned()),
            ],
            bytes,
        )
            .into_response();
        if gzip {
            result.headers_mut().insert(
                header::CONTENT_ENCODING,
                header::HeaderValue::from_static("gzip"),
            );
        }
        return result;
    }
    if let Some(bytes) = file(path).await {
        let mime = mime_guess::from_path(path).first_or_octet_stream();
        return (
            [
                (header::CONTENT_TYPE, mime.as_ref().to_string()),
                (header::CACHE_CONTROL, cache_control(path).to_string()),
            ],
            bytes,
        )
            .into_response();
    }
    match file("index.html").await {
        Some(index) => (
            [
                (header::CONTENT_TYPE, "text/html; charset=utf-8"),
                (header::CACHE_CONTROL, "no-cache"),
            ],
            index,
        )
            .into_response(),
        None => (
            [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
            placeholder(),
        )
            .into_response(),
    }
}

async fn file(path: &str) -> Option<Cow<'static, [u8]>> {
    match web_dir() {
        Some(root) => {
            let file = under(root, path)?;
            let meta = tokio::fs::metadata(&file).await.ok()?;
            if !meta.is_file() {
                return None;
            }
            tokio::fs::read(&file).await.ok().map(Cow::Owned)
        }
        None => Embedded::get(path).map(|f| f.data),
    }
}

/// How long a browser may keep a UI file: Vite names built assets by their
/// hash (a new build gives a new name), while everything else may change.
fn cache_control(path: &str) -> &'static str {
    if path.starts_with("assets/") {
        "public, max-age=31536000, immutable"
    } else {
        "no-cache"
    }
}

/// `path` under `root`, if it is a plain relative path: no `..`, no absolute
/// path, nothing odd (the request path is attacker-adjacent even though only
/// this computer may reach the server).
fn under(root: &Path, path: &str) -> Option<PathBuf> {
    let mut file = root.to_path_buf();
    for part in Path::new(path).components() {
        match part {
            Component::Normal(name) => file.push(name),
            _ => return None,
        }
    }
    Some(file)
}
