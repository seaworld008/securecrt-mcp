//! A single audited OpenSSH exec, never raw input or a chain of partial writes.
//! The fixed POSIX worker accepts data only. It never interprets file contents.
//! No caller-provided local filesystem path is opened.
use super::*;
use crate::fault;
use base64::engine::general_purpose::STANDARD;

#[cfg(test)]
mod tests;

const PAGE: usize = 16_384;
pub(crate) const UPLOAD_LIMIT: usize = 1_048_576;
// A verified download must fit the 1 MiB SSH output cache *after* base64
// framing. Larger files are rejected before any content is returned.
pub(crate) const DOWNLOAD_LIMIT: usize = 524_288;
const DATA_END: &str = "MCP_TRANSFER_END";

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Upload {
    pub session_id: String,
    pub operation_id: String,
    /// Must equal the alias used to open this OpenSSH exec session.
    pub expected_destination: String,
    /// Absolute POSIX path in an existing, operator-owned 0700 .securecrt-mcp-transfer directory.
    pub remote_path: String,
    /// Non-secret UTF-8 text, 1..1048576 bytes. Up to 32768 bytes per policy-checked line.
    pub content: String,
    /// False uses atomic no-clobber. True permits replacement of a private regular file.
    pub overwrite: bool,
    pub confirmed_transfer: bool,
    pub timeout_ms: Option<u64>,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Download {
    pub session_id: String,
    pub operation_id: String,
    pub expected_destination: String,
    /// An explicit 0600, single-link UTF-8 file in the private transfer directory.
    pub remote_path: String,
    /// Optional pinned lowercase SHA-256 in addition to transport integrity checks.
    pub expected_sha256: Option<String>,
    /// Explicit limit, 1..524288 bytes. Use connector_read to fetch later verified pages.
    pub max_bytes: usize,
    pub confirmed_transfer: bool,
    pub timeout_ms: Option<u64>,
}

pub(super) struct Plan {
    upload: bool,
    digest: Option<String>,
    limit: usize,
    stage: Option<String>,
    input: Option<String>,
}

fn check_path(path: &str) -> Result<()> {
    let segments: Vec<_> = path.split('/').collect();
    ensure!(
        path.len() <= 1024
            && path.starts_with('/')
            && (3..=34).contains(&segments.len())
            && segments[segments.len() - 2] == ".securecrt-mcp-transfer"
            && segments[1..segments.len() - 2]
                .iter()
                .all(|s| !s.starts_with('.'))
            && segments[1..].iter().all(|s| !s.is_empty()
                && s.len() <= 240
                && !matches!(*s, "." | "..")
                && !s.chars().any(|c| c.is_control() || c == '\\' || c == ':')),
        "unsafe_path: choose an explicit POSIX file under a private .securecrt-mcp-transfer directory"
    );
    let name = segments.last().unwrap().to_ascii_lowercase();
    ensure!(
        !name.starts_with('.')
            && name.trim() == name
            && name.rsplit_once('.').is_some_and(|(_, ext)| matches!(
                ext,
                "txt" | "log" | "json" | "csv" | "md" | "sql" | "sh" | "py"
            ))
            && ![
                "credential",
                "password",
                "secret",
                "private",
                "history",
                "id_rsa",
                "id_ed25519",
                "id_ecdsa",
                "authorized_keys",
                "known_hosts",
                "apikey",
                "api_key",
                "passwd",
                "token"
            ]
            .iter()
            .any(|s| name.contains(s)),
        "unsafe_path: only named non-secret text artifacts are accepted"
    );
    Ok(())
}

use crate::script::{self, Interpreter, quote, sensitive_text};

fn check_text(
    path: &str,
    content: &str,
    policy: &crate::policy::PolicyEngine,
    op: &str,
) -> Result<()> {
    let source = content
        .strip_prefix('\u{feff}')
        .unwrap_or(content)
        .replace("\r\n", "\n");
    ensure!(
        !source.chars().any(|c| c.is_control() && c != '\n')
            && !source.contains("\\\n")
            && !sensitive_text(&source),
        "policy_rejected: controls, credentials and split shell commands are prohibited"
    );
    for line in source.lines() {
        fault::check(
            "source_line",
            line.len() as u64,
            0,
            32768,
            "bytes",
            Some(op),
        )?;
    }
    policy.check_document(&source)?;
    let interpreter = match path
        .rsplit('.')
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase()
        .as_str()
    {
        "sh" => Interpreter::Sh,
        "py" => Interpreter::Python3,
        _ => return Ok(()),
    };
    // An executable extension is admitted only under the same finite
    // grammar as inline scripts. The transfer never invokes the artifact.
    script::compile(&source, interpreter, policy)?;
    Ok(())
}

// Invoke a fixed program with separate, bounded arguments. No user-controlled
// string is part of the Python program. Refuse unsupported descriptor semantics.
// POSIX same-user interference and crashes after publication remain possible.
const WORKER: &str = r#"import os, sys, stat, hashlib, base64, json, errno
mode, path64, limit, expected, stage = sys.argv[1:]
limit = int(limit)
def require(ok, code):
    if not ok:
        raise SystemExit(code)
def digest(data):
    return hashlib.sha256(data).hexdigest()
def private(st):
    require(stat.S_ISREG(st.st_mode) and st.st_nlink == 1, 41)
    require(st.st_uid == os.geteuid() and stat.S_IMODE(st.st_mode) == 0o600, 42)
def same(a,b):
    private(a)
    private(b)
    require(os.path.samestat(a,b) and a.st_size == b.st_size and a.st_mtime_ns == b.st_mtime_ns and a.st_ctime_ns == b.st_ctime_ns, 44)
def read_checked(name):
    original = os.stat(name, dir_fd=d, follow_symlinks=False)
    private(original)
    fd = os.open(name, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK, dir_fd=d)
    with os.fdopen(fd, 'rb') as f:
        st = os.fstat(fd)
        same(original, st)
        require(st.st_size <= limit, 43)
        data = f.read(limit+1)
        after = os.fstat(fd)
        require(len(data) == st.st_size, 44)
        same(st, after)
        same(after, os.stat(name, dir_fd=d, follow_symlinks=False))
        return data, after
try:
    require(os.name == 'posix' and hasattr(os,'O_NOFOLLOW') and hasattr(os,'O_DIRECTORY'), 45)
    parts = base64.b64decode(path64, validate=True).decode('utf8').split('/')
    require(parts[0] == '' and parts[-2] == '.securecrt-mcp-transfer' and all(p not in ('', '.', '..') for p in parts[1:]), 41)
    flags = os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW
    d = os.open('/', flags)
    for part in parts[1:-1]:
        child = os.open(part, flags, dir_fd=d)
        os.close(d)
        d = child
        st = os.fstat(d)
        require(st.st_uid in (0, os.geteuid()) and (not st.st_mode & 0o022 or st.st_mode & stat.S_ISVTX), 42)
    require(st.st_uid == os.geteuid() and stat.S_IMODE(st.st_mode) == 0o700, 42)
    name = parts[-1]
    if mode != 'read':
        payload = sys.stdin.buffer.read(1400000).replace(b'\n',b'')
        data = base64.b64decode(payload, validate=True)
        require(0 < len(data) == limit and digest(data) == expected, 44)
        try:
            current = os.stat(name, dir_fd=d, follow_symlinks=False)
        except FileNotFoundError:
            current = None
        if current is not None:
            private(current)
            require(mode == 'replace', 46)
        fd = os.open(stage, os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW, 0o600, dir_fd=d)
        created = os.fstat(fd)
        clean = True
        try:
            with os.fdopen(fd, 'wb') as f:
                os.fchmod(fd, 0o600)
                require(f.write(data) == len(data), 47)
                f.flush()
                os.fsync(fd)
            saved, checked = read_checked(stage)
            require(os.path.samestat(created, checked) and saved == data, 44)
            same(checked, os.stat(stage, dir_fd=d, follow_symlinks=False))
            if current is None:
                os.link(stage, name, src_dir_fd=d, dst_dir_fd=d, follow_symlinks=False)
            else:
                same(current, os.stat(name, dir_fd=d, follow_symlinks=False))
                os.replace(stage, name, src_dir_fd=d, dst_dir_fd=d)
                clean = False
        finally:
            if clean:
                require(os.path.samestat(created, os.stat(stage, dir_fd=d, follow_symlinks=False)),44)
                os.unlink(stage, dir_fd=d)
        os.fsync(d)
    data, final = read_checked(name)
    require(mode == 'read' or os.path.samestat(created,final), 44)
    require(expected == '-' or digest(data) == expected, 44)
    data.decode('utf8')
    print(json.dumps(dict(bytes=len(data), sha256=digest(data), data=base64.b64encode(data).decode('ascii') if mode=='read' else None)))
except FileExistsError:
    raise SystemExit(46)
except FileNotFoundError:
    raise SystemExit(48)
except PermissionError:
    raise SystemExit(42)
except (UnicodeError, ValueError):
    raise SystemExit(44)
except (NotImplementedError, AttributeError, TypeError):
    raise SystemExit(45)
except OSError as err:
    raise SystemExit(41 if err.errno in (errno.ELOOP, errno.ENOTDIR) else 47)
"#;

impl Plan {
    fn command(
        &mut self,
        path: &str,
        content: Option<&str>,
        overwrite: bool,
        id: &str,
    ) -> Result<String> {
        let mode = if !self.upload {
            "read"
        } else if overwrite {
            "replace"
        } else {
            "create"
        };
        let code = format!("exec({})", serde_json::to_string(WORKER)?);
        let path = STANDARD.encode(path);
        ensure!(
            self.upload == content.is_some(),
            "invalid transfer direction"
        );
        let digest = self.digest.as_deref().unwrap_or("-");
        let stage = format!(".mcp-{}.part", &sha256_hex(id)[..32]);
        let mut command = format!(
            "command python3 -I -S -c {} {mode} {path} {} {digest} {stage}",
            quote(&code),
            self.limit
        );
        if let Some(text) = content {
            // Only the fixed worker accepts data on stdin. Do not place
            // content in process arguments or create one command per chunk.
            self.stage = Some(stage);
            self.input = Some(STANDARD.encode(text));
            command.push_str(&format!(" <<'{DATA_END}'"));
        }
        validate_command(&command)?;
        Ok(command)
    }

    pub(super) fn frame(&self, header: &str) -> String {
        let Some(data) = &self.input else {
            return header.to_owned();
        };
        // Standard base64 cannot contain the underscore in the quoted
        // terminator. Input remains inside the original single SSH envelope.
        let mut wire = String::with_capacity(header.len() + data.len() + 512);
        wire.push_str(header);
        for chunk in data.as_bytes().chunks(4096) {
            wire.push('\n');
            wire.push_str(std::str::from_utf8(chunk).expect("base64 ASCII"));
        }
        wire.push('\n');
        wire.push_str(DATA_END);
        wire
    }

    pub(super) fn pending(&self) -> Value {
        json!({"direction":if self.upload {"upload"} else {"download"},"state":"pending","executed":false,
            "published":null,"staging_name":self.stage,"automatic_retry":false})
    }

    pub(super) fn finish(&self, outcome: &mut ExecOutcome) -> Value {
        let raw = std::mem::take(&mut outcome.output);
        let mut report = self.pending();
        let failure = if outcome.state != "completed" {
            "transfer_unknown"
        } else if outcome.exit_code != Some(0) {
            match outcome.exit_code {
                Some(41) => "unsafe_path",
                Some(42) => "permission_denied",
                Some(43) => "transfer_limit",
                Some(44) => "integrity_mismatch",
                Some(45 | 126 | 127) => "unsupported_capability",
                Some(46) => "path_conflict",
                Some(47) => "storage_failure",
                Some(48) => "file_not_found",
                _ => "transfer_unknown",
            }
        } else if let Some((bytes, digest, body)) = self.verify(&raw).filter(|_| !outcome.truncated)
        {
            if !self.upload
                && (body.contains(&0)
                    || sensitive_text(std::str::from_utf8(&body).unwrap_or_default()))
            {
                report["state"] = json!("failed");
                report["error_code"] = json!("policy_rejected");
                report["action"] = json!(
                    "Sensitive or non-text data withheld. Inspect the selected file privately."
                );
                return report;
            }
            outcome.output = body;
            report["state"] = json!("verified");
            report["bytes"] = json!(bytes);
            report["sha256"] = json!(digest);
            report["mode"] = json!("0600");
            report["published"] = json!(self.upload);
            return report;
        } else {
            "integrity_mismatch"
        };
        report["state"] = json!(if failure == "transfer_unknown" {
            "unknown"
        } else {
            "failed"
        });
        report["error_code"] = json!(failure);
        if !self.upload || outcome.sent == Some(false) || failure == "path_conflict" {
            report["published"] = json!(false);
        }
        report["action"] = json!(
            "Inspect the original operation and private destination. Check for an owned .mcp-*.part after interruption. Never replay or clean up automatically."
        );
        report
    }

    fn verify(&self, raw: &[u8]) -> Option<(usize, String, Vec<u8>)> {
        let response: Value = serde_json::from_slice(raw).ok()?;
        let bytes = usize::try_from(response["bytes"].as_u64()?).ok()?;
        let digest = response["sha256"].as_str()?.to_owned();
        if bytes > self.limit || self.digest.as_ref().is_some_and(|d| *d != digest) {
            return None;
        }
        let body = if self.upload {
            if !response["data"].is_null() || bytes != self.limit {
                return None;
            }
            Vec::new()
        } else {
            let body = STANDARD.decode(response["data"].as_str()?).ok()?;
            if body.len() != bytes
                || sha256_hex(&body) != digest
                || std::str::from_utf8(&body).is_err()
            {
                return None;
            }
            body
        };
        Some((bytes, digest, body))
    }
}

impl ConnectorManager {
    pub(crate) async fn upload(&self, p: Upload) -> Result<Value> {
        let limit = p.content.len();
        let plan = Plan {
            upload: true,
            digest: Some(sha256_hex(&p.content)),
            limit,
            stage: None,
            input: None,
        };
        let request = TransferRequest {
            session: p.session_id,
            op: p.operation_id,
            destination: p.expected_destination,
            path: p.remote_path,
            content: Some(p.content),
            overwrite: p.overwrite,
            confirmed: p.confirmed_transfer,
            timeout: p.timeout_ms,
        };
        self.transfer(request, plan).await
    }

    pub(crate) async fn download(&self, p: Download) -> Result<Value> {
        let plan = Plan {
            upload: false,
            digest: p.expected_sha256,
            limit: p.max_bytes,
            stage: None,
            input: None,
        };
        let request = TransferRequest {
            session: p.session_id,
            op: p.operation_id,
            destination: p.expected_destination,
            path: p.remote_path,
            content: None,
            overwrite: false,
            confirmed: p.confirmed_transfer,
            timeout: p.timeout_ms,
        };
        self.transfer(request, plan).await
    }

    async fn transfer(&self, p: TransferRequest, mut plan: Plan) -> Result<Value> {
        ensure!(
            p.confirmed && fault::identifier(&p.op),
            "explicit transfer confirmation and valid operation_id required"
        );
        self.require_destination(&p.session, Some(&p.destination))
            .await?;
        let timeout = p.timeout.unwrap_or(10000);
        fault::check("timeout_ms", timeout, 1000, 30000, "ms", Some(&p.op))?;
        fault::check(
            if plan.upload { "content" } else { "max_bytes" },
            plan.limit as u64,
            1,
            if plan.upload {
                UPLOAD_LIMIT
            } else {
                DOWNLOAD_LIMIT
            } as u64,
            "bytes",
            Some(&p.op),
        )?;
        let checked = (|| -> Result<String> {
            check_path(&p.path)?;
            ensure!(
                plan.digest.as_ref().is_none_or(|s| s.len() == 64
                    && s.bytes()
                        .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())),
                "invalid expected_sha256"
            );
            self.guard.policy.check_document(&p.path)?;
            if let Some(text) = &p.content {
                check_text(&p.path, text, &self.guard.policy, &p.op)?;
            }
            plan.command(
                &p.path,
                p.content.as_deref(),
                p.overwrite,
                &format!("{}:{}", p.session, p.op),
            )
        })();
        self.guard
            .transfer_preflight(&p.session, &p.op, checked.is_ok())
            .await?;
        let command = checked?;
        self.dispatch(
            ConnectorExecParams {
                session_id: p.session,
                command,
                expected_target: None,
                mode: None,
                expected_prompt: None,
                wait_for: None,
                operation_id: Some(p.op),
                timeout_ms: Some(timeout),
                wait_ms: None,
                max_bytes: Some(PAGE),
                prefer_native_log: None,
            },
            Some(plan),
            None,
        )
        .await
    }
}

struct TransferRequest {
    session: String,
    op: String,
    destination: String,
    path: String,
    content: Option<String>,
    overwrite: bool,
    confirmed: bool,
    timeout: Option<u64>,
}
