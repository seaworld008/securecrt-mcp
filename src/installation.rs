//! User-scoped installation and additive Codex configuration. No PATH changes.
pub(crate) mod transaction;
use crate::{
    config::{self, BridgeSecret, Config},
    digest, reject_symlink,
};
use anyhow::{Context, Result, ensure};
use std::{
    fs,
    path::{Path, PathBuf},
};
use toml_edit::{DocumentMut, value};
use transaction::{Transaction, ensure_directory, read_optional};
use uuid::Uuid;

fn install_binary(tx: &mut Transaction, bin: &Path, name: &str, bytes: &[u8]) -> Result<PathBuf> {
    let destination = bin.join(name);
    match tx.put(&destination, bytes, true) {
        Ok(()) => Ok(destination),
        Err(error)
            if cfg!(windows)
                && error
                    .downcast_ref::<std::io::Error>()
                    .is_some_and(|e| matches!(e.raw_os_error(), Some(5 | 32 | 33))) =>
        {
            // A live MCP image is pinned by Windows. Leave the running client
            // alone and install this exact build alongside it for the next load.
            let directory = bin.join(crate::digest::sha256_hex(bytes));
            reject_symlink(&directory)?;
            fs::create_dir_all(&directory)?;
            let versioned = directory.join(name);
            reject_symlink(&versioned)?;
            if versioned.exists() {
                ensure!(
                    fs::read(&versioned)? == bytes,
                    "installed digest path contains different bytes"
                );
            } else {
                tx.put(&versioned, bytes, true)?;
            }
            Ok(versioned)
        }
        Err(error) => Err(error),
    }
}

fn codex_path() -> Result<PathBuf> {
    if let Some(root) = std::env::var_os("CODEX_HOME") {
        let root = PathBuf::from(root);
        ensure!(root.is_absolute(), "CODEX_HOME must be absolute");
        return Ok(root.join("config.toml"));
    }
    let home = if cfg!(windows) {
        std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"))
    } else {
        std::env::var_os("HOME")
    };
    Ok(PathBuf::from(home.context("HOME/USERPROFILE unavailable")?).join(".codex/config.toml"))
}

pub(crate) fn configure_codex(text: &str, binary: &Path, app_root: &Path) -> Result<String> {
    ensure!(app_root.is_absolute(), "application root must be absolute");
    let mut document = text
        .parse::<DocumentMut>()
        .context("invalid Codex TOML; existing configuration preserved")?;
    if let Some(servers) = document.get("mcp_servers") {
        ensure!(
            servers.as_table_like().is_some(),
            "mcp_servers must be a TOML table; configuration preserved"
        );
        if let Some(server) = servers.get("securecrt") {
            ensure!(
                server.as_table_like().is_some(),
                "securecrt MCP entry must be a table; configuration preserved"
            );
            if let Some(env) = server.get("env") {
                ensure!(
                    env.as_table_like().is_some(),
                    "securecrt MCP env must be a TOML table; configuration preserved"
                );
            }
        }
    }
    let table = &mut document["mcp_servers"]["securecrt"];
    table["command"] = value(binary.to_string_lossy().as_ref());
    let mut arguments = toml_edit::Array::new();
    arguments.push("serve");
    table["args"] = value(arguments);
    table["env"]["SECURECRT_MCP_HOME"] = value(app_root.to_string_lossy().as_ref());
    if table.get("startup_timeout_sec").is_none() {
        table["startup_timeout_sec"] = value(30);
    }
    if table.get("tool_timeout_sec").is_none() {
        table["tool_timeout_sec"] = value(90);
    }
    // Existing approvals/enabled_tools and all other client settings are owned
    // by the operator. A new entry uses the client's own approval defaults.
    Ok(document.to_string())
}

