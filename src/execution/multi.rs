//! Explicitly approved, finite read-only templates. No free-form command,
//! shell arguments, discovery or automatic selection enter this path.
use super::*;
use crate::{fault, terminal::ExecParams};
use futures::{StreamExt, stream};
use rmcp::schemars::JsonSchema;
use serde::Deserialize;
use std::collections::HashSet;

#[derive(Clone, Copy, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Check {
    Uptime,
    DiskUsage,
    Kernel,
    EffectiveUid,
}
impl Check {
    fn command(self) -> &'static str {
        match self {
            Self::Uptime => "command uptime",
            Self::DiskUsage => "command df -P",
            Self::Kernel => "command uname -s -r",
            Self::EffectiveUid => "command id -u",
        }
    }
}

#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Selected {
    pub session_id: String,
    pub expected_target: target::ExpectedTarget,
}

#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MultiParams {
    /// Stable parent ID. Recover using connector_get_batch_status with securecrt/multi/<operation_id>.
    pub operation_id: String,
    /// Every target needs its own unconsumed identity probe. 1..8 distinct attachments.
    pub targets: Vec<Selected>,
    /// Fixed POSIX command. No user-provided options or shell fragments.
    pub check: Check,
    /// Maximum simultaneous children, 1..4 (default 4).
    pub concurrency: Option<usize>,
    /// Per-child deadline in milliseconds, bounded by the effective desktop limit.
    pub timeout_ms: Option<u64>,
    pub confirmed_read_only: bool,
}

impl Engine {
    pub(crate) async fn exec_multi(&self, params: MultiParams) -> Result<Value> {
        ensure!(
            params.confirmed_read_only,
            "explicit read-only check confirmation required"
        );
        let op = &params.operation_id;
        ensure!(fault::identifier(op), "invalid operation_id");
        let concurrency = params.concurrency.unwrap_or(4);
        let upper = self.config.bridge.max_command_timeout_ms;
        let deadline = params.timeout_ms.unwrap_or(upper.min(10000));
        fault::check(
            "targets",
            params.targets.len() as u64,
            1,
            8,
            "targets",
            Some(op),
        )?;
        fault::check("concurrency", concurrency as u64, 1, 4, "tasks", Some(op))?;
        fault::check("timeout_ms", deadline, 1000, upper, "ms", Some(op))?;
        let mut seen = HashSet::new();
        for item in &params.targets {
            ensure!(seen.insert(&item.session_id), "invalid duplicate target");
        }
        let batch = format!("multi/{op}");
        let hash = sha256_hex(serde_json::to_vec(&params)?);
        let initial = json!({"batch_id":batch,"operation_id":op,"state":"running","results":[],
            "check":params.check,"targets":params.targets.len(),"concurrency":concurrency,"automatic_replay":false});
        {
            let mut registry = self.terminal.lock().await;
            if let Some((old, value)) = registry.batches.get(&batch) {
                ensure!(*old == hash, "operation_id conflict");
                return Ok(value.clone());
            }
            ensure!(
                registry.batches.len() < 128,
                "batch ledger full; inspect before restarting"
            );
            registry
                .batches
                .insert(batch.clone(), (hash, initial.clone()));
        }
        // Return immediately. A blocked target cannot hide completed peers.
        let engine = self.clone();
        tokio::spawn(async move {
            let mut failed = false;
            let command = params.check.command();
            let work = stream::iter(params.targets.into_iter().enumerate()).map(|(index, item)| {
                let engine = engine.clone();
                let child = format!("multi-{}",sha256_hex(format!("{batch}:{index}")));
                async move {
                    let start = Instant::now();
                    let result = async {
                        let attachment = item.session_id.strip_prefix("securecrt/")
                            .context("unsupported_capability: multi requires a retained SecureCRT attachment")?;
                        let mut value = engine.exec_guarded(ExecParams {
                            attachment_id:attachment.to_owned(), command:command.to_owned(),
                            mode:CaptureMode::Posix, expected_prompt:None, operation_id:Some(child.clone()),
                            timeout_ms:Some(deadline), wait_ms:Some(60000), max_bytes:Some(1024),
                            wait_for:None, prefer_native_log:None,
                        }, Some(Guard::Check(item.expected_target))).await?;
                        while matches!(value["state"].as_str(),Some("starting"|"running")) {
                            let id = value["command_id"].as_str().context("unknown command_id")?;
                            value = engine.wait_result(id, 60000, 1024).await?;
                        }
                        Ok::<Value,anyhow::Error>(value)
                    }.await;
                    let mut value = result.unwrap_or_else(|e| fault::details(&e));
                    value["index"] = json!(index);
                    value["operation_id"] = json!(child);
                    value["target_elapsed_us"] = json!(start.elapsed().as_micros());
                    value
                }
            }).buffer_unordered(concurrency);
            tokio::pin!(work);
            while let Some(value) = work.next().await {
                failed |= value["state"] != "completed"
                    || value["exit_code"] != 0
                    || value["requires_idle_ack"] == true;
                if let Some((_, report)) = engine.terminal.lock().await.batches.get_mut(&batch) {
                    report["results"].as_array_mut().unwrap().push(value);
                }
            }
            if let Some((_, report)) = engine.terminal.lock().await.batches.get_mut(&batch) {
                report["state"] = json!(if failed {
                    "completed_with_errors"
                } else {
                    "completed"
                });
            }
        });
        Ok(initial)
    }
}
