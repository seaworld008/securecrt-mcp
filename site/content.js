"use strict";

// All terminal text here is illustrative. No capture or connection is used.
const zh = {
  lang:"zh-CN", alternate:"English", locale:"zh_CN",
  title:"SecureCRT MCP · 让 AI 接入已登录的终端",
  description:"让 Codex、Claude 等 AI 助手复用你已登录的 SecureCRT 或 Xshell 标签。按授权核对目标，按操作 ID 查询回执。开源、本机运行。",
  skip:"跳到正文", navLabel:"主导航", nav:["功能","交互演示","下载安装","文档"], release:"新版发布",
  hero:["让 AI 接入","已登录的终端"],
  intro:"让 Codex、Claude 在你选定的 SecureCRT 或 Xshell 标签中工作，沿用已有 SSH 登录、跳板机和多因素认证。",
  download:"免费下载", try:"体验演示", license:"MIT 开源", local:"本机运行",
  alt:"一台显示绿色命令提示符、带有 MCP 铭牌的复古终端",
  featureHeading:"核心功能",
  features:[
    ["tabs","沿用已有登录","桌面桥接直接复用当前标签，无需把 SSH 密码或私钥交给 AI。"],
    ["target","发送前核对目标","选定原始标签。在 SecureCRT 中，还能按授权核对跳板后的主机与账号。"],
    ["receipt","超时后找回回执","按操作 ID 查询状态和分页输出。结果不明时停止，不自动重发。"],
  ],
  demo:"一次巡检，三种结果", demoIntro:"切换场景，看看助手何时可以继续，何时应该停下来。",
  sandbox:"交互示例 · 仅模拟数据，网页不连接你的终端", scenario:"选择场景",
  scenarios:[
    {tab:"核对后巡检",label:"已完成",kind:"ok",result:"操作只发送了一次。回执包含输出和退出码。",
      steps:[["connector_open","绑定已选的 SecureCRT 测试标签"],["connector_verify_target","确认空闲后，单独授权身份探测"],["connector_exec","在同一标签上读取内核信息"]],
      prompt:"只检查我选中的测试标签，核对目标后查看内核。", output:["目标与本次核验一致","sent = true     exit_code = 0","Linux"]},
    {tab:"跳板上下文变化",label:"已阻止",kind:"warn",result:"核对原窗口中的身份与输入，重新授权核验后才能继续。",
      steps:[["connector_verify_target","已授权核对测试主机和账号"],["connector_read_screen","原始标签上的画面已变化"],["connector_exec","旧核验已失效，拒绝这次巡检"]],
      prompt:"我刚切换了账号，继续上一次检查。",output:["verification_expired","sent = false","本次没有发送巡检命令"]},
    {tab:"等待回执超时",label:"已找回",kind:"ok",result:"本例的原任务随后完成。若仍为 unknown，保留现场并核查原操作。",
      steps:[["connector_exec","原命令已发出，当前等待结束"],["connector_get_status","在同一个 MCP 进程查询原操作"],["connector_read","使用回执里的字节游标继续读"]],
      prompt:"刚才的结果没回来，帮我确认进度。",output:["state = completed","sent = true     exit_code = 0","读取原操作输出，没有重发"]},
  ],
  tools:"查看全部 24 个工具", demoLink:"核验与恢复手册",
  install:"选择你的系统", installIntro:"下载与架构匹配的 ZIP，核对校验值后完整解压到新目录。", system:"操作系统",
  packages:[
    {title:"Windows",heading:"SecureCRT 或 Xshell",targets:[["windows","Windows x64"]],steps:[
      "打开 <code>Start.cmd</code>。Codex 用户选 1 接入 SecureCRT，选 2 接入 Xshell。其他客户端选 4，仅初始化。",
      "只选择已授权的空闲窗口。登录与安全确认由你完成。选 7 检查版本和桥接状态。",
      "重载 MCP 客户端，用 <code>connector_doctor</code> 检查连接，再用 <code>connector_list</code> 选择目标。"
    ]},
    {title:"macOS",heading:"SecureCRT 原生桥接",targets:[["arm","Apple 芯片"],["intel","Intel"]],steps:[
      "在解压目录运行 <code>./securecrt-mcp install</code> 接入 Codex。其他客户端使用 <code>./securecrt-mcp init</code>。",
      "用 <code>./securecrt-mcp paths</code> 查找 <code>mcp-securecrt.py</code>。确认 Python 引擎可用，在已授权的空闲窗口从“脚本 → 运行”加载。",
      "按客户端指南完成注册，重载后检查 <code>connector_doctor</code> 和 <code>connector_list</code>。"
    ]},
    {title:"Linux",heading:"显式选择 OpenSSH",targets:[["linux","Linux x64"]],steps:[
      "确认系统 OpenSSH 和主机密钥策略。Linux 使用独立的 SSH 连接，不能接管已有的桌面标签。",
      "Codex 用户在解压目录运行 <code>./securecrt-mcp install</code>。其他客户端使用 <code>./securecrt-mcp init</code>，再注册 <code>serve</code>。",
      "先用 <code>./securecrt-mcp doctor --backend openssh</code> 检查本机客户端。获准后再指定目标发起连接。"
    ]},
  ],
  guide:"完整安装说明", sums:"校验文件", all:"全部版本", zip:"下载", checksum:"复制 SHA-256",
  agent:"想让 AI 帮你安装？", agentBody:"把这段提示词交给有本机操作权限的助手，安装前先检查范围。", copy:"复制提示词", copied:"已复制", denied:"复制不可用，请手动选择并复制。",preview:"查看安装提示词",
  faq:"常见问题", questions:[
    ["需要把密码或私钥交给 AI 吗？","桌面后端沿用已有登录。由你完成密码、MFA 和主机密钥确认。OpenSSH 使用系统客户端另建连接。工具返回的屏幕和输出可能进入 AI 客户端或模型服务，请按数据授权范围使用。"],
    ["可以批量巡检、传文件或执行脚本吗？","同一目标可顺序执行最多 20 条命令。多目标模式只允许对已分别核验的 SecureCRT 标签使用固定的只读模板，最多选 8 个，并发上限为 4。脚本接口只接受受限的 Shell 或 Python 语法。文件收发仅限显式选择的 OpenSSH exec 连接和私有目录，上传不会自动执行。"],
    ["支持哪些组合？","Windows 支持 SecureCRT 和 Xshell，macOS 使用 SecureCRT 原生 Python 适配器。三种系统均可显式使用 OpenSSH。Xshell 只能枚举当前或可核验的具名会话。客户端的工具白名单可能限制可见功能。"],
    ["如何判断跳板后实际连到哪台机器？","在 SecureCRT 的 POSIX 会话中，确认标签空闲后单独授权身份探测。核对主机、用户和环境，再使用一次性核验。提示符和命令输出可能伪造，采样之间也可能重连。严格核验不能替代 SSH 主机密钥验证。"],
    ["升级后为什么还看到旧脚本？","安装不会中断原来的进程。先在原连接核对任务和未决结果。确认空闲后逐个正常停桥，加载新入口并重载 MCP 客户端。管理员窗口由你在同一权限下操作，随后重新发现和绑定。"],
  ],
  evidence:"测试与限制", security:"安全说明", source:"源代码", top:"回到顶部", project:"独立开源项目，与终端厂商无隶属关系。",
};

