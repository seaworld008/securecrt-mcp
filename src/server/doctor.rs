//! Diagnostic output is an allowlist. Never serialize native pings, paths, window
//! titles, session metadata, secrets, operation identifiers or untrusted errors.
use super::{Engine, SecureCrtServer};
use crate::{config, digest::sha256_hex, installation, support};
use serde_json::{Value, json};
use std::sync::OnceLock;

const VERSION: &str = env!("CARGO_PKG_VERSION");

pub(super) fn label(instance: &str) -> String {
    sha256_hex(instance)[..12].to_owned()
}

fn version(text: Option<&str>) -> Option<&str> {
    text.filter(|s| {
        !s.is_empty()
            && s.len() <= 40
            && s.bytes().all(|b| b.is_ascii_digit() || b".-+".contains(&b))
    })
}

// Native version strings may include build notes and a localized suffix.
// Export only a dotted leading number, never the untrusted surrounding text.
fn terminal_version(text: Option<&str>) -> Option<&str> {
    let value = text?
        .trim_start()
        .split(|c: char| !c.is_ascii_digit() && c != '.')
        .next()?;
    (value.len() <= 32
        && value.contains('.')
        && value
            .split('.')
            .all(|part| !part.is_empty() && part.len() <= 6))
    .then_some(value)
}

fn installation_report() -> Value {
    let Ok(root) = config::app_dir() else {
        return json!({"state":"unavailable"});
    };
    if crate::reject_symlink(&root).is_err() {
        return json!({"state":"unsafe_installation"});
    }
    let receipt = match installation::installed(&root) {
        Ok(Some(receipt)) => receipt,
        Ok(None) => {
            return json!({"state":"unmanaged","version":null,"matches_core":null,
            "entry_checks":entry_checks(None)});
        }
        Err(_) => {
            return json!({"state":"invalid_receipt","action":"Inspect installation.json and repair with the verified package."});
        }
    };
    let verified = receipt
        .path(&root)
        .ok()
        .and_then(|path| crate::digest::file_sha256(&path).ok())
        .is_some_and(|digest| digest == receipt.sha256);
    static CORE: OnceLock<Option<String>> = OnceLock::new();
    let core = CORE.get_or_init(|| {
        std::env::current_exe()
            .ok()
            .and_then(|p| crate::digest::file_sha256(&p).ok())
    });
    let matches = core
        .as_ref()
        .map(|digest| verified && *digest == receipt.sha256 && receipt.version == VERSION);
    let entries = entry_checks(Some(&receipt.sha256));
    let entry_problem = entries["securecrt"] == false || entries["xshell"] == false;
    json!({"state":if !verified {"integrity_failure"} else if matches == Some(false) {"different_build"} else if entry_problem {"entry_mismatch"} else {"installed"},
        "version":version(Some(&receipt.version)), "side_by_side":receipt.side_by_side,
        "installed_file_verified":verified,"matches_core":matches,"entry_checks":entries,
        "action":if !verified {"Repair using the verified package without --force."}
                 else if matches == Some(false) {"Reload the MCP client after inspecting original work."}
                 else if entry_problem {"Check installed entries against the verified package before loading. Preserve existing sessions."}
                 else {"No installation change requested."}})
}

#[cfg(windows)]
fn entry_checks(program: Option<&str>) -> Value {
    json!({"securecrt":crate::desktop::verify_entry_file("securecrt",program).is_ok(),
        "xshell":crate::desktop::verify_entry_file("xshell",program).is_ok(),
        "source":"local_entry_receipt"})
}

#[cfg(not(windows))]
fn entry_checks(_: Option<&str>) -> Value {
    let secure = config::bridge_script_path()
        .ok()
        .and_then(|path| crate::digest::file_sha256(&path).ok())
        .is_some_and(|digest| digest == sha256_hex(crate::BRIDGE_SCRIPT));
    json!({"securecrt":secure,"xshell":null,"source":"embedded_adapter"})
}

fn advice(state: &str) -> &'static str {
    match state {
        "online" => "Confirm the exact target and idle state separately before sending.",
        "version_mismatch" | "source_mismatch" | "protocol_mismatch" | "identity_unknown" => {
            "Check the selected package. When idle, stop only the original bridge, load the matching entry and reload MCP."
        }
        "permission_denied" | "elevated_process" => {
            "Do not elevate automatically. Confirm idle and load the verified entry manually in the selected terminal."
        }
        "not_running" | "unconfirmed_process" | "not_configured" => {
            "Check the application home. Load the matching entry only in an authorized idle window."
        }
        "heartbeat_expired" | "incomplete_heartbeat" | "clock_skew" | "probe_timeout" => {
            "Check original process, clock, native dialogs and running work. Probe again without taking ownership or replaying."
        }
        _ => {
            "Inspect the original instance and local CLI doctor. Do not redirect to another window."
        }
    }
}

