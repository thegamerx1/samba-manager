//! The SvelteKit build, embedded in the binary.

use axum::body::Body;
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use rust_embed::RustEmbed;

#[derive(RustEmbed)]
#[folder = "../frontend/build"]
#[allow_missing = true]
struct Assets;

pub fn serve(path: &str) -> Response {
    let path = path.trim_start_matches('/');
    let (file, name) = match Assets::get(path).filter(|_| !path.is_empty()) {
        Some(f) => (f, path),
        // Single-page app: unknown paths get the shell, the client router takes over.
        None => match Assets::get("200.html") {
            Some(f) => (f, "200.html"),
            None => {
                return (
                    StatusCode::NOT_FOUND,
                    "web UI not built: run `pnpm build` in frontend/ and rebuild the backend",
                )
                    .into_response();
            }
        },
    };
    let mime = mime_guess::from_path(name).first_or_octet_stream();
    let cache = if name.starts_with("_app/immutable/") {
        "public, max-age=31536000, immutable"
    } else {
        "no-cache"
    };
    let mut res = Response::new(Body::from(file.data.into_owned()));
    let h = res.headers_mut();
    h.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_str(mime.as_ref()).unwrap(),
    );
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static(cache));
    res
}
