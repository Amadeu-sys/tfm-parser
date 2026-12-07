use std::{
    borrow::Cow,
    collections::VecDeque,
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    path::Path,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use axum::{
    Router,
    body::to_bytes,
    extract::{Request, State},
    http::{StatusCode, header},
    response::{IntoResponse, Response},
    routing::get,
};
use base64::{Engine, engine::general_purpose::STANDARD};
use flate2::{Compression, write::ZlibEncoder};
use serde_json::{Value, json};

use crate::server::{AppState, json_response, no_store, query_param};

const RESOURCE_LIMIT: usize = 8 * 1024 * 1024;
const DIAGNOSTIC_LIMIT: usize = 65536;
const DIAGNOSTIC_TEXT_LIMIT: usize = 16384;
const DIAGNOSTIC_LOG_LIMIT: u64 = 1024 * 1024;
const DIAGNOSTIC_CACHE_LIMIT: usize = 128;

pub(crate) fn routes(mut router: Router<Arc<AppState>>) -> Router<Arc<AppState>> {
    for path in [
        "/diagnostics",
        "/api/log",
        "/api/console",
        "/loader/projector/write/log",
    ] {
        router = router.route(path, get(diagnostics).post(diagnostics));
    }
    for path in ["/mapstorage", "/loader/projector/read/mapstorage"] {
        router = router.route(path, get(maps).post(maps));
    }
    for path in ["/data", "/loader/projector/read/data"] {
        router = router.route(path, get(data).post(data));
    }
    router
}

async fn maps(State(state): State<Arc<AppState>>) -> Response {
    let directory = state.runtime.directory().to_owned();
    match tokio::task::spawn_blocking(move || maps_payload(&directory)).await {
        Ok(Ok(body)) => no_store(([(header::CONTENT_TYPE, "text/plain")], body).into_response()),
        failure => {
            log_resource_error("MAPAS", failure);
            (
                StatusCode::SERVICE_UNAVAILABLE,
                "Invalid local maps resource",
            )
                .into_response()
        }
    }
}

async fn data(State(state): State<Arc<AppState>>, request: Request) -> Response {
    let soft = query_param(request.uri(), "soft").is_some();
    let config = query_param(request.uri(), "config").is_some();
    if soft && config {
        return (StatusCode::BAD_REQUEST, "Choose config or soft").into_response();
    }
    let name = if soft { "soft" } else { "config" };
    let directory = state.runtime.directory().to_owned();
    match tokio::task::spawn_blocking(move || json_payload(&directory, name)).await {
        Ok(Ok(value)) => no_store(json_response(value)),
        failure => {
            log_resource_error("DATOS", failure);
            (
                StatusCode::SERVICE_UNAVAILABLE,
                format!("Invalid local {name} resource"),
            )
                .into_response()
        }
    }
}

async fn diagnostics(State(state): State<Arc<AppState>>, request: Request) -> Response {
    let uri = request.uri();
    let query = query_param(uri, "message")
        .filter(|value| !value.is_empty())
        .or_else(|| query_param(uri, "msg").filter(|value| !value.is_empty()))
        .or_else(|| query_param(uri, "log"));
    let message = if let Some(query) = query {
        trim_message(&query)
    } else {
        let form = request
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .is_some_and(|value| {
                value.split(';').next().is_some_and(|mime| {
                    mime.trim()
                        .eq_ignore_ascii_case("application/x-www-form-urlencoded")
                })
            });
        let Ok(body) = to_bytes(request.into_body(), DIAGNOSTIC_LIMIT).await else {
            return (
                StatusCode::PAYLOAD_TOO_LARGE,
                "Request body exceeds 65536 bytes",
            )
                .into_response();
        };
        let text = String::from_utf8_lossy(&body);
        if form {
            let fields: Vec<_> = form_urlencoded::parse(text.as_bytes())
                .filter(|(_, value)| !value.is_empty())
                .collect();
            let value = ["message", "msg", "log"].into_iter().find_map(|name| {
                fields
                    .iter()
                    .find(|(key, _)| key == name)
                    .map(|(_, value)| value.as_ref())
            });
            trim_message(value.unwrap_or_default())
        } else {
            trim_message(&text)
        }
    };
    if !message.is_empty() {
        let logged = tokio::task::spawn_blocking(move || {
            state.diagnostics.record(state.runtime.directory(), message)
        })
        .await;
        if !matches!(logged, Ok(Ok(()))) {
            log_resource_error("CLIENTE", logged);
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                "Could not save client diagnostics",
            )
                .into_response();
        }
    }
    no_store(json_response(json!({"ok": true})))
}

