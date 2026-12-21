//! Windows script bootstrap. No Python installation, PATH changes or COM registration.
use crate::installation::{
    self,
    transaction::{self, Transaction},
};
use crate::{WINDOWS_BRIDGE_SCRIPT, config, digest, reject_symlink};
use anyhow::{Result, ensure};
use serde_json::{Value, json};
#[cfg(windows)]
use std::process::Command;
use std::{fs, path::Path};

#[cfg(windows)]
fn payload(binary: &[u8], hash: &str, managed: Option<&Path>) -> Result<String> {
    use base64::{Engine, engine::general_purpose::STANDARD};
    use std::fmt::Write;
    let mut common = format!(
        "var MCP_BINARY_SHA256 = \"{hash}\";\nvar MCP_BINARY_SIZE = {};\nvar MCP_NATIVE_SOURCE = {};\n",
        binary.len(),
        serde_json::to_string(WINDOWS_BRIDGE_SCRIPT)?
    );
    if let Some(relative) = managed {
        writeln!(
            common,
            "var MCP_PROGRAM = {};",
            serde_json::to_string(relative)?
        )?;
    } else {
        // Init-only installations and on-demand exports remain self-contained.
        common.push_str("var MCP_BINARY_BASE64 = [\n");
        let encoded = STANDARD.encode(binary);
        for (index, chunk) in encoded.as_bytes().chunks(8192).enumerate() {
            if index > 0 {
                common.push_str(",\n")
            }
            common.push('"');
            common.push_str(std::str::from_utf8(chunk)?);
            common.push('"');
        }
        common.push_str("\n];\n");
    }
    common.push_str(include_str!("../bridge/portable_launcher.js"));
    ensure!(
        common.is_ascii(),
        "Windows JScript requires ASCII-safe source"
    );
    Ok(common)
}

#[cfg(windows)]
fn entry(backend: &str, preamble: &str, common: &str) -> String {
    let header = if backend == "securecrt" {
        "# $language = \"JScript\"\n# $interface = \"1.0\"\n"
    } else {
        ""
    };
    format!("{header}var MCP_BACKEND = \"{backend}\";\n{preamble}{common}")
}

/// Only the explicitly requested portable pair embeds two copies of the EXE.
/// Publish a complete new directory. An existing pair is reusable only when
/// both files match. Never edit a user-owned script or touch the app home.
#[cfg(windows)]
pub fn export(root: &Path) -> Result<()> {
    use std::{io::Write, path::Component};
    ensure!(
        root.is_absolute()
            && root.to_string_lossy().as_bytes().get(1) == Some(&b':')
            && root
                .components()
                .all(|c| !matches!(c, Component::ParentDir)),
        "choose an absolute local directory without parent references"
    );
    for part in root.ancestors() {
        reject_symlink(part)?;
    }
    ensure!(
        root.is_dir(),
        "portable export requires an existing parent directory"
    );
    let exe = fs::read(std::env::current_exe()?)?;
    let common = payload(&exe, &digest::sha256_hex(&exe), None)?;
    let dir = root.join("portable");
    let preamble = "// Self-contained Windows package; select this file inside the terminal.\n";
    let targets = ["securecrt", "xshell"];
    let matches = || -> Result<()> {
        reject_symlink(&dir)?;
        for name in targets {
            let path = dir.join(format!("mcp-{name}.js"));
            ensure!(
                digest::file_sha256(&path)? == digest::sha256_hex(entry(name, preamble, &common)),
                "existing portable scripts differ. Choose a new directory"
            );
        }
        Ok(())
    };
    if dir.try_exists()? {
        matches()?;
    } else {
        let stage = root.join(format!(".portable-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&stage)?;
        let result = (|| -> Result<()> {
            for name in targets {
                let mut file = fs::File::create_new(stage.join(format!("mcp-{name}.js")))?;
                file.write_all(entry(name, preamble, &common).as_bytes())?;
                file.sync_all()?;
            }
            // On Windows renaming a directory over another directory fails.
            // A concurrent export might have completed first.
            fs::rename(&stage, &dir)?;
            Ok(())
        })();
        if let Err(error) = result {
            for name in targets {
                let _ = fs::remove_file(stage.join(format!("mcp-{name}.js")));
            }
            let _ = fs::remove_dir(&stage);
            if !dir.try_exists()? {
                return Err(error);
            }
            matches()?;
        }
    }
    println!("portable={}", dir.display());
    Ok(())
}

#[cfg(windows)]
pub fn install_scripts(
    tx: &mut Transaction,
    binary: &[u8],
    hash: &str,
    managed: Option<&Path>,
) -> Result<()> {
    use std::fmt::Write;
    let root = config::app_dir()?;
    ensure!(
        root.to_string_lossy().as_bytes().get(1) == Some(&b':')
            && !root.to_string_lossy().contains('%'),
        "Windows script launch requires a local absolute home without percent expansion"
    );
    let old_entries = transaction::read_optional(&root.join("entries.json"))?
        .and_then(|data| serde_json::from_slice::<Value>(&data).ok());
    let mut secure_dirs = vec![root.clone()];
    if let Some(other) = config::script_override("SECURECRT_MCP_SECURECRT_SCRIPTS")? {
        if other != root {
            secure_dirs.push(other)
        }
    }
    // Classic JScript reads these scripts in the system code page.
    let mut home = String::new();
    for u in root.to_string_lossy().encode_utf16() {
        write!(home, "\\u{u:04x}")?
    }
    let preamble = format!("var MCP_INSTALLED_HOME = \"{home}\";\n");
    let common = payload(
        binary,
        hash,
        managed.map(|exe| exe.strip_prefix(&root)).transpose()?,
    )?;
    let mut manifest = json!({"version":env!("CARGO_PKG_VERSION"),"binary_sha256":hash});
    for (backend, dirs) in [
        ("securecrt", secure_dirs),
        ("xshell", config::xshell_script_dirs()?),
    ] {
        let script = entry(backend, &preamble, &common);
        manifest[backend] = json!(digest::sha256_hex(script.as_bytes()));
        for folder in dirs {
            transaction::ensure_directory(&folder)?;
            let path = folder.join(format!("mcp-{backend}.js"));
            if !folder.starts_with(&root) {
                if let Some(existing) = transaction::read_optional(&path)? {
                    let known = old_entries.as_ref().and_then(|v| v[backend].as_str());
                    ensure!(
                        existing == script.as_bytes()
                            || known == Some(digest::sha256_hex(&existing).as_str()),
                        "custom script at {} is unrecognized. It was preserved",
                        path.display()
                    );
                }
            }
            tx.put(&path, script.as_bytes(), false)?;
            tx.retire(&folder, &format!("securecrt-mcp-{backend}.js"))?;
            println!("native_{backend}_script={}", path.display());
        }
    }
    tx.put(
        &root.join("entries.json"),
        &serde_json::to_vec_pretty(&manifest)?,
        false,
    )
}

pub fn transport_path(secret: &config::BridgeSecret) -> Result<std::path::PathBuf> {
    secret
        .ipc_dir
        .as_ref()
        .map(std::path::PathBuf::from)
        .map(Ok)
        .unwrap_or_else(config::xshell_ipc_dir_path)
}

fn host_runtime() -> Value {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // Read the exact parent terminal process, rather than guessing from PATH.
        let script = format!(
            "$p=Get-CimInstance Win32_Process -Filter 'ProcessId={}'; $h=Get-CimInstance Win32_Process -Filter ('ProcessId='+$p.ParentProcessId); $v=(Get-Item -LiteralPath $h.ExecutablePath).VersionInfo; $f=[IO.File]::OpenRead($h.ExecutablePath); try {{ $b=New-Object IO.BinaryReader($f); $f.Position=60; $pe=$b.ReadInt32(); $f.Position=$pe+4; $machine=$b.ReadUInt16() }} finally {{ $f.Dispose() }}; @{{terminal_version=($v.ProductVersion -replace ',\\s*','.');host_pid=$h.ProcessId;host_birth=$h.CreationDate.ToUniversalTime().Ticks.ToString();os_version=[Environment]::OSVersion.Version.ToString();architecture=switch($machine){{34404{{'x64'}} 332{{'x86'}} 43620{{'arm64'}} default{{'unknown'}}}}}} | ConvertTo-Json -Compress",
            std::process::id()
        );
        let program = std::env::var_os("WINDIR")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| "C:\\Windows".into())
            .join("System32/WindowsPowerShell/v1.0/powershell.exe");
        if let Ok(output) = Command::new(&program)
            .env("PSModulePath", program.with_file_name("Modules"))
            .creation_flags(0x08000000)
            .args(["-NoProfile", "-NonInteractive", "-Command", &script])
            .output()
        {
            if output.status.success() {
                if let Ok(value) = serde_json::from_slice(&output.stdout) {
                    return value;
                }
            }
        }
    }
    json!({"terminal_version":"unknown","architecture":std::env::consts::ARCH,"os_version":"unknown"})
}

