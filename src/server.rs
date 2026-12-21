use crate::{connector::ConnectorBackend, execution::Engine};
use rmcp::{ErrorData as McpError, handler::server::wrapper::Parameters, tool, tool_router};
use serde_json::{Value, json};
use tokio::time::Duration;

mod protocol;

#[derive(Clone)]
pub struct SecureCrtServer {
    engine: Engine,
    xshell: Option<Engine>,
}
impl SecureCrtServer {
    pub fn new(engine: Engine, xshell: Option<Engine>) -> Self {
        Self { engine, xshell }
    }

    async fn operation_status(
        &self,
        operation: &str,
        backend: Option<ConnectorBackend>,
    ) -> anyhow::Result<Value> {
        let mut matches = Vec::new();
        for (name, engine) in [
            (ConnectorBackend::Securecrt, Some(&self.engine)),
            (ConnectorBackend::Xshell, self.xshell.as_ref()),
            (ConnectorBackend::Openssh, None),
        ] {
            if backend.is_some_and(|b| b != name) {
                continue;
            }
            let id = match engine {
                Some(engine) => engine.operation_command(operation).await,
                None if name == ConnectorBackend::Openssh => {
                    self.engine.connectors.operation_command(operation).await
                }
                _ => None,
            };
            if let Some(id) = id {
                matches.push((name, engine, id));
            }
        }
        let [(name, engine, id)] = matches.as_slice() else {
            return Err(crate::fault::BridgeFault {
                message: if matches.is_empty() {
                    "unknown/expired operation_id in this process; never infer non-execution"
                } else {
                    "ambiguous operation_id: specify backend or use command_id"
                }
                .into(),
                sent: None,
            }
            .into());
        };
        let mut receipt = match engine {
            Some(engine) => engine.status(id).await,
            None => self.engine.connectors.command_status(id).await,
        }
        .map_err(|_| crate::fault::BridgeFault {
            message: "unknown/expired operation_id receipt; never infer non-execution".into(),
            sent: None,
        })?;
        receipt["backend"] = json!(name);
        Ok(receipt)
    }

    async fn command_engine(&self, id: &str) -> &Engine {
        if let Some(xshell) = &self.xshell {
            if xshell.owns_command(id).await {
                return xshell;
            }
        }
        &self.engine
    }
}
fn result(value: anyhow::Result<Value>) -> Result<rmcp::model::CallToolResult, McpError> {
    value
        .map(rmcp::model::CallToolResult::structured)
        .map_err(|e| McpError::invalid_params(e.to_string(), Some(crate::fault::details(&e))))
}

fn project_screen(mut value: Value, p: &crate::connector::ConnectorScreenParams) -> Value {
    let text = value["text"].as_str().unwrap_or("");
    let original_bytes = text.len();
    // Get2 reads the full screen, including unused rows below the cursor.
    // Preserve a real blank input row, full-frame recovery and any nonblank
    // suffix (e.g. a full-screen application with the cursor in the middle).
    let text = if p.tail_lines.is_some() || p.max_bytes.is_some() {
        value["cursor_row"]
            .as_u64()
            .zip(value["rows"].as_u64())
            .filter(|&(cursor, rows)| cursor > 0 && cursor < rows)
            .and_then(|(cursor, _)| text.match_indices('\n').nth(cursor as usize - 1))
            .filter(|&(at, _)| text[at..].trim_matches([' ', '\t', '\r', '\n']).is_empty())
            .map_or(text, |(at, _)| text[..at].trim_end_matches('\r'))
    } else {
        text
    };
    let mut start = 0;
    if p.context_only == Some(true) {
        start = text.len();
    } else if let Some(lines) = p.tail_lines {
        start = text
            .match_indices('\n')
            .rev()
            .nth(lines - 1)
            .map_or(0, |(i, _)| i + 1);
    }
    start = start.max(text.len().saturating_sub(p.max_bytes.unwrap_or(65536)));
    while !text.is_char_boundary(start) {
        start += 1;
    }
    let projected = text[start..].to_owned();
    let omitted = original_bytes - projected.len();
    value["text"] = json!(projected);
    value["screen_text_omitted_bytes"] = json!(omitted);
    value["screen_text_total_bytes"] = json!(original_bytes);
    value["screen_text_truncated"] = json!(omitted > 0);
    value["screen_token_scope"] = json!("full_native_frame");
    value
}

