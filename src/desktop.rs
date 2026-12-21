//! Windows user-facing launch and inventory. No terminal command execution.
use crate::{
    WINDOWS_BRIDGE_SCRIPT, bridge::BridgeClient, config, digest, installation, portable,
    reject_symlink,
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    ffi::OsStr,
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use tokio::time::{sleep, timeout};

pub mod update;

const VERSION: &str = env!("CARGO_PKG_VERSION");
const DISCOVERY: &str = include_str!("desktop/discover.ps1");
const LOAD_MENU: &str = concat!(
    "$ErrorActionPreference='Stop'\nAdd-Type -TypeDefinition @'\n",
    include_str!("desktop/menu.cs"),
    "\n'@\n",
    include_str!("desktop/load-script.ps1")
);

#[derive(clap::Args)]
pub struct Start {
    #[arg(long,value_parser=["securecrt","xshell"])]
    backend: String,
    /// Verify this exact terminal executable, including a portable installation.
    #[arg(long)]
    executable: Option<PathBuf>,
    /// Existing terminal process to receive the script. Requires an idle confirmation.
    #[arg(long, value_delimiter = ',', conflicts_with = "all")]
    pid: Vec<u32>,
    /// Include every running process of this backend in the current session.
    #[arg(long, conflicts_with = "fresh_profile")]
    all: bool,
    #[arg(long)]
    confirmed_idle: bool,
    /// Allow the operator to select a specific installed copy or an idle window.
    #[arg(long)]
    interactive: bool,
    /// Launch SecureCRT in a new, empty configuration directory (isolated testing).
    #[arg(long, conflicts_with = "pid", requires = "executable")]
    fresh_profile: Option<PathBuf>,
    /// Explicit combined setup and start, including Codex registration when needed.
    #[arg(long)]
    setup: bool,
}

#[derive(Debug, Deserialize, Serialize)]
struct Application {
    backend: String,
    path: PathBuf,
    pid: u32,
    version: String,
    source: String,
    trusted: bool,
    #[serde(default, skip_serializing)]
    digest: String,
    #[serde(default, skip_serializing)]
    title: String,
    #[serde(default, skip_serializing)]
    birth: String,
}

pub(crate) async fn powershell(
    code: &str,
    env: &[(&str, &OsStr)],
    seconds: u64,
) -> Result<Vec<u8>> {
    let root = PathBuf::from(std::env::var_os("SystemRoot").context("Windows SystemRoot missing")?);
    ensure!(root.is_absolute(), "invalid Windows root");
    let mut command =
        tokio::process::Command::new(root.join("System32/WindowsPowerShell/v1.0/powershell.exe"));
    command
        .creation_flags(0x08000000)
        // A GUI or pwsh parent can export an incompatible PSModulePath.
        // Only use Windows PowerShell's own modules in this helper.
        .env(
            "PSModulePath",
            root.join("System32/WindowsPowerShell/v1.0/Modules"),
        )
        .kill_on_drop(true)
        .args(["-NoLogo", "-NoProfile", "-NonInteractive", "-Command", code])
        .stdin(std::process::Stdio::null());
    for (name, value) in env {
        command.env(name, value);
    }
    let output = timeout(Duration::from_secs(seconds), command.output())
        .await
        .context(
            "Windows helper timed out. Inspect the selected application before continuing",
        )??;
    ensure!(
        output.status.success(),
        "Windows integration failed: {}",
        String::from_utf8_lossy(&output.stderr)
            .chars()
            .take(450)
            .collect::<String>()
    );
    Ok(output.stdout)
}

pub(crate) async fn diagnostic_processes() -> Result<Vec<Value>> {
    let output = powershell(&format!("$McpDiagnosticOnly=$true\n{DISCOVERY}"), &[], 5).await?;
    Ok(serde_json::from_slice(&output)?)
}

async fn discover(
    backend: &str,
    path: Option<&Path>,
    interactive: bool,
    fresh: bool,
) -> Result<Vec<Application>> {
    if let Some(path) = path {
        ensure!(path.is_absolute(), "--executable must be absolute");
        reject_symlink(path)?;
    }
    let exe = std::env::current_exe()?;
    let output = powershell(
        DISCOVERY,
        &[
            ("MCP_FIND_BACKEND", backend.as_ref()),
            (
                "MCP_FIND_TITLES",
                if interactive { "1" } else { "0" }.as_ref(),
            ),
            ("MCP_FIND_FRESH", if fresh { "1" } else { "0" }.as_ref()),
            (
                "MCP_FIND_PATH",
                path.map(Path::as_os_str).unwrap_or_default(),
            ),
            (
                "MCP_BUNDLE_DIR",
                exe.parent()
                    .context("missing package directory")?
                    .as_os_str(),
            ),
        ],
        25,
    )
    .await?;
    serde_json::from_slice(&output).context("invalid Windows discovery result")
}

fn entry(backend: &str) -> Result<PathBuf> {
    let root = config::app_dir()?;
    Ok(if backend == "securecrt" {
        config::bridge_script_path()?
    } else {
        root.join("xshell-scripts")
            .join(config::XSHELL_INSTALLED_SCRIPT_FILE)
    })
}

pub(crate) fn verify_entry_file(backend: &str, program: Option<&str>) -> Result<(PathBuf, String)> {
    let path = entry(backend)?;
    reject_symlink(path.parent().context("missing script directory")?)?;
    reject_symlink(&path)?;
    let root = config::app_dir()?;
    reject_symlink(&root)?;
    reject_symlink(&root.join("entries.json"))?;
    let metadata: Value = serde_json::from_slice(
        &fs::read(root.join("entries.json"))
            .context("entry receipt missing. Run install or init")?,
    )?;
    ensure!(
        metadata["version"] == VERSION,
        "different installed version. Use the matching package"
    );
    let hash =
        digest::file_sha256(&path).context("missing installed entry. Run setup to repair")?;
    ensure!(
        metadata[backend] == hash,
        "installed entry changed. Run setup to repair"
    );
    if let Some(wanted) = program {
        ensure!(
            metadata["binary_sha256"] == wanted,
            "installation and entry differ"
        );
    }
    Ok((path, hash))
}

pub(crate) fn verify_entry(backend: &str) -> Result<(PathBuf, String)> {
    let root = config::app_dir()?;
    let installed = installation::installed(&root)?;
    let result = verify_entry_file(backend, installed.as_ref().map(|i| i.sha256.as_str()))?;
    if let Some(receipt) = installed {
        ensure!(receipt.version == VERSION, "installation and entry differ");
        let installed = receipt.path(&root)?;
        reject_symlink(&installed)?;
        ensure!(
            digest::file_sha256(&installed)? == receipt.sha256,
            "installed binary changed. Run setup to repair"
        );
    }
    Ok(result)
}

fn bridge(backend: &str) -> Result<BridgeClient> {
    let mut cfg = config::Config::load()?.bridge;
    let secret = if backend == "securecrt" {
        config::load_bridge_secret()?
    } else {
        config::load_xshell_bridge_secret()?
    };
    cfg.port = secret.port;
    let ipc = portable::transport_path(&secret)?;
    BridgeClient::new_file(cfg, secret, ipc)
}

async fn inspect(client: &BridgeClient, pid: Option<u32>) -> Result<Vec<Value>> {
    let expected = digest::sha256_hex(WINDOWS_BRIDGE_SCRIPT);
    let hosts = client.online_native_hosts().await?;
    let tasks = hosts.into_iter().filter(|(_,owner)|pid.is_none_or(|p|p==*owner))
        .map(|(instance,owner)| {
            let expected=&expected;
            async move {
                let Ok(Ok(info))=timeout(Duration::from_secs(5),client.probe_host(&instance)).await else {
                    return json!({"pid":owner,"instance":instance,"state":"unresponsive","current":false})
                };
                let matches=info["bridge_version"]==VERSION && info["adapter_sha256"].as_str()==Some(expected)
                    && info["protocol_version"]==config::PROTOCOL && info["host_pid"]==owner && owner>0;
                json!({"pid":owner,"instance":instance,"version":info["bridge_version"],"current":matches,
                    "state":if matches {"online"} else {"requires_inspection"},
                    "active_captures":info["active_captures"],"unresolved":info["unresolved_sessions"].as_array().map(Vec::len)})
            }
        });
    let mut rows = futures::future::join_all(tasks).await;
    let mut occurrences = std::collections::HashMap::new();
    for row in &rows {
        *occurrences.entry(row["pid"].as_u64()).or_insert(0) += 1;
    }
    for row in &mut rows {
        if occurrences[&row["pid"].as_u64()] > 1 {
            row["current"] = json!(false);
            row["state"] = json!("duplicate_instances");
        }
    }
    Ok(rows)
}

pub async fn status(summary: bool) -> Result<()> {
    let root = config::app_dir()?;
    let mut report =
        json!({"package":VERSION,"installed":installation::installed(&root)?.map(|i|i.version)});
    match discover("", None, false, false).await {
        Ok(list) => report["applications"] = json!(list),
        Err(e) => report["discovery_error"] = json!(e.to_string()),
    }
    for name in ["securecrt", "xshell"] {
        let mut row = json!({"entry":entry(name)?,"entry_verified":verify_entry(name).is_ok()});
        match bridge(name) {
            Ok(client) => match inspect(&client, None).await {
                Ok(hosts) => row["running"] = json!(hosts),
                Err(e) => row["error"] = json!(e.to_string()),
            },
            Err(_) => row["state"] = json!("not_initialized_or_invalid"),
        }
        report[name] = row;
    }
    if !summary {
        return crate::local_cli::emit(&report);
    }
    println!(
        "SecureCRT MCP {VERSION}   已安装版本 / Installed  {}",
        report["installed"].as_str().unwrap_or("未登记 / unmanaged")
    );
    if report.get("discovery_error").is_some() {
        println!("无法自动探测终端 / Discovery unavailable")
    }
    for (key, title) in [("securecrt", "SecureCRT"), ("xshell", "Xshell")] {
        let row = &report[key];
        let check = if row["entry_verified"] == true {
            "已校验 / verified"
        } else {
            "请检查安装 / check setup"
        };
        println!("\n{title}   {check}");
        println!(
            "  {}",
            crate::native_choice_text(row["entry"].as_str().unwrap_or_default())
        );
        let online = row["running"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default();
        for host in online {
            let label = if host["current"] == true {
                "在线 / online"
            } else {
                "需检查 / inspect"
            };
            println!(
                "  PID {}   {}   {}   采集中 / active {}   未决 / unresolved {}",
                host["pid"],
                label,
                crate::native_choice_text(host["version"].as_str().unwrap_or("?")),
                host["active_captures"],
                host["unresolved"]
            );
        }
        if row.get("error").is_some() {
            println!("  探测失败 / Probe failed")
        }
        for app in report["applications"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|a| a["backend"] == key)
        {
            let pid = app["pid"].as_u64().unwrap_or_default();
            if pid > 0 && online.iter().any(|v| v["pid"] == pid) {
                continue;
            }
            let label = if app["source"] == "elevated_process" {
                format!(
                    "PID {pid}  管理员窗口，确认空闲后手动运行上方脚本 / elevated, load the verified entry manually when idle"
                )
            } else if pid == 0 {
                "检测到 / found".to_string()
            } else {
                format!("PID {pid}  未确认桥接 / unconfirmed")
            };
            println!(
                "  {label}   {}",
                crate::native_choice_text(app["path"].as_str().unwrap_or(""))
            );
        }
    }
    Ok(())
}

fn running_for(hosts: &[Value], pid: u32) -> Vec<Value> {
    hosts
        .iter()
        .filter(|host| host["pid"] == pid)
        .cloned()
        .collect()
}

fn choose<'a>(
    args: &Start,
    apps: &'a [Application],
    hosts: &[Value],
) -> Result<Vec<&'a Application>> {
    let existing = args.all
        || !args.pid.is_empty()
        || (apps.iter().any(|a| a.pid > 0) && args.fresh_profile.is_none());
    let selected_path = args
        .executable
        .as_deref()
        .map(fs::canonicalize)
        .transpose()?;
    let choices: Vec<_> = apps
        .iter()
        .filter(|app| {
            if existing != (app.pid > 0) {
                return false;
            }
            if let Some(path) = &selected_path {
                if fs::canonicalize(&app.path).as_ref().ok() != Some(path) {
                    return false;
                }
            }
            args.pid.is_empty() || args.pid.contains(&app.pid)
        })
        .collect();
    ensure!(
        !choices.is_empty(),
        "no matching {} terminal. Set SECURECRT_MCP_{}_EXE to its absolute executable path",
        args.backend,
        args.backend.to_uppercase()
    );
    ensure!(
        args.pid
            .iter()
            .all(|p| *p > 0 && choices.iter().any(|a| a.pid == *p)),
        "a selected PID is missing or no longer matches this application"
    );
    if existing
        && choices
            .iter()
            .all(|a| !running_for(hosts, a.pid).is_empty())
    {
        return Ok(choices);
    }
    if existing && args.confirmed_idle && (args.all || !args.pid.is_empty()) {
        return Ok(choices);
    }
    if !existing && choices.len() == 1 && (choices[0].trusted || choices[0].source == "explicit") {
        return Ok(choices);
    }
    ensure!(
        args.interactive,
        "choose a verified --executable or specify idle --pid values with --confirmed-idle"
    );
    for (i, app) in choices.iter().enumerate() {
        let running = running_for(hosts, app.pid);
        let status = match running.as_slice() {
            [] if app.source == "elevated_process" => {
                "管理员窗口，需手动加载 / elevated, manual only"
            }
            [] if app.path.as_os_str().is_empty() => "unverified",
            [] if existing => "not loaded",
            [] => "new window",
            [host] if host["current"] == true => "already running",
            _ => "inspect existing bridge",
        };
        println!(
            "{}) {} PID={} [{}] version={} vendor_signed={} {} {}",
            i + 1,
            app.backend,
            app.pid,
            status,
            crate::native_choice_text(&app.version),
            app.trusted,
            crate::native_choice_text(&app.path.to_string_lossy()),
            crate::native_choice_text(&app.title.chars().take(85).collect::<String>())
        );
    }
    if existing {
        println!(
            "Confirm only authorized idle windows. Do not select a running job, login prompt or an unknown script."
        );
        print!("输入序号（如 1,3），ALL 选择全部已确认空闲的窗口，0 取消 / Numbers, ALL or 0 > ");
    } else {
        print!("选择已核验的程序，0 取消 / Choose a number or 0 > ");
    }
    io::stdout().flush()?;
    let mut input = String::new();
    io::stdin().read_line(&mut input)?;
    let selection = input.trim();
    if existing && selection.eq_ignore_ascii_case("all") {
        return Ok(choices);
    }
    let mut selected = Vec::new();
    for part in selection.split(',') {
        let index = part
            .trim()
            .parse::<usize>()
            .context("selection cancelled")?;
        ensure!((1..=choices.len()).contains(&index), "selection cancelled");
        if !selected.contains(&index) {
            selected.push(index)
        }
    }
    ensure!(existing || selected.len() == 1, "choose one executable");
    Ok(selected.into_iter().map(|i| choices[i - 1]).collect())
}

