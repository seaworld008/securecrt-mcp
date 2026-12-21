//! Authenticated Bridge transport for SecureCRT TCP and Xshell file IPC.
use crate::config::{BridgeConfig, BridgeSecret, MAX_FRAME, PROTOCOL};
use crate::fault::BridgeFault;
use anyhow::{Context, Result, ensure};
use futures::{StreamExt, TryStreamExt, future::join_all, stream};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    hash::{Hash, Hasher},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tokio::{
    fs,
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::TcpStream,
    sync::{Mutex, OnceCell},
    time::{sleep, timeout},
};
use uuid::Uuid;

// Windows native writers briefly deny shared reads while publishing a file.
// Retry only the same read, never the command/request that produced it.
async fn read_ipc(path: &Path, budget: Duration) -> std::io::Result<Vec<u8>> {
    let deadline = Instant::now() + budget;
    loop {
        match fs::read(path).await {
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

async fn read_registration(dir: PathBuf, until: Instant) -> Result<Option<(String, PathBuf)>> {
    let ready = dir.join("ready.json");
    let mut first = true;
    loop {
        let remaining = until.saturating_duration_since(Instant::now());
        match read_ipc(&ready, remaining).await {
            Ok(bytes) => {
                if let Ok(value) = serde_json::from_slice::<Value>(&bytes) {
                    let Some(id) = value["bridge_instance"].as_str() else {
                        return Ok(None);
                    };
                    let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis() as u64;
                    let stamp = value["last_poll_ms"]
                        .as_u64()
                        .or(value["started_ms"].as_u64());
                    let valid = dir.file_name() == Some(std::ffi::OsStr::new(id))
                        && value["protocol_version"].as_u64() == Some(PROTOCOL as u64)
                        && stamp.is_some_and(|t| now.abs_diff(t) <= 5000);
                    return Ok(valid.then(|| (id.to_owned(), dir)));
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
        if Instant::now() >= until {
            return Ok(None);
        }
        if first {
            first = false;
            let fresh = fs::metadata(&dir)
                .await
                .ok()
                .and_then(|d| d.modified().ok())
                .and_then(|t| t.elapsed().ok())
                .is_some_and(|d| d <= Duration::from_secs(5));
            if !fresh {
                return Ok(None);
            }
            if let Ok(status) = fs::read(dir.join("status.json")).await {
                if serde_json::from_slice::<Value>(&status).is_ok_and(|v| v["state"] == "stopped") {
                    return Ok(None);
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
    let ready = directory.join("ready.json");
    let deadline = Instant::now() + Duration::from_millis(300);
    loop {
        match read_ipc(&ready, deadline.saturating_duration_since(Instant::now())).await {
            Ok(bytes) => {
                if let Ok(value) = serde_json::from_slice::<Value>(&bytes) {
                    let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis() as u64;
                    ensure!(
                        value["bridge_instance"].as_str() == Some(instance)
                            && value["protocol_version"].as_u64() == Some(PROTOCOL as u64)
                            && value["last_poll_ms"]
                                .as_u64()
                                .is_some_and(|time| now.abs_diff(time) <= 5000),
                        "bound terminal instance is offline or changed; never route to another instance"
                    );
                    return Ok(directory);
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

#[derive(Clone)]
pub struct BridgeClient {
    config: Arc<BridgeConfig>,
    secret: Arc<BridgeSecret>,
    transport: Arc<Transport>,
    fast: Arc<OnceCell<bool>>,
    native_log: Arc<OnceCell<bool>>,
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
                }),
            },
        ))
    }

    fn build(config: BridgeConfig, secret: BridgeSecret, transport: Transport) -> Self {
        Self {
            config: Arc::new(config),
            secret: Arc::new(secret),
            transport: Arc::new(transport),
            fast: Arc::new(OnceCell::new()),
            native_log: Arc::new(OnceCell::new()),
            client_id: Arc::new(Uuid::new_v4().to_string()),
            counters: Arc::new(Counters::default()),
        }
    }

    pub async fn supports_fast(&self) -> Result<bool> {
        Ok(*self
            .fast
            .get_or_try_init(|| async {
                let info = self.call("ping", json!({})).await?;
                let native_log = matches!(self.transport.as_ref(), Transport::File { .. })
                    && info["capabilities"]
                        .as_array()
                        .is_some_and(|c| c.iter().any(|v| v == "native_log_capture"));
                let _ = self.native_log.set(native_log);
                Ok::<bool, anyhow::Error>(
                    info["capabilities"]
                        .as_array()
                        .is_some_and(|c| c.iter().any(|v| v == "poll_bulk")),
                )
            })
            .await?)
    }
    pub async fn supports_native_log(&self) -> Result<bool> {
        self.supports_fast().await?;
        Ok(*self.native_log.get().unwrap_or(&false))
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
        let mut hosts = Vec::new();
        for (id, _) in self.file_instances(state).await? {
            let dir = require_file_instance(&state.root, &id).await?;
            let frame: Value = serde_json::from_slice(
                &read_ipc(&dir.join("ready.json"), Duration::from_millis(250)).await?,
            )?;
            ensure!(
                frame["bridge_instance"] == id,
                "bridge instance changed during discovery"
            );
            let pid = frame["host_pid"]
                .as_u64()
                .and_then(|n| u32::try_from(n).ok())
                .unwrap_or_default();
            hosts.push((id, pid));
        }
        Ok(hosts)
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
        self.rpc(method, params, None, None).await
    }

    pub async fn probe_sessions(&self, budget: Duration) -> Result<Value> {
        self.rpc("list_sessions", json!({}), None, Some(budget))
            .await
    }

    // Capture-only RPCs carry no session over the wire. Route them with
    // the original command's immutable session instead of a growing ID cache.
    pub async fn call_capture(&self, session: &str, method: &str, params: Value) -> Result<Value> {
        ensure!(
            matches!(method, "poll" | "poll_bulk" | "end" | "stream_write"),
            "invalid capture method"
        );
        self.rpc(method, params, Some(session), None).await
    }

    async fn rpc(
        &self,
        method: &str,
        params: Value,
        origin: Option<&str>,
        budget: Option<Duration>,
    ) -> Result<Value> {
        let started = Instant::now();
        self.counters.calls.fetch_add(1, Ordering::Relaxed);
        let limit = Duration::from_millis(self.config.request_timeout_ms);
        let limit = budget.map_or(limit, |b| b.min(limit));
        let deadline = started + limit;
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
                    self.call_tcp(method, params, lane, lanes).await
                }
                Transport::File { state } => {
                    self.call_file(method, &params, state, origin, deadline)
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
        result
    }

    fn request(&self, method: &str, params: &Value, id: &str) -> Result<Vec<u8>> {
        let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis() as u64;
        let value = json!({"protocol_version":PROTOCOL,"id":id,"token":self.secret.token,"client_id":self.client_id,
            "keep_alive":true,"deadline_ms":now+self.config.request_timeout_ms,"method":method,"params":params});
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
        let mut bytes = self.request(method, &params, &id)?;
        bytes.push(b'\n');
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
        let persistent = response["persistent"].as_bool() == Some(true);
        let result = self.finish_response(response, &id);
        if result.is_ok() && persistent && connection.reader.buffer().is_empty() {
            connection.used = Instant::now();
            *guard = Some(connection);
        }
        result
    }

    async fn file_instances(&self, state: &FileTransport) -> Result<Vec<(String, PathBuf)>> {
        let mut entries = match fs::read_dir(state.root.join("instances")).await {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(error.into()),
        };
        let mut directories = Vec::new();
        while let Some(entry) = entries.next_entry().await? {
            if entry.file_type().await?.is_dir() {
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
            .map(|path| read_registration(path, until))
            .buffer_unordered(16)
            .try_filter_map(|entry| async move { Ok(entry) })
            .try_collect()
            .await?;
        result.sort_by(|left, right| left.0.cmp(&right.0));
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
        deadline: Instant,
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
                .call_file_instance(method, params, state, instance, &directory)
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
            let remaining = deadline.saturating_duration_since(Instant::now());
            let per_host = remaining.saturating_sub((remaining / 5).min(Duration::from_millis(45)));
            let calls = instances.iter().map(|(instance, dir)| async move {
                let reply = timeout(
                    per_host,
                    self.call_file_instance(method, params, state, instance, dir),
                )
                .await;
                if reply.is_err() {
                    self.counters.probe_timeouts.fetch_add(1, Ordering::Relaxed);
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
                            sessions.extend(items.iter().cloned());
                        }
                        if let Some(items) = value["capabilities"].as_array() {
                            for item in items {
                                if !capabilities.contains(item) {
                                    capabilities.push(item.clone());
                                }
                            }
                        }
                        if let Some(items) = value["discovery"]["errors"].as_array() {
                            errors.extend(items.iter().cloned());
                        }
                    }
                    Err(error) => {
                        errors.push(json!({"instance":instance,"error":error.to_string()}))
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
        let [(instance, directory)] = instances.as_slice() else {
            anyhow::bail!(
                "Terminal instance route is ambiguous; use a session or attachment returned by connector_list/connector_open"
            );
        };
        self.call_file_instance(method, params, state, instance, directory)
            .await
    }

    async fn call_file_instance(
        &self,
        method: &str,
        params: &Value,
        state: &FileTransport,
        instance: &str,
        ipc_dir: &Path,
    ) -> Result<Value> {
        let lane = self.file_lane(state, instance).await;
        let _guard = lane.lock().await;
        fs::create_dir_all(ipc_dir).await?;
        let id = Uuid::new_v4().to_string();
        let request = ipc_dir.join(format!("{id}.request.json"));
        let temporary = ipc_dir.join(format!(".{id}.request.tmp"));
        let response_path = ipc_dir.join(format!("{id}.response.json"));
        fs::write(&temporary, self.request(method, params, &id)?).await?;
        fs::rename(&temporary, &request).await?;
        self.counters.connects.fetch_add(1, Ordering::Relaxed);
        let deadline = Instant::now() + Duration::from_millis(self.config.request_timeout_ms);
        let mut poll_delay_ms = 1;
        loop {
            match read_ipc(
                &response_path,
                deadline.saturating_duration_since(Instant::now()),
            )
            .await
            {
                Ok(bytes) => {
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
            sleep(Duration::from_millis(poll_delay_ms)).await;
            poll_delay_ms = (poll_delay_ms * 2).min(20);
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
        if response["ok"].as_bool() != Some(true) {
            return Err(BridgeFault {
                message: format!("bridge rejected request: {}", response["error"]),
                sent: response["sent"].as_bool(),
            }
            .into());
        }
        let mut result = response["result"].clone();
        if let Some(object) = result.as_object_mut() {
            object
                .entry("bridge_instance")
                .or_insert_with(|| response["bridge_instance"].clone());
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
