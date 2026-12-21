//! Backend-neutral connector sessions.
//!
//! The MCP surface is intentionally backend-neutral. SecureCRT and Xshell
//! reuse an in-process screen bridge; OpenSSH owns a local persistent process.

use crate::digest::sha256_hex;
use crate::model::CaptureMode;
use anyhow::{Context, Result, anyhow, ensure};
use base64::Engine as _;
use portable_pty::{CommandBuilder, MasterPty, PtySize, native_pty_system};
use rmcp::schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, VecDeque},
    io::{Read, Write},
    process::Stdio,
    sync::{
        Arc, Mutex as StdMutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Instant,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    process::{Child, ChildStdin, ChildStdout, Command},
    sync::{Mutex, Notify},
    time::{Duration, timeout},
};
use uuid::Uuid;

mod exec;
mod input;
mod security;
pub(crate) mod transfer;
use exec::run_exec;

const MAX_OUTPUT: usize = 1_048_576;
const MAX_PAGE: usize = 65_536;
const MAX_SESSIONS: usize = 128;
const MAX_COMMANDS: usize = 32;
const MAX_OPERATIONS: usize = 4096;

#[derive(Debug, Clone, Copy, Deserialize, Serialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ConnectorBackend {
    Securecrt,
    Openssh,
    Xshell,
}

#[derive(Debug, Clone, Copy, Deserialize, Serialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ConnectorMode {
    Exec,
    Pty,
}

#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ConnectorOpenParams {
    pub backend: ConnectorBackend,
    /// Desktop: use the exact target returned by connector_list. OpenSSH: SSH alias or destination. Never a tab index.
    pub target: String,
    pub config_path: Option<String>,
    /// Use exec for a desktop tab. pty is OpenSSH only. observe is not a public open mode.
    pub mode: ConnectorMode,
    pub rows: Option<u16>,
    pub cols: Option<u16>,
}

#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ConnectorSessionParams {
    /// Use session_id returned by connector_open, not a desktop discovery target.
    pub session_id: String,
}

#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ConnectorStatusParams {
    pub session_id: Option<String>,
    pub command_id: Option<String>,
    /// Retrieve the original command receipt in this process without resending.
    pub operation_id: Option<String>,
    /// Optional disambiguation when looking up an operation_id shared by multiple backends.
    pub backend: Option<ConnectorBackend>,
}

#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ConnectorAcknowledgeParams {
    pub session_id: String,
    pub confirmed_idle: bool,
    /// Required by screen-backed connectors after a fresh screen inspection.
    pub screen_token: Option<String>,
    pub expected_prompt: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ConnectorInterruptParams {
    pub session_id: Option<String>,
    pub command_id: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ConnectorScreenParams {
    pub session_id: String,
    /// Return only context and a fresh recovery token, omitting screen history.
    pub context_only: Option<bool>,
    /// Return trailing lines (1..200), excluding blank screen padding below the cursor.
    pub tail_lines: Option<usize>,
    /// UTF-8 byte limit for returned screen text (4..65536).
    pub max_bytes: Option<usize>,
}

#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ConnectorRestorePromptParams {
    pub session_id: String,
    pub confirmed_idle: bool,
    pub screen_token: String,
    pub expected_prompt: String,
}

#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ConnectorHeartbeatParams {
    /// Use session_id returned by connector_open, not a desktop discovery target.
    pub session_id: String,
}

#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ConnectorExecParams {
    /// Use session_id returned by connector_open, not a desktop discovery target.
    pub session_id: String,
    pub command: String,
    /// Optional one-use identity and screen check from connector_verify_target. Requires POSIX SecureCRT.
    pub expected_target: Option<crate::execution::target::ExpectedTarget>,
    /// Screen-backed capture mode. OpenSSH exec always uses its marker mode.
    pub mode: Option<CaptureMode>,
    pub expected_prompt: Option<String>,
    pub wait_for: Option<String>,
    pub operation_id: Option<String>,
    /// Execution deadline in ms. See connector_doctor for effective backend limits.
    pub timeout_ms: Option<u64>,
    /// Response wait, 0..60000 ms. Short waits leave the original job running.
    pub wait_ms: Option<u64>,
    /// First page, 4..65536 bytes. Continue with connector_read and next_cursor.
    pub max_bytes: Option<usize>,
    /// Opt-in Windows SecureCRT/Xshell POSIX acceleration. A private temporary log
    /// contains command echo and output; existing session logging is preserved.
    pub prefer_native_log: Option<bool>,
}

#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ConnectorReadParams {
    pub command_id: String,
    pub cursor: Option<u64>,
    pub max_bytes: Option<usize>,
    pub wait_ms: Option<u64>,
}

#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ConnectorWriteParams {
    pub session_id: String,
    pub text: String,
    pub append_enter: Option<bool>,
}

#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ConnectorResizeParams {
    pub session_id: String,
    pub rows: u16,
    pub cols: u16,
}

#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ConnectorBatchParams {
    /// Use session_id returned by connector_open, not a desktop discovery target.
    pub session_id: String,
    pub commands: Vec<String>,
    /// Stable caller identity for retrying the same batch without replaying
    /// commands that already reached the remote shell.
    pub operation_id: Option<String>,
    /// stop (default) or continue after a confirmed nonzero exit. Unknown
    /// outcomes always stop the batch.
    pub on_error: Option<String>,
    pub timeout_ms: Option<u64>,
    /// Explicit native-log preference for this batch; Windows SecureCRT/Xshell
    /// POSIX only. Includes command echo/output on local disk; defaults off.
    pub prefer_native_log: Option<bool>,
}

struct RingBuffer {
    bytes: VecDeque<u8>,
    start: u64,
    closed: bool,
    reason: Option<String>,
}

