# Jump hosts and receipt recovery

[简体中文](operations.md) · [English](operations.en.md) · [Daily workflow](agent-usage.en.md) · [Installation and recovery](installation.en.md) · [Tests](testing.md)

This guide covers [v0.7.0](releases/0.7.0.md) with bridge protocol 2. Check `tools/list` in the actual client first. This build registers 24 tools. A client's allowlist may expose fewer. Preserve operator approvals and tool restrictions. All example arguments use placeholder handles, identities and paths. Give each new intent a new non-secret operation ID.

## 1. Identify the running components

Call `connector_doctor` with `{}`. It reads local state and pings adapters. It does not enumerate tabs, read terminal text or send identity commands.

| Check | How to interpret it |
| --- | --- |
| `engine_ref` | Short identifier of this MCP process. Keep the original connection to retain receipts. Never replay work after switching processes. |
| `core_version` and `installed` | Compare the running core with the disk installation using `matches_core`, `side_by_side`, `installed_file_verified` and `entry_checks`. Equal versions can have different bytes. `unmanaged` means no install receipt. |
| `backends.*.instances[]` | Correlate `instance_ref` with `connector_list`. Check loaded version, protocol, adapter SHA-256 match, PID and heartbeat age. A short reference cannot dispatch a command or stop a bridge. |
| `pid_source` and `pid_match` | Older adapters may only report a PID at registration. `registration_only` plus `null` means there was no second observation. A conflict requires two different known PIDs. |
| `registered_version` and `registered_source_match` | Compare the registration with the ping's `loaded_version` and `source_sha256_match`. A registration alone cannot establish responsiveness. |
| `backends.openssh` | Local counts of sessions, active work, unresolved or quarantined connections and receipts. It neither invokes ssh nor reads SSH configuration. |
| `active_captures` and `unresolved` | `null` means unavailable. Even two zero counts require a separate idle check. `strict_target` indicates capability only. |
| `elevated_above_client` and `unconfirmed_processes` | An operator must verify idle and load the matching script manually in an elevated window. Do not assume an unknown permission level is ordinary. |
| `partial`, `probe_timeout`, `heartbeat_expired`, `clock_skew` and `incomplete_heartbeat` | Healthy siblings remain available. Investigate the original window, clock, dialogs and pending work. A timeout never authorizes takeover, restart or substitution. |
| `version_mismatch`, `source_mismatch` and `entry_mismatch` | Verify the package and local paths. When authorized and idle, normally stop one bridge, load its correct entry and reload MCP. Installation does not replace scripts in memory. |

`connector_list` reports native tabs within a process or Xshell name observations. The configured proxy, title, username and prompt can all differ from the current nested shell. Pass the exact `target` to `connector_open` with `mode="exec"` for a desktop tab. Only the low-level attachment interface has `observe`. Xshell enumeration can select names and attempt to restore the original selection without typing commands. Retained objects and endpoint checks can reveal observed changes. Reconnection between samples remains possible.

## 2. Verify explicitly and send once

On the authorized original SecureCRT tab, get a full-frame token with `connector_read_screen`. `context_only` omits returned screen history while preserving the entire frame check. Keep the current input line and endpoint metadata inside the trusted client.

```json
{
  "session_id": "BOUND_SESSION",
  "context_only": true
}
```

Use `connector_verify_target` only after the operator confirms there is no pending input, foreground task, password prompt, pager or unresolved work and explicitly approves a probe. It sends the fixed commands `command uname -n` and `command id -un`. With `shell_variable` it also reads exactly one variable, `MCP_TARGET_ENV`. Missing or mismatched data cannot grant an eligible receipt. With `operator_confirmed` the operator independently confirms the environment label. The shell does not attest it. Derive expectations independently of probe output.

