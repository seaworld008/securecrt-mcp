//! Command lifecycle and bounded output. No automatic replay, implicit Ctrl+C or shell guessing.
use crate::{
    audit::AuditLog,
    bridge::BridgeClient,
    config::Config,
    connector::ConnectorManager,
    model::{CaptureMode, ContextParams, ExecuteParams, OutputParams},
    policy::{Decision, PolicyEngine},
};
use anyhow::{Context, Result, ensure};
mod convenience;
pub(crate) mod multi;
mod native_log;
mod persistent;
pub(crate) mod target;
use crate::digest::sha256_hex;
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use target::{Guard, Verification};
use tokio::sync::{Mutex, Notify};
use uuid::Uuid;

#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Starting,
    Running,
    Completed,
    TimedOut,
    Cancelled,
    Unknown,
    Rejected,
}
impl State {
    fn active(self) -> bool {
        matches!(self, Self::Starting | Self::Running)
    }
}

struct CaptureStart {
    fast: bool,
    submitted: Instant,
    first: Option<Result<Value>>,
}

struct Job {
    id: String,
    operation_id: String,
    sent: Option<bool>,
    requires_idle_ack: bool,
    session: String,
    state: State,
    output: String,
    output_bytes: usize,
    output_start: usize,
    stream: bool,
    created: Instant,
    first_output_us: Option<u64>,
    poll_calls: u64,
    native_reads: u64,
    audit_dispatch_us: u64,
    exit_code: Option<i32>,
    reason: String,
    truncated: bool,
    incomplete: bool,
    begin_marker_observed: bool,
    end_marker_observed: bool,
    // Only used to compare exact lines in explicitly inspected stable frames.
    // Never serialize this nonce or retain any screen text with the receipt.
    completion_marker: Option<String>,
    late_exit: Option<u8>,
    verification: Option<Verification>,
    script: Option<crate::script::Receipt>,
    capture_transport: Option<String>,
    audit_warning: Option<String>,
    finished: Option<Instant>,
    stop: Arc<AtomicBool>,
}
impl Job {
    fn late_completion(&self) -> Option<Value> {
        self.late_exit.map(|code| {
            json!({
                "command_id": self.id, "exit_code": code, "source": "inspected_posix_marker",
                "capture_may_be_incomplete": true, "remote_termination_confirmed": false
            })
        })
    }

    fn snapshot(&self) -> Value {
        let mut value = json!({"command_id": self.id, "operation_id": self.operation_id, "session": self.session, "state": self.state,
            "sent": if self.state == State::Starting { None } else { self.sent },
            "delivery":if self.state == State::Starting {"pending"} else {match self.sent {Some(true)=>"sent", Some(false)=>"not_sent", None=>"unknown"}},
            "requires_idle_ack": self.requires_idle_ack,
            "error_code": match self.state {
                State::TimedOut => Some("capture_timeout"),
                State::Rejected | State::Unknown => Some(crate::fault::code(&self.reason)),
                State::Completed if self.requires_idle_ack => Some("cleanup_unverified"),
                _ => None
            },
            "action": if self.state.active() { "Poll this command_id. Do not resubmit or interrupt automatically." }
                else if self.requires_idle_ack { crate::fault::action("busy_unresolved") }
                else if self.state == State::Rejected { crate::fault::action(crate::fault::code(&self.reason)) }
                else { "Read further output pages if next_cursor is present." },
            "automatic_retry": false,
            "exit_code": self.exit_code, "reason": self.reason, "truncated": self.truncated,
            "capture_may_be_incomplete": self.incomplete, "retained_bytes": self.output.len(),
            "late_completion": self.late_completion(),
            "begin_marker_observed": self.begin_marker_observed, "end_marker_observed": self.end_marker_observed,
            "capture_transport": self.capture_transport, "native_read_count": self.native_reads,
            "exit_code_source": if self.exit_code.is_some() { "posix_marker" } else { "unverified" },
            "execution_state": if self.end_marker_observed { "completed" } else if self.state.active() { "awaiting_completion" } else if self.sent == Some(false) { "not_sent" } else { "unknown" },
            "output_error_code": self.truncated.then_some("output_truncated"),
            "capture_state": if self.state.active() { "collecting" } else if self.sent == Some(false) { "not_started" } else if self.incomplete { "may_be_incomplete" } else { "complete" },
            "dropped_retention_bytes": self.output_bytes.saturating_sub(self.output.len()),
            "observed_output_bytes": self.output_bytes, "audit_warning": self.audit_warning,
            "remote_termination_confirmed": false, "stream": self.stream, "output_start": self.output_start,
            "timing": {"elapsed_us": self.finished.unwrap_or_else(Instant::now).duration_since(self.created).as_micros() as u64,
                "first_output_us": self.first_output_us, "poll_calls": self.poll_calls, "audit_dispatch_us": self.audit_dispatch_us}});
        if let Some(script) = &self.script {
            value["script"] = json!(script);
        }
        if let Some(probe) = &self.verification {
            let report = probe.report(&self.id, self.finished);
            if self.state == State::Completed && report["matched"] == false {
                value["error_code"] = json!("target_unverified");
                value["action"] = json!(crate::fault::action("target_unverified"));
            }
            value["verification"] = report;
        }
        value
    }
    fn append(&mut self, text: &str, limit: usize) {
        if !text.is_empty() && self.first_output_us.is_none() {
            self.first_output_us = Some(self.created.elapsed().as_micros() as u64);
        }
        self.output_bytes = self.output_bytes.saturating_add(text.len());
        if let Some(probe) = &mut self.verification {
            self.truncated |= !probe.observe(text);
            return;
        }
        if self.stream {
            self.output.push_str(text);
            if self.output.len() > limit {
                let mut remove = self.output.len() - limit;
                while !self.output.is_char_boundary(remove) {
                    remove += 1;
                }
                self.output.drain(..remove);
                self.output_start += remove;
                self.truncated = true;
            }
            return;
        }
        let count = prefix_len(text, limit.saturating_sub(self.output.len()));
        self.output.push_str(&text[..count]);
        self.truncated |= count != text.len();
    }
}

