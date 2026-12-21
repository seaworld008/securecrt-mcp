> 当前安装与平台入口见[一键安装](installation.md)。Windows 仅使用 `.js`；Mac 仅保留 `mcp-securecrt.py` 原生层，工具均为 JS/Rust。

# Security model and deliberate limits

This is privileged automation of already authenticated terminals. The connector is not an SSH sandbox or an independent AI authorization service.

## Default client policy

Client mode accepts routine commands and delegates their risk/approval decisions to the MCP client and remote accounts. A narrow catastrophic mistake guard still checks literal command positions/targets: root/protected top-level deletion, common disk format/write targets, shutdown/reboot and firewall flush, plus selected SSH/sudo configuration mutations. Quoted search text is not treated as an executed command. Ordinary test-file deletion and routine service work are not blocked merely by their command names.

The guard is intentionally not a complete shell parser, mount-point inventory, alias expansion or arbitrary-program analysis. Indirection, scripts, symlinks, dynamic variables, redirects and raw interactive input may evade it. Do not describe it as guaranteed protection from every destructive command. It does not override server-side privileges or attest client approval.

User custom_deny_patterns still run; legacy safe/allowlist/unrestricted modes remain opt-in. Upgrades preserve existing configuration. Narrow allow patterns do not override the catastrophic guard. policy-check reports effective mode/path/reason without connecting to SSH.

## Attachments and ownership

An attachment authorizes no commands. Each exec/batch/write tool is non-read-only and potentially destructive for client approval purposes. Batch approval includes every listed command; it is not a promise of a separate dialog for every child command.

shared/exclusive/observe apply to cooperating connector instances. Exclusive prevents other identified connector owners from writing, but is not a SecureCRT keyboard/paste/UI lock. Input changes are sampled; activity between samples can go undetected. Configured host/user and their hash cannot authenticate the current nested SSH target. authenticated_host_fingerprint is null rather than fabricated.

Raw input is explicitly opt-in. Raw fragments, REPL instructions and editor keys cannot be constrained by a whole-command filter. Operators enabling allow_raw_send accept this lower-level capability and must configure client approval appropriately.

## Checked operations

- `connector_doctor` probes only registrations, ping, installation identity and local process state. Its summaries exclude terminal text, paths, full native identifiers and user-supplied errors. `connector_list` and screen tools are intended for a trusted operator and can contain sensitive metadata.
- `connector_verify_target` **does send input**. It requires explicit authorization and an inspected idle frame. Its shell claims and a caller-provided environment label are not authenticated host evidence. Native ownership checks cannot detect every manual change between samples. Strict input never falls back to an unchecked method.
- Multi-target checks use a fixed set of commands, distinct selected attachments and one verification per target. Client approval covers all requested targets. A remote shell, PATH or executable can still misbehave.
- Script parsing admits only fixed inspections and literal output, including after decoding literals. Local policy checks the source, decoded arguments and generated command. Script or transfer preflight events omit the source. Use the default redacted command audit. An explicitly enabled command-text audit may record generated commands, paths or inline content.
- Files require a pre-existing private POSIX directory and an explicitly selected OpenSSH exec connection. The worker uses isolated Python, descriptor-relative no-follow opens, exclusive staging, readback, SHA-256 and atomic publication. Untrusted same-account processes, the destination shell and interpreter remain outside this boundary. Credential hints are incomplete. Never transfer secrets. A failed return after publication can leave a destination or staging file. See [recovery](operations.en.md).
- PTY writes reject overlapping input and use the configured request deadline. Timeout, cancellation or partial failure can quarantine the stream. An OS writer may continue after the reply budget ends. Inspect before closing. Never attempt a second write, idle acknowledgement or speculative interruption on an incomplete frame.

## Transport and storage

Bridge and optional daemon bind only 127.0.0.1, use random local tokens and bounded UTF-8 NDJSON frames. Never forward these ports onto a LAN. Persistent connections require per-frame credentials/IDs/deadlines; failed exchanges are never replayed. Daemon identity files use private Unix permissions and inherited Windows user-profile ACLs; no custom Windows ACL guarantee is claimed. Same-user malware/token theft is outside the boundary.

Audit failure before sending rejects the dispatch. Terminal output and command arguments may contain secrets; command text audit is off by default. Output/ledger limits prevent unbounded retained caches, but native SecureCRT may allocate a large ReadString before Python can inspect it. Stream gaps are reported, not hidden as complete output. Avoid public log/diagnostic uploads containing secrets.

### Transport references

The upload frames use a quoted [POSIX here-document](https://manpages.ubuntu.com/manpages/jammy/man1/dash.1.html) with a terminator outside the standard Base64 alphabet. The worker uses Python's [isolated mode](https://docs.python.org/3.12/using/cmdline.html#cmdoption-I), skips site initialization, checks open directory descriptors and uses [same-filesystem replacement](https://docs.python.org/3.12/library/os.html#os.replace) only after an explicit overwrite decision. These mechanisms cannot authenticate the remote machine or protect secrets from the account running the process.

## Recovery

Unknown is not unsent. No automatic Ctrl+C, automatic acknowledge or unknown-command replay. Stale attachment must not be rebound to another same-named tab. Explicit close only releases capture and may leave remote work running. A completed POSIX marker does not prove background descendants terminated. Engine restart loses non-durable state; inspect the native terminal before reconnecting workflows.

An explicit stale daemon cleanup only removes a refused local endpoint file. It never certifies remote idleness, clears adapter interlocks or recovers exactly-once results.

Report security issues using [SECURITY.md](../SECURITY.md).


## Audit durability / 审计持久化时机

`audit.durability = "os_buffered"` is the default for configurations omitting this new field. The append handle is reused and each write is flushed to the operating system before dispatch; write/open failures still reject before sending. It does **not** fsync every event and may lose recent audit records on OS crash/power loss. Choose `"each_event"` to restore synchronous event durability, accepting local disk latency. This is a durability/performance choice, not a change to client permissions. Configure it explicitly when upgrading under an existing audit-compliance requirement. Log rotation that replaces the file requires restarting the MCP/daemon to reopen the handle; copy-truncate retains the handle but has the usual rotation races.

默认省略新字段时使用操作系统缓冲，减少每次审计打开文件和同步刷盘的开销；这不保证断电时最近审计记录仍在磁盘。要求逐事件落盘时显式设置 `durability = "each_event"`。命令结果的 `timing.audit_dispatch_us` 用于区分审计开销和 Bridge/远端耗时。

After an owned completion marker, the attachment waits briefly for the original prompt/input column rather than adopting a marker line as a new prompt. A changed prompt (including `cd` that changes prompt text), partially typed command, or uncertain input context requires explicit inspection/re-attachment; it is not silently trusted.
