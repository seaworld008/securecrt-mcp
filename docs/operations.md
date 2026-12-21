# 跳板运维与回执恢复

[简体中文](operations.md) · [English](operations.en.md) · [日常工作流](agent-usage.md) · [安装与恢复](installation.md) · [测试方法](testing.md)

本文适用于 [v0.7.0](releases/0.7.0.md)，桥接协议为 2。先在实际客户端调用 `tools/list`。本构建注册 24 个工具，客户端的工具白名单可能只展示其中一部分。不要为了出现新工具而重写审批或扩大白名单。以下示例给出工具参数，全部标识、身份、路径都是占位值。每次新意图需要新的非秘密操作 ID。

## 1. 先确定哪一层在运行

调用 `connector_doctor`，参数为 `{}`。它只读本地状态和桥接 ping，不枚举标签，不读终端正文，也不发身份命令。

| 检查项 | 解释与操作 |
| --- | --- |
| `engine_ref` | 当前 MCP 进程的短标识。在同一连接中保留回执。更换进程后不要重发原任务。 |
| `core_version`、`installed` | 分别表示当前进程与磁盘安装。核对 `matches_core`、`side_by_side`、`installed_file_verified` 和 `entry_checks`。相同版本号可以对应不同构建。`unmanaged` 表示没有安装回执。 |
| `backends.*.instances[]` | 用 `instance_ref` 与 `connector_list` 对照。核对实际加载版本、协议、源码 SHA-256 是否匹配、PID 和心跳年龄。短摘要仅供关联，不能拿来发送或停桥。 |
| `pid_source`、`pid_match` | 旧脚本可能只在注册时报告 PID。`registration_only` 加 `null` 表示缺少交叉证据。两个 PID 均存在且不同才是冲突。 |
| `registered_version`、`registered_source_match` | 文件注册记录的版本和源码匹配结果。对照实际 ping 返回的 `loaded_version` 和 `source_sha256_match`。只有注册记录无法证明脚本仍在响应。 |
| `backends.openssh` | 仅显示本 Engine 的会话、活动任务、未决、需要重建的连接与回执数。不调用系统 ssh、不读取 SSH 配置。 |
| `active_captures`、`unresolved` | `null` 表示无法确认。即使两者均为零，也必须另行确认原终端空闲。`strict_target` 只说明具备校验能力。 |
| `elevated_above_client`、`unconfirmed_processes` | 管理员窗口须由操作者核实空闲后在该窗口手动加载配套脚本。未知权限不能按普通权限处理。 |
| `partial`、`probe_timeout`、`heartbeat_expired`、`clock_skew`、`incomplete_heartbeat` | 保留健康实例。检查原窗口、时间、弹窗和在途任务。超时不授权接管、重启或换目标。 |
| `version_mismatch`、`source_mismatch`、`entry_mismatch` | 检查下载包和本机路径。确认空闲后逐个正常停桥、加载正确入口并重新加载 MCP。安装不替换内存中的脚本。 |

`connector_list` 返回进程内的原生标签或 Xshell 名称线索。代理端点、标题、用户名配置和当前提示符都可能与真正的嵌套 shell 不同。桌面用 `connector_open` 的 `mode="exec"` 绑定明确的 `target`。`observe` 只属于底层附件接口。Xshell 枚举可能按名称选择并尝试恢复原标签，不发送命令。保留对象和检查端点能发现已观察到的变化，无法排除采样之间的重连。

## 2. 显式核对后仅发送一次

在已获准的 SecureCRT 原始标签上，用 `connector_read_screen` 获取完整帧令牌。`context_only` 省略返回的屏幕正文，仍核对整帧。此操作可以返回当前行和配置端点，请留在受信客户端。

```json
{
  "session_id": "BOUND_SESSION",
  "context_only": true
}
```

仅在操作者确认没有未提交输入、前台任务、密码提示、分页或未决操作，并明确批准身份探测后，调用 `connector_verify_target`。它实际发送固定的 `command uname -n` 和 `command id -un`。选择 `shell_variable` 时额外读取唯一的 `MCP_TARGET_ENV`，未设置或不匹配均拒绝签发可用回执。选择 `operator_confirmed` 时环境来自已独立核实的标签声明，shell 不验证该字段。不要把探测结果本身当成预期值。