#[derive(Default)]
struct Registry {
    jobs: HashMap<String, Job>,
    // Tombstones prevent replay even after output expires; bounded, refuse new submissions at cap.
    operations: HashMap<String, (String, String)>,
    busy: HashMap<String, String>,
    // At most one tombstone per immutable operation ledger entry.
    evicted: HashMap<String, &'static str>,
}

impl Registry {
    fn expire(&mut self, retention_sec: u64) {
        let retention = Duration::from_secs(retention_sec);
        self.jobs.retain(|id, j| {
            let expired =
                !j.requires_idle_ack && j.finished.is_some_and(|t| t.elapsed() >= retention);
            if expired {
                self.evicted.insert(id.clone(), "retention_elapsed");
            }
            !expired
        });
    }

    fn job(&self, id: &str) -> Result<&Job> {
        self.jobs.get(id).ok_or_else(|| {
            if let Some(reason) = self.evicted.get(id) {
                crate::fault::ExpiredReceipt {
                    reason,
                    command_id: id.to_owned(),
                    operation_id: None,
                }
                .into()
            } else {
                anyhow::anyhow!("unknown/expired command_id; never infer it was not executed")
            }
        })
    }
}

// Cancellation can drop the MCP future at any await, including after
// publication and before the response. Retain a terminal receipt in that case.
struct PendingSubmission {
    engine: Engine,
    id: String,
    armed: bool,
    published: Arc<AtomicBool>,
}
impl Drop for PendingSubmission {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        let engine = self.engine.clone();
        let id = self.id.clone();
        let published = self.published.load(Ordering::Acquire);
        tokio::spawn(async move {
            let unsent = {
                let mut registry = engine.inner.lock().await;
                let Some(job) = registry
                    .jobs
                    .get_mut(&id)
                    .filter(|j| j.state == State::Starting)
                else {
                    return;
                };
                if !published {
                    job.sent = Some(false);
                }
                job.sent == Some(false)
            };
            if unsent {
                engine
                    .finish(
                        &id,
                        State::Rejected,
                        None,
                        "request cancelled before dispatch",
                        true,
                    )
                    .await;
            } else {
                engine
                    .finish(
                        &id,
                        State::Unknown,
                        None,
                        "request cancelled during dispatch; inspect without replay",
                        false,
                    )
                    .await;
            }
        });
    }
}

#[derive(Clone)]
pub struct Engine {
    pub bridge: BridgeClient,
    pub connectors: ConnectorManager,
    pub audit: AuditLog,
    pub policy: PolicyEngine,
    pub config: Config,
    inner: Arc<Mutex<Registry>>,
    run_gates: Arc<Mutex<HashMap<String, Arc<Mutex<()>>>>>,
    changed: Arc<Notify>,
    closing: Arc<AtomicBool>,
    terminal: Arc<Mutex<persistent::TerminalState>>,
}

impl Engine {
    pub async fn owns_command(&self, id: &str) -> bool {
        let registry = self.inner.lock().await;
        registry.jobs.contains_key(id) || registry.evicted.contains_key(id)
    }

    pub fn new(
        bridge: BridgeClient,
        audit: AuditLog,
        policy: PolicyEngine,
        config: Config,
    ) -> Self {
        Self {
            bridge,
            connectors: ConnectorManager::new(policy.clone(), audit.clone())
                .with_input_timeout(config.bridge.request_timeout_ms),
            audit,
            policy,
            config,
            inner: Arc::new(Mutex::new(Registry::default())),
            run_gates: Arc::new(Mutex::new(HashMap::new())),
            changed: Arc::new(Notify::new()),
            closing: Arc::new(AtomicBool::new(false)),
            terminal: Arc::new(Mutex::new(persistent::TerminalState::default())),
        }
    }

