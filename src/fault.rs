//! Delivery evidence is tri-state. Only a trusted, explicit pre-send rejection proves false.
use serde_json::{Value, json};
use std::fmt;

#[derive(Debug)]
pub enum ControlDenied {
    RawInput,
    Interrupt,
}

impl fmt::Display for ControlDenied {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::RawInput => "interactive raw input disabled by local policy",
            Self::Interrupt => "interrupt disabled by local policy",
        })
    }
}
impl std::error::Error for ControlDenied {}

#[derive(Debug)]
pub struct BridgeFault {
    pub message: String,
    pub sent: Option<bool>,
}
impl fmt::Display for BridgeFault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}
impl std::error::Error for BridgeFault {}

#[derive(Debug)]
pub struct ExpiredReceipt {
    pub reason: &'static str,
    pub command_id: String,
    pub operation_id: Option<String>,
}
impl fmt::Display for ExpiredReceipt {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "output expired ({}); never infer non-execution",
            self.reason
        )
    }
}
impl std::error::Error for ExpiredReceipt {}

#[derive(Debug)]
pub struct Bound {
    field: &'static str,
    requested: u64,
    minimum: u64,
    maximum: u64,
    unit: &'static str,
    operation_id: Option<String>,
}

impl fmt::Display for Bound {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}={} outside {}..={} {}",
            self.field, self.requested, self.minimum, self.maximum, self.unit
        )
    }
}

impl std::error::Error for Bound {}

pub fn identifier(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
}

pub fn check(
    field: &'static str,
    requested: u64,
    minimum: u64,
    maximum: u64,
    unit: &'static str,
    operation_id: Option<&str>,
) -> anyhow::Result<()> {
    if !(minimum..=maximum).contains(&requested) {
        return Err(Bound {
            field,
            requested,
            minimum,
            maximum,
            unit,
            operation_id: operation_id.filter(|id| identifier(id)).map(str::to_owned),
        }
        .into());
    }
    Ok(())
}

pub fn code(message: &str) -> &'static str {
    let lower = message.to_ascii_lowercase();
    if lower.contains("dispatch_timeout_unknown") {
        "dispatch_timeout_unknown"
    } else if lower.contains("dispatch_timeout") {
        "dispatch_timeout"
    } else if lower.contains("instance_unavailable") {
        "instance_unavailable"
    } else if lower.contains("target_changed") || lower.contains("attachment_mismatch") {
        "target_changed"
    } else if lower.contains("target_unverified") {
        "target_unverified"
    } else if lower.contains("verification_expired") {
        "verification_expired"
    } else if lower.contains("unsupported_capability") {
        "unsupported_capability"
    } else if lower.contains("incomplete_write") {
        "incomplete_write"
    } else if lower.contains("unsafe_path")
        || lower.contains("symlink")
        || lower.contains("reparse point")
    {
        "unsafe_path"
    } else if lower.contains("policy_rejected")
        || lower.contains("not in the finite")
        || lower.contains("observe mode")
        || lower.contains("disabled by local policy")
        || lower.contains("raw input disabled")
    {
        "policy_rejected"
    } else if lower.contains("invalid output cursor") || lower.contains("invalid utf-8 byte cursor")
    {
        "invalid_cursor"
    } else if lower.contains("ledger full")
        || lower.contains("ledger limit")
        || lower.contains("job cache full")
    {
        "capacity_exhausted"
    } else if lower.contains("not running")
        || lower.contains("bridge is unavailable")
        || lower.contains("bridge connect failed")
    {
        "not_running"
    } else if lower.contains("probe timed out") || lower.contains("probe timeout") {
        "probe_timeout"
    } else if lower.contains("permission denied")
        || lower.contains("access is denied")
        || lower.contains("permission_denied")
    {
        "permission_denied"
    } else if lower.contains("critical_guardrail") {
        "critical_guardrail"
    } else if lower.contains("clock_changed") {
        "clock_changed"
    } else if lower.contains("instance is offline") || lower.contains("instance is not responding")
    {
        "instance_unavailable"
    } else if lower.contains("attachment_required") {
        "attachment_required"
    } else if lower.contains("unknown/expired operation_id") {
        "operation_not_found"
    } else if lower.contains("ambiguous operation_id") {
        "operation_ambiguous"
    } else if lower.contains("stale_screen") {
        "stale_screen"
    } else if lower.contains("stale_attachment") {
        "stale_attachment"
    } else if lower.contains("ownership_conflict") {
        "ownership_conflict"
    } else if lower.contains("unstable_screen") {
        "unstable_screen"
    } else if lower.contains("stale_session") {
        "stale_session"
    } else if lower.contains("context_changed") {
        "context_changed"
    } else if lower.contains("input_context_required") || lower.contains("prompt_mismatch") {
        "input_context_required"
    } else if lower.contains("operation_id conflict") || lower.contains("operation_conflict") {
        "operation_conflict"
    } else if lower.contains("busy") || lower.contains("unresolved") {
        "busy_unresolved"
    } else if lower.contains("audit") {
        "audit_unavailable"
    } else if lower.contains("custom_deny_rule") {
        "custom_deny_rule"
    } else if lower.contains("builtin_guardrail") {
        "builtin_guardrail"
    } else if lower.contains("protocol")
        || lower.contains("upgrade")
        || lower.contains("bridge_incompatible")
    {
        "bridge_incompatible"
    } else if lower.contains("expired command")
        || lower.contains("output expired")
        || lower.contains("unknown command_id")
        || lower.contains("unknown connector command_id")
    {
        "command_not_found"
    } else if lower.contains("unknown batch_id") {
        "batch_not_found"
    } else if lower.contains("invalid")
        || lower.contains("requires")
        || lower.contains("must be")
        || lower.contains("limit")
    {
        "invalid_parameters"
    } else if lower.contains("capture lost")
        || lower.contains("capture overflow")
        || lower.contains("capture_mismatch")
    {
        "capture_lost"
    } else if lower.contains("stale") || lower.contains("expired") {
        "expired_request"
    } else {
        "bridge_error"
    }
}

