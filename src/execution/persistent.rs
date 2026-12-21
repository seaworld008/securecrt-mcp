//! Persistent attachment and batch orchestration. Uses the same audited execution path.
use super::*;
use crate::{fault, terminal::*};

#[derive(Default)]
struct CaptureStats {
    commands: usize,
    elapsed: Vec<u64>,
    first_output: Vec<u64>,
    timeouts: usize,
    truncated: usize,
}

impl CaptureStats {
    fn observe(&mut self, job: &Job) {
        self.commands += 1;
        if let Some(end) = job.finished {
            self.elapsed
                .push(end.duration_since(job.created).as_micros() as u64);
        }
        self.first_output.extend(job.first_output_us);
        self.timeouts += usize::from(job.state == State::TimedOut);
        self.truncated += usize::from(job.truncated);
    }

    fn summary(mut self) -> Value {
        // Nearest rank for the bounded retained sample, never a lifetime SLO.
        fn distribution(values: &mut [u64]) -> Value {
            if values.is_empty() {
                return json!({"count": 0});
            }
            values.sort_unstable();
            let rank = |p: usize| values[(values.len() * p).div_ceil(100) - 1];
            json!({"count": values.len(), "p50": rank(50), "p95": rank(95)})
        }
        json!({
            "commands": self.commands, "timed_out": self.timeouts, "truncated": self.truncated,
            "elapsed_us": distribution(&mut self.elapsed),
            "first_output_us": distribution(&mut self.first_output),
        })
    }
}

#[derive(Default)]
pub(super) struct TerminalState {
    attachments: HashMap<String, (Instant, Value)>,
    pub(super) batches: HashMap<String, (String, Value)>,
}
impl Engine {
    pub(super) async fn attachment_value(&self, id: &str) -> Result<Value> {
        let terminal = self.terminal.lock().await;
        let (last, value) = terminal
            .attachments
            .get(id)
            .context("stale_attachment: use the exact handle from this MCP/daemon instance")?;
        if last.elapsed() < Duration::from_secs(600) {
            return Ok(value.clone());
        }
        drop(terminal);
        // The native host is the final authority. A missing or suspended
        // clock at that host cannot extend a locally expired idle lease.
        self.clean_attachments().await;
        self.terminal
            .lock()
            .await
            .attachments
            .get(id)
            .map(|(_, v)| v.clone())
            .context("stale_attachment: idle lease elapsed")
    }

    pub(super) async fn touch_attachment(&self, id: &str) {
        if let Some((renewed, _)) = self.terminal.lock().await.attachments.get_mut(id) {
            *renewed = Instant::now();
        }
    }

    async fn clean_attachments(&self) {
        let busy = self.inner.lock().await.busy.clone();
        self.terminal
            .lock()
            .await
            .attachments
            .retain(|_, (last, value)| {
                last.elapsed() < Duration::from_secs(600)
                    || value["session"]
                        .as_str()
                        .is_some_and(|s| busy.contains_key(s))
            });
    }

    pub async fn attach(&self, p: AttachParams) -> Result<Value> {
        ensure!(
            ["shared", "exclusive", "observe"].contains(&p.mode.as_str()),
            "invalid ownership mode"
        );
        let features = self.bridge.features_for(&p.session).await?;
        ensure!(
            features.fast,
            "bridge_incompatible: upgrade and restart for attachments"
        );
        self.clean_attachments().await;
        ensure!(
            self.terminal.lock().await.attachments.len() < 128,
            "attachment cache full; detach unused attachments"
        );
        let mut value = self
            .bridge
            .call("attach", serde_json::to_value(&p)?)
            .await?;
        let id = value["attachment_id"]
            .as_str()
            .filter(|id| !id.is_empty())
            .context("missing attachment_id")?
            .to_owned();
        let generation = p.session.split_once('/').context("stale_session")?.0;
        ensure!(
            value["bridge_instance"] == generation
                && value["session"] == p.session
                && value["mode"] == p.mode
                && id
                    .split_once('/')
                    .is_some_and(|(instance, token)| instance == generation
                        && token.starts_with("attachment/")
                        && token.len() > 11),
            "target_changed: binding identity or ownership mismatch"
        );
        value["host_pid"] = json!(features.host_pid);
        value["checked_begin"] = json!(features.checked_begin);
        let mut registry = self.terminal.lock().await;
        ensure!(
            !registry.attachments.contains_key(&id),
            "target_changed: reused attachment identity"
        );
        if registry.attachments.len() >= 128 {
            drop(registry);
            let _ = self
                .bridge
                .call("detach", json!({"attachment_id":id}))
                .await;
            anyhow::bail!("attachment cache full; detach unused attachments");
        }
        registry
            .attachments
            .insert(id, (Instant::now(), value.clone()));
        Ok(value)
    }

