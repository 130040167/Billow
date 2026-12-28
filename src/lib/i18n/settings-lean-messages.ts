/** Settings copy after the site-wide reduction (2026-12-28, R7). */
const settingsLeanMessages: Record<string, string> = {
  // General
  '启动与窗口': 'Startup & window',
  '界面与功能': 'Interface & features',
  '关闭后停用并隐藏入口': 'Turning this off disables and hides it',
  '开启后在首页和设置中显示': 'Shown on Home and in Settings when on',

  // Appearance & home
  '当前为{0}': 'Currently {0}',
  '连接或切换节点时查询 ip.sb（备用 ipinfo.io）': 'Queries ip.sb (fallback ipinfo.io) when you connect or switch nodes',
  '仅存于本机，保留 {0} 天': 'Stored only on this device for {0} days',

  // System proxy
  '终端代理命令': 'Terminal proxy command',
  '复制可在终端执行的代理环境变量': 'Copies proxy environment variables to run in a terminal',
  '被其他程序改动时自动恢复': 'Restores it when another program changes it',
  '系统代理守卫、代理主机与 UWP 工具': 'System proxy guard, proxy host and UWP tool',
  '系统代理守卫与代理主机': 'System proxy guard and proxy host',

  // TUN
  '首次开启需系统授权': 'The first start needs system permission',
  '跟随配置，未指定时由内核决定（新版为 Mips）': 'Follows the profile; when unset the kernel decides (Mips on current versions)',
  '安装后开启 TUN 无需 UAC 授权': 'Once installed, TUN starts without a UAC prompt',
  '关闭后需手动配置路由': 'Routes need manual setup when off',
  '内置用户态 IP 协议栈': 'Built-in user-space IP stack',
  '关闭后可能造成流量回环': 'Turning this off can cause traffic loops',
  '需以 utun 开头': 'Must start with utun',
  '路由、协议栈、DNS 劫持与网卡': 'Routes, stack, DNS hijack and interface',
  'TUN 模式下对全部应用生效；仅开启系统代理时，只对遵循系统代理的应用生效，且需开启进程匹配。Billow 与内核进程自动排除。':
    'Applies to every app in TUN mode. With only the system proxy on, it covers apps that follow the system proxy and needs process matching. Billow and kernel processes are always excluded.',

  // Network & DNS
  '允许同网设备使用本机代理': 'Lets devices on the same network use this proxy',
  '按所在网络自动切换配置、模式或节点': 'Switches profile, mode or node based on the current network',
  'DNS 设置在开启覆写或 TUN 兜底时生效': 'DNS settings apply when the override or TUN fallback is on',
  '仅填 IP': 'IP addresses only',
  '不要与本地网络冲突': 'Must not overlap your local network',
  '留空不启用': 'Leave empty to disable',

  // Nodes
  '已有连接会中断': 'Existing connections are dropped',
  '1–32，留空为 16': '1–32, 16 when empty',
  '跳过证书验证、明文传输或弱加密': 'Skipped certificate checks, plaintext or weak ciphers',
  '重连后生效，会在本机开启隐藏探测端口': 'Applies after reconnecting and opens a hidden local probe port',
  '测速细节与节点检测': 'Test details and node checks',

  // Kernel
  '按配置（{0}）': 'Profile ({0})',
  '日志级别与外置控制接口': 'Log level and external controller',
  '日志级别与恢复默认': 'Log level and restore defaults',
  '变更监听地址或端口需重启内核': 'Changing the address or port needs a kernel restart',
  '供 Zashboard、MetaCubeXD 等面板连接': 'For panels such as Zashboard and MetaCubeXD',
  '当前没有覆盖项': 'Nothing is overridden',

  // Backup
  '作用于本地导出与 WebDAV 手动上传；口令仅本次会话有效，不用于自动同步':
    'Covers local exports and manual WebDAV uploads. The passphrase lasts for this session and is not used by auto-sync',
  '自动同步': 'Auto-sync',
}

export default settingsLeanMessages