```json
{
  "session_id": "BOUND_SESSION",
  "operation_id": "verify-check-001",
  "screen_token": "FRESH_SCREEN_TOKEN",
  "confirmed_idle": true,
  "authorize_probe": true,
  "expected": {
    "host": "EXPECTED_HOST",
    "user": "EXPECTED_USER",
    "environment": "EXPECTED_ENV",
    "environment_source": "shell_variable"
  },
  "timeout_ms": 5000
}
```

Require `state=completed`, `exit_code=0`, `verification.matched=true` and `verification.eligible=true`. For the next `connector_exec`, supply the original attachment, the same identity fields and an unused, current `verification.verification_id`. Raw probe output is withheld from the reply and pages. `checked_at_ms` records the core comparison time. The native frame or token can expire earlier.

```json
{
  "session_id": "BOUND_SESSION",
  "operation_id": "check-001",
  "mode": "posix",
  "command": "printf '%s\\n' '检查完成'",
  "expected_target": {
    "verification_id": "VERIFIED_COMMAND_ID",
    "identity": {
      "host": "EXPECTED_HOST",
      "user": "EXPECTED_USER",
      "environment": "EXPECTED_ENV",
      "environment_source": "shell_variable"
    }
  },
  "timeout_ms": 10000,
  "wait_ms": 500,
  "max_bytes": 4096
}
```

Checked sends require a matching Windows or Mac SecureCRT adapter, POSIX mode and native logging off. The bridge rechecks the retained object, input boundary, complete frame and owner before sending. An observed change invalidates the proof even if the display later returns to its old state. Shell output, PATH, functions and prompts can be forged. A race remains between sampling and sending. This supplies no SSH host-key proof. Verify again after manual input, a user switch or another hop. Xshell relies on name selection and OpenSSH has no corresponding desktop frame. Both refuse strict arguments. Never retry by stripping a requested safeguard.

## 3. Retrieve the original operation

| Object | Lifetime and limits |
| --- | --- |
| Discovered `target` | Approximately 120 seconds of inactivity on the matching adapters. Rediscover, independently inspect and bind again after expiry. |
| `session_id` | Approximately 600 idle seconds per desktop attachment. The owner can use `connector_heartbeat`. Capture polls renew the binding within the command deadline. A native watchdog intervenes after approximately 10 seconds without polling. |
| `screen_token` | Approximately 30 seconds. A new read on that session supersedes the old token. Heartbeats do not extend it. A verification has a separate one-use window of at most 30 seconds. |
| Command output | Desktop defaults are 32 jobs, 1 MiB each, up to 3600 seconds after completion subject to configuration and capacity. Ordinary eviction protects active and unresolved work. OpenSSH separately retains up to 32 commands and 1 MiB per command. Unknown receipts stay pinned until explicit idle acknowledgement or session closure. Their historical outcome remains `unknown`. |
| Operations and batches | Per Engine and backend, up to 4096 operation IDs. Up to 128 batches per desktop backend including multi-target checks, and 128 separate OpenSSH batches. Output eviction keeps the deduplication record. Process exit ends these local guarantees. |

With an effective limit of 30000 ms, `timeout_ms=33400` fails before sending. Inspect `field`, `requested`, `minimum`, `maximum`, `unit`, `operation_id` and `action`. `wait_ms` controls the current response wait, from 0 to 60000 ms. It cannot extend the capture deadline or bound the entire RPC. Queueing, validation, audit and native dispatch add time.

After an exhausted wait or lost reply, use `connector_get_status` in the original process. Only operation-ID lookup takes `backend`. Alternatively use the known `command_id` by itself.

```json
{
  "backend": "securecrt",
  "operation_id": "check-001"
}
```

Use absolute UTF-8 byte cursors with `connector_read`. This example assumes the previous page actually returned `next_cursor=4096`. Use 4 to 65536 bytes per page and never calculate the next position yourself. Follow non-null cursors. An empty running page can retain its position. Check `gap`, `dropped_bytes`, `truncated` and `capture_may_be_incomplete`. For OpenSSH binary pages `base64` preserves the exact bytes.

