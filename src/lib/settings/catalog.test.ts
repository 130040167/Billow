import { afterEach, describe, expect, it } from 'vitest'
import { applyLocale } from '../i18n'
import { resolveSettingsTab } from '../store'
import {
  categoryOf,
  groupedCategories,
  paneOf,
  searchSettings,
  SETTINGS_CATEGORIES,
  SETTINGS_INDEX,
  SETTINGS_PANES,
  type PlatformContext,
} from './catalog'

const CONTEXTS: Record<string, PlatformContext> = {
  android: { android: true, windows: false, linux: false, mac: false, compact: true, tailscaleEnabled: true },
  ios: { android: false, ios: true, windows: false, linux: false, mac: false, compact: true, edition: 'rust', tailscaleEnabled: true },
  macPacketTunnel: { android: false, packetTunnel: true, windows: false, linux: false, mac: true, tailscaleEnabled: true },
  mac: { android: false, windows: false, linux: false, mac: true, debugLogging: false, tailscaleEnabled: true },
  windows: { android: false, windows: true, linux: false, mac: false, autostartAvailable: false, tailscaleEnabled: true },
  linuxRust: { android: false, windows: false, linux: true, mac: false, edition: 'rust', debugLogging: true, tailscaleEnabled: true },
}

const DESKTOP_TAKEOVER_ONLY = [
  'system-proxy', 'proxy-guard', 'proxy-mode', 'pac-script', 'proxy-host', 'proxy-bypass',
  'tun', 'tun-stack', 'tun-auto-route', 'tun-strict-route', 'tun-auto-detect',
  'tun-device', 'tun-route-include', 'kill-switch', 'uwp', 'win-service', 'tun-linux-auth', 'copy-proxy-env',
]
const APPLE_TUNNEL_SHARED = ['tun-dns-hijack', 'tun-mtu', 'tun-route-exclude']
const DESKTOP_ONLY = ['shortcuts', 'density', 'autostart', 'silent-start', 'close-to-tray', 'release-ui', 'tray-speed', 'extra-ports', 'keep-alive', 'process-mode', 'desktop-app-split', 'external-controller']

/** Rows hidden per platform: Android hides all TUN/desktop rows, while iOS and macOS Packet Tunnel expose Apple tunnel tuning (R6). */
const HIDDEN_BY_PLATFORM: Record<string, string[]> = {
  android: [...DESKTOP_ONLY, ...DESKTOP_TAKEOVER_ONLY, ...APPLE_TUNNEL_SHARED],
  ios: ['kernel-channel', 'kernel-update', ...DESKTOP_ONLY, ...DESKTOP_TAKEOVER_ONLY],
  macPacketTunnel: [...DESKTOP_TAKEOVER_ONLY, 'process-mode'],
  mac: ['kill-switch-vpn', 'kernel-gc', 'uwp', 'win-service', 'tun-linux-auth'],
  windows: ['kill-switch-vpn', 'autostart', 'silent-start', 'tray-speed', 'tun-linux-auth'],
  linuxRust: ['kill-switch-vpn', 'kernel-channel', 'kernel-update', 'tray-speed', 'uwp', 'win-service'],
}

/** Whether a row is reachable: its page, its pane and the row itself all exist on the platform. */
function reachable(id: string, ctx: PlatformContext): boolean {
  const entry = SETTINGS_INDEX.find((item) => item.id === id)!
  const pane = paneOf(entry.tab)
  const category = categoryOf(entry.tab)
  if (category.when && !category.when(ctx)) return false
  if (pane.when && !pane.when(ctx)) return false
  return !entry.when || entry.when(ctx)
}