pub fn action(error_code: &str) -> &'static str {
    match error_code {
        "incomplete_write" => {
            "The SSH input frame may be incomplete. Inspect the original receipt. Close and explicitly reopen only after checking outstanding work. Never type, interrupt or acknowledge this stream."
        }
        "unsafe_path" => {
            "Select a private non-linked path. Transfers require a pre-existing 0700 .securecrt-mcp-transfer directory and a named non-secret 0600 regular file."
        }
        "invalid_cursor" => {
            "Use the exact next_cursor from the preceding page. Cursors count UTF-8 bytes. Inspect gap and dropped_bytes before continuing."
        }
        "capacity_exhausted" => {
            "Inspect active and unresolved receipts in this Engine. Retire it only after confirming outstanding work. No old operation IDs are recycled."
        }
        "not_running" | "permission_denied" | "probe_timeout" => {
            "Use connector_doctor to identify the original instance, permissions and heartbeat. Do not start a second bridge or replay."
        }
        "capture_lost" | "capture_timeout" => {
            "Inspect connector_get_status and any retained pages for the original command. A missing marker does not prove termination. Never replay."
        }
        "target_changed" | "target_unverified" | "verification_expired" | "clock_changed" => {
            "Stop. Inspect the original tab, confirm its identity and idle prompt, then explicitly verify again. Never substitute or replay."
        }
        "unsupported_capability" => {
            "Check connector_doctor and the selected backend. Do not switch automatically or omit the requested safeguards."
        }
        "dispatch_timeout" => {
            "The local publication deadline expired before any send. Inspect load and the original binding before requesting new work."
        }
        "dispatch_timeout_unknown" => {
            "Publication may have completed. Inspect the original operation and terminal. Never replay."
        }
        "instance_unavailable" => {
            "Check the original process and bridge heartbeat in connector_doctor. Inspect the original receipt before taking action."
        }
        "parameter_out_of_range" => {
            "Use the effective limits in connector_doctor. wait_ms bounds this reply only. Poll the original operation_id for running work."
        }
        "attachment_required" => {
            "Verify the desktop target from connector_list, pass its target to connector_open, then use the returned session_id. No input was sent."
        }
        "operation_not_found" | "operation_ambiguous" => {
            "Check the original MCP process and backend or use command_id. A missing receipt is not evidence of non-execution. Never resubmit automatically."
        }
        "stale_screen" => {
            "Read the screen again; inspect changes before a new intended request. No automatic retry occurred."
        }
        "stale_session" => {
            "List sessions again and explicitly select the intended target; never substitute a tab index."
        }
        "stale_attachment" => {
            "Open a fresh attachment to the verified target. Old results remain unknown; never replay them."
        }
        "ownership_conflict" => {
            "Inspect the owning client; do not take over its attachment or capture."
        }
        "unstable_screen" => {
            "Wait for rendering to settle, then inspect a fresh screen frame; no input was sent."
        }
        "context_changed" => {
            "Inspect the original terminal and wait for the original idle prompt. A new intended request may revalidate the same attachment after redraw; changed prompts require explicit inspection/re-attachment. Never automatically replay or acknowledge unresolved work."
        }
        "input_context_required" => {
            "Inspect the original terminal. Confirm an idle shell and target, then supply expected_prompt for a nonstandard prompt. Do not type into password prompts or REPLs."
        }
        "busy_unresolved" => {
            "Use connector_get_status and inspect connector_read_screen on the original tab. A late marker does not confirm idle. Only after confirming idle may the operator use connector_acknowledge. Never auto-acknowledge or replay."
        }
        "operation_conflict" => {
            "Retrieve the original operation; use a different operation_id only for a genuinely new intended command."
        }
        "audit_unavailable" => {
            "Repair the configured audit path/permissions; a pre-dispatch audit failure sends nothing."
        }
        "critical_guardrail" | "custom_deny_rule" | "builtin_guardrail" | "policy_rejected" => {
            "Use policy-check to inspect the effective local policy. Command authorization may be delegated with mode=client by the operator, not by an agent silently rewriting policy."
        }
        "bridge_incompatible" => {
            "Run upgrade, stop the old SecureCRT script, start the installed adapter, and run doctor."
        }
        "command_not_found" | "batch_not_found" => {
            "Check the original process and terminal. An absent receipt cannot establish non-execution. Never resubmit automatically."
        }
        "invalid_parameters" => {
            "Correct parameters using the tool schema; nothing is replayed automatically."
        }
        _ => {
            "Inspect the original terminal and connector_doctor. A lost response does not prove non-execution; never automatically replay."
        }
    }
}