fn desktop_target(session: &mut Value, backend: &str) {
    session["backend"] = json!(backend);
    session["target"] = session["id"].clone();
    session["handle_kind"] = json!("discovery");
    session["requires_open"] = json!(true);
    // Keep the historical alias for readers that inspect screens by discovery ID.
    session["session_id"] = session["id"].clone();
}

fn native_terminal_capabilities(native: &Value) -> Value {
    let mut capabilities = json!([
        "exec",
        "batch",
        "screen_read",
        "interrupt",
        "acknowledge",
        "reuse_authenticated_session"
    ]);
    for feature in ["restore_prompt", "native_log_capture"] {
        if native
            .as_array()
            .is_some_and(|items| items.iter().any(|v| v == feature))
        {
            capabilities.as_array_mut().unwrap().push(json!(feature));
        }
    }
    capabilities
}

fn namespace_batch(mut value: Value, backend: &str) -> anyhow::Result<Value> {
    let id = value["batch_id"]
        .as_str()
        .ok_or_else(|| anyhow::anyhow!("batch response omitted batch_id"))?;
    value["batch_id"] = json!(format!("{backend}/{id}"));
    Ok(value)
}

#[tool_router]
impl SecureCrtServer {
    #[tool(
        description = "List sessions. For SecureCRT/Xshell, pass the selected target to connector_open before executing. The discovery ID is NOT an execution handle.",
        annotations(read_only_hint = true, destructive_hint = false)
    )]
    async fn connector_list(&self) -> Result<rmcp::model::CallToolResult, McpError> {
        // Independent read-only probes share wall time, never a terminal lane.
        // Keep the larger Xshell budget for cold multi-process discovery.
        let (securecrt, xshell, openssh) = tokio::join!(
            self.engine
                .bridge
                .probe_sessions(self.engine.bridge.securecrt_discovery_budget()),
            async {
                match &self.xshell {
                    Some(engine) => {
                        Some(engine.bridge.probe_sessions(Duration::from_secs(3)).await)
                    }
                    None => None,
                }
            },
            self.engine.connectors.list(),
        );
        result(
            async {
                let openssh = openssh?;
                let mut response = json!({
                    "securecrt": [],
                    "xshell": [],
                    "xshell_enumeration": "unavailable",
                    "openssh": openssh["sessions"].clone(),
                });
                match securecrt {
                    Ok(value) => {
                        if let Some(discovery)=value.get("discovery") {
                            response["securecrt_discovery"]=discovery.clone();
                        }
                        response["securecrt"] = json!(value["sessions"]
                            .as_array()
                            .cloned()
                            .unwrap_or_default()
                            .into_iter()
                            .map(|mut session| {
                                desktop_target(&mut session, "securecrt");
                                session["capabilities"] = native_terminal_capabilities(&session["capabilities"]);
                                session
                            })
                            .collect::<Vec<_>>());
                    }
                    Err(error) => response["securecrt_error"] = json!(error.to_string()),
                }
                if let Some(probe) = xshell {
                    match probe {
                        Ok(value) => {
                            response["xshell"] = value["sessions"].clone();
                            response["xshell_enumeration"] = value["enumeration"].clone();
                            if value.get("discovery").is_some() {
                                response["xshell_discovery"] = value["discovery"].clone();
                            }
                            if let Some(sessions) = response["xshell"].as_array_mut() {
                                for session in sessions {
                                    desktop_target(session, "xshell");
                                    let mut capabilities = native_terminal_capabilities(&session["capabilities"]);
                                    capabilities.as_array_mut().unwrap().push(json!("named_session_discovery"));
                                    session["capabilities"] = capabilities;
                                }
                            }
                        }
                        Err(error) => response["xshell_error"] = json!(error.to_string()),
                    }
                } else {
                    response["xshell_error"] = json!("Xshell bridge is not configured; run init and start mcp-xshell.js inside Xshell");
                }
                Ok(response)
            }
            .await,
        )
    }

    #[tool(
        description = "Open an explicit persistent OpenSSH command or PTY session, or bind an existing SecureCRT or Xshell command session. Uses the user's ssh_config, Agent and known_hosts for OpenSSH; never stores credentials.",
        annotations(read_only_hint = false, destructive_hint = false)
    )]
    async fn connector_open(
        &self,
        Parameters(p): Parameters<crate::connector::ConnectorOpenParams>,
    ) -> Result<rmcp::model::CallToolResult, McpError> {
        if p.backend == crate::connector::ConnectorBackend::Xshell {
            let Some(xshell) = &self.xshell else {
                return result(Err(anyhow::anyhow!(
                    "Xshell bridge is not configured; run init and start mcp-xshell.js inside Xshell"
                )));
            };
            if p.mode != crate::connector::ConnectorMode::Exec {
                return result(Err(anyhow::anyhow!(
                    "Xshell backend exposes screen-backed exec only; native PTY is unavailable"
                )));
            }
            let value = xshell
                .attach(crate::terminal::AttachParams {
                    session: p.target,
                    mode: "shared".into(),
                    expected_prompt: None,
                })
                .await
                .map(|mut value| {
                    let attachment = value["attachment_id"]
                        .as_str()
                        .unwrap_or_default()
                        .to_owned();
                    let instance = value["bridge_instance"].as_str().unwrap_or_default();
                    let attachment = if !instance.is_empty()
                        && !attachment.starts_with(&(instance.to_owned() + "/"))
                    {
                        format!("{instance}/{attachment}")
                    } else {
                        attachment
                    };
                    value["handle_kind"] = json!("attachment");
                    value["requires_open"] = json!(false);
                    value["attachment_id"] = json!(attachment);
                    value["session_id"] = json!(format!("xshell/{attachment}"));
                    value["backend"] = json!("xshell");
                    value
                });
            return result(value);
        }
        if p.backend == crate::connector::ConnectorBackend::Securecrt {
            if p.mode != crate::connector::ConnectorMode::Exec {
                return result(Err(anyhow::anyhow!(
                    "SecureCRT backend supports connector exec mode only; use connector_stream_open for an OpenSSH PTY"
                )));
            }
            let value = self
                .engine
                .attach(crate::terminal::AttachParams {
                    session: p.target,
                    mode: "shared".into(),
                    expected_prompt: None,
                })
                .await
                .map(|mut value| {
                    let attachment = value["attachment_id"]
                        .as_str()
                        .unwrap_or_default()
                        .to_owned();
                    value["handle_kind"] = json!("attachment");
                    value["requires_open"] = json!(false);
                    value["session_id"] = json!(format!("securecrt/{attachment}"));
                    value["backend"] = json!("securecrt");
                    value
                });
            return result(value);
        }
        result(self.engine.connectors.open(p).await)
    }

    #[tool(
        description = "Execute once on a bound SecureCRT, Xshell or OpenSSH exec session. Use the session_id from connector_open. For long commands use a short wait_ms and a sufficient timeout_ms, then poll connector_get_status. Never replay an unknown outcome.",
        annotations(
            read_only_hint = false,
            destructive_hint = true,
            idempotent_hint = false
        )
    )]
    async fn connector_exec(
        &self,
        Parameters(p): Parameters<crate::connector::ConnectorExecParams>,
    ) -> Result<rmcp::model::CallToolResult, McpError> {
        if let Some(attachment) = p.session_id.strip_prefix("xshell/") {
            let Some(xshell) = &self.xshell else {
                return result(Err(anyhow::anyhow!("Xshell bridge is unavailable")));
            };
            return result(
                xshell
                    .exec(crate::terminal::ExecParams {
                        attachment_id: attachment.to_owned(),
                        command: p.command,
                        mode: p.mode.unwrap_or_default(),
                        expected_prompt: p.expected_prompt,
                        operation_id: p.operation_id,
                        timeout_ms: p.timeout_ms,
                        wait_ms: p.wait_ms,
                        max_bytes: p.max_bytes,
                        wait_for: p.wait_for,
                        prefer_native_log: p.prefer_native_log,
                    })
                    .await,
            );
        }
        if let Some(attachment) = p.session_id.strip_prefix("securecrt/") {
            return result(
                self.engine
                    .exec(crate::terminal::ExecParams {
                        attachment_id: attachment.to_owned(),
                        command: p.command,
                        mode: p.mode.unwrap_or_default(),
                        expected_prompt: p.expected_prompt,
                        operation_id: p.operation_id,
                        timeout_ms: p.timeout_ms,
                        wait_ms: p.wait_ms,
                        max_bytes: p.max_bytes,
                        wait_for: p.wait_for,
                        prefer_native_log: p.prefer_native_log,
                    })
                    .await,
            );
        }
        result(self.engine.connectors.exec(p).await)
    }

    #[tool(
        description = "Run up to 20 sequential commands on a bound SecureCRT, Xshell or OpenSSH session. Desktop batches return a batch_id for connector_get_batch_status. Unknown outcomes always stop the batch.",
        annotations(
            read_only_hint = false,
            destructive_hint = true,
            idempotent_hint = false
        )
    )]
    async fn connector_exec_batch(
        &self,
        Parameters(p): Parameters<crate::connector::ConnectorBatchParams>,
    ) -> Result<rmcp::model::CallToolResult, McpError> {
        if let Some(attachment) = p.session_id.strip_prefix("xshell/") {
            let Some(xshell) = &self.xshell else {
                return result(Err(anyhow::anyhow!("Xshell bridge is unavailable")));
            };
            return result(
                xshell
                    .exec_batch(crate::terminal::BatchParams {
                        attachment_id: attachment.to_owned(),
                        commands: p.commands,
                        operation_id: p.operation_id,
                        on_error: p.on_error,
                        timeout_ms: p.timeout_ms,
                        prefer_native_log: p.prefer_native_log,
                    })
                    .await
                    .and_then(|value| namespace_batch(value, "xshell")),
            );
        }
        if let Some(attachment) = p.session_id.strip_prefix("securecrt/") {
            return result(
                self.engine
                    .exec_batch(crate::terminal::BatchParams {
                        attachment_id: attachment.to_owned(),
                        commands: p.commands,
                        operation_id: p.operation_id,
                        on_error: p.on_error,
                        timeout_ms: p.timeout_ms,
                        prefer_native_log: p.prefer_native_log,
                    })
                    .await
                    .and_then(|value| namespace_batch(value, "securecrt")),
            );
        }
        result(
            self.engine
                .connectors
                .batch(p)
                .await
                .and_then(|value| namespace_batch(value, "openssh")),
        )
    }

    #[tool(
        description = "Read progress and results for a SecureCRT or Xshell batch. This only reads the existing batch and never sends or retries commands.",
        annotations(read_only_hint = true, destructive_hint = false)
    )]
    async fn connector_get_batch_status(
        &self,
        Parameters(p): Parameters<crate::terminal::BatchStatusParams>,
    ) -> Result<rmcp::model::CallToolResult, McpError> {
        if let Some(id) = p.batch_id.strip_prefix("securecrt/") {
            return result(
                self.engine
                    .batch_status(id)
                    .await
                    .and_then(|value| namespace_batch(value, "securecrt")),
            );
        }
        if let Some(id) = p.batch_id.strip_prefix("xshell/") {
            return result(match &self.xshell {
                Some(xshell) => xshell
                    .batch_status(id)
                    .await
                    .and_then(|value| namespace_batch(value, "xshell")),
                None => Err(anyhow::anyhow!("Xshell bridge is unavailable")),
            });
        }
        if p.batch_id.starts_with("openssh/") {
            return result(Err(anyhow::anyhow!(
                "OpenSSH batches complete in connector_exec_batch; no separate status ledger is retained"
            )));
        }
        result(Err(anyhow::anyhow!(
            "batch_id must include its connector backend"
        )))
    }

    #[tool(
        description = "Read a connector command's bounded output by absolute cursor. Output is retained by command_id and this call never replays the command.",
        annotations(read_only_hint = true, destructive_hint = false)
    )]
    async fn connector_read(
        &self,
        Parameters(p): Parameters<crate::connector::ConnectorReadParams>,
    ) -> Result<rmcp::model::CallToolResult, McpError> {
        match self.engine.connectors.read(p.clone()).await {
            Ok(value) => result(Ok(value)),
            Err(_) => result(
                self.command_engine(&p.command_id)
                    .await
                    .output(crate::model::OutputParams {
                        command_id: p.command_id,
                        cursor: p.cursor.and_then(|v| usize::try_from(v).ok()),
                        max_bytes: p.max_bytes,
                    })
                    .await,
            ),
        }
    }

    #[tool(
        description = "Inspect a desktop screen. A matching late POSIX marker may add late_completion evidence, never an automatic acknowledgement. Returns a fresh token for guarded recovery.",
        annotations(read_only_hint = true, destructive_hint = false)
    )]
    async fn connector_read_screen(
        &self,
        Parameters(p): Parameters<crate::connector::ConnectorScreenParams>,
    ) -> Result<rmcp::model::CallToolResult, McpError> {
        if p.tail_lines.is_some_and(|n| !(1..=200).contains(&n))
            || p.max_bytes.is_some_and(|n| !(4..=65536).contains(&n))
        {
            return result(Err(anyhow::anyhow!("invalid screen tail_lines/max_bytes")));
        }
        let project = |value| project_screen(value, &p);
        if let Some(attachment) = p.session_id.strip_prefix("xshell/") {
            let Some(xshell) = &self.xshell else {
                return result(Err(anyhow::anyhow!("Xshell bridge is unavailable")));
            };
            return result(xshell.attachment_screen(attachment).await.map(project));
        }
        if let Some(attachment) = p.session_id.strip_prefix("securecrt/") {
            return result(self.engine.attachment_screen(attachment).await.map(project));
        }
        result(self.engine.inspect_screen(&p.session_id).await.map(project))
    }

    #[tool(
        description = "Explicitly restore an overwritten prompt by sending one Enter. Requires confirmed idle, a fresh screen token, the original expected prompt, owned POSIX completion evidence and a blank input line. Never interrupts or repeats a command. Windows screen backends only; unsupported bridges reject before sending.",
        annotations(read_only_hint = false, destructive_hint = true)
    )]
    async fn connector_restore_prompt(
        &self,
        Parameters(p): Parameters<crate::connector::ConnectorRestorePromptParams>,
    ) -> Result<rmcp::model::CallToolResult, McpError> {
        let (engine, attachment) = if let Some(id) = p.session_id.strip_prefix("securecrt/") {
            (&self.engine, id)
        } else if let Some(id) = p.session_id.strip_prefix("xshell/") {
            let Some(engine) = &self.xshell else {
                return result(Err(anyhow::anyhow!("Xshell bridge is unavailable")));
            };
            (engine, id)
        } else {
            return result(Err(anyhow::anyhow!(
                "restore_prompt requires a screen attachment"
            )));
        };
        result(
            engine
                .restore_prompt(
                    attachment,
                    p.screen_token,
                    p.expected_prompt,
                    p.confirmed_idle,
                )
                .await,
        )
    }

    #[tool(
        description = "Get status by exactly one session_id, command_id or command operation_id. Optional backend disambiguates operation_id. No command is resent. Inspect connector_read_screen for late completion evidence.",
        annotations(read_only_hint = true, destructive_hint = false)
    )]
    async fn connector_get_status(
        &self,
        Parameters(p): Parameters<crate::connector::ConnectorStatusParams>,
    ) -> Result<rmcp::model::CallToolResult, McpError> {
        if let Some(operation) = &p.operation_id {
            if p.session_id.is_some() || p.command_id.is_some() || operation.is_empty() {
                return result(Err(anyhow::anyhow!(
                    "invalid selector: provide exactly one of session_id, command_id or operation_id"
                )));
            }
            return result(self.operation_status(operation, p.backend).await);
        }
        if p.backend.is_some() || p.session_id.is_some() == p.command_id.is_some() {
            return result(Err(anyhow::anyhow!(
                "invalid selector: provide one ID; backend is only for operation_id"
            )));
        }
        if let Some(session_id) = p.session_id.as_deref() {
            if let Some(attachment) = session_id.strip_prefix("xshell/") {
                let Some(xshell) = &self.xshell else {
                    return result(Err(anyhow::anyhow!("Xshell bridge is unavailable")));
                };
                return result(xshell.attachment_status(attachment).await.map(|mut value| {
                    value["backend"] = json!("xshell");
                    value["session_id"] = json!(session_id);
                    value
                }));
            }
            if let Some(attachment) = session_id.strip_prefix("securecrt/") {
                return result(self.engine.attachment_status(attachment).await);
            }
        }
        if let Some(session_id) = p.session_id {
            return result(
                self.engine
                    .connectors
                    .status(crate::connector::ConnectorSessionParams { session_id })
                    .await,
            );
        }
        let command_id = p.command_id.expect("validated command selector");
        if let Ok(status) = self.engine.connectors.command_status(&command_id).await {
            return result(Ok(status));
        }
        result(
            self.command_engine(&command_id)
                .await
                .status(&command_id)
                .await,
        )
    }

    #[tool(
        description = "Open a persistent OpenSSH PTY session for logs, REPLs, pagers and interactive programs. Screen-backed desktop connectors expose exec and screen capabilities instead of a native PTY.",
        annotations(read_only_hint = false, destructive_hint = false)
    )]
    async fn connector_stream_open(
        &self,
        Parameters(p): Parameters<crate::connector::ConnectorOpenParams>,
    ) -> Result<rmcp::model::CallToolResult, McpError> {
        if p.backend != crate::connector::ConnectorBackend::Openssh {
            return result(Err(anyhow::anyhow!(
                "connector_stream_open requires backend=openssh; this backend has no native PTY capability"
            )));
        }
        let mut p = p;
        p.mode = crate::connector::ConnectorMode::Pty;
        result(self.engine.connectors.open(p).await)
    }

    #[tool(
        description = "Read incremental OpenSSH PTY output by absolute cursor. Reports gaps when the bounded ring buffer overwrites old output.",
        annotations(read_only_hint = true, destructive_hint = false)
    )]
    async fn connector_stream_read(
        &self,
        Parameters(p): Parameters<crate::connector::ConnectorReadParams>,
    ) -> Result<rmcp::model::CallToolResult, McpError> {
        result(self.engine.connectors.stream_read(p).await)
    }

    #[tool(
        description = "Send explicit raw input to an OpenSSH PTY session. The client/model owns approval and password handling.",
        annotations(
            read_only_hint = false,
            destructive_hint = true,
            idempotent_hint = false
        )
    )]
    async fn connector_stream_write(
        &self,
        Parameters(p): Parameters<crate::connector::ConnectorWriteParams>,
    ) -> Result<rmcp::model::CallToolResult, McpError> {
        result(self.engine.connectors.write(p).await)
    }

    #[tool(
        description = "Resize an OpenSSH PTY session.",
        annotations(read_only_hint = false, destructive_hint = false)
    )]
    async fn connector_resize(
        &self,
        Parameters(p): Parameters<crate::connector::ConnectorResizeParams>,
    ) -> Result<rmcp::model::CallToolResult, McpError> {
        result(self.engine.connectors.resize(p).await)
    }

    #[tool(
        description = "Send an explicit interrupt to a connector command or OpenSSH session. This does not prove remote termination.",
        annotations(
            read_only_hint = false,
            destructive_hint = true,
            idempotent_hint = false
        )
    )]
    async fn connector_interrupt(
        &self,
        Parameters(p): Parameters<crate::connector::ConnectorInterruptParams>,
    ) -> Result<rmcp::model::CallToolResult, McpError> {
        match (p.session_id, p.command_id) {
            (Some(session_id), None) if session_id.starts_with("securecrt/") => result(Err(
                anyhow::anyhow!("SecureCRT interrupt requires command_id"),
            )),
            (Some(session_id), None) => result(
                self.engine
                    .connectors
                    .interrupt(crate::connector::ConnectorSessionParams { session_id })
                    .await,
            ),
            (None, Some(command_id)) => result(
                self.command_engine(&command_id)
                    .await
                    .interrupt(&command_id)
                    .await,
            ),
            _ => result(Err(anyhow::anyhow!(
                "provide exactly one session_id or command_id"
            ))),
        }
    }

    #[tool(
        description = "Acknowledge that the operator inspected an unresolved connector session and confirmed its shell is idle. Screen-backed sessions require a fresh screen_token and exact expected_prompt. This does not prove remote termination.",
        annotations(
            read_only_hint = false,
            destructive_hint = true,
            idempotent_hint = false
        )
    )]
    async fn connector_acknowledge(
        &self,
        Parameters(p): Parameters<crate::connector::ConnectorAcknowledgeParams>,
    ) -> Result<rmcp::model::CallToolResult, McpError> {
        if !p.confirmed_idle {
            return result(Err(anyhow::anyhow!(
                "confirmed_idle must be true after inspecting the original session"
            )));
        }
        if let Some(attachment) = p.session_id.strip_prefix("securecrt/") {
            let (Some(screen_token), Some(expected_prompt)) = (p.screen_token, p.expected_prompt)
            else {
                return result(Err(anyhow::anyhow!(
                    "SecureCRT acknowledgement requires screen_token and expected_prompt"
                )));
            };
            return result(
                self.engine
                    .attachment_acknowledge(attachment, screen_token, expected_prompt)
                    .await,
            );
        }
        if let Some(attachment) = p.session_id.strip_prefix("xshell/") {
            let (Some(screen_token), Some(expected_prompt)) = (p.screen_token, p.expected_prompt)
            else {
                return result(Err(anyhow::anyhow!(
                    "Xshell acknowledgement requires screen_token and expected_prompt"
                )));
            };
            let Some(xshell) = &self.xshell else {
                return result(Err(anyhow::anyhow!("Xshell bridge is unavailable")));
            };
            return result(
                xshell
                    .attachment_acknowledge(attachment, screen_token, expected_prompt)
                    .await,
            );
        }
        result(self.engine.connectors.acknowledge(p).await)
    }

    #[tool(
        description = "Renew a screen-backed connector lease or report a persistent connector session. No remote command is sent.",
        annotations(read_only_hint = true, destructive_hint = false)
    )]
    async fn connector_heartbeat(
        &self,
        Parameters(p): Parameters<crate::connector::ConnectorHeartbeatParams>,
    ) -> Result<rmcp::model::CallToolResult, McpError> {
        if let Some(attachment) = p.session_id.strip_prefix("securecrt/") {
            return result(self.engine.attachment_heartbeat(attachment).await);
        }
        if let Some(attachment) = p.session_id.strip_prefix("xshell/") {
            let Some(xshell) = &self.xshell else {
                return result(Err(anyhow::anyhow!("Xshell bridge is unavailable")));
            };
            return result(xshell.attachment_heartbeat(attachment).await);
        }
        result(
            self.engine
                .connectors
                .status(crate::connector::ConnectorSessionParams {
                    session_id: p.session_id,
                })
                .await,
        )
    }

    #[tool(
        description = "Close a connector session or release a screen-backed attachment. Remote termination is not claimed.",
        annotations(
            read_only_hint = false,
            destructive_hint = true,
            idempotent_hint = false
        )
    )]
    async fn connector_close(
        &self,
        Parameters(p): Parameters<crate::connector::ConnectorSessionParams>,
    ) -> Result<rmcp::model::CallToolResult, McpError> {
        if let Some(attachment) = p.session_id.strip_prefix("securecrt/") {
            return result(self.engine.detach(attachment).await);
        }
        if let Some(attachment) = p.session_id.strip_prefix("xshell/") {
            let Some(xshell) = &self.xshell else {
                return result(Err(anyhow::anyhow!("Xshell bridge is unavailable")));
            };
            return result(xshell.detach(attachment).await);
        }
        result(self.engine.connectors.close(p).await)
    }

    #[tool(
        description = "Report local counts across backends and per-backend retained receipts, capture and bridge metrics. Desktop sessions count cached attachments, not live tabs. Does not contact terminals.",
        annotations(read_only_hint = true, destructive_hint = false)
    )]
    async fn connector_metrics(&self) -> Result<rmcp::model::CallToolResult, McpError> {
        result(
            async {
                let mut backends = json!({
                    "openssh": self.engine.connectors.metrics().await?,
                    "securecrt": self.engine.desktop_metrics("securecrt").await,
                });
                if let Some(xshell) = &self.xshell {
                    backends["xshell"] = xshell.desktop_metrics("xshell").await;
                }
                let mut totals = json!({
                    "backend": "all", "persistent": true,
                    "scope": "local_retained_commands_and_handles",
                });
                for key in [
                    "sessions",
                    "commands",
                    "completed",
                    "unknown",
                    "retained_output_bytes",
                    "native_read_count",
                ] {
                    let sum = backends
                        .as_object()
                        .unwrap()
                        .values()
                        .filter_map(|entry| entry[key].as_u64())
                        .fold(0u64, u64::saturating_add);
                    totals[key] = json!(sum);
                }
                totals["backends"] = backends;
                Ok(totals)
            }
            .await,
        )
    }
}

