> 当前安装与平台入口见[一键安装](installation.md)。Windows 仅使用 `.js`；Mac 仅保留 `securecrt_bridge.py` 原生层，工具均为 JS/Rust。

# Release process

The release workflow builds Windows x86_64, Linux x86_64, macOS ARM64 and macOS Intel archives. Intel macOS is cross-built on the selected macOS runner; compilation is not a native Intel desktop test. Other architectures/packagers are not claimed.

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

Users should verify SHA256SUMS before installation and stop old clients before replacing binaries. Checksums detect corruption, not publisher impersonation. OS code signing/notarization, SBOM and provenance attestations are future work and are not claimed by this workflow.