/** Every row id that existed before the seven-category layout; none may disappear. */
const LEGACY_ROW_IDS = (
  'theme palette language shortcuts auto-connect autostart silent-start close-to-tray release-ui tray-speed ' +
  'custom-nodes tailscale-feature system-proxy proxy-guard proxy-mode pac-script proxy-host proxy-bypass uwp ' +
  'tun win-service tun-linux-auth tun-stack tun-auto-route tun-strict-route tun-auto-detect tun-dns-hijack ' +
  'tun-mtu tun-device tun-route-exclude tun-route-include desktop-app-split kill-switch kill-switch-vpn ' +
  'tailscale tailscale-routing tailscale-peers tailscale-coexistence mixed-port extra-ports allow-lan ' +
  'lan-access ipv6 tcp-concurrent keep-alive wifi-scene node-switch test-url test-timeout unified-delay sniffer ' +
  'sniffer-options process-mode subscription-ua insecure-node-marks node-probe dns-override dns-mode ' +
  'dns-nameserver dns-default-nameserver dns-proxy-nameserver dns-proxy-nameserver-policy dns-direct-nameserver ' +
  'dns-fallback dns-fallback-filter dns-policy dns-respect-rules dns-direct-follow dns-use-hosts ' +
  'dns-system-hosts dns-hosts dns-fake-ip-range dns-fake-ip-range6 dns-filter-mode dns-fake-ip-filter ' +
  'dns-listen dns-ipv6 dns-prefer-h3 dns-cache-algorithm dns-flush-fakeip dns-flush dns-query kernel-engine ' +
  'kernel-channel kernel-update log-level effective-config kernel-restart kernel-gc kernel-reset exit-ip ' +
  'exit-ip-details traffic-history traffic-insights home-today-usage service-check leak-test backup-file webdav ' +
  'webdav-auto-sync app-update data-dir about'
).split(' ')