const en = {
  lang:"en", alternate:"简体中文", locale:"en_US",
  title:"SecureCRT MCP · Bring AI to your open SSH tabs",
  description:"Use Codex or Claude with your existing SecureCRT or Xshell sessions. Check a target before sending and recover a result by operation ID. Local and open source.",
  skip:"Skip to content",navLabel:"Main navigation",nav:["Features","Demo","Download","Docs"],release:"What's new",
  hero:["Bring AI to your","open SSH tabs"],
  intro:"Give Codex or Claude access to the SecureCRT or Xshell tab you select. Keep your existing SSH login, jump host and MFA flow.",
  download:"Download",try:"Try the demo",license:"MIT license",local:"Runs locally",
  alt:"Illustration of a vintage computer with an MCP badge and a green terminal prompt",
  featureHeading:"Key features",
  features:[
    ["tabs","Keep your login","Reuse an open desktop tab without giving SSH passwords or private keys to your AI assistant."],
    ["target","Check the target","Bind the original tab. In SecureCRT, authorize a separate check of the host and account after a jump."],
    ["receipt","Recover a result","Look up status and output by operation ID. An uncertain command is never automatically replayed."],
  ],
  demo:"One check, three outcomes",demoIntro:"Switch scenarios to see when the assistant can proceed and when it stops.",sandbox:"Simulated data only. This page has no access to your terminal.",scenario:"Choose a scenario",
  scenarios:[
    {tab:"Verified target",label:"Completed",kind:"ok",result:"One inspection, one dispatch. The receipt includes output and exit status.",
      steps:[["connector_open","Bind the chosen SecureCRT test tab"],["connector_verify_target","Confirm idle and authorize the probe"],["connector_exec","Read the kernel on the same tab"]],
      prompt:"Check the target, then show the kernel on this test tab.",output:["Target matches the approved identity","sent = true     exit_code = 0","Linux"]},
    {tab:"Account changed",label:"Blocked",kind:"warn",result:"Check the original window and pending input. Authorize a new probe before proceeding.",
      steps:[["connector_verify_target","Check the approved host and account"],["connector_read_screen","The original frame has changed"],["connector_exec","The previous proof has expired"]],
      prompt:"I switched accounts. Continue the previous check.",output:["verification_expired","sent = false","No inspection command was sent"]},
    {tab:"Late receipt",label:"Recovered",kind:"ok",result:"Here the original job completed. If it stays unknown, inspect that job and preserve its state.",
      steps:[["connector_exec","Sent, but the response wait elapsed"],["connector_get_status","Look up the same job in its process"],["connector_read","Continue from the returned byte cursor"]],
      prompt:"The result never came back. Check its progress.",output:["state = completed","sent = true     exit_code = 0","Original output, no resubmission"]},
  ],
  tools:"Explore all 24 tools", demoLink:"Verification and recovery",
  install:"Choose your platform",installIntro:"Download the ZIP for your architecture. Verify its checksum and extract it to a fresh directory.",system:"Operating system",
  packages:[
    {title:"Windows",heading:"SecureCRT or Xshell",targets:[["windows","Windows x64"]],steps:[
      "Open <code>Start.cmd</code>. For Codex choose 1 for SecureCRT or 2 for Xshell. Other clients use 4 to initialize only.",
      "Choose only authorized idle windows. Handle login and security prompts yourself. Use 7 to check versions and bridge status.",
      "Reload the MCP client. Check <code>connector_doctor</code> and use <code>connector_list</code> to select a target."
    ]},
    {title:"macOS",heading:"Native SecureCRT bridge",targets:[["arm","Apple silicon"],["intel","Intel"]],steps:[
      "For Codex, run <code>./securecrt-mcp install</code> from the extracted folder. For other clients use <code>./securecrt-mcp init</code>.",
      "Find <code>mcp-securecrt.py</code> with <code>./securecrt-mcp paths</code>. Check the Python engine and load it from Script → Run on an authorized idle window.",
      "Complete client registration, reload MCP and check <code>connector_doctor</code> and <code>connector_list</code>."
    ]},
    {title:"Linux",heading:"Explicit OpenSSH connections",targets:[["linux","Linux x64"]],steps:[
      "Check system OpenSSH and host key policy. On Linux, OpenSSH opens a separate connection. Desktop tab reuse is unavailable.",
      "For Codex run <code>./securecrt-mcp install</code>. Other clients use <code>./securecrt-mcp init</code> and register <code>serve</code> separately.",
      "Run <code>./securecrt-mcp doctor --backend openssh</code> to check the local client. Request approval before connecting to the chosen destination."
    ]},
  ],
  guide:"Installation guide",sums:"Checksums",all:"All releases",zip:"Download",checksum:"Copy SHA-256",
  agent:"Prefer an AI-assisted setup?",agentBody:"Review the prompt, then share it with an assistant that can use local tools.",copy:"Copy prompt",copied:"Copied",denied:"Copy unavailable. Select and copy the text manually.",preview:"Review setup prompt",
  faq:"Common questions",questions:[
    ["Do I need to share passwords or private keys?","Desktop bridges reuse your login. Handle passwords, MFA and host key prompts yourself. OpenSSH opens a new connection through your system client. Screens and outputs returned by tools may reach your AI client or model provider. Keep them within the approved scope."],
    ["Can I run a batch or transfer a script?","Run up to 20 sequential commands on one target. Multi-target checks use fixed read-only templates on up to eight individually verified SecureCRT tabs, with at most four in parallel. Inline scripts use restricted shell or Python syntax. Text transfers require an explicitly selected OpenSSH exec connection and private directory. Uploading never executes a file."],
    ["Which combinations are supported?","Use SecureCRT or Xshell on Windows and the native SecureCRT Python adapter on macOS. OpenSSH is an explicit option on all three systems. Xshell exposes its current session and verifiable named sessions. A client allowlist may limit the tools available."],
    ["How do I check the host after a jump?","On an idle POSIX tab in SecureCRT, explicitly authorize a host, user and environment check. Use the resulting proof once. Prompts and shell output can be forged, and a reconnect between samples can go unnoticed. Keep SSH host key checks enabled."],
    ["Why does an old script still appear after upgrading?","Installation leaves existing processes running. Review pending work in the original client. When idle, stop old bridges one by one, load the new entries and reload the client. Handle elevated windows at their original privilege level, then rediscover and rebind."],
  ],
  evidence:"Tests and limits", security:"Security", source:"Source", top:"Back to top", project:"Independent open-source project. Unaffiliated with terminal vendors.",
};
module.exports = {zh, en};