    pub async fn detach(&self, id: &str) -> Result<Value> {
        let attachment = self.attachment_value(id).await?;
        let session = attachment["session"].as_str().context("stale_attachment")?;
        ensure!(
            !self.inner.lock().await.busy.contains_key(session),
            "busy/unresolved: inspect the original receipt before release"
        );
        let result = self
            .bridge
            .call("detach", json!({"attachment_id":id}))
            .await;
        // Explicit close forgets only this exact local binding, including an expired lease.
        self.terminal.lock().await.attachments.remove(id);
        result
    }

    pub async fn attachment_screen(&self, id: &str) -> Result<Value> {
        let attachment = self.attachment_value(id).await?;
        let session = attachment["session"]
            .as_str()
            .context("attachment has no native session")?;
        self.inspect_screen(session).await
    }

    pub async fn inspect_screen(&self, session: &str) -> Result<Value> {
        let started = Instant::now();
        let mut screen = self
            .bridge
            .call("read_screen", json!({"session": session}))
            .await?;
        ensure!(
            screen["session"] == session,
            "target_changed: different screen identity"
        );
        if screen["probe_frame_unchanged"] == false {
            self.inner
                .lock()
                .await
                .invalidate_proofs(session, started, "observed_frame_change");
        }
        self.inspect_completion(session, &mut screen).await;
        Ok(screen)
    }

    pub async fn attachment_heartbeat(&self, id: &str) -> Result<Value> {
        let attachment = self.attachment_value(id).await?;
        let started = Instant::now();
        let response = self
            .bridge
            .call("heartbeat", json!({"attachment_id": id}))
            .await?;
        ensure!(
            response["session"] == attachment["session"] && response["attachment_id"] == id,
            "target_changed: heartbeat identity mismatch"
        );
        if response["context_unchanged"] == false {
            if let Some(session) = response["session"].as_str() {
                self.inner.lock().await.invalidate_proofs(
                    session,
                    started,
                    "observed_input_change",
                );
            }
        }
        self.touch_attachment(id).await;
        Ok(response)
    }

    pub async fn attachment_acknowledge(
        &self,
        id: &str,
        screen_token: String,
        expected_prompt: String,
    ) -> Result<Value> {
        let attachment = self.attachment_value(id).await?;
        let session = attachment["session"]
            .as_str()
            .context("attachment has no native session")?
            .to_owned();
        self.acknowledge_idle(crate::model::ContextParams {
            session,
            screen_token,
            expected_prompt,
        })
        .await
    }

    pub async fn restore_prompt(
        &self,
        id: &str,
        screen_token: String,
        expected_prompt: String,
        confirmed_idle: bool,
    ) -> Result<Value> {
        ensure!(confirmed_idle, "idle confirmation required; nothing sent");
        let attachment = self.attachment_value(id).await?;
        let capabilities = self.bridge.attachment_runtime(id).await?;
        ensure!(
            capabilities["capabilities"]
                .as_array()
                .is_some_and(|items| items.iter().any(|v| v == "restore_prompt")),
            "bridge_incompatible: restore_prompt requires the updated Windows bridge; nothing sent"
        );
        self.audit
            .record(
                "restore_prompt",
                id,
                attachment["session"].as_str().unwrap_or("attachment"),
                "explicit one Enter recovery",
                None,
            )
            .await?;
        self.bridge
            .call(
                "restore_prompt",
                json!({"attachment_id": id, "screen_token": screen_token,
            "expected_prompt": expected_prompt, "confirmed_idle": true}),
            )
            .await
    }