pub fn details(error: &anyhow::Error) -> Value {
    if let Some(denied) = error.downcast_ref::<ControlDenied>() {
        return json!({"state":"rejected","sent":false,"error_code":"policy_rejected",
            "message":denied.to_string(),
            "field":match denied { ControlDenied::RawInput => "allow_raw_send", ControlDenied::Interrupt => "allow_interrupt" },
            "action":"Keep the current restrictions. Inspect the configured policy mode and operator approval before further input.",
            "automatic_retry":false,"remote_termination_confirmed":false,"requires_idle_ack":false});
    }
    if let Some(expired) = error.downcast_ref::<ExpiredReceipt>() {
        let code = if expired.operation_id.is_some() {
            "operation_not_found"
        } else {
            "command_not_found"
        };
        return json!({"state":"unknown","sent":null,"error_code":code,"action":action(code),
            "message":expired.to_string(),"expiry_reason":expired.reason,"command_id":expired.command_id,
            "operation_id":expired.operation_id,"replay_blocked":true,
            "remote_termination_confirmed":false,"requires_idle_ack":true,"automatic_retry":false});
    }
    if let Some(b) = error.downcast_ref::<Bound>() {
        return json!({"state":"rejected","sent":false,"error_code":"parameter_out_of_range",
            "message":b.to_string(),"field":b.field,"requested":b.requested,
            "minimum":b.minimum,"maximum":b.maximum,"unit":b.unit,"operation_id":b.operation_id,
            "action":action("parameter_out_of_range"),"automatic_retry":false,
            "remote_termination_confirmed":false,"requires_idle_ack":false});
    }
    // Never pass through an OS path, audit cause, third-party adapter text,
    // command or serde snippet. Only typed bounds/receipts above may include
    // checked dynamic fields.
    let error_code = code(&format!("{error:#}"));
    // Receipt lookups may run after eviction or a process restart. A failed
    // lookup can never prove the original command or batch was unsent.
    let sent = match error.downcast_ref::<BridgeFault>() {
        Some(fault) => fault.sent,
        None if matches!(
            error_code,
            "command_not_found" | "batch_not_found" | "operation_not_found" | "operation_ambiguous"
        ) =>
        {
            None
        }
        None => Some(false),
    };
    json!({"state": if sent == Some(false) { "rejected" } else { "unknown" },
        "sent": sent, "error_code": error_code, "message": error_code,
        "action": action(error_code), "automatic_retry": false,
        "remote_termination_confirmed": false,
        "requires_idle_ack": sent != Some(false)})
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn errors_export_codes_without_untrusted_values() {
        for name in [
            "unsafe_path",
            "incomplete_write",
            "policy_rejected",
            "stale_screen",
            "unsupported_capability",
        ] {
            let error = anyhow::anyhow!("sensitive fixture output")
                .context(format!("{name}: sensitive detail"));
            let value = details(&error);
            assert_eq!(value["error_code"], name);
            assert!(!value.to_string().contains("sensitive"));
        }
    }
}