impl RingBuffer {
    fn new() -> Self {
        Self {
            bytes: VecDeque::new(),
            start: 0,
            closed: false,
            reason: None,
        }
    }

    fn append(&mut self, data: &[u8]) {
        self.bytes.extend(data.iter().copied());
        while self.bytes.len() > MAX_OUTPUT {
            self.bytes.pop_front();
            self.start += 1;
        }
    }

    fn close(&mut self, reason: impl Into<String>) {
        self.closed = true;
        self.reason = Some(reason.into());
    }

    fn page(&self, cursor: u64, max: usize) -> Value {
        let requested = cursor;
        let actual = cursor.max(self.start);
        let offset = (actual - self.start) as usize;
        let bytes: Vec<u8> = self.bytes.iter().skip(offset).take(max).copied().collect();
        let next = if offset + bytes.len() < self.bytes.len() || !self.closed {
            Some(actual + bytes.len() as u64)
        } else {
            None
        };
        payload(
            bytes,
            json!({
                "cursor": actual,
                "next_cursor": next,
                "gap": requested < self.start,
                "dropped_bytes": self.start.saturating_sub(requested),
                "retained_bytes": self.bytes.len(),
                "state": if self.closed { "completed" } else { "running" },
                "reason": self.reason,
            }),
        )
    }
}

struct PtyTransport {
    input: Arc<input::PtyInput>,
    master: Arc<StdMutex<Box<dyn MasterPty + Send>>>,
    child: Arc<StdMutex<Box<dyn portable_pty::Child + Send>>>,
    buffer: Arc<StdMutex<RingBuffer>>,
    notify: Arc<Notify>,
}

struct ExecTransport {
    stdin: Mutex<ChildStdin>,
    stdout: Mutex<BufReader<ChildStdout>>,
    child: Mutex<Child>,
    command_lock: Mutex<()>,
    unresolved: AtomicBool,
    // A partial write may leave a parser inside a quote or a data frame.
    // Operator acknowledgement cannot make that byte stream safe to reuse.
    write_pending: AtomicBool,
}

enum SessionTransport {
    Exec(Arc<ExecTransport>),
    Pty(Arc<PtyTransport>),
}

struct Session {
    id: String,
    target: String,
    mode: ConnectorMode,
    created: Instant,
    transport: SessionTransport,
}

struct CommandRecord {
    session_id: String,
    operation_id: String,
    idle_acknowledged: bool,
    session_closed: bool,
    state: String,
    sent: Option<bool>,
    output: Vec<u8>,
    output_start: u64,
    exit_code: Option<i32>,
    truncated: bool,
    reason: String,
    created: Instant,
    finished: Option<Instant>,
    queue_wait_us: u64,
    first_byte_us: Option<u64>,
    native_read_count: u64,
    output_bytes: usize,
    transfer: Option<Value>,
    script: Option<crate::script::Receipt>,
}

impl CommandRecord {
    fn requires_idle_ack(&self) -> bool {
        self.state == "unknown" && !self.idle_acknowledged && !self.session_closed
    }
}

struct ExecOutcome {
    state: &'static str,
    sent: Option<bool>,
    output: Vec<u8>,
    exit_code: Option<i32>,
    truncated: bool,
    reason: String,
    queue_wait_us: u64,
    first_byte_us: Option<u64>,
    native_read_count: u64,
}

// Results are bounded by 128 batches, 20 children, and 1024 bytes per
// child's first page. Never hold the synchronous guard across an await.
type BatchLedger = Arc<StdMutex<HashMap<String, (String, Value)>>>;
struct PendingBatch {
    ledger: BatchLedger,
    id: String,
}

impl PendingBatch {
    fn update(&self, f: impl FnOnce(&mut Value)) {
        let mut ledger = self.ledger.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((_, receipt)) = ledger.get_mut(&self.id) {
            f(receipt);
        }
    }
}
impl Drop for PendingBatch {
    fn drop(&mut self) {
        self.update(|receipt| {
            if receipt["state"] == "running" {
                receipt["state"] = json!("stopped");
                receipt["action"] = json!("Caller disconnected. Look up pending_operation_id in this Engine before acting. No further children will start.");
            }
        });
    }
}

#[derive(Clone)]
pub struct ConnectorManager {
    sessions: Arc<Mutex<HashMap<String, Arc<Session>>>>,
    commands: Arc<Mutex<HashMap<String, CommandRecord>>>,
    operations: Arc<Mutex<HashMap<String, (String, String)>>>,
    batches: BatchLedger,
    closing: Arc<AtomicBool>,
    input_timeout: Duration,
    guard: security::DispatchGuard,
    changed: Arc<Notify>,
}

impl ConnectorManager {
    pub fn with_input_timeout(mut self, ms: u64) -> Self {
        self.input_timeout = Duration::from_millis(ms);
        self
    }

    pub fn new(policy: crate::policy::PolicyEngine, audit: crate::audit::AuditLog) -> Self {
        Self {
            sessions: Arc::new(Mutex::new(HashMap::new())),
            commands: Arc::new(Mutex::new(HashMap::new())),
            operations: Arc::new(Mutex::new(HashMap::new())),
            batches: Arc::default(),
            closing: Arc::default(),
            input_timeout: Duration::from_millis(
                crate::config::BridgeConfig::default().request_timeout_ms,
            ),
            guard: security::DispatchGuard::new(policy, audit),
            changed: Arc::new(Notify::new()),
        }
    }