async fn load_menu(terminal: &Application, pid: u32, path: &Path, hash: &str) -> Result<()> {
    powershell(LOAD_MENU,&[
        ("MCP_START_PID",pid.to_string().as_ref()),
        ("MCP_START_BIRTH",terminal.birth.as_ref()),("MCP_START_ENTRY",path.as_os_str()),
        ("MCP_START_BACKEND",terminal.backend.as_ref()),("MCP_START_EXE",terminal.path.as_os_str()),
        ("MCP_ENTRY_DIGEST",hash.as_ref()),
    ],25).await.with_context(||format!("Use the native Run Script picker for {} if loading did not start. Never run a second copy blindly",path.display()))?;
    Ok(())
}

fn report_running(backend: &str, hosts: &[Value], started: bool) -> Result<()> {
    let ok = !hosts.is_empty() && hosts.iter().all(|h| h["current"] == true);
    crate::local_cli::emit(
        &json!({"backend":backend,"state":if !ok {"requires_inspection"} else if started {"started"}else{"already_running"},
        "hosts":hosts,"remote_input":false,"version":VERSION}),
    )?;
    ensure!(
        ok,
        "not all selected windows are current. No takeover or forced restart. Inspect terminal-status before reloading"
    );
    Ok(())
}

pub async fn install() -> Result<()> {
    let root = config::app_dir()?;
    let override_dir = config::script_override("SECURECRT_MCP_SHORTCUTS")?;
    installation::install()?;
    if override_dir.is_none() && std::env::var_os("SECURECRT_MCP_HOME").is_some() {
        return Ok(());
    }
    // Optional Windows integration is retried on the next install. An enterprise
    // policy blocking Start Menu writes must not invalidate a working client.
    match powershell(
        include_str!("desktop/shortcuts.ps1"),
        &[
            (
                "MCP_SHORTCUT_ROOT",
                override_dir
                    .as_deref()
                    .map(Path::as_os_str)
                    .unwrap_or_default(),
            ),
            ("MCP_SHORTCUT_APP", root.as_os_str()),
        ],
        12,
    )
    .await
    {
        Ok(out) => println!("{}", String::from_utf8_lossy(&out)),
        Err(error) => eprintln!(
            "Start Menu unavailable ({error:#}). Use the start-*.cmd launchers in the application directory."
        ),
    }
    Ok(())
}