```json
{
  "command_id": "ORIGINAL_COMMAND_ID",
  "cursor": 4096,
  "max_bytes": 4096,
  "wait_ms": 500
}
```

- `sent=false` is evidence this dispatch did not send. Create another operation only for a deliberate new intent.
- `sent=true` is send evidence. POSIX completion still requires both exact markers in order. Poll `starting/running` by the original ID.
- `sent=null` with `pending` means dispatch is in progress. With `unknown` delivery is uncertain. Never automatically repeat after a lost reply, sleep or disconnection. Cancellation before publication can prevent dispatch. Subsequent client cancellation does not send Ctrl+C.
- `retention_elapsed` or `output_cache_capacity` means output has expired. `operation_not_found` may reflect a different Engine. Check the original client, window and operation. Never infer non-execution.
- When `requires_idle_ack=true` use the [explicit recovery procedure](agent-usage.en.md). A late marker cannot unlock a session. An incomplete SSH write may leave a partial input frame. When `reopen_required=true` further writes and idle acknowledgement are refused. Inspect the original work before deciding whether to close and reopen.

`cleanup_unverified` preserves an observed exit code when positive native release evidence is missing. Stop further input and inspect the tab and logging state. PTY writes use `limits.openssh.input_timeout_ms`. After partial input, timeout or cancellation, inspect `reopen_required` on the original session.

## 4. Run bounded checks and scripts

Local policy, client approval and audit still apply. A strict policy or custom rule can reject the identity probe, generated interpreter command or transfer worker. Check the effective rules. Never relax approvals, switch backends or split a denied command to bypass a refusal. OpenSSH `exec` retains framed stdout. The receipt cannot establish that stderr was empty.

`connector_exec_multi` accepts only `uptime`, `disk_usage`, `kernel` or `effective_uid`. Select 1 to 8 distinct verified SecureCRT attachments, each with a fresh probe. Concurrency is 1 to 4, default 4. A proof that expires in the queue fails individually. Results arrive in completion order. Use `index` to restore input order. The native thread still serializes SDK calls inside each terminal process.

```json
{
  "operation_id": "fleet-006",
  "confirmed_read_only": true,
  "check": "kernel",
  "concurrency": 2,
  "timeout_ms": 5000,
  "targets": [
    {
      "session_id": "securecrt/BOUND_ATTACHMENT_A",
      "expected_target": {
        "verification_id": "NEW_PROBE_A",
        "identity": {
          "host": "EXPECTED_HOST_A",
          "user": "EXPECTED_USER",
          "environment": "EXPECTED_ENV",
          "environment_source": "operator_confirmed"
        }
      }
    },
    {
      "session_id": "securecrt/BOUND_ATTACHMENT_B",
      "expected_target": {
        "verification_id": "NEW_PROBE_B",
        "identity": {
          "host": "EXPECTED_HOST_B",
          "user": "EXPECTED_USER",
          "environment": "EXPECTED_ENV",
          "environment_source": "operator_confirmed"
        }
      }
    }
  ]
}
```

Poll `connector_get_batch_status` with the original batch ID. Use `connector_exec_batch` for 1 to 20 sequential commands on one target. `continue` applies only to confirmed nonzero exit codes. OpenSSH waits in the original batch call and also retains progress. Never change the command sequence under the same batch ID.

```json
{
  "batch_id": "securecrt/multi/fleet-006"
}
```

`connector_exec_script` accepts up to 16384 UTF-8 bytes. It removes a leading BOM and normalizes CRLF to LF. There are at most 128 non-comment statements. Generated commands are limited to 32768 bytes. SecureCRT input including markers and quoting is limited to 3072 bytes. `sh` admits a finite inspection grammar and literal `printf '%s'` or `printf '%s\n'`. Python permits one `print(JSON string)` statement per line. Variable evaluation, imports, running stored files and arbitrary SQL are unsupported. The SQL below is printed as text. `script.source_sha256` covers normalized source.