```json
{
  "session_id": "BOUND_SESSION",
  "operation_id": "verify-check-001",
  "screen_token": "FRESH_SCREEN_TOKEN",
  "confirmed_idle": true,
  "authorize_probe": true,
  "expected": {
    "host": "EXPECTED_HOST",
    "user": "EXPECTED_USER",
    "environment": "EXPECTED_ENV",
    "environment_source": "shell_variable"
  },
  "timeout_ms": 5000
}
```

要求 `state=completed`、`exit_code=0`、`verification.matched=true` 和 `verification.eligible=true`。只有同一附件、同一组身份字段、未消费且仍有效的 `verification.verification_id` 可以用于下一次 `connector_exec`。身份检查原文不会出现在正文或分页中。`checked_at_ms` 是核心核对时刻。原生帧或令牌可能更早失效。

```json
{
  "session_id": "BOUND_SESSION",
  "operation_id": "check-001",
  "mode": "posix",
  "command": "printf '%s\\n' '检查完成'",
  "expected_target": {
    "verification_id": "VERIFIED_COMMAND_ID",
    "identity": {
      "host": "EXPECTED_HOST",
      "user": "EXPECTED_USER",
      "environment": "EXPECTED_ENV",
      "environment_source": "shell_variable"
    }
  },
  "timeout_ms": 10000,
  "wait_ms": 500,
  "max_bytes": 4096
}
```

严格发送要求匹配的 Windows 或 Mac SecureCRT 桥接、POSIX 模式和关闭原生日志。桥接在发送前再次检查持有对象、输入边界、完整帧和所有权。核验后观察到变化，即使画面后来恢复也需要重新核验。主机输出、PATH、Shell 函数和提示符均可能伪造，检查与实际发送之间也存在竞态。此功能不提供 SSH 主机密钥证明。人工操作、切换用户或继续跳转后应重新检查。Xshell 依赖名称选择，OpenSSH 没有这份桌面帧，两者均拒绝严格参数。不要去掉保护参数重试。

## 3. 读回原操作

| 对象 | 生命周期与限制 |
| --- | --- |
| 发现 `target` | 当前适配器空闲租期约 120 秒。失效后重新发现、独立核对、重新绑定。 |
| `session_id` | 当前桌面附件空闲约 600 秒。相同持有者可用 `connector_heartbeat` 续期。采集轮询在期限内续期，失去轮询超过约 10 秒会触发原生看门狗。 |
| `screen_token` | 约 30 秒，同一会话新一次读屏替换旧令牌。心跳不延长它。身份核验另有一次性、最长 30 秒的窗口。 |
| 命令输出 | 桌面默认为 32 项、每项 1 MiB、完成后保留 3600 秒，受实际配置和容量影响。活动与未决项不被普通淘汰。OpenSSH 独立保留最多 32 条命令和每条最多 1 MiB 输出。未决回执保留至明确确认空闲或关闭该连接，历史结果仍是 `unknown`。 |
| 操作与批次 | 同一 Engine 各后端最多 4096 个操作 ID，桌面批次与多目标合计最多 128 批，OpenSSH 单独最多 128 批。输出淘汰仍保留原 ID 防重，进程销毁后本地保证结束。 |

若配置上限为 30000 毫秒，传 `timeout_ms=33400` 会在发送前拒绝。检查错误数据中的 `field`、`requested`、`minimum`、`maximum`、`unit`、`operation_id` 和 `action`。`wait_ms` 控制当前回复等待，取值 0 到 60000 毫秒，不能延长采集期限，也不是整个 RPC 的硬截止时间。排队、校验、审计和原生提交另有开销。

等待耗尽或回复丢失时，用原连接调用 `connector_get_status`。仅查询操作 ID 时可带 `backend`。已知 `command_id` 时也可直接按它查询。

```json
{
  "backend": "securecrt",
  "operation_id": "check-001"
}
```

