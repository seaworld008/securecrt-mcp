# 开发回归与真机验收

安装见[安装指南](installation.md)。开发控制器和打包工具使用 Node.js 与 Rust。Mac 原生适配契约及 POSIX 文件收发测试使用隔离的 Python 进程。Windows 用户的终端入口仍不要求安装 Python、Node.js 或 Rust。

## 编译与自动回归

```sh
cargo fmt --all -- --check
cargo check --locked --all-targets --all-features
cargo clippy --locked --all-targets --all-features -- -D warnings
cargo test --locked --all-targets --all-features
cargo build --locked
node tests/run_node_tests.js target/debug/securecrt-mcp
node tests/windows_bridge_test.js
node tests/mcp_smoke.js target/debug/securecrt-mcp
node tests/ux_smoke.js target/debug/securecrt-mcp
node tests/review_smoke.js target/debug/securecrt-mcp
node tests/performance_smoke.js target/debug/securecrt-mcp
node tests/persistent_fault_smoke.js target/debug/securecrt-mcp
node tests/file_transport_fault_smoke.js target/debug/securecrt-mcp
node tests/daemon_smoke.js target/debug/securecrt-mcp
node tests/package_smoke.js target/debug/securecrt-mcp ci-local
node tests/mac_adapter_contract.js target/debug/securecrt-mcp
cargo build --locked --release
node tests/package_smoke.js target/release/securecrt-mcp validation-native
node scripts/validate_repository.js
node tests/pages_smoke.js
git diff --check
```

Windows使用 `.exe` 路径；Windows自包含入口隔离测试额外执行 `node tests/portable_windows_smoke.js target/debug/securecrt-mcp.exe`。CI在三平台运行编译后MCP和Node套件，Mac原生层契约有单独引擎开发测试。开发模拟对象不得冒称真实客户端结果。

覆盖认证、deadline、拒绝且零发送、部分/丢失响应不重放、持久连接、operation去重、batch、UTF-8分页、长输出、daemon、文件IPC实例隔离和打包摘要。原生Mac契约另外覆盖显示前提示符缓冲、Get2推进渲染产生的文本/光标混合帧、首次提示符尾空格延迟与恢复令牌。

`run_node_tests.js` 包含策略、操作回执、丢包、取消竞争、混合实例诊断和跳板核验等契约。只跑特定失败时可用下列命令。Linux/macOS 的传输契约以临时 PATH 和本机子进程代替 SSH。Windows 的同名测试检查 JS 包装器，完整文件系统契约需使用 Linux 二进制在隔离 WSL 中运行。Windows 已有 WSL 时还可单独运行 `inline_script_contract.js` 以及 `cargo test --locked --all-targets --all-features -- --include-ignored`。禁止把远端真实 SSH 用作夹具。

```sh
node tests/operations_regression.js target/debug/securecrt-mcp
node tests/ledger_capacity.js target/debug/securecrt-mcp
node tests/diagnostic_matrix.js target/debug/securecrt-mcp
node tests/delivery_fault_contract.js target/debug/securecrt-mcp
node tests/checked_target_contract.js target/debug/securecrt-mcp
node tests/operations_examples.js target/debug/securecrt-mcp
node tests/inline_script_contract.js target/debug/securecrt-mcp
node tests/script_transport_contract.js target/debug/securecrt-mcp
```

Mac 适配器开发契约把大型原生 fixture 通过 stdin 传给 Python，避免 Windows 命令行长度上限。在 Windows 可将 `SECURECRT_TEST_PYTHON` 指向已有 Python 的绝对路径；这不代表 Mac 真机 UI 已验证，也不增加 Windows 用户的运行依赖。

## 隔离压力、故障与长稳测试

分别核验基线和候选的二进制，使用相同控制器与参数。先建立私有输出目录，以下以 `target/evidence` 为例。每次改用新文件名以保留失败记录。测试在前台运行，执行者负责观察至退出并核对最终报告。不要创建计划任务。按时长运行的测试与快速轮次分开计数。

```sh
node tests/operations_stability.js target/release/securecrt-mcp --rounds 1500 --output target/evidence/tcp-load.json
node tests/file_ipc_stability.js target/release/securecrt-mcp --rounds 625 --output target/evidence/file-load.json
node tests/file_ipc_stability.js target/release/securecrt-mcp --rounds 625 --heartbeat-ms 1000 --output target/evidence/file-periodic.json
node tests/file_ipc_stability.js target/release/securecrt-mcp --seconds 86400 --output target/evidence/file-soak.json
node tests/lease_wall_clock.js target/release/securecrt-mcp --confirmed-isolated true --output target/evidence/leases.json
node tests/operations_stability.js target/release/securecrt-mcp --seconds 86400 --output target/evidence/soak.json
node tests/stability_summary.js target/evidence/soak.json
```