#[cfg(test)]
mod screen_tests {
    use super::*;
    use crate::connector::ConnectorScreenParams;

    #[test]
    fn bounded_tail_keeps_the_prompt_and_preserves_the_full_frame_token() {
        let frame = json!({"session": "test", "cursor_row": 3, "rows": 6,
            "text": "older\r\n中文\r\nready$\r\n   \r\n\r\n", "screen_token": "original"});
        let mut params = ConnectorScreenParams {
            session_id: "test".into(),
            tail_lines: Some(2),
            max_bytes: None,
            context_only: None,
        };
        let view = project_screen(frame.clone(), &params);
        assert_eq!(view["text"], "中文\r\nready$");
        assert_eq!(view["screen_token"], "original");
        assert_eq!(
            view["screen_text_omitted_bytes"],
            "older\r\n\r\n   \r\n\r\n".len()
        );
        params.tail_lines = None;
        params.max_bytes = Some(10);
        assert_eq!(project_screen(frame.clone(), &params)["text"], "\r\nready$");
        params.max_bytes = None;
        assert_eq!(
            project_screen(frame.clone(), &params)["text"],
            frame["text"]
        );
        params.tail_lines = Some(1);
        let body = json!({"cursor_row":1,"rows":3,"text":"line\n\nimportant"});
        assert_eq!(project_screen(body, &params)["text"], "important");
        let blank = json!({"cursor_row":2,"rows":4,"text":"previous\n\n\n"});
        assert_eq!(project_screen(blank, &params)["text"], "");
    }
}