    pub async fn list(&self) -> Result<Value> {
        let sessions = self.sessions.lock().await;
        let mut result = Vec::with_capacity(sessions.len());
        for session in sessions.values() {
            result.push(json!({
                "session_id": session.id,
                "backend": "openssh",
                "target": session.target,
                "mode": session.mode,
                "age_ms": session.created.elapsed().as_millis(),
                "capabilities": if session.mode == ConnectorMode::Pty {
                    json!(["stream", "pty", "resize", "interrupt", "screen_read"])
                } else {
                    json!(["exec", "batch", "batch_status", "exec_script", "upload", "download", "interrupt", "acknowledge"])
                },
            }));
        }
        Ok(json!({"sessions": result, "backend": "openssh"}))
    }

    pub async fn open(&self, p: ConnectorOpenParams) -> Result<Value> {
        ensure!(
            p.backend == ConnectorBackend::Openssh,
            "this manager only opens backend=openssh"
        );
        validate_target(&p.target)?;
        if let Some(path) = &p.config_path {
            ensure!(
                !path.is_empty() && path.len() <= 4096,
                "invalid config_path"
            );
        }
        let mut sessions = self.sessions.lock().await;
        ensure!(
            sessions.len() < MAX_SESSIONS,
            "session limit; close unused sessions"
        );
        let id = format!("openssh/{}", Uuid::new_v4());
        let transport = match p.mode {
            ConnectorMode::Exec => {
                SessionTransport::Exec(Arc::new(spawn_exec(&p.target, p.config_path.as_deref())?))
            }
            ConnectorMode::Pty => SessionTransport::Pty(Arc::new(spawn_pty(
                &p.target,
                p.config_path.as_deref(),
                p.rows.unwrap_or(40),
                p.cols.unwrap_or(160),
            )?)),
        };
        let session = Arc::new(Session {
            id: id.clone(),
            target: p.target,
            mode: p.mode,
            created: Instant::now(),
            transport,
        });
        sessions.insert(id.clone(), session.clone());
        Ok(json!({
            "session_id": id,
            "backend": "openssh",
            "target": session.target,
            "mode": session.mode,
            "rows": p.rows.unwrap_or(40),
            "cols": p.cols.unwrap_or(160),
            "persistent": true,
            "remote_termination_confirmed": false,
            "capabilities": if p.mode == ConnectorMode::Pty {
                json!(["stream", "pty", "resize", "interrupt", "screen_read"])
            } else {
                json!(["exec", "batch", "batch_status", "exec_script", "upload", "download", "interrupt", "acknowledge"])
            },
        }))
    }

    pub(crate) async fn require_destination(
        &self,
        session_id: &str,
        expected: Option<&str>,
    ) -> Result<()> {
        ensure!(
            session_id.starts_with("openssh/"),
            "unsupported_capability: requires an explicit OpenSSH exec session"
        );
        let session = self.session(session_id).await?;
        ensure!(
            session.mode == ConnectorMode::Exec,
            "unsupported_capability: a PTY cannot provide a reliable data channel"
        );
        ensure!(
            expected == Some(session.target.as_str()),
            "target_changed: expected_destination must match the original OpenSSH alias"
        );
        Ok(())
    }

    pub async fn exec(&self, p: ConnectorExecParams) -> Result<Value> {
        self.dispatch(p, None, None).await
    }
    pub(crate) async fn exec_script(
        &self,
        p: ConnectorExecParams,
        receipt: crate::script::Receipt,
    ) -> Result<Value> {
        self.dispatch(p, None, Some(receipt)).await
    }

