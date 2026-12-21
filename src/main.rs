mod audit;
mod bridge;
mod config;
mod connector;
mod critical;
mod daemon;
#[cfg(windows)]
mod desktop;
mod digest;
mod execution;
mod fault;
mod installation;
mod local_cli;
mod model;
mod native_recovery;
mod policy;
mod portable;
#[cfg(test)]
mod regression;
mod script;
mod server;
mod support;
mod terminal;

use anyhow::{Context, Result, ensure};
use audit::AuditLog;
use bridge::BridgeClient;
use clap::{Parser, Subcommand};
use config::{
    Config, PROTOCOL, app_dir, bridge_config_path, bridge_script_path, config_path,
    load_bridge_secret, load_xshell_bridge_secret, xshell_bridge_config_path,
    xshell_bridge_script_path, xshell_installed_script_path, xshell_ipc_dir_path,
};
use execution::Engine;
use policy::PolicyEngine;
use rmcp::ServiceExt;
use server::SecureCrtServer;
use std::{fs, io::Write, path::Path};

const BRIDGE_SCRIPT: &str = include_str!("../bridge/mcp-securecrt.py");
const WINDOWS_BRIDGE_SCRIPT: &str = include_str!("../bridge/windows_bridge.js");

#[derive(Parser)]
#[command(
    name = "securecrt-mcp",
    version,
    about = "Local MCP for SecureCRT, Xshell and explicitly selected OpenSSH connections"
)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
}
#[derive(Subcommand)]
enum Command {
    /// Internal entry point used by the self-contained Windows terminal scripts.
    #[command(hide = true)]
    PortableInit {
        #[arg(long, value_parser=["securecrt", "xshell"])]
        backend: String,
        #[arg(long)]
        manifest: std::path::PathBuf,
        #[arg(long)]
        expected_sha256: String,
        #[arg(long)]
        installed_entry: bool,
    },
    /// Install the binary, platform bridge and an additive Codex configuration.
    Install,
    /// Export both self-contained Windows entries to a portable subfolder. No setup or network.
    #[cfg(windows)]
    ExportPortable {
        /// Existing local parent directory. Defaults to the current directory.
        #[arg(long)]
        directory: Option<std::path::PathBuf>,
    },
    /// Discover desktop applications, installed entry integrity and live adapter versions.
    #[cfg(windows)]
    Terminals {
        /// Print the interactive Windows overview instead of JSON.
        #[arg(long)]
        summary: bool,
    },
    /// Check the project's stable GitHub release. Network access only on explicit request.
    #[cfg(windows)]
    Update {
        /// Verify the downloaded binary and apply the complete managed installation.
        #[arg(long, conflicts_with = "verify_only")]
        apply: bool,
        /// Verify both archive digests and executable format, then discard the download.
        #[arg(long)]
        verify_only: bool,
    },
    /// Start or reuse the native bridge. Never reconnect, stop or type into a terminal.
    #[cfg(windows)]
    Start(desktop::Start),
    /// Normally stop one idle Windows bridge, preserving terminal SSH connections.
    StopNativeHost {
        #[arg(long, default_value="securecrt", value_parser=["securecrt", "xshell"])]
        backend: String,
        /// Required if multiple native instances are online.
        #[arg(long)]
        instance: Option<String>,
        /// Show terminal labels and let the operator select an instance.
        #[arg(long, conflicts_with = "instance")]
        choose: bool,
        #[arg(long)]
        confirmed_idle: bool,
    },
    /// Record a short-lived recovery receipt after the exact native script stopped and is idle.
    RepairNativeHost {
        #[arg(long, default_value="securecrt", value_parser=["securecrt","xshell"])]
        backend: String,
        #[arg(long)]
        host_pid: u32,
        #[arg(long)]
        previous_instance: String,
        #[arg(long)]
        confirmed_script_stopped: bool,
        #[arg(long)]
        confirmed_idle: bool,
    },
    Serve,
    /// Retain one Engine for separate CLI clients. Foreground only, never auto-spawned.
    Daemon {
        #[arg(long, conflicts_with = "cleanup_stale")]
        stop: bool,
        /// Explicitly remove a refused stale endpoint after inspecting SecureCRT; no state reset.
        #[arg(long)]
        cleanup_stale: bool,
    },
    /// Invoke the persistent daemon using a UTF-8 JSON file, without starting another Engine.
    Session {
        #[arg(value_parser=["sessions","screen","attach","exec","exec-batch","batch-status","detach","heartbeat","status","output","acknowledge-idle","interrupt","shell-open","shell-read","shell-write","shell-close","latency","ping"])]
        method: String,
        #[arg(long, default_value = "-")]
        input: String,
    },
    /// Initialize files; preserve existing policy/token unless --force is explicitly supplied.
    Init {
        #[arg(long)]
        force: bool,
    },
    /// Refresh standalone bridge entries without writing Codex. Use install for a managed version change.
    Upgrade,
    /// Check configuration, embedded adapter and (unless --offline) the actual SecureCRT runtime.
    Doctor {
        #[arg(long, default_value="securecrt", value_parser=["securecrt", "xshell", "openssh"])]
        backend: String,
        #[arg(long)]
        offline: bool,
        /// Diagnose one native Windows instance without pinging unrelated hosts.
        #[arg(long, conflicts_with_all = ["offline", "latency"])]
        instance: Option<String>,
        #[arg(long, conflicts_with = "offline")]
        latency: bool,
    },
    Paths,
    /// Print an additive Codex configuration; never modify the user's Codex files.
    CodexConfig {
        #[arg(long, default_value="auto", value_parser=["auto", "prompt", "writes", "approve"])]
        approval_mode: String,
        #[arg(long, default_value="terminal", value_parser=["terminal", "basic", "full"])]
        toolset: String,
    },
    /// List existing sessions as JSON, without sending remote input.
    Sessions,
    /// Read an explicit session as JSON.
    Screen {
        #[arg(long)]
        session: String,
    },
    /// Execute one JSON request from a UTF-8 file or '-' stdin. Keeps the process alive until terminal state.
    Run {
        #[arg(long)]
        input: String,
    },
    /// Inspect effective policy for the command in a JSON file or '-' stdin. Never connects.
    PolicyCheck {
        #[arg(long)]
        input: String,
    },
}