使用 `connector_read` 的绝对 UTF-8 字节游标。下面假设上一页实际返回 `next_cursor=4096`。每页 4 至 65536 字节，不自行加页长。只要 `next_cursor` 非空就可继续，运行中空页可能原地等待。检查 `gap`、`dropped_bytes`、`truncated` 和 `capture_may_be_incomplete`。OpenSSH 二进制页的 `base64` 保留原字节。

```json
{
  "command_id": "ORIGINAL_COMMAND_ID",
  "cursor": 4096,
  "max_bytes": 4096,
  "wait_ms": 500
}
```

- `sent=false` 证明本次发送未发生。只有明确的新意图才应建立新操作。
- `sent=true` 表示有发送证据。完成仍需本次的有序、完整标记。`starting/running` 时按原 ID 查询。
- `sent=null` 配合 `pending` 表示仍在提交，配合 `unknown` 表示送达不明。响应丢失、休眠或断网后禁止自动重发。队列发布前取消可以阻止发送，发布后的客户端取消不会向终端发送 Ctrl+C。
- `retention_elapsed` 或 `output_cache_capacity` 表示输出已过期。`operation_not_found` 可能是进程已换。优先核对原客户端、原窗口和原操作，切勿把缺失解释为未执行。
- `requires_idle_ack=true` 时仅按[明确恢复步骤](agent-usage.md)检查原窗口。迟到标记不会自动解锁。OpenSSH 部分写入可能留下未结束的输入帧，`reopen_required=true` 时拒绝继续写入或确认空闲。检查原任务后由操作者决定是否关闭并重新建立连接。

`cleanup_unverified` 表示已取得完成标记，但没有收到明确的原生释放证据。保留退出码并停止后续输入，人工核查原标签和日志状态。PTY 输入使用 `limits.openssh.input_timeout_ms`。部分写入、超时或取消后，按原会话查询 `reopen_required`。

## 4. 批量检查和受限脚本

这些操作仍受本地策略、客户端审批与审计约束。严格模式或自定义规则可能拒绝探测命令、生成的解释器命令或传输程序。先检查策略和实际允许范围，禁止更改审批、切换后端或改为分块发送以规避拒绝。OpenSSH 的 `exec` 回执只保留带边界的标准输出，不能据此断定标准错误为空。

`connector_exec_multi` 只接受 `uptime`、`disk_usage`、`kernel`、`effective_uid` 四种固定检查。逐个选取 1 至 8 个不同的已核验 SecureCRT 附件，每个都要新核验。并发 1 至 4，默认 4。排队期间证明失效的目标单独失败。结果按完成顺序到达，用 `index` 还原输入顺序。单一原生进程内部仍串行调用 SDK。

```json
{
  "operation_id": "fleet-006",
  "confirmed_read_only": true,
  "check": "kernel",
  "concurrency": 2,
  "timeout_ms": 5000,
  "targets": [
    {
      "session_id": "securecrt/BOUND_ATTACHMENT_A",
      "expected_target": {
        "verification_id": "NEW_PROBE_A",
        "identity": {
          "host": "EXPECTED_HOST_A",
          "user": "EXPECTED_USER",
          "environment": "EXPECTED_ENV",
          "environment_source": "operator_confirmed"
        }
      }
    },
    {
      "session_id": "securecrt/BOUND_ATTACHMENT_B",
      "expected_target": {
        "verification_id": "NEW_PROBE_B",
        "identity": {
          "host": "EXPECTED_HOST_B",
          "user": "EXPECTED_USER",
          "environment": "EXPECTED_ENV",
          "environment_source": "operator_confirmed"
        }
      }
    }
  ]
}
```

用 `connector_get_batch_status` 查询原批次。顺序执行同一目标的一组命令可使用 `connector_exec_batch`，支持 1 至 20 条。`continue` 仅允许在已确认的非零退出后继续。OpenSSH 批次在原调用中等待，也保留状态。不得改变同一批次 ID 的命令序列。

```json
{
  "batch_id": "securecrt/multi/fleet-006"
}
```

`connector_exec_script` 接收不超过 16384 字节的 UTF-8，去除开头 BOM 并将 CRLF 规范为 LF。最多 128 条非注释语句。生成命令上限 32768 字节，SecureCRT 连同标记和转义的输入上限 3072 字节。`sh` 仅接受有限巡检命令与固定 `printf '%s'` 或 `printf '%s\n'` 字面量。Python 仅接受逐行 `print(JSON 字符串)`。不支持变量求值、导入、文件执行或任意 SQL。下例中的 SQL 只是输出文本。`script.source_sha256` 对应规范化后的内容。