    async fn dispatch(
        &self,
        p: ConnectorExecParams,
        transfer: Option<transfer::Plan>,
        script: Option<crate::script::Receipt>,
    ) -> Result<Value> {
        Self::require_open(&p.session_id)?;
        ensure!(
            p.expected_target.is_none(),
            "unsupported_capability: strict screen target unavailable for OpenSSH"
        );
        validate_command(&p.command)?;
        let max = p.max_bytes.unwrap_or(16_384);
        let op = p.operation_id.as_deref();
        crate::fault::check("max_bytes", max as u64, 4, MAX_PAGE as u64, "bytes", op)?;
        let timeout_ms = p.timeout_ms.unwrap_or(30_000);
        crate::fault::check("timeout_ms", timeout_ms, 100, 600_000, "ms", op)?;
        if let Some(wait) = p.wait_ms {
            crate::fault::check("wait_ms", wait, 0, 60000, "ms", op)?;
        }
        let operation_id = p.operation_id.unwrap_or_else(|| Uuid::new_v4().to_string());
        ensure!(
            !operation_id.is_empty()
                && operation_id.len() <= 128
                && operation_id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b)),
            "invalid operation_id"
        );
        let fingerprint = sha256_hex(serde_json::to_vec(&json!([
            p.session_id,
            p.command,
            transfer.is_some(),
            script,
            timeout_ms
        ]))?);
        let command_id = Uuid::new_v4().to_string();
        let transport = {
            let mut operations = self.operations.lock().await;
            if let Some((old, old_fingerprint)) = operations.get(&operation_id) {
                ensure!(
                    old_fingerprint == &fingerprint,
                    "operation_id conflict; nothing sent"
                );
                let old = old.clone();
                drop(operations);
                return self.wait_receipt(&old, p.wait_ms, max).await;
            }
            ensure!(
                operations.len() < MAX_OPERATIONS,
                "operation ledger limit; finish and inspect work before restarting"
            );
            let session = self.session(&p.session_id).await?;
            let SessionTransport::Exec(transport) = &session.transport else {
                return Err(anyhow!(
                    "connector session is PTY mode; use connector_stream_*"
                ));
            };
            ensure!(
                !transport.unresolved.load(Ordering::SeqCst),
                "session unresolved; inspect or close and reopen before sending"
            );
            // A repeat only retrieves its original receipt. Audit and reserve
            // exactly one new dispatch while holding the operation gate.
            self.guard
                .command(&p.session_id, &command_id, &p.command)
                .await?;
            // A close or an uncertain completion may have raced the audit.
            // Use the same lock order as close/metrics through reservation.
            let sessions = self.sessions.lock().await;
            ensure!(
                sessions.contains_key(&p.session_id),
                "unknown connector session: closed before dispatch; nothing sent"
            );
            let mut commands = self.commands.lock().await;
            ensure!(
                !self.closing.load(Ordering::Acquire),
                "client disconnected before dispatch; nothing sent"
            );
            ensure!(
                !commands
                    .values()
                    .any(|record| record.session_id == p.session_id
                        && (record.finished.is_none() || record.requires_idle_ack())),
                "busy: active or unresolved command on this SSH session"
            );
            if commands.len() >= MAX_COMMANDS {
                let oldest = commands
                    .iter()
                    .filter(|(_, r)| !r.requires_idle_ack())
                    .filter_map(|(id, r)| r.finished.map(|time| (id, time)))
                    .min_by_key(|(_, time)| *time)
                    .context("job cache full; inspect active or unresolved operations")?
                    .0
                    .clone();
                commands.remove(&oldest);
            }
            operations.insert(operation_id.clone(), (command_id.clone(), fingerprint));
            // Register before the first possible write. Cancellation of a caller
            // cannot erase the only evidence of a pending or completed send.
            commands.insert(
                command_id.clone(),
                CommandRecord {
                    session_id: p.session_id,
                    operation_id,
                    idle_acknowledged: false,
                    session_closed: false,
                    state: "running".into(),
                    sent: None,
                    output: vec![],
                    output_start: 0,
                    exit_code: None,
                    truncated: false,
                    reason: "dispatch pending".into(),
                    created: Instant::now(),
                    finished: None,
                    queue_wait_us: 0,
                    first_byte_us: None,
                    native_read_count: 0,
                    output_bytes: 0,
                    transfer: transfer.as_ref().map(transfer::Plan::pending),
                    script,
                },
            );
            transport.clone()
        };
        let manager = self.clone();
        let id = command_id.clone();
        tokio::spawn(async move {
            let mut outcome = if manager.closing.load(Ordering::Acquire) {
                ExecOutcome {
                    state: "rejected",
                    sent: Some(false),
                    output: vec![],
                    exit_code: None,
                    truncated: false,
                    reason: "client disconnected before dispatch; nothing sent".into(),
                    queue_wait_us: 0,
                    first_byte_us: None,
                    native_read_count: 0,
                }
            } else if let Some(plan) = transfer.as_ref() {
                // Only the typed transfer planner can supply a framed stdin
                // body. The plaintext, destination and exact command header
                // have all passed the normal policy and before-send audit.
                run_exec(&transport, &plan.frame(&p.command), timeout_ms).await
            } else {
                run_exec(&transport, &p.command, timeout_ms).await
            };
            let receipt = transfer.map(|plan| plan.finish(&mut outcome));
            if let Some(record) = manager.commands.lock().await.get_mut(&id) {
                record.state = outcome.state.into();
                record.sent = outcome.sent;
                record.output_bytes = outcome.output.len();
                record.output = outcome.output;
                record.exit_code = outcome.exit_code;
                record.truncated = outcome.truncated;
                record.reason = outcome.reason;
                record.finished = Some(Instant::now());
                record.queue_wait_us = outcome.queue_wait_us;
                record.first_byte_us = outcome.first_byte_us;
                record.native_read_count = outcome.native_read_count;
                record.transfer = receipt;
            }
            manager.changed.notify_waiters();
        });
        self.wait_receipt(&command_id, p.wait_ms, max).await
    }

    async fn wait_receipt(&self, id: &str, wait: Option<u64>, max: usize) -> Result<Value> {
        let until = wait.map(|ms| tokio::time::Instant::now() + Duration::from_millis(ms));
        loop {
            let changed = self.changed.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            let commands = self.commands.lock().await;
            let record = commands
                .get(id)
                .context("unknown connector command_id; never replay")?;
            if record.finished.is_some() || until.is_some_and(|t| tokio::time::Instant::now() >= t)
            {
                let mut value = command_value(id, record);
                value["output"] = command_page(id, record, 0, max)?;
                value["wait_budget_exhausted"] = json!(record.finished.is_none());
                return Ok(value);
            }
            drop(commands);
            if let Some(t) = until {
                let _ = tokio::time::timeout_at(t, changed).await;
            } else {
                changed.await;
            }
        }
    }

    pub async fn batch(&self, p: ConnectorBatchParams) -> Result<Value> {
        Self::require_open(&p.session_id)?;
        ensure!(
            !p.commands.is_empty() && p.commands.len() <= 20,
            "batch needs 1..20 commands"
        );
        let on_error = p.on_error.as_deref().unwrap_or("stop");
        ensure!(
            p.commands.iter().map(String::len).sum::<usize>() <= 32768,
            "batch input exceeds 32 KiB"
        );
        crate::fault::check(
            "timeout_ms",
            p.timeout_ms.unwrap_or(30_000),
            100,
            600_000,
            "ms",
            p.operation_id.as_deref(),
        )?;
        ensure!(
            ["stop", "continue"].contains(&on_error),
            "on_error must be stop or continue"
        );
        for command in &p.commands {
            validate_command(command)?;
            let decision = self.guard.policy.classify_command(command);
            ensure!(
                decision.decision == crate::policy::Decision::Allow,
                "{}",
                decision.reason
            );
        }
        let batch_id = p
            .operation_id
            .clone()
            .unwrap_or_else(|| Uuid::new_v4().to_string());
        ensure!(
            crate::fault::identifier(&batch_id),
            "invalid batch operation_id"
        );
        let fingerprint = sha256_hex(serde_json::to_vec(&p)?);
        {
            let mut ledger = self.batches.lock().unwrap_or_else(|e| e.into_inner());
            if let Some((hash, existing)) = ledger.get(&batch_id) {
                ensure!(*hash == fingerprint, "operation_id conflict; nothing sent");
                return Ok(existing.clone());
            }
            ensure!(
                ledger.len() < 128,
                "batch ledger full; inspect original receipts"
            );
            ledger.insert(batch_id.clone(), (fingerprint,json!({
                "batch_id":batch_id,"results":[],"state":"running","automatic_retry":false,"automatic_replay":false
            })));
        }
        let batch = PendingBatch {
            ledger: self.batches.clone(),
            id: batch_id.clone(),
        };
        let mut state = "completed";
        for (index, command) in p.commands.into_iter().enumerate() {
            let child = format!("batch-{}", sha256_hex(format!("{batch_id}:{index}")));
            batch.update(|v| v["pending_operation_id"] = json!(child));
            let result = match self
                .exec(ConnectorExecParams {
                    session_id: p.session_id.clone(),
                    command,
                    expected_target: None,
                    mode: None,
                    expected_prompt: None,
                    wait_for: None,
                    operation_id: Some(child),
                    timeout_ms: p.timeout_ms,
                    wait_ms: None,
                    max_bytes: Some(1024),
                    prefer_native_log: p.prefer_native_log,
                })
                .await
            {
                Ok(result) => result,
                Err(error) => crate::fault::details(&error),
            };
            let unknown_or_failed =
                result["state"] != "completed" || result["exit_code"].as_i64() != Some(0);
            batch.update(|v| {
                v["results"]
                    .as_array_mut()
                    .unwrap()
                    .push(json!({"index":index,"result":result}));
                v["pending_operation_id"] = Value::Null;
            });
            if unknown_or_failed && (result["state"] != "completed" || on_error == "stop") {
                state = "stopped";
                break;
            }
        }
        batch.update(|v| v["state"] = json!(state));
        self.batch_status(&batch_id)
    }

    pub fn batch_status(&self, id: &str) -> Result<Value> {
        self.batches
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(id)
            .map(|(_, v)| v.clone())
            .context("unknown batch_id in this Engine")
    }

    pub fn begin_shutdown(&self) {
        self.closing.store(true, Ordering::Release);
    }

    pub async fn drain_until(&self, until: tokio::time::Instant) {
        loop {
            let changed = self.changed.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            if !self
                .commands
                .lock()
                .await
                .values()
                .any(|record| record.finished.is_none())
                || tokio::time::timeout_at(until, changed).await.is_err()
            {
                break;
            }
        }
    }

    pub async fn read(&self, p: ConnectorReadParams) -> Result<Value> {
        let max = p.max_bytes.unwrap_or(16_384);
        crate::fault::check("max_bytes", max as u64, 4, MAX_PAGE as u64, "bytes", None)?;
        if let Some(wait_ms) = p.wait_ms {
            crate::fault::check("wait_ms", wait_ms, 0, 60000, "ms", None)?;
        }
        let until = tokio::time::Instant::now() + Duration::from_millis(p.wait_ms.unwrap_or(0));
        loop {
            let changed = self.changed.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            let page = self
                .read_once(&p.command_id, p.cursor.unwrap_or(0), max)
                .await?;
            if page["state"] != "running"
                || page["retained_bytes"] != 0
                || tokio::time::Instant::now() >= until
            {
                return Ok(page);
            }
            let _ = tokio::time::timeout_at(until, changed).await;
        }
    }

    pub async fn status(&self, p: ConnectorSessionParams) -> Result<Value> {
        let session = self.session(&p.session_id).await?;
        let (active, unresolved, reopen_required) = match &session.transport {
            SessionTransport::Exec(t) => {
                let active = self
                    .commands
                    .lock()
                    .await
                    .values()
                    .any(|r| r.session_id == p.session_id && r.finished.is_none());
                let unresolved = t.unresolved.load(Ordering::Acquire);
                (
                    active,
                    unresolved,
                    unresolved && t.write_pending.load(Ordering::Acquire),
                )
            }
            SessionTransport::Pty(t) => {
                let (active, unknown) = t.input.status();
                (active, unknown, unknown)
            }
        };
        Ok(
            json!({"session_id": session.id, "backend": "openssh", "target": session.target, "mode": session.mode,
                "active":active,"unresolved":unresolved,"requires_idle_ack":unresolved,"reopen_required":reopen_required,
                "identity_source":"explicit_destination","verified_shell_identity":null}),
        )
    }

    pub async fn owns_command(&self, id: &str) -> bool {
        if self.commands.lock().await.contains_key(id) {
            return true;
        }
        self.operations
            .lock()
            .await
            .values()
            .any(|(old, _)| old == id)
    }

    pub async fn command_status(&self, id: &str) -> Result<Value> {
        let commands = self.commands.lock().await;
        let record = commands
            .get(id)
            .ok_or_else(|| crate::fault::ExpiredReceipt {
                command_id: id.to_owned(),
                reason: "output_cache_capacity",
                operation_id: None,
            })?;
        Ok(command_value(id, record))
    }

    pub async fn operation_command(&self, operation: &str) -> Option<String> {
        self.operations
            .lock()
            .await
            .get(operation)
            .map(|(id, _)| id.clone())
    }

    pub async fn stream_read(&self, p: ConnectorReadParams) -> Result<Value> {
        let max = p.max_bytes.unwrap_or(16_384);
        crate::fault::check("max_bytes", max as u64, 4, MAX_PAGE as u64, "bytes", None)?;
        let session_id = p
            .command_id
            .strip_prefix("stream:")
            .unwrap_or(&p.command_id);
        let session = self.session(session_id).await?;
        let SessionTransport::Pty(transport) = &session.transport else {
            return Err(anyhow!("not a PTY session"));
        };
        let cursor = p.cursor.unwrap_or(0);
        let wait_ms = p.wait_ms.unwrap_or(1000);
        crate::fault::check("wait_ms", wait_ms, 0, 60000, "ms", None)?;
        let until = tokio::time::Instant::now() + Duration::from_millis(wait_ms);
        loop {
            let notify = transport.notify.notified();
            tokio::pin!(notify);
            notify.as_mut().enable();
            let value = {
                let buffer = transport
                    .buffer
                    .lock()
                    .map_err(|_| anyhow!("PTY buffer poisoned"))?;
                ensure!(
                    cursor <= buffer.start.saturating_add(buffer.bytes.len() as u64),
                    "invalid output cursor"
                );
                buffer.page(cursor, max)
            };
            if value["text"].as_str().is_some_and(|s| !s.is_empty())
                || !value["base64"].is_null()
                || value["state"] == "completed"
                || tokio::time::Instant::now() >= until
            {
                return Ok(value);
            }
            let _ = timeout(
                until.saturating_duration_since(tokio::time::Instant::now()),
                notify,
            )
            .await;
        }
    }

    pub async fn write(&self, p: ConnectorWriteParams) -> Result<Value> {
        validate_text(&p.text)?;
        self.guard.raw(&p.session_id, &p.text).await?;
        let session = self.session(&p.session_id).await?;
        let SessionTransport::Pty(transport) = &session.transport else {
            return Err(anyhow!("connector_write requires a PTY session"));
        };
        let text = if p.append_enter.unwrap_or(false) {
            format!("{}\r", p.text)
        } else {
            p.text
        };
        transport
            .input
            .send(text.into_bytes(), self.input_timeout, self.closing.clone())
            .await?;
        Ok(json!({"sent": true, "remote_termination_confirmed": false}))
    }

    pub async fn resize(&self, p: ConnectorResizeParams) -> Result<Value> {
        ensure!(p.rows > 0 && p.cols > 0, "invalid PTY size");
        let session = self.session(&p.session_id).await?;
        let SessionTransport::Pty(transport) = &session.transport else {
            return Err(anyhow!("connector_resize requires a PTY session"));
        };
        let master = transport.master.clone();
        tokio::task::spawn_blocking(move || {
            master
                .lock()
                .map_err(|_| anyhow!("PTY master poisoned"))?
                .resize(PtySize {
                    rows: p.rows,
                    cols: p.cols,
                    pixel_width: 0,
                    pixel_height: 0,
                })?;
            Ok::<_, anyhow::Error>(())
        })
        .await??;
        Ok(json!({"resized": true, "rows": p.rows, "cols": p.cols}))
    }

    pub async fn interrupt(&self, p: ConnectorSessionParams) -> Result<Value> {
        self.guard.interrupt(&p.session_id).await?;
        let session = self.session(&p.session_id).await?;
        match &session.transport {
            SessionTransport::Pty(transport) => {
                transport
                    .input
                    .send(vec![3], self.input_timeout, self.closing.clone())
                    .await?;
            }
            SessionTransport::Exec(transport) => {
                let _command = transport
                    .command_lock
                    .try_lock()
                    .context("busy: SSH command active")?;
                ensure!(
                    transport.unresolved.load(Ordering::SeqCst),
                    "exec interrupt requires an unresolved command"
                );
                ensure!(
                    !transport.write_pending.load(Ordering::Acquire),
                    "incomplete_write: inspect the original operation and reopen the transport"
                );
                let mut stdin = transport.stdin.lock().await;
                ensure!(
                    !self.closing.load(Ordering::Acquire),
                    "stale_session: closing before interrupt"
                );
                transport.write_pending.store(true, Ordering::Release);
                timeout(self.input_timeout, async {
                    stdin.write_all(&[3]).await?;
                    stdin.flush().await
                })
                .await
                .map_err(|_| input::unknown_write())?
                .map_err(|_| input::unknown_write())?;
                transport.write_pending.store(false, Ordering::Release);
            }
        }
        Ok(json!({"interrupt_sent": true, "remote_termination_confirmed": false}))
    }

    pub async fn acknowledge(&self, p: ConnectorAcknowledgeParams) -> Result<Value> {
        ensure!(
            p.confirmed_idle,
            "confirmed_idle must be true after inspecting the original session"
        );
        let session = self.session(&p.session_id).await?;
        let transport = match &session.transport {
            SessionTransport::Pty(t) => {
                let (active, unknown) = t.input.status();
                ensure!(!active, "busy: PTY input is active");
                ensure!(
                    !unknown,
                    "incomplete_write: inspect the original operation and reopen the PTY"
                );
                return Ok(
                    json!({"idle_acknowledged":true,"session_id":p.session_id,"remote_termination_confirmed":false}),
                );
            }
            SessionTransport::Exec(t) => t,
        };
        let _guard = transport
            .command_lock
            .try_lock()
            .context("busy: cannot acknowledge a running command")?;
        let mut commands = self.commands.lock().await;
        ensure!(
            !commands
                .values()
                .any(|c| c.session_id == p.session_id && c.finished.is_none()),
            "busy: cannot acknowledge active SSH work"
        );
        ensure!(
            !transport.write_pending.load(Ordering::Acquire),
            "incomplete_write: inspect the original operation and reopen the transport"
        );
        for record in commands.values_mut() {
            if record.session_id == p.session_id && record.requires_idle_ack() {
                record.idle_acknowledged = true;
            }
        }
        transport.unresolved.store(false, Ordering::SeqCst);
        Ok(
            json!({"idle_acknowledged": true, "session_id": p.session_id, "remote_termination_confirmed": false}),
        )
    }

    fn require_open(id: &str) -> Result<()> {
        ensure!(
            id.starts_with("openssh/"),
            "attachment_required: pass a desktop discovery target to connector_open, then use its returned session_id"
        );
        Ok(())
    }

    pub async fn close(&self, p: ConnectorSessionParams) -> Result<Value> {
        Self::require_open(&p.session_id)?;
        let session = {
            let mut sessions = self.sessions.lock().await;
            let mut commands = self.commands.lock().await;
            let session = sessions
                .remove(&p.session_id)
                .context("unknown connector session: use the session_id from connector_open")?;
            // Closing makes idle acknowledgement impossible. Preserve outcome
            // and operation ID, but don't pin a dead session in the page cache.
            for record in commands
                .values_mut()
                .filter(|c| c.session_id == p.session_id)
            {
                record.session_closed = true;
            }
            session
        };
        match &session.transport {
            SessionTransport::Exec(transport) => {
                let _ = transport.child.lock().await.kill().await;
            }
            SessionTransport::Pty(transport) => {
                transport.input.close();
                let _ = transport
                    .child
                    .lock()
                    .map_err(|_| anyhow!("PTY child poisoned"))?
                    .kill();
            }
        }
        Ok(
            json!({"closed": true, "session_id": p.session_id, "remote_termination_confirmed": false}),
        )
    }

    pub async fn metrics(&self) -> Result<Value> {
        let operations = self.operations.lock().await.len();
        let sessions = self.sessions.lock().await;
        let commands = self.commands.lock().await;
        let mut active = commands.values().filter(|c| c.finished.is_none()).count();
        let mut unresolved = 0;
        let mut reopen_required = 0;
        for session in sessions.values() {
            match &session.transport {
                SessionTransport::Exec(t) => {
                    if t.unresolved.load(Ordering::Acquire) {
                        unresolved += 1;
                        reopen_required += usize::from(t.write_pending.load(Ordering::Acquire));
                    }
                }
                SessionTransport::Pty(t) => {
                    let (busy, unknown) = t.input.status();
                    active += usize::from(busy);
                    unresolved += usize::from(unknown);
                    reopen_required += usize::from(unknown);
                }
            }
        }
        let completed = commands
            .values()
            .filter(|command| command.state == "completed")
            .count();
        let unknown = commands
            .values()
            .filter(|command| command.state == "unknown")
            .count();
        let retained_output_bytes: usize =
            commands.values().map(|command| command.output_bytes).sum();
        let native_read_count: u64 = commands
            .values()
            .map(|command| command.native_read_count)
            .sum();
        Ok(json!({
            "backend":"openssh",
            "sessions":sessions.len(),
            "operations":operations,
            "active":active,
            "requires_idle_ack":unresolved,
            "reopen_required":reopen_required,
            "commands":commands.len(),
            "completed":completed,
            "unknown":unknown,
            "retained_output_bytes":retained_output_bytes,
            "native_read_count":native_read_count,
            "persistent":true
        }))
    }

    async fn session(&self, id: &str) -> Result<Arc<Session>> {
        Self::require_open(id)?;
        self.sessions
            .lock()
            .await
            .get(id)
            .cloned()
            .context("unknown connector session: use the session_id from connector_open")
    }

    async fn read_once(&self, id: &str, cursor: u64, max: usize) -> Result<Value> {
        let commands = self.commands.lock().await;
        let record = commands
            .get(id)
            .ok_or_else(|| crate::fault::ExpiredReceipt {
                command_id: id.to_owned(),
                reason: "output_cache_capacity",
                operation_id: None,
            })?;
        command_page(id, record, cursor, max)
    }
}

