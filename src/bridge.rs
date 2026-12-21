//! Authenticated Bridge transport for SecureCRT TCP and Xshell file IPC.
use crate::config::{BridgeConfig, BridgeSecret, MAX_FRAME, PROTOCOL};
use crate::fault::BridgeFault;
use anyhow::{Context, Result, ensure};
use futures::{StreamExt, future::join_all, stream};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    hash::{Hash, Hasher},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tokio::{
    fs,
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::TcpStream,
    sync::Mutex,
    time::{sleep, timeout},
};
use uuid::Uuid;

// Validate the file actually opened. On Windows one non-following open plus
// handle metadata avoids redundant path queries in the response polling loop.
fn bounded_frame(path: &Path) -> std::io::Result<Vec<u8>> {
    use std::io::{Error, ErrorKind, Read};
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    #[cfg(not(windows))]
    let original = std::fs::symlink_metadata(path)?;
    #[cfg(not(windows))]
    if !original.is_file() {
        return Err(Error::new(ErrorKind::InvalidData, "invalid IPC file"));
    }
    let file = options.open(path)?;
    let meta = file.metadata()?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return Err(Error::new(ErrorKind::InvalidData, "IPC reparse point"));
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if meta.dev() != original.dev() || meta.ino() != original.ino() || meta.nlink() == 0 {
            return Err(Error::new(
                ErrorKind::Interrupted,
                "IPC file identity changed",
            ));
        }
        if meta.nlink() != 1 {
            return Err(Error::new(
                ErrorKind::InvalidData,
                "IPC file has multiple links",
            ));
        }
    }
    if !meta.is_file() || meta.len() > MAX_FRAME as u64 {
        return Err(Error::new(ErrorKind::InvalidData, "invalid IPC file"));
    }
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    file.take(MAX_FRAME as u64 + 1).read_to_end(&mut bytes)?;
    if bytes.len() > MAX_FRAME {
        return Err(Error::new(ErrorKind::InvalidData, "oversized IPC frame"));
    }
    Ok(bytes)
}

// Windows native writers briefly deny shared reads while publishing a file.
// Retry only the same read, never the command/request that produced it.
async fn read_ipc(path: &Path, budget: Duration) -> std::io::Result<Vec<u8>> {
    let deadline = Instant::now() + budget;
    loop {
        let file = path.to_owned();
        match tokio::task::spawn_blocking(move || bounded_frame(&file)).await? {
            // Atomic replacement can retire the observed heartbeat between
            // stat and open. Re-read only, within the same request budget.
            Err(error)
                if error.kind() == std::io::ErrorKind::Interrupted && Instant::now() < deadline =>
            {
                sleep(Duration::from_millis(1)).await;
            }
            Err(error)
                if (error.kind() == std::io::ErrorKind::PermissionDenied
                    || matches!(error.raw_os_error(), Some(32 | 33)))
                    && Instant::now() < deadline =>
            {
                sleep(Duration::from_millis(10)).await;
            }
            result => return result,
        }
    }
}

struct Registration {
    id: String,
    dir: PathBuf,
    frame: Value,
    state: &'static str,
}

fn registration_state(frame: &Value, name: &str, now: u64) -> &'static str {
    if !frame["bridge_instance"].is_string() || !frame["protocol_version"].is_u64() {
        return "incomplete_heartbeat";
    }
    if frame["bridge_instance"] != name {
        return "identity_mismatch";
    }
    if frame["protocol_version"] != PROTOCOL {
        return "protocol_mismatch";
    }
    match frame["last_poll_ms"].as_u64() {
        None => "incomplete_heartbeat",
        Some(t) if t > now.saturating_add(5000) => "clock_skew",
        Some(t) if now.saturating_sub(t) > 5000 => "heartbeat_expired",
        Some(_) => "ready",
    }
}

fn epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

fn io_state(error: &std::io::Error) -> &'static str {
    match error.kind() {
        std::io::ErrorKind::PermissionDenied => "permission_denied",
        std::io::ErrorKind::ConnectionRefused => "not_running",
        std::io::ErrorKind::TimedOut => "probe_timeout",
        _ => "probe_failed",
    }
}

