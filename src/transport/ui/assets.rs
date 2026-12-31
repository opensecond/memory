//! Static files of the Studio, compiled into the binary and served from `/assets/*`.
//!
//! Every file ships inside the executable, so the UI needs no Node, CDN, or file system at
//! runtime. Responses carry an `ETag` and are revalidated on every load, which keeps a browser
//! tab in step with the installed binary.

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::OnceLock;

use axum::extract::Path;
use axum::http::{HeaderMap, HeaderName, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};

const INDEX_HTML: &str = include_str!("index.html");

const HTML: &str = "text/html; charset=utf-8";
const CSS: &str = "text/css; charset=utf-8";
const JS: &str = "text/javascript; charset=utf-8";
const SVG: &str = "image/svg+xml";
const TEXT: &str = "text/plain; charset=utf-8";
const WOFF2: &str = "font/woff2";

/// The page may only talk to its own origin, and nothing else may frame it.
const CONTENT_SECURITY_POLICY: &str = "default-src 'none'; script-src 'self'; style-src 'self'; \
     font-src 'self'; img-src 'self' data:; connect-src 'self'; base-uri 'none'; \
     form-action 'none'; frame-ancestors 'none'";

#[derive(Debug)]
struct Asset {
    path: &'static str,
    mime: &'static str,
    body: &'static [u8],
}

macro_rules! assets {
    ($($mime:ident $path:literal),+ $(,)?) => {
        &[$(Asset { path: $path, mime: $mime, body: include_bytes!($path) }),+]
    };
}

const ASSETS: &[Asset] = assets![
    SVG "icon.svg",
    CSS "css/fonts.css",
    CSS "css/standalone.css",
    CSS "css/styles.css",
    WOFF2 "fonts/Geist.woff2",
    WOFF2 "fonts/GeistMono.woff2",
    TEXT "fonts/OFL.txt",
    JS "vendor/preact-htm.js",
    TEXT "vendor/LICENSES.txt",
    JS "js/theme.js",
    JS "js/main.js",
    JS "js/client/index.js",
    JS "js/client/store.js",
    JS "js/client/transport.js",
    JS "js/client/lib/digest.js",
    JS "js/client/lib/hues.js",
    JS "js/client/lib/index.js",
    JS "js/client/lib/markdown.js",
    JS "js/client/lib/split.js",
    JS "js/client/lib/time.js",
    JS "js/client/lib/titles.js",
    JS "js/client/lib/words.js",
    JS "js/client/map/chart.js",
    JS "js/client/map/contours.js",
    JS "js/client/map/index.js",
    JS "js/client/map/layout.js",
    JS "js/client/map/names.js",
    JS "js/client/map/scene.js",
    JS "js/ui/context.js",
    JS "js/ui/enterprise_widgets.js",
    JS "js/ui/index.js",
    JS "js/ui/launcher.js",
    JS "js/ui/widgets.js",
    JS "js/ui/components/answers.js",
    JS "js/ui/components/bits.js",
    JS "js/ui/components/card.js",
    JS "js/ui/components/composer.js",
    JS "js/ui/components/map.js",
    JS "js/ui/components/models.js",
    JS "js/ui/components/palette.js",
    JS "js/ui/components/pictures.js",
    JS "js/ui/components/prose.js",
    JS "js/ui/components/reader.js",
    JS "js/ui/components/shell.js",
    JS "js/ui/components/spaces.js",
    JS "js/ui/pages/atlas.js",
    JS "js/ui/pages/gate.js",
    JS "js/ui/pages/memories.js",
    JS "js/ui/pages/room.js",
    JS "js/ui/pages/start.js",
];

/// Serves the Studio page (`GET /`).
pub(super) async fn index_handler(headers: HeaderMap) -> Response {
    let mut resp = serve(&headers, etag("index.html"), HTML, INDEX_HTML.as_bytes());
    let extra = resp.headers_mut();
    extra.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(CONTENT_SECURITY_POLICY),
    );
    extra.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    resp
}

