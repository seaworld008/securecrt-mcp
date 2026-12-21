//! Per-application serialization and reversible same-directory replacement.
use crate::{digest, reject_symlink};
use anyhow::{Context, Result, bail, ensure};
use std::{
    fs::{self, File, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use uuid::Uuid;

pub(crate) fn ensure_directory(path: &Path) -> Result<()> {
    reject_symlink(path)?;
    fs::create_dir_all(path)?;
    reject_symlink(path)?;
    ensure!(path.is_dir(), "not a directory: {}", path.display());
    Ok(())
}

pub(crate) fn lock(root: &Path, name: &str) -> Result<File> {
    ensure_directory(root)?;
    let path = root.join(name);
    reject_symlink(&path)?;
    let mut options = OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let f = options.open(&path).context("open lifecycle lock")?;
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        match fs2::FileExt::try_lock_exclusive(&f) {
            Ok(()) => return Ok(f),
            Err(e) if e.raw_os_error() == fs2::lock_contended_error().raw_os_error() => {
                ensure!(
                    Instant::now() < deadline,
                    "another setup or start is still running"
                );
                std::thread::sleep(Duration::from_millis(45));
            }
            Err(e) => return Err(e).context("acquire lifecycle lock"),
        }
    }
}

pub(crate) fn read_optional(path: &Path) -> Result<Option<Vec<u8>>> {
    reject_symlink(path)?;
    match fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e).with_context(|| format!("read {}", path.display())),
    }
}

fn replace(path: &Path, bytes: &[u8], executable: bool) -> Result<()> {
    reject_symlink(path)?;
    let temporary = path.with_extension(format!("{}.tmp", Uuid::new_v4()));
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(if executable { 0o700 } else { 0o600 });
    }
    #[cfg(not(unix))]
    let _ = executable;
    let mut file = options.open(&temporary)?;
    let result = (|| -> Result<()> {
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temporary, path)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result.with_context(|| format!("publish {}", path.display()))
}

struct Change {
    path: PathBuf,
    old: Option<Vec<u8>>,
    installed: Option<String>,
    executable: bool,
}

#[derive(Default)]
pub(crate) struct Transaction {
    changes: Vec<Change>,
}

impl Transaction {
    pub fn run<T>(operation: impl FnOnce(&mut Self) -> Result<T>) -> Result<(T, usize)> {
        let mut tx = Self::default();
        match operation(&mut tx) {
            Ok(value) => Ok((value, tx.changes.len())),
            Err(e) => {
                let mut errors = Vec::new();
                for change in tx.changes.into_iter().rev() {
                    if let Err(rollback) = change.undo() {
                        errors.push(format!("{rollback:#}"));
                    }
                }
                if !errors.is_empty() {
                    bail!("{e:#}. Rollback requires inspection: {}", errors.join(", "));
                }
                Err(e.context("setup failed, previous managed files preserved"))
            }
        }
    }

    pub fn put(&mut self, path: &Path, bytes: &[u8], executable: bool) -> Result<()> {
        let old = read_optional(path)?;
        if old.as_deref() == Some(bytes) {
            #[cfg(unix)]
            if executable {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
            }
            return Ok(());
        }
        // Do not remove or rename an existing path until its replacement is complete.
        replace(path, bytes, executable)?;
        self.changes.push(Change {
            path: path.to_owned(),
            old,
            installed: Some(digest::sha256_hex(bytes)),
            executable,
        });
        Ok(())
    }

    /// Only retire byte-identical vendor entries in managed directories.
    /// Never follow a link or infer ownership from the filename alone.
    pub fn retire(&mut self, dir: &Path, name: &str) -> Result<()> {
        let path = dir.join(name);
        let Some(bytes) = read_optional(&path)? else {
            return Ok(());
        };
        let known: std::collections::HashMap<String, Vec<String>> =
            serde_json::from_str(include_str!("../../support/retired-script-hashes.json"))?;
        if !known
            .get(name)
            .is_some_and(|values| values.contains(&digest::sha256_hex(&bytes)))
        {
            eprintln!("Unrecognized legacy file preserved: {}", path.display());
            return Ok(());
        }
        ensure!(
            read_optional(&path)?.as_deref() == Some(&bytes),
            "legacy entry changed during setup"
        );
        fs::remove_file(&path)?;
        self.changes.push(Change {
            path,
            old: Some(bytes),
            installed: None,
            executable: false,
        });
        Ok(())
    }

    pub fn config(&mut self, path: &Path, bytes: &[u8]) -> Result<()> {
        if let Some(previous) = read_optional(path)? {
            if previous == bytes {
                return Ok(());
            }
            let backup = path.with_extension(format!("{}.bak", Uuid::new_v4()));
            self.put(&backup, &previous, false)?;
            println!("backup={}", backup.display());
        }
        self.put(path, bytes, false)
    }
}

impl Change {
    fn undo(self) -> Result<()> {
        // A user or another application may have edited the file since setup.
        let contents = read_optional(&self.path)?;
        ensure!(
            contents.map(digest::sha256_hex) == self.installed,
            "file changed during setup, refusing to overwrite {}",
            self.path.display()
        );
        match self.old {
            Some(bytes) => replace(&self.path, &bytes, self.executable),
            None => fs::remove_file(&self.path)
                .with_context(|| format!("rollback {}", self.path.display())),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rollback_only_reverts_this_transaction() {
        let dir = std::env::temp_dir().join(Uuid::new_v4().to_string());
        ensure_directory(&dir).unwrap();
        let a = dir.join("existing");
        let b = dir.join("created");
        let c = dir.join("user-edited");
        fs::write(&a, b"original").unwrap();
        let result = Transaction::run(|tx| {
            tx.put(&a, b"new", false)?;
            tx.put(&b, b"new", false)?;
            tx.put(&c, b"managed", false)?;
            fs::write(&c, b"manual edit")?;
            tx.put(&dir, b"invalid destination", false)
        });
        assert!(
            result
                .unwrap_err()
                .to_string()
                .contains("requires inspection")
        );
        assert_eq!(fs::read(a).unwrap(), b"original");
        assert!(!b.exists());
        assert_eq!(fs::read(c).unwrap(), b"manual edit");
        fs::remove_dir_all(dir).unwrap();
    }
}
