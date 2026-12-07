use std::{
    borrow::Cow,
    collections::VecDeque,
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};

use axum::{
    Json, Router,
    extract::{Request, State},
    http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode, Uri, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::get,
};
use serde::Serialize;
use serde_json::{Value, json};
use tokio::{net::TcpListener, sync::Mutex};

mod client_data;
pub mod service;

use service::{Runtime, Snapshot};

const VERSION_COOKIE: &str = "abcnext_version";
const VERSION_HEADER: HeaderName = HeaderName::from_static("x-osuna-version");
const POLICY: &str = concat!(
    "<?xml version=\"1.0\"?><cross-domain-policy><allow-access-from domain=\"*\" />",
    "<allow-http-request-headers-from domain=\"*\" headers=\"X-Lushvae-Session,Content-Type\" />",
    "</cross-domain-policy>"
);

pub struct ServeOptions {
    pub runtime: PathBuf,
    pub source_url: String,
    pub host: String,
    pub port: u16,
    pub interval: Duration,
    pub seed_swf: Option<PathBuf>,
    pub offline: bool,
    pub verbose: bool,
}

pub struct AppState {
    pub runtime: Arc<Runtime>,
    pub(crate) diagnostics: client_data::Diagnostics,
    verbose: bool,
    http_errors: Mutex<HttpErrors>,
}

pub fn serve(options: ServeOptions, extension: Router<Arc<AppState>>) -> Result<(), String> {
    if options.interval < Duration::from_secs(1) {
        return Err("--interval must be at least 1 second".into());
    }
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|error| error.to_string())?
        .block_on(serve_async(options, extension))
}

async fn serve_async(
    options: ServeOptions,
    extension: Router<Arc<AppState>>,
) -> Result<(), String> {
    let runtime = Arc::new(Runtime::new(options.runtime, options.source_url)?);
    let state = Arc::new(AppState {
        runtime: runtime.clone(),
        diagnostics: client_data::Diagnostics::default(),
        verbose: options.verbose,
        http_errors: Mutex::new(HttpErrors::default()),
    });
    let listener = TcpListener::bind((options.host.as_str(), options.port))
        .await
        .map_err(|error| format!("Could not bind {}:{}: {error}", options.host, options.port))?;
    let address = listener.local_addr().map_err(|error| error.to_string())?;
    let mode = if options.offline {
        "offline".into()
    } else {
        format!("cada {} s", options.interval.as_secs_f64())
    };
    eprintln!("ABC NEXT   | http://{address} | {mode} | Ctrl+C para detener");
    if let Some(snapshot) = runtime.current().await {
        eprintln!(
            "RECUPERADO | {} keys | v{}",
            snapshot.keys.len(),
            &snapshot.version()[..12]
        );
    }
    let updater = tokio::spawn(async move {
        if let Some(seed) = options.seed_swf {
            runtime.seed(seed).await;
        }
        if options.offline {
            return;
        }
        loop {
            runtime.update(None).await;
            tokio::time::sleep(options.interval).await;
        }
    });
    let application = routes()
        .merge(extension)
        .fallback(|| async { (StatusCode::NOT_FOUND, "404: Not Found") })
        .layer(middleware::from_fn_with_state(
            state.clone(),
            request_diagnostics,
        ))
        .with_state(state);
    let result = axum::serve(listener, application)
        .with_graceful_shutdown(shutdown())
        .await;
    updater.abort();
    result.map_err(|error| error.to_string())
}

fn routes() -> Router<Arc<AppState>> {
    let mut router = Router::new()
        .route("/health", get(health))
        .route("/sonar-bindings", get(local_log_bindings))
        .route("/bundle", get(bundle))
        .route("/crossdomain.xml", get(policy));
    for path in [
        "/get_keys",
        "/api/get-data",
        "/api/tfm_keys",
        "/loader/projector/read/get_keys",
    ] {
        router = router.route(path, get(keys).post(keys));
    }
    for path in [
        "/game.swf",
        "/transformice",
        "/loader/projector/read/transformice",
    ] {
        router = router.route(path, get(game).post(game));
    }
    client_data::routes(router)
}

async fn shutdown() {
    #[cfg(unix)]
    if let Ok(mut terminate) =
        tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
    {
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {},
            _ = terminate.recv() => {},
        }
        return;
    }
    let _ = tokio::signal::ctrl_c().await;
}

async fn health(State(state): State<Arc<AppState>>) -> Response {
    json_response(state.runtime.health().await)
}

pub async fn selected_snapshot(
    state: &AppState,
    headers: &HeaderMap,
    uri: &Uri,
) -> Result<Arc<Snapshot>, Response> {
    let version = query_param(uri, "version")
        .filter(|value| !value.is_empty())
        .or_else(|| version_cookie(headers).map(Cow::Borrowed));
    let current = state.runtime.current().await;
    if let Some(version) = version.filter(|value| !value.is_empty()) {
        if let Some(current) = current.filter(|snapshot| snapshot.version() == version) {
            return Ok(current);
        }
        return state
            .runtime
            .snapshot(&version)
            .await
            .map_err(|_| (StatusCode::NOT_FOUND, "Unknown or invalid snapshot").into_response());
    }
    current.ok_or_else(|| {
        (
            StatusCode::SERVICE_UNAVAILABLE,
            "Preparing current SWF and keys; see /health",
        )
            .into_response()
    })
}

pub fn pinned(mut response: Response, snapshot: &Snapshot) -> Response {
    let headers = response.headers_mut();
    if let Ok(version) = HeaderValue::from_str(snapshot.version()) {
        headers.insert(VERSION_HEADER, version);
    }
    if let Ok(cookie) = HeaderValue::from_str(&format!(
        "{VERSION_COOKIE}={}; HttpOnly; Path=/",
        snapshot.version()
    )) {
        headers.append(header::SET_COOKIE, cookie);
    }
    no_store(response)
}