```json
{
  "session_id": "BOUND_SESSION",
  "operation_id": "script-002",
  "confirmed_script": true,
  "interpreter": "sh",
  "source": "uname -s\r\nprintf '%s\\n' 'SELECT \"示例\";'\r\n",
  "expected_target": {
    "verification_id": "NEW_VERIFIED_COMMAND_ID",
    "identity": {
      "host": "EXPECTED_HOST",
      "user": "EXPECTED_USER",
      "environment": "EXPECTED_ENV",
      "environment_source": "operator_confirmed"
    }
  }
}
```

OpenSSH 的例子仅用于已独立授权的 `exec` 连接。`expected_destination` 必须精确匹配创建连接时指定的别名或目的地，不能证明后来嵌套进入的 shell 身份。

```json
{
  "session_id": "OPENSSH_EXEC_SESSION",
  "operation_id": "script-003",
  "expected_destination": "APPROVED_ALIAS",
  "confirmed_script": true,
  "interpreter": "python3",
  "source": "print(\"第一行\\n中文与 ' 引号\")\nprint(\"SELECT 1;\")"
}
```

## 5. 传输和执行分开

`connector_upload` 和 `connector_download` 仅支持显式 OpenSSH `exec`，要求 POSIX shell 和支持目录描述符、禁跟随链接及原子文件操作的 Python 3。不会另开连接，不支持桌面标签、PTY、调用方本机路径或自动收集。操作前由操作者预建所有者专用的 `.securecrt-mcp-transfer` 目录，权限 0700。文件须为 0600、当前用户所有、单链接常规文件。仅允许命名的 `txt/log/json/csv/md/sql/sh/py` 文件。拒绝隐藏祖先、反斜杠、控制字符、路径穿越、链接和常见凭据标识。`sh/py` 上传也经过受限语法检查。

```json
{
  "session_id": "OPENSSH_EXEC_SESSION",
  "expected_destination": "APPROVED_ALIAS",
  "operation_id": "file-004",
  "confirmed_transfer": true,
  "remote_path": "/approved/.securecrt-mcp-transfer/检查.txt",
  "content": "已核对的非敏感文本\n",
  "overwrite": false,
  "timeout_ms": 10000
}
```

上传 1 至 1048576 字节，每行最多 32768 字节，显式 `overwrite=false` 原子拒绝覆盖。`true` 只允许替换已核对的私有文件。整份明文、策略和审计通过后才构造受限输入，单个 SSH 命令内分块传送，内容不进入进程参数。暂存使用排他创建、刷新、读回和摘要核对，发布后再次核对。缺少必要能力时拒绝。内容可能出现在客户端、远端 shell 缓冲或临时存储，绝不传递秘密。

```json
{
  "session_id": "OPENSSH_EXEC_SESSION",
  "expected_destination": "APPROVED_ALIAS",
  "operation_id": "file-005",
  "confirmed_transfer": true,
  "remote_path": "/approved/.securecrt-mcp-transfer/检查.txt",
  "max_bytes": 16384,
  "timeout_ms": 10000
}
```

下载必须声明 1 至 524288 字节上限，较大文本按 `output.next_cursor` 继续读。可加 `expected_sha256` 固定已知的小写摘要。未通过完整性检查的数据不输出。两者期限均为 1000 至 30000 毫秒。要求 `transfer.state=verified` 并检查字节数、摘要和权限。`transfer.executed=false` 表示文件没有被执行。`transfer.published=null` 时不能推断目标未变。

信任边界包含远端解释器与同一操作系统账号。原子替换无法排除同用户并发干预或发布后断电。正常收尾只处理本次暂存。失去回执后先按操作 ID 核对，并由操作者私下检查目标及 `staging_name` 对应的残留，不补发清理命令。旧 JS 回调不再生成分块 shell 命令，[辅助模块](../clients/script_transport.js) 只调用一次正式接口。