pub async fn start(mut args: Start) -> Result<()> {
    let backend = &args.backend;
    if args.executable.is_none() {
        let name = format!("SECURECRT_MCP_{}_EXE", backend.to_uppercase());
        args.executable = std::env::var_os(name)
            .filter(|p| !p.is_empty())
            .map(PathBuf::from);
    }
    if let Some(program) = &args.executable {
        ensure!(
            program.is_absolute() && program.is_file(),
            "expected an existing absolute terminal executable"
        );
        reject_symlink(program)?;
    }
    let root = config::app_dir()?;
    ensure!(
        args.fresh_profile.is_none() || backend == "securecrt",
        "empty profiles are supported only by SecureCRT"
    );
    let _lock = installation::transaction::lock(&root, &format!("{backend}-start.lock"))?;
    ensure!(
        !args.confirmed_idle || args.all || !args.pid.is_empty(),
        "specify --pid or --all when confirming idle"
    );
    if args.setup {
        install().await?
    }
    let client = bridge(backend)?;
    let target = if args.pid.len() == 1 {
        Some(args.pid[0])
    } else {
        None
    };
    let current = inspect(&client, target).await?;
    // An unqualified non-interactive start is a fast idempotent ensure-online.
    // Interactive launch and --all also inspect newly opened, unbridged windows.
    if args.fresh_profile.is_none()
        && args.executable.is_none()
        && !current.is_empty()
        && (target.is_some() || (!args.interactive && args.pid.is_empty() && !args.all))
    {
        return report_running(backend, &current, false);
    }
    let (path, hash) = verify_entry(backend)?;
    let apps = discover(
        backend,
        args.executable.as_deref(),
        args.interactive,
        args.fresh_profile.is_some(),
    )
    .await?;
    if args.fresh_profile.is_none() {
        for app in &apps {
            if app.source == "elevated_process"
                && (args.pid.is_empty() || args.pid.contains(&app.pid))
                && running_for(&current, app.pid).is_empty()
            {
                eprintln!(
                    "{} PID {} 管理员窗口。核对空闲和脚本状态后，在终端内手动运行 / Elevated terminal. Check idle and script status before using Run Script: {}",
                    backend,
                    app.pid,
                    crate::native_choice_text(&path.to_string_lossy())
                );
            }
        }
    }
    let selected = choose(&args, &apps, &current)?;
    let mut outcomes = Vec::new();
    let mut started = false;
    for app in selected {
        // The selected process may have changed while the user was choosing.
        let pid = (app.pid > 0).then_some(app.pid);
        if let Some(pid) = pid {
            let active = inspect(&client, Some(pid)).await?;
            if !active.is_empty() {
                outcomes.extend(active);
                continue;
            }
            if !running_for(&current, pid).is_empty() {
                outcomes
                    .push(json!({"pid":pid,"state":"previous_bridge_disappeared","current":false}));
                continue;
            }
        }
        match launch_one(&client, &args, app, &path, &hash).await {
            Ok(values) => {
                outcomes.extend(values);
                started = true;
            }
            Err(e) => {
                eprintln!("{} PID={} startup not confirmed: {e:#}", backend, app.pid);
                outcomes.push(json!({"pid":app.pid,"state":"not_confirmed","current":false}));
            }
        }
    }
    report_running(backend, &outcomes, started)
}

