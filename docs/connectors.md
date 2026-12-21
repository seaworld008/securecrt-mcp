> 当前安装与平台入口见[一键安装](installation.md)。Windows 仅使用 `.js`；Mac 仅保留 `mcp-securecrt.py` 原生层，工具均为 JS/Rust。

# Unified Connectors

The only public MCP namespace is `connector_*`. SecureCRT, Xshell and system
OpenSSH are selected by `backend` and expose their supported capabilities in
the returned session object. The old `securecrt_*` names are no longer
registered by the server.

For the complete backend contract and Xshell setup, see
[connector architecture](connector-architecture.md).

The [v0.7.0 operations guide](operations.en.md) has complete examples for `connector_doctor`, `connector_verify_target`, `connector_exec_multi`, `connector_exec_script`, `connector_upload` and `connector_download`. Discover the actual schema with `tools/list`. Client allowlists may limit the visible tool set. Compare `engine_ref` and `instance_ref` only as diagnostic labels, never as handles.

## Tool directory

The server exposes 24 tools in v0.7.0. Match the name to the intended action, then inspect the actual client schema and approvals.

| 用途 / Intent | MCP tools | Boundary |
| --- | --- | --- |
| 本机诊断 / Diagnostics | `connector_doctor`, `connector_metrics` | No terminal input. Statistics are scoped to the current Engine. |
| 选择目标 / Bind | `connector_list`, `connector_open`, `connector_heartbeat`, `connector_close` | Select the exact discovery result. Closing an OpenSSH connection ends its process. |
| 终端上下文 / Context | `connector_read_screen`, `connector_restore_prompt`, `connector_verify_target` | Screen reads send no input. Restoring a prompt sends one Enter under explicit idle and evidence checks. Identity probes require separate authorization. |
| 执行 / Run | `connector_exec`, `connector_exec_script`, `connector_exec_batch`, `connector_exec_multi` | One intent per ID. The multi-target operation accepts only four fixed checks and distinct verified attachments. |
| 回执和输出 / Receipts | `connector_get_status`, `connector_get_batch_status`, `connector_read` | Query the original operation. Read a page with its returned byte cursor. |
| 文件收发 / Text transfer | `connector_upload`, `connector_download` | Explicit OpenSSH exec only. Transfers never execute their contents. |
| 持续交互 / PTY | `connector_stream_open`, `connector_stream_read`, `connector_stream_write`, `connector_resize` | OpenSSH only. Raw input requires separate operator control. |
| 人工恢复 / Operator recovery | `connector_interrupt`, `connector_acknowledge` | Distinct explicit actions. Inspect the original operation before considering either. |

## Screen-backed desktop session

Use `connector_list` to inspect SecureCRT or Xshell sessions, then open an
explicit session:

```json
{
  "backend": "securecrt",
  "target": "opaque-session-id-from-connector_list",
  "mode": "exec"
}
```

Desktop list entries expose `target`, `handle_kind=discovery` and `requires_open=true`.
The legacy list fields `id` and `session_id` are discovery aliases. Pass `target`
to `connector_open` and execute with its returned `session_id`, marked
`handle_kind=attachment`. Passing a raw discovery ID directly to execution or
batch is a pre-send `attachment_required` error. Inspect the bound target
before sending. A tab number never serves as identity.

The Xshell backend discovers `.xsh` names below each current session's folder,
then probes those names with `SelectTabName`. Every Xshell process registers an
isolated file-IPC instance; Rust aggregates live instances and routes
attachments back to their originating process. Its `connector_list` result
reports `enumeration: "instance_registry"`; session file contents are never
read. Both
backends return an attachment-backed `session_id` and support
`connector_exec`, `connector_exec_batch`, `connector_read_screen`,
`connector_heartbeat`, `connector_interrupt`, `connector_acknowledge`, and
`connector_close`. Neither backend is a native PTY. The unified list result
exposes discovery as `xshell_enumeration` and reports probe counts and
per-name errors in `xshell_discovery`.

Updated Windows bridges additionally advertise `restore_prompt` and support
`connector_restore_prompt` with explicit idle confirmation, a fresh screen
token and the original prompt. Only a completed owned capture and a blank
column-1 line permit one Enter. Unknown/active work, changed identity/width,
typed input and other owners reject. Mac/older bridges reject without input.
`connector_read_screen` accepts `context_only`, `tail_lines` and `max_bytes`;
omitting returned text never weakens the full-frame token check. Successful
tool replies include `structuredContent` as well as compatible text JSON.

## Receipts and recovery

`connector_get_status` accepts one of `session_id`, `command_id` or a
single-command `operation_id`. Only the last form accepts `backend` to disambiguate
matching receipts across backends. A lookup is local to the original process and
survives attachment release while the receipt is retained. It never dispatches
the command. Missing, expired or ambiguous receipts leave delivery unknown.
For desktop or OpenSSH batches and strict multi-target inspections, use `connector_get_batch_status` with the original `batch_id`. Preserve indexes and child operation IDs. `wait_ms` limits reply waiting, while `timeout_ms` bounds capture. Follow the returned absolute UTF-8 byte `next_cursor` even on a partial page. A `gap` or `truncated` flag means some bytes cannot be recovered from that receipt.

