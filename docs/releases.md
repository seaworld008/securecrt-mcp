> 当前安装与平台入口见[一键安装](installation.md)。Windows 仅使用 `.js`；Mac 仅保留 `mcp-securecrt.py` 原生层，工具均为 JS/Rust。

# Release process

The release workflow builds Windows x86_64, Linux x86_64, macOS ARM64 and macOS Intel archives on matching native runners. The Rust host must match the output target. Both Mac architectures run the adapter contract. Each job tests the exact release binary and checks its digest before packaging. These jobs exercise SDK doubles and do not certify a desktop installation.

Before publication, complete CI and the intended desktop acceptance matrix,
review migration notes, align Cargo and both adapter versions, and exclude
private configuration and logs. Each release requires explicit authorization.

For a release requested in a PR, update `.github/release-request.json` with
`enabled=true`, the exact `v<package-version>` tag and its release notes. After
a successful push CI on `main`, the [release workflow](https://github.com/seaworld008/securecrt-mcp/blob/main/.github/workflows/release.yml)
runs the [gate](https://github.com/seaworld008/securecrt-mcp/blob/main/scripts/release_gate.js) on that tested commit. It skips
mismatched or disabled requests and preserves existing published releases.
Confirm the release workflow outcome and the remote tag before taking any
manual action.

An explicitly authorized reviewed version tag can also start the workflow. The workflow checks tag/version, formatting, warnings, tests and MCP smoke before building artifacts. The publish job only runs after every target succeeds, verifies every SHA-256 sidecar and creates a stable **latest** Release for versions without a prerelease suffix, or a GitHub **prerelease** for versions such as `-rc.1`. Existing releases are not overwritten. Archives contain the executable, license and migration/readme files; the exact adapter is embedded in the binary and installed by init/upgrade.

## Bundle layout and project site

The v0.7.0 ZIP keeps the executable, notices, client helpers, migration notes and current user guides. Developer-only references link to the corresponding source tag. Windows users open `Start.cmd`, with direct launchers under `tools/`. `export-portable` produces the same independent JScript pair offline. macOS includes `install.command` and the native Python entry. Linux includes `install.sh`.

Run `node tests/pages_smoke.js` with Node 22. The public site in `dist/pages` uses the package version, the two eight-line setup prompts and the four release targets. Inspect both languages and confirm all four downloads before announcing it. In the repository's Pages settings choose GitHub Actions. After verifying the stable release and its tag, dispatch [Project Pages](https://github.com/seaworld008/securecrt-mcp/actions/workflows/pages.yml) on the reviewed main revision. The build checks the current main SHA and published assets. Only static site files are uploaded. Confirm the deployment result and fetch the Chinese and English pages. Deployment never changes the release or installs software.

## Verification

Users should verify SHA256SUMS before installation and stop old clients before replacing binaries. Checksums detect corruption, not publisher impersonation. OS code signing/notarization, SBOM and provenance attestations are future work and are not claimed by this workflow.