fn instance_report(name: &str, row: &Value) -> Value {
    let runtime = &row["runtime"];
    let support = support::report(name, Some(runtime));
    let loaded = version(runtime["bridge_version"].as_str());
    let protocol = runtime["protocol_version"]
        .as_u64()
        .or(row["registered_protocol"].as_u64());
    let source = support::source_matches(runtime);
    let registered_version = version(row["registered_version"].as_str());
    let registered_source = row["registered_source_match"].as_bool();
    let native_pid = runtime["host_pid"].as_u64().filter(|p| *p > 0);
    let registered_pid = row["registered_pid"].as_u64().filter(|p| *p > 0);
    let pid = native_pid.or(registered_pid);
    let pid_match = native_pid.zip(registered_pid).map(|(a, b)| a == b);
    let mut state = row["state"].as_str().unwrap_or("probe_failed");
    if state == "online" {
        if protocol != Some(config::PROTOCOL as u64) {
            state = "protocol_mismatch";
        } else if pid_match == Some(false)
            || row["registered_backend"]
                .as_str()
                .is_some_and(|s| s != name)
            || registered_version.zip(loaded).is_some_and(|(a, b)| a != b)
            || registered_source.zip(source).is_some_and(|(a, b)| a != b)
        {
            state = "identity_mismatch";
        } else if loaded.is_some_and(|s| s != VERSION) {
            state = "version_mismatch";
        } else if source == Some(false) {
            state = "source_mismatch";
        } else if source.is_none()
            || loaded.is_none()
            || (registered_pid.is_some() && native_pid.is_none())
        {
            state = "identity_unknown";
        }
    }
    json!({"instance_ref":row["instance"].as_str().map(label),"host_pid":pid,"pid_match":pid_match,
        "pid_source":match (native_pid,registered_pid){(Some(_),Some(_))=>"ping_and_registration",(Some(_),None)=>"ping",(None,Some(_))=>"registration_only",_=>"unknown"},
        "state":state,"action":advice(state),"loaded_version":loaded,
        "registered_version":registered_version,"registered_source_match":registered_source,
        "version_match":loaded.map(|s|s == VERSION),"protocol":protocol,
        "source_sha256_match":source,"terminal_version":terminal_version(runtime[format!("{name}_version")].as_str()),
        "heartbeat_ms":row["heartbeat_ms"].as_u64(),"heartbeat_age_ms":row["heartbeat_age_ms"].as_u64(),
        "max_native_loop_gap_ms":runtime["metrics"]["max_loop_gap_ms"].as_u64(),
        "expired_read_probes":runtime["metrics"]["expired_probes"].as_u64(),
        "active_captures":runtime["active_captures"].as_u64(),
        "unresolved":runtime["unresolved_sessions"].as_array().map(Vec::len),
        "support_tier":support["tier"],"missing_apis":support["missing_apis"],
        "unobserved_apis":support["unknown_apis"],
        "strict_target":name=="securecrt" && state=="online" &&
            (row["registered_protocol"].is_null() ||
                (pid_match==Some(true) && registered_source==Some(true) && registered_version==Some(VERSION)
                 && row["registered_backend"] == "securecrt" && runtime["script_engine"]=="JScript")) &&
            runtime["capabilities"].as_array().is_some_and(|caps|
                ["checked_begin","poll_bulk","prepare_and_begin"].iter().all(|c|caps.iter().any(|v|v==*c)))})
}

async fn inventory(name: &str, engine: Option<&Engine>) -> Value {
    let Some(engine) = engine else {
        return json!({"state":"not_configured","instances":[],"action":advice("not_configured")});
    };
    let Ok(reports) = engine.bridge.diagnostics().await else {
        return json!({"state":"registry_unavailable","instances":[],"action":advice("registry_unavailable")});
    };
    let mut instances: Vec<_> = reports.iter().map(|r| instance_report(name, r)).collect();
    let mut counts = std::collections::HashMap::new();
    for pid in instances
        .iter()
        .filter(|v| {
            v["heartbeat_age_ms"]
                .as_u64()
                .is_some_and(|age| age <= 5000)
        })
        .filter_map(|v| v["host_pid"].as_u64())
    {
        *counts.entry(pid).or_insert(0u32) += 1;
    }
    for entry in &mut instances {
        if entry["host_pid"]
            .as_u64()
            .is_some_and(|pid| counts.get(&pid).copied().unwrap_or(0) > 1)
        {
            entry["duplicate_registration"] = json!(true);
            entry["strict_target"] = json!(false);
            if entry["state"] == "online" {
                entry["state"] = json!("duplicate_instances");
                entry["action"] = json!(
                    "Multiple generations claim one PID. Inspect the original scripts and outstanding work. Never take over automatically."
                );
            }
        }
    }
    instances.sort_by_key(|r| r["instance_ref"].as_str().unwrap_or("").to_owned());
    let good = instances.iter().filter(|r| r["state"] == "online").count();
    let state = if instances.is_empty() {
        "not_running"
    } else if good == instances.len() {
        "online"
    } else if instances.len() == 1 {
        instances[0]["state"].as_str().unwrap_or("probe_failed")
    } else if good > 0 {
        "partial"
    } else {
        "unavailable"
    };
    let local = engine.desktop_metrics(name).await;
    json!({"state":state,"action":advice(state),"instances":instances,"local_active":local["active"],
        "local_unresolved":local["requires_idle_ack"],"local_attachments":local["sessions"],
        "retained_jobs":local["commands"],"operation_records":local["operations"]})
}