    /// Local retained receipts only. Do not enumerate tabs, poll native screens,
    /// renew attachments, or expose arbitrary labels supplied by a bridge.
    pub async fn desktop_metrics(&self, backend: &str) -> Value {
        self.clean_attachments().await;
        let (attachments, batches) = {
            let terminal = self.terminal.lock().await;
            (terminal.attachments.len(), terminal.batches.len())
        };
        let mut registry = self.inner.lock().await;
        registry.expire(self.config.bridge.job_retention_sec);
        let jobs = &registry.jobs;
        let count = |state| jobs.values().filter(|job| job.state == state).count();
        let mut captures = std::collections::BTreeMap::<&str, CaptureStats>::new();
        for job in jobs.values() {
            let transport = match job.capture_transport.as_deref() {
                Some(
                    name @ ("native_read_string" | "native_raw_log" | "native_session_log"
                    | "screen"),
                ) => name,
                Some(_) => "other",
                None => "unreported",
            };
            captures.entry(transport).or_default().observe(job);
        }
        let captures: serde_json::Map<_, _> = captures
            .into_iter()
            .map(|(name, stats)| (name.to_owned(), stats.summary()))
            .collect();
        json!({
            "backend": backend, "sessions": attachments, "batches": batches,
            "commands": jobs.len(), "operations": registry.operations.len(), "expired_receipts":registry.evicted.len(),
            "completed": count(State::Completed), "unknown": count(State::Unknown),
            "active": count(State::Starting) + count(State::Running),
            "timed_out": count(State::TimedOut), "cancelled": count(State::Cancelled),
            "rejected": count(State::Rejected),
            "requires_idle_ack": jobs.values().filter(|j| j.requires_idle_ack).count(),
            "truncated": jobs.values().filter(|j| j.truncated).count(),
            "late_completions": jobs.values().filter(|j| j.late_exit.is_some()).count(),
            "retained_output_bytes": jobs.values().map(|j| j.output.len()).sum::<usize>(),
            "observed_output_bytes": jobs.values().map(|j| j.output_bytes).sum::<usize>(),
            "poll_calls": jobs.values().map(|j| j.poll_calls).sum::<u64>(),
            "native_read_count": jobs.values().fold(0u64, |sum, j| sum.saturating_add(j.native_reads)),
            "elapsed_us": jobs.values().filter_map(|j| j.finished.map(|t| t.duration_since(j.created).as_micros() as u64)).sum::<u64>(),
            "first_output_us": jobs.values().filter_map(|j| j.first_output_us).sum::<u64>(),
            "commands_with_output": jobs.values().filter(|j| j.first_output_us.is_some()).count(),
            "capture_transports": captures, "bridge": self.bridge.metrics(),
        })
    }

    pub async fn attachment_status(&self, id: &str) -> Result<Value> {
        let value = self.attachment_heartbeat(id).await?;
        Ok(json!({
            "session_id": format!("securecrt/{id}"),
            "backend": "securecrt",
            "mode": "exec",
            "attachment": value,
        }))
    }
    pub async fn exec(&self, p: ExecParams) -> Result<Value> {
        self.exec_guarded(p, None).await
    }