fn command_page(id: &str, record: &CommandRecord, cursor: u64, max: usize) -> Result<Value> {
    let actual = cursor.max(record.output_start);
    let offset = usize::try_from(actual - record.output_start).context("invalid output cursor")?;
    ensure!(offset <= record.output.len(), "invalid output cursor");
    let mut end = (offset + max).min(record.output.len());
    // Keep text pages independently decodable. Invalid binary output still
    // has its exact base64 representation, including at arbitrary offsets.
    if end < record.output.len() {
        if let Err(err) = std::str::from_utf8(&record.output[offset..end]) {
            if err.error_len().is_none() && err.valid_up_to() > 0 {
                end = offset + err.valid_up_to();
            }
        }
    }
    let bytes = record.output.get(offset..end).unwrap_or_default().to_vec();
    let next = if end < record.output.len() || record.finished.is_none() {
        Some(record.output_start + end as u64)
    } else {
        None
    };
    Ok(payload(
        bytes,
        json!({"command_id":id,"cursor":actual,"next_cursor":next,"gap":cursor < record.output_start,"dropped_bytes":record.output_start.saturating_sub(cursor),"retained_bytes":record.output.len(),"state":record.state,"exit_code":record.exit_code,"truncated":record.truncated,"sent":record.sent,"reason":record.reason,"automatic_retry":false}),
    ))
}