```json
{
  "session_id": "BOUND_SESSION",
  "operation_id": "script-002",
  "confirmed_script": true,
  "interpreter": "sh",
  "source": "uname -s\r\nprintf '%s\\n' 'SELECT \"示例\";'\r\n",
  "expected_target": {
    "verification_id": "NEW_VERIFIED_COMMAND_ID",
    "identity": {
      "host": "EXPECTED_HOST",
      "user": "EXPECTED_USER",
      "environment": "EXPECTED_ENV",
      "environment_source": "operator_confirmed"
    }
  }
}
```

Use the OpenSSH example only on a separately authorized `exec` session. `expected_destination` must exactly match the original alias or destination. It cannot verify the identity of a later nested shell.

```json
{
  "session_id": "OPENSSH_EXEC_SESSION",
  "operation_id": "script-003",
  "expected_destination": "APPROVED_ALIAS",
  "confirmed_script": true,
  "interpreter": "python3",
  "source": "print(\"第一行\\n中文与 ' 引号\")\nprint(\"SELECT 1;\")"
}
```

## 5. Keep transfer and execution separate

`connector_upload` and `connector_download` require an explicit OpenSSH `exec` session, a POSIX shell and Python 3 with directory descriptors, no-follow semantics and atomic file operations. They do not open another connection or accept desktop tabs, PTYs, local paths or automatic collection. The operator must pre-create a private `.securecrt-mcp-transfer` directory owned by the account with mode 0700. Files must be owned single-link 0600 regular files. Only named `txt/log/json/csv/md/sql/sh/py` files are permitted. Hidden ancestors, backslashes, controls, traversal, links and common credential indicators are refused. Script uploads also pass the finite grammar check.

```json
{
  "session_id": "OPENSSH_EXEC_SESSION",
  "expected_destination": "APPROVED_ALIAS",
  "operation_id": "file-004",
  "confirmed_transfer": true,
  "remote_path": "/approved/.securecrt-mcp-transfer/检查.txt",
  "content": "已核对的非敏感文本\n",
  "overwrite": false,
  "timeout_ms": 10000
}
```

Upload 1 to 1048576 bytes, up to 32768 bytes per line. Explicit `overwrite=false` atomically refuses replacement. `true` permits replacement only of a checked private file. The whole plaintext, policy and audit must pass before dispatch. Base64 lines travel inside one SSH transaction with a [quoted here-document](https://manpages.ubuntu.com/manpages/jammy/man1/dash.1.html). The file content stays out of process arguments. Exclusive staging, flush, readback and checksum verification precede publication. The result is checked again after publication. Missing capabilities fail closed. Client buffers, shell buffers and temporary storage may expose content. Never transfer secrets.

```json
{
  "session_id": "OPENSSH_EXEC_SESSION",
  "expected_destination": "APPROVED_ALIAS",
  "operation_id": "file-005",
  "confirmed_transfer": true,
  "remote_path": "/approved/.securecrt-mcp-transfer/检查.txt",
  "max_bytes": 16384,
  "timeout_ms": 10000
}
```

Downloads require a limit of 1 to 524288 bytes. Follow `output.next_cursor` for larger texts. Supply `expected_sha256` to pin a known lowercase digest. Data failing integrity checks is withheld. Both tools use a 1000 to 30000 ms deadline. Require `transfer.state=verified` and check byte count, checksum and mode. `transfer.executed=false` means the artifact was never run. If `transfer.published=null`, the destination may have changed.

The remote interpreter and same OS account are trusted. Atomic replacement cannot prevent same-user races or a crash after publication. Normal cleanup touches only the owned stage. After a lost reply, query the operation ID first. Have the operator inspect the private destination and any `staging_name` residue without sending speculative cleanup. The [JS helper](../clients/script_transport.js) calls the formal tool once. The old raw shell callback is disabled.
