> 当前安装与平台入口见[一键安装](installation.md)。Windows 仅使用 `.js`；Mac 仅保留 `mcp-securecrt.py` 原生层，工具均为 JS/Rust。

# Bridge protocol 2: capability-negotiated persistent extension

Mac SecureCRT uses loopback TCP with UTF-8 NDJSON and a maximum frame of 262144 bytes. Windows SecureCRT and Xshell use the same protocol-2 envelope through authenticated private file IPC from system JScript; Windows Python adapters are removed. Mac SecureCRT uses four TCP lanes. Windows serializes file IPC per native process. Separate processes have independent lanes. The MCP server probes desktop backends concurrently. Discovery allows 250 ms on SecureCRT TCP, 1,350 ms on Windows SecureCRT to cover a synchronous one-second native read, and 3,000 ms on Xshell. Missing or partially written heartbeats in recently changed directories share a bounded 105 ms re-read window. Per-instance discovery errors preserve the healthy results. These budgets do not extend command deadlines or trigger command retries. Responses match request IDs. No replay follows any ambiguous write/result.

Request fields: protocol_version=2, id, token, client_id, deadline_ms, method, and params. Response fields: protocol_version, bridge_instance, id, ok, result/error, and sent evidence. TCP may add persistent=true for a retained connection. File IPC writes `<uuid>.request.json` through a temporary file and atomic rename; the Windows script writes the matching `<uuid>.response.json` the same way. Credentials and deadlines are validated per request. A timed-out file request remains an unknown exchange and is never replayed automatically.

For Windows file IPC, discovery and attachment IDs identify their original instance. The Rust caller retains the originating session for the lifetime of a capture and routes poll, cleanup and existing interactive requests through that session. These requests keep their existing wire fields. An absent, stale or unbound origin fails closed even if a different instance is the only one online. An unused lane can be retired once all owners and waiters have dropped it.

The per-host discovery deadline also bounds the request written to disk. Current native hosts discard expired ping/list replies and expose `expired_read_probes` and `max_native_loop_gap_ms` through diagnostics. During a bounded compatibility window, the client may remove only its own late read-only probe reply after validating the protocol, request and instance. Cleanup is best effort. A stopped client, storage denial or very late legacy host can leave a file. Never treat an orphan as authority to resubmit input.