#[tokio::main]
async fn main() -> Result<()> {
    let _ = tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_target(false)
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("warn")),
        )
        .try_init();
    match Cli::parse().command.unwrap_or(Command::Serve) {
        #[cfg(windows)]
        Command::ExportPortable { directory } => {
            let root = directory.map_or_else(std::env::current_dir, Ok)?;
            portable::export(&root)?;
        }
        Command::PortableInit {
            backend,
            manifest,
            expected_sha256,
            installed_entry,
        } => {
            if installed_entry {
                let root = manifest.parent().context("invalid entry root")?;
                ensure!(root.is_absolute(), "installed root must be absolute");
                if std::env::var_os("SECURECRT_MCP_HOME").is_some() {
                    ensure!(
                        app_dir()? == root,
                        "terminal home conflicts with installed script"
                    );
                }
                config::INSTALLED_ENTRY_HOME
                    .set(root.to_path_buf())
                    .map_err(|_| anyhow::anyhow!("entry already initialized"))?;
            }
            portable::initialize_portable(&backend, &manifest, &expected_sha256)?;
        }
        Command::RepairNativeHost {
            backend,
            host_pid,
            previous_instance,
            confirmed_script_stopped,
            confirmed_idle,
        } => {
            ensure!(cfg!(windows), "native host lock repair requires Windows");
            ensure!(
                confirmed_script_stopped && confirmed_idle,
                "confirm the original script stopped and its captures are idle; no repair written"
            );
            let secret = if backend == "xshell" {
                load_xshell_bridge_secret()?
            } else {
                load_bridge_secret()?
            };
            let root = secret
                .ipc_dir
                .context("native host lock repair requires file IPC")?;
            let value = native_recovery::record(
                Path::new(&root),
                host_pid,
                &previous_instance,
                &digest::sha256_hex(WINDOWS_BRIDGE_SCRIPT.as_bytes()),
                confirmed_script_stopped,
                confirmed_idle,
            )?;
            println!("{}", serde_json::to_string(&value)?);
        }
        Command::Serve => {
            let config = Config::load()?;
            let bridge = BridgeClient::new(config.bridge.clone(), load_bridge_secret()?)?;
            let audit = AuditLog::new(
                config.audit.enabled,
                config.audit.include_command_text,
                config.audit_path()?,
            )
            .with_sync(config.audit.durability == "each_event");
            let policy = PolicyEngine::new(&config.policy)?;
            let engine = Engine::new(bridge, audit.clone(), policy.clone(), config.clone());
            let xshell = match load_xshell_bridge_secret() {
                Ok(secret) => {
                    let mut xshell_bridge_config = config.bridge.clone();
                    xshell_bridge_config.port = secret.port;
                    Some(Engine::new(
                        BridgeClient::new_file(
                            xshell_bridge_config,
                            secret.clone(),
                            portable::transport_path(&secret)?,
                        )?,
                        audit,
                        policy,
                        config,
                    ))
                }
                Err(_) => None,
            };
            let service = SecureCrtServer::new(engine.clone(), xshell.clone())
                .into_protocol_service()
                .serve(SecureCrtServer::protocol_stdio())
                .await?;
            let ended = service.waiting().await;
            if let Some(xshell) = xshell {
                tokio::join!(engine.drain_on_disconnect(), xshell.drain_on_disconnect());
            } else {
                engine.drain_on_disconnect().await;
            }
            ended?;
        }
        #[cfg(not(windows))]
        Command::Install => installation::install()?,
        #[cfg(windows)]
        Command::Install => desktop::install().await?,
        #[cfg(windows)]
        Command::Terminals { summary } => desktop::status(summary).await?,
        #[cfg(windows)]
        Command::Update { apply, verify_only } => desktop::update::run(apply, verify_only).await?,
        #[cfg(windows)]
        Command::Start(args) => desktop::start(args).await?,
        Command::StopNativeHost {
            backend,
            instance,
            choose,
            confirmed_idle,
        } => {
            ensure!(
                cfg!(windows),
                "normal native stop currently requires Windows"
            );
            ensure!(
                confirmed_idle,
                "confirm idle before stopping; bridge remains running"
            );
            let config = Config::load()?;
            let secret = if backend == "xshell" {
                load_xshell_bridge_secret()?
            } else {
                load_bridge_secret()?
            };
            let mut settings = config.bridge.clone();
            settings.port = secret.port;
            let client = BridgeClient::new(settings, secret)?;
            let selected = if let Some(id) = instance {
                id
            } else {
                let reports = client.runtime_reports().await?;
                ensure!(
                    !reports.is_empty(),
                    "no online native bridge; nothing stopped"
                );
                let index = if reports.len() == 1 {
                    0
                } else {
                    ensure!(
                        choose,
                        "select one explicit --instance or use --choose; no bridge stopped"
                    );
                    let listed = client.call("list_sessions", serde_json::json!({})).await?;
                    let sessions = listed["sessions"]
                        .as_array()
                        .context("missing native session labels")?;
                    for (i, report) in reports.iter().enumerate() {
                        let id = report["instance"]
                            .as_str()
                            .context("missing native instance")?;
                        let labels: Vec<&str> = sessions
                            .iter()
                            .filter(|session| {
                                session["id"]
                                    .as_str()
                                    .is_some_and(|sid| sid.starts_with(&format!("{id}/")))
                            })
                            .filter_map(|session| {
                                ["tab_text", "caption", "session_name"]
                                    .iter()
                                    .filter_map(|key| session[*key].as_str())
                                    .find(|value| !value.trim().is_empty())
                            })
                            .collect();
                        println!(
                            "{}. {} (instance: {})",
                            i + 1,
                            if labels.is_empty() {
                                "Windows bridge".to_owned()
                            } else {
                                native_choice_text(&labels.join(", "))
                            },
                            native_choice_text(id)
                        );
                    }
                    print!("Select the idle bridge to stop (0 = cancel): ");
                    std::io::stdout().flush()?;
                    let mut input = String::new();
                    std::io::stdin().read_line(&mut input)?;
                    let number: usize = input
                        .trim()
                        .parse()
                        .context("invalid selection; nothing stopped")?;
                    if number == 0 {
                        println!("Cancelled; bridge remains running.");
                        return Ok(());
                    }
                    ensure!(
                        number <= reports.len(),
                        "invalid selection; nothing stopped"
                    );
                    number - 1
                };
                reports[index]["instance"]
                    .as_str()
                    .context("missing native instance")?
                    .to_owned()
            };
            let audit = AuditLog::new(
                config.audit.enabled,
                config.audit.include_command_text,
                config.audit_path()?,
            )
            .with_sync(config.audit.durability == "each_event");
            audit
                .record(
                    "native_host_stop",
                    "",
                    &selected,
                    "explicit idle confirmation; no SSH input",
                    None,
                )
                .await?;
            local_cli::emit(&client.stop_native_host(&selected).await?)?;
        }
        Command::Init { force } => installation::initialize(force)?,
        Command::Upgrade => installation::initialize(false)?,
        Command::Doctor {
            backend,
            offline,
            latency,
            instance,
        } => {
            if latency {
                ensure!(
                    backend == "securecrt",
                    "--latency currently requires --backend securecrt"
                );
                local_cli::emit(&local_cli::engine()?.latency(20).await?)?;
            } else if backend == "openssh" {
                ensure!(instance.is_none(), "OpenSSH does not use native instances");
                let report = support::openssh_report().await?;
                local_cli::emit(&report)?;
                ensure!(
                    report["tier"] != "unsupported",
                    "OpenSSH unavailable; see support report"
                );
            } else if backend == "xshell" {
                doctor_native("xshell", offline, instance.as_deref()).await?;
            } else if load_bridge_secret()?.ipc_dir.is_some() && !offline {
                doctor_native("securecrt", false, instance.as_deref()).await?;
            } else {
                ensure!(
                    instance.is_none(),
                    "instance selection requires native file IPC"
                );
                doctor(offline).await?;
            }
        }
        Command::Daemon {
            stop,
            cleanup_stale,
        } => {
            if stop {
                local_cli::emit(&daemon::call("shutdown", serde_json::json!({})).await?)?;
            } else if cleanup_stale {
                daemon::cleanup_stale().await?;
            } else {
                daemon::serve().await?;
            }
        }
        Command::Session { method, input } => {
            local_cli::emit(&daemon::call(&method, local_cli::input(&input)?).await?)?
        }
        Command::Paths => {
            println!("app_dir={}", app_dir()?.display());
            println!("config={}", config_path()?.display());
            println!("bridge_config={}", bridge_config_path()?.display());
            println!("bridge_script={}", bridge_script_path()?.display());
            println!(
                "xshell_bridge_config={}",
                xshell_bridge_config_path()?.display()
            );
            println!(
                "xshell_bridge_script={}",
                xshell_bridge_script_path()?.display()
            );
            println!(
                "xshell_installed_script={}",
                xshell_installed_script_path()?.display()
            );
            println!("xshell_ipc_dir={}", xshell_ipc_dir_path()?.display());
        }
        Command::CodexConfig {
            approval_mode,
            toolset,
        } => print_codex_config(&approval_mode, &toolset)?,
        Command::Sessions => local_cli::sessions().await?,
        Command::Screen { session } => local_cli::screen(session).await?,
        Command::Run { input } => local_cli::run(&input).await?,
        Command::PolicyCheck { input } => local_cli::policy_check(&input)?,
    }
    Ok(())
}