pub fn initialize_portable(backend: &str, manifest: &Path, expected_hash: &str) -> Result<()> {
    ensure!(
        matches!(backend, "securecrt" | "xshell"),
        "invalid terminal backend"
    );
    let executable = std::env::current_exe()?;
    ensure!(
        digest::sha256_hex(fs::read(&executable)?) == expected_hash,
        "portable executable checksum mismatch"
    );
    let root = config::app_dir()?;
    ensure!(
        manifest.is_absolute() && manifest.parent() == Some(root.as_path()),
        "manifest must be directly inside the private application directory"
    );
    let name = manifest.file_name().and_then(|s| s.to_str()).unwrap_or("");
    ensure!(
        regex::Regex::new(r"^native-start-[0-9]{1,16}-[0-9]{1,8}\.json$")?.is_match(name),
        "invalid portable startup manifest name"
    );
    let _guard = transaction::lock(&root, "setup.lock")?;
    reject_symlink(manifest)?;
    ensure!(!manifest.try_exists()?, "startup manifest already exists");
    if let Some(receipt) = installation::installed(&root)? {
        ensure!(
            receipt.sha256 == expected_hash,
            "installed MCP differs from the selected entry. Load the matching installed script"
        );
    }
    Transaction::run(|tx| {
        installation::setup_configuration(tx, &root, false, true)?;
        let secret = if backend == "securecrt" {
            config::load_bridge_secret()?
        } else {
            config::load_xshell_bridge_secret()?
        };
        let ipc = transport_path(&secret)?;
        ensure!(ipc.is_absolute(), "native IPC must be absolute");
        transaction::ensure_directory(&ipc)?;
        let value = json!({"backend":backend,"bridge_version":env!("CARGO_PKG_VERSION"),
            "protocol_version":2,"bridge_instance":uuid::Uuid::new_v4().to_string(),
            "token":secret.token,"ipc_dir":ipc,"adapter_sha256":digest::sha256_hex(WINDOWS_BRIDGE_SCRIPT),
            "runtime":host_runtime(),"binary":executable});
        tx.put(manifest, &serde_json::to_vec(&value)?, false)
    })?;
    Ok(())
}
