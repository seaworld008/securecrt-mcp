//! Compile a deliberately small language, never forward arbitrary script text
//! through an encoding or a temporary file. Recheck the generated one-line
//! command in the same audited dispatcher as connector_exec.
use super::SecureCrtServer;
use crate::{
    connector::ConnectorExecParams,
    digest::sha256_hex,
    execution::{
        envelope,
        target::{ExpectedTarget, Guard},
    },
    fault,
    model::CaptureMode,
    script::{Interpreter, Receipt, compile},
    terminal::ExecParams,
};
use anyhow::{Context, Result, bail, ensure};
use rmcp::schemars::JsonSchema;
use serde::Deserialize;
use serde_json::Value;

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ScriptParams {
    pub session_id: String,
    pub operation_id: String,
    pub interpreter: Interpreter,
    /// UTF-8, LF or CRLF. No secrets. Inspect the entire source before approving.
    pub source: String,
    pub confirmed_script: bool,
    /// Required on SecureCRT. Each script consumes one identity check.
    pub expected_target: Option<ExpectedTarget>,
    /// Required on OpenSSH. Must exactly match the original exec destination.
    pub expected_destination: Option<String>,
    pub timeout_ms: Option<u64>,
    pub wait_ms: Option<u64>,
    pub max_bytes: Option<usize>,
}

impl SecureCrtServer {
    pub(super) async fn execute_script(&self, p: ScriptParams) -> Result<Value> {
        ensure!(
            p.confirmed_script && fault::identifier(&p.operation_id),
            "explicit script confirmation and valid operation_id required"
        );
        fault::check(
            "source",
            p.source.len() as u64,
            1,
            16384,
            "bytes",
            Some(&p.operation_id),
        )?;
        let source = p
            .source
            .trim_start_matches('\u{feff}')
            .replace("\r\n", "\n");
        let decision = (|| -> Result<String> {
            ensure!(
                !source.chars().any(|c| c.is_control() && c != '\n'),
                "invalid control character in script"
            );
            self.engine.policy.check_document(&source)?;
            let command = compile(&source, p.interpreter, &self.engine.policy)?;
            fault::check(
                "encoded_command",
                command.len() as u64,
                1,
                32768,
                "bytes",
                Some(&p.operation_id),
            )?;
            Ok(command)
        })();
        self.engine
            .audit
            .record(
                "script_preflight",
                &p.operation_id,
                &sha256_hex(&p.session_id),
                if decision.is_ok() {
                    "source checked"
                } else {
                    "source rejected"
                },
                None,
            )
            .await?;
        let command = decision?;
        let receipt = Receipt {
            interpreter: p.interpreter,
            source_bytes: source.len(),
            source_sha256: sha256_hex(&source),
            transport: "inline",
            file_created: false,
        };
        let value = if let Some(id) = p.session_id.strip_prefix("securecrt/") {
            ensure!(
                p.expected_destination.is_none(),
                "invalid expected_destination for SecureCRT"
            );
            let target = p
                .expected_target
                .context("target_unverified: script requires an explicit probe")?;
            // A long terminal input can be silently truncated before the shell sees it.
            let wire = envelope(&command, &"B".repeat(42), &"E".repeat(40));
            fault::check(
                "desktop_wire",
                wire.len() as u64,
                1,
                3072,
                "bytes",
                Some(&p.operation_id),
            )?;
            self.engine
                .exec_guarded(
                    ExecParams {
                        attachment_id: id.to_owned(),
                        command,
                        mode: CaptureMode::Posix,
                        expected_prompt: None,
                        operation_id: Some(p.operation_id),
                        timeout_ms: p.timeout_ms,
                        wait_ms: p.wait_ms,
                        max_bytes: p.max_bytes,
                        wait_for: None,
                        prefer_native_log: None,
                    },
                    Some(Guard::Script(target, receipt)),
                )
                .await?
        } else if p.session_id.starts_with("openssh/") {
            ensure!(
                p.expected_target.is_none(),
                "unsupported_capability: OpenSSH has no retained desktop frame"
            );
            self.engine
                .connectors
                .require_destination(&p.session_id, p.expected_destination.as_deref())
                .await?;
            self.engine
                .connectors
                .exec_script(
                    ConnectorExecParams {
                        session_id: p.session_id,
                        command,
                        mode: None,
                        expected_target: None,
                        expected_prompt: None,
                        wait_for: None,
                        operation_id: Some(p.operation_id),
                        timeout_ms: p.timeout_ms,
                        wait_ms: p.wait_ms,
                        max_bytes: p.max_bytes,
                        prefer_native_log: None,
                    },
                    receipt,
                )
                .await?
        } else {
            bail!(
                "unsupported_capability: script requires a checked SecureCRT tab or explicitly bound OpenSSH exec session"
            )
        };
        Ok(value)
    }
}
