# Start here

[简体中文](START-HERE.md) · [Full installation guide](docs/installation.en.md)

Choose your system and architecture from [GitHub Releases](https://github.com/seaworld008/securecrt-mcp/releases/latest), verify the source and `SHA256SUMS`, and extract the full ZIP into a fresh directory.

**macOS and Linux**. For Codex, run `./securecrt-mcp install` in the extracted folder. Other clients use `./securecrt-mcp init` and register `serve` separately. On macOS load `mcp-securecrt.py` from the location shown by `paths` inside SecureCRT. On Linux select OpenSSH explicitly. See [installation and upgrades](docs/installation.en.md).

**Windows x64**. Open `Start.cmd`. Choose 1 for Codex with SecureCRT, 2 for Codex with Xshell or 3 for installation only. Use 4 for Claude and other clients. For existing setups choose 5 or 6 to start, 7 to check status or 0 to exit. All direct `.cmd` launchers below are in `tools`. Use the same Windows account as your licensed terminal and Codex. No additional Python, Node or Rust installation is needed.

## First use with Codex

| Goal | Double-click |
| --- | --- |
| Install, register with Codex and start SecureCRT MCP | `install-and-start-securecrt.cmd` |
| Install, register with Codex and start Xshell MCP | `install-and-start-xshell.cmd` |
| Install or repair without opening a terminal | `install.cmd` |

Run both product launchers if you use both. Reinstallation preserves policies, tokens, approvals and unrelated MCP settings. The default home is `%USERPROFILE%\.securecrt-mcp`. Where permitted, the default installer creates a **SecureCRT MCP** folder in the Windows Start Menu.

1. With no terminal open, the launcher tries to start a verified executable. Multiple copies or unsigned portable programs require explicit selection. Complete licensing, login, MFA and host-key prompts yourself.
2. For existing windows, match the title, PID and version. Choose only authorized idle windows. Enter `1,3` for two entries, `ALL` to confirm the whole displayed list, or `0` to cancel. Inspect pending work on its original tab first.
3. Reload Codex MCP. Run `terminal-status.cmd` to check the installed entry, version and live hosts. Connect your test session normally, then use `connector_list`. Some native checks remain incomplete until a connected tab and observed API calls are available.

## Daily use

| Task | Entry |
| --- | --- |
| Start or add running windows | `start-securecrt.cmd` or `start-xshell.cmd` |
| Check applications, installed entries and online versions | `terminal-status.cmd` |
| Show exact paths | `show-paths.cmd` |
| Run deeper diagnostics | `check-securecrt.cmd` or `check-xshell.cmd` |
| Check the latest stable release / upgrade managed setup | `check-update.cmd` / `update.cmd` |
| Normally stop a single confirmed-idle host | `stop-securecrt.cmd` or `stop-xshell.cmd` |

Each terminal process has its own bridge. Refresh `connector_list` after adding or closing SecureCRT tabs. Run the launcher again to include a new process. Matching online bridges are reused. Rediscover and rebind after closing and reopening even an identically named window. Xshell exposes the current session and verifiable named sessions. Unsaved or duplicate names can limit discovery.

## Optional standalone scripts

Choose 8 or run `securecrt-mcp.exe export-portable` from a fresh directory to generate `portable/mcp-securecrt.js` and `portable/mcp-xshell.js` offline. Export leaves application configuration untouched. A repeat verifies both files and refuses to overwrite changes. Keep customized files and export into a fresh folder. Standalone scripts use the terminal environment. For managed installations prefer the entries printed by `show-paths.cmd`.

## Native menu fallback

After an uncertain launch, check `terminal-status.cmd` before another attempt. When a login prompt, permissions or a menu variant prevents automatic loading, wait for the intended window to be idle and select the file printed by `show-paths.cmd` in its application.

| Terminal | Menu | New entry |
| --- | --- | --- |
| SecureCRT | Script → Run | `mcp-securecrt.js` |
| Xshell | Tools → Script → Run Script | `mcp-xshell.js` |

Never double-click a script in Explorer. Select the new name after upgrading. The terminal owns its recent-script history. The launcher does not type passwords, dismiss security prompts or take over a previous generation.

## Upgrade and recovery

Online updates require GitHub. Offline, use `install.cmd` in a newly verified bundle. Existing processes keep running. After all work is confirmed complete, stop the old bridges individually, load the new entries and reload MCP. Recheck each PID. Do not retry uncertain commands. See [upgrade and rollback](docs/installation.en.md#upgrade).

## Claude or another client only

Use `initialize-only.cmd`, retain the extracted directory, then follow the [Claude guide](docs/clients/claude.en.md) to register the absolute executable path, `serve` and the same home. Use `start-securecrt.cmd` or `start-xshell.cmd` without the Codex installer.

## Verification prompt

Replace the target first and retain normal client approvals.

```text
List sessions via securecrt MCP. Use only my specified [product, window and tab].
I confirm an idle, logged-in POSIX test shell and authorize one printf 'MCP_TEST_OK\n'.
Inspect the screen and prompt first. Check output, delivery and exit status.
For ambiguity, changed context or an unknown result, stop without replay or Ctrl+C.
```