async fn launch_one(
    client: &BridgeClient,
    args: &Start,
    selected: &Application,
    path: &Path,
    hash: &str,
) -> Result<Vec<Value>> {
    let backend = &args.backend;
    let root = config::app_dir()?;
    ensure!(
        !selected.path.as_os_str().is_empty(),
        "cannot verify terminal process identity"
    );
    let subject = if selected.pid > 0 {
        load_menu(selected, selected.pid, path, hash).await?;
        selected.pid
    } else {
        if let Some(profile) = &args.fresh_profile {
            ensure!(
                profile.is_absolute() && !profile.try_exists()?,
                "--fresh-profile requires a new absolute directory"
            );
            fs::create_dir(profile)?;
        }
        // Redirecting the three standard files alone still leaked extra inherited
        // handles from a pipeline to the long-lived GUI. Use ShellExecute here.
        let output = powershell(
            include_str!("desktop/launch.ps1"),
            &[
                ("MCP_START_EXE", selected.path.as_os_str()),
                ("MCP_EXE_DIGEST", selected.digest.as_ref()),
                ("MCP_ENTRY_DIGEST", hash.as_ref()),
                ("MCP_START_ENTRY", path.as_os_str()),
                ("MCP_START_BACKEND", backend.as_ref()),
                (
                    "MCP_FRESH_PROFILE",
                    args.fresh_profile
                        .as_deref()
                        .map(Path::as_os_str)
                        .unwrap_or_default(),
                ),
                ("SECURECRT_MCP_HOME", root.as_os_str()),
            ],
            20,
        )
        .await?;
        let pid = std::str::from_utf8(&output)?
            .trim()
            .parse::<u32>()
            .context("terminal did not return a process ID")?;
        if backend == "xshell" {
            load_menu(selected, pid, path, hash).await?;
        }
        pid
    };
    let deadline = Instant::now() + Duration::from_secs(24);
    loop {
        let matches = inspect(client, Some(subject)).await?;
        if !matches.is_empty() {
            return Ok(matches);
        }
        ensure!(
            Instant::now() < deadline,
            "launch not confirmed. Inspect PID {subject} and {}. No command or restart was issued",
            path.display()
        );
        sleep(Duration::from_millis(300)).await;
    }
}