async fn read_registration(dir: &Path, until: Instant) -> Option<(Value, &'static str)> {
    let ready = dir.join("ready.json");
    let mut first = true;
    loop {
        let remaining = until.saturating_duration_since(Instant::now());
        if crate::reject_symlink(&ready).is_err() {
            return Some((Value::Null, "unsafe_registration"));
        }
        match read_ipc(&ready, remaining).await {
            Ok(bytes) => {
                if let Ok(value) = serde_json::from_slice::<Value>(&bytes) {
                    let state = registration_state(&value, dir.file_name()?.to_str()?, epoch_ms());
                    if state != "incomplete_heartbeat" && value["bridge_instance"].is_string() {
                        return Some((value, state));
                    }
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Some((Value::Null, io_state(&e))),
        }
        if Instant::now() >= until {
            return Some((Value::Null, "incomplete_heartbeat"));
        }
        if first {
            first = false;
            let fresh = fs::metadata(dir)
                .await
                .ok()
                .and_then(|d| d.modified().ok())
                .and_then(|t| t.elapsed().ok())
                .is_some_and(|d| d <= Duration::from_secs(5));
            if !fresh {
                return None;
            }
            let status = dir.join("status.json");
            if crate::reject_symlink(&status).is_ok() {
                if let Ok(status) = read_ipc(&status, remaining).await {
                    if serde_json::from_slice::<Value>(&status)
                        .is_ok_and(|v| v["state"] == "stopped")
                    {
                        return None;
                    }
                }
            }
        }
        sleep(Duration::from_millis(10)).await;
    }
}

async fn require_file_instance(root: &Path, instance: &str) -> Result<PathBuf> {
    ensure!(
        Uuid::parse_str(instance).is_ok(),
        "invalid terminal instance identity"
    );
    let directory = root.join("instances").join(instance);
    crate::reject_symlink(root)?;
    crate::reject_symlink(&root.join("instances"))?;
    crate::reject_symlink(&directory)?;
    let ready = directory.join("ready.json");
    crate::reject_symlink(&ready)?;
    let deadline = Instant::now() + Duration::from_millis(300);
    loop {
        match read_ipc(&ready, deadline.saturating_duration_since(Instant::now())).await {
            Ok(bytes) => {
                if let Ok(value) = serde_json::from_slice::<Value>(&bytes) {
                    match registration_state(&value, instance, epoch_ms()) {
                        "ready" => return Ok(directory),
                        "incomplete_heartbeat" => {} // retry only this observation
                        state => anyhow::bail!(
                            "{state}: bound terminal instance is offline or changed; never route to another instance"
                        ),
                    }
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        ensure!(
            Instant::now() < deadline,
            "bound terminal instance is not responding; never route to another instance"
        );
        sleep(Duration::from_millis(10)).await;
    }
}

fn diagnostic_row(entry: Option<&Registration>, result: Result<Value>) -> Value {
    let state = match &result {
        Ok(_) => "online",
        Err(_) if entry.is_some_and(|e| e.state != "ready") => entry.unwrap().state,
        Err(e) => {
            if let Some(io) = e.downcast_ref::<std::io::Error>() {
                io_state(io)
            } else if e.to_string().contains("timeout") {
                "probe_timeout"
            } else if e.to_string().contains("protocol") {
                "protocol_mismatch"
            } else {
                "probe_failed"
            }
        }
    };
    let runtime = result.unwrap_or(Value::Null);
    let ready = entry.map(|e| &e.frame).unwrap_or(&Value::Null);
    let stamp = ready["last_poll_ms"].as_u64();
    let instance = entry
        .map(|e| e.id.as_str())
        .or(runtime["bridge_instance"].as_str());
    json!({"state":state,"instance":instance,"heartbeat_ms":stamp,
        "heartbeat_age_ms":stamp.and_then(|s| epoch_ms().checked_sub(s)),
        "registered_pid":ready["host_pid"].as_u64(), "registered_protocol":ready["protocol_version"].as_u64(),
        "registered_version":ready["bridge_version"].as_str(),
        "registered_source_match":crate::support::source_matches(ready),
        "registered_backend":ready["backend"].as_str(),
        "runtime":runtime})
}

// A deadline before publication is very different from one after a possible
// write. The flag stays armed across cancellation of the I/O future.
struct Exchange {
    deadline: Instant,
    published: Arc<AtomicBool>,
}

impl Exchange {
    fn new(deadline: Instant) -> Self {
        Self {
            deadline,
            published: Arc::default(),
        }
    }
    fn remaining_ms(&self) -> Result<u64> {
        let ms = self
            .deadline
            .saturating_duration_since(Instant::now())
            .as_millis() as u64;
        ensure!(
            ms > 0,
            "dispatch_timeout: deadline expired before publication"
        );
        Ok(ms)
    }
}

struct PendingFile {
    path: PathBuf,
    remove: bool,
    probe: Option<ProbeReply>,
}

// A native reader can claim a read-only probe before cancellation and
// publish its reply afterwards. Never scan or retire command responses.
struct ProbeReply {
    path: PathBuf,
    instance: String,
    id: String,
    cleanup_slots: Arc<tokio::sync::Semaphore>,
}

impl ProbeReply {
    fn retire(self) {
        let Ok(handle) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let Ok(slot) = self.cleanup_slots.try_acquire_owned() else {
            return;
        };
        handle.spawn(async move {
            let _slot = slot;
            // Bounded compatibility window for older hosts which may ignore
            // the shorter discovery deadline. Do not remove mismatched data.
            for ms in [0, 100, 300, 500, 1000, 2000, 3000] {
                sleep(Duration::from_millis(ms)).await;
                if self
                    .path
                    .ancestors()
                    .take(4)
                    .any(|p| crate::reject_symlink(p).is_err())
                {
                    return;
                }
                let bytes = match read_ipc(&self.path, Duration::from_millis(40)).await {
                    Ok(b) => b,
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                    Err(_) => return,
                };
                let Ok(frame) = serde_json::from_slice::<Value>(&bytes) else {
                    return;
                };
                if frame["protocol_version"] != PROTOCOL
                    || frame["id"] != self.id
                    || frame["bridge_instance"] != self.instance
                    || frame["sent"] == true
                {
                    return;
                }
                if fs::remove_file(&self.path).await.is_ok() {
                    return;
                }
            }
        });
    }
}
impl PendingFile {
    // Keep creation and the cleanup guard in one worker. If the awaiting
    // future is dropped during open, its unpublished file is still retired.
    fn prepare(path: PathBuf, bytes: &[u8]) -> Result<Self> {
        use std::io::Write;
        let mut options = std::fs::OpenOptions::new();
        options.create_new(true).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&path)?;
        let pending = Self {
            path,
            remove: true,
            probe: None,
        };
        let result = file.write_all(bytes).and_then(|()| file.flush());
        drop(file);
        result?;
        Ok(pending)
    }
}

impl Drop for PendingFile {
    fn drop(&mut self) {
        if self.remove {
            // Only our own unpublished temp or read-only probe. Never delete a
            // published command, even on timeout or a dropped client request.
            if std::fs::remove_file(&self.path).is_err() {
                if let Some(probe) = self.probe.take() {
                    probe.retire();
                }
            }
        }
    }
}

struct Connection {
    reader: BufReader<TcpStream>,
    used: Instant,
}

enum Transport {
    Tcp {
        lanes: Vec<Mutex<Option<Connection>>>,
    },
    File {
        state: Arc<FileTransport>,
    },
}

struct FileTransport {
    root: PathBuf,
    lanes: Mutex<HashMap<String, Arc<Mutex<()>>>>,
    cleanup_slots: Arc<tokio::sync::Semaphore>,
}

#[derive(Default)]
struct Counters {
    connects: AtomicU64,
    reused: AtomicU64,
    calls: AtomicU64,
    failures: AtomicU64,
    timeouts: AtomicU64,
    probe_timeouts: AtomicU64,
    total_us: AtomicU64,
    connect_us: AtomicU64,
}

/// Immutable for a native bridge generation, never shared between processes.
#[derive(Clone, Copy)]
pub(crate) struct Features {
    pub fast: bool,
    pub native_log: bool,
    pub checked_begin: bool,
    pub initial_poll: bool,
    pub host_pid: Option<u32>,
}

#[derive(Clone)]
pub struct BridgeClient {
    config: Arc<BridgeConfig>,
    secret: Arc<BridgeSecret>,
    transport: Arc<Transport>,
    features: Arc<Mutex<HashMap<String, Features>>>,
    client_id: Arc<String>,
    counters: Arc<Counters>,
}

impl BridgeClient {
    /// Read only this job's native raw log under its authenticated file-IPC instance.
    /// Never accept a bridge-supplied arbitrary path or follow a reparse point.
    pub async fn capture_log_path(
        &self,
        session: &str,
        id: &str,
        supplied: &str,
    ) -> Result<PathBuf> {
        let Transport::File { state } = self.transport.as_ref() else {
            anyhow::bail!("native raw log requires file IPC");
        };
        let instance = session.split('/').next().context("missing instance")?;
        ensure!(
            Uuid::parse_str(instance).is_ok() && Uuid::parse_str(id).is_ok(),
            "invalid capture log identity"
        );
        let name = if Path::new(supplied).file_name().and_then(|n| n.to_str())
            == Some(format!("{id}.capture.log").as_str())
        {
            format!("{id}.capture.log")
        } else {
            format!("{id}.capture.raw")
        };
        let expected = state.root.join("instances").join(instance).join(&name);
        ensure!(
            Path::new(supplied) == expected,
            "capture log path does not match the owned job"
        );
        let root = fs::canonicalize(&state.root).await?;
        let mut checked = state.root.clone();
        for part in ["instances", instance, &name] {
            checked.push(part);
            let metadata = fs::symlink_metadata(&checked).await?;
            ensure!(
                !metadata.file_type().is_symlink(),
                "capture log links are not permitted"
            );
            #[cfg(windows)]
            {
                use std::os::windows::fs::MetadataExt;
                ensure!(
                    metadata.file_attributes() & 0x400 == 0,
                    "capture log reparse points are not permitted"
                );
            }
        }
        ensure!(
            fs::canonicalize(&expected).await? == root.join("instances").join(instance).join(&name),
            "capture log escaped its instance directory"
        );
        ensure!(
            fs::metadata(&expected).await?.is_file(),
            "capture log is not a file"
        );
        Ok(expected)
    }

    pub fn new(config: BridgeConfig, secret: BridgeSecret) -> Result<Self> {
        ensure!(
            config.host == "127.0.0.1" && secret.host == config.host && secret.port == config.port,
            "bridge endpoint mismatch; preserve config and repair bridge.json, do not reset policy"
        );
        if let Some(directory) = &secret.ipc_dir {
            return Self::new_file(config, secret.clone(), PathBuf::from(directory));
        }
        Ok(Self::build(
            config,
            secret,
            Transport::Tcp {
                lanes: (0..4).map(|_| Mutex::new(None)).collect(),
            },
        ))
    }

    pub fn new_file(config: BridgeConfig, secret: BridgeSecret, ipc_dir: PathBuf) -> Result<Self> {
        ensure!(
            ipc_dir.is_absolute(),
            "Terminal IPC directory must be absolute"
        );
        if let Some(configured) = &secret.ipc_dir {
            ensure!(
                PathBuf::from(configured) == ipc_dir,
                "Terminal IPC directory mismatch; run init"
            );
        }
        Ok(Self::build(
            config,
            secret,
            Transport::File {
                state: Arc::new(FileTransport {
                    root: ipc_dir,
                    lanes: Mutex::new(HashMap::new()),
                    cleanup_slots: Arc::new(tokio::sync::Semaphore::new(64)),
                }),
            },
        ))
    }

    fn build(config: BridgeConfig, secret: BridgeSecret, transport: Transport) -> Self {
        Self {
            config: Arc::new(config),
            secret: Arc::new(secret),
            transport: Arc::new(transport),
            features: Arc::new(Mutex::new(HashMap::new())),
            client_id: Arc::new(Uuid::new_v4().to_string()),
            counters: Arc::new(Counters::default()),
        }
    }

    pub(crate) async fn features_for(&self, session: &str) -> Result<Features> {
        let (generation, suffix) = session
            .split_once('/')
            .context("stale_session: select a current discovery target")?;
        ensure!(
            !generation.is_empty() && !suffix.is_empty(),
            "stale_session: invalid target"
        );
        if let Some(features) = self.features.lock().await.get(generation).copied() {
            return Ok(features);
        }
        // Never hold a global cache lock over I/O on a possibly stalled instance.
        let runtime = self.attachment_runtime(session).await?;
        ensure!(
            runtime["bridge_instance"] == generation,
            "stale_session: bridge instance changed"
        );
        let has = |name: &str| {
            runtime["capabilities"]
                .as_array()
                .is_some_and(|c| c.iter().any(|v| v == name))
        };
        let features = Features {
            fast: has("poll_bulk") && has("prepare_and_begin"),
            native_log: matches!(self.transport.as_ref(), Transport::File { .. })
                && has("native_log_capture"),
            initial_poll: matches!(self.transport.as_ref(), Transport::File { .. })
                && has("initial_poll")
                && crate::support::source_matches(&runtime) == Some(true)
                && runtime["bridge_version"] == env!("CARGO_PKG_VERSION"),
            checked_begin: has("checked_begin")
                && runtime["protocol_version"] == PROTOCOL
                && crate::support::source_matches(&runtime) == Some(true)
                && runtime["bridge_version"] == env!("CARGO_PKG_VERSION"),
            host_pid: runtime["host_pid"]
                .as_u64()
                .and_then(|p| u32::try_from(p).ok()),
        };
        let mut cache = self.features.lock().await;
        if cache.len() >= 128 {
            // Eviction only causes a new read-only ping to that exact generation.
            cache.clear();
        }
        cache.insert(generation.to_owned(), features);
        Ok(features)
    }

    pub async fn attachment_runtime(&self, id: &str) -> Result<Value> {
        let params = if matches!(self.transport.as_ref(), Transport::File { .. }) {
            json!({"attachment_id": id})
        } else {
            json!({})
        };
        self.call("ping", params).await
    }

    /// Stop one explicitly selected idle Windows generation; never broadcast or retry.
    pub async fn stop_native_host(&self, instance: &str) -> Result<Value> {
        let Transport::File { state } = self.transport.as_ref() else {
            anyhow::bail!("normal native stop requires Windows file IPC");
        };
        let directory = require_file_instance(&state.root, instance).await?;
        let runtime = self
            .call_file_instance("ping", &json!({}), state, instance, &directory)
            .await?;
        ensure!(
            runtime["platform"] == "Windows"
                && runtime["capabilities"]
                    .as_array()
                    .is_some_and(|items| items.iter().any(|v| v == "graceful_stop")),
            "loaded bridge does not support normal stop; upgrade and reload it first"
        );
        self.call_file_instance(
            "stop_host",
            &json!({"confirmed_idle":true,"bridge_instance":instance,"adapter_sha256":runtime["adapter_sha256"]}),
            state,
            instance,
            &directory,
        ).await
    }

    /// Doctor validates every process, rather than the representative ping used
    /// for fast-path negotiation. No remote input is sent by these requests.
    #[cfg(windows)]
    pub async fn online_native_hosts(&self) -> Result<Vec<(String, u32)>> {
        let Transport::File { state } = self.transport.as_ref() else {
            return Ok(vec![]);
        };
        Ok(self
            .registrations(state)
            .await?
            .into_iter()
            .filter(|r| r.state == "ready")
            .map(|r| {
                (
                    r.id,
                    r.frame["host_pid"]
                        .as_u64()
                        .and_then(|n| u32::try_from(n).ok())
                        .unwrap_or_default(),
                )
            })
            .collect())
    }

    #[cfg(windows)]
    pub async fn probe_host(&self, id: &str) -> Result<Value> {
        let Transport::File { state } = self.transport.as_ref() else {
            anyhow::bail!("file IPC required")
        };
        let dir = require_file_instance(&state.root, id).await?;
        self.call_file_instance("ping", &json!({}), state, id, &dir)
            .await
    }

    pub async fn runtime_reports(&self) -> Result<Vec<Value>> {
        self.runtime_reports_for(None).await
    }

    /// Validate a requested instance before pinging; never substitute another host.
    pub async fn runtime_reports_for(&self, selected: Option<&str>) -> Result<Vec<Value>> {
        match self.transport.as_ref() {
            Transport::Tcp { .. } => {
                ensure!(
                    selected.is_none(),
                    "instance selection requires native file IPC"
                );
                Ok(vec![json!({"runtime":self.call("ping",json!({})).await?})])
            }
            Transport::File { state } => {
                let mut instances = self.file_instances(state).await?;
                if let Some(selected) = selected {
                    instances.retain(|(instance, _)| instance == selected);
                    ensure!(
                        !instances.is_empty(),
                        "selected native instance is not online"
                    );
                }
                ensure!(
                    !instances.is_empty(),
                    "Terminal bridge is not running; start its script"
                );
                let calls = instances.iter().map(|(instance, path)| async move {
                    match self
                        .call_file_instance("ping", &json!({}), state, instance, path)
                        .await
                    {
                        Ok(runtime) => json!({"instance":instance,"runtime":runtime}),
                        Err(error) => json!({"instance":instance,"error":error.to_string()}),
                    }
                });
                Ok(join_all(calls).await)
            }
        }
    }

    /// Read-only inventory. Failed registrations remain visible alongside healthy siblings.
    pub(crate) async fn diagnostics(&self) -> Result<Vec<Value>> {
        let Transport::File { state } = self.transport.as_ref() else {
            let result = self.call("ping", json!({})).await;
            return Ok(vec![diagnostic_row(None, result)]);
        };
        let entries = self.registrations(state).await?;
        let limit = Duration::from_millis(self.config.request_timeout_ms);
        Ok(stream::iter(entries)
            .map(|entry| async move {
                let result = if entry.state == "ready" {
                    timeout(
                        limit,
                        self.call_file_instance("ping", &json!({}), state, &entry.id, &entry.dir),
                    )
                    .await
                    .context("probe timeout")
                    .and_then(|reply| reply)
                } else {
                    Err(anyhow::anyhow!(entry.state))
                };
                diagnostic_row(Some(&entry), result)
            })
            .buffer_unordered(16)
            .collect()
            .await)
    }

    pub fn metrics(&self) -> Value {
        let c = &self.counters;
        let transport = match self.transport.as_ref() {
            Transport::Tcp { .. } => "tcp",
            Transport::File { .. } => "file_ipc",
        };
        json!({"connections_opened":c.connects.load(Ordering::Relaxed),"connections_reused":c.reused.load(Ordering::Relaxed),
            "bridge_rpc_calls":c.calls.load(Ordering::Relaxed),"bridge_rpc_failures":c.failures.load(Ordering::Relaxed),
            "bridge_rpc_timeouts":c.timeouts.load(Ordering::Relaxed),
            "discovery_instance_timeouts":c.probe_timeouts.load(Ordering::Relaxed),
            "bridge_rpc_total_us":c.total_us.load(Ordering::Relaxed),"connect_total_us":c.connect_us.load(Ordering::Relaxed),
            "pool_lanes":if transport == "tcp" {4} else {1},
            "lane_scope":if transport == "tcp" {"connection_pool"} else {"per_instance"},
            "transport":transport,"automatic_replay":false})
    }

    pub async fn call(&self, method: &str, params: Value) -> Result<Value> {
        self.rpc(method, params, None, None, None).await
    }

    pub(crate) async fn start_capture(
        &self,
        method: &str,
        params: Value,
        progress: Arc<AtomicBool>,
    ) -> Result<Value> {
        self.rpc(method, params, None, None, Some(progress)).await
    }

    pub async fn probe_sessions(&self, budget: Duration) -> Result<Value> {
        self.rpc("list_sessions", json!({}), None, Some(budget), None)
            .await
    }

    // Capture-only RPCs carry no session over the wire. Route them with
    // the original command's immutable session instead of a growing ID cache.
    pub async fn call_capture(&self, session: &str, method: &str, params: Value) -> Result<Value> {
        ensure!(
            matches!(method, "poll" | "poll_bulk" | "end" | "stream_write"),
            "invalid capture method"
        );
        self.rpc(method, params, Some(session), None, None).await
    }

    async fn rpc(
        &self,
        method: &str,
        params: Value,
        origin: Option<&str>,
        budget: Option<Duration>,
        progress: Option<Arc<AtomicBool>>,
    ) -> Result<Value> {
        let started = Instant::now();
        self.counters.calls.fetch_add(1, Ordering::Relaxed);
        let limit = Duration::from_millis(self.config.request_timeout_ms);
        let limit = budget.map_or(limit, |b| b.min(limit));
        let exchange = Exchange {
            deadline: started + limit,
            published: progress.unwrap_or_default(),
        };
        let result = timeout(limit, async {
            match self.transport.as_ref() {
                Transport::Tcp { lanes } => {
                    let lane = if matches!(method, "poll" | "poll_bulk") {
                        let mut h = std::collections::hash_map::DefaultHasher::new();
                        params["capture_id"].as_str().unwrap_or("").hash(&mut h);
                        1 + (h.finish() as usize % (lanes.len() - 1))
                    } else {
                        0
                    };
                    self.call_tcp(method, params, lane, lanes, &exchange, origin)
                        .await
                }
                Transport::File { state } => {
                    self.call_file(method, &params, state, origin, &exchange)
                        .await
                }
            }
        })
        .await;
        // Account for deadline failures too. Returning via ? here previously
        // omitted both their latency and the failure from connector_metrics.
        if result.is_err() {
            self.counters.timeouts.fetch_add(1, Ordering::Relaxed);
        }
        let result = result
            .context(if method == "list_sessions" {
                "session probe timed out"
            } else {
                "bridge timeout: outcome may be unknown; NEVER automatically replay a command"
            })
            .and_then(|response| response);
        self.counters
            .total_us
            .fetch_add(started.elapsed().as_micros() as u64, Ordering::Relaxed);
        if result.is_err() {
            self.counters.failures.fetch_add(1, Ordering::Relaxed);
        }
        result.map_err(|error| {
            if error.is::<BridgeFault>()
                || !matches!(
                    method,
                    "begin"
                        | "prepare_and_begin"
                        | "checked_begin"
                        | "send_text"
                        | "stream_write"
                        | "interrupt"
                        | "restore_prompt"
                )
            {
                return error;
            }
            let attempted = exchange.published.load(Ordering::Acquire);
            let code = if error.to_string().contains("timeout") {
                if attempted {
                    "dispatch_timeout_unknown"
                } else {
                    "dispatch_timeout"
                }
            } else {
                crate::fault::code(&error.to_string())
            };
            BridgeFault {
                message: code.to_owned(),
                sent: (!attempted).then_some(false),
            }
            .into()
        })
    }

    fn request(
        &self,
        method: &str,
        params: &Value,
        id: &str,
        exchange: &Exchange,
    ) -> Result<Vec<u8>> {
        let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis() as u64;
        let value = json!({"protocol_version":PROTOCOL,"id":id,"token":self.secret.token,"client_id":self.client_id,
            "keep_alive":true,"deadline_ms":now+exchange.remaining_ms()?,"method":method,"params":params});
        let bytes = serde_json::to_vec(&value)?;
        ensure!(
            bytes.len() <= MAX_FRAME.min(self.secret.max_request_bytes),
            "request exceeds frame limit"
        );
        Ok(bytes)
    }

    async fn call_tcp(
        &self,
        method: &str,
        params: Value,
        lane: usize,
        lanes: &[Mutex<Option<Connection>>],
        exchange: &Exchange,
        origin: Option<&str>,
    ) -> Result<Value> {
        let mut guard = lanes[lane].lock().await;
        let mut connection = guard.take();
        if connection
            .as_ref()
            .is_some_and(|c| c.used.elapsed() > Duration::from_secs(40))
        {
            connection = None;
        }
        if let Some(c) = &connection {
            let mut probe = [0u8; 1];
            match c.reader.get_ref().try_read(&mut probe) {
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {}
                _ => connection = None,
            }
        }
        let mut connection = if let Some(c) = connection {
            self.counters.reused.fetch_add(1, Ordering::Relaxed);
            c
        } else {
            let start = Instant::now();
            let stream = timeout(
                Duration::from_millis(self.config.connect_timeout_ms),
                TcpStream::connect(("127.0.0.1", self.config.port)),
            )
            .await
            .context("bridge connect timeout; no request sent")?
            .context("bridge connect failed; no request sent")?;
            stream.set_nodelay(true)?;
            self.counters.connects.fetch_add(1, Ordering::Relaxed);
            self.counters
                .connect_us
                .fetch_add(start.elapsed().as_micros() as u64, Ordering::Relaxed);
            Connection {
                reader: BufReader::new(stream),
                used: Instant::now(),
            }
        };
        let id = Uuid::new_v4().to_string();
        let mut bytes = self.request(method, &params, &id, exchange)?;
        bytes.push(b'\n');
        exchange.published.store(true, Ordering::Release);
        connection.reader.get_mut().write_all(&bytes).await?;
        connection.reader.get_mut().flush().await?;
        let mut frame = Vec::new();
        loop {
            let buffer = connection.reader.fill_buf().await?;
            ensure!(
                !buffer.is_empty(),
                "bridge disconnected; exchange outcome unknown; never replay"
            );
            let count = buffer
                .iter()
                .position(|b| *b == b'\n')
                .map_or(buffer.len(), |n| n + 1);
            ensure!(frame.len() + count <= MAX_FRAME, "oversized bridge frame");
            frame.extend_from_slice(&buffer[..count]);
            connection.reader.consume(count);
            if frame.last() == Some(&b'\n') {
                break;
            }
        }
        let response: Value = serde_json::from_slice(&frame)?;
        // A listener may have restarted on the same TCP endpoint. Validate
        // the generation even for negative replies, before trusting sent=false.
        if let Some((expected, _)) = origin
            .or_else(|| params["session"].as_str())
            .or_else(|| params["attachment_id"].as_str())
            .and_then(|s| s.split_once('/'))
        {
            ensure!(
                response["bridge_instance"] == expected,
                "target_changed: TCP generation changed"
            );
        }
        let persistent = response["persistent"].as_bool() == Some(true);
        let result = self.finish_response(response, &id);
        if result.is_ok() && persistent && connection.reader.buffer().is_empty() {
            connection.used = Instant::now();
            *guard = Some(connection);
        }
        result
    }

    async fn file_instances(&self, state: &FileTransport) -> Result<Vec<(String, PathBuf)>> {
        Ok(self
            .registrations(state)
            .await?
            .into_iter()
            .filter(|r| r.state == "ready")
            .map(|r| (r.id, r.dir))
            .collect())
    }

    async fn registrations(&self, state: &FileTransport) -> Result<Vec<Registration>> {
        crate::reject_symlink(&state.root)?;
        crate::reject_symlink(&state.root.join("instances"))?;
        let mut entries = match fs::read_dir(state.root.join("instances")).await {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(error.into()),
        };
        let mut directories = Vec::new();
        while let Some(entry) = entries.next_entry().await? {
            if entry.file_type().await.is_ok_and(|kind| kind.is_dir())
                && crate::reject_symlink(&entry.path()).is_ok()
            {
                let name = entry.file_name();
                if name.to_str().is_some_and(|id| Uuid::parse_str(id).is_ok()) {
                    directories.push(entry.path());
                }
            }
        }
        // Native FileSystemObject publishes a heartbeat via delete then rename.
        // Give recent directories ONE shared retry window, never a delay per
        // stopped host. No RPC (including a command) is sent by this scan.
        let until = Instant::now() + Duration::from_millis(105);
        let mut result: Vec<_> = stream::iter(directories)
            .map(|dir| async move {
                let id = dir.file_name()?.to_str()?.to_owned();
                let (frame, state) = read_registration(&dir, until).await?;
                Some(Registration {
                    id,
                    dir,
                    frame,
                    state,
                })
            })
            .buffer_unordered(16)
            .filter_map(|entry| async move { entry })
            .collect()
            .await;
        result.sort_by(|left, right| left.id.cmp(&right.id));
        Ok(result)
    }

    pub fn securecrt_discovery_budget(&self) -> Duration {
        match self.transport.as_ref() {
            // A healthy Windows host can be inside one synchronous 1 s read.
            Transport::File { .. } => Duration::from_millis(1350),
            Transport::Tcp { .. } => Duration::from_millis(250),
        }
    }

    async fn file_lane(&self, state: &FileTransport, instance: &str) -> Arc<Mutex<()>> {
        let mut lanes = state.lanes.lock().await;
        // A caller or waiter retains its own Arc until the exchange ends.
        lanes.retain(|id, lane| id == instance || Arc::strong_count(lane) > 1);
        lanes
            .entry(instance.to_owned())
            .or_insert_with(|| Arc::new(Mutex::new(())))
            .clone()
    }

    async fn call_file(
        &self,
        method: &str,
        params: &Value,
        state: &FileTransport,
        origin: Option<&str>,
        exchange: &Exchange,
    ) -> Result<Value> {
        // A bound call must never fall back to the only OTHER online instance.
        let route = origin
            .or_else(|| params["session"].as_str())
            .or_else(|| params["attachment_id"].as_str());
        if let Some(key) = route {
            let (instance, _) = key.split_once('/').context(
                "unbound terminal handle; list and attach to an explicit instance first",
            )?;
            let directory = require_file_instance(&state.root, instance).await?;
            return self
                .exchange_file(method, params, state, instance, &directory, exchange)
                .await;
        }
        ensure!(
            params["capture_id"].is_null(),
            "unbound capture; original terminal session required"
        );
        let instances = self.file_instances(state).await?;
        ensure!(
            !instances.is_empty(),
            "Terminal bridge is not running; start its script inside the terminal process"
        );
        if method == "list_sessions" {
            let mut sessions = Vec::new();
            let mut errors = Vec::new();
            let mut capabilities = Vec::new();
            let mut active = Vec::new();
            // A process can leave a fresh heartbeat behind when its window closes.
            // Reserve time to return other live instances within the original budget.
            let remaining = exchange.deadline.saturating_duration_since(Instant::now());
            let per_host = remaining.saturating_sub((remaining / 5).min(Duration::from_millis(45)));
            let cutoff = (Instant::now() + per_host).min(exchange.deadline);
            let calls = instances.iter().map(|(instance, dir)| async move {
                // Each native request must see the actual discovery budget.
                // A nested default RPC timeout would authorize late replies.
                let probe = Exchange::new(cutoff);
                let reply = timeout(
                    cutoff.saturating_duration_since(Instant::now()),
                    self.exchange_file(method, params, state, instance, dir, &probe),
                )
                .await;
                let expired = reply.as_ref().map_or(true, |r| {
                    r.as_ref()
                        .err()
                        .is_some_and(|e| e.to_string().contains("timeout"))
                });
                if expired {
                    self.counters.probe_timeouts.fetch_add(1, Ordering::Relaxed);
                    return (
                        instance.clone(),
                        Err(anyhow::anyhow!("instance discovery timed out")),
                    );
                }
                (
                    instance.clone(),
                    reply
                        .context("instance discovery timed out")
                        .and_then(|v| v),
                )
            });
            for (instance, result) in join_all(calls).await {
                match result {
                    Ok(value) => {
                        active.push(instance.clone());
                        if let Some(items) = value["sessions"].as_array() {
                            for row in items {
                                if row["id"]
                                    .as_str()
                                    .and_then(|id| id.split_once('/'))
                                    .is_some_and(|(prefix, rest)| {
                                        prefix == instance && !rest.is_empty()
                                    })
                                {
                                    sessions.push(row.clone());
                                } else {
                                    errors.push(json!({"instance":instance, "error":"stale_session: inconsistent discovery identity"}));
                                }
                            }
                        }
                        if let Some(items) = value["capabilities"].as_array() {
                            for item in items {
                                if !capabilities.contains(item) {
                                    capabilities.push(item.clone());
                                }
                            }
                        }
                        if let Some(items) = value["discovery"]["errors"]
                            .as_array()
                            .filter(|items| !items.is_empty())
                        {
                            errors.push(json!({"instance":instance,"error":"incomplete enumeration","count":items.len()}));
                        }
                    }
                    Err(error) => {
                        let reason = if error.to_string().contains("timed out") {
                            "instance discovery timed out"
                        } else {
                            crate::fault::code(&error.to_string())
                        };
                        errors.push(json!({"instance":instance,"error":reason}))
                    }
                }
            }
            return Ok(
                json!({"bridge_instance":"aggregated","enumeration":"instance_registry",
                "sessions":sessions,"capabilities":capabilities,
                "discovery":{"method":"instance_registry","instances":active,"errors":errors}}),
            );
        }
        if method == "ping" {
            let (instance, dir) = &instances[0];
            let mut value = self
                .call_file_instance(method, params, state, instance, dir)
                .await?;
            value["instances"] = json!(instances.iter().map(|(id, _)| id).collect::<Vec<_>>());
            return Ok(value);
        }
        anyhow::bail!(
            "unbound terminal operation: an explicit original session or attachment is required"
        )
    }

    async fn call_file_instance(
        &self,
        method: &str,
        params: &Value,
        state: &FileTransport,
        instance: &str,
        ipc_dir: &Path,
    ) -> Result<Value> {
        let limit = Duration::from_millis(self.config.request_timeout_ms);
        let exchange = Exchange::new(Instant::now() + limit);
        timeout(
            limit,
            self.exchange_file(method, params, state, instance, ipc_dir, &exchange),
        )
        .await
        .context("bridge timeout: inspect the original request")?
    }

    // A retained capability bit alone cannot prove which host still owns
    // this generation. Check a fresh registration at the head of the lane.
    async fn checked_origin(&self, state: &FileTransport, instance: &str) -> Result<()> {
        let pid = self
            .features
            .lock()
            .await
            .get(instance)
            .and_then(|f| f.host_pid)
            .filter(|pid| *pid > 0)
            .context("target_unverified: missing native process identity")?;
        let registrations = self.registrations(state).await?;
        let mut candidates = registrations
            .iter()
            .filter(|r| r.state == "ready" && r.frame["host_pid"] == pid);
        let original = candidates
            .next()
            .context("target_changed: native registration was lost")?;
        ensure!(
            original.id == instance
                && candidates.next().is_none()
                && original.frame["backend"] == "securecrt"
                && original.frame["script_engine"] == "JScript"
                && original.frame["bridge_version"] == env!("CARGO_PKG_VERSION")
                && crate::support::source_matches(&original.frame) == Some(true),
            "target_changed: inconsistent or duplicate native process registration"
        );
        Ok(())
    }

    async fn exchange_file(
        &self,
        method: &str,
        params: &Value,
        state: &FileTransport,
        instance: &str,
        ipc_dir: &Path,
        exchange: &Exchange,
    ) -> Result<Value> {
        let lane = self.file_lane(state, instance).await;
        let _guard = lane.lock().await;
        if method == "checked_begin" {
            self.checked_origin(state, instance).await?;
        }
        // A disappearing native instance is never recreated by the caller.
        let id = Uuid::new_v4().to_string();
        let request = ipc_dir.join(format!("{id}.request.json"));
        let temporary = ipc_dir.join(format!(".{id}.request.tmp"));
        let response_path = ipc_dir.join(format!("{id}.response.json"));
        let bytes = self.request(method, params, &id, exchange)?;
        crate::reject_symlink(ipc_dir)?;
        let mut pending =
            tokio::task::spawn_blocking(move || PendingFile::prepare(temporary, &bytes)).await??;
        exchange.remaining_ms()?;
        exchange.published.store(true, Ordering::Release);
        if let Err(error) = fs::rename(&pending.path, &request).await {
            exchange.published.store(false, Ordering::Release);
            return Err(error.into());
        }
        pending.path = request;
        pending.remove = matches!(method, "list_sessions" | "ping");
        if pending.remove {
            pending.probe = Some(ProbeReply {
                path: response_path.clone(),
                instance: instance.to_owned(),
                id: id.clone(),
                cleanup_slots: state.cleanup_slots.clone(),
            });
        }
        self.counters.connects.fetch_add(1, Ordering::Relaxed);
        let deadline = exchange.deadline;
        let published = Instant::now();
        let mut poll_delay_ms = 1;
        loop {
            match read_ipc(
                &response_path,
                deadline.saturating_duration_since(Instant::now()),
            )
            .await
            {
                Ok(bytes) => {
                    pending.remove = false;
                    ensure!(bytes.len() <= MAX_FRAME, "oversized bridge frame");
                    let response: Value = serde_json::from_slice(&bytes)
                        .context("invalid Terminal IPC response; exchange outcome unknown")?;
                    let _ = fs::remove_file(&response_path).await;
                    ensure!(
                        response["bridge_instance"].as_str() == Some(instance),
                        "Terminal IPC response came from the wrong bridge instance"
                    );
                    return self.finish_response(response, &id);
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(error.into()),
            }
            if Instant::now() >= deadline {
                return Err(anyhow::anyhow!(
                    "Terminal IPC timeout: outcome may be unknown; NEVER automatically replay a command"
                ));
            }
            // Fast replies need not pay a fixed 20 ms floor on every RPC.
            // Back off for native waits; poll only this response, never resend.
            let early = cfg!(windows) && published.elapsed() < Duration::from_millis(100);
            let delay = Duration::from_millis(poll_delay_ms)
                .min(deadline.saturating_duration_since(Instant::now()));
            if early {
                // On Windows a runtime timer can cost a whole scheduler tick
                // per exchange. Use a short sleeping worker only in this burst.
                // Never spin, change global resolution or block a runtime thread.
                tokio::task::spawn_blocking(move || std::thread::sleep(delay)).await?;
            } else {
                sleep(delay).await;
            }
            poll_delay_ms = (poll_delay_ms * 2).min(if early { 2 } else { 20 });
        }
    }

    fn finish_response(&self, response: Value, id: &str) -> Result<Value> {
        ensure!(
            response["protocol_version"].as_u64() == Some(PROTOCOL as u64),
            "bridge protocol mismatch: upgrade and restart adapter"
        );
        ensure!(response["id"] == id, "bridge response ID mismatch");
        ensure!(
            response["bridge_instance"].is_string(),
            "missing bridge identity"
        );
        let ok = response["ok"]
            .as_bool()
            .context("invalid bridge response status")?;
        if !ok {
            ensure!(
                response["result"].is_null() && response["error"].is_string(),
                "invalid negative bridge response"
            );
            return Err(BridgeFault {
                message: format!(
                    "bridge rejected request: {}",
                    crate::fault::code(response["error"].as_str().unwrap_or_default())
                ),
                sent: response["sent"].as_bool(),
            }
            .into());
        }
        ensure!(
            response["error"].is_null(),
            "conflicting bridge response status"
        );
        let mut result = response["result"].clone();
        if let Some(object) = result.as_object_mut() {
            object
                .entry("bridge_instance")
                .or_insert_with(|| response["bridge_instance"].clone());
            ensure!(
                object["bridge_instance"] == response["bridge_instance"],
                "bridge instance mismatch: response identity changed"
            );
        }
        Ok(result)
    }
}

#[cfg(all(test, windows))]
mod file_read_tests {
    use super::*;
    use std::os::windows::fs::OpenOptionsExt;

    #[tokio::test]
    async fn sharing_lock_retries_only_the_original_read() {
        let path = std::env::temp_dir().join(format!("mcp-read-{}.json", Uuid::new_v4()));
        std::fs::write(&path, b"original-response").unwrap();
        let held = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&path)
            .unwrap();
        let task_path = path.clone();
        let reading =
            tokio::spawn(async move { read_ipc(&task_path, Duration::from_secs(1)).await });
        sleep(Duration::from_millis(60)).await;
        assert!(!reading.is_finished());
        drop(held);
        assert_eq!(reading.await.unwrap().unwrap(), b"original-response");
        let held = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&path)
            .unwrap();
        assert!(read_ipc(&path, Duration::from_millis(30)).await.is_err());
        drop(held);
        std::fs::remove_file(path).unwrap();
    }
}

#[cfg(test)]
mod transport_tests {
    use super::*;

    #[test]
    fn temporary_publication_is_exclusive_bounded_and_cleanup_is_scoped() {
        let root = std::env::temp_dir().join(format!("mcp-frames-{}", Uuid::new_v4()));
        std::fs::create_dir(&root).unwrap();
        let path = root.join("temporary");
        let pending = PendingFile::prepare(path.clone(), b"first").unwrap();
        assert!(PendingFile::prepare(path.clone(), b"second").is_err());
        assert_eq!(bounded_frame(&path).unwrap(), b"first");
        #[cfg(unix)]
        {
            let link = root.join("link");
            std::os::unix::fs::symlink(&path, &link).unwrap();
            assert!(bounded_frame(&link).is_err());
            std::fs::remove_file(&link).unwrap();
            std::fs::hard_link(&path, &link).unwrap();
            assert!(bounded_frame(&path).is_err());
            std::fs::remove_file(&link).unwrap();
        }
        std::fs::write(&path, vec![b'x'; MAX_FRAME + 1]).unwrap();
        assert!(bounded_frame(&path).is_err());
        drop(pending);
        assert!(!path.exists());
        assert!(bounded_frame(&root).is_err());
        std::fs::remove_dir(&root).unwrap();
    }

    #[test]
    fn malformed_negative_envelopes_cannot_prove_non_delivery() {
        let config = BridgeConfig::default();
        let secret = BridgeSecret {
            host: config.host.clone(),
            port: config.port,
            token: "local-fixture".into(),
            max_request_bytes: MAX_FRAME,
            ipc_dir: None,
        };
        let bridge = BridgeClient::new(config, secret).unwrap();
        for (ok, result) in [
            (json!("false"), Value::Null),
            (Value::Null, Value::Null),
            (json!(false), json!({"sent":true})),
        ] {
            let response = json!({"protocol_version":PROTOCOL,"id":"req","ok":ok,
                "bridge_instance":"fixture","result":result,"error":"busy","sent":false});
            let error = bridge.finish_response(response, "req").unwrap_err();
            assert!(error.downcast_ref::<BridgeFault>().is_none());
        }
    }

    #[tokio::test]
    async fn queue_timeout_has_no_publication_and_a_lost_response_is_unknown() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let config = BridgeConfig {
            port: listener.local_addr().unwrap().port(),
            ..Default::default()
        };
        let secret = BridgeSecret {
            host: config.host.clone(),
            port: config.port,
            token: "fixture-only".into(),
            max_request_bytes: MAX_FRAME,
            ipc_dir: None,
        };
        let client = BridgeClient::new(config, secret).unwrap();
        let Transport::Tcp { lanes } = client.transport.as_ref() else {
            unreachable!()
        };
        let held = lanes[0].lock().await;
        let invoke = || {
            client.rpc(
                "prepare_and_begin",
                json!({}),
                None,
                Some(Duration::from_millis(100)),
                None,
            )
        };
        let rejected = invoke().await.unwrap_err();
        assert_eq!(crate::fault::details(&rejected)["sent"], false);
        assert_eq!(
            crate::fault::details(&rejected)["error_code"],
            "dispatch_timeout"
        );
        assert_eq!(client.metrics()["connections_opened"], 0);
        drop(held);
        let lost = invoke().await.unwrap_err();
        assert_eq!(crate::fault::details(&lost)["sent"], Value::Null);
        assert_eq!(
            crate::fault::details(&lost)["error_code"],
            "dispatch_timeout_unknown"
        );
        assert_eq!(client.metrics()["connections_opened"], 1);
    }

    #[tokio::test]
    async fn discovery_deadline_counts_one_failed_rpc_without_replay() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let config = BridgeConfig {
            port: listener.local_addr().unwrap().port(),
            request_timeout_ms: 5000,
            ..BridgeConfig::default()
        };
        let secret = BridgeSecret {
            host: config.host.clone(),
            port: config.port,
            token: "fixture-only".into(),
            max_request_bytes: MAX_FRAME,
            ipc_dir: None,
        };
        let client = BridgeClient::new(config, secret).unwrap();
        // The listener never replies. The shorter read-only discovery budget
        // must be charged to the transport, including the elapsed time.
        let error = client
            .probe_sessions(Duration::from_millis(80))
            .await
            .unwrap_err();
        assert!(error.to_string().contains("probe timed out"));
        let stats = client.metrics();
        assert_eq!(stats["bridge_rpc_calls"], 1);
        assert_eq!(stats["bridge_rpc_failures"], 1);
        assert_eq!(stats["bridge_rpc_timeouts"], 1);
        assert!(stats["bridge_rpc_total_us"].as_u64().unwrap() >= 70_000);
        assert_eq!(stats["automatic_replay"], false);
    }

    #[tokio::test]
    async fn ipc_lanes_preserve_waiters_but_release_unused_instances() {
        let root = std::env::temp_dir().join(format!("lane-test-{}", Uuid::new_v4()));
        let secret = BridgeSecret {
            host: "127.0.0.1".into(),
            port: 8765,
            token: "fixture-only".into(),
            max_request_bytes: MAX_FRAME,
            ipc_dir: None,
        };
        let client = BridgeClient::new_file(BridgeConfig::default(), secret, root).unwrap();
        let Transport::File { state } = client.transport.as_ref() else {
            unreachable!()
        };
        let a = client.file_lane(state, "a").await;
        let guard = a.lock().await;
        for i in 0..100 {
            drop(client.file_lane(state, &format!("other-{i}")).await);
        }
        let also_a = client.file_lane(state, "a").await;
        assert!(Arc::ptr_eq(&a, &also_a));
        assert!(also_a.try_lock().is_err());
        assert_eq!(state.lanes.lock().await.len(), 1);
        drop(guard);
        let error = client
            .call("poll", json!({"capture_id": "no-origin"}))
            .await
            .unwrap_err();
        assert!(error.to_string().contains("unbound capture"));
        assert_eq!(client.metrics()["connections_opened"], 0);
    }
}

#[cfg(test)]
mod capture_log_tests {
    use super::*;
    #[tokio::test]
    async fn capture_paths_are_bound_to_the_exact_instance_and_job() {
        let root = std::env::temp_dir().join(format!("capture-root-{}", Uuid::new_v4()));
        let instance = Uuid::new_v4().to_string();
        let id = Uuid::new_v4().to_string();
        let directory = root.join("instances").join(&instance);
        fs::create_dir_all(&directory).await.unwrap();
        let owned = directory.join(format!("{id}.capture.raw"));
        fs::write(&owned, b"owned output").await.unwrap();
        let secret = BridgeSecret {
            host: "127.0.0.1".into(),
            port: 8765,
            token: "fixture-only".into(),
            max_request_bytes: MAX_FRAME,
            ipc_dir: Some(root.to_string_lossy().into_owned()),
        };
        let client = BridgeClient::new_file(BridgeConfig::default(), secret, root.clone()).unwrap();
        let session = format!("{instance}/session/1");
        assert_eq!(
            client
                .capture_log_path(&session, &id, &owned.to_string_lossy())
                .await
                .unwrap(),
            owned
        );
        assert!(
            client
                .capture_log_path(
                    &session,
                    &Uuid::new_v4().to_string(),
                    &owned.to_string_lossy()
                )
                .await
                .is_err()
        );
        assert!(
            client
                .capture_log_path(&Uuid::new_v4().to_string(), &id, &owned.to_string_lossy())
                .await
                .is_err()
        );
        assert!(
            client
                .capture_log_path(
                    &session,
                    &id,
                    &root.join("private-secret").to_string_lossy()
                )
                .await
                .is_err()
        );
        #[cfg(unix)]
        {
            fs::remove_file(&owned).await.unwrap();
            let outside = root.join("unrelated-file");
            fs::write(&outside, b"unrelated").await.unwrap();
            std::os::unix::fs::symlink(&outside, &owned).unwrap();
            assert!(
                client
                    .capture_log_path(&session, &id, &owned.to_string_lossy())
                    .await
                    .is_err()
            );
            assert_eq!(fs::read(&outside).await.unwrap(), b"unrelated");
        }
        fs::remove_dir_all(root).await.unwrap();
    }
}
