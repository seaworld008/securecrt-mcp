# 从这里开始

[English](START-HERE.en.md) · [完整安装说明](docs/installation.md)

从 [GitHub 正式版](https://github.com/seaworld008/securecrt-mcp/releases/latest) 选择系统和架构，核对来源和 `SHA256SUMS` 后完整解压到新目录。

**macOS 与 Linux** 在解压目录用 `./securecrt-mcp install` 接入 Codex。仅使用其他客户端时用 `./securecrt-mcp init`，再注册 `serve`。macOS 的 SecureCRT 从菜单加载 `paths` 列出的 `mcp-securecrt.py`。Linux 可显式选择 OpenSSH。详见[安装和升级](docs/installation.md)。

**Windows x64** 双击 `Start.cmd`。Codex 用户选 1 接入 SecureCRT、2 接入 Xshell 或 3 仅安装。Claude 等客户端选 4。已有安装选 5 或 6 启动、7 查状态，0 退出。下面提到的单项 `.cmd` 都在 `tools` 目录。使用平时运行终端和 Codex 的 Windows 账号。电脑需要已安装并获许可的 SecureCRT 或 Xshell。无需额外安装 Python、Node 或 Rust。

## 第一次使用 Codex

| 目标 | 双击哪个文件 |
| --- | --- |
| 安装、配置 Codex 并启动 SecureCRT 桥接 | `install-and-start-securecrt.cmd` |
| 安装、配置 Codex 并启动 Xshell 桥接 | `install-and-start-xshell.cmd` |
| 只安装或修复，暂不打开终端 | `install.cmd` |

两款软件都用时，分别运行对应入口。重复安装会保留原有策略、令牌、审批和其他 MCP 配置。默认应用目录是 `%USERPROFILE%\.securecrt-mcp`。本机策略允许时，标准安装会在 Windows 开始菜单创建 **SecureCRT MCP** 文件夹。

1. 如果终端尚未打开，启动器会尝试启动已验证的程序。多个副本或未签名便携版需要明确选择。登录、许可证、MFA 和主机密钥确认由操作者完成。
2. 如果已有窗口，按窗口标题、PID 和版本核对目标。仅选择授权且空闲的窗口。输入 `1,3` 选择多个，`ALL` 确认列表中全部目标，`0` 取消。发现正在执行的命令或结果不明时，先检查原窗口。
3. 重新加载 Codex 的 MCP。打开 `terminal-status.cmd` 核对磁盘版本、入口文件和在线实例。桥接上线后正常连接测试服务器，再用 `connector_list` 查看实际连接。没有登录标签时，原生能力检查可能显示尚未完成。

## 日常操作

| 操作 | 入口 |
| --- | --- |
| 启动或补齐已打开窗口 | `start-securecrt.cmd` 或 `start-xshell.cmd` |
| 查看终端、入口和在线版本 | `terminal-status.cmd` |
| 核对实际路径 | `show-paths.cmd` |
| 深入诊断 | `check-securecrt.cmd` 或 `check-xshell.cmd` |
| 仅查询稳定版 / 校验并升级托管安装 | `check-update.cmd` / `update.cmd` |
| 正常停止一个已确认空闲的桥接 | `stop-securecrt.cmd` 或 `stop-xshell.cmd` |

**每个终端进程独立管理。** 同一 SecureCRT 进程内增减标签后重新调用 `connector_list`。新开的独立进程需要再点启动入口，已在线的同版桥接直接复用。关闭后再打开的同名窗口需要重新绑定，不能沿用旧句柄。Xshell 只列出原生接口能确认的当前或具名会话，未保存的同名标签可能无法单独区分。

## 需要独立脚本时

选 8 或在新目录下运行 `securecrt-mcp.exe export-portable`，在 `portable` 子目录离线生成 `mcp-securecrt.js` 和 `mcp-xshell.js`。不用联网，不改应用配置。再次运行会核对已有文件，遇到差异时停止。请保留自定义文件并换新目录。独立脚本读取终端进程继承的应用目录，托管用户优先使用 `show-paths.cmd` 打印的入口。

## 菜单加载与故障处理

如果程序提示无法确认启动，先查看 `terminal-status.cmd`。已有桥接时不要盲目重复加载。若窗口被登录对话框、权限或菜单版本阻挡，在确认空闲后通过终端自身的菜单运行 `show-paths.cmd` 指出的文件。

| 终端 | 菜单 | 新入口 |
| --- | --- | --- |
| SecureCRT | 脚本 → 运行 | `mcp-securecrt.js` |
| Xshell | 工具 → 脚本 → 运行脚本 | `mcp-xshell.js` |

不要在资源管理器中直接双击脚本。升级后需要重新选择新名称，旧的最近使用记录由终端管理。启动器不会代输密码、关闭确认对话框或强行接管旧实例。

## 升级和恢复

在线升级需要访问 GitHub，离线升级可直接使用已校验新包的 `install.cmd`。旧进程不会因换包退出。在确认所有任务都已结束后，分别正常停止旧桥接，启动新入口，重新加载 MCP，再检查每个 PID。遇到不确定结果时保留现场，禁止自动重试命令。详见[升级和回滚](docs/installation.md#upgrade)。

## 仅使用 Claude 或其他客户端

用 `initialize-only.cmd` 初始化，保留解压目录。按 [Claude 指南](docs/clients/claude.md) 注册绝对路径、`serve` 和同一应用目录。使用 `start-securecrt.cmd` 或 `start-xshell.cmd` 加载，避免使用写入 Codex 的安装入口。

## 授权验证示例

替换目标后再发给客户端，保留正常审批。

```text
请用 securecrt MCP 列出会话，仅使用我指定的【软件、窗口和标签名】。
我已确认这是已登录、空闲的 POSIX 测试标签，授权执行一次 printf 'MCP_TEST_OK\n'。
先核对屏幕和提示符，执行后检查正文、发送状态和退出码。
目标不唯一、上下文变化或结果未知时停止，不重发、不发送 Ctrl+C。
```