A bounded screen tail excludes unused rows below the cursor while preserving
nonblank suffixes. Recovery still uses the full native frame. A read of the
original unresolved session can record `late_completion` if its inactive,
still-interlocked POSIX job matches exactly one complete nonce-specific exit
line. A mismatch, partial line or duplicate supplies no new evidence. The
reported code is separate from `exit_code`, with `capture_may_be_incomplete=true`
and `remote_termination_confirmed=false`. There is no automatic idle confirmation,
retry, interruption or historical result rewrite. See [the operator procedure](agent-usage.en.md).

## OpenSSH command session

Open an `exec` session with an OpenSSH Host alias or destination using
`connector_open`:

```json
{
  "backend": "openssh",
  "target": "php-test",
  "config_path": null,
  "mode": "exec"
}
```

The connector starts one long-lived `ssh -T` process and wraps each command in
unique begin/end markers. It does not perform a new handshake for every
command. The exec channel retains framed stdout. The transport drains
stderr separately, so the receipt cannot establish that stderr was empty.
Use `connector_exec` for one command,
`connector_exec_batch` for a sequential list, and
`connector_read` for additional UTF-8-byte pages.

`operation_id` is deduplicated within the original Engine. A failed write or read after dispatch can leave the outcome `unknown`. Consult the original receipt. An incomplete write can leave the shell parser inside a frame. When `reopen_required=true`, acknowledgement and further sends are refused. Inspect the original operation and decide explicitly whether to close that transport. For other unresolved cases, call `connector_acknowledge` only after separately inspecting and confirming idle. Closing and acknowledging preserve the historical outcome.

## OpenSSH PTY session

Use `connector_stream_open` (or `connector_open` with
`mode: "pty"`) for logs,
REPLs, pagers, editors and password prompts. The Windows implementation uses
the system OpenSSH client and the cross-platform PTY layer; Linux uses the
same OpenSSH client with a Unix PTY. Output is a bounded absolute-cursor ring
buffer. If bytes are not valid UTF-8, the response includes a lossy `text`
preview and a `base64` field.

`connector_stream_write` is raw terminal input. It is intentionally not parsed
as a shell command. The MCP does not store passwords or change the user's
OpenSSH authentication policy; the calling model/client owns approval and
credential handling. `connector_resize` updates the PTY dimensions
and `connector_interrupt` sends an explicit interrupt without claiming remote
termination.

## Authentication and host keys

The backend uses the user's OpenSSH configuration, Agent, ProxyJump and
known_hosts by default. `config_path` is an optional explicit `ssh_config`
path. The connector does not add `StrictHostKeyChecking=no`, store passwords,
or silently fall back to another backend. Select the backend explicitly.

## Limits and measurements

Windows SecureCRT and Xshell POSIX execution and batches optionally accept `prefer_native_log=true`
and return `capture_transport`. This uses a private temporary native log of the
same authenticated session, including command echo on disk; never opt in for
secrets. It preserves existing user logging, falls back only before send after
complete rollback, and retains original completion/no-replay checks. Other
platforms/modes retain their existing path. SecureCRT uses raw UTF-8; Xshell inherits
its configured log format and supports BOM-tagged UTF-16. See [capture usage](agent-usage.en.md).

Command output is retained up to the configured bounded cache and returned in
pages of at most 64KiB. PTY streams retain a bounded rolling tail and report a
cursor gap when a slow reader falls behind. `connector_metrics` now returns
`backend=all` with combined totals. Existing consumers needing only OpenSSH
must select `backends.openssh`. Desktop `sessions` count local attachment
handles, which may outlive a native lease. Counts cover retained commands and
exclude evicted output. Metrics never probe a terminal or export command text,
output, handles or target labels. See [measurement details](performance.md).

Each completed or unknown OpenSSH command also exposes `timing.queue_wait_us`,
`timing.first_byte_us`, `timing.completion_us`, `timing.native_read_count`,
`timing.output_bytes` and `timing.throughput_bps`. Use the benchmark harness to compare
OpenSSH connector latency and throughput with a direct `ssh` command on the
same host; SecureCRT screen reads and OpenSSH PTY reads are reported as
separate backends.

OpenSSH retains at most 32 active or finished commands of 1 MiB each, 128 sessions,
and 4096 operation fingerprints per process. Old output can expire without
removing its operation receipt: resubmitting that operation refuses replay.
At the operation limit, inspect and finish existing work before restarting the
process. An unterminated native output line is read in bounded chunks; timeout
keeps the received partial output. A queued command rechecks the unresolved
interlock while holding the session lock, before any write.