describe('settings catalog (categories & opt-in Tailscale)', () => {
  afterEach(() => applyLocale('zh-CN'))

  it('has the streamlined categories in three groups owning all twelve panes, hiding Tailscale when disabled', () => {
    expect(SETTINGS_CATEGORIES.map((category) => [category.id, category.label(), category.group, [...category.panes]])).toEqual([
      ['general', '通用', 'app', ['general']],
      ['appearance', '外观与首页', 'app', ['appearance', 'stats']],
      ['proxy', '系统代理', 'connection', ['proxy']],
      ['tun', 'TUN 模式', 'connection', ['tun']],
      ['network', '网络', 'connection', ['network']],
      ['dns', 'DNS 与嗅探', 'connection', ['dns']],
      ['nodes', '节点与订阅', 'connection', ['nodes']],
      ['tailscale', 'Tailscale', 'connection', ['tailscale']],
      ['kernel', '内核', 'system', ['kernel']],
      ['backup', '备份与同步', 'system', ['backup']],
      ['about', '关于', 'system', ['about']],
    ])
    expect(SETTINGS_PANES).toHaveLength(12)

    const grouped = (ctx: PlatformContext) => groupedCategories(ctx).map((group) => [group.id, group.items.map((item) => item.id)])
    const rest = [['app', ['general', 'appearance']], ['system', ['kernel', 'backup', 'about']]]
    expect(grouped({ ...CONTEXTS.mac!, tailscaleEnabled: false })).toEqual([['connection', ['proxy', 'tun', 'network', 'dns', 'nodes']], ...rest])
    expect(grouped(CONTEXTS.mac!)).toEqual([['connection', ['proxy', 'tun', 'network', 'dns', 'nodes', 'tailscale']], ...rest])
    expect(grouped({ ...CONTEXTS.android!, tailscaleEnabled: false })).toEqual([['connection', ['network', 'dns', 'nodes']], ...rest])
    expect(grouped(CONTEXTS.android!)).toEqual([['connection', ['network', 'dns', 'nodes', 'tailscale']], ...rest])
  })

  it('keeps all 103 earlier row ids and adds density, the terminal command, R10 test controls and R12 external controller', () => {
    expect(LEGACY_ROW_IDS).toHaveLength(103)
    const ids = SETTINGS_INDEX.map((entry) => entry.id)
    expect(ids.filter((id) => !LEGACY_ROW_IDS.includes(id))).toEqual([
      'density',
      'copy-proxy-env',
      'test-mode',
      'test-concurrency',
      'group-test-urls',
      'external-controller',
    ])
    expect(LEGACY_ROW_IDS.filter((id) => !ids.includes(id))).toEqual([])
  })

  it('finds interface density in both languages on desktop only', () => {
    for (const query of ['密度', 'density', '紧凑']) {
      expect(searchSettings(query, CONTEXTS.mac!).map((entry) => entry.id), query).toEqual(['density'])
      expect(searchSettings(query, CONTEXTS.android!), query).toEqual([])
      expect(searchSettings(query, CONTEXTS.ios!), query).toEqual([])
    }
  })

  it('puts every SETTINGS_INDEX row in exactly one category, keeping ids unique and visibility unchanged', () => {
    const paneIds = new Set(SETTINGS_PANES.map((pane) => pane.id))
    expect(new Set(SETTINGS_INDEX.map((entry) => entry.id)).size).toBe(SETTINGS_INDEX.length)
    for (const entry of SETTINGS_INDEX) {
      expect(paneIds.has(entry.tab), entry.id).toBe(true)
      const owners = SETTINGS_CATEGORIES.filter((category) => category.panes.includes(entry.tab))
      expect(owners.map((category) => category.id), entry.id).toHaveLength(1)
      expect(categoryOf(entry.tab).id).toBe(owners[0]!.id)
    }
    // Every pane belongs to exactly one category.
    for (const pane of SETTINGS_PANES) {
      expect(SETTINGS_CATEGORIES.filter((category) => category.panes.includes(pane.id)), pane.id).toHaveLength(1)
    }
    for (const [name, ctx] of Object.entries(CONTEXTS)) {
      const hidden = SETTINGS_INDEX.filter((entry) => !reachable(entry.id, ctx)).map((entry) => entry.id).sort()
      expect(hidden, name).toEqual([...HIDDEN_BY_PLATFORM[name]!].sort())
    }
  })

  it('moves rows to the page named for their job', () => {
    const tabOf = (id: string) => SETTINGS_INDEX.find((entry) => entry.id === id)?.tab
    expect(['theme', 'palette'].map(tabOf)).toEqual(['appearance', 'appearance'])
    expect(['exit-ip', 'exit-ip-details', 'traffic-history', 'traffic-insights', 'home-today-usage'].map(tabOf)).toEqual(Array(5).fill('stats'))
    expect(tabOf('wifi-scene')).toBe('network')
    expect(['node-switch', 'test-url', 'test-timeout', 'unified-delay', 'subscription-ua', 'insecure-node-marks', 'node-probe'].map(tabOf)).toEqual(Array(7).fill('nodes'))
    expect(['sniffer', 'sniffer-options'].map(tabOf)).toEqual(['dns', 'dns'])
    expect(tabOf('process-mode')).toBe('network')
    expect(['tailscale', 'tailscale-routing', 'tailscale-peers', 'tailscale-coexistence'].map(tabOf)).toEqual([
      'tailscale', 'tailscale', 'tailscale', 'tailscale',
    ])
    expect(['backup-file', 'webdav', 'webdav-auto-sync'].map(tabOf)).toEqual(['backup', 'backup', 'backup'])
    expect(['about', 'app-update', 'data-dir'].map(tabOf)).toEqual(['about', 'about', 'about'])
    expect(SETTINGS_INDEX.some((entry) => (entry.tab as string) === 'behavior')).toBe(false)
  })

  it('keeps the legacy behavior tab and old openSettings(tab, focus) callers landing on the right page', () => {
    expect(categoryOf('behavior').id).toBe('nodes')
    expect(paneOf('behavior').id).toBe('nodes')
    expect(resolveSettingsTab('behavior')).toBe('nodes')
    // A focus id wins over an outdated tab.
    expect(resolveSettingsTab('behavior', 'sniffer')).toBe('dns')
    expect(resolveSettingsTab('behavior', 'process-mode')).toBe('network')
    expect(resolveSettingsTab('behavior', 'test-url')).toBe('nodes')
    expect(resolveSettingsTab('general', 'theme')).toBe('appearance')
    expect(resolveSettingsTab('general', 'exit-ip')).toBe('stats')
    expect(resolveSettingsTab('general', 'wifi-scene')).toBe('network')
    expect(resolveSettingsTab('network', 'tailscale')).toBe('tailscale')
    expect(resolveSettingsTab('tailscale')).toBe('tailscale')
    expect(categoryOf('tailscale').id).toBe('tailscale')
    expect(resolveSettingsTab('backup', 'app-update')).toBe('about')
    expect(resolveSettingsTab('general', 'custom-nodes')).toBe('general')
    expect(resolveSettingsTab('general', 'tailscale-feature')).toBe('general')
    expect(resolveSettingsTab('backup', 'webdav-auto-sync')).toBe('backup')
    expect(resolveSettingsTab('tun', 'kill-switch')).toBe('tun')
    expect(categoryOf(resolveSettingsTab('tun')).id).toBe('tun')
    expect(categoryOf('appearance').id).toBe('appearance')
    expect(categoryOf('stats').id).toBe('appearance')
    expect(categoryOf('dns').id).toBe('dns')
    expect(categoryOf('nodes').id).toBe('nodes')
    expect(categoryOf('backup').id).toBe('backup')
    expect(categoryOf('about').id).toBe('about')
  })

  it('indexes R10 test controls, R11 network scene rules, and R12 external controller', () => {
    const ids = (query: string, ctx: PlatformContext = CONTEXTS.mac!) => searchSettings(query, ctx).map((entry) => entry.id)
    expect(ids('TCPing')).toContain('test-mode')
    expect(ids('并发')).toContain('test-concurrency')
    expect(ids('单代理组')).toContain('group-test-urls')
    expect(ids('Zashboard')).toContain('external-controller')
    expect(ids('Zashboard', CONTEXTS.android!)).toEqual([])
    expect(ids('Zashboard', { ...CONTEXTS.android!, server: true })).toContain('external-controller')
  })

  // Explanations the page no longer prints still lead to their row (2026-12-28, R7).
  it.each([
    ['close-to-tray', '托盘菜单', 'exit'],
    ['system-proxy', '浏览器', 'browser'],
    ['proxy-guard', '外部修改', 'restore'],
    ['proxy-mode', '混合端口', 'mixed port'],
    ['copy-proxy-env', '终端 复制', 'terminal copy'],
    ['tun', '忽略系统代理', 'command line'],
    ['tun-route-include', '其余不接管', 'cidr'],
    ['tun-auto-detect', '回环', 'loop'],
    ['tun-mtu', '大包', '1400'],
    ['tun-stack', '用户态', 'userspace'],
    ['desktop-app-split', '运行中进程', 'installed apps'],
    ['mixed-port', '共用', 'socks5'],
    ['allow-lan', '同一网络', 'same network'],
    ['keep-alive', '心跳', 'heartbeat'],
    ['process-mode', '连接页', 'identify'],
    ['dns-override', 'hosts 映射', 'hosts'],
    ['dns-fake-ip-range', '虚拟地址池', 'pool'],
    ['dns-listen', '内核内部', 'internal'],
    ['dns-prefer-h3', '加密', 'quic'],
    ['dns-cache-algorithm', '命中率', 'hit rate'],
    ['dns-flush-fakeip', '映射错乱', 'website'],
    ['test-mode', '端到端', 'end-to-end'],
    ['group-test-urls', '流媒体', 'streaming'],
    ['subscription-ua', '单独设置', 'default'],
    ['traffic-history', '代理组 节点', 'retention'],
    ['custom-nodes', '链式代理', 'chain'],
    ['tailscale-feature', '官方客户端', 'official'],
    ['tailscale-routing', '绑定节点', 'bound node'],
    ['external-controller', '回环', 'loopback'],
  ])('still finds %s by a removed explanation in both languages', (id, zh, en) => {
    expect(searchSettings(zh, CONTEXTS.mac!).map((entry) => entry.id)).toContain(id)
    applyLocale('en')
    expect(searchSettings(en, CONTEXTS.mac!).map((entry) => entry.id)).toContain(id)
  })

  it('finds rows by their new category name', () => {
    const ids = (query: string, ctx: PlatformContext = CONTEXTS.mac!) => searchSettings(query, ctx).map((entry) => entry.id)
    expect(ids('外观')).toEqual(expect.arrayContaining(['theme', 'palette']))
    expect(ids('嗅探')).toEqual(expect.arrayContaining(['sniffer', 'sniffer-options']))
    expect(ids('VPN 断开', CONTEXTS.android)).toEqual(['kill-switch-vpn'])
    // R6: Apple Packet Tunnel exposes route-exclude, MTU, and dns-hijack on iOS and macOS Packet Tunnel.
    expect(ids('route-exclude-address', CONTEXTS.ios)).toEqual(['tun-route-exclude'])
    expect(ids('mtu', CONTEXTS.ios)).toContain('tun-mtu')
    expect(ids('dns-hijack', CONTEXTS.macPacketTunnel)).toEqual(['tun-dns-hijack'])
    expect(ids('分应用', CONTEXTS.mac)).toEqual(['desktop-app-split'])
    expect(ids('分应用', CONTEXTS.macPacketTunnel)).toEqual(['desktop-app-split'])
    expect(ids('分应用', CONTEXTS.ios)).toEqual([])
    expect(ids('分应用', CONTEXTS.android)).toEqual([])
    // R7: DNS advanced entries are searchable across platforms.
    expect(ids('fallback-filter', CONTEXTS.mac)).toEqual(['dns-fallback-filter'])
    expect(ids('fake-ip-range6', CONTEXTS.mac)).toEqual(['dns-fake-ip-range6'])
    expect(ids('proxy-server-nameserver-policy', CONTEXTS.mac)).toEqual(['dns-proxy-nameserver-policy'])
    // R1 / R3 / R4 / R8: Tailscale feature toggle and workspace entries remain searchable even when Tailscale is disabled.
    const disabledMac = { ...CONTEXTS.mac!, tailscaleEnabled: false }
    expect(ids('tailscale', disabledMac)).toEqual(
      expect.arrayContaining(['tailscale-feature', 'tailscale', 'tailscale-routing', 'tailscale-peers', 'tailscale-coexistence']),
    )
    expect(ids('MagicDNS', CONTEXTS.ios)).toEqual(expect.arrayContaining(['tailscale-feature', 'tailscale', 'tailscale-routing']))
    expect(ids('官方客户端共存', CONTEXTS.android)).toContain('tailscale-coexistence')
    for (const term of ['Tailscale', 'MagicDNS', '共存']) {
      const hits = searchSettings(term, CONTEXTS.mac!)
      expect(hits.length, term).toBeGreaterThan(0)
      expect(
        hits.every((entry) => entry.id === 'tailscale-feature' || categoryOf(entry.tab).id === 'tailscale'),
        term,
      ).toBe(true)
    }
    for (const id of ['tailscale', 'tailscale-routing', 'tailscale-peers', 'tailscale-coexistence']) {
      const entry = SETTINGS_INDEX.find((item) => item.id === id)!
      expect(entry.requires?.setting).toBe('tailscale-feature')
    }
  })
})