/// Serves one embedded file (`GET /assets/{path}`).
pub(super) async fn asset_handler(Path(path): Path<String>, headers: HeaderMap) -> Response {
    match ASSETS.iter().find(|a| a.path == path) {
        Some(asset) => serve(&headers, etag(asset.path), asset.mime, asset.body),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

fn serve(headers: &HeaderMap, etag: &str, mime: &'static str, body: &'static [u8]) -> Response {
    let common: [(HeaderName, &str); 3] = [
        (header::ETAG, etag),
        (header::CACHE_CONTROL, "no-cache"),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
    ];
    let unchanged = headers
        .get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|known| known.split(',').any(|tag| tag.trim() == etag));
    if unchanged {
        (StatusCode::NOT_MODIFIED, common).into_response()
    } else {
        (common, [(header::CONTENT_TYPE, mime)], body).into_response()
    }
}

/// Content fingerprint of an embedded file, computed once per process.
fn etag(path: &str) -> &'static str {
    static TAGS: OnceLock<HashMap<&'static str, String>> = OnceLock::new();
    let tags = TAGS.get_or_init(|| {
        ASSETS
            .iter()
            .map(|a| (a.path, a.body))
            .chain([("index.html", INDEX_HTML.as_bytes())])
            .map(|(name, body)| {
                let mut hasher = DefaultHasher::new();
                body.hash(&mut hasher);
                (name, format!("\"{:016x}\"", hasher.finish()))
            })
            .collect()
    });
    tags.get(path).map_or("\"\"", String::as_str)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(path: &str) -> &'static str {
        let asset = ASSETS.iter().find(|a| a.path == path).unwrap();
        std::str::from_utf8(asset.body).unwrap()
    }

    /// Resolves an import specifier such as `../lib/time.js` against the importing file.
    fn resolve(from: &str, specifier: &str) -> String {
        let mut parts: Vec<&str> = from.split('/').collect();
        parts.pop();
        for step in specifier.split('/') {
            match step {
                "." => {}
                ".." => {
                    parts.pop();
                }
                name => parts.push(name),
            }
        }
        parts.join("/")
    }

    #[test]
    fn every_reference_in_the_page_is_embedded() {
        let mut seen = 0;
        for chunk in INDEX_HTML.split("/assets/").skip(1) {
            let path = chunk.split(['"', '\'']).next().unwrap();
            assert!(ASSETS.iter().any(|a| a.path == path), "missing {path}");
            seen += 1;
        }
        assert!(seen > 3);
    }

    #[test]
    fn every_script_import_and_style_url_is_embedded() {
        for asset in ASSETS.iter().filter(|a| a.path.starts_with("js/")) {
            let source = text(asset.path);
            for chunk in source.split(" from '").skip(1) {
                let specifier = chunk.split('\'').next().unwrap();
                let path = resolve(asset.path, specifier);
                assert!(
                    ASSETS.iter().any(|a| a.path == path),
                    "{} imports {specifier}, which is not embedded",
                    asset.path
                );
            }
        }
        for asset in ASSETS.iter().filter(|a| a.mime == CSS) {
            for chunk in text(asset.path).split("url(/assets/").skip(1) {
                let path = chunk.split(')').next().unwrap();
                assert!(ASSETS.iter().any(|a| a.path == path), "missing {path}");
            }
        }
    }

    #[test]
    fn nothing_is_loaded_from_another_host() {
        for asset in ASSETS.iter().filter(|a| a.mime == CSS || a.mime == JS) {
            let source = text(asset.path);
            assert!(!source.contains("url(http"), "{}", asset.path);
            assert!(!source.contains(" from 'http"), "{}", asset.path);
        }
        assert!(!INDEX_HTML.contains("src=\"http"));
        assert!(!INDEX_HTML.contains("href=\"http"));
    }
}
