# 安装、升级与运行时引擎

[简体中文](installation.md) · [English](installation.en.md) · [文档地图](README.md) · [Agent 安装提示词](agent-setup.md#中文提示词) · [Codex](clients/codex.md) · [Claude](clients/claude.md)

Windows 打开 `Start.cmd`，用 1 或 2 安装并启动、3 仅安装、4 仅初始化、5 或 6 日常启动、7 查状态、8 离线导出。本文提到的单项启动器都在下载包的 `tools` 目录。见[从这里开始](../START-HERE.md)。

本页介绍**当前 main**，并不适用于每一个已发布的 ZIP。桌面桥接沿用终端已有登录；OpenSSH 是需要显式选择并另行授权的独立连接。

<a id="1-select-and-verify-the-source"></a>

## 1. 选择并核验来源

优先选择与客户端、平台和架构匹配的正式版。旧版按其随包说明使用，切勿跨版拼装程序和桥接。升级至 0.7.0 的脚本路径及助手接口变化见[迁移说明](releases/0.7.0.md)。

选择一种来源：

| 来源 | 核对内容 |
| --- | --- |
| [公开 Release](https://github.com/seaworld008/securecrt-mcp/releases/latest) | 发布 tag、记录的源码提交、目标架构、包内文件及该 Release 自己的 `SHA256SUMS`。最新发布不代表支持当前 main 安装器。 |
| [成功的 main CI](https://github.com/seaworld008/securecrt-mcp/actions/workflows/ci.yml?query=branch%3Amain) | 运行对应的精确提交、相关任务成功结果和 `native-test-bundle-<OS>-<ARCH>` artifact。先解开 artifact 外层，再用随附 `.zip.sha256` 校验内层 ZIP。下载可用性和登录要求由 GitHub 控制；这是测试包，不是 Release 或桌面验收证明。 |
| main 源码 | 保留当前 main 及配套文档，记录完整提交和工作区状态，核对该提交的成功 CI，再用 Rust 1.88+ 与平台链接器/工具链本地构建。 |

```sh
git clone --branch main https://github.com/seaworld008/securecrt-mcp.git
cd securecrt-mcp
git rev-parse HEAD
```

继续前，在 [main CI](https://github.com/seaworld008/securecrt-mcp/actions/workflows/ci.yml?query=branch%3Amain) 中找到上述提交的成功运行，再构建：

```sh
cargo build --release --locked
```

使用 `target/release/securecrt-mcp`（Windows 为 `target/release/securecrt-mcp.exe`）。保留这份源码副本，让新的安装与 Agent 指南仍可在本地查阅。历史验收提交描述的是当时记录的运行时，不是默认安装应切换的提交；相同版本号不能证明包身份一致。

在下载 ZIP 和可信摘要文件所在目录核验摘要，将 `PACKAGE.zip` 换成实际文件名：

```sh
# macOS：将输出与 SHA256SUMS 或 PACKAGE.zip.sha256 比较
shasum -a 256 PACKAGE.zip
# Linux：完整 Release 文件集或所选 CI ZIP 已下载时
sha256sum --check SHA256SUMS
# CI ZIP 则使用：
sha256sum --check PACKAGE.zip.sha256
```

```powershell
Get-FileHash -Algorithm SHA256 .\PACKAGE.zip
# 将 Hash 与 SHA256SUMS 或 PACKAGE.zip.sha256 中的对应条目比较。
```

同时核验来源：摘要能发现字节不匹配，不能证明发布者身份。检查所选二进制的 `--help`、`--version` 和 ZIP 文件清单。仅在包内确实提供、且与二进制配套时使用 `tools/install.cmd`、`install.command` 或 `install.sh`。不要关闭系统防护或绕过安全提示；让用户按本地策略授权已核验的来源。

<a id="2-choose-the-application-directory-and-client"></a>

## 2. 选择应用目录与客户端

默认应用目录在 Windows 为 `%USERPROFILE%\.securecrt-mcp`，在 macOS/Linux 为 `~/.securecrt-mcp`。可用 `SECURECRT_MCP_HOME` **绝对路径**覆盖默认值。初始化、桥接、诊断和每个 MCP 客户端必须使用同一目录。用 `paths` 获取实际路径，不猜测路径，也不公开配置秘密。

**Windows 自定义目录** 请选择本机绝对路径，不要包含百分号。安装或初始化生成的固定入口已绑定应用目录，可以从此前已打开的终端加载。若终端中原有的 `SECURECRT_MCP_HOME` 与入口冲突，启动会停止。按需导出的独立脚本使用终端进程环境或默认目录。macOS 脚本从脚本文件旁加载 `bridge.json`。

下面的示例需要先替换路径。`/absolute/path` 与 `C:\Tools` 只是占位符，不是指定安装位置。

```sh
export SECURECRT_MCP_HOME="/absolute/path/to/app-home"
"/absolute/path/to/securecrt-mcp" paths
# Codex 用户：
"/absolute/path/to/securecrt-mcp" install
# 仅用 Claude / 其他客户端：选择 init，替代 install
# "/absolute/path/to/securecrt-mcp" init
```

```powershell
$env:SECURECRT_MCP_HOME = "C:\Tools\securecrt-mcp-home"
& "C:\Tools\securecrt-mcp.exe" paths
# Codex 用户：
& "C:\Tools\securecrt-mcp.exe" install
# 仅用 Claude / 其他客户端：选择 init，替代 install
# & "C:\Tools\securecrt-mcp.exe" init
```

**`install` 做什么**（见 `src/installation.rs`）：

1. 将正在运行的二进制复制到 `<app-home>/bin`。
2. 初始化/更新平台桥接，保留已有令牌、策略与 SSH 登录。
3. 写入 Codex 的 `mcp_servers.securecrt`：绝对路径 `command`、`args = ["serve"]` 和 `env.SECURECRT_MCP_HOME`。若 `CODEX_HOME` 环境变量是绝对目录，使用其 `config.toml`；否则使用用户的 `.codex/config.toml`。
4. 保留其他 MCP 条目、注释、已有审批、工具限制及其他 env 键。仅在缺失时添加启动/工具超时；新条目使用客户端自己的默认审批行为。打印已安装二进制和桥接位置。

它不改全局 PATH，也不配置 Claude；即使用户只打算用 Claude，它仍会写 Codex。**仅用 Claude 时，应将已核验二进制保留在稳定绝对路径，改用 `init`，再单独注册到 Claude。** `init` 初始化应用配置与桥接，不复制私有二进制，也不写 Codex。备份可能包含秘密，应私下保存。其他 MCP 客户端同样使用 stdio 命令、`serve` 参数和同一应用目录。

增量配置示例见 [Codex 接入](clients/codex.md)（[English](clients/codex.en.md)）和 [Claude Code / Desktop 接入](clients/claude.md)。这些客户端的配置与审批机制各自独立。

<a id="3-load-the-native-bridge"></a>

## 3. 加载原生桥接

### Windows 自动启动和多窗口

Codex 用户可双击 `install-and-start-securecrt.cmd` 或 `install-and-start-xshell.cmd`。只改磁盘文件时使用 `install.cmd`。日常启动用 `start-securecrt.cmd` 或 `start-xshell.cmd`。这些入口不会替你输入远端命令。标准安装会尝试建立 Windows 开始菜单入口，企业策略禁止时直接用应用目录下的启动文件。

| 现场情况 | 启动器的处理 |
| --- | --- |
| 程序未运行 | 从运行进程、App Paths、卸载登记、常用目录、固定磁盘下的有限便携目录和应用快捷方式查找。单个已核验程序可直接启动。多个候选、未签名便携版需要明确选择。 |
| 同一进程新增或关闭 Tab | 通过 `connector_list` 刷新。进程内只需一个桥接。关闭后重新打开的同名目标必须重新发现和绑定。 |
| 新增独立进程 | 再次点击启动入口。按窗口标题、PID、版本选择，输入 `1,3` 可选择多个，`ALL` 代表已核实列表中所有目标都空闲。 |
| 一部分已运行 | 复用已匹配的实例，仅为所选缺少桥接的窗口加载。遇到旧版、无响应或重复代际时停止接管，保留原终端。 |
| 存在登录、MFA、安全确认、未知对话框或权限不同 | 不代点、不发送按键。先完成必要的本地操作，检查在线状态，再决定是否使用原生菜单。 |

看到“管理员窗口”时，先确认进程、空闲状态和当前脚本。若没有运行中的桥接，在该终端菜单中运行状态页显示的已校验入口。无需退出已登录的 SSH。启动器只查询进程权限，不申请提权，也不会另开窗口替代所选进程。开始菜单快捷方式使用 Unicode 路径，并在写入后回读核对。若系统策略禁止创建快捷方式，直接使用安装目录里的命令文件。

`terminal-status.cmd` 显示终端版本、安装版本和每个进程的桥接状态。自动化可用以下命令。示例中的 PID 必须换为已明确授权的本机空闲实例。`--all` 只用于同一 Windows 会话中该后端的全部运行进程均获授权时。

```powershell
.\securecrt-mcp.exe terminals
.\securecrt-mcp.exe start --backend securecrt --interactive
.\securecrt-mcp.exe start --backend securecrt --pid 1234,5678 --confirmed-idle
.\securecrt-mcp.exe start --backend xshell --all --confirmed-idle
```

无选择参数的 `start` 在存在在线桥接时直接报告这些实例。要补齐新增窗口，使用交互入口或指定 PID。锁按应用目录和后端隔离。正常停止仍按单个桥接实例处理。PID 用来选择进程，`instance` 标识一次加载的代际，`target` 标识发现的会话，`connector_open` 返回的 `session_id` 才可执行。一个实例探测超时仍会返回其他可用实例，检查 `securecrt_discovery.errors` 和 `xshell_discovery.errors`。不根据同名、旧序号或仅剩一个窗口自动改投。

Windows 新建 SecureCRT 窗口使用厂商的 [脚本启动参数](https://www.vandyke.com/support/tips/scripting/scripting_essentials.pdf)。Xshell 依据[厂商菜单流程](https://www.netsarang.com/docs/Xshell8_manual.pdf)加载。已有窗口优先使用 Windows UI 自动化。自绘菜单完全不暴露菜单项时，从该程序本身的菜单资源匹配完整的“运行脚本”路径。文件选择器必须属于所选进程和窗口。不会改写厂商的最近脚本记录或会话登录设置。菜单不可用时用下表的手动入口。

| 可选环境变量 | 作用 |
| --- | --- |
| `SECURECRT_MCP_SECURECRT_EXE`、`SECURECRT_MCP_XSHELL_EXE` | 明确选择已核验的终端程序绝对路径，也可用 `--executable` 指定。只使用可执行文件路径，不继承快捷方式参数。 |
| `SECURECRT_MCP_SECURECRT_SCRIPTS`、`SECURECRT_MCP_XSHELL_SCRIPTS` | 发布一份同名入口到指定的绝对目录。再次安装和升级时保持同样设置。 |
| `SECURECRT_MCP_SHORTCUTS` | 自定义开始菜单快捷方式目录。未设置时，自定义应用目录不写系统开始菜单。 |

默认应用目录会检查 Documents、OneDrive Documents 下的 NetSarang 5 至 12 版数据目录。未发现时沿用第 8 版的标准路径。目录探测并不保证所有版本都通过原生 SDK 验收。Xshell 只使用可核验的当前会话及具名会话。SDK 无法保证区分外观、名称和端点完全相同且在两次采样间重连的标签。

### 原生菜单入口

| 后端 | 当前入口 | 用户运行依赖 |
| --- | --- | --- |
| Windows SecureCRT | `<app-home>\mcp-securecrt.js` | SecureCRT + 系统 JScript；无需 Python、Node 或 Rust |
| Windows Xshell | 检测到的 Xshell 标准 Scripts 目录；显式设置 `SECURECRT_MCP_HOME` 时为 `<app-home>\xshell-scripts\mcp-xshell.js` | Xshell + 系统 JScript；无需 Python、Node 或 Rust |
| macOS SecureCRT | `<app-home>/mcp-securecrt.py` | SecureCRT 能加载的 Python 引擎；仅使用标准库 |
| 可选 OpenSSH | 无桌面脚本；显式选择 `openssh` 后端 | 系统 OpenSSH + 另行授权的连接 |

Windows 托管入口校验并调用已安装的程序，启动时无需解码完整安装包。优先使用 `paths` 打印的入口。`init` 生成自包含的目录绑定脚本。若需随身携带的单文件入口，在新的本地目录运行 `securecrt-mcp.exe export-portable`。也可传 `--directory` 指向已有的绝对本地父目录。`portable` 子目录中生成两份带内嵌程序的 JScript，保留已有自定义文件。

目标终端空闲且已获准加载桥接时，选择 **Script → Run**，加载打印出的入口。SecureCRT 每个进程只需一个脚本，覆盖其中已连接的 Tab。重复启动会保留原实例。当前 Windows 桥接正常停止使用 `stop-securecrt.cmd` / `stop-xshell.cmd`，先确认没有运行中或未决命令，再选择明确实例；输入 `0` 取消选择。正常停止保留 SSH 登录。旧桥接或 macOS 原生取消须回到最初启动脚本的 Tab，选择 **Script → Cancel**；取消不能证明远端工作已结束。Xshell 以实际原生发现/实例范围为准，不要假设覆盖所有窗口。

macOS SecureCRT 没有 Windows JScript/ActiveX 脚本接口。优先复用已有可加载的 Python 引擎。加载失败时，遵循已安装 SecureCRT 版本支持的 Python 版本/架构要求，安装官方运行时后重启 SecureCRT。无需 `pip`、pywin32 或全局 PATH 修改。能否加载仍由终端加载器决定；桥接在加载与 API/来源检查后不会额外施加任意 Python 版本上限。[厂商脚本平台](https://www.vandyke.com/products/securecrt/scripts.html) · [macOS 引擎加载](https://www.vandyke.com/support/tips/how-to-use-python-scripting-securecrt-on-macos.html)

已测试版本与架构见[支持矩阵](support-matrix.md)。当前矩阵尚未验证 Linux 桌面 SecureCRT。源码构建需要 Rust 1.88+ 和链接器；Node 22 用于开发、测试与打包，Mac 适配器契约测试还使用 Python。这些要求与安装后的最终用户运行依赖不同。

<a id="4-check-each-layer-separately"></a>

Windows 的在线 `doctor` 逐实例返回 JSON 诊断；默认检查所有在线实例。指定 `doctor --backend securecrt --instance <UUID>`（或 `xshell`）只检查该实例，缺失目标直接失败且不会探测替代宿主。macOS TCP 桥接继续返回现有文本报告。

## 4. 分层验证

使用所选二进制的绝对路径，下面列出要追加的子命令：

```text
doctor --offline
doctor --backend xshell --offline
doctor --backend securecrt
doctor --backend xshell
doctor --backend openssh
```

离线 doctor 检查本地文件与配置，**不会**连接桌面桥接、证明监听器已停止或测试客户端审批。在线桌面 doctor 检查已加载的终端引擎、原生能力和正在运行的源码身份。OpenSSH doctor 探测本地系统客户端；真实认证、exec 和 PTY 需要另行授权测试。

重新加载 AI 客户端。通过 `connector_list` 发现会话，核对后端/标题，仅用 `connector_open` 绑定获准目标，再用 `connector_read_screen` 检查屏幕。明确授权且核实专用 POSIX 测试 Tab 空闲后，执行一条无害 `printf`，检查状态、发送证据、真实退出码与输出。遵循 [Agent 工作流](agent-usage.md)与对应客户端的审批拒绝检查。编译成功、配置写入或 doctor 通过都不能证明会话执行成功。

<a id="upgrade"></a>

## 升级

Windows 托管安装可运行 `check-update.cmd` 查询最新稳定版。`update.cmd` 显式联网，从本项目 GitHub Releases 下载 Windows x64 包，核对 GitHub 附件摘要和 `SHA256SUMS`，检查程序架构和版本后执行安装。`securecrt-mcp.exe update --verify-only` 仅下载校验，随后丢弃暂存程序。安装和普通启动不轮询 GitHub。校验失败、预发布版本或降级不会触发安装。摘要用于核对内容一致性，不能替代对发布者身份的核实。

更新使用同目录临时文件替换，写入前校验 Codex 配置。同一应用目录内并发安装会排队，内容相同的文件跳过写入。正常异常返回时，按反序恢复本次已写文件。若文件又被人工编辑，则拒绝覆盖并报告需检查。进程被强杀、断电或多磁盘故障无法保证整个安装原子回滚，重新运行经过核验的包进行修复。已有托管程序发生版本变化时，保留 `previous` 下的上一个可执行文件及其 SHA-256。恢复前先检查旧任务和备份，优先重新安装已核验的匹配版本。新版安装器会拒绝直接降级。

安装只部署新的脚本名称。已知旧发行包生成且字节一致的旧入口会在受管目录中移除，不创建兼容别名。遇到修改过的旧入口时会保留并提示。终端最近脚本记录由厂商维护，升级后首次请使用新名称。

核验新二进制后，Codex 用户重新运行 `install`；仅用 Claude 的用户保留稳定二进制路径并运行 `upgrade`。`upgrade` 更新内嵌桥接入口，不写 Codex，也不替换单独安装的二进制。替换正在使用的二进制前先停止客户端。常规更新保留令牌和策略，不要使用 `init --force`。

Windows `install` 遇到正在运行的二进制被锁定时，会按新二进制 SHA-256 并排安装，并仅将原 `securecrt` MCP 的 command 更新为新绝对路径，保留审批、工具限制和其他配置。正在运行的旧进程保持不动，重新加载客户端后才使用新程序；旧版本不会自动删除。Claude-only 不会自动迁移注册路径，需在核验后自行更新。

升级后核对所有启动入口，包括 `stop-securecrt.cmd` 和 `stop-xshell.cmd`。安装器将精确匹配的旧停止脚本模板迁移到所选二进制，保留自定义停止脚本并提示人工核对。

1. 逐一核对原窗口和原客户端。先处理活动任务与未决操作，在私下记下原实例。替换磁盘文件不会重载内存中的桥接或现有 MCP 进程。
2. 在已授权并确认空闲的窗口，优先正常停止支持此操作的 Windows 桥接，含 v0.5.7。使用 `stop-native-host --backend securecrt --choose --confirmed-idle` 时仅选择核验过的实例。Xshell 使用 `--backend xshell`。保留终端窗口与 SSH 登录。不支持正常停止的旧脚本和 Mac 由操作者在原界面停脚本。
3. 在每个要使用的窗口加载相应入口。管理员窗口由操作者在同权限的界面手动处理。核对未决工作后逐个重载相关 MCP 客户端，对照 `tools/list`、CLI doctor 和[连接器诊断](operations.md)。重新发现和绑定，旧标识不能跨进程移用。见[排障](troubleshooting.md)和[桌面验收](desktop-acceptance.md)。

## Windows 原生脚本取消与旧锁迁移

Windows 桥接通过短暂文件互斥，按宿主进程和脚本代次记录所有权。正常停止会标记原代次退出。5 秒心跳间隔可能由休眠、弹窗或脚本暂停造成，只表示最早可申请人工修复的时间。同一进程不能静默接管其他活动代次。旧脚本恢复后须先核对所有权才可发送。PID 重用须有不同进程启动时间的证据或人工核实。

原生取消可能跳过清理。仅在操作者已核实原脚本确实停止、原标签空闲且无采集或未决任务后，才考虑手工修复。下例用于 SecureCRT，核实是 Xshell 时须选择 `--backend xshell`。

```powershell
securecrt-mcp repair-native-host --backend securecrt --host-pid VERIFIED_NATIVE_PID --previous-instance VERIFIED_OLD_INSTANCE --confirmed-script-stopped --confirmed-idle
```

参数必须来自原宿主的诊断，不猜测。修复只写有效期 60 秒、绑定旧代次、最后一次心跳值、宿主 PID 与当前源码的迁移回执；在此期间通过实际界面加载安装入口。不会关闭旧文件句柄、终止终端或重新登录 SSH。活跃、未决、代次不符及链接路径都拒绝。升级文件本身不会重载运行中的原生脚本。

owner 状态无法读取或写入时停止并要求检查原终端，不从损坏/缺失的记录推断空闲。锁文件只是短临界区，不能用清理 owner 文件来强行解除远端命令的不确定状态。