/**
 * R7: rows whose title says enough stopped printing their explanation. Every hidden
 * explanation is listed with words a user may still remember from it, in both languages.
 */
const HIDDEN_DESCRIPTIONS: [id: string, zh: string[], en: string[], ctx?: keyof typeof CONTEXTS][] = [
  ['palette', ['明暗模式', '自由组合', '原生界面'], ['native']],
  ['shortcuts', ['应用内快捷键', '全局快捷键', '命令面板', '搜索聚焦'], ['global']],
  ['language', ['跟随系统', '简体中文'], ['follow system']],
  ['density', ['屏幕分辨率', '缩放倍率'], ['scaling']],
  ['close-to-tray', ['后台运行'], ['background']],
  ['unified-delay', ['握手耗时'], ['handshake']],
  ['subscription-ua', ['编辑信息'], ['Edit info']],
  ['test-timeout', ['毫秒'], ['timeout']],
  ['node-probe', ['隐藏探测端口'], ['hidden port']],
  ['autostart', ['登录系统', '自动运行'], ['log in']],
  ['tray-speed', ['下行', '上行'], ['menu bar']],
  ['home-today-usage', ['首页', '上传', '下载用量'], ['today']],
  ['pac-script', ['决定哪些网址走代理', 'JavaScript'], ['JavaScript']],
  ['proxy-bypass', ['不经过代理', '局域网', '本机'], ['LAN']],
  ['tun-dns-hijack', ['DNS 查询交给内核'], ['queries']],
  ['tun-route-exclude', ['绕过 TUN', '192.168.0.0/16'], ['192.168.0.0/16', 'bypass']],
  ['desktop-app-split', ['进程名', '排除直连', '仅代理指定应用'], ['process']],
  ['lan-access', ['访问认证', '允许的设备'], ['authentication']],
  ['extra-ports', ['SOCKS', 'HTTP 端口', '出口网卡', '路由标记'], ['routing mark']],
  ['ipv6', ['解析并连接 IPv6'], ['IPv6']],
  ['tcp-concurrent', ['多个解析结果', '取最快'], ['fastest']],
  ['test-url', ['节点延迟', '请求的网址'], ['URL']],
  ['sniffer', ['识别域名', 'QUIC'], ['HTTP', 'TLS']],
  ['sniffer-options', ['嗅探端口', '强制与跳过的域名'], ['ports']],
  ['dns-override', ['TUN 兜底'], ['fallback']],
  ['dns-mode', ['解析方式'], ['resolution']],
  ['dns-nameserver', ['上游服务器', 'DoQ'], ['DoT']],
  ['dns-default-nameserver', ['服务器自身的域名'], ['hostnames']],
  ['dns-direct-nameserver', ['直连出站'], ['outbound']],
  ['dns-fallback', ['海外服务器'], ['overseas']],
  ['dns-proxy-nameserver', ['解析代理节点服务器地址'], ['proxy']],
  ['dns-proxy-nameserver-policy', ['特定节点域名', '解析服务器'], ['policy']],
  ['dns-fallback-filter', ['fallback-filter', 'GeoIP', 'IP CIDR', 'GeoSite'], ['GeoIP']],
  ['dns-policy', ['规则集', '上游 DNS', '分流污染'], ['upstream']],
  ['dns-respect-rules', ['按分流规则走代理或直连', 'respect-rules'], ['respect-rules']],
  ['dns-direct-follow', ['直连出站', '优先匹配'], ['direct']],
  ['dns-use-hosts', ['静态域名映射', 'use-hosts'], ['static']],
  ['dns-system-hosts', ['系统的 hosts 文件', 'use-system-hosts'], ['use-system-hosts']],
  ['dns-hosts', ['固定解析', '指定的 IP'], ['IP']],
  ['dns-fake-ip-filter', ['不返回虚拟地址', '*.lan'], ['*.lan']],
  ['dns-ipv6', ['AAAA 记录'], ['AAAA']],
  ['dns-query', ['当前的 DNS 配置', '记录与耗时'], ['records']],
  ['dns-flush', ['重新解析所有域名'], ['resolve']],
  ['effective-config', ['覆写', '合并后', '来源'], ['source']],
  ['log-level', ['热切换', '静默'], ['silent']],
  ['kernel-restart', ['当前配置', '出站模式'], ['outbound mode']],
  ['kernel-update', ['手动检查新版本'], ['installed version']],
  ['backup-file', ['私钥', '导入'], ['.json', 'scrypt']],
  ['webdav', ['测试连接', '上传'], ['test connection']],
  ['webdav-auto-sync', ['后台', '定期检查', '间隔'], ['interval']],
  ['app-update', ['自动更新', '启动时检查更新'], ['startup']],
  ['data-dir', ['订阅', '覆写库', '规则', '快照'], ['snapshot']],
  ['tailscale-feature', ['内置节点', '授权', '托管分流', '拓扑', '官方共存'], ['peer']],
  ['tailscale', ['入网密钥', '模板', '浏览器登录'], ['auth-key', 'YAML']],
  ['tailscale-routing', ['规则预览', '子网'], ['IPv6', 'CIDR', 'Headscale']],
  ['tailscale-peers', ['测通', '主机名', '中继'], ['MagicDNS', 'IP']],
  ['tailscale-coexistence', ['单 VPN'], ['single VPN']],
]

describe('search still reaches explanations the page no longer prints (R7)', () => {
  afterEach(() => applyLocale('zh-CN'))

  it.each(HIDDEN_DESCRIPTIONS)('%s', (id, zh, en, ctx = 'mac') => {
    for (const [locale, words] of [['zh-CN', zh], ['en', en]] as const) {
      applyLocale(locale)
      for (const word of words) {
        expect(searchSettings(word, CONTEXTS[ctx]!).map((entry) => entry.id), `${locale} ${word}`).toContain(id)
      }
    }
  })
})