    async fn submit_internal(
        &self,
        p: ExecuteParams,
        stable_fingerprint: Option<String>,
        guard: Option<Guard>,
        wait_ms: u64,
    ) -> Result<Value> {
        ensure!(
            crate::fault::identifier(&p.operation_id),
            "operation_id must be 1..128 ASCII identifier characters"
        );
        let timeout = p.timeout_ms.unwrap_or(5000);
        ensure!(
            (1000..=if p.mode == CaptureMode::Stream {
                self.config.bridge.max_stream_timeout_ms
            } else {
                self.config.bridge.max_command_timeout_ms
            })
                .contains(&timeout),
            "invalid timeout_ms"
        );
        let settle = p.settle_ms.unwrap_or(750);
        ensure!(
            (25..=timeout.min(10_000)).contains(&settle),
            "invalid settle_ms"
        );
        let features = self.bridge.features_for(&p.session).await?;
        let fast = features.fast;
        if guard.is_some() {
            ensure!(
                features.checked_begin
                    && fast
                    && p.attachment_id.is_some()
                    && p.mode == CaptureMode::Posix
                    && p.prefer_native_log != Some(true),
                "unsupported_capability: strict checks require a matching SecureCRT adapter and POSIX mode without logging"
            );
        }
        ensure!(
            (fast
                && p.screen_token.is_empty()
                && (p.mode == CaptureMode::Posix || p.attachment_id.is_some()))
                || (!p.expected_prompt.trim().is_empty()
                    && p.expected_prompt.len() <= 512
                    && !p.expected_prompt.chars().any(char::is_control)),
            "invalid expected_prompt"
        );
        if p.mode == CaptureMode::Prompt {
            ensure!(
                p.wait_for.as_ref().is_some_and(|s| !s.trim().is_empty()
                    && s.len() <= 512
                    && !s.chars().any(char::is_control)),
                "prompt mode requires a nonempty literal wait_for"
            );
        }
        let fingerprint = stable_fingerprint.unwrap_or(sha256_hex(serde_json::to_vec(&p)?));
        let id = Uuid::new_v4().to_string();
        let stop = Arc::new(AtomicBool::new(false));
        {
            let mut registry = self.inner.lock().await;
            registry.expire(self.config.bridge.job_retention_sec);
            if let Some((old_id, hash)) = registry.operations.get(&p.operation_id) {
                ensure!(
                    *hash == fingerprint,
                    "operation_id conflict: parameters differ; nothing sent"
                );
                return registry.job(old_id).map(Job::snapshot);
            }
            ensure!(
                !registry.busy.contains_key(&p.session),
                "busy/unresolved: inspect the current job and acknowledge idle; no automatic interrupt"
            );
            ensure!(
                registry.operations.len() < 4096,
                "operation ledger full; inspect all work before restarting MCP"
            );
            // Check all capacity and proof prerequisites before retiring a
            // receipt. Rejected work must not evict output or spend proof.
            let evict = if registry.jobs.len() >= self.config.bridge.max_jobs {
                Some(
                    registry
                        .jobs
                        .iter()
                        .filter(|(_, job)| !job.requires_idle_ack)
                        .filter_map(|(id, job)| job.finished.map(|finished| (id, finished)))
                        .min_by_key(|(_, finished)| *finished)
                        .context("job cache full; inspect active or unresolved work")?
                        .0
                        .clone(),
                )
            } else {
                None
            };
            if let Some(
                Guard::Execute(expected) | Guard::Check(expected) | Guard::Script(expected, _),
            ) = &guard
            {
                registry.reserve_proof(&p, expected)?;
            }

            if let Some(id) = evict {
                registry.jobs.remove(&id);
                registry.evicted.insert(id, "output_cache_capacity");
            }
            registry
                .operations
                .insert(p.operation_id.clone(), (id.clone(), fingerprint));
            registry.busy.insert(p.session.clone(), id.clone());
            registry.jobs.insert(
                id.clone(),
                Job {
                    id: id.clone(),
                    operation_id: p.operation_id.clone(),
                    sent: Some(false),
                    requires_idle_ack: false,
                    session: p.session.clone(),
                    state: State::Starting,
                    output: String::new(),
                    output_bytes: 0,
                    output_start: 0,
                    stream: p.mode == CaptureMode::Stream,
                    created: Instant::now(),
                    first_output_us: None,
                    poll_calls: 0,
                    native_reads: 0,
                    audit_dispatch_us: 0,
                    exit_code: None,
                    reason: "dispatch pending".into(),
                    truncated: false,
                    incomplete: false,
                    begin_marker_observed: false,
                    end_marker_observed: false,
                    completion_marker: None,
                    late_exit: None,
                    verification: Verification::new(guard.as_ref(), p.attachment_id.as_deref()),
                    script: match &guard {
                        Some(Guard::Script(_, receipt)) => Some(receipt.clone()),
                        _ => None,
                    },
                    capture_transport: None,
                    audit_warning: None,
                    finished: None,
                    stop: stop.clone(),
                },
            );
        }
        let mut pending = PendingSubmission {
            engine: self.clone(),
            id: id.clone(),
            armed: true,
            published: Arc::default(),
        };
        let mut decision = self.policy.classify_command(&p.command);
        if guard.is_some() && decision.decision == Decision::Allow {
            // A custom rule anchored at the start of a utility name must also
            // apply to fixed POSIX probes before the "command" wrapper.
            if matches!(guard, Some(Guard::Probe { .. } | Guard::Check(_))) {
                for fragment in p.command.split(" && ") {
                    let raw = fragment.strip_prefix("command ").unwrap_or(fragment);
                    let next = self.policy.classify_command(raw);
                    if next.decision == Decision::Deny {
                        decision = next;
                        break;
                    }
                }
            }
        }
        // Mandatory before-send audit: an I/O error must not be swallowed.
        let audit_started = Instant::now();
        let audit_result = self
            .audit
            .record(
                "dispatch_attempt",
                &id,
                &p.session,
                &decision.reason,
                Some(&p.command),
            )
            .await;
        if let Some(job) = self.inner.lock().await.jobs.get_mut(&id) {
            job.audit_dispatch_us = audit_started.elapsed().as_micros() as u64;
        }
        if let Err(error) = audit_result {
            self.finish(
                &id,
                State::Rejected,
                None,
                &format!("not sent: {}", crate::fault::code(&error.to_string())),
                true,
            )
            .await;
            return self.status(&id).await;
        }
        if decision.decision == Decision::Deny {
            self.finish(&id, State::Rejected, None, &decision.reason, true)
                .await;
            return self.status(&id).await;
        }
        if self.closing.load(Ordering::Acquire) {
            self.finish(
                &id,
                State::Rejected,
                None,
                "client disconnected before dispatch; nothing sent",
                true,
            )
            .await;
            return self.status(&id).await;
        }
        let marker_id = Uuid::new_v4().simple().to_string();
        let begin = format!("MCP_BEGIN_{marker_id}");
        let end = format!("MCP_END_{marker_id}");
        let text = if p.mode == CaptureMode::Posix {
            envelope(&p.command, &begin, &end)
        } else {
            p.command.clone()
        };
        let prepared = fast && p.screen_token.is_empty();
        let mut request = if prepared {
            json!({"session":p.session,"attachment_id":p.attachment_id,
            "expected_prompt":if p.expected_prompt.is_empty(){None}else{Some(&p.expected_prompt)},
            "text":text,"capture_id":id,"runtime_ms":timeout})
        } else {
            json!({"session":p.session,"screen_token":p.screen_token,"expected_prompt":p.expected_prompt,
                "text":text,"capture_id":id,"runtime_ms":timeout})
        };
        if p.prefer_native_log == Some(true) && p.mode == CaptureMode::Posix && features.native_log
        {
            request["prefer_native_log"] = json!(true);
        }
        if let Some(guard) = &guard {
            request["guard"] = guard.wire();
        }
        if fast {
            request["completion_marker"] = if p.mode == CaptureMode::Posix {
                json!(&end)
            } else {
                Value::Null
            };
        }
        {
            let mut registry = self.inner.lock().await;
            registry.invalidate_proofs(&p.session, Instant::now(), "intervening_dispatch");
            if let Some(job) = registry.jobs.get_mut(&id) {
                job.sent = None;
                if p.mode == CaptureMode::Posix {
                    job.completion_marker = Some(end.clone());
                }
            }
        }
        let combine = features.initial_poll
            && prepared
            && wait_ms >= 1500
            && timeout >= 1500
            && p.mode == CaptureMode::Posix
            && p.prefer_native_log != Some(true);
        if combine {
            request["initial_poll"] = json!(true);
        }
        let submitted = Instant::now();
        let begin_result = self
            .bridge
            .start_capture(
                if guard.is_some() {
                    "checked_begin"
                } else if prepared {
                    "prepare_and_begin"
                } else {
                    "begin"
                },
                request,
                pending.published.clone(),
            )
            .await
            .and_then(|value| {
                if value["sent"].as_bool() == Some(true)
                    && value["capture_id"] == id
                    && (guard.is_none() || value["checked"] == true)
                {
                    Ok(value)
                } else {
                    Err(crate::fault::BridgeFault {
                    message:
                        "dispatch outcome unknown: success reply lacks send evidence; do not replay"
                            .into(),
                    sent: None,
                }
                .into())
                }
            });
        if let Err(error) = begin_result {
            let evidence = error
                .downcast_ref::<crate::fault::BridgeFault>()
                .and_then(|e| e.sent);
            let unsent = evidence == Some(false);
            if let Some(job) = self.inner.lock().await.jobs.get_mut(&id) {
                job.sent = evidence;
            }
            self.finish(
                &id,
                if unsent {
                    State::Rejected
                } else {
                    State::Unknown
                },
                None,
                &format!(
                    "{}: {error}",
                    if unsent {
                        "not sent"
                    } else {
                        "dispatch outcome unknown; do not replay"
                    }
                ),
                unsent,
            )
            .await;
            return self.status(&id).await;
        }
        if let Some(job) = self.inner.lock().await.jobs.get_mut(&id) {
            job.sent = Some(true);
            job.state = State::Running;
            job.reason = "capturing output".into();
        }
        let first = begin_result.ok().and_then(|mut value| {
            if !combine {
                None
            } else if value["initial_poll_error"] == true {
                Some(Err(anyhow::anyhow!("native initial read failed")))
            } else {
                value.get_mut("initial_poll").map(|v| Ok(v.take()))
            }
        });
        let capture = CaptureStart {
            fast,
            submitted,
            first,
        };
        pending.armed = false;
        let engine = self.clone();
        let job_id = id.clone();
        tokio::spawn(async move {
            engine.run(job_id, p, begin, end, stop, capture).await;
        });
        self.status(&id).await
    }