fn validate_target(target: &str) -> Result<()> {
    ensure!(
        !target.is_empty()
            && !target.starts_with('-')
            && target.len() <= 512
            && !target.chars().any(|c| c.is_control() || c.is_whitespace()),
        "invalid OpenSSH target"
    );
    Ok(())
}
fn validate_command(command: &str) -> Result<()> {
    ensure!(
        !command.is_empty() && command.len() <= 32_768 && !command.chars().any(char::is_control),
        "invalid command"
    );
    Ok(())
}
fn validate_text(text: &str) -> Result<()> {
    ensure!(
        !text.is_empty() && text.len() <= 8192 && !text.chars().any(|c| c == '\0'),
        "invalid connector input"
    );
    Ok(())
}

fn spawn_exec(target: &str, config_path: Option<&str>) -> Result<ExecTransport> {
    let mut command = Command::new("ssh");
    if let Some(path) = config_path {
        command.arg("-F").arg(path);
    }
    let mut child = command
        .arg("-T")
        .arg("--")
        .arg(target)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .context("failed to start OpenSSH")?;
    let stdin = child.stdin.take().context("OpenSSH stdin unavailable")?;
    let stdout = child.stdout.take().context("OpenSSH stdout unavailable")?;
    if let Some(mut stderr) = child.stderr.take() {
        tokio::spawn(async move {
            let mut sink = [0u8; 16 * 1024];
            while stderr
                .read(&mut sink)
                .await
                .ok()
                .is_some_and(|size| size > 0)
            {}
        });
    }
    Ok(ExecTransport {
        stdin: Mutex::new(stdin),
        stdout: Mutex::new(BufReader::new(stdout)),
        child: Mutex::new(child),
        command_lock: Mutex::new(()),
        unresolved: AtomicBool::new(false),
        write_pending: AtomicBool::new(false),
    })
}