#[derive(Default)]
pub(crate) struct Diagnostics {
    recent: Mutex<VecDeque<(String, Instant)>>,
}

impl Diagnostics {
    fn record(&self, directory: &Path, message: String) -> io::Result<()> {
        let mut recent = self
            .recent
            .lock()
            .map_err(|_| io::Error::other("Diagnostics lock unavailable"))?;
        let previous = recent.iter().position(|(text, _)| text == &message);
        let now = Instant::now();
        if previous
            .is_some_and(|index| now.duration_since(recent[index].1) < Duration::from_secs(60))
        {
            return Ok(());
        }
        let target = directory.join("client.log");
        if target
            .metadata()
            .is_ok_and(|metadata| metadata.len() >= DIAGNOSTIC_LOG_LIMIT)
        {
            fs::rename(&target, directory.join("client.previous.log"))?;
        }
        let mut file = OpenOptions::new().create(true).append(true).open(target)?;
        writeln!(file, "{message}")?;
        if let Some(index) = previous {
            recent.remove(index);
        }
        recent.push_back((message, now));
        if recent.len() > DIAGNOSTIC_CACHE_LIMIT {
            recent.pop_front();
        }
        Ok(())
    }
}

fn trim_message(message: &str) -> String {
    message
        .chars()
        .take(DIAGNOSTIC_TEXT_LIMIT)
        .filter(|&c| c != '\0')
        .collect()
}

fn maps_payload(directory: &Path) -> io::Result<String> {
    let raw = bounded_resource(&directory.join("maps.txt"), b"")?;
    std::str::from_utf8(&raw).map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(&raw)?;
    Ok(STANDARD.encode(encoder.finish()?))
}

fn json_payload(directory: &Path, name: &str) -> io::Result<Value> {
    let raw = bounded_resource(&directory.join(format!("{name}.json")), b"{}")?;
    let decoded = decode_json_text(&raw)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "Invalid JSON encoding"))?;
    let value: Value = serde_json::from_str(&decoded)?;
    if !value.is_object() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("{name}.json must contain a JSON object"),
        ));
    }
    Ok(value)
}

fn decode_json_text(raw: &[u8]) -> Option<Cow<'_, str>> {
    let (width, little, data) = match raw {
        [0, 0, 0xfe, 0xff, data @ ..] => (4, false, data),
        [0xff, 0xfe, 0, 0, data @ ..] => (4, true, data),
        [0xfe, 0xff, data @ ..] => (2, false, data),
        [0xff, 0xfe, data @ ..] => (2, true, data),
        [0xef, 0xbb, 0xbf, data @ ..] => return std::str::from_utf8(data).ok().map(Cow::Borrowed),
        [0, 0, ..] => (4, false, raw),
        [0, _, ..] => (2, false, raw),
        [_, 0, 0, 0, ..] => (4, true, raw),
        [_, 0, ..] => (2, true, raw),
        _ => return std::str::from_utf8(raw).ok().map(Cow::Borrowed),
    };
    if width == 2 {
        let (words, rest) = data.as_chunks::<2>();
        if !rest.is_empty() {
            return None;
        }
        let read = if little {
            u16::from_le_bytes
        } else {
            u16::from_be_bytes
        };
        let words: Vec<_> = words.iter().copied().map(read).collect();
        return String::from_utf16(&words).ok().map(Cow::Owned);
    }
    let (words, rest) = data.as_chunks::<4>();
    if !rest.is_empty() {
        return None;
    }
    let read = if little {
        u32::from_le_bytes
    } else {
        u32::from_be_bytes
    };
    words
        .iter()
        .copied()
        .map(read)
        .map(char::from_u32)
        .collect::<Option<String>>()
        .map(Cow::Owned)
}

fn bounded_resource(path: &Path, default: &[u8]) -> io::Result<Vec<u8>> {
    if !path.is_file() {
        return Ok(default.to_vec());
    }
    let mut raw = Vec::new();
    File::open(path)?
        .take(RESOURCE_LIMIT as u64 + 1)
        .read_to_end(&mut raw)?;
    if raw.len() > RESOURCE_LIMIT {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Resource exceeds 8 MiB limit",
        ));
    }
    Ok(raw)
}

fn log_resource_error<T>(resource: &str, failure: Result<io::Result<T>, tokio::task::JoinError>) {
    match failure {
        Ok(Ok(_)) => {}
        Ok(Err(error)) => eprintln!("{resource:<10} | {error}"),
        Err(error) => eprintln!("{resource:<10} | {error}"),
    }
}