    async fn run(
        &self,
        id: String,
        p: ExecuteParams,
        begin: String,
        end: String,
        stop: Arc<AtomicBool>,
        capture: CaptureStart,
    ) {
        let CaptureStart {
            fast,
            submitted,
            mut first,
        } = capture;
        // An eager first read runs under the native deadline. Never award
        // another full capture interval after waiting for that same read.
        let started = if first.is_some() {
            submitted
        } else {
            Instant::now()
        };
        let timeout = Duration::from_millis(p.timeout_ms.unwrap_or(5000));
        let settle = Duration::from_millis(p.settle_ms.unwrap_or(750));
        let mut parser = MarkerParser::new(begin, end);
        let mut prompt_tail = String::new();
        let mut prompt_progress = false;
        let mut log_reader: Option<native_log::Reader> = None;
        let (mut state, mut code, mut reason) = loop {
            if stop.load(Ordering::SeqCst) {
                break (
                    State::Cancelled,
                    None,
                    "capture cancellation requested; remote termination unproven".to_owned(),
                );
            }
            if first.is_none() && started.elapsed() >= timeout {
                break (
                    State::TimedOut,
                    None,
                    "capture deadline exceeded; remote may still run".to_owned(),
                );
            }
            let mut request = json!({"capture_id": id, "wait_for": if p.mode == CaptureMode::Prompt { p.wait_for.clone() } else { None }});
            if fast {
                request["max_reads"] = json!(128);
            }
            let reply = if let Some(value) = first.take() {
                value
            } else {
                self.bridge
                    .call_capture(&p.session, if fast { "poll_bulk" } else { "poll" }, request)
                    .await
            };
            let response = match reply {
                Ok(value) => value,
                Err(error) => {
                    break (
                        State::Unknown,
                        None,
                        format!(
                            "capture lost: {}; no replay",
                            crate::fault::code(&error.to_string())
                        ),
                    );
                }
            };
            let chunk = if let Some(path) = response["capture_log_file"].as_str() {
                let read = async {
                    ensure!(
                        p.prefer_native_log == Some(true) && p.mode == CaptureMode::Posix,
                        "unsolicited native log transport"
                    );
                    if log_reader.is_none() {
                        let owned = self.bridge.capture_log_path(&p.session, &id, path).await?;
                        log_reader = Some(native_log::Reader::new(owned).with_session_encoding(
                            response["capture_transport"] == "native_session_log",
                        ));
                    }
                    log_reader
                        .as_mut()
                        .expect("created above")
                        .next_batch(response["native_log_stopped"].as_bool() == Some(true))
                        .await
                }
                .await;
                match read {
                    Ok(text) => text,
                    Err(error) => {
                        break (
                            State::Unknown,
                            None,
                            format!(
                                "native log capture lost: {}; no replay",
                                crate::fault::code(&error.to_string())
                            ),
                        );
                    }
                }
            } else {
                response["text"].as_str().unwrap_or("").to_owned()
            };
            let (output, exit) = if p.mode == CaptureMode::Posix {
                parser.feed(&chunk)
            } else {
                (chunk.clone(), None)
            };
            if let Some(job) = self.inner.lock().await.jobs.get_mut(&id) {
                job.poll_calls += 1;
                job.native_reads = job
                    .native_reads
                    .saturating_add(response["native_reads"].as_u64().unwrap_or_default());
                job.append(&output, self.config.bridge.max_output_bytes);
                job.incomplete |= response["capture_may_be_incomplete"]
                    .as_bool()
                    .unwrap_or(true);
                job.incomplete |= log_reader.as_ref().is_some_and(|reader| reader.incomplete);
                job.begin_marker_observed = parser.started;
                job.end_marker_observed = parser.done;
                if let Some(transport) = response["capture_transport"].as_str() {
                    job.capture_transport = Some(transport.to_owned());
                }
            }
            self.changed.notify_waiters();
            // A fully parsed owned marker remains completion evidence even if
            // the poll crossed its capture deadline. Retention loss is separate.
            if let Some(exit) = exit {
                break (
                    State::Completed,
                    Some(exit),
                    "POSIX end marker observed".to_owned(),
                );
            }
            if response["overflow"].as_bool() == Some(true) || parser.overflow {
                break (
                    State::Unknown,
                    None,
                    "native capture overflow or output anchor changed; output incomplete"
                        .to_owned(),
                );
            }
            if response["expired"].as_bool() == Some(true) {
                break (
                    State::TimedOut,
                    None,
                    "native capture deadline exceeded".to_owned(),
                );
            }
            if p.mode == CaptureMode::Prompt {
                prompt_progress |= !chunk.is_empty();
                prompt_tail.push_str(&chunk);
                let wait_for = p.wait_for.as_deref().unwrap_or("");
                // The old idle prompt may remain visible before native redraw.
                // A screen-only match cannot complete a command until capture
                // has observed post-send output progress.
                let prompt_observed = literal_prompt_observed(&prompt_tail, wait_for)
                    || (prompt_progress
                        && response["current_line"].as_str().is_some_and(|line| {
                            !wait_for.is_empty() && line.trim_end() == wait_for
                        }));
                if let Some(index) = prompt_tail.rfind('\n') {
                    prompt_tail = prompt_tail[index + 1..].to_owned();
                }
                // Commands such as `printf` can leave their output on the same terminal
                // line as the returned shell prompt. The prompt was supplied explicitly
                // by the caller, so accepting it as a suffix preserves the guard while
                // matching how screen-backed terminals actually render the line.
                if prompt_observed {
                    break (
                        State::Completed,
                        None,
                        "literal prompt observed; exit code unverified".to_owned(),
                    );
                }
                if prompt_tail.len() > 65_536 {
                    break (State::Unknown, None, "prompt line exceeds limit".to_owned());
                }
            }
            if p.mode == CaptureMode::Snapshot && started.elapsed() >= settle {
                break (
                    State::Unknown,
                    None,
                    "snapshot captured; command completion unknown, inspect and acknowledge idle"
                        .to_owned(),
                );
            }
            if chunk.is_empty() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            } else {
                tokio::task::yield_now().await;
            }
        };
        if stop.load(Ordering::SeqCst) {
            state = State::Cancelled;
            code = None;
        }
        let mut end_request = json!({"capture_id":id,"confirmed_complete":state==State::Completed});
        if log_reader.is_some() {
            end_request["capture_log_reader"] = json!(true);
        }
        let released = self
            .bridge
            .call_capture(&p.session, "end", end_request)
            .await;
        let release_ok = released.as_ref().is_ok_and(|r| {
            r["released"] == true
                && r["unresolved"] == false
                && (r.get("restore_errors").is_none()
                    || r["restore_errors"].as_array().is_some_and(Vec::is_empty))
        });
        if let Some(job) = self.inner.lock().await.jobs.get_mut(&id) {
            if let Some(probe) = &mut job.verification {
                probe.complete(
                    release_ok
                        && state == State::Completed
                        && code == Some(0)
                        && !job.truncated
                        && !job.incomplete
                        && job.begin_marker_observed
                        && job.end_marker_observed
                        && released
                            .as_ref()
                            .is_ok_and(|v| v["verification_ready"] == true),
                );
            }
        }
        if let Some(reader) = &mut log_reader {
            if released
                .as_ref()
                .is_ok_and(|r| r["released"] == true && r["native_log_stopped"] == true)
            {
                let drained = async {
                    loop {
                        let text = reader.next(true).await?;
                        if text.is_empty() {
                            break;
                        }
                        let (output, exit) = parser.feed(&text);
                        if let Some(job) = self.inner.lock().await.jobs.get_mut(&id) {
                            job.append(&output, self.config.bridge.max_output_bytes);
                        }
                        if let Some(exit) = exit {
                            if state == State::TimedOut {
                                state = State::Completed;
                                code = Some(exit);
                                reason =
                                    "POSIX end marker observed in final native log flush".into();
                            }
                        }
                    }
                    let tail = reader.finish();
                    let (output, _) = parser.feed(&tail);
                    if let Some(job) = self.inner.lock().await.jobs.get_mut(&id) {
                        job.append(&output, self.config.bridge.max_output_bytes);
                        job.begin_marker_observed = parser.started;
                        job.end_marker_observed = parser.done;
                        job.incomplete |= reader.incomplete;
                    }
                    reader.cleanup().await
                }
                .await;
                if drained.is_err() {
                    if let Some(job) = self.inner.lock().await.jobs.get_mut(&id) {
                        job.incomplete = true;
                        job.audit_warning = Some(
                            "native log final drain/cleanup failed; inspect original evidence"
                                .into(),
                        );
                    }
                }
            }
        }
        if p.mode == CaptureMode::Posix && state != State::Completed {
            let partial = parser.drain_partial();
            if let Some(job) = self.inner.lock().await.jobs.get_mut(&id) {
                job.append(&partial, self.config.bridge.max_output_bytes);
            }
        }
        if !release_ok && state == State::Completed {
            reason.push_str("; adapter cleanup requires inspection");
        }
        if p.mode == CaptureMode::Snapshot {
            if let Ok(screen) = self
                .bridge
                .call("read_screen", json!({"session": p.session}))
                .await
            {
                if let Some(job) = self.inner.lock().await.jobs.get_mut(&id) {
                    job.output.clear();
                    job.output_bytes = 0;
                    job.incomplete = true;
                    job.append(
                        screen["text"].as_str().unwrap_or(""),
                        self.config.bridge.max_output_bytes,
                    );
                }
            }
        }
        if let Some(attachment) = &p.attachment_id {
            self.touch_attachment(attachment).await;
        }
        self.finish(
            &id,
            state,
            code,
            &reason,
            release_ok && state == State::Completed,
        )
        .await;
    }

    async fn finish(&self, id: &str, state: State, code: Option<i32>, reason: &str, release: bool) {
        let session = {
            let mut registry = self.inner.lock().await;
            let Some(job) = registry.jobs.get_mut(id) else {
                return;
            };
            // Explicit interrupt can publish a terminal result while a native
            // poll is still returning. A subsequent inspected-idle acknowledgement
            // must not be undone when that old runner eventually finishes.
            if job.finished.is_some() && !job.requires_idle_ack {
                return;
            }
            job.state = state;
            job.incomplete |= job.sent != Some(false) && state != State::Completed;
            job.requires_idle_ack = !release;
            job.exit_code = code;
            job.reason = reason.into();
            job.finished = Some(Instant::now());
            let session = job.session.clone();
            if release && registry.busy.get(&session).map(String::as_str) == Some(id) {
                registry.busy.remove(&session);
            }
            session
        };
        self.changed.notify_waiters();
        if self
            .audit
            .record("terminal_state", id, &session, reason, None)
            .await
            .is_err()
        {
            if let Some(job) = self.inner.lock().await.jobs.get_mut(id) {
                job.audit_warning = Some("terminal state audit unavailable".into());
            }
        }
    }

    pub async fn operation_command(&self, operation: &str) -> Option<String> {
        self.inner
            .lock()
            .await
            .operations
            .get(operation)
            .map(|(id, _)| id.clone())
    }

    /// A late marker is secondary evidence, not an idle acknowledgement.
    /// Only use an explicit screen inspection of the same unresolved job.
    pub(super) async fn inspect_completion(&self, session: &str, screen: &mut Value) {
        let Some(id) = screen["unresolved"]["capture_id"].as_str() else {
            return;
        };
        if screen["session"] != session || !screen["active_capture"].is_null() {
            return;
        }
        let mut registry = self.inner.lock().await;
        if registry.busy.get(session).map(String::as_str) != Some(id) {
            return;
        }
        let Some(job) = registry.jobs.get_mut(id) else {
            return;
        };
        if job.state.active()
            || !job.requires_idle_ack
            || job.end_marker_observed
            || job.session != session
            || job.sent == Some(false)
        {
            return;
        }
        if let (Some(marker), Some(text)) = (&job.completion_marker, screen["text"].as_str()) {
            // Ignore a partial last row, echoed command text and ambiguous duplicate lines.
            let mut matches = text.split_inclusive('\n').filter_map(|row| {
                marker_code(
                    row.strip_suffix('\n')?.trim_end_matches(['\r', ' ']),
                    marker,
                )
            });
            if let (Some(code), None) = (matches.next(), matches.next()) {
                job.late_exit.get_or_insert(code);
                screen["late_completion"] = json!(job.late_completion());
            }
        }
    }

    pub async fn status(&self, id: &str) -> Result<Value> {
        let mut registry = self.inner.lock().await;
        registry.expire(self.config.bridge.job_retention_sec);
        registry.job(id).map(Job::snapshot)
    }

    pub async fn read_page(&self, p: OutputParams, wait_ms: u64) -> Result<Value> {
        let until = tokio::time::Instant::now() + Duration::from_millis(wait_ms);
        loop {
            let changed = self.changed.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            let page = self.output_page(&p).await?;
            if !matches!(page["state"].as_str(), Some("starting" | "running"))
                || page["text"] != ""
                || page["gap"] == true
                || tokio::time::Instant::now() >= until
            {
                return Ok(page);
            }
            let _ = tokio::time::timeout_at(until, changed).await;
        }
    }

    pub async fn output(&self, p: OutputParams) -> Result<Value> {
        self.output_page(&p).await
    }

    async fn output_page(&self, p: &OutputParams) -> Result<Value> {
        let max = p.max_bytes.unwrap_or(16_384);
        ensure!((4..=65_536).contains(&max), "invalid max_bytes");
        let requested = p.cursor;
        let mut registry = self.inner.lock().await;
        registry.expire(self.config.bridge.job_retention_sec);
        let job = registry.job(&p.command_id)?;
        let requested = requested.unwrap_or(job.output_start);
        let offset = requested.max(job.output_start) - job.output_start;
        ensure!(
            offset <= job.output.len() && job.output.is_char_boundary(offset),
            "invalid UTF-8 byte cursor"
        );
        let end = offset + prefix_len(&job.output[offset..], max);
        Ok(
            json!({"command_id": job.id, "state": job.state, "text": &job.output[offset..end],
            "cursor": offset+job.output_start, "next_cursor": if end < job.output.len() || job.state.active() { Some(end+job.output_start) } else { None },
            "gap":requested<job.output_start,"dropped_bytes":job.output_start.saturating_sub(requested),
            "retained_bytes": job.output.len(), "truncated": job.truncated, "capture_may_be_incomplete": job.incomplete}),
        )
    }

    pub async fn interrupt(&self, id: &str) -> Result<Value> {
        ensure!(
            self.policy.interrupt_allowed(),
            crate::fault::ControlDenied::Interrupt
        );
        let (session, stop) = {
            let registry = self.inner.lock().await;
            let job = registry
                .jobs
                .get(id)
                .ok_or_else(|| anyhow::anyhow!("unknown command_id"))?;
            ensure!(
                registry.busy.get(&job.session).map(String::as_str) == Some(id)
                    && job.state != State::Starting,
                "not an interruptible current command"
            );
            (job.session.clone(), job.stop.clone())
        };
        self.audit
            .record(
                "interrupt_attempt",
                id,
                &session,
                "explicit request; not proof of remote termination",
                None,
            )
            .await?;
        let result = self
            .bridge
            .call("interrupt", json!({"session": session, "capture_id": id}))
            .await?;
        stop.store(true, Ordering::SeqCst);
        self.finish(
            id,
            State::Cancelled,
            None,
            "interrupt sent; inspect and acknowledge idle",
            false,
        )
        .await;
        Ok(result)
    }

    pub async fn acknowledge_idle(&self, p: ContextParams) -> Result<Value> {
        let previous = {
            let registry = self.inner.lock().await;
            if let Some(id) = registry.busy.get(&p.session) {
                let job = &registry.jobs[id];
                ensure!(
                    !job.state.active() && job.session == p.session,
                    "cannot acknowledge another or still-active command"
                );
            }
            registry.busy.get(&p.session).cloned()
        };
        self.audit
            .record(
                "idle_acknowledgement",
                "",
                &p.session,
                "fresh context required; no automatic probing",
                None,
            )
            .await?;
        let result = self
            .bridge
            .call("acknowledge_idle", serde_json::to_value(&p)?)
            .await?;
        let mut registry = self.inner.lock().await;
        if registry.busy.get(&p.session) == previous.as_ref() {
            if let Some(id) = previous.as_ref() {
                if let Some(job) = registry.jobs.get_mut(id) {
                    job.requires_idle_ack = false;
                }
            }
            registry.busy.remove(&p.session);
        }
        Ok(result)
    }
}