#[cfg(test)]
mod selection_tests {
    use super::*;
    fn options() -> Start {
        Start {
            backend: "securecrt".into(),
            executable: None,
            pid: Vec::new(),
            all: false,
            confirmed_idle: false,
            interactive: false,
            fresh_profile: None,
            setup: false,
        }
    }
    fn app(pid: u32) -> Application {
        Application {
            backend: "securecrt".into(),
            path: "test.exe".into(),
            pid,
            version: "test".into(),
            source: "fixture".into(),
            trusted: true,
            digest: String::new(),
            title: String::new(),
            birth: String::new(),
        }
    }

    #[test]
    fn cold_start_rejects_ambiguity_without_a_verified_choice() {
        let args = options();
        assert!(choose(&args, &[], &[]).is_err());
        assert!(choose(&args, &[app(0), app(0)], &[]).is_err());
        let mut unknown = app(0);
        unknown.trusted = false;
        assert!(choose(&args, &[unknown], &[]).is_err());
        assert_eq!(choose(&args, &[app(0)], &[]).unwrap()[0].pid, 0);
        assert!(choose(&args, &[app(0), app(25)], &[]).is_err());
    }

    #[test]
    fn an_unverified_window_cannot_become_an_automatic_cold_launch() {
        let args = options();
        let mut elevated = app(70);
        elevated.source = "elevated_process".into();
        elevated.path.clear();
        elevated.trusted = false;
        assert!(choose(&args, &[app(0), elevated], &[]).is_err());
    }

    #[test]
    fn pid_scope_rejects_missing_targets_deduplicates_and_never_implicitly_confirms() {
        let apps = [app(0), app(11), app(22), app(33), app(44)];
        let live = [
            json!({"pid":11,"current":true}),
            json!({"pid":33,"current":true}),
        ];
        let mut args = options();
        args.pid = vec![11, 22, 22];
        assert!(choose(&args, &apps, &live).is_err());
        args.confirmed_idle = true;
        let chosen = choose(&args, &apps, &live).unwrap();
        assert_eq!(
            chosen.iter().map(|a| a.pid).collect::<Vec<_>>(),
            vec![11, 22]
        );
        args.pid.push(99);
        assert!(choose(&args, &apps, &live).is_err());
        args.pid.clear();
        args.all = true;
        assert_eq!(choose(&args, &apps, &live).unwrap().len(), 4);
        assert!(choose(&args, &[app(0)], &[]).is_err());
        args.confirmed_idle = false;
        assert!(choose(&args, &apps, &live).is_err());
        assert_eq!(choose(&args, &[app(11), app(33)], &live).unwrap().len(), 2);
    }
}