pub(crate) fn setup_configuration(
    tx: &mut Transaction,
    root: &Path,
    force: bool,
    native: bool,
) -> Result<()> {
    let path = config::config_path()?;
    reject_symlink(&path)?;
    let settings = if !path.try_exists()? || force {
        let settings = Config::default();
        settings.validate()?;
        tx.config(&path, toml::to_string_pretty(&settings)?.as_bytes())?;
        settings
    } else {
        Config::load()?
    };
    for (backend, file) in [
        ("securecrt", config::bridge_config_path()?),
        ("xshell", config::xshell_bridge_config_path()?),
    ] {
        if !native && backend == "xshell" {
            continue;
        }
        reject_symlink(&file)?;
        let port = if backend == "xshell" {
            settings
                .bridge
                .port
                .checked_add(1)
                .context("bridge port too high for Xshell")?
        } else {
            settings.bridge.port
        };
        let exists = file.try_exists()? && !force;
        let mut secret = if exists {
            if backend == "xshell" {
                config::load_xshell_bridge_secret()?
            } else {
                config::load_bridge_secret()?
            }
        } else {
            BridgeSecret {
                host: settings.bridge.host.clone(),
                port,
                token: format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple()),
                max_request_bytes: config::MAX_FRAME,
                ipc_dir: None,
            }
        };
        let mut changed = !exists;
        if native && secret.ipc_dir.is_none() {
            secret.ipc_dir = Some(
                root.join(format!("{backend}-native-ipc"))
                    .display()
                    .to_string(),
            );
            changed = true;
        }
        if backend == "securecrt" && secret.port != port {
            secret.port = port;
            changed = true;
        }
        if changed {
            tx.config(&file, &serde_json::to_vec_pretty(&secret)?)?;
        }
    }
    Ok(())
}

#[derive(serde::Serialize, serde::Deserialize)]
pub(crate) struct Installed {
    pub version: String,
    pub sha256: String,
    pub side_by_side: bool,
}

impl Installed {
    pub fn path(&self, root: &Path) -> Result<PathBuf> {
        ensure!(
            self.sha256.len() == 64 && self.sha256.bytes().all(|b| b.is_ascii_hexdigit()),
            "invalid installed build digest"
        );
        let mut dir = root.join("bin");
        reject_symlink(&dir)?;
        if self.side_by_side {
            dir.push(&self.sha256);
            reject_symlink(&dir)?;
        }
        Ok(dir.join(binary_name()))
    }
}

pub(crate) fn binary_name() -> &'static str {
    if cfg!(windows) {
        "securecrt-mcp.exe"
    } else {
        "securecrt-mcp"
    }
}

pub(crate) fn installed(root: &Path) -> Result<Option<Installed>> {
    read_optional(&root.join("installation.json"))?
        .map(|data| serde_json::from_slice(&data).context("invalid installation receipt"))
        .transpose()
}

pub(crate) fn version_tuple(s: &str) -> Result<[u64; 3]> {
    s.split('-')
        .next()
        .unwrap_or_default()
        .split('.')
        .map(str::parse)
        .collect::<std::result::Result<Vec<_>, _>>()?
        .try_into()
        .map_err(|_| anyhow::anyhow!("invalid installed version"))
}

#[cfg(windows)]
fn stop_launcher(backend: &str, home: &str, program: &str) -> String {
    format!(
        r#"@echo off
setlocal DisableDelayedExpansion
set "SECURECRT_MCP_HOME={home}"
chcp 65001 >nul
cd /d "%~dp0"
if not exist "{program}" goto missing
echo Confirm no command is running or unresolved before stopping the bridge.
choice /c YN /n /m "Stop the idle bridge? [Y/N] "
if errorlevel 2 exit /b 0
if errorlevel 1 goto confirmed
exit /b 1
:confirmed
"{program}" stop-native-host --backend {backend} --choose --confirmed-idle
set "mcp_exit=%errorlevel%"
if not "%mcp_exit%"=="0" goto failed
echo.
echo Stop request finished. Review the result above; SSH connections remain open.
echo Read START-HERE.md for the next step.
pause
exit /b 0
:missing
echo Missing securecrt-mcp.exe. Extract the complete ZIP first.
set "mcp_exit=2"
:failed
echo.
echo Bridge was not confirmed stopped. Inspect its state; do not retry an unknown result.
echo Keep the error above. See START-HERE.md for troubleshooting.
pause
exit /b %mcp_exit%
"#
    )
    .replace('\n', "\r\n")
}