fn spawn_pty(
    target: &str,
    config_path: Option<&str>,
    rows: u16,
    cols: u16,
) -> Result<PtyTransport> {
    let system = native_pty_system();
    let pair = system.openpty(PtySize {
        rows,
        cols,
        pixel_width: 0,
        pixel_height: 0,
    })?;
    let mut command = CommandBuilder::new("ssh");
    #[cfg(windows)]
    {
        // Match exec's inherited client environment instead of letting the
        // terminal library's registry refresh replace explicit client values.
        command.env_clear();
        for (key, value) in std::env::vars_os() {
            command.env(key, value);
        }
    }
    if let Some(path) = config_path {
        command.arg("-F");
        command.arg(path);
    }
    command.arg("-tt");
    command.arg("--");
    command.arg(target);
    let child = pair.slave.spawn_command(command)?;
    drop(pair.slave);
    let reader = pair.master.try_clone_reader()?;
    let writer = pair.master.take_writer()?;
    let buffer = Arc::new(StdMutex::new(RingBuffer::new()));
    let notify = Arc::new(Notify::new());
    let thread_buffer = buffer.clone();
    let thread_notify = notify.clone();
    thread::spawn(move || pty_reader(reader, thread_buffer, thread_notify));
    Ok(PtyTransport {
        input: input::PtyInput::new(writer),
        master: Arc::new(StdMutex::new(pair.master)),
        child: Arc::new(StdMutex::new(child)),
        buffer,
        notify,
    })
}

