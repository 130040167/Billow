/**
 * Bilingual UI copy (Chinese -> English) for R1–R12 minimal UI upgrade &
 * competitive parity features:
 * - R1–R3: Home live summary & quick retest, Proxies adaptive grid, TCPing & batch bandwidth test
 * - R4–R5: Profiles metadata, blank/template creation, Connections multi-dim aggregation & columns
 * - R6, R9: Rules quick-create, Logs kernel level & exclude filter, Resources update-all, visual providers & curated rule packs
 * - R7–R8: Settings consolidation, Desktop Diagnostics workbench, CommandPalette prefixes, standalone desktop Apps routing, on-demand feature unlock
 * - R10–R12: Batch bandwidth queue & TCPing settings, multi-rule network scenes, External Controller
 */
const minimalUpgradeMessages: Record<string, string> = {
  '回滚前工作区状态': 'Workspace before rollback',
  // App & Navigation (R7, R8)
  '已开启 Tailscale 并进入设置': 'Enabled Tailscale and opened Settings',

  // AddProfileDialog (R4, R8)
  '空白配置': 'Blank profile',
  '标准分流模板': 'Standard routing template',
  '已创建本地配置 {0}': 'Created local profile {0}',
  '配置别名（可选）': 'Profile alias (optional)',
  '留空使用订阅默认名称': 'Leave blank to use the subscription default name',
  '将自动启用自建节点功能，并转入导入预填内容。': 'Custom Nodes will be enabled automatically and prefilled for import.',
  '启用并导入自建节点': 'Enable & import custom nodes',
  '或新建本地配置': 'Or create a local profile',
  '例如：自定义配置': 'e.g. Custom profile',
  '初始模板': 'Starter template',
  '新建本地配置': 'New local profile',

  // BackupSection (R7)
  '手动备份加密': 'Manual backup encryption',
  '同时作用于「本地导出」与「WebDAV 手动上传」；口令仅在本次会话内存中使用，与自动同步口令相互独立':
    'Applies to both Local Export and WebDAV Manual Upload; passphrase stays in memory for this session only and is separate from auto-sync',
  '（受「手动备份加密」开关控制）': '(controlled by Manual backup encryption)',
  '开启加密': 'Turn on encryption',
  '手动上传已启用加密（共用「手动备份加密」口令，与自动同步口令独立）':
    'Manual upload is encrypted (shares the Manual backup encryption passphrase, separate from auto-sync)',
  '手动上传已启用加密，请先在「手动备份加密」处填写并确认口令':
    'Manual upload encryption is on; enter and confirm the passphrase under Manual backup encryption first',
  '独立于手动备份加密口令': 'Separate from the manual backup passphrase',

  // BandwidthTestDialog (R7, R8, R10)
  '测指定节点需要先开启「允许按节点检测」，开启后不会改变当前选择':
    'Testing a specific node requires "Allow per-node probing"; enabling it does not change your current selection',
  '开启节点探针并继续': 'Enable node probe & continue',
  '按代理组快速填充…': 'Quick-fill from group…',
  '未找到包含节点「{0}」的策略组': 'No proxy group contains node "{0}"',
  '按代理组填充': 'Fill from proxy group',
  '已选 {0} 个节点': '{0} nodes selected',
  '还没有连接，连接后才能批量测速': 'Not connected. Connect first to run a batch speed test',
  '批量测速需要开启「允许按节点检测」，开启后不会改变当前选中节点':
    'Batch speed testing requires "Allow per-node probing"; enabling it does not change your selected node',
  '开始批量测速': 'Start batch test',
  '取消队列': 'Cancel queue',
  '后台继续': 'Continue in background',
  '单节点上限 {0} / {1} 秒 · 总上限 {2}': 'Per-node cap {0} / {1}s · Total cap {2}',
  '正在测速：{0}': 'Testing: {0}',
  '批量测速已取消': 'Batch speed test cancelled',
  '已达总流量上限，其余节点已跳过': 'Total traffic cap reached; remaining nodes skipped',
  '批量测速已完成': 'Batch speed test finished',
  '平均下行': 'Avg down',
  '选用': 'Use',

  // CommandPalette (R7)
  '常用动作': 'Quick actions',
  '搜索页面、设置、节点或动作（> 动作 / @ 节点 / # 设置）':
    'Search pages, settings, nodes or actions (> actions / @ nodes / # settings)',
  '> 动作 · @ 节点 · # 设置': '> actions · @ nodes · # settings',

  // DnsQueryDialog (R7)
  '当前未连接内核，对照模式中的代理 / 内核解析将不可用；连接后可完整对照':
    'Kernel is disconnected, so Proxy / Kernel lookup in comparison mode is unavailable; connect for full comparison',
  'A / AAAA 对照存在差异': 'A / AAAA comparison differs',
  'A / AAAA 对照结果一致': 'A / AAAA comparison matches',
  '查询成功（NOERROR），但没有返回 A / AAAA 记录。': 'Query succeeded (NOERROR), but no A / AAAA records were returned.',

  // ExitIpSheet (R8)
  '显示 IP 类型与纯净度详情': 'Show IP type & purity details',

  // NodePickerModal & Home & Proxies TCPing (R10)
  'TCPing 握手延迟：{0}': 'TCPing handshake latency: {0}',

  // SnapshotsModal (R9)
  '保存规则集/代理集前': 'Before saving rule/proxy providers',

  // Settings Catalog (R7, R8, R10, R11, R12)
  '浏览运行中进程与已安装应用，按进程名或路径排除直连或仅代理指定应用':
    'Browse running processes and installed apps, and bypass or proxy selected entries by name or path',
  '网络场景自动化': 'Network Scene Automation',
  '按 Wi-Fi SSID、蜂窝或有线网络按顺序自动切换配置、模式、节点或断开代理':
    'Automatically switch profile, mode, node, or disconnect in rule order by Wi-Fi SSID, cellular, or wired network',
  '延迟测速模式': 'Latency test mode',
  '选择 HTTP 测速、TCPing 握手或 HTTP 失败自动回退 TCPing':
    'Choose HTTP test, TCPing handshake, or HTTP with automatic TCPing fallback',
  '测速并发数': 'Test concurrency',
  '同时测速的节点数量（1–32）': 'Number of nodes tested in parallel (1–32)',
  '单代理组测速地址': 'Per-group test URLs',
  '为指定代理组覆盖全局测速 URL': 'Override the global test URL for specific proxy groups',
  '外置控制接口': 'External Controller',
  '按需开放 Clash / Mihomo 控制 API，供 Zashboard、MetaCubeXD 等第三方面板连接':
    'Optionally expose the Clash / Mihomo control API for external dashboards like Zashboard and MetaCubeXD',

  // Store toasts (R8, R9)
  '已保存规则集与代理集': 'Rule & proxy providers saved',
  '已启用精选规则包': 'Curated rule pack enabled',
  '已移除精选规则包': 'Curated rule pack removed',
  '已开启节点探针': 'Node probe enabled',

  // AppsView (R7, R8)
  '运行中进程': 'Running processes',
  '已安装应用': 'Installed apps',
  '请输入进程名或完整路径': 'Enter a process name or full path',
  '进程名称或路径不能包含逗号或括号': 'Process name or path cannot contain commas or parentheses',
  '刷新运行中进程': 'Refresh running processes',
  '重新扫描已安装应用': 'Rescan installed apps',
  '清空已选规则': 'Clear selected rules',
  '国内常用应用': 'Common China apps',
  'Google 服务': 'Google services',
  '常见浏览器': 'Common browsers',
  '未在已安装应用中找到匹配的「{0}」': 'No installed apps matched "{0}"',
  '已取消勾选 {0} 个「{1}」': 'Unchecked {0} "{1}" apps',
  '已勾选 {0} 个「{1}」': 'Checked {0} "{1}" apps',
  '启用应用 / 进程分流': 'Enable app / process routing',
  '仅代理 {0} 项': 'Proxy only {0}',
  '绕过 {0} 项': 'Bypass {0}',
  'TUN 模式下可按进程名/路径精确分流全部应用流量；仅开启系统代理时，仅对遵循系统代理的应用生效且需开启进程匹配。Billow 与内核进程会自动排除以防回环。':
    'In TUN mode, all traffic can be routed by process name or path. With System Proxy only, rules apply only to apps using the system proxy when process matching is enabled. Billow and kernel processes are excluded automatically to prevent loops.',
  '启用应用分流': 'Enable app routing',
  '分流模式': 'Routing mode',
  '浏览来源': 'Browse source',
  '手动添加进程名或完整路径（例如 curl 或 /Applications/WeChat.app）':
    'Add a process name or full path manually (e.g. curl or /Applications/WeChat.app)',
  '手动添加进程名或完整路径': 'Add process name or full path',
  '筛选已安装应用或进程名': 'Filter installed apps or process names',
  '筛选运行中进程或路径': 'Filter running processes or paths',
  '搜索进程或应用': 'Search processes or apps',
  '正在读取运行中进程…': 'Loading running processes…',
  '未找到匹配的运行中进程': 'No matching running processes found',
  '当前系统暂不支持扫描已安装应用，可切换到「运行中进程」或手动输入路径。':
    'Scanning installed apps is not supported on this OS. Switch to Running processes or enter a path manually.',
  '正在扫描本机已安装应用…': 'Scanning installed apps…',
  '未找到匹配的已安装应用': 'No matching installed apps found',
  '预览模式未生效，确认后将应用并重连 VPN': 'Preview mode not applied yet; confirm to apply and reconnect VPN',
  '应用模式': 'Apply mode',

  // ConnectionsView (R5)
  '源/目标 IP': 'Source / Dest IP',
  '协议类型': 'Protocol',
  '实时速度': 'Live speed',
  '按节点': 'By node',
  '按规则': 'By rule',
  '无规则': 'No rule',
  '节点 / 出站': 'Node / Outbound',
  '搜索（-排除 /正则/）': 'Search (-exclude /regex/)',
  '搜索连接（支持 -排除 /正则/）': 'Search connections (-exclude /regex/)',
  '退出多选': 'Exit select',
  '多选批量关闭': 'Multi-select close',
  '多选': 'Select',
  '显示列': 'Columns',
  '选择显示列': 'Choose visible columns',
  '列': 'Cols',
  '筛选 {0} / {1} 活跃': '{0} / {1} active',
  '{0} 活跃': '{0} active',
  '筛选 {0} / {1} 已关闭': '{0} / {1} closed',
  '{0} 已关闭': '{0} closed',
  '累计': 'Total',
  '当前下钻筛选': 'Active drill-down filter',
  '批量关闭连接': 'Batch close connections',
  '关闭已选': 'Close selected',

  // DiagnosticsView (R7)
  '解析域名与直连 / 代理对照': 'Resolve domains and compare Direct vs Proxy',
  '当前出口、归属地与纯净度': 'Current exit IP, location and purity',
  'ChatGPT、Netflix 等服务解锁状态': 'Check unlock status for ChatGPT, Netflix and more',
  '单目标与批量节点下载 / 上传测速': 'Single-target and batch node download / upload speed test',
  '按日 / 周 / 月查看用量与洞察': 'Daily, weekly and monthly usage and insights',

  // HomeView (R2)
  '重测当前节点延迟': 'Retest current node latency',
  '查看实时连接': 'View active connections',
  '{0} 个活跃连接': '{0} active connections',
  '测试「{0}」延迟': 'Test "{0}" latency',
  '切换': 'Switch',

  // LogsView (R6)
  '内核输出': 'Kernel level',
  '搜索日志（支持 -排除词）': 'Search logs (-exclude)',

  // ProfilesView (R4)
  '组合': 'Composite',
  '尚未更新': 'Never updated',
  '规则 {0}': '{0} rules',

  // ProxiesView (R3, R8, R10)
  'HTTP 回退 TCPing': 'HTTP -> TCPing',
  '批量带宽测速 ({0})': 'Batch speed test ({0})',
  'HTTP 失败自动回退 TCPing': 'HTTP with TCPing fallback',
  '测速配置：{0} · {1}': 'Test config: {0} · {1}',
  '需开启节点探针': 'Requires node probe',
  '该组批量带宽测速': 'Batch speed test this group',
  '修改该组测速 URL': 'Edit group test URL',
  '自定义该组测速 URL': 'Custom group test URL',
  '批量带宽测速': 'Batch speed test',
  '测速模式与 URL': 'Test mode & URL',
  '隐藏自动策略组': 'Hide auto groups',
  '显示 {0} 个自动策略组': 'Show {0} auto groups',
  '自动组': 'Auto groups',
  '视图切换': 'Switch view',
  '点选节点加入批量带宽测速队列 · 已选 {0} 个': 'Click nodes to queue for batch speed test · {0} selected',
  '选当前组': 'Select group',
  '{0} 更多操作': 'More actions for {0}',
  '开启节点探针': 'Enable node probe',
  '启用后立即继续当前检测': 'Enable now and continue the current check',
  '按节点进行服务解锁检测或带宽测速需要先开启节点探针。开启后会在本地配置中注入探测监听并重载内核，不会改变你当前选中的代理节点。':
    'Per-node unlock checks and speed tests require the node probe. Enabling it adds a local probe listener and reloads the kernel without changing your selected node.',
  '在代理页直接调整延迟测速方式与测试地址': 'Adjust latency test mode and URL directly from Proxies',
  '测速模式': 'Test mode',
  '全局测速 URL': 'Global test URL',
  '单组自定义测速 URL（可选）': 'Per-group custom test URL (optional)',
  '选择代理组': 'Select proxy group',
  '留空使用全局测速 URL': 'Leave blank to use the global test URL',

  // ResourcesView & Visual Providers & Curated Packs (R6, R9)
  '全部更新完成，有 {0} 项失败，可点击重试': 'Update all finished with {0} failures; click to retry',
  '已更新全部代理集、规则集与 GEO 数据库': 'Updated all proxy providers, rule providers and GEO databases',
  '全部失败项已重试成功': 'All failed items succeeded on retry',
  '重试完成，仍有 {0} 项失败': 'Retry finished with {0} remaining failures',
  '默认代理组': 'Default proxy group',
  '请填写有效的规则集名称（不可为空或包含逗号）': 'Enter a valid rule provider name (non-empty, no commas)',
  '规则集名称「{0}」已存在，请使用唯一名称': 'Rule provider "{0}" already exists; use a unique name',
  '请填写合法的 http(s) 规则集 URL': 'Enter a valid http(s) rule provider URL',
  'MRS 格式仅支持 domain 或 ipcidr 行为，请改选 YAML 或 TEXT':
    'MRS format only supports domain or ipcidr behavior; choose YAML or TEXT instead',
  '请选择或填写目标路由策略': 'Select or enter a target routing policy',
  '请填写有效的代理集名称（不可为空或包含逗号）': 'Enter a valid proxy provider name (non-empty, no commas)',
  '代理集名称不能使用保留名 default': 'Proxy provider name cannot use the reserved name "default"',
  '代理集名称「{0}」已存在，请使用唯一名称': 'Proxy provider "{0}" already exists; use a unique name',
  '请填写合法的 http(s) 代理集 URL': 'Enter a valid http(s) proxy provider URL',
  '请填写合法的 http(s) 健康检查 URL': 'Enter a valid http(s) health-check URL',
  '保存规则集失败，请检查配置': 'Could not save rule provider; check your settings',
  '保存代理集失败，请检查配置': 'Could not save proxy provider; check your settings',
  '全部更新完成，有 {0} 项资源更新失败。': 'Update all finished with {0} failed resources.',
  '重试全部失败项': 'Retry all failed',
  '有 {0} 个自定义提供者配置存在告警，已安全跳过：{1}':
    '{0} custom provider entries had warnings and were safely skipped: {1}',
  '自定义规则集与代理集': 'Custom Rule & Proxy Providers',
  '精选规则包': 'Curated Rule Packs',
  '添加规则集': 'Add rule set',
  '添加代理集': 'Add proxy provider',
  '无需手写 YAML，可视化添加远程规则集与外部代理集，或一键启用内置精选规则包；订阅更新后自动保留。':
    'Add remote rule sets and proxy providers visually or enable curated rule packs in one click—preserved across subscription updates.',
  '每 {0} 秒': 'Every {0}s',
  '启用规则集 {0}': 'Enable rule set {0}',
  '编辑规则集': 'Edit rule set',
  '编辑规则集 {0}': 'Edit rule set {0}',
  '删除规则集': 'Delete rule set',
  '删除规则集 {0}': 'Delete rule set {0}',
  '筛选：{0}': 'Filter: {0}',
  '启用代理集 {0}': 'Enable proxy provider {0}',
  '编辑代理集': 'Edit proxy provider',
  '编辑代理集 {0}': 'Edit proxy provider {0}',
  '删除代理集': 'Delete proxy provider',
  '删除代理集 {0}': 'Delete proxy provider {0}',
  '更新与加载': 'Update & loading',
  '测试节点延迟': 'Test node latency',
  '测试 {0} 延迟': 'Test {0} latency',
  '查看节点详情': 'View node details',
  '查看 {0} 详情': 'View {0} details',
  '内置透明开源规则集清单，勾选路由策略即可一键生效，订阅更新后自动保留':
    'Built-in open-source rule set catalog—pick a routing policy to enable in one click, preserved across subscription updates',
  '正在载入精选规则包…': 'Loading curated rule packs…',
  '{0} 个规则集': '{0} rule sets',
  '{0} 路由策略': '{0} routing policy',
  '更新策略': 'Update policy',
  '一键启用': 'Enable',
  '编辑自定义规则集': 'Edit custom rule set',
  '添加自定义规则集': 'Add custom rule set',
  '规则集名称': 'Rule set name',
  '例如：my-ai-rules': 'e.g. my-ai-rules',
  '目标路由策略': 'Target routing policy',
  '输入策略组名或 DIRECT / REJECT': 'Enter a proxy group or DIRECT / REJECT',
  '远程规则集 URL': 'Remote rule set URL',
  '行为类型': 'Behavior',
  '文件格式': 'Format',
  '更新间隔（秒）': 'Update interval (seconds)',
  '用途说明': 'Description',
  '跳过 DNS 解析（no-resolve）': 'Skip DNS resolution (no-resolve)',
  '跳过 DNS 解析': 'Skip DNS resolution',
  '编辑自定义代理集': 'Edit custom proxy provider',
  '添加自定义代理集': 'Add custom proxy provider',
  '代理集名称': 'Proxy provider name',
  '例如：backup-airport': 'e.g. backup-provider',
  '远程代理集订阅 URL': 'Remote proxy provider URL',
  '启用健康检查': 'Enable health check',
  '健康检查 URL': 'Health check URL',
  '检查间隔（秒）': 'Check interval (seconds)',
  '包含过滤词（正则，可选）': 'Include filter (regex, optional)',
  '排除过滤词（正则，可选）': 'Exclude filter (regex, optional)',
  '节点名前缀（可选）': 'Node name prefix (optional)',
  '例如：[备用] ': 'e.g. [Backup] ',
  '注入到策略组（留空则注入默认手动策略组）': 'Inject into proxy groups (leave blank for default manual group)',

  // Curated rule pack metadata from backend/demo (R9)
  '每 24 小时自动更新（MRS 二进制规则集）': 'Auto-updates every 24h (MRS binary rule set)',
  '广告拦截': 'Ad Blocking',
  '拦截常见广告、追踪器与恶意弹窗域名': 'Blocks common ad, tracker, and malicious popup domains',
  'AI 服务': 'AI Services',
  'OpenAI、Claude、Gemini、Perplexity 等海外 AI 服务域名': 'OpenAI, Claude, Gemini, Perplexity and other AI services',
  '常见流媒体': 'Streaming Media',
  'Netflix、YouTube、Disney+ 等主流海外流媒体平台': 'Netflix, YouTube, Disney+ and major streaming platforms',
  'Apple iCloud/App Store 与 Microsoft 常见服务域名': 'Apple iCloud / App Store and common Microsoft domains',
  '国内直连': 'China Direct',
  '中国大陆常用域名与 IP 段直连分流': 'Direct routing for mainland China domains and IP ranges',

  // RulesView (R6)
  '恢复已禁用规则失败：{0}': 'Could not restore disabled rules: {0}',
  '为此目标新建分流规则': 'Create routing rule for this target',
  '临时禁用，重启后恢复': 'Temporarily disabled; restored on restart',
  '内核内置规则，不可禁用': 'Built-in kernel rule; cannot be disabled',

  // DnsPane (R7)
  '上游与回退': 'Upstream & fallback',
  '缓存与监听': 'Cache & listener',

  // KernelPane External Controller (R12)
  '仅本机（127.0.0.1）': 'Localhost only (127.0.0.1)',
  '局域网（0.0.0.0）': 'LAN (0.0.0.0)',
  '端口必须是 1–65535 的整数': 'Port must be an integer between 1 and 65535',
  '开放至局域网（非 127.0.0.1）时必须设置非空密钥 Secret':
    'A non-empty Secret is required when binding beyond 127.0.0.1 (LAN)',
  '已复制外置控制 API 地址': 'Copied external controller API URL',
  '已复制控制接口密钥': 'Copied controller secret',
  '已复制 Zashboard 快捷连接链接': 'Copied Zashboard quick-connect link',
  '已复制 MetaCubeXD 快捷连接链接': 'Copied MetaCubeXD quick-connect link',
  '已开放控制端点（变更监听地址或端口需重启内核）':
    'Control endpoint exposed (changing bind address or port requires a kernel restart)',
  '默认关闭且仅限内部回环；开启后可接入 Zashboard / MetaCubeXD 等面板':
    'Off by default and loopback-only; enable to connect Zashboard, MetaCubeXD, or CLI tools',
  '启用外置控制接口': 'Enable External Controller',
  '外置控制监听地址': 'Controller bind address',
  '绑定 0.0.0.0 会向局域网暴露控制 API，必须设置强密钥 Secret 以防止未授权访问。':
    'Binding to 0.0.0.0 exposes the control API to your LAN. Set a strong Secret to prevent unauthorized access.',
  '外置控制端口': 'Controller port',
  '访问密钥（Secret）': 'Access Secret',
  '局域网监听必填': 'Required for LAN access',
  '推荐设置密钥': 'Recommended',
  '访问密钥': 'Access secret',
  '隐藏密钥': 'Hide secret',
  '显示密钥': 'Show secret',
  '生成': 'Generate',
  '保存配置': 'Save',
  '复制 API 地址': 'Copy API URL',
  '复制 Secret': 'Copy Secret',
  '复制 Zashboard 链接': 'Copy Zashboard link',

  // NodesPane (R10)
  '向测速地址发起 HTTP 请求测量端到端延迟（默认）':
    'Send an HTTP request to the test URL to measure end-to-end latency (default)',
  '直接测量到节点端口的 TCP 握手延迟，适合 HTTP 测速受限时':
    'Measure TCP handshake latency directly to the node port when HTTP testing is blocked',
  '优先使用 HTTP 测速，失败时自动回退到 TCPing 握手测速':
    'Prefer HTTP testing and automatically fall back to TCPing handshake on failure',
  '测速并发数必须是 1–32 的整数，留空使用默认值 16':
    'Test concurrency must be an integer from 1 to 32; leave blank for the default of 16',
  '请选择或输入代理组名称': 'Select or enter a proxy group name',
  '代理组名称不能为空': 'Proxy group name cannot be empty',
  '「{0}」的测速地址必须是有效的 http:// 或 https:// 网址':
    'Test URL for "{0}" must be a valid http:// or https:// URL',
  '同时测速的节点数（1–32），留空默认 16': 'Nodes tested in parallel (1–32); leave blank for default 16',
  '为特定流媒体或 AI 代理组覆盖全局测速 URL': 'Override the global test URL for streaming or AI groups',
  '{0} 组': '{0} groups',
  '跟随全局': 'Use global',
  '覆盖指定代理组的 HTTP 测速地址，留空或移除则恢复全局测速地址':
    'Override the HTTP test URL for a group; leave blank or remove to restore the global URL',
  '代理组名称': 'Proxy group name',
  '尚未配置单代理组测速地址，所有代理组均使用全局测速地址':
    'No per-group test URLs configured; all groups use the global test URL',

  // TunPane (R8)
  '仅代理（未选）': 'Proxy only (none)',
  '绕过（未选）': 'Bypass (none)',
  '按已安装应用、运行中进程或路径分流；自动排除 Billow 和内核进程':
    'Route by installed app, running process, or path; Billow and kernel processes are excluded automatically',
  '管理应用分流': 'Manage app routing',
  '选择已安装应用、运行中进程或手动添加路径规则':
    'Choose installed apps, running processes, or manual path rules',

  // WifiSceneSection (R11)
  '已保存 {0} 条规则': 'Saved {0} rules',
  '读取当前 Wi-Fi 名称（SSID）需要定位权限，仅在开启场景自动化时按需申请':
    'Reading the current Wi-Fi SSID requires location permission, requested only when Scene Automation is enabled',
  '蜂窝网络': 'Cellular',
  '有线网络': 'Wired',
  '无网络': 'No network',
  '指定 Wi-Fi': 'Specific Wi-Fi',
  '默认回退': 'Default fallback',
  '规则模式': 'Rule mode',
  '全局模式': 'Global mode',
  '未填写 Wi-Fi': 'No Wi-Fi set',
  '断开代理': 'Disconnect proxy',
  '切配置：{0}': 'Profile: {0}',
  '未配置动作': 'No action configured',
  '信任 Wi-Fi': 'Trusted Wi-Fi',
  '保持当前配置': 'Keep current profile',
  '保持当前模式': 'Keep current mode',
  '请至少添加一个 Wi-Fi 名称（SSID）': 'Add at least one Wi-Fi name (SSID)',
  '请至少配置一个触发动作（切换配置、模式、节点或断开代理）':
    'Configure at least one action (profile, mode, node, or disconnect)',
  '启用场景自动化': 'Enable scene automation',
  '已触发规则：{0}': 'Triggered rule: {0}',
  '当前网络：': 'Current network:',
  '刷新当前网络状态': 'Refresh network state',
  '已手动切换，离开当前场景前不再自动调整': 'Manual override active until you leave this network',
  '场景规则（按顺序匹配第一条）': 'Scene rules (first match wins)',
  '新建规则': 'New rule',
  '生效中': 'Active',
  '添加受信任的网络或新建场景规则后生效': 'Add a trusted network or create a scene rule to activate',
  '编辑场景规则': 'Edit scene rule',
  '新建场景规则': 'New scene rule',
  '按列表顺序匹配，离开匹配网络后恢复进入前状态':
    'Matched in list order; previous state is restored when leaving the matched network',
  '规则名称': 'Rule name',
  '例如：公司网络 / 家庭 Wi-Fi': 'e.g. Office / Home Wi-Fi',
  '触发条件': 'Trigger condition',
  '匹配 Wi-Fi（SSID）': 'Match Wi-Fi (SSID)',
  '输入 Wi-Fi 名称': 'Enter Wi-Fi name',
  '当前 Wi-Fi': 'Current Wi-Fi',
  '断开代理连接': 'Disconnect proxy',
  '触发时暂停接管，离开后自动重连': 'Pause proxy when matched and reconnect when leaving',
  '切换配置（可选）': 'Switch profile (optional)',
  '切换出站模式（可选）': 'Switch outbound mode (optional)',
  '切换出站模式': 'Switch outbound mode',
  '指定代理组节点（可选）': 'Select group node (optional)',
  '选择节点': 'Select node',
  '目标节点': 'Target node',
  'iOS 版为免去定位与 Wi-Fi 额外签名权限（便于仅用 Network Extensions + App Groups 重签），仅通过系统原生 NEOnDemandRule 支持按指定 Wi-Fi SSID 自动断开或离开后重连，不支持在应用内按网络条件自动切换订阅配置、出站模式或代理组节点。':
    'To avoid extra Location and Wi-Fi entitlements on iOS (keeping resigning limited to Network Extensions + App Groups), iOS only supports native NEOnDemandRule Wi-Fi SSID disconnect/reconnect and cannot auto-switch profiles, modes, or proxy group nodes in-app.',
}

export default minimalUpgradeMessages