Windows uses [Rust file open flags](https://doc.rust-lang.org/std/os/windows/fs/trait.OpenOptionsExt.html) with [FILE_FLAG_OPEN_REPARSE_POINT](https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-createfilew) and checks attributes on the opened handle before reading a bounded frame. Directory and user-account trust still matter. The idle adapter checks the owner at most 200 ms apart under normal scheduling and again on each claimed request, active capture and send. This is independent of its one-second registration refresh.

A live Windows SecureCRT attachment retains the same native Tab reference across sibling renumbering. Enumeration checks the retained object's current live index, connection, caption and endpoint. The index only correlates discovery rows within that pass. An observed disconnect or identity change invalidates the handle. Sampled metadata cannot prove that a reconnect did not happen between samples.

The protocol-2 envelope is the only supported bridge contract. A version or
transport mismatch requires upgrading the installed script and restarting it;
rewriting the file alone does not replace a script already loaded in client
memory.

Original methods remain: ping, list_sessions, read_screen, focus_session, begin, poll, end, interrupt, acknowledge_idle, send_text.

Additions:

| Method | Contract |
|---|---|
| attach | Retain session owner/mode/input context; no command input; real SSH host-key fingerprint is unavailable |
| heartbeat | Renew attachment lease, report sampled context change and unresolved status |
| detach | Release local binding only |
| prepare_and_begin | Prepare, validate and send once on the native thread. Manual input between sampling and Send is still possible. |
| checked_begin | Matching SecureCRT only. A distinct method binds an authorized identity probe to a fresh frame, then a guarded send to the same owner, session, attachment and single-use post-probe frame. Missing capability fails before input. |
| poll_bulk | Batch up to128 buffered native reads by default, bounded64KiB response chunks and explicit pending bytes |
| stream_write | Explicit opt-in input to the owner's active capture |
| restore_prompt | Windows capability only: explicit confirmed idle, fresh full-frame token, original expected prompt, owned completion, blank column-1 line; one Enter with a failure interlock, never replay or interrupt |

ping advertises persistent_ndjson, poll_bulk, attachments, prepare_and_begin and per_session_capture, plus native-read/connection metrics. Native calls are still single-threaded; capabilities do not claim keyboard interception or raw PTY events.

A matching Windows file instance may advertise `initial_poll`. For eligible waiting POSIX jobs the first bounded read can accompany the begin reply. Xshell uses this only after observing short native waits on an earlier owned capture. The first Xshell capture and slow, unsupported or unmeasured hosts keep ordinary polling. Rust still validates the current markers and requests explicit end. SecureCRT may yield to render a completed prompt while the reply is processed. Neither optimization releases ownership or clears uncertainty. Ordinary polling remains available when this optional capability is absent.

The client checks protocol, request ID and the selected generation even on negative replies. A timeout before file publication or socket write can prove `sent=false`. A published request with no trustworthy reply retains unknown delivery. A cancelled waiting client cannot infer whether the remote shell accepted input. The Windows owner record survives SDK calls. Expiry alone cannot prove that a paused thread has stopped. See [manual migration](installation.en.md).

Captures and unresolved states are keyed by session/capture identity, not globally. Owner checks protect active capture operations; explicit recovery after an owner exits still requires fresh inspected screen context. The native script cannot prove the current nested SSH host or all manual keystrokes.

Run results distinguish sent=false (known pre-send rejection), true (delivery evidence) and null (unknown). End/interrupt/close never claim all remote processes terminated. Retention gaps and output truncation are separate from command exit status.

[MCP cancellation](https://modelcontextprotocol.io/specification/2025-11-25/basic/utilities/cancellation) affects the caller's request. It does not send terminal input. The local dispatcher tracks whether a TCP write or file publication became possible before cancellation. After that point, use the retained receipt and inspect the original session. Treat a missing release confirmation as `cleanup_unverified` even after a valid exit marker.

Windows SecureCRT drains newline-delimited records in bounded batches. Native
ReadString timeout returns empty after consuming unmatched input, so timeouts
disclose possible body loss. Completion and timeout are separate: a fully parsed
owned completion marker can establish exit even if its poll crossed the deadline.
Post-completion prompt pumping uses a receive-only millisecond WaitForString
when verified by a bounded unit probe; legacy engines retain the one-second
fallback. It does not send a shell probe. Capability/source identity must be
checked after bridge reload; no protocol-version change is implied.

Windows SecureCRT and Xshell support an explicit `prefer_native_log=true` opt-in on
POSIX prepare/begin. The native adapter starts a unique log only when user
logging is off; unsupported/pre-send failures can fall back after verified
rollback. `poll` reports `capture_log_file`, `native_log_stopped` and
`capture_transport=native_raw_log` (SecureCRT) or `native_session_log` (Xshell). Rust accepts only the current job UUID under
its authenticated file-IPC instance, rejects links/reparse points, holds a shared
read handle, decodes UTF-8 (or BOM-tagged UTF-16 for Xshell) incrementally and requires the exact owned markers.
The file has a 16 MiB bound. `end` closes/flushed the logger and restores runtime
settings. `capture_log_reader=true` leaves the file for Rust's final drain and
cleanup; watchdog/native-only cleanup removes its own file directly. This log
includes command echo on local disk; it is opt-in and does not save configuration
or read/change existing user logging. A hard host/process stop can leave a file
or logging state. Millisecond waits on the fast path pump only the owner's raw
capture or verified completed transition; idle tabs and ReadString captures
retain the original receive boundary. Xshell logs use a `.capture.log` suffix to
avoid native extension rewriting and accept only exact escaped/unescaped forms
of the owned path. Its native log formatting and terminal encoding are preserved.