- TCP 控制器复用一个 Engine 和两个合成标签，检查绑定、原操作查询、防重以及中断计数。单次长测 24 至 72 小时可选 `86400` 至 `259200` 秒，每 10 秒枚举与心跳，约每 150 秒同时发两项合成操作，每 600 秒只丢弃一次只读发现响应。下一次独立发现必须恢复。读回、重复调用和主动故障均计入请求，初始化握手与采样用的 metrics 另计。
- 文件测试使用两个编译后的 Engine、四个本机模拟文件实例，跨 SecureCRT 和 Xshell。默认在每次轮询时都重写注册记录，故意制造文件竞争。另跑一次 `--heartbeat-ms 1000` 对齐原生脚本的注册频率，分别比较。长测每轮间隔约 90 秒，第一轮及此后每十轮轮换一个实例模拟陈旧心跳，确认其他三个可见，恢复后核对同一附件。观察吞吐、延迟分位数、失败数、路由、队列、缓存、临时文件和各进程资源。约 605 秒的租期测试使用 SDK 替身和真实计时。快速模拟时钟不计入长稳时数。
- 以报告中的 SHA-256、实际起止时间和单调时钟为准。`state=running` 只代表中间快照。检查最终状态、误投、重复、预期与实际发送、未决工作、恢复次数以及首尾和峰值。连接操作台账在到达上限以前随新意图增长，不能据此声称零内存增长。终端或远端网络延迟不得从模拟结果推算。

`stability_summary.js` 接受一份 TCP、文件 IPC、四宿主 WSH 或 GUI 稳定性报告，只输出摘要字段。资源列取实际采样首值、最低、峰值、末值和变化量，内存单位为字节，CPU 以一个逻辑核为 100%。退出码 0 表示报告完成且各项一致，1 表示无法解析，2 表示未结束或验收不完整。`completed_24h` 仅当同一份通过检查的长稳报告申请并实测达到 86,400 秒才为真。采样开始、相邻样本及末尾间隔均不得超过最慢采样周期的两倍（720 秒），并发时长不能相加。

`queues_clear_at_samples` 检查采样时是否存在未决队列。`completed_with_transient_files` 表示有采样点出现临时文件且末次归零，不说明每次文件操作的用途。末次仍有临时文件时保留现场并核查，不能判定通过。`observed_gaps` 与 `recovered` 分开列出，即使恢复且同时出现临时文件也要核对。

## 下载包和宣传页

`node tests/pages_smoke.js` 在 `dist/pages` 生成中英文静态站点，核对 24 个工具、版本链接、四种下载包和 `SHA256SUMS`，拒绝清单外文件。浏览器另测桌面、移动端、200% 字体、键盘导航、复制失败和无脚本降级。部署由维护者在正式版发布后手动发起，见[发布步骤](releases.md)。

`windows_bundle_smoke.js` 从实际 ZIP 字节解压，检查 `Start.cmd` 菜单、取消和关闭输入、直接入口、重复安装、仅初始化、离线导出及自定义脚本保护。`portable_windows_smoke.js` 从实际二进制并发导出，与基准生成器逐字节比较，再分别用两种位数的脚本宿主执行。Windows 打包测试指定 `validation-windows`，跨目标测试使用实际平台目标名。

## 可选 Windows 专用测试环境

只有在获准创建专用空闲窗口、已核对本机程序及其小写 SHA-256 后才能运行真实 GUI 项。先将占位值替换为本次核验的绝对路径和摘要。普通自动测试不打开终端。禁止改用现有配置、业务标签或已登录的主机。

```powershell
$bin = "target/release/securecrt-mcp.exe"
$exe = "ABSOLUTE_SECURECRT_EXE"
$sha = "VERIFIED_SHA256"
node tests/securecrt_loopback_lab.js $bin --executable $exe --executable-sha256 $sha --scenario tabs --samples 100 --native-log true --confirmed-isolated true --output target/evidence/tabs.json
node tests/securecrt_loopback_lab.js $bin --executable $exe --executable-sha256 $sha --scenario processes --confirmed-isolated true --output target/evidence/processes.json
node tests/securecrt_loopback_lab.js $bin --executable $exe --executable-sha256 $sha --scenario startup --confirmed-isolated true --output target/evidence/startup.json
node tests/securecrt_loopback_lab.js $bin --executable $exe --executable-sha256 $sha --scenario stability --seconds 60 --delay-list true --confirmed-isolated true --output target/evidence/recovery.json
node tests/securecrt_loopback_lab.js $bin --executable $exe --executable-sha256 $sha --scenario stability --seconds 86400 --confirmed-isolated true --output target/evidence/native-soak.json
pwsh -NoProfile -File tests/securecrt_fresh_profile.ps1 -Binary $bin -Executable $exe -ExecutableSha256 $sha -ReportFile target/evidence/fresh.json -ConfirmedIsolated
node tests/windows_upgrade_lab.js $bin --previous "VERIFIED_PREVIOUS_BINARY" --previous-sha256 "PREVIOUS_SHA256" --output target/evidence/upgrade.json
node tests/windows_host_load.js $bin --confirmed-isolated true --rounds 625 --output target/evidence/wsh-load.json
node tests/windows_host_load.js $bin --confirmed-isolated true --rounds 50 --serial true --output target/evidence/wsh-serial.json
node tests/stability_summary.js target/evidence/wsh-load.json
```