#[cfg(windows)]
fn install_launchers(
    tx: &mut Transaction,
    root: &Path,
    exe: &Path,
    prior: Option<&Installed>,
) -> Result<()> {
    let relative = exe.strip_prefix(root)?.display().to_string();
    ensure!(
        relative
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"\\\\-./".contains(&b)),
        "unexpected launcher target"
    );
    // All launchers follow the selected digest path when the original image
    // is locked. Migrate only exact historical templates, preserving user edits.
    let default = root.join("bin").join(binary_name());
    let previous = prior.map(|receipt| receipt.path(root)).transpose()?;
    for backend in ["securecrt", "xshell"] {
        let path = root.join(format!("stop-{backend}.cmd"));
        let updated = stop_launcher(backend, "%~dp0", &format!("%~dp0{relative}"));
        if let Some(old) = read_optional(&path)? {
            let known = [Some(&default), previous.as_ref()]
                .into_iter()
                .flatten()
                .any(|exe| {
                    let relative = exe
                        .strip_prefix(root)
                        .expect("managed binary is under root");
                    old == stop_launcher(backend, &root.to_string_lossy(), &exe.to_string_lossy())
                        .as_bytes()
                        || old
                            == stop_launcher(
                                backend,
                                "%~dp0",
                                &format!("%~dp0{}", relative.display()),
                            )
                            .as_bytes()
                });
            if !known && old != updated.as_bytes() {
                eprintln!(
                    "Custom stop launcher preserved. Verify the selected binary before using stop-{backend}.cmd."
                );
                continue;
            }
        }
        tx.put(&path, updated.as_bytes(), false)?;
    }
    for (name, args) in [
        ("start-securecrt", "start --backend securecrt --interactive"),
        ("start-xshell", "start --backend xshell --interactive"),
        ("terminal-status", "terminals --summary"),
        ("check-update", "update"),
        ("update", "update --apply"),
    ] {
        let launcher = format!(
            "@echo off\r\nsetlocal DisableDelayedExpansion\r\nchcp 65001 >nul\r\nset \"SECURECRT_MCP_HOME=%~dp0\"\r\n\"%~dp0{relative}\" {args}\r\nset \"result=%errorlevel%\"\r\npause\r\nexit /b %result%\r\n"
        );
        tx.put(
            &root.join(format!("{name}.cmd")),
            launcher.as_bytes(),
            false,
        )?;
    }
    Ok(())
}

pub fn install() -> Result<()> {
    setup(true, false)
}

pub fn initialize(force: bool) -> Result<()> {
    setup(false, force)
}