fn reject_symlink(path: &Path) -> Result<()> {
    if let Ok(meta) = fs::symlink_metadata(path) {
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            ensure!(
                meta.file_attributes() & 0x400 == 0,
                "refusing reparse point: {}",
                path.display()
            );
        }
        ensure!(
            !meta.file_type().is_symlink(),
            "refusing symlink: {}",
            path.display()
        );
    }
    Ok(())
}

fn native_choice_text(value: &str) -> String {
    let mut displayed = String::new();
    for c in value.chars() {
        // Terminal labels are untrusted. Escape direction/line formatting as
        // well as control codes so they cannot reorder the trusted instance ID.
        if c.is_control()
            || matches!(c, '\u{00ad}' | '\u{061c}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}')
        {
            displayed.push_str(&c.escape_unicode().to_string());
        } else {
            displayed.push(c);
        }
    }
    displayed
}

async fn doctor(offline: bool) -> Result<()> {
    let config = Config::load()?;
    let secret = load_bridge_secret()?;
    if secret.ipc_dir.is_none() {
        ensure!(
            fs::read_to_string(bridge_script_path()?)
                .context("installed adapter missing; run upgrade")?
                == BRIDGE_SCRIPT,
            "installed adapter differs from this binary; run upgrade, then restart the script"
        );
    }
    println!(
        "server_version={} protocol={PROTOCOL}",
        env!("CARGO_PKG_VERSION")
    );
    println!(
        "policy={} (not an approval attestation or remote sandbox)",
        config.policy.mode
    );
    println!(
        "config={} adapter={}",
        config_path()?.display(),
        bridge_script_path()?.display()
    );
    println!(
        "platform={} arch={}",
        std::env::consts::OS,
        std::env::consts::ARCH
    );
    let bridge = BridgeClient::new(config.bridge, secret)?;
    if offline {
        println!(
            "support={}",
            serde_json::to_string(&support::report("securecrt", None))?
        );
        println!("offline_checks=OK; SecureCRT runtime and client approval NOT tested");
        return Ok(());
    }
    let info = match bridge.call("ping", serde_json::json!({})).await {
        Ok(info) => info,
        Err(error) => {
            println!(
                "support={}",
                serde_json::to_string(&support::report("securecrt", None))?
            );
            return Err(error);
        }
    };
    println!(
        "support={}",
        serde_json::to_string(&support::report("securecrt", Some(&info)))?
    );
    support::validate_runtime("securecrt", &info)?;
    ensure!(
        matches!(
            support::report("securecrt", Some(&info))["tier"].as_str(),
            Some("tier_1" | "tier_2")
        ),
        "unsupported or incomplete runtime: inspect capability/version report and repair before claiming readiness"
    );
    ensure!(
        info["bridge_version"].as_str() == Some(env!("CARGO_PKG_VERSION")),
        "running adapter version differs; Script > Cancel and run the upgraded script"
    );
    println!("bridge: OK\n{}", serde_json::to_string_pretty(&info)?);
    if info["script_engine"] == "JScript" {
        println!("Native Windows JScript bridge.");
    } else {
        println!("Check the terminal's actual embedded Python compatibility in this report.");
    }
    println!("Client approval rejection still requires the documented interactive test.");
    Ok(())
}

