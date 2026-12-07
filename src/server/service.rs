use std::{
    borrow::Cow,
    collections::BTreeSet,
    fmt::Display,
    fs::{self, File},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

use axum::body::Bytes;
use reqwest::{Client, StatusCode, header};
use serde::Serialize;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use tokio::sync::{Mutex, RwLock};

use crate::{Swf, keys, unpack};

pub const SOURCE: &str = "https://www.transformice.com/Transformice.swf";
pub const REVISION: &str = env!("TFM_PARSER_EXTRACTION_REVISION");
const SWF_LIMIT: usize = 32 * 1024 * 1024;
const REQUIRED: &[&str] = &[
    "bypass_code",
    "socket_class_name",
    "main_socket_instance",
    "player",
    "player_list",
];

pub struct Snapshot {
    pub manifest: Value,
    pub game: Bytes,
    pub keys: Map<String, Value>,
    version: String,
}

impl Snapshot {
    pub fn version(&self) -> &str {
        &self.version
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
struct Validators {
    #[serde(skip_serializing_if = "Option::is_none")]
    etag: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    last_modified: Option<String>,
}

impl Validators {
    fn from_pointer(value: &Value) -> Self {
        Self {
            etag: value["etag"]
                .as_str()
                .filter(|value| !value.is_empty())
                .map(str::to_owned),
            last_modified: value["last_modified"]
                .as_str()
                .filter(|value| !value.is_empty())
                .map(str::to_owned),
        }
    }

    fn from_headers(headers: &header::HeaderMap) -> Self {
        let value = |name| {
            headers
                .get(name)
                .and_then(|value| value.to_str().ok())
                .filter(|value| !value.is_empty())
                .map(str::to_owned)
        };
        Self {
            etag: value(header::ETAG),
            last_modified: value(header::LAST_MODIFIED),
        }
    }
}

#[derive(Default)]
struct RuntimeState {
    current: Option<Arc<Snapshot>>,
    validators: Validators,
    updating: bool,
    error: Option<String>,
    last_check: Option<Value>,
    last_failure: Option<Value>,
    last_error_log: Option<(String, Instant)>,
}

pub struct Runtime {
    directory: PathBuf,
    source: String,
    client: Client,
    state: RwLock<RuntimeState>,
    update_lock: Mutex<()>,
}

impl Runtime {
    pub fn new(directory: PathBuf, source: String) -> Result<Self, String> {
        fs::create_dir_all(&directory).map_err(text)?;
        let directory = directory.canonicalize().map_err(text)?;
        let mut state = RuntimeState::default();
        if let Ok(pointer) = read_json(&directory.join("current.json"))
            && let Some(version) = pointer["version"].as_str()
            && let Ok(snapshot) = read_snapshot(&directory, version)
            && snapshot.manifest["revision"] == REVISION
            && snapshot.manifest["source"] == source
        {
            state.current = Some(Arc::new(snapshot));
            state.validators = Validators::from_pointer(&pointer["http"]);
        }
        state.last_failure = read_json(&directory.join("last-failure.json"))
            .ok()
            .filter(Value::is_object);
        let client = Client::builder()
            .timeout(Duration::from_secs(45))
            .user_agent("ABCNext/1")
            .build()
            .map_err(text)?;
        Ok(Self {
            directory,
            source,
            client,
            state: RwLock::new(state),
            update_lock: Mutex::new(()),
        })
    }

    pub fn directory(&self) -> &Path {
        &self.directory
    }

    pub async fn current(&self) -> Option<Arc<Snapshot>> {
        self.state.read().await.current.clone()
    }

    pub async fn snapshot(&self, version: &str) -> Result<Arc<Snapshot>, String> {
        let directory = self.directory.clone();
        let version = version.to_owned();
        tokio::task::spawn_blocking(move || read_snapshot(&directory, &version).map(Arc::new))
            .await
            .map_err(text)?
    }

    pub async fn health(&self) -> Value {
        let state = self.state.read().await;
        let current = state.current.as_deref();
        let manifest = current.map(|snapshot| &snapshot.manifest);
        let conditional_requests = if state.validators.etag.is_some() {
            Some("etag")
        } else if state.validators.last_modified.is_some() {
            Some("last_modified")
        } else {
            None
        };
        json!({
            "ready": current.is_some(),
            "updating": state.updating,
            "version": current.map(Snapshot::version),
            "keys": current.map_or(0, |snapshot| snapshot.keys.len()),
            "last_error": state.error,
            "last_check": state.last_check,
            "validation": manifest.and_then(|value| value.get("validation")),
            "coverage": manifest.and_then(|value| value.get("coverage")),
            "last_failure": state.last_failure,
            "conditional_requests": conditional_requests,
        })
    }

    pub async fn seed(self: &Arc<Self>, path: PathBuf) {
        let loaded = tokio::task::spawn_blocking(move || read_swf_file(&path))
            .await
            .map_err(text)
            .and_then(|result| result.map_err(text));
        match loaded {
            Ok(raw) => self.update(Some(raw)).await,
            Err(error) => {
                let message = format!("Cannot read seed SWF: {error}");
                eprintln!("ARCHIVO    | {message}");
                self.state.write().await.error = Some(message);
            }
        }
    }

    pub async fn update(self: &Arc<Self>, seed: Option<Vec<u8>>) {
        let _update = self.update_lock.lock().await;
        self.state.write().await.updating = true;
        let mut source_digest = None;
        match self.update_pair(seed, &mut source_digest).await {
            Ok(()) => {
                let mut state = self.state.write().await;
                state.error = None;
                state.last_error_log = None;
            }
            Err(error) => self.note_failure(error, source_digest).await,
        }
        self.state.write().await.updating = false;
    }

    async fn update_pair(
        self: &Arc<Self>,
        seed: Option<Vec<u8>>,
        source_digest: &mut Option<String>,
    ) -> Result<(), Failure> {
        let (current, validators) = {
            let state = self.state.read().await;
            (state.current.clone(), state.validators.clone())
        };
        let (raw, next_validators) = if let Some(seed) = seed {
            (seed, Validators::default())
        } else {
            let downloaded = self.download(current.is_some(), &validators).await?;
            self.state.write().await.last_check = Some(json!({
                "http_status": downloaded.status.as_u16(),
                "downloaded_bytes": downloaded.raw.as_ref().map_or(0, Vec::len),
            }));
            match downloaded.raw {
                Some(raw) => (raw, downloaded.validators),
                None => {
                    if let Some(current) = current
                        && downloaded.validators != validators
                    {
                        self.publish(current, downloaded.validators).await?;
                    }
                    return Ok(());
                }
            }
        };
        let (raw, raw_digest) = tokio::task::spawn_blocking(move || {
            let raw_digest = digest(&raw);
            (raw, raw_digest)
        })
        .await
        .map_err(text)?;
        *source_digest = Some(raw_digest.clone());
        if let Some(current) = current.as_ref()
            && current.manifest["source_sha256"] == raw_digest
        {
            return self.publish(current.clone(), next_validators).await;
        }

        let started = Instant::now();
        eprintln!("ACTUALIZAR | Preparando SWF y keys...");
        let runtime = self.clone();
        let snapshot = Arc::new(
            tokio::task::spawn_blocking(move || runtime.build(&raw, &raw_digest))
                .await
                .map_err(text)??,
        );
        self.publish(snapshot.clone(), next_validators).await?;
        eprintln!(
            "LISTO      | {} keys | v{} | {:.2} s",
            snapshot.keys.len(),
            &snapshot.version()[..12],
            started.elapsed().as_secs_f64()
        );
        Ok(())
    }

    async fn download(&self, has_snapshot: bool, saved: &Validators) -> Result<Download, Failure> {
        let mut request = self
            .client
            .get(&self.source)
            .header(header::CACHE_CONTROL, "no-cache");
        let conditional = if has_snapshot {
            saved
                .etag
                .as_ref()
                .map(|etag| (header::IF_NONE_MATCH, etag))
                .or_else(|| {
                    saved
                        .last_modified
                        .as_ref()
                        .map(|modified| (header::IF_MODIFIED_SINCE, modified))
                })
        } else {
            None
        };
        if let Some((name, value)) = &conditional {
            request = request.header(name.clone(), value.as_str());
        }
        let mut response = request.send().await.map_err(text)?;
        let status = response.status();
        let mut validators = Validators::from_headers(response.headers());
        if status == StatusCode::NOT_MODIFIED {
            if conditional.is_none() {
                return Err("Unexpected HTTP 304 without a validated local pair".into());
            }
            validators.etag = validators.etag.or_else(|| saved.etag.clone());
            validators.last_modified = validators
                .last_modified
                .or_else(|| saved.last_modified.clone());
            return Ok(Download {
                raw: None,
                validators,
                status,
            });
        }
        if !status.is_success() {
            return Err(format!("HTTP Error {status}").into());
        }
        let mut raw = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(text)? {
            if chunk.len() > SWF_LIMIT - raw.len() {
                return Err("Download exceeds size limit".into());
            }
            raw.extend_from_slice(&chunk);
        }
        Ok(Download {
            raw: Some(raw),
            validators,
            status,
        })
    }

    fn build(&self, raw: &[u8], source_digest: &str) -> Result<Snapshot, Failure> {
        let mut version = Sha256::new();
        version.update(raw);
        version.update(REVISION);
        version.update(&self.source);
        let version = format!("{:x}", version.finalize());
        let releases = self.directory.join("releases");
        fs::create_dir_all(&releases)?;
        let destination = releases.join(&version);
        if destination.exists() {
            return Ok(read_snapshot(&self.directory, &version)?);
        }

        let temporary = tempfile::Builder::new()
            .prefix("building-")
            .tempdir_in(&self.directory)?;
        let folder = temporary.path();
        let (game, report) = prepare(raw)?;
        let keys = report["keys"].as_object().ok_or("Missing extracted keys")?;
        let keys_bytes = serde_json::to_vec(&wire_keys(keys))?;
        let manifest = json!({
            "version": version,
            "source": self.source,
            "source_sha256": source_digest,
            "game_sha256": digest(&game),
            "keys_sha256": digest(&keys_bytes),
            "revision": REVISION,
            "key_count": keys.len(),
            "validation": report["validation"]["summary"].as_object().cloned().unwrap_or_default(),
            "coverage": report["coverage"].as_object().cloned().unwrap_or_default(),
        });
        write_file(&folder.join("tfm.swf"), &game)?;
        write_file(&folder.join("keys.json"), &keys_bytes)?;
        write_file(
            &folder.join("manifest.json"),
            &serde_json::to_vec(&manifest)?,
        )?;
        if let Err(error) = fs::rename(folder, &destination)
            && !destination.exists()
        {
            return Err(error.into());
        }
        Ok(read_snapshot(&self.directory, &version)?)
    }

    async fn publish(
        &self,
        snapshot: Arc<Snapshot>,
        validators: Validators,
    ) -> Result<(), Failure> {
        let path = self.directory.join("current.json");
        let pointer = json!({"version": snapshot.version(), "http": validators});
        tokio::task::spawn_blocking(move || atomic_json(&path, &pointer))
            .await
            .map_err(text)??;
        let mut state = self.state.write().await;
        state.current = Some(snapshot);
        state.validators = validators;
        Ok(())
    }

    async fn note_failure(&self, failure: Failure, source_digest: Option<String>) {
        let report = failure.report.as_ref().unwrap_or(&Value::Null);
        let invalid_keys: Map<String, Value> = report["validation"]["keys"]
            .as_object()
            .into_iter()
            .flatten()
            .filter(|(_, row)| row["status"] == "invalid")
            .map(|(name, row)| (name.clone(), row.clone()))
            .collect();
        let ambiguous_names: BTreeSet<&String> = report["ambiguous"]
            .as_object()
            .into_iter()
            .flat_map(Map::keys)
            .collect();
        let details = json!({
            "error": failure.message,
            "source_sha256": source_digest,
            "revision": REVISION,
            "extracted": report["keys"].as_object().map_or(0, Map::len),
            "validation": report["validation"]["summary"],
            "invalid_keys": invalid_keys,
            "ambiguous_names": ambiguous_names,
            "missing_names": report["coverage"]["missing"].as_array().cloned().unwrap_or_default(),
            "rule_errors": report["rule_errors"].as_object().cloned().unwrap_or_default(),
        });
        let save = {
            let mut state = self.state.write().await;
            state.error = Some(failure.message.clone());
            if state.last_error_log.as_ref().is_none_or(|(message, time)| {
                *message != failure.message || time.elapsed() >= Duration::from_secs(60)
            }) {
                let status = if state.current.is_some() {
                    "Se conserva la pareja anterior"
                } else {
                    "Todavia no hay una pareja lista"
                };
                eprintln!("ERROR      | {} | {status}", failure.message);
                state.last_error_log = Some((failure.message, Instant::now()));
            }
            state.last_failure.as_ref() != Some(&details)
        };
        if save {
            let path = self.directory.join("last-failure.json");
            let saved =
                tokio::task::spawn_blocking(move || atomic_json(&path, &details).map(|()| details))
                    .await;
            match saved {
                Ok(Ok(details)) => self.state.write().await.last_failure = Some(details),
                Ok(Err(error)) => eprintln!(
                    "DIAGNOSTICO | No se pudo guardar el fallo: {}",
                    error.message
                ),
                Err(error) => eprintln!("DIAGNOSTICO | No se pudo guardar el fallo: {error}"),
            }
        }
    }
}

struct Download {
    raw: Option<Vec<u8>>,
    validators: Validators,
    status: StatusCode,
}

#[derive(Debug)]
struct Failure {
    message: String,
    report: Option<Value>,
}

impl From<String> for Failure {
    fn from(message: String) -> Self {
        Self {
            message,
            report: None,
        }
    }
}

impl From<&str> for Failure {
    fn from(message: &str) -> Self {
        message.to_owned().into()
    }
}

impl From<io::Error> for Failure {
    fn from(error: io::Error) -> Self {
        text(error).into()
    }
}

impl From<serde_json::Error> for Failure {
    fn from(error: serde_json::Error) -> Self {
        text(error).into()
    }
}

fn prepare(raw: &[u8]) -> Result<(Cow<'_, [u8]>, Value), Failure> {
    if raw.len() > SWF_LIMIT || !matches!(raw.get(..3), Some(b"FWS" | b"CWS")) {
        return Err("Invalid or unsupported SWF".into());
    }
    let swf = Swf::parse(raw)?;
    let blocks = swf.indexes()?;
    let (game, report) = if blocks
        .iter()
        .map(|block| block.classes.len())
        .sum::<usize>()
        < 100
    {
        let game = unpack::unpack_container(&swf, &blocks)?;
        if game.len() > SWF_LIMIT {
            return Err("Prepared SWF exceeds size limit".into());
        }
        let report = keys::extract(&Swf::parse(&game)?.indexes()?);
        (Cow::Owned(game), report)
    } else {
        (Cow::Borrowed(raw), keys::extract(&blocks))
    };
    let missing: BTreeSet<&str> = REQUIRED
        .iter()
        .copied()
        .filter(|name| !truthy(&report["keys"][name]))
        .chain(
            report["coverage"]["missing"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str),
        )
        .collect();
    let errors = &report["rule_errors"];
    if !missing.is_empty() || truthy(errors) {
        let message = format!(
            "Extraction incomplete: {}{errors}",
            missing.into_iter().collect::<Vec<_>>().join(", ")
        );
        return Err(Failure {
            message,
            report: Some(report),
        });
    }
    let invalid: BTreeSet<&str> = report["validation"]["keys"]
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(name, row)| (row["status"] == "invalid").then_some(name.as_str()))
        .collect();
    if !invalid.is_empty() {
        let message = format!(
            "Key validation failed: {}",
            invalid.into_iter().collect::<Vec<_>>().join(", ")
        );
        return Err(Failure {
            message,
            report: Some(report),
        });
    }
    Ok((game, report))
}

fn wire_keys(keys: &Map<String, Value>) -> Map<String, Value> {
    keys.iter()
        .map(|(key, value)| {
            let encoded = value.as_str().filter(|value| {
                !value.is_empty() && value.bytes().all(|byte| (1..=8).contains(&byte))
            });
            let value = match encoded {
                Some(value) => {
                    Value::String(value.bytes().map(|byte| char::from(b'0' + byte)).collect())
                }
                None => value.clone(),
            };
            (key.clone(), value)
        })
        .collect()
}

fn read_snapshot(directory: &Path, version: &str) -> Result<Snapshot, String> {
    if version.len() != 64
        || !version
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        return Err("Invalid version".into());
    }
    let folder = directory.join("releases").join(version);
    let manifest = read_json(&folder.join("manifest.json"))?;
    if manifest["version"] != version {
        return Err("Snapshot version mismatch".into());
    }
    let game = read_swf_file(&folder.join("tfm.swf")).map_err(text)?;
    let raw_keys = fs::read(folder.join("keys.json")).map_err(text)?;
    if manifest["game_sha256"] != digest(&game) || manifest["keys_sha256"] != digest(&raw_keys) {
        return Err("Snapshot integrity mismatch".into());
    }
    let keys: Map<String, Value> = serde_json::from_slice(&raw_keys).map_err(text)?;
    if manifest["key_count"].as_u64() != Some(keys.len() as u64) {
        return Err("Invalid snapshot keys".into());
    }
    Ok(Snapshot {
        manifest,
        game: Bytes::from(game),
        keys,
        version: version.to_owned(),
    })
}

fn read_json(path: &Path) -> Result<Value, String> {
    serde_json::from_slice(&fs::read(path).map_err(text)?).map_err(text)
}

fn read_swf_file(path: &Path) -> io::Result<Vec<u8>> {
    let mut raw = Vec::new();
    File::open(path)?
        .take(SWF_LIMIT as u64 + 1)
        .read_to_end(&mut raw)?;
    if raw.len() > SWF_LIMIT {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "SWF exceeds size limit",
        ));
    }
    Ok(raw)
}