    pub(crate) async fn exec_guarded(&self, p: ExecParams, guard: Option<Guard>) -> Result<Value> {
        let timeout = p.timeout_ms.unwrap_or(if p.mode == CaptureMode::Stream {
            self.config.bridge.max_stream_timeout_ms.min(600000)
        } else {
            self.config.bridge.max_command_timeout_ms.min(30000)
        });
        let wait = p.wait_ms.unwrap_or(
            timeout
                .saturating_add(2 * self.config.bridge.request_timeout_ms)
                .min(50000),
        );
        let max = p.max_bytes.unwrap_or(16384);
        let limits = &self.config.bridge;
        let upper = if p.mode == CaptureMode::Stream {
            limits.max_stream_timeout_ms
        } else {
            limits.max_command_timeout_ms
        };
        let op = p.operation_id.as_deref();
        fault::check("timeout_ms", timeout, 1000, upper, "ms", op)?;
        fault::check("wait_ms", wait, 0, 60000, "ms", op)?;
        fault::check("max_bytes", max as u64, 4, 65536, "bytes", op)?;
        let fingerprint = format!(
            "attachment:{}",
            sha256_hex(serde_json::to_vec(&json!({
            "guard":guard,"attachment":p.attachment_id,"command":p.command,"mode":p.mode,"timeout":timeout,"wait_for":p.wait_for,"expected_prompt":p.expected_prompt,"prefer_native_log":p.prefer_native_log}))?)
        );
        // A repeat is a local lookup even if the original window went away,
        // its attachment expired or the feature cache has since been evicted.
        // submit_internal repeats the check atomically with reservation.
        if let Some(operation) = op {
            let existing = self.inner.lock().await.operations.get(operation).cloned();
            if let Some((id, prior)) = existing {
                ensure!(
                    prior == fingerprint,
                    "operation_id conflict: parameters differ; nothing sent"
                );
                return self.wait_result(&id, wait, max).await;
            }
        }
        let a = self
            .attachment_value(&p.attachment_id)
            .await
            .context("stale_attachment: attach using this persistent MCP/daemon instance")?;
        ensure!(
            a["mode"] != "observe",
            "observe attachment does not permit commands"
        );
        let job = self
            .submit_internal(
                ExecuteParams {
                    session: a["session"]
                        .as_str()
                        .context("invalid attachment session")?
                        .into(),
                    attachment_id: Some(p.attachment_id.clone()),
                    screen_token: String::new(),
                    expected_prompt: p.expected_prompt.unwrap_or_default(),
                    operation_id: p.operation_id.unwrap_or_else(|| Uuid::new_v4().to_string()),
                    command: p.command,
                    mode: p.mode,
                    wait_for: p.wait_for,
                    timeout_ms: Some(timeout),
                    settle_ms: None,
                    prefer_native_log: p.prefer_native_log,
                },
                Some(fingerprint),
                guard,
                wait,
            )
            .await?;
        self.touch_attachment(&p.attachment_id).await;
        self.wait_result(
            job["command_id"].as_str().context("missing command_id")?,
            wait,
            max,
        )
        .await
    }
    pub async fn exec_batch(&self, p: BatchParams) -> Result<Value> {
        ensure!(
            !p.commands.is_empty() && p.commands.len() <= 20,
            "batch needs 1..20 explicit commands"
        );
        ensure!(
            p.commands.iter().map(String::len).sum::<usize>() <= 32768,
            "batch input exceeds 32 KiB"
        );
        if let Some(ms) = p.timeout_ms {
            fault::check(
                "timeout_ms",
                ms,
                1000,
                self.config.bridge.max_command_timeout_ms,
                "ms",
                p.operation_id.as_deref(),
            )?;
        }
        let policy = p.on_error.as_deref().unwrap_or("stop");
        ensure!(
            ["stop", "continue"].contains(&policy),
            "on_error must be stop or continue"
        );
        self.attachment_value(&p.attachment_id)
            .await
            .context("stale_attachment")?;
        for command in &p.commands {
            let d = self.policy.classify_command(command);
            ensure!(
                d.decision == Decision::Allow,
                "batch preflight rejected before any send: {}",
                d.reason
            );
        }
        let id = p
            .operation_id
            .clone()
            .unwrap_or_else(|| Uuid::new_v4().to_string());
        ensure!(
            !id.is_empty()
                && id.len() <= 96
                && id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b)),
            "invalid batch operation_id"
        );
        let hash = sha256_hex(serde_json::to_vec(&p)?);
        let initial =
            json!({"batch_id":id,"state":"running","results":[],"automatic_replay":false});
        {
            let mut state = self.terminal.lock().await;
            if let Some((old, value)) = state.batches.get(&id) {
                ensure!(old == &hash, "operation_id conflict");
                return Ok(value.clone());
            }
            ensure!(
                state.batches.len() < 128,
                "batch ledger full; complete work before restarting"
            );
            state.batches.insert(id.clone(), (hash, initial.clone()));
        }
        let engine = self.clone();
        let batch = id.clone();
        tokio::spawn(async move {
            let mut stopped = false;
            for (index, command) in p.commands.iter().enumerate() {
                let op = format!("batch-{}", sha256_hex(format!("{batch}:{index}")));
                let result = engine
                    .exec(ExecParams {
                        attachment_id: p.attachment_id.clone(),
                        command: command.clone(),
                        mode: CaptureMode::Posix,
                        expected_prompt: None,
                        operation_id: Some(op),
                        timeout_ms: p.timeout_ms,
                        wait_ms: Some(60000),
                        max_bytes: Some(1024),
                        wait_for: None,
                        prefer_native_log: p.prefer_native_log,
                    })
                    .await;
                let mut result = result.unwrap_or_else(|e| fault::details(&e));
                while matches!(result["state"].as_str(), Some("starting" | "running")) {
                    let Some(cid) = result["command_id"].as_str() else {
                        break;
                    };
                    result = engine
                        .wait_result(cid, 60000, 1024)
                        .await
                        .unwrap_or_else(|e| fault::details(&e));
                }
                result["index"] = json!(index);
                stopped = result["state"] != "completed"
                    || result["requires_idle_ack"] == true
                    || (p.on_error.as_deref() != Some("continue")
                        && result["exit_code"].as_i64() != Some(0));
                let mut state = engine.terminal.lock().await;
                if let Some((_, value)) = state.batches.get_mut(&batch) {
                    value["results"].as_array_mut().unwrap().push(result);
                }
                drop(state);
                if stopped {
                    break;
                }
            }
            if let Some((_, value)) = engine.terminal.lock().await.batches.get_mut(&batch) {
                value["state"] = json!(if stopped { "stopped" } else { "completed" });
            }
        });
        Ok(initial)
    }
    pub async fn batch_status(&self, id: &str) -> Result<Value> {
        self.terminal
            .lock()
            .await
            .batches
            .get(id)
            .map(|(_, v)| v.clone())
            .context("unknown batch_id; never replay")
    }
    pub async fn stream_read(&self, p: StreamReadParams) -> Result<Value> {
        let wait = p.wait_ms.unwrap_or(1000);
        ensure!(wait <= 60000, "invalid wait_ms");
        self.read_page(
            OutputParams {
                command_id: p.command_id,
                cursor: p.cursor,
                max_bytes: p.max_bytes,
            },
            wait,
        )
        .await
    }
    pub async fn stream_write(&self, p: StreamWriteParams) -> Result<Value> {
        ensure!(
            self.policy.raw_send_allowed(),
            crate::fault::ControlDenied::RawInput
        );
        ensure!(
            !p.text.is_empty() && p.text.len() <= 8192,
            "invalid raw input length"
        );
        // This is explicit raw input, not a claim that fragments can be classified as shell commands.
        let session = {
            let registry = self.inner.lock().await;
            let j = registry.jobs.get(&p.command_id).context("unknown stream")?;
            ensure!(
                j.stream && j.state.active(),
                "not an active interactive stream"
            );
            j.session.clone()
        };
        self.audit
            .record(
                "stream_write",
                &p.command_id,
                &session,
                "explicit raw input",
                Some(&p.text),
            )
            .await?;
        self.bridge.call_capture(&session, "stream_write",json!({"capture_id":p.command_id,"text":p.text,"append_enter":p.append_enter.unwrap_or(true)})).await
    }
    pub async fn stream_close(&self, id: &str) -> Result<Value> {
        let session = {
            let registry = self.inner.lock().await;
            let j = registry.jobs.get(id).context("unknown stream")?;
            ensure!(j.stream && j.state.active(), "not an active stream");
            j.session.clone()
        };
        self.audit
            .record(
                "stream_close",
                id,
                &session,
                "stop capture only; no remote interrupt",
                None,
            )
            .await?;
        if let Some(j) = self.inner.lock().await.jobs.get(id) {
            j.stop.store(true, Ordering::SeqCst);
        }
        self.wait_result(id, 5000, 16384).await
    }
    pub async fn latency(&self, samples: u32) -> Result<Value> {
        ensure!(
            (1..=100).contains(&samples),
            "latency samples must be 1..100"
        );
        let mut values = Vec::new();
        let mut runtime = Value::Null;
        for _ in 0..samples {
            let t = Instant::now();
            runtime = self.bridge.call("ping", json!({})).await?;
            values.push(t.elapsed().as_micros() as u64);
        }
        values.sort_unstable();
        let count = values.len();
        Ok(
            json!({"samples":count,"p50_us":values[count/2],"p95_us":values[(count*95/100).min(count-1)],
            "min_us":values[0],"max_us":values[count-1],"transport":self.bridge.metrics(),"runtime":runtime,
            "scope":"local connector ping only; excludes SSH command, VPN, LLM and approval latency","sent":false}),
        )
    }
}

impl Engine {
    pub async fn quiescent(&self) -> Result<()> {
        ensure!(
            self.inner.lock().await.busy.is_empty(),
            "cannot stop daemon with active/unresolved jobs; inspect and resolve first"
        );
        ensure!(
            !self
                .terminal
                .lock()
                .await
                .batches
                .values()
                .any(|(_, b)| b["state"] == "running"),
            "cannot stop daemon with active batch"
        );
        Ok(())
    }
}