async fn doctor_native(backend: &str, offline: bool, instance: Option<&str>) -> Result<()> {
    let config = Config::load()?;
    let secret = if backend == "xshell" {
        load_xshell_bridge_secret()?
    } else {
        load_bridge_secret()?
    };
    if offline {
        local_cli::emit(&support::report(backend, None))?;
        return Ok(());
    }
    let mut bridge_config = config.bridge;
    bridge_config.port = secret.port;
    let ipc_dir = portable::transport_path(&secret)?;
    let bridge = BridgeClient::new_file(bridge_config, secret, ipc_dir)?;
    let reports = match bridge.runtime_reports_for(instance).await {
        Ok(reports) => reports,
        Err(error) => {
            local_cli::emit(&support::report(backend, None))?;
            return Err(error);
        }
    };
    let mut failed = false;
    let mut output = Vec::new();
    for mut report in reports {
        let runtime = report.get("runtime");
        let support_report = support::report(backend, runtime);
        let validation = runtime.map(|info| support::validate_runtime(backend, info));
        if runtime.is_none()
            || validation.as_ref().is_some_and(|v| v.is_err())
            || !matches!(support_report["tier"].as_str(), Some("tier_1" | "tier_2"))
        {
            failed = true;
        }
        if let Some(Err(error)) = validation {
            report["validation_error"] = serde_json::json!(error.to_string());
        }
        report["support"] = support_report;
        output.push(report);
    }
    local_cli::emit(
        &serde_json::json!({"backend":backend,"instances":output,"all_runtime_checks_passed":!failed}),
    )?;
    ensure!(
        !failed,
        "native checks incomplete. For native_probe_incomplete_or_no_tab, connect an authorized test tab and verify its capabilities. Inspect per-instance reports for other errors"
    );
    Ok(())
}

