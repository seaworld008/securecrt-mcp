# Windows startup and session lifecycle · 0.6.0

Measured 2026-12-21 on Windows x64 build 26200 with SecureCRT 9.6.0.3472 x64 and its JScript engine. This report covers the lifecycle change. For the earlier capture measurements and limits see the [0.5.8 report](windows-securecrt-0.5.8.md).

## Tested code

- Implementation commit `0c3ea874ff657fab7b7669753475b0d61faea393`, based on `b7be203316ff84e2f50ac3c27a46be7ef3bb4f62`. Built locally with Rust 1.88.0 from the pending implementation changes, then rerun on that clean implementation commit. Release notes and the request follow separately.
- Local optimized Windows program SHA-256 `0af0b4dd8901afabe10245b7946f7cbc2159201c0919315c3247d0c582142754`.
- Windows native source SHA-256 `8b57877246ba1bf677392d791e5943ad5db0c7aad2aa150f682403709b9485ff`. Generated entries also bind the installation directory and program digest. They vary with the installation.
- These hashes identify the local measurements. Use each published archive's own checksum and the source recorded on its release page.

## Native SecureCRT desktop

All windows used new, disposable configuration directories, a separate application home and an isolated client configuration. There was no reuse of existing terminal profiles or credentials.

| Check | Observed result |
| --- | --- |
| Offline installation and two independent launches | PASS. Setup took 452 ms. Two new, empty application processes reported the expected PID, protocol, native source and version after 5,070 and 4,929 ms. Each had zero connected tabs. |
| Load into an existing window | PASS. Stopped just the second idle bridge, kept the application open and selected both processes. The native script picker loaded only the missing bridge in 7,178 ms for the complete request. The first instance ID stayed the same. |
| Six concurrent starts and a reinstall | PASS. All six calls completed in 377 ms total and returned the same two live instances. Setup reported no changed files. Normal stops and window closure affected only the test processes. |

These are individual wall-clock observations on one PC, including the Windows helpers. They do not measure network latency or predict startup on another machine.

## Native tabs and additional processes

The isolated test driver opened SecureCRT **Raw** tabs on a local relay. Each relay connection used a separate real SSH2 transport with an ephemeral public key and pinned fixture host key. The responder accepted only fixed test payloads. A test-only wrapper forwarded native tab and sleep calls so the driver could add and close the specified disposable tabs. This checks real tab objects and the bridge. It does not exercise SecureCRT's own SSH authentication, a remote shell or business systems.

1. **PASS**. Start with two connected tabs. Add two, close both middle tabs and rediscover. The fourth moved to slot two. Both surviving bindings still addressed the original tabs.
2. **PASS**. Reopen both names. Both old attachments failed with `sent=false` and no new input at the responder. New attachments worked. Close the two replacements and verify the original survivors.
3. **PASS**. Start a second independent process and bind to each. Add two more processes while the MCP client stays alive. Four concurrent commands returned four distinct command IDs and the expected per-target responses.
4. **PASS**. Stop the two middle bridges after checking idle state. The other two remained usable. Retired heartbeats failed, a previous receipt was still readable, and the responder observed no replay. In total, nine SSH channels authenticated and exactly 15 expected payloads arrived. The four deliberate idle tab disconnects produced four connection-reset observations at the relay. All four test windows and the relay exited.

## Regression checks

Rust format, locked check, Clippy with warnings denied and 50 Windows Rust tests passed. The full compiled Node suite passed with Node 26.11.0 locally. It included 56 Windows adapter contract groups, both backends under real 32-bit and 64-bit Windows Script Host, four concurrently managed script hosts, 800 authenticated IPC requests, CMD packaging, install rollback, clocks, faults and no-replay checks. Terminal objects in WSH are doubles. The Python adapter suite passed 93 tests and its compiled integration scenarios using Python 3.13.5 with simulated native objects. The POSIX transfer contract also passed through WSL.

The adapter contracts rotate more than 128 targets and the file-transport fixtures grow, shrink and replace two pairs of instances. The original ten-second long-output budget is unchanged. No result here certifies an untested desktop stress case.

## Failures retained from development

- On dirty development builds based on `d9211bd8f54af098622c27506064e6ac325f7497`, two GUI launches were ready while the caller remained blocked for about 104 and 86.5 seconds. Separating the GUI launch from inherited pipe handles resolved this. Opaque menus, a missing desktop directory in an artificial profile, an MFC owner proxy and a classic picker without the expected UI Automation button initially stopped the existing-window check. The successful rerun used a complete disposable profile and verified menu, owner and button identities. No blind keystrokes were sent.
- Two early launches with an 11,642,039-byte entry took 10,789 and 10,313 ms (program `8417f9f94802c9c7bd1f8e2d9095e3a502da2b23761d8b9b5bfa2e1065817f25`). The first managed entry used 83,910 bytes and took about 4.55 and 4.11 seconds (program `a17152cd6e532254f05efe4de996a19d604609c8b663e3a1d89d0c86c8d25e0a`). A test expecting a single bridge failed with two correctly running instances. The revised test compares the complete expected pair. The final local entry measured 84,554 bytes.
- A Windows CI run on an intermediate dependency merge failed to find one discovery target and passed on rerun. The log did not establish the cause. An independent local test reproduced a missing original target during a 45 ms registration gap. The bounded registration read now tolerates temporary absence and a partial write without replaying the command.
- On the pending changes atop `b7be203`, the path test returned success for a missing selected executable when another instance was online. A simulated Xshell selection exception could also leave the original name bound. Both failures were reproduced before fixing scoped startup and invalidating unverified bindings. Both regression checks now pass.

## Additional Windows runner regression

The first PR run failed the shortcut count on Windows. All other CI jobs passed. A local reproduction with a directory containing CJK and a supplementary character produced the same zero links. Assigning the shortcut target through the legacy Windows Script Host property threw an argument error. The Unicode Shell Link API now saves and reads back the path and checks for unexpected arguments before publishing. The fixture verifies all five target paths and a second installation without new links. It passed locally with the debug binary. A separate read-only process-level check identified an elevated terminal where the normal launcher could not verify a path. It reported manual loading and made no attempt to access terminal input.

## Scope still requiring a native environment

Xshell 8.0.0.26 discovery and identification of the script menu in its executable resources were checked on Windows. Xshell's live picker, script execution inside Xshell, and real Xshell SSH sessions remain unverified. The macOS desktop, Linux desktop and interactive client approval prompts were not exercised in this run. For native validation use the [desktop cases](../desktop-test-cases.md) on authorized idle fixtures. See the [installation guide](../installation.en.md) for manual menu paths, checks and upgrade boundaries.