#[cfg(windows)]
async fn process_levels() -> Option<Vec<Value>> {
    crate::desktop::diagnostic_processes().await.ok()
}
#[cfg(not(windows))]
async fn process_levels() -> Option<Vec<Value>> {
    None
}

impl SecureCrtServer {
    pub(super) async fn diagnostic_report(&self) -> Value {
        let (securecrt, xshell, processes, installed, ssh) = tokio::join!(
            inventory("securecrt", Some(&self.engine)),
            inventory("xshell", self.xshell.as_ref()),
            process_levels(),
            tokio::task::spawn_blocking(installation_report),
            self.engine.connectors.metrics()
        );
        let ssh = ssh.unwrap_or(Value::Null);
        let mut backends = json!({"securecrt":securecrt,"xshell":xshell,
            "openssh":{"state":if ssh.is_null() {"unavailable"} else {"local_only"},
                "sessions":ssh["sessions"],"local_active":ssh["active"],
                "local_unresolved":ssh["requires_idle_ack"],"reopen_required":ssh["reopen_required"],
                "retained_jobs":ssh["commands"],"operation_records":ssh["operations"],
                "action":"Local session counts only. Inspect each explicitly selected connection separately."}});
        for name in ["securecrt", "xshell"] {
            let current = &mut backends[name];
            let mut unconfirmed = Vec::new();
            for process in processes.iter().flatten().filter(|p| p["backend"] == name) {
                let Some(pid) = process["pid"].as_u64() else {
                    continue;
                };
                let elevated = process["elevated_above_client"].as_bool();
                let mut matched = false;
                for instance in current["instances"].as_array_mut().into_iter().flatten() {
                    if instance["host_pid"] == pid {
                        instance["elevated_above_client"] = json!(elevated);
                        matched = true;
                    }
                }
                if !matched {
                    let state = if elevated == Some(true) {
                        "elevated_process"
                    } else {
                        "unconfirmed_process"
                    };
                    unconfirmed.push(json!({"host_pid":pid,"state":state,"action":advice(state)}));
                }
            }
            current["unconfirmed_processes"] = json!(unconfirmed);
        }
        let b = &self.engine.config.bridge;
        json!({"core_version":VERSION, "bridge_protocol":config::PROTOCOL,
            "engine_ref":self.engine_ref,"installed":installed.unwrap_or_else(|_| json!({"state":"unavailable"})),
            "backends":backends,"permission_probe_available":processes.is_some(),
            "limits":{"request_timeout_ms":b.request_timeout_ms, "max_command_timeout_ms":b.max_command_timeout_ms,
                "min_command_timeout_ms":1000,"max_stream_timeout_ms":b.max_stream_timeout_ms,
                "max_wait_ms":60000,"max_page_bytes":65536,"max_output_bytes":b.max_output_bytes,
                "max_jobs":b.max_jobs,"job_retention_sec":b.job_retention_sec,"max_operations_per_backend":4096,
                "discovery_lease_ms":120000,"attachment_lease_ms":600000,"screen_token_ms":30000,
                "max_batch_commands":20,"max_targets":8,"max_target_concurrency":4,
                "script":{"max_source_bytes":16384,"max_desktop_wire_bytes":3072,"max_statements":128},
                "transfer":{"max_upload_bytes":crate::connector::transfer::UPLOAD_LIMIT,
                    "max_download_bytes":crate::connector::transfer::DOWNLOAD_LIMIT,"max_line_bytes":32768,
                    "min_timeout_ms":1000,"max_timeout_ms":30000,"backend":"openssh_exec"},
                "openssh":{"min_command_timeout_ms":100,"max_command_timeout_ms":600000,
                    "input_timeout_ms":b.request_timeout_ms}},
            "policy_mode":self.engine.config.policy.mode, "audit_enabled":self.engine.config.audit.enabled,
            "scope":"This Engine only. Restart loses local receipts. Native lease values require a matching bridge.",
            "sent":false,"automatic_repair":false,"redacted":true})
    }
}