fn print_codex_config(approval_mode: &str, toolset: &str) -> Result<()> {
    let path = std::env::current_exe()?.to_string_lossy().into_owned();
    let quoted = toml::Value::String(path).to_string();
    let tool_timeout = 65 + 2 * Config::load()?.bridge.request_timeout_ms.div_ceil(1000);
    println!("# Merge this block into your config; do not duplicate an existing securecrt table.");
    println!(
        "[mcp_servers.securecrt]\ncommand = {quoted}\nargs = [\"serve\"]\nstartup_timeout_sec = 30\ntool_timeout_sec = {tool_timeout}\ndefault_tools_approval_mode = \"{approval_mode}\""
    );
    if toolset == "terminal" {
        let names = [
            "connector_doctor",
            "connector_verify_target",
            "connector_exec_multi",
            "connector_exec_script",
            "connector_upload",
            "connector_download",
            "connector_list",
            "connector_open",
            "connector_exec",
            "connector_exec_batch",
            "connector_get_batch_status",
            "connector_get_status",
            "connector_read",
            "connector_read_screen",
            "connector_restore_prompt",
            "connector_stream_open",
            "connector_stream_read",
            "connector_stream_write",
            "connector_resize",
            "connector_interrupt",
            "connector_acknowledge",
            "connector_heartbeat",
            "connector_close",
            "connector_metrics",
        ];
        let tools = names
            .iter()
            .map(|n| toml::Value::String((*n).to_owned()))
            .collect();
        println!("enabled_tools = {}", toml::Value::Array(tools));
    }
    if toolset == "basic" {
        println!(
            "enabled_tools = [\"connector_list\", \"connector_open\", \"connector_exec\", \"connector_get_status\", \"connector_read\", \"connector_close\"]"
        );
    }
    // Per-tool overrides take precedence over the operator's chosen mode.
    // Never silently emit an exception, including for a restricted toolset.
    println!(
        "\n# Requires a Codex version supporting these keys. Test rejection before enabling production sessions."
    );
    Ok(())
}