从仓库运行上述命令。`/F` 测试使用新的配置目录、独立应用目录和仅监听本机的 RAW 响应器。固定 `printf`、短延迟与 2,500 行输出由响应器模拟，不解析任意命令。原生日志仅在授权后显式选择。启动与重载场景验证零连接和 PID。升级测试使用旧版真实锁定程序及无标签 WSH 实例。失败时保留诊断，先查清原窗口与任务，不以强制关闭、回放或自动确认空闲收尾。

故障场景在专用窗口里让一次枚举延迟约 1.8 秒。超时轮次必须零输入，下一次独立观察必须重新匹配两份原始绑定与空闲帧。核对 `degraded_observations`、`recovered`、`expired_probes` 和队列残留。常规长测不引入该延迟，报告仍保留任何短暂失联。目标改变、写入不明或连续失联不能记为通过。

`windows_host_load.js` 单独加载四个 WSH 进程，覆盖 System32 与 SysWOW64、两种安装入口、两个编译后的 MCP 客户端。SDK 对象为内存替身，无终端网络连接。按同名标签、实际收到的固定操作序号和每进程发送计数验证路由。可加 `--profile true` 单独记录阶段耗时，带计时包装的结果不计入延迟验收。此项使用独立报告。

## 真机矩阵

输出捕获与提示符恢复专项控制器必须传入新枚举的精确目标、空闲测试授权和私有报告路径：

```sh
node tests/capture_reliability_live.js target/release/securecrt-mcp --backend securecrt --target fresh-opaque-test-target --confirmed-idle true --quick-count 100 --mixed-count 20 --output .local-evidence/native-capture.json
```

Windows 使用 `.exe`。它记录实际短命令 p50/p95、首输出、poll 次数、延迟/ANSI 后台输出恢复、2500 行分页和计数文件去重；遇到不确定结果停止，不自动发送 Ctrl+C 或重放。重载后须重新枚举，至少跨两次独立加载运行。报告不包含已有屏幕或端点。并未包含同网络原生 SSH 对照、所有交互程序或真实重连验收；不得据此宣称完整平台矩阵通过。

另加 `--prefer-native-log true` 明确允许该轮非秘密测试命令的私有临时原始日志。分别验证默认 ReadString 与原生日志路径、分片 UTF-8、延迟无换行、结束刷新、超时、已有用户日志回退和正常清理。用户策略拒绝测试临时目录的清理时，记录拒绝及遗留目录，不改策略或换命令绕过。临时目录仅含测试计数，公开报告不包含真实端点。Rust 的原始日志读取测试另外验证追加、保持句柄、非法 UTF-8、文件路径与链接边界；原始日志文件在宿主强制退出时的残留边界必须保留。

[桌面规范](desktop-acceptance.md)和[用例](desktop-test-cases.md)是验收标准。明确授权至少两个空闲POSIX Tab，核对实际桥接和配套二进制摘要后执行：

```sh
node tests/desktop_matrix.js target/release/securecrt-mcp --backend securecrt --all-idle --expect-securecrt 2 --exercise-recovery --output-dir .local-evidence/mac-UNIQUE
```

只在全部已连接会话都属于测试时使用 `--all-idle`，否则用显式目标。legacy、modern、连续20条、中文无换行、非零退出、batch、原定10秒2,500行完整分页、上下文拒绝、有限超时和显式恢复、并发隔离均逐Tab检查。

U01–U04另用实际终端UI：启动、其他Tab重复启动、空闲取消且登录保留、重新加载获得新句柄、专用Tab断开/重连拒绝旧附件。`desktop_lifecycle_probe.js`通过新控制目录的实际阶段与flag协调原生UI；没有真实确认不能写flag。关闭重建Tab不等同断开重连，未做项目明确写未测。

断开 flag 必须在终端确认框完成后，以原生 Tab 已断开和其他测试页仍连接为证据；
确认框阻塞脚本造成的 IPC 暂时离线不证明 SSH 已断开。重连 flag 还须核对同一 Tab
身份和认证后的新鲜空闲画面。UI 等待期限与原定命令预算分开，失败保留且不重放。

同一 SecureCRT 脚本线程的默认 `ReadString` 会进行秒级等待。完整 legacy 套件混合
长输出与其他 Tab 的刻意超时/恢复时，使用 `--jobs 1` 分项运行，再单独验收同时执行
隔离；原生日志用并行完整套件验收。不得增加长输出预算或隐藏混合并行的 FAIL。
0.5.7 的确切范围和同机 OpenSSH 对照见[Windows 回执](acceptance/windows-mac-regression-2026-10-14.md)。

失败保留FAIL阶段和审计；不自动重发未知命令、不扩大长输出预算、不自动中断业务命令。恢复必须检查原会话结束和新鲜空闲屏幕。公开回执脱敏，不含Token、地址、用户名、会话ID和已有终端历史。代码/CI通过、原生GUI通过、远端业务通过分别报告。
