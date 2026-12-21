//! One-shot, explicit release checks. No background process or automatic restart.
use super::{VERSION, powershell};
use crate::{
    config, digest,
    installation::{self, transaction, version_tuple},
    local_cli,
};
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use serde_json::json;
use std::{
    fs,
    path::{Path, PathBuf},
    time::Duration,
};

const RELEASE: &str = include_str!("release.ps1");

#[derive(Deserialize)]
struct Release {
    tag: String,
    asset: String,
    sha256: String,
    program: Option<String>,
}

impl Release {
    fn version(&self) -> Result<&str> {
        let version = self.tag.strip_prefix('v').context("invalid release tag")?;
        ensure!(
            version.bytes().all(|b| b.is_ascii_digit() || b == b'.'),
            "expected a stable release"
        );
        version_tuple(version)?;
        ensure!(
            self.asset == format!("securecrt-mcp-{version}-x86_64-pc-windows-msvc.zip")
                && self.sha256.len() == 64
                && self.sha256.bytes().all(|b| b.is_ascii_hexdigit()),
            "invalid release identity"
        );
        Ok(version)
    }

    fn validate_program(&self, download: &Self, bytes: &[u8]) -> Result<()> {
        ensure!(
            download.version()? == self.version()? && download.sha256 == self.sha256,
            "release changed during verification"
        );
        ensure!(
            download.program.as_deref() == Some(digest::sha256_hex(bytes).as_str()),
            "verified program changed"
        );
        let offset = bytes.get(60..64).context("invalid executable header")?;
        let offset = u32::from_le_bytes(offset.try_into()?) as usize;
        ensure!(
            bytes.starts_with(b"MZ")
                && bytes
                    .get(offset..)
                    .is_some_and(|s| s.starts_with(b"PE\0\0\x64\x86")),
            "expected x64 Windows program"
        );
        Ok(())
    }
}

struct Stage(PathBuf);
impl Drop for Stage {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
        if let Some(dir) = self.0.parent() {
            let _ = fs::remove_dir(dir);
        }
    }
}

async fn metadata(tag: &str, destination: Option<&Path>) -> Result<Release> {
    let output = powershell(
        RELEASE,
        &[
            ("MCP_EXPECT_TAG", tag.as_ref()),
            (
                "MCP_DOWNLOAD_FILE",
                destination.map(Path::as_os_str).unwrap_or_default(),
            ),
        ],
        120,
    )
    .await?;
    Ok(serde_json::from_slice(&output)?)
}

pub async fn run(apply: bool, verify_only: bool) -> Result<()> {
    let root = config::app_dir()?;
    let installed = installation::installed(&root)?;
    let release = metadata("", None).await?;
    let latest = release.version()?;
    let current = installed.as_ref().map(|r| r.version.as_str());
    let newer =
        current.map(version_tuple).transpose()?.unwrap_or([0, 0, 0]) < version_tuple(latest)?;
    let repair = current == Some(latest)
        && latest == VERSION
        && ["securecrt", "xshell"]
            .iter()
            .any(|backend| super::verify_entry(backend).is_err());
    let mut result = json!({"package":VERSION,"installed":current,"latest":latest,"repair_required":repair,
        "asset":release.asset,"archive_sha256":release.sha256,"available":newer && version_tuple(latest)? >= version_tuple(VERSION)?,
        "applied":false,"runtime_restarted":false});
    if verify_only || (apply && (newer || repair)) {
        if apply {
            ensure!(
                version_tuple(latest)? >= version_tuple(VERSION)?,
                "refusing a release older than this installer"
            );
            ensure!(
                installed.is_some()
                    || root.join("bin").join(installation::binary_name()).is_file()
                    || !config::config_path()?.try_exists()?,
                "an init-only installation exists. Use a verified package and init to preserve client registration"
            );
        }
        transaction::ensure_directory(&root)?;
        let dir = root.join(format!(".download-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&dir)?;
        let stage = Stage(dir.join(installation::binary_name()));
        let download = metadata(&release.tag, Some(&stage.0)).await?;
        let bytes = fs::read(&stage.0)?;
        release.validate_program(&download, &bytes)?;
        result["verified_program_sha256"] = json!(download.program);
        if apply {
            let mut probe = tokio::process::Command::new(&stage.0);
            let check = tokio::time::timeout(
                Duration::from_secs(10),
                probe
                    .current_dir(&dir)
                    .kill_on_drop(true)
                    .arg("--version")
                    .output(),
            )
            .await??;
            ensure!(
                check.status.success()
                    && String::from_utf8(check.stdout)?.trim() == format!("securecrt-mcp {latest}"),
                "archive and program versions disagree"
            );
            let mut command = std::process::Command::new(&stage.0);
            // Keep the updater's stdout a single machine-readable report.
            // Preserve installer diagnostics on stderr, including rollback errors.
            let setup = command
                .current_dir(&dir)
                .arg("install")
                .stderr(std::process::Stdio::inherit())
                .output()?;
            std::io::Write::write_all(&mut std::io::stderr(), &setup.stdout)?;
            ensure!(
                setup.status.success(),
                "new installer did not complete. Inspect setup and existing runtime"
            );
            let receipt =
                installation::installed(&root)?.context("missing updated build receipt")?;
            ensure!(
                receipt.version == latest
                    && receipt.sha256 == digest::sha256_hex(&bytes)
                    && digest::sha256_hex(fs::read(receipt.path(&root)?)?) == receipt.sha256,
                "installed program identity requires inspection"
            );
            result["installed"] = json!(receipt.version);
            result["applied"] = json!(true);
            result["repair_required"] = json!(false);
            result["available"] = json!(false);
        }
    }
    local_cli::emit(&result)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_changed_assets_versions_or_architecture() {
        let mut bytes = vec![0u8; 256];
        bytes[..2].copy_from_slice(b"MZ");
        bytes[60] = 80;
        bytes[80..86].copy_from_slice(b"PE\0\0\x64\x86");
        let make = || Release {
            tag: "v1.2.3".into(),
            asset: "securecrt-mcp-1.2.3-x86_64-pc-windows-msvc.zip".into(),
            sha256: "b".repeat(64),
            program: Some(digest::sha256_hex(&bytes)),
        };
        let expected = make();
        expected.validate_program(&make(), &bytes).unwrap();
        let mut other = make();
        other.sha256 = "c".repeat(64);
        assert!(expected.validate_program(&other, &bytes).is_err());
        let mut other = make();
        other.tag = "v1.2.3-rc.1".into();
        assert!(other.version().is_err());
        let mut other = make();
        bytes[85] = 0;
        assert!(expected.validate_program(&other, &bytes).is_err());
        other.program = Some(digest::sha256_hex(&bytes));
        assert!(expected.validate_program(&other, &bytes).is_err());
    }
}
