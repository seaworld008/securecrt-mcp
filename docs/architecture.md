> 当前安装与平台入口见[一键安装](installation.md)。Windows 仅使用 `.js`；Mac 仅保留 `mcp-securecrt.py` 原生层，工具均为 JS/Rust。

# Architecture: unified persistent terminal connector

## Ownership boundaries

MCP clients own approval. Rust owns local session/operation state, command boundaries, incremental parsing, output retention and auditing. The current backends are SecureCRT, Windows Xshell and explicit opt-in OpenSSH. The standard-library Mac Python adapter and Windows JScript adapter own only native terminal calls and buffering/connection bookkeeping; all crt calls stay on its script thread. OpenSSH runs through the system client and does not require access to the injected crt object.

## Runtime paths

Native MCP: client -> one long-lived `serve` process -> retained Engine -> selected connector backend.

Windows uses an authenticated file queue per native process for SecureCRT and Xshell. Mac SecureCRT uses four bounded persistent TCP lanes. The adapter uses the selected existing tab.

OpenSSH path: Engine -> persistent `ssh -T` or `ssh -tt` process -> remote host. The OpenSSH backend is explicit opt-in and does not silently replace SecureCRT.

Repeated CLI: CLI or JS/PowerShell helper -> explicitly started authenticated localhost daemon -> one retained Engine -> same bridge protocol. No automatic daemon spawning, no fallback/replay after a failed call. These are separate Engine instances; do not mix their command/attachment IDs.

```mermaid
flowchart LR
    A["MCP client"] --> B["Rust Engine"]
    B --> C["SecureCRT backend"]
    C --> D["Local Bridge"]
    D --> E["Authenticated SecureCRT tab"]
    B --> F["OpenSSH backend<br/>(explicit opt-in)"]
    F --> G["Persistent ssh/PTY"]
    G --> H["Remote host"]
    E --> H
    I["CLI / JS / PowerShell"] --> J["Loopback daemon"]
    J --> B
```

## State and scheduling

SecureCRT handles retain native Tab objects. Xshell relies on names and rechecks the selected endpoint. Attachments retain the owner, cooperative mode, configured metadata and sampled input context. `prepare_and_begin` combines validation with dispatch on the native thread. `checked_begin` additionally requires explicit evidence from the original frame or an eligible one-use post-probe frame. Only matching SecureCRT adapters advertise that capability. See [the operator contract](operations.en.md).

Registry busy/interlock keys are session-scoped. Different tabs can make progress independently. Native calls are still serialized; at most16 captures are admitted, not16 native threads. Quiet reads can add queueing and timeouts; three-tab acceptance is explicitly tested with the fake adapter, not claimed as zero-contention desktop performance.

High-level exec reuses attachments; batch keeps every command separate and visible in the initial client approval context. Local command state and output caches are bounded. The operation ledger persists within the Engine even when old output is evicted, preventing automatic replay. It is not durable exactly-once storage.

## Data plane

Each persistent lane admits one in-flight request. Every frame carries request identity and authentication. On TCP, poll traffic uses three lanes and control traffic uses a separate lane. Windows retains the per-instance file lane only while owned or queued. A failed exchange is dropped and never resent. New requests can use a new socket. Partial/oversized/mismatched responses are not interpreted as unsent evidence.

Native poll_bulk batches buffered delimiters up to a read/time budget and returns at most64KiB of UTF-8. Pending native bytes drain without another quiet wait. Large native strings have a bounded retained remainder, with explicit overflow beyond that bound. The incremental Rust parser no longer holds a whole arbitrary line while waiting for a completion marker.

Normal commands retain a bounded prefix; streams retain a bounded rolling tail with absolute cursors and explicit gaps. Notifications wake local waiting tool calls instead of timer-polling the registry. This is incremental pull/long-poll at the MCP boundary, not unsolicited raw PTY events.

## Failure and cleanup

sent is true/false/null according to delivery evidence. Unknown, timeout, lost reply and cancellation never trigger replay. Explicit stream close stops local capture but does not interrupt SSH. Explicit interrupt never proves all remote processes terminated. Acknowledgement requires an inspected idle context and cannot rewrite historical outcomes as success.

The daemon refuses normal shutdown with active/unresolved local jobs or batches. Native Script > Cancel and process termination may leave remote work running. Native watchdog releases capture settings and preserves unresolved state. No background installation or remote tmux changes happen.

See [performance](performance.md), [protocol](bridge-protocol.md), [security](security-model.md), and [native acceptance](testing.md).