fn setup(register: bool, force: bool) -> Result<()> {
    let root = config::app_dir()?;
    ensure_directory(&root)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&root, fs::Permissions::from_mode(0o700))?;
    }
    let _guard = transaction::lock(&root, "setup.lock")?;
    let prior = installed(&root)?;
    let version = env!("CARGO_PKG_VERSION");
    if let Some(old) = &prior {
        ensure!(
            version_tuple(&old.version)? <= version_tuple(version)?,
            "newer MCP is installed. Use its matching package instead of downgrading"
        );
    }
    let codex = if register {
        let path = codex_path()?;
        let dir = path
            .parent()
            .context("Codex configuration directory unavailable")?;
        let lock = transaction::lock(dir, "securecrt-mcp-install.lock")?;
        let text = String::from_utf8(read_optional(&path)?.unwrap_or_default())?;
        // Validate the whole managed TOML path before publishing any program or script.
        configure_codex(&text, &root.join("bin").join(binary_name()), &root)?;
        Some((path, text, lock))
    } else {
        None
    };
    let bytes = fs::read(std::env::current_exe()?)?;
    let sha = digest::sha256_hex(&bytes);
    ensure!(
        register || prior.as_ref().is_none_or(|p| p.sha256 == sha),
        "a different Codex-managed build is installed. Use install to update its executable and scripts together"
    );
    let bin = root.join("bin");
    let first = !root.join("config.toml").try_exists()?;
    let (destination, changed) = Transaction::run(|tx| {
        setup_configuration(tx, &root, force, cfg!(windows))?;
        let destination = if register {
            ensure_directory(&bin)?;
            let current = match &prior {
                Some(old) => old.path(&root)?,
                None => bin.join(binary_name()),
            };
            let old = read_optional(&current)?;
            let identical = old.as_deref() == Some(bytes.as_slice());
            if let Some(old) = old.filter(|bytes| {
                !identical
                    && prior
                        .as_ref()
                        .is_none_or(|p| p.sha256 == digest::sha256_hex(bytes))
            }) {
                let backup = root.join("previous");
                ensure_directory(&backup)?;
                tx.put(&backup.join(binary_name()), &old, true)?;
                tx.put(
                    &backup.join("SHA256"),
                    digest::sha256_hex(&old).as_bytes(),
                    false,
                )?;
            }
            let dest = if identical && current != bin.join(binary_name()) {
                current
            } else {
                install_binary(tx, &bin, binary_name(), &bytes)?
            };
            Some(dest)
        } else {
            None
        };
        #[cfg(windows)]
        {
            let previous = prior.as_ref().map(|i| i.path(&root)).transpose()?;
            crate::portable::install_scripts(
                tx,
                &bytes,
                &sha,
                destination.as_deref().or(previous.as_deref()),
            )?;
        }
        #[cfg(not(windows))]
        tx.put(
            &config::bridge_script_path()?,
            crate::BRIDGE_SCRIPT.as_bytes(),
            false,
        )?;
        #[cfg(not(windows))]
        tx.retire(&root, "securecrt_bridge.py")?;
        if let (Some(dest), Some((path, original, _))) = (&destination, &codex) {
            ensure!(
                read_optional(path)?.unwrap_or_default() == original.as_bytes(),
                "Codex configuration changed during setup. Inspect edits first"
            );
            let updated = configure_codex(original, dest, &root)?;
            let receipt = Installed {
                version: version.into(),
                sha256: sha.clone(),
                side_by_side: dest != &bin.join(binary_name()),
            };
            tx.put(
                &root.join("installation.json"),
                &serde_json::to_vec_pretty(&receipt)?,
                false,
            )?;
            #[cfg(windows)]
            install_launchers(tx, &root, dest, prior.as_ref())?;
            tx.config(path, updated.as_bytes())?;
        }
        Ok(destination)
    })?;
    let action = if changed == 0 {
        "unchanged"
    } else if first {
        "installed"
    } else if prior.as_ref().is_some_and(|p| p.sha256 == sha) {
        "repaired"
    } else {
        "updated"
    };
    println!("securecrt-mcp {version} initialized at {}", root.display());
    println!("setup={action} changed_files={changed}");
    if let Some(path) = destination {
        println!("installed_binary={}", path.display())
    }
    if let Some((path, _, _)) = codex {
        println!("codex_config={}", path.display())
    }
    println!("bridge_script={}", config::bridge_script_path()?.display());
    println!(
        "Policy/token preserved unless --force was used. Backups may contain secrets. Keep them private."
    );
    println!(
        "Reload the MCP client and the matching native entry when idle. Running sessions were not stopped."
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(windows)]
    #[test]
    fn locked_windows_image_installs_exact_build_without_stopping_the_old_client() {
        use std::os::windows::fs::OpenOptionsExt;
        let directory = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        fs::create_dir(&directory).unwrap();
        let original = directory.join("securecrt-mcp.exe");
        fs::write(&original, b"old pinned image").unwrap();
        let lock = fs::OpenOptions::new()
            .read(true)
            .share_mode(1)
            .open(&original)
            .unwrap();
        let updated = Transaction::run(|tx| {
            install_binary(tx, &directory, "securecrt-mcp.exe", b"new image")
        })
        .unwrap()
        .0;
        assert_ne!(updated, original);
        assert_eq!(fs::read(&original).unwrap(), b"old pinned image");
        assert_eq!(fs::read(&updated).unwrap(), b"new image");
        assert_eq!(
            Transaction::run(|tx| install_binary(
                tx,
                &directory,
                "securecrt-mcp.exe",
                b"new image"
            ))
            .unwrap()
            .0,
            updated
        );
        drop(lock);
        fs::remove_dir_all(directory).unwrap();
    }
    #[cfg(windows)]
    #[test]
    fn stop_launchers_follow_locked_build_and_preserve_custom_edits() {
        let root = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        fs::create_dir(&root).unwrap();
        let old = root.join("bin").join(binary_name());
        let current = Installed {
            version: "0.6.0".into(),
            sha256: digest::sha256_hex("new"),
            side_by_side: true,
        };
        let exe = current.path(&root).unwrap();
        let crt = root.join("stop-securecrt.cmd");
        let xsh = root.join("stop-xshell.cmd");
        let legacy = stop_launcher("securecrt", &root.to_string_lossy(), &old.to_string_lossy());
        fs::write(&crt, &legacy).unwrap();
        fs::write(&xsh, b"operator custom stop").unwrap();
        let changed = Transaction::run(|tx| install_launchers(tx, &root, &exe, None))
            .unwrap()
            .1;
        assert_eq!(changed, 6);
        let text = fs::read_to_string(&crt).unwrap();
        assert!(
            text.contains(&current.sha256)
                && text.contains("choice /c YN")
                && text.contains("--choose --confirmed-idle")
        );
        assert_eq!(fs::read_to_string(&xsh).unwrap(), "operator custom stop");
        assert_eq!(
            Transaction::run(|tx| install_launchers(tx, &root, &exe, Some(&current)))
                .unwrap()
                .1,
            0
        );
        let failed = Transaction::run(|tx| -> Result<()> {
            install_launchers(tx, &root, &old, Some(&current))?;
            anyhow::bail!("late failure")
        });
        assert!(failed.is_err());
        assert_eq!(fs::read_to_string(&crt).unwrap(), text);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn config_preserves_comments_and_operator_approval() {
        let app_root = std::env::temp_dir().join("securecrt-mcp-install-test-root");
        let expected_root = app_root.to_string_lossy().into_owned();
        let old = "# keep comment\nmodel = \"existing\"\n[mcp_servers.other]\ncommand = \"unchanged\"\n[mcp_servers.securecrt]\ncommand = \"old\"\nargs = [\"old\"]\ndefault_tools_approval_mode = \"prompt\"\nenabled_tools = [\"connector_list\"]\n";
        let new =
            configure_codex(old, Path::new("/test/private/securecrt-mcp"), &app_root).unwrap();
        assert!(new.contains("# keep comment"));
        let parsed: toml::Value = toml::from_str(&new).unwrap();
        assert_eq!(parsed["model"].as_str(), Some("existing"));
        assert_eq!(
            parsed["mcp_servers"]["securecrt"]["env"]["SECURECRT_MCP_HOME"].as_str(),
            Some(expected_root.as_str())
        );
        assert_eq!(
            parsed["mcp_servers"]["other"]["command"].as_str(),
            Some("unchanged")
        );
        assert_eq!(
            parsed["mcp_servers"]["securecrt"]["default_tools_approval_mode"].as_str(),
            Some("prompt")
        );
        assert_eq!(
            parsed["mcp_servers"]["securecrt"]["enabled_tools"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
        assert_eq!(
            configure_codex(&new, Path::new("/test/private/securecrt-mcp"), &app_root).unwrap(),
            new
        );
    }

    #[test]
    fn env_keys_and_comments_are_preserved_and_invalid_env_is_rejected() {
        let app_root = std::env::temp_dir().join("securecrt-mcp-env-test-root");
        let expected_root = app_root.to_string_lossy().into_owned();
        let old = "[mcp_servers.securecrt]\n# keep env comment\n[mcp_servers.securecrt.env]\nOTHER = \"preserve\"\n";
        let new = configure_codex(old, Path::new("/bin/securecrt-mcp"), &app_root).unwrap();
        assert!(new.contains("# keep env comment"));
        let parsed: toml::Value = toml::from_str(&new).unwrap();
        assert_eq!(
            parsed["mcp_servers"]["securecrt"]["env"]["OTHER"].as_str(),
            Some("preserve")
        );
        assert_eq!(
            parsed["mcp_servers"]["securecrt"]["env"]["SECURECRT_MCP_HOME"].as_str(),
            Some(expected_root.as_str())
        );

        let invalid = "[mcp_servers.securecrt]\nenv = \"not-a-table\"\ncommand = \"keep\"\n";
        assert!(configure_codex(invalid, Path::new("/bin"), &app_root).is_err());
        let parsed: toml::Value = toml::from_str(invalid).unwrap();
        assert_eq!(
            parsed["mcp_servers"]["securecrt"]["command"].as_str(),
            Some("keep")
        );
    }
    #[test]
    fn new_config_is_additive_and_invalid_toml_is_rejected() {
        let app_root = std::env::temp_dir().join("securecrt-mcp-new-config-test-root");
        let output = configure_codex(
            "",
            Path::new("/binary with spaces/securecrt-mcp"),
            &app_root,
        )
        .unwrap();
        let parsed: toml::Value = toml::from_str(&output).unwrap();
        assert_eq!(
            parsed["mcp_servers"]["securecrt"]["args"][0].as_str(),
            Some("serve")
        );
        assert!(configure_codex("this is not TOML", Path::new("/binary"), &app_root).is_err());
    }
}