fn prefix_len(text: &str, max: usize) -> usize {
    let mut count = max.min(text.len());
    while !text.is_char_boundary(count) {
        count -= 1;
    }
    count
}

fn literal_prompt_observed(prompt_tail: &str, wait_for: &str) -> bool {
    !wait_for.is_empty()
        && prompt_tail
            .trim_end_matches(['\r', '\n', ' '])
            .ends_with(wait_for)
}

pub fn envelope(command: &str, begin: &str, end: &str) -> String {
    let quoted = command.replace('\'', "'\\''");
    // No subshell: cd/export persist. Explicit POSIX opt-in; exit/exec/set -e may prevent the marker.
    format!("printf '\\n%s\\n' '{begin}'; eval '{quoted}'; printf '\\n{end} %s\\n' \"$?\"")
}

pub(crate) fn marker_code(line: &str, marker: &str) -> Option<u8> {
    let code = line.strip_prefix(marker)?.strip_prefix(' ')?;
    if code.is_empty() || code.len() > 3 || !code.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    code.parse().ok()
}

pub struct MarkerParser {
    begin: String,
    end: String,
    started: bool,
    done: bool,
    pending: String,
    mid_line: bool,
    pub overflow: bool,
}
impl MarkerParser {
    pub fn new(begin: String, end: String) -> Self {
        Self {
            begin,
            end,
            started: false,
            done: false,
            pending: String::new(),
            mid_line: false,
            overflow: false,
        }
    }
    pub fn drain_partial(&mut self) -> String {
        // Without a newline an END candidate is neither completion evidence
        // nor user output. A matching substring inside a long line is data.
        let marker = !self.mid_line
            && self.pending.len() >= "MCP_END_".len()
            && (self.end.starts_with(&self.pending) || self.pending.starts_with(&self.end));
        if !self.started || self.done || marker {
            self.pending.clear();
            String::new()
        } else {
            std::mem::take(&mut self.pending)
        }
    }
    pub fn feed(&mut self, chunk: &str) -> (String, Option<i32>) {
        if self.done {
            return (String::new(), None);
        }
        self.pending.push_str(chunk);
        let mut output = String::new();
        // Scan each chunk once. Draining the front for each terminal line
        // repeatedly copied the remainder of a large capture.
        let mut consumed = 0;
        while let Some(index) = self.pending[consumed..].find('\n') {
            let raw = &self.pending[consumed..consumed + index];
            let line = raw.strip_suffix('\r').unwrap_or(raw);
            consumed += index + 1;
            if !self.started {
                if !self.mid_line && line == self.begin {
                    self.started = true;
                }
                self.mid_line = false;
                continue;
            }
            if !self.mid_line {
                if let Some(code) = marker_code(line, &self.end) {
                    self.done = true;
                    self.pending.clear();
                    return (output, Some(i32::from(code)));
                }
            }
            output.push_str(line);
            output.push('\n');
            self.mid_line = false;
        }
        self.pending.drain(..consumed);
        // Keep only a small candidate header. Non-marker long lines flow immediately.
        if self.pending.len() > self.begin.len().max(self.end.len()) + 32 {
            let n = self.pending.len() - usize::from(self.pending.ends_with('\r'));
            if self.started {
                output.push_str(&self.pending[..n]);
            }
            self.pending.drain(..n);
            self.mid_line = true;
        }
        (output, None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_partial_desktop_end_marker_is_not_a_result_or_output() {
        for partial in ["MCP_END_", "MCP_END_nonce", "MCP_END_nonce 0\r"] {
            let mut parser = MarkerParser::new("MCP_BEGIN_nonce".into(), "MCP_END_nonce".into());
            let (out, exit) = parser.feed(&format!("MCP_BEGIN_nonce\r\nverified\n{partial}"));
            assert_eq!(out, "verified\n");
            assert_eq!(exit, None);
            assert!(parser.drain_partial().is_empty());
        }
        let mut parser = MarkerParser::new("MCP_BEGIN_nonce".into(), "MCP_END_nonce".into());
        parser.feed("MCP_BEGIN_nonce\nordinary UTF-8 输出");
        assert_eq!(parser.drain_partial(), "ordinary UTF-8 输出");
    }
    #[test]
    fn unicode_output_bound_never_splits_a_codepoint() {
        assert_eq!(prefix_len("你好world", 4), 3);
        assert_eq!(prefix_len("你好world", 2), 0);
    }
    #[test]
    fn envelope_has_separate_completion_line_without_subshell() {
        let text = envelope("printf hello", "BEGIN_x", "END_x");
        assert!(text.contains("printf '\\nEND_x %s\\n'"));
        assert!(!text.starts_with('('));
    }
    #[test]
    fn literal_prompt_accepts_same_line_command_output() {
        assert!(literal_prompt_observed(
            "printf output[root@test ~]# ",
            "[root@test ~]#"
        ));
        assert!(literal_prompt_observed(
            "[root@test ~]#\r",
            "[root@test ~]#"
        ));
        assert!(!literal_prompt_observed("[root@test ~]$", "[root@test ~]#"));
        assert!(!literal_prompt_observed("[root@test ~]#", ""));
    }
}