pub(crate) fn no_store(mut response: Response) -> Response {
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

pub fn json_response(value: impl Serialize) -> Response {
    let mut response = Json(value).into_response();
    if response.status().is_success() {
        response.headers_mut().insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/json; charset=utf-8"),
        );
    }
    response
}

pub(crate) fn query_param<'a>(uri: &'a Uri, name: &str) -> Option<Cow<'a, str>> {
    form_urlencoded::parse(uri.query()?.as_bytes())
        .find_map(|(key, value)| (key == name).then_some(value))
}

fn version_cookie(headers: &HeaderMap) -> Option<&str> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(';'))
        .filter_map(|item| item.trim().split_once('='))
        .find_map(|(name, value)| (name == VERSION_COOKIE).then_some(value.trim_matches('"')))
}

async fn keys(State(state): State<Arc<AppState>>, request: Request) -> Result<Response, Response> {
    let snapshot = if query_param(request.uri(), "version").is_some() {
        selected_snapshot(&state, request.headers(), request.uri()).await?
    } else {
        state.runtime.current().await.ok_or_else(|| {
            (
                StatusCode::SERVICE_UNAVAILABLE,
                "Preparing keys; see /health",
            )
                .into_response()
        })?
    };
    let body = if request.uri().path() == "/api/tfm_keys" {
        json_response(&snapshot.keys)
    } else {
        json_response(json!({"keys": snapshot.keys}))
    };
    Ok(pinned(body, &snapshot))
}

async fn game(State(state): State<Arc<AppState>>, request: Request) -> Result<Response, Response> {
    let snapshot = selected_snapshot(&state, request.headers(), request.uri()).await?;
    let body = (
        [(header::CONTENT_TYPE, "application/x-shockwave-flash")],
        snapshot.game.clone(),
    )
        .into_response();
    Ok(pinned(body, &snapshot))
}

async fn bundle(
    State(state): State<Arc<AppState>>,
    request: Request,
) -> Result<Response, Response> {
    let snapshot = selected_snapshot(&state, request.headers(), request.uri()).await?;
    let version = snapshot.version();
    let body = json_response(json!({
        "keys": snapshot.keys,
        "version": version,
        "game_url": format!("/game.swf?version={version}"),
        "manifest": snapshot.manifest,
        "validation": snapshot.manifest["validation"],
    }));
    Ok(pinned(body, &snapshot))
}

async fn local_log_bindings(
    State(state): State<Arc<AppState>>,
    request: Request,
) -> Result<Response, Response> {
    if query_param(request.uri(), "ui").as_deref() != Some("local") {
        return Err((
            StatusCode::BAD_REQUEST,
            "Only local input log bindings are supported",
        )
            .into_response());
    }
    let snapshot = selected_snapshot(&state, request.headers(), request.uri()).await?;
    let native = |name: &str| {
        let item = snapshot
            .keys
            .get(name)
            .and_then(Value::as_str)
            .filter(|item| !item.is_empty())
            .ok_or_else(|| {
                (
                    StatusCode::SERVICE_UNAVAILABLE,
                    format!("Native log window binding unavailable: {name}"),
                )
                    .into_response()
            })?;
        let result = if item.bytes().all(|byte| (b'1'..=b'8').contains(&byte)) {
            item.bytes().map(|byte| char::from(byte - b'0')).collect()
        } else {
            item.to_owned()
        };
        Ok(result)
    };
    let value = json_response(json!({
        "class_name": native("log_window_class_name")?,
        "open": native("log_window_append")?,
        "registry": native("log_window_registry")?,
        "local_input_only": true,
        "revision": 1,
        "version": snapshot.version(),
        "swf_sha256": snapshot.manifest["game_sha256"],
    }));
    Ok(pinned(value, &snapshot))
}

async fn policy() -> impl IntoResponse {
    (
        [(header::CONTENT_TYPE, "application/xml; charset=utf-8")],
        POLICY,
    )
}

async fn request_diagnostics(
    State(state): State<Arc<AppState>>,
    request: Request,
    next: Next,
) -> Response {
    let method = request.method().clone();
    let path = request.uri().path().to_owned();
    let response = next.run(request).await;
    let status = response.status();
    if status.is_client_error() || status.is_server_error() {
        if state.verbose {
            eprintln!("HTTP       | {method} {path} | {}", status.as_u16());
        } else {
            state.http_errors.lock().await.record(method, path, status);
        }
    }
    response
}

#[derive(Default)]
struct HttpErrors {
    recent: VecDeque<HttpError>,
}

struct HttpError {
    method: Method,
    path: String,
    status: StatusCode,
    first: Instant,
    repetitions: usize,
}

impl HttpErrors {
    fn record(&mut self, method: Method, path: String, status: StatusCode) {
        let previous = self
            .recent
            .iter()
            .position(|error| {
                error.method == method && error.path == path && error.status == status
            })
            .and_then(|index| self.recent.remove(index));
        let now = Instant::now();
        let repetitions = if let Some(mut error) = previous {
            if now.duration_since(error.first) < Duration::from_secs(60) {
                error.repetitions += 1;
                self.recent.push_back(error);
                return;
            }
            error.repetitions
        } else {
            0
        };
        if repetitions == 0 {
            eprintln!("HTTP       | {method} {path} | {}", status.as_u16());
        } else {
            eprintln!(
                "HTTP       | {method} {path} | {} | {repetitions} repeticiones omitidas",
                status.as_u16()
            );
        }
        self.recent.push_back(HttpError {
            method,
            path,
            status,
            first: now,
            repetitions: 0,
        });
        if self.recent.len() > 128 {
            self.recent.pop_front();
        }
    }
}