fn pty_reader(
    mut reader: Box<dyn Read + Send>,
    buffer: Arc<StdMutex<RingBuffer>>,
    notify: Arc<Notify>,
) {
    let mut chunk = [0u8; 16 * 1024];
    loop {
        match reader.read(&mut chunk) {
            Ok(0) => {
                if let Ok(mut value) = buffer.lock() {
                    value.close("PTY closed");
                }
                notify.notify_waiters();
                break;
            }
            Ok(size) => {
                if let Ok(mut value) = buffer.lock() {
                    value.append(&chunk[..size]);
                }
                notify.notify_waiters();
            }
            Err(error) => {
                if let Ok(mut value) = buffer.lock() {
                    value.close(format!("PTY read failed: {error}"));
                }
                notify.notify_waiters();
                break;
            }
        }
    }
}

fn payload(bytes: Vec<u8>, mut extra: Value) -> Value {
    let text = String::from_utf8(bytes.clone());
    match text {
        Ok(text) => extra["text"] = json!(text),
        Err(_) => {
            extra["text"] = json!(String::from_utf8_lossy(&bytes));
            extra["base64"] = json!(base64::engine::general_purpose::STANDARD.encode(bytes));
        }
    }
    extra
}

fn command_value(id: &str, record: &CommandRecord) -> Value {
    let elapsed_us = record
        .finished
        .unwrap_or_else(Instant::now)
        .duration_since(record.created)
        .as_micros() as u64;
    let throughput_bps = if elapsed_us > 0 {
        (record.output_bytes as u128 * 1_000_000 / elapsed_us as u128) as u64
    } else {
        0
    };
    json!({
        "command_id":id,
        "session_id":record.session_id,
        "operation_id":record.operation_id,
        "state":record.state,
        "sent":record.sent,
        "exit_code":record.exit_code,
        "truncated":record.truncated,
        "retained_bytes":record.output.len(),
        "reason":record.reason,
        "delivery": if record.finished.is_none() {"pending"} else {match record.sent { Some(true)=>"sent",Some(false)=>"not_sent",None=>"unknown" }},
        "requires_idle_ack":record.requires_idle_ack(),
        "idle_acknowledged":record.idle_acknowledged,
        "session_closed":record.session_closed,
        "error_code":if record.state=="unknown" && record.reason.contains("timeout"){Some("capture_timeout")}else if record.state=="unknown"{Some("outcome_unknown")}else{None},
        "output_error_code":record.truncated.then_some("output_truncated"),
        "transfer":record.transfer,
        "script":record.script,
        "automatic_retry":false,
        "remote_termination_confirmed":false,
        "timing": {
            "elapsed_us": elapsed_us,
            "queue_wait_us": record.queue_wait_us,
            "first_byte_us": record.first_byte_us,
            "completion_us": elapsed_us,
            "native_read_count": record.native_read_count,
            "output_bytes": record.output_bytes,
            "throughput_bps": throughput_bps
        }
    })
}

#[cfg(test)]
mod tests;