fn atomic_json(path: &Path, data: &Value) -> Result<(), Failure> {
    let parent = path.parent().ok_or("Missing runtime directory")?;
    let mut temporary = tempfile::NamedTempFile::new_in(parent)?;
    serde_json::to_writer(&mut temporary, data)?;
    temporary.as_file().sync_all()?;
    temporary.persist(path).map_err(|error| error.error)?;
    Ok(())
}

fn write_file(path: &Path, data: &[u8]) -> io::Result<()> {
    let mut file = File::create(path)?;
    file.write_all(data)?;
    file.sync_all()
}

fn digest(data: &[u8]) -> String {
    format!("{:x}", Sha256::digest(data))
}

fn text(error: impl Display) -> String {
    error.to_string()
}

fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(value) => *value,
        Value::Number(value) => value.as_f64() != Some(0.0),
        Value::String(value) => !value.is_empty(),
        Value::Array(value) => !value.is_empty(),
        Value::Object(value) => !value.is_empty(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn restores_validated_snapshot_and_retains_it_after_failed_update()
    -> Result<(), Box<dyn std::error::Error>> {
        let directory = tempfile::tempdir()?;
        let version = "1".repeat(64);
        let release = directory.path().join("releases").join(&version);
        fs::create_dir_all(&release)?;
        let game = b"FWS\x0a\x0f\0\0\0\0\0\0\0\0\0\0";
        let keys = br#"{"test":"value"}"#;
        fs::write(release.join("tfm.swf"), game)?;
        fs::write(release.join("keys.json"), keys)?;
        fs::write(
            release.join("manifest.json"),
            serde_json::to_vec(&json!({
                "version": version, "revision": REVISION, "source": SOURCE,
                "game_sha256": digest(game), "keys_sha256": digest(keys), "key_count": 1,
            }))?,
        )?;
        let pointer = serde_json::to_vec(&json!({"version": version, "http": {"etag": "abc"}}))?;
        fs::write(directory.path().join("current.json"), &pointer)?;
        let runtime = Arc::new(Runtime::new(directory.path().to_owned(), SOURCE.into())?);

        assert_eq!(runtime.health().await["conditional_requests"], "etag");
        runtime.update(Some(b"invalid".to_vec())).await;
        let health = runtime.health().await;
        assert_eq!(health["ready"], true);
        assert_eq!(health["version"], version);
        assert_eq!(health["updating"], false);
        assert_eq!(health["last_error"], "Invalid or unsupported SWF");
        assert_eq!(health["last_failure"]["source_sha256"], digest(b"invalid"));
        assert_eq!(fs::read(directory.path().join("current.json"))?, pointer);

        fs::write(release.join("keys.json"), b"{}")?;
        assert!(runtime.snapshot(&version).await.is_err());
        assert!(runtime.snapshot("../current.json").await.is_err());
        Ok(())
    }
}
