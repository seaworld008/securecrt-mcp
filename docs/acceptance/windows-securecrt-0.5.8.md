# Windows SecureCRT capture and session regression, 2026-12-21

## Environment and source identity

Windows build 26200, x64 SecureCRT 9.6.0 build 3472, native JScript, Rust 1.88.0
release build. Test clients used stdio MCP and the real Windows file bridge.
Each run used a new temporary configuration, separate registration and an
isolated local raw TCP fixture with fixed synthetic output. The fixture accepted
only the agreed harmless commands. No remote SSH, VPN, business endpoint or
AI-client approval latency is included.

The public v0.5.7 Windows binary was verified against its published archive.
The local development builds started from `cb14f077712dad8af68420babb29724ee900288c`
with uncommitted changes. The final tested source was recorded in
`24f32661d9f3079d333e6cfc59d0c0f19fcd2e96`. The hashes identify the actual local builds. CI packages
may have different binary hashes.

| Build | Executable SHA-256 | Native adapter SHA-256 |
| --- | --- | --- |
| Published 0.5.7 | `19e548f58a6ae9222dc091fff9eff75d3d4b4d91229329602d9ba733449dd7fd` | `9c9c502a21f73c0eaf60f1f458534d700f769ca7ebf19c7fe61bfdc034247f99` |
| Early 0.5.8 | `3d8ac3d082bfec9055687830309e240dd29fbb39b02786ad5309df07444e4ebf` | `7a779e84711a9125ea9c41a21fae594cf53947dfaea649bef3caab3c00a5c793` |
| Intermediate 0.5.8 | `7412032fa7e077cf32d89f2224b6f50bb66ad5d30d1b45850156bf5732457b50` | `e771b1a6575807dcb87504af8e7d1d0383c79536994d61262fbd7f9f20e94a8e` |
| Final local candidate | `8e9576bca1bee3e39a6af6a2c5f269197caf3379ed31518ddb501e10def16e36` | `e771b1a6575807dcb87504af8e7d1d0383c79536994d61262fbd7f9f20e94a8e` |

## Fixed output, same budget

Each pass used three 500-row commands and one 2,500-row command per mode,
default first. Output was a fixed ten-byte numbered ASCII line per row.
The capture deadline stayed at 10,000 ms per command. Timing is the Rust
receipt's `timing.elapsed_us` converted to milliseconds, rounded to the nearest
millisecond. It excludes subsequent page retrieval. Each 4,096-byte page was
read through `connector_read`. Validation required the ordered row sequence,
successful marker, exit code zero, no truncation and no unresolved interlock.
The 500-row and 2,500-row samples took two and seven pages respectively.

| Run | Default 500 rows, three samples | Default 2,500 | Opt-in raw log 500 rows, three samples | Opt-in raw log 2,500 |
| --- | --- | ---: | --- | ---: |
| Published 0.5.7 | 900, 957, 990 | 3,888 | 185, 231, 216 | 278 |
| Early 0.5.8 | 1,043, 989, 935 | 4,316 | 162, 169, 156 | 169 |
| Intermediate 0.5.8 | 658, 683, 620 | 2,622 | 228, 186, 169 | 201 |
| Final, fresh load A | 558, 622, 621 | 2,398 | 168, 170, 185 | 184 |
| Final, fresh load B | 606, 654, 649 | 2,546 | 178, 183, 188 | 198 |

All fixed-row checks passed. The early candidate had no measurable advantage
on this sample. Avoiding the second native property access on ordinary
single-delimiter rows reduced the dominant cost in the subsequent trials.
The two final 500-row medians were 621 ms and 649 ms. The small sample does
not establish production percentiles. Logging is opt-in and writes command
echo and output to disk. Do not select it for secrets.

## Independent lifecycle checks

| Scope | Result |
| --- | --- |
| Final A and B, concurrent default reads | PASS. Two separate tabs returned 2,500 and 500 rows in 3,279 / 1,695 ms and 3,255 / 1,694 ms respectively, with correct pages and exit codes. |
| Final A, second tab | PASS. A short command, a two-command batch and post-detach operation lookup returned the expected receipts. A four-line tail included both the end marker and the actual prompt. |
| Final B, delayed reply | PASS. A one-second sleep with a 100 ms client wait and a 5 s capture deadline returned running, then completed on the original command with code zero. The native empty wait correctly retained the possible-loss flag. |
| Final, both fresh loads | PASS. Runtime checks succeeded after execution. Expected sends matched fixture counts (13 and 11), with zero refused or unresolved commands. Normal stop was confirmed only after inspecting both test tabs. |
| Early UI drag attempt | FAIL. Dragging a test tab did not change native order. The order assertion failed before command dispatch. Manual drag behavior remains unverified. |
| Final adapter, native sibling closure | PASS. In a separate three-tab native adapter test, closing the idle middle test tab moved the retained third tab from index 3 to 2. Discovery identity, heartbeat and screen inspection remained bound to the original object. No command was sent. |
| Early candidate, late POSIX completion | PASS for recovery. A three-second sleep with a one-second capture budget first returned running, then timed out. Explicit screen inspection found a matching complete late marker and the original idle prompt. One operator-confirmed acknowledgement cleared the interlock. The timeout remained recorded. No interruption or resubmission occurred. |
| Early candidate, bounded screen tail | FAIL. Blank padding obscured the marker in a seven-line projection. The complete frame showed it. Fixed and rechecked with the four-line final test above. |

The one-time native timeout recovery was exercised on the early build only.
Final automated tests cover marker mismatch, partial and duplicate evidence,
blocked recovery, receipt eviction and cross-backend ambiguity. A mock or
adapter contract cannot verify a different desktop, a client approval or
a real remote connection. Xshell UI, macOS UI, remote SSH, real mouse drag
and Codex or Claude authorization prompts remain outside this live run.
Use the [desktop acceptance procedure](../desktop-acceptance.md) for an
authorized environment.
