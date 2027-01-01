<script setup lang="ts">
import { computed, onMounted, reactive, ref, watch } from 'vue'
import { locale, tr } from '../lib/i18n'
import { useStore } from '../lib/store'
import {
  defaultAppRule,
  defaultSplitLaneRule,
  type ActiveRuntimeInstance,
  type AppRoutingConfig,
  type AppRule,
  type AppRuleAction,
  type AppRuleTargetType,
  type DefaultAppPolicy,
  type DesktopInstalledApp,
  type DesktopProcessEntry,
  type LanBypassWhitelistEntry,
  type RuntimeFilterLogic,
  type SplitLaneAction,
  type SplitLanePreset,
  type SplitLaneRule,
  type StaticAppProxy,
} from '../lib/types'
import GroupedList from './GroupedList.vue'
import Icon from './Icon.vue'
import ListRow from './ListRow.vue'
import Modal from './Modal.vue'
import Toggle from './Toggle.vue'

const props = withDefaults(defineProps<{ compact?: boolean }>(), { compact: false })
const store = useStore()

const snap = computed(() => store.snapshot.value)
const config = computed(() => store.appRouting.value)
const degradations = computed(() => store.appRuleDegradations.value)
const presets = computed(() => store.splitLanePresets.value)
const busy = computed(() => Boolean(store.busy.appRouting))
const isRust = computed(() => snap.value.engine === 'rust')
const isWindows = computed(() => store.isWindows.value)
const isMobile = computed(() => store.isAndroid.value || store.isIos.value)
const isSandboxPacketTunnel = computed(() => snap.value.packet_tunnel && store.isMac.value)

const groupNames = computed(() =>
  store.nodeCatalog.value
    .filter((g) => !g.hidden && g.name !== 'GLOBAL')
    .map((g) => g.name),
)
const allNodeNames = computed(() => {
  const seen = new Set<string>()
  const out: string[] = []
  for (const g of store.nodeCatalog.value) {
    for (const n of g.nodes) {
      if (n.name && !seen.has(n.name)) {
        seen.add(n.name)
        out.push(n.name)
      }
    }
  }
  return out
})
const customNodeNames = computed(() =>
  store.customNodes.value.nodes.filter((n) => n.enabled).map((n) => n.name),
)
const staticProxyNames = computed(() =>
  (config.value.static_proxies ?? []).map((sp) => sp.name).filter(Boolean),
)

const query = ref('')
const filteredRules = computed(() => {
  const q = query.value.trim().toLowerCase()
  if (!q) return config.value.rules
  return config.value.rules.filter((rule) => {
    const haystack = [
      rule.name,
      rule.target ?? '',
      rule.note ?? '',
      ...rule.process_names,
      ...rule.process_paths,
      ...rule.dir_prefixes,
      ...rule.msix_package_families,
      ...rule.cmdline_patterns,
      ...rule.cwd_prefixes,
    ]
      .join(' ')
      .toLowerCase()
    return haystack.includes(q)
  })
})

onMounted(() => {
  void store.refreshAppRouting()
})

function cloneConfig(): AppRoutingConfig {
  return JSON.parse(JSON.stringify(config.value)) as AppRoutingConfig
}

async function saveConfig(next: AppRoutingConfig): Promise<boolean> {
  const res = await store.setAppRouting(next)
  return Boolean(res)
}

async function toggleMaster(enabled: boolean) {
  const next = cloneConfig()
  next.enabled = enabled
  await saveConfig(next)
}

async function changeDefaultPolicy(policy: DefaultAppPolicy) {
  const next = cloneConfig()
  next.default_policy = policy
  if (policy !== 'proxy') next.default_target = null
  await saveConfig(next)
}

async function changeDefaultTarget(target: string) {
  const next = cloneConfig()
  next.default_target = target.trim() || null
  await saveConfig(next)
}

async function toggleDropQuic(drop: boolean) {
  const next = cloneConfig()
  next.drop_quic_by_default = drop
  await saveConfig(next)
}

async function toggleRuleEnabled(ruleId: string, enabled: boolean) {
  const next = cloneConfig()
  const target = next.rules.find((r) => r.id === ruleId)
  if (!target) return
  target.enabled = enabled
  await saveConfig(next)
}

async function removeRule(ruleId: string) {
  const next = cloneConfig()
  next.rules = next.rules.filter((r) => r.id !== ruleId)
  await saveConfig(next)
}

function actionLabel(action: AppRuleAction): string {
  if (action === 'direct') return tr('直连')
  if (action === 'block') return tr('阻止')
  return tr('代理')
}

function targetSummary(rule: AppRule): string {
  if (rule.action === 'direct') return 'DIRECT'
  if (rule.action === 'block') return 'REJECT'
  if (rule.target_type === 'default' || !rule.target) return tr('默认分流')
  return rule.target
}

function matchSummary(rule: AppRule): string {
  const parts: string[] = []
  if (rule.process_names.length) parts.push(rule.process_names.slice(0, 3).join(', '))
  if (rule.msix_package_families.length) parts.push(`MSIX: ${rule.msix_package_families[0]}`)
  if (rule.process_paths.length && !rule.process_names.length) parts.push(rule.process_paths[0]!)
  if (rule.dir_prefixes.length) parts.push(`${tr('目录')}: ${rule.dir_prefixes[0]}`)
  return parts.join(' · ') || rule.id
}

function presetLabel(id: string): string {
  const item = presets.value.find((p) => p.id === id)
  if (!item) return id
  return locale.value === 'en' ? item.name_en : item.name_zh
}

function presetDesc(id: string): string {
  const item = presets.value.find((p) => p.id === id)
  if (!item) return ''
  return locale.value === 'en' ? item.description_en : item.description_zh
}

// ── Global LAN/NAS Bypass Whitelist Modal ──
const lanModalOpen = ref(false)
const lanDraft = ref<LanBypassWhitelistEntry[]>([])
const newLanCidr = ref('')
const newLanPorts = ref('')
const newLanNote = ref('')
const lanError = ref<string | null>(null)

function openLanWhitelist() {
  lanError.value = null
  lanDraft.value = config.value.lan_bypass_whitelist.map((entry) => ({
    cidr: entry.cidr,
    ports: entry.ports ? [...entry.ports] : [],
    note: entry.note ?? '',
  }))
  newLanCidr.value = ''
  newLanPorts.value = ''
  newLanNote.value = ''
  lanModalOpen.value = true
}

function addLanEntry() {
  lanError.value = null
  const cidr = newLanCidr.value.trim()
  if (!cidr) {
    lanError.value = tr('请输入内网 IP 或 CIDR')
    return
  }
  if (lanDraft.value.length >= 32) {
    lanError.value = tr('全局内网/NAS 直连白名单最多支持 32 条')
    return
  }
  const ports = newLanPorts.value
    .split(/[\s,，;；]+/)
    .map((s) => Number.parseInt(s.trim(), 10))
    .filter((n) => Number.isInteger(n) && n >= 1 && n <= 65535)
  if (ports.includes(53) || ports.includes(853)) {
    lanError.value = tr('安全红线：禁止放行 DNS 端口 53 / 853')
    return
  }
  lanDraft.value.push({
    cidr,
    ...(ports.length ? { ports: [...new Set(ports)] } : {}),
    ...(newLanNote.value.trim() ? { note: newLanNote.value.trim() } : {}),
  })
  newLanCidr.value = ''
  newLanPorts.value = ''
  newLanNote.value = ''
}

function removeLanEntry(idx: number) {
  lanDraft.value.splice(idx, 1)
}

async function saveLanWhitelist() {
  lanError.value = null
  const next = cloneConfig()
  next.lan_bypass_whitelist = lanDraft.value.map((e) => ({ ...e }))
  const ok = await saveConfig(next)
  if (ok) lanModalOpen.value = false
  else lanError.value = store.lastRunError.value ?? tr('保存失败')
}

// ── Cross-Subscription Static Proxies Modal (R3) ──
const staticModalOpen = ref(false)
const staticDraft = ref<StaticAppProxy[]>([])
const editingStaticIndex = ref<number | null>(null)
const staticError = ref<string | null>(null)
const staticForm = reactive({
  id: '',
  name: '',
  source_profile: '',
  raw_yaml: '',
})

function resetStaticForm() {
  editingStaticIndex.value = null
  staticForm.id = ''
  staticForm.name = ''
  staticForm.source_profile = store.current.value?.name ?? ''
  staticForm.raw_yaml = ''
}

const STATIC_YAML_SENSITIVE_KEYS = new Set([
  'password',
  'uuid',
  'token',
  'auth',
  'auth-key',
  'auth_key',
  'auth-str',
  'auth_str',
  'obfs-password',
  'obfs_password',
  'private-key',
  'private_key',
  'preshared-key',
  'preshared_key',
  'pre-shared-key',
  'pre_shared_key',
  'psk',
  'secret',
  'secret-key',
  'secret_key',
  'authorization',
  'short-id',
  'short_id',
  'public-key',
  'public_key',
  'pbk',
  'sid',
  'pass',
  'key',
  'username',
  'user',
  'access-key',
  'access_key',
  'api-key',
  'api_key',
])

function stripYamlScalarQuotes(raw: string): string {
  const trimmed = raw.trim()
  if (
    (trimmed.startsWith('"') && trimmed.endsWith('"') && trimmed.length >= 2) ||
    (trimmed.startsWith("'") && trimmed.endsWith("'") && trimmed.length >= 2)
  ) {
    return trimmed.slice(1, -1).trim()
  }
  return trimmed.replace(/\s+#.*$/, '').trim()
}

function maskStaticYamlSecrets(rawYaml: string): string {
  let maskBlockIndent: number | null = null
  const maskedLines = rawYaml.split(/\r?\n/).map((line) => {
    const trimmed = line.trim()
    const indent = line.length - line.trimStart().length

    if (maskBlockIndent !== null) {
      if (trimmed.length === 0) return line
      if (indent > maskBlockIndent) {
        const prefixMatch = line.match(/^(\s*(?:-\s+)?)/)
        return `${prefixMatch ? prefixMatch[1] : ''}••••••••`
      }
      maskBlockIndent = null
    }

    const kvMatch = line.match(/^(\s*(?:-\s+)?)(['"]?)([A-Za-z0-9_.-]+)\2(\s*:\s*)(.*)$/)
    if (kvMatch) {
      const [, lead, quote, key, sep, valPart] = kvMatch
      const keyLower = key!.toLowerCase()
      const valTrimmed = valPart!.trim()
      if (STATIC_YAML_SENSITIVE_KEYS.has(keyLower)) {
        if (valTrimmed.length === 0 || /^[|>][+-]?\d*$/.test(valTrimmed)) {
          maskBlockIndent = indent
          return `${lead}${quote}${key}${quote}${sep}••••••••`
        }
        if (!valTrimmed.startsWith('{') && !valTrimmed.startsWith('[')) {
          return `${lead}${quote}${key}${quote}${sep}••••••••`
        }
      }
    }

    let out = line
    if (out.includes('{') || out.includes(',')) {
      out = out.replace(
        /([{,]\s*)(['"]?)([A-Za-z0-9_.-]+)\2(\s*:\s*)("(?:[^"\\]|\\.)*"|'(?:[^']|'')*'|[^,}\]]+)/g,
        (full, lead: string, quote: string, key: string, sep: string, val: string) => {
          if (!STATIC_YAML_SENSITIVE_KEYS.has(key.toLowerCase())) return full
          if (!val.trim()) return full
          return `${lead}${quote}${key}${quote}${sep}••••••••`
        },
      )
    }
    return out
  })

  return maskedLines
    .join(' ')
    .replace(/tskey-[A-Za-z0-9_-]+/gi, '••••••••')
    .replace(/([a-zA-Z][a-zA-Z0-9+.-]*:\/\/)([^/\s@]+)@/g, '$1••••••••@')
    .replace(/\s+/g, ' ')
    .trim()
}

function summarizeStaticProxyYaml(rawYaml: string): string {
  let type = ''
  let server = ''
  let port = ''

  for (const line of rawYaml.split(/\r?\n/)) {
    const trimmed = line.trim().replace(/^-\s+/, '')
    if (!trimmed || trimmed.startsWith('#') || trimmed.startsWith('{')) continue
    const match = trimmed.match(/^(['"]?)([A-Za-z0-9_.-]+)\1\s*:\s*(.+)$/)
    if (!match) continue
    const key = match[2]!.toLowerCase()
    const val = stripYamlScalarQuotes(match[3]!)
    if (!val || val.startsWith('{') || val.startsWith('[')) continue
    if (key === 'type' && !type) type = val
    else if (key === 'server' && !server) server = val
    else if (key === 'port' && !port) port = val
    if (type && server && port) break
  }

  if (!type || !server || !port) {
    const flowRe = /(?:^|[{,\s])(['"]?)(type|server|port)\1\s*:\s*("(?:[^"\\]|\\.)*"|'(?:[^']|'')*'|[^,}\]\r\n]+)/gi
    let m: RegExpExecArray | null
    while ((m = flowRe.exec(rawYaml)) !== null) {
      const key = m[2]!.toLowerCase()
      const val = stripYamlScalarQuotes(m[3]!)
      if (!val) continue
      if (key === 'type' && !type) type = val
      else if (key === 'server' && !server) server = val
      else if (key === 'port' && !port) port = val
    }
  }

  const safeServer = server
    .replace(/([a-zA-Z][a-zA-Z0-9+.-]*:\/\/)([^/\s@]+)@/g, '$1••••••••@')
    .replace(/^[^@\s]+@/, '••••••••@')
  const formattedHost =
    safeServer.includes(':') && !safeServer.startsWith('[') ? `[${safeServer}]` : safeServer
  const endpoint = safeServer ? (port ? `${formattedHost}:${port}` : formattedHost) : ''
  const parts = [type ? type.toUpperCase() : '', endpoint].filter(Boolean)
  if (parts.length > 0) {
    return parts.join(' · ')
  }

  return maskStaticYamlSecrets(rawYaml).slice(0, 120)
}

function openStaticProxies() {
  staticError.value = null
  staticDraft.value = (config.value.static_proxies ?? []).map((sp) => ({
    id: sp.id,
    name: sp.name,
    source_profile: sp.source_profile ?? '',
    raw_yaml: sp.raw_yaml,
  }))
  resetStaticForm()
  staticModalOpen.value = true
}

function startEditStaticProxy(idx: number) {
  const item = staticDraft.value[idx]
  if (!item) return
  staticError.value = null
  editingStaticIndex.value = idx
  staticForm.id = item.id
  staticForm.name = item.name
  staticForm.source_profile = item.source_profile ?? ''
  staticForm.raw_yaml = item.raw_yaml
}

function commitStaticProxy() {
  staticError.value = null
  const name = staticForm.name.trim()
  const rawYaml = staticForm.raw_yaml.trim()
  if (!name) {
    staticError.value = tr('静态节点名称不能为空')
    return
  }
  if (!rawYaml) {
    staticError.value = tr('请输入单节点 Clash YAML 定义')
    return
  }
  const dupIdx = staticDraft.value.findIndex(
    (item, idx) => item.name === name && idx !== editingStaticIndex.value,
  )
  if (dupIdx >= 0) {
    staticError.value = tr('静态节点名称「{0}」已存在', { 0: name })
    return
  }
  if (editingStaticIndex.value === null && staticDraft.value.length >= 64) {
    staticError.value = tr('跨订阅静态节点最多支持 64 个')
    return
  }
  const built: StaticAppProxy = {
    id: staticForm.id || `static-${Date.now().toString(36)}`,
    name,
    ...(staticForm.source_profile.trim() ? { source_profile: staticForm.source_profile.trim() } : {}),
    raw_yaml: rawYaml,
  }
  if (editingStaticIndex.value !== null && editingStaticIndex.value >= 0) {
    staticDraft.value.splice(editingStaticIndex.value, 1, built)
  } else {
    staticDraft.value.push(built)
  }
  resetStaticForm()
}

function removeStaticProxy(idx: number) {
  staticDraft.value.splice(idx, 1)
  if (editingStaticIndex.value === idx) resetStaticForm()
}

async function saveStaticProxies() {
  staticError.value = null
  if (staticForm.name.trim() || staticForm.raw_yaml.trim()) {
    commitStaticProxy()
    if (staticError.value) return
  }
  const next = cloneConfig()
  next.static_proxies = staticDraft.value.map((sp) => ({ ...sp }))
  const ok = await saveConfig(next)
  if (ok) {
    if (
      editorOpen.value &&
      form.target_type === 'static_node' &&
      !next.static_proxies.some((sp) => sp.name === form.target.trim())
    ) {
      form.target = next.static_proxies.at(-1)?.name ?? ''
    }
    staticModalOpen.value = false
  } else {
    staticError.value = store.lastRunError.value ?? tr('保存失败')
  }
}

// ── Rule Editor Modal ──
const editorOpen = ref(false)
const editingRuleId = ref<string | null>(null)
const editorError = ref<string | null>(null)
const resolvePathInput = ref('')
const resolvingPath = ref(false)
const previewPresetId = ref<string | null>(null)

const form = reactive({
  id: '',
  name: '',
  enabled: true,
  action: 'proxy' as AppRuleAction,
  target_type: 'default' as AppRuleTargetType,
  target: '',
  fail_closed: false,
  kill_switch: false,
  processNamesText: '',
  processPathsText: '',
  dirPrefixesText: '',
  msixFamiliesText: '',
  cmdlinePatternsText: '',
  cwdPrefixesText: '',
  filter_logic: 'and' as RuntimeFilterLogic,
  inherit_children: true,
  allowQuicMode: 'default' as 'default' | 'allow' | 'block',
  bypass_tailscale: false,
  bypass_lan_whitelist: false,
  note: '',
  split_lanes: [] as SplitLaneRule[],
})

function splitLines(raw: string): string[] {
  return Array.from(
    new Set(
      raw
        .split(/[\r\n,，;；]+/)
        .map((s) => s.trim())
        .filter(Boolean),
    ),
  )
}

function splitPathLines(raw: string): string[] {
  return Array.from(
    new Set(
      raw
        .split(/[\r\n]+/)
        .map((s) => s.trim())
        .filter(Boolean),
    ),
  )
}

const formHasRuntimeFilters = computed(
  () => splitPathLines(form.cmdlinePatternsText).length > 0 || splitPathLines(form.cwdPrefixesText).length > 0,
)
const formTargetsDirect = computed(
  () => form.action === 'direct' || form.target.trim().toUpperCase() === 'DIRECT',
)
const formHasWfpIdentity = computed(
  () => splitPathLines(form.processPathsText).length > 0 || splitPathLines(form.msixFamiliesText).length > 0,
)
const formKillSwitchDisabledReason = computed(() => {
  if (formHasRuntimeFilters.value) return tr('含共享运行时命令行/CWD 过滤的规则禁止安装映像级持久化 WFP 锁')
  if (formTargetsDirect.value) return tr('DIRECT 目标规则禁止开启持久化 Kill Switch')
  if (!formHasWfpIdentity.value) {
    return tr('按应用持久化 WFP Kill Switch 必须配置程序完整路径或 MSIX PackageFamily')
  }
  return null
})

const killSwitchConfirmOpen = ref(false)
const killSwitchConfirmed = ref(false)
const killSwitchConfirmPendingSave = ref(false)

watch([formHasRuntimeFilters, formTargetsDirect, formHasWfpIdentity], ([hasRuntime, isDirect, hasIdentity]) => {
  if (hasRuntime || isDirect || !hasIdentity) {
    form.kill_switch = false
    killSwitchConfirmed.value = false
  }
})

function onKillSwitchToggle(event: Event) {
  const input = event.target as HTMLInputElement
  const next = input.checked
  if (!next) {
    form.kill_switch = false
    killSwitchConfirmed.value = false
    return
  }
  if (formKillSwitchDisabledReason.value) {
    form.kill_switch = false
    input.checked = false
    return
  }
  if (killSwitchConfirmed.value) {
    form.kill_switch = true
    return
  }
  form.kill_switch = false
  input.checked = false
  killSwitchConfirmPendingSave.value = false
  killSwitchConfirmOpen.value = true
}

function confirmEnableKillSwitch() {
  killSwitchConfirmed.value = true
  form.kill_switch = true
  killSwitchConfirmOpen.value = false
  if (killSwitchConfirmPendingSave.value) {
    killSwitchConfirmPendingSave.value = false
    void submitRule()
  }
}

function cancelEnableKillSwitch() {
  form.kill_switch = false
  killSwitchConfirmOpen.value = false
  killSwitchConfirmPendingSave.value = false
}

function openCreateRule(prefill?: {
  processName?: string | null
  processPath?: string | null
  allowQuic?: boolean | null
}) {
  editingRuleId.value = null
  editorError.value = null
  const fresh = defaultAppRule({
    name: prefill?.processName?.trim() || '',
    process_names: prefill?.processName?.trim() ? [prefill.processName.trim()] : [],
    process_paths: prefill?.processPath?.trim() ? [prefill.processPath.trim()] : [],
    allow_quic: typeof prefill?.allowQuic === 'boolean' ? prefill.allowQuic : null,
  })
  loadRuleForm(fresh)
  editorOpen.value = true
}

function openEditRule(rule: AppRule) {
  editingRuleId.value = rule.id
  editorError.value = null
  loadRuleForm(rule)
  editorOpen.value = true
}

function loadRuleForm(rule: AppRule) {
  form.id = rule.id
  form.name = rule.name
  form.enabled = rule.enabled
  form.action = rule.action
  form.target_type = rule.target_type
  form.target = rule.target ?? ''
  form.fail_closed = rule.fail_closed
  form.kill_switch = rule.kill_switch
  killSwitchConfirmed.value = Boolean(rule.kill_switch)
  killSwitchConfirmOpen.value = false
  killSwitchConfirmPendingSave.value = false
  form.processNamesText = rule.process_names.join('\n')
  form.processPathsText = rule.process_paths.join('\n')
  form.dirPrefixesText = rule.dir_prefixes.join('\n')
  form.msixFamiliesText = rule.msix_package_families.join('\n')
  form.cmdlinePatternsText = rule.cmdline_patterns.join('\n')
  form.cwdPrefixesText = rule.cwd_prefixes.join('\n')
  form.filter_logic = rule.filter_logic
  form.inherit_children = rule.inherit_children
  form.allowQuicMode =
    rule.allow_quic === true ? 'allow' : rule.allow_quic === false ? 'block' : 'default'
  form.bypass_tailscale = rule.bypass_tailscale
  form.bypass_lan_whitelist = rule.bypass_lan_whitelist
  form.note = rule.note ?? ''
  form.split_lanes = rule.split_lanes.map((lane) => ({
    ...lane,
    child_processes: [...lane.child_processes],
    domains: [...lane.domains],
    presets: [...lane.presets],
  }))
  resolvePathInput.value = ''
}

function appendLine(current: string, value: string): string {
  const existing = splitPathLines(current)
  if (existing.includes(value)) return current
  return [...existing, value].join('\n')
}

async function resolveLocalAppFile() {
  const path = resolvePathInput.value.trim()
  if (!path || resolvingPath.value) return
  resolvingPath.value = true
  editorError.value = null
  try {
    const resolved = await store.resolveAppFile(path)
    if (!resolved) return
    if (resolved.protected && form.action !== 'direct') {
      editorError.value = tr('「{0}」属于受保护的 Billow 或内核组件，禁止配置为代理或阻止规则', {
        0: resolved.display_name,
      })
      return
    }
    if (!form.name.trim() && resolved.display_name) form.name = resolved.display_name
    if (resolved.kind === 'directory' && resolved.path) {
      form.dirPrefixesText = appendLine(form.dirPrefixesText, resolved.path)
    } else {
      if (resolved.process_name) form.processNamesText = appendLine(form.processNamesText, resolved.process_name)
      if (resolved.path) form.processPathsText = appendLine(form.processPathsText, resolved.path)
      if (resolved.package_family) {
        form.msixFamiliesText = appendLine(form.msixFamiliesText, resolved.package_family)
      }
    }
    resolvePathInput.value = ''
  } finally {
    resolvingPath.value = false
  }
}

// ── Split-lane management inside editor ──
const editingLaneIndex = ref<number | null>(null)
const laneForm = reactive({
  id: '',
  name: '',
  enabled: true,
  childProcessesText: '',
  domainsText: '',
  presets: [] as SplitLanePreset[],
  action: 'direct' as SplitLaneAction,
  target: '',
})

function startAddSplitLane(prefill?: { host?: string | null; processName?: string | null }) {
  if (form.split_lanes.length >= 16) {
    editorError.value = tr('每条应用规则最多配置 16 条副通道')
    return
  }
  editingLaneIndex.value = -1
  laneForm.id = `lane-${Date.now().toString(36)}`
  laneForm.name = prefill?.host || prefill?.processName || ''
  laneForm.enabled = true
  laneForm.childProcessesText = prefill?.processName?.trim() || ''
  laneForm.domainsText = prefill?.host?.trim() || ''
  laneForm.presets = []
  laneForm.action = 'direct'
  laneForm.target = ''
}

function startEditSplitLane(idx: number) {
  const lane = form.split_lanes[idx]
  if (!lane) return
  editingLaneIndex.value = idx
  laneForm.id = lane.id
  laneForm.name = lane.name
  laneForm.enabled = lane.enabled
  laneForm.childProcessesText = lane.child_processes.join(', ')
  laneForm.domainsText = lane.domains.join('\n')
  laneForm.presets = [...lane.presets]
  laneForm.action = lane.action
  laneForm.target = lane.target ?? ''
}

function toggleLanePreset(presetId: SplitLanePreset) {
  if (laneForm.presets.includes(presetId)) {
    laneForm.presets = laneForm.presets.filter((p) => p !== presetId)
  } else {
    laneForm.presets = [...laneForm.presets, presetId]
  }
}

function commitSplitLane() {
  editorError.value = null
  const child_processes = splitLines(laneForm.childProcessesText)
  const domains = splitLines(laneForm.domainsText)
  if (!child_processes.length && !domains.length && !laneForm.presets.length) {
    editorError.value = tr('副通道至少需要配置子进程名、域名或内置预设之一')
    return
  }
  if (laneForm.action === 'target' && !laneForm.target.trim()) {
    editorError.value = tr('请为副通道指定备用策略组或节点')
    return
  }
  const built: SplitLaneRule = defaultSplitLaneRule({
    id: laneForm.id || `lane-${Date.now().toString(36)}`,
    name:
      laneForm.name.trim() ||
      (laneForm.presets[0] ? presetLabel(laneForm.presets[0]) : '') ||
      child_processes[0] ||
      domains[0] ||
      tr('副通道'),
    enabled: laneForm.enabled,
    priority: editingLaneIndex.value != null && editingLaneIndex.value >= 0 ? editingLaneIndex.value : form.split_lanes.length,
    child_processes,
    domains,
    presets: [...laneForm.presets],
    action: laneForm.action,
    target: laneForm.action === 'target' ? laneForm.target.trim() : null,
  })
  if (editingLaneIndex.value != null && editingLaneIndex.value >= 0) {
    form.split_lanes.splice(editingLaneIndex.value, 1, built)
  } else {
    form.split_lanes.push(built)
  }
  form.split_lanes.forEach((lane, i) => {
    lane.priority = i
  })
  editingLaneIndex.value = null
}

function moveSplitLane(idx: number, delta: -1 | 1) {
  const next = idx + delta
  if (next < 0 || next >= form.split_lanes.length) return
  const [item] = form.split_lanes.splice(idx, 1)
  if (!item) return
  form.split_lanes.splice(next, 0, item)
  form.split_lanes.forEach((lane, i) => {
    lane.priority = i
  })
}

function removeSplitLane(idx: number) {
  form.split_lanes.splice(idx, 1)
  form.split_lanes.forEach((lane, i) => {
    lane.priority = i
  })
}

async function submitRule() {
  editorError.value = null
  const process_names = splitPathLines(form.processNamesText)
  const process_paths = splitPathLines(form.processPathsText)
  const dir_prefixes = splitPathLines(form.dirPrefixesText)
  const msix_package_families = splitPathLines(form.msixFamiliesText)
  const cmdline_patterns = splitPathLines(form.cmdlinePatternsText)
  const cwd_prefixes = splitPathLines(form.cwdPrefixesText)

  if (
    !process_names.length &&
    !process_paths.length &&
    !dir_prefixes.length &&
    !msix_package_families.length
  ) {
    editorError.value = tr('至少需要配置进程名称、程序路径、目录前缀或 MSIX 包名之一')
    return
  }
  for (const cwd of cwd_prefixes) {
    if (cwd.split(/[\\/]/).includes('..')) {
      editorError.value = tr('工作目录 (CWD) 前缀不允许包含 .. 路径穿越')
      return
    }
  }
  if (form.action === 'proxy' && form.target_type !== 'default' && !form.target.trim()) {
    editorError.value = tr('请选择或填写出站目标')
    return
  }
  if (
    form.action === 'proxy' &&
    form.target_type === 'static_node' &&
    !(config.value.static_proxies ?? []).some((sp) => sp.name === form.target.trim())
  ) {
    editorError.value = tr('所选跨订阅静态节点不存在，请先在「跨订阅静态节点」中添加')
    return
  }
  if (isWindows.value && form.kill_switch && !killSwitchConfirmed.value) {
    killSwitchConfirmPendingSave.value = true
    killSwitchConfirmOpen.value = true
    return
  }

  const built: AppRule = {
    id: editingRuleId.value ?? (form.id || `app-rule-${Date.now().toString(36)}`),
    name:
      form.name.trim() ||
      process_names[0] ||
      msix_package_families[0] ||
      process_paths[0] ||
      dir_prefixes[0] ||
      tr('应用规则'),
    enabled: form.enabled,
    action: form.action,
    target_type: form.action === 'proxy' ? form.target_type : 'default',
    target: form.action === 'proxy' && form.target_type !== 'default' ? form.target.trim() : null,
    fail_closed: form.fail_closed,
    kill_switch:
      isWindows.value &&
      !formHasRuntimeFilters.value &&
      !formTargetsDirect.value &&
      formHasWfpIdentity.value &&
      form.kill_switch,
    process_names,
    process_paths,
    dir_prefixes,
    msix_package_families,
    cmdline_patterns,
    cwd_prefixes,
    filter_logic: form.filter_logic,
    inherit_children: form.inherit_children,
    allow_quic: form.allowQuicMode === 'allow' ? true : form.allowQuicMode === 'block' ? false : null,
    bypass_tailscale: form.bypass_tailscale,
    bypass_lan_whitelist: form.bypass_lan_whitelist,
    split_lanes: form.split_lanes.map((lane, idx) => ({ ...lane, priority: idx })),
    note: form.note.trim(),
  }

  const next = cloneConfig()
  if (editingRuleId.value) {
    const idx = next.rules.findIndex((r) => r.id === editingRuleId.value)
    if (idx >= 0) next.rules[idx] = built
    else next.rules.push(built)
  } else {
    next.rules.push(built)
  }
  const ok = await saveConfig(next)
  if (ok) editorOpen.value = false
  else editorError.value = store.lastRunError.value ?? tr('保存应用规则失败')
}

// ── Installed Apps & Running Processes Picker Modal ──
const pickerOpen = ref(false)
const pickerTab = ref<'apps' | 'processes'>('apps')
const pickerSearch = ref('')
const pickerLoading = ref(false)
const installedApps = ref<DesktopInstalledApp[]>([])
const runningProcesses = ref<DesktopProcessEntry[]>([])
const pickerReason = ref<string | null>(null)

async function openPicker(initialTab: 'apps' | 'processes' = 'apps') {
  pickerTab.value = initialTab
  pickerSearch.value = ''
  pickerOpen.value = true
  pickerLoading.value = true
  pickerReason.value = null
  try {
    const [appsRes, procRes] = await Promise.all([
      store.listDesktopInstalledApps(false),
      store.listDesktopProcesses(),
    ])
    installedApps.value = appsRes.apps
    runningProcesses.value = procRes.processes
    if (!appsRes.supported && !procRes.supported) {
      pickerReason.value = appsRes.reason || procRes.reason || 'platform'
    }
  } finally {
    pickerLoading.value = false
  }
}

const filteredInstalledApps = computed(() => {
  const q = pickerSearch.value.trim().toLowerCase()
  if (!q) return installedApps.value
  return installedApps.value.filter(
    (app) =>
      app.name.toLowerCase().includes(q) ||
      app.process_name.toLowerCase().includes(q) ||
      (app.package_family ?? '').toLowerCase().includes(q),
  )
})

const filteredRunningProcesses = computed(() => {
  const q = pickerSearch.value.trim().toLowerCase()
  if (!q) return runningProcesses.value
  return runningProcesses.value.filter(
    (proc) =>
      proc.name.toLowerCase().includes(q) ||
      (proc.path ?? '').toLowerCase().includes(q) ||
      (proc.active_instances ?? []).some(
        (inst) =>
          (inst.cmdline_sanitized ?? '').toLowerCase().includes(q) ||
          (inst.cwd ?? '').toLowerCase().includes(q),
      ),
  )
})

function pickInstalledApp(app: DesktopInstalledApp) {
  if (app.protected) return
  if (!editorOpen.value) {
    openCreateRule({ processName: app.process_name, processPath: app.path })
  } else {
    if (!form.name.trim()) form.name = app.name
    if (app.process_name) form.processNamesText = appendLine(form.processNamesText, app.process_name)
    if (app.path) form.processPathsText = appendLine(form.processPathsText, app.path)
  }
  if (!form.name.trim()) form.name = app.name
  if (app.package_family) {
    form.msixFamiliesText = appendLine(form.msixFamiliesText, app.package_family)
  }
  pickerOpen.value = false
}

function pickRunningProcess(proc: DesktopProcessEntry, instance?: ActiveRuntimeInstance) {
  if (proc.protected || instance?.protected) return
  if (!editorOpen.value) {
    openCreateRule({ processName: proc.name, processPath: instance?.path ?? proc.path })
  } else {
    if (!form.name.trim()) form.name = proc.name
    form.processNamesText = appendLine(form.processNamesText, proc.name)
    if (instance?.path ?? proc.path) {
      form.processPathsText = appendLine(form.processPathsText, (instance?.path ?? proc.path)!)
    }
  }
  if (instance?.msix_package_family ?? proc.msix_package_family) {
    form.msixFamiliesText = appendLine(
      form.msixFamiliesText,
      (instance?.msix_package_family ?? proc.msix_package_family)!,
    )
  }
  if (instance?.cwd) {
    form.cwdPrefixesText = appendLine(form.cwdPrefixesText, instance.cwd)
  }
  if (instance?.cmdline_sanitized) {
    form.cmdlinePatternsText = appendLine(form.cmdlinePatternsText, instance.cmdline_sanitized)
  }
  pickerOpen.value = false
}

// ── Consume cross-page AppRuleActionRequest (from ConnectionsView / ProcessTree) ──
watch(
  () => store.appRuleActionRequest.value,
  (req) => {
    if (!req) return
    store.clearAppRuleAction()
    if (req.mode === 'edit' && req.ruleId) {
      const existing = config.value.rules.find((r) => r.id === req.ruleId)
      if (existing) {
        openEditRule(existing)
        return
      }
    }
    if (req.mode === 'split_lane' && req.ruleId) {
      const existing = config.value.rules.find((r) => r.id === req.ruleId)
      if (existing) {
        openEditRule(existing)
        startAddSplitLane({ host: req.host, processName: req.processName })
        return
      }
    }
    openCreateRule({
      processName: req.processName,
      processPath: req.processPath,
      allowQuic: req.allowQuic,
    })
  },
  { immediate: true },
)
</script>

<template>
  <div class="app-rules-panel" :class="{ compact: props.compact }" data-testid="app-rules-panel">
    <!-- Platform / Mode / Engine notices -->
    <div v-if="isMobile" class="ar-notice info">
      <Icon name="info" :size="16" />
      <div class="min0">
        <span>{{ tr('精细应用规则与副通道仅适用于桌面端。') }}</span>
        <button
          v-if="store.isAndroid.value"
          type="button"
          class="btn small"
          @click="store.openPage('apps')"
        >
          {{ tr('前往 Android 应用访问控制') }}
        </button>
      </div>
    </div>

    <template v-else>
      <div v-if="isSandboxPacketTunnel" class="ar-notice warn">
        <Icon name="alert" :size="16" />
        <span>{{ tr('macOS App Sandbox Packet Tunnel 模式不支持按进程识别，应用规则仅在桌面原生 TUN 模式下生效。') }}</span>
      </div>
      <div v-else-if="!snap.tun && config.enabled" class="ar-notice info" data-testid="app-rules-tun-hint">
        <Icon name="info" :size="16" />
        <span class="min0">{{ tr('当前未开启桌面 TUN 模式：按应用规则需开启桌面 TUN 后生效（CLI 托管与自定义本地入口可独立生效）。') }}</span>
        <button type="button" class="btn small" @click="store.openSettings('tun')">
          {{ tr('前往 TUN 设置') }}
        </button>
      </div>
      <div v-if="!isRust && degradations.length" class="ar-notice warn" data-testid="app-rules-degradations">
        <Icon name="alert" :size="16" />
        <div class="min0">
          <strong>{{ tr('Mihomo 内核降级提示（仅 Billow Rust 版支持完整特性）') }}</strong>
          <ul class="ar-degrade-list">
            <li v-for="(item, idx) in degradations" :key="idx">{{ item.message }}</li>
          </ul>
        </div>
      </div>

      <!-- Global Policy Group -->
      <GroupedList :title="tr('全局分应用策略')">
        <ListRow
          :title="tr('启用分应用精细路由')"
          :subtitle="tr('按应用独立指定代理、直连或阻止，支持子进程血缘继承与大流量副通道')"
        >
          <template #actions>
            <Toggle
              :model-value="config.enabled"
              :disabled="busy"
              :label="tr('启用分应用精细路由')"
              data-testid="app-rules-master-toggle"
              @update:model-value="toggleMaster"
            />
          </template>
        </ListRow>

        <ListRow
          :title="tr('未命中应用的默认策略')"
          :subtitle="tr('自动豁免系统核心组件、安全软件、Billow 与内核自身及回环/局域网；默认阻止仅在内核数据面生效，不锁死整机')"
        >
          <template #actions>
            <div class="ar-inline-controls">
              <select
                class="input ar-select"
                :value="config.default_policy"
                :disabled="busy"
                data-testid="app-rules-default-policy"
                @change="changeDefaultPolicy(($event.target as HTMLSelectElement).value as DefaultAppPolicy)"
              >
                <option value="direct">{{ tr('默认直连') }}</option>
                <option value="proxy">{{ tr('默认代理') }}</option>
                <option value="block">{{ tr('默认阻止') }}</option>
              </select>
              <input
                v-if="config.default_policy === 'proxy'"
                class="input ar-target-input"
                type="text"
                list="ar-group-options"
                :value="config.default_target ?? ''"
                :placeholder="tr('默认分流（可选组/节点）')"
                :disabled="busy"
                @change="changeDefaultTarget(($event.target as HTMLInputElement).value)"
              />
            </div>
          </template>
        </ListRow>

        <ListRow
          :title="tr('代理应用默认阻断 UDP/443 QUIC')"
          :subtitle="tr('促使浏览器与客户端稳定回退代理 TCP；可在单条规则中单独开启允许 QUIC')"
        >
          <template #actions>
            <Toggle
              :model-value="config.drop_quic_by_default"
              :disabled="busy"
              :label="tr('代理应用默认阻断 UDP/443 QUIC')"
              @update:model-value="toggleDropQuic"
            />
          </template>
        </ListRow>

        <ListRow
          :title="tr('全局内网 / NAS 直连白名单')"
          :subtitle="tr('已配置 {0} / 32 条私有网段（自动排除本机默认网关，严禁放行 53/853）', { 0: config.lan_bypass_whitelist.length })"
        >
          <template #actions>
            <button type="button" class="btn small" data-testid="app-rules-lan-whitelist-btn" @click="openLanWhitelist">
              {{ tr('管理白名单') }}
            </button>
          </template>
        </ListRow>

        <ListRow
          :title="tr('跨订阅静态节点')"
          :subtitle="tr('已保存 {0} / 64 个静态节点快照（切换订阅后仍可供应用规则固定出站）', { 0: (config.static_proxies ?? []).length })"
        >
          <template #actions>
            <button type="button" class="btn small" data-testid="app-rules-static-proxies-btn" @click="openStaticProxies">
              {{ tr('管理静态节点') }}
            </button>
          </template>
        </ListRow>
      </GroupedList>

      <!-- Per-App Rules List -->
      <GroupedList :title="tr('逐应用规则 ({0})', { 0: config.rules.length })">
        <template #action>
          <div class="ar-toolbar">
            <input
              v-model="query"
              class="input ar-search"
              type="search"
              data-page-search
              :placeholder="tr('搜索应用、进程名或路径')"
            />
            <button type="button" class="btn small" data-testid="app-rules-pick-app" @click="openPicker('apps')">
              {{ tr('选择应用/进程') }}
            </button>
            <button type="button" class="btn small primary" data-testid="app-rules-add" @click="openCreateRule()">
              {{ tr('新建规则') }}
            </button>
          </div>
        </template>

        <div v-if="!filteredRules.length" class="ar-empty">
          <span>{{ config.rules.length ? tr('没有匹配的应用规则') : tr('尚未添加应用规则，可从已安装应用、运行中进程或本地文件快速创建') }}</span>
        </div>

        <div
          v-for="rule in filteredRules"
          :key="rule.id"
          class="ar-rule-row"
          :data-testid="`app-rule-row-${rule.id}`"
        >
          <div class="ar-rule-info min0">
            <div class="ar-rule-head">
              <span class="ar-rule-name">{{ rule.name }}</span>
              <span class="ar-badge" :class="rule.action">{{ actionLabel(rule.action) }}</span>
              <span class="ar-chip mono">{{ targetSummary(rule) }}</span>
              <span v-if="rule.split_lanes.length" class="ar-chip">
                {{ tr('副通道 ×{0}', { 0: rule.split_lanes.length }) }}
              </span>
              <span v-if="rule.cmdline_patterns.length || rule.cwd_prefixes.length" class="ar-chip">
                {{ tr('共享运行时过滤') }}
              </span>
              <span v-if="rule.msix_package_families.length && isWindows" class="ar-chip">MSIX</span>
              <span v-if="rule.kill_switch && isWindows" class="ar-chip warn">Kill Switch</span>
              <span v-if="rule.allow_quic === true" class="ar-chip">QUIC</span>
            </div>
            <div class="ar-rule-sub mono">{{ matchSummary(rule) }}</div>
          </div>

          <div class="ar-rule-actions">
            <button type="button" class="btn small" :disabled="busy" @click="openEditRule(rule)">
              {{ tr('编辑') }}
            </button>
            <button type="button" class="btn small" :disabled="busy" @click="removeRule(rule.id)">
              {{ tr('删除') }}
            </button>
            <Toggle
              :model-value="rule.enabled"
              :disabled="busy"
              :label="rule.name"
              @update:model-value="(v) => toggleRuleEnabled(rule.id, v)"
            />
          </div>
        </div>
      </GroupedList>
    </template>

    <datalist id="ar-group-options">
      <option v-for="g in groupNames" :key="g" :value="g" />
    </datalist>
    <datalist id="ar-node-options">
      <option v-for="n in allNodeNames" :key="n" :value="n" />
    </datalist>
    <datalist id="ar-custom-node-options">
      <option v-for="n in customNodeNames" :key="n" :value="n" />
    </datalist>

    <!-- Rule Editor Modal -->
    <Modal
      v-if="editorOpen"
      :open="editorOpen"
      :title="editingRuleId ? tr('编辑应用规则') : tr('新建应用规则')"
      detent="tall"
      wide
      data-testid="app-rule-editor-modal"
      @close="editorOpen = false"
    >
      <div class="ar-form">
        <p v-if="editorError" class="ar-error" role="alert">{{ editorError }}</p>

        <div class="ar-grid">
          <label class="ar-field">
            <span>{{ tr('规则名称') }}</span>
            <input v-model="form.name" class="input" type="text" :placeholder="tr('例如：Cursor IDE')" />
          </label>
          <label class="ar-field">
            <span>{{ tr('路由动作') }}</span>
            <select v-model="form.action" class="input">
              <option value="proxy">{{ tr('代理 (Proxy)') }}</option>
              <option value="direct">{{ tr('直连 (Direct)') }}</option>
              <option value="block">{{ tr('阻止 (Block)') }}</option>
            </select>
          </label>
        </div>

        <div v-if="form.action === 'proxy'" class="ar-grid">
          <label class="ar-field">
            <span>{{ tr('出站目标类型') }}</span>
            <select v-model="form.target_type" class="input">
              <option value="default">{{ tr('跟随默认分流') }}</option>
              <option value="group">{{ tr('指定策略组') }}</option>
              <option value="node">{{ tr('指定具体节点') }}</option>
              <option value="custom_node">{{ tr('自建节点') }}</option>
              <option value="static_node">{{ tr('跨订阅静态节点') }}</option>
            </select>
          </label>
          <div v-if="form.target_type === 'static_node'" class="ar-field">
            <label for="ar-static-target-select">{{ tr('静态节点目标') }}</label>
            <div class="ar-inline-select" data-testid="app-rule-static-target-row">
              <select
                id="ar-static-target-select"
                v-model="form.target"
                class="input"
                data-testid="app-rule-static-target"
              >
                <option value="">{{ staticProxyNames.length ? tr('请选择跨订阅静态节点') : tr('尚未配置跨订阅静态节点') }}</option>
                <option v-for="n in staticProxyNames" :key="n" :value="n">{{ n }}</option>
                <option
                  v-if="form.target.trim() && !staticProxyNames.includes(form.target.trim())"
                  :value="form.target.trim()"
                >
                  {{ form.target.trim() }} ({{ tr('未找到') }})
                </option>
              </select>
              <button
                type="button"
                class="btn small"
                data-testid="app-rule-manage-static-proxies"
                @click="openStaticProxies"
              >
                {{ tr('管理静态节点') }}
              </button>
            </div>
          </div>
          <label v-else-if="form.target_type !== 'default'" class="ar-field">
            <span>{{ tr('目标名称') }}</span>
            <input
              v-model="form.target"
              class="input"
              :list="form.target_type === 'group' ? 'ar-group-options' : form.target_type === 'custom_node' ? 'ar-custom-node-options' : 'ar-node-options'"
              :placeholder="tr('输入或选择目标')"
            />
          </label>
        </div>

        <!-- Quick pickers & local file resolver -->
        <div class="ar-picker-bar">
          <button type="button" class="btn small" @click="openPicker('apps')">{{ tr('已安装应用') }}</button>
          <button type="button" class="btn small" @click="openPicker('processes')">{{ tr('运行中进程 / 共享运行时') }}</button>
          <div class="ar-resolve-box">
            <input
              v-model="resolvePathInput"
              class="input"
              type="text"
              :placeholder="tr('输入本地 .exe / .lnk / .msix / 目录路径并解析')"
            />
            <button
              type="button"
              class="btn small"
              :disabled="!resolvePathInput.trim() || resolvingPath"
              data-testid="app-rule-resolve-btn"
              @click="resolveLocalAppFile"
            >
              {{ tr('解析路径') }}
            </button>
          </div>
        </div>

        <div class="ar-grid">
          <label class="ar-field">
            <span>{{ tr('进程名称（每行一个）') }}</span>
            <textarea v-model="form.processNamesText" class="input ar-textarea mono" rows="2" placeholder="Cursor.exe" />
          </label>
          <label class="ar-field">
            <span>{{ tr('程序完整路径（每行一个）') }}</span>
            <textarea v-model="form.processPathsText" class="input ar-textarea mono" rows="2" />
          </label>
        </div>

        <div class="ar-grid">
          <label class="ar-field">
            <span>{{ tr('目录前缀（每行一个）') }}</span>
            <textarea v-model="form.dirPrefixesText" class="input ar-textarea mono" rows="2" />
          </label>
          <label v-if="isWindows" class="ar-field">
            <span>{{ tr('Windows MSIX PackageFamily（更新后持续生效）') }}</span>
            <textarea v-model="form.msixFamiliesText" class="input ar-textarea mono" rows="2" placeholder="Microsoft.WindowsTerminal_8wekyb3d8bbwe" />
          </label>
        </div>

        <!-- Shared runtime filters -->
        <div class="ar-section-head">
          <strong>{{ tr('共享运行时精细过滤（node / python / pwsh 等，Billow Rust 原生）') }}</strong>
          <select v-model="form.filter_logic" class="input ar-mini-select">
            <option value="and">{{ tr('同时满足 (AND)') }}</option>
            <option value="or">{{ tr('满足任一 (OR)') }}</option>
          </select>
        </div>
        <div class="ar-grid">
          <label class="ar-field">
            <span>{{ tr('命令行模式（支持 * / ? 通配符，每行一条）') }}</span>
            <textarea v-model="form.cmdlinePatternsText" class="input ar-textarea mono" rows="2" placeholder="*mcp-server*" />
          </label>
          <label class="ar-field">
            <span>{{ tr('绝对工作目录 CWD 前缀（拒绝 .. 穿越，每行一条）') }}</span>
            <textarea v-model="form.cwdPrefixesText" class="input ar-textarea mono" rows="2" placeholder="C:\Users\dev\project" />
          </label>
        </div>

        <!-- Behavior & safety flags -->
        <div class="ar-grid">
          <label class="ar-field">
            <span>{{ tr('UDP/443 QUIC 策略') }}</span>
            <select v-model="form.allowQuicMode" class="input">
              <option value="default">{{ tr('跟随全局默认') }}</option>
              <option value="allow">{{ tr('允许 QUIC 走代理（需上游支持 UDP）') }}</option>
              <option value="block">{{ tr('阻断 QUIC 回退 TCP') }}</option>
            </select>
          </label>
          <label class="ar-field">
            <span>{{ tr('备注（可选）') }}</span>
            <input v-model="form.note" class="input" type="text" />
          </label>
        </div>

        <div class="ar-checks">
          <label class="ar-check"><input v-model="form.inherit_children" type="checkbox" /> {{ tr('继承衍生子进程（含墓碑桥接）') }}</label>
          <label class="ar-check"><input v-model="form.fail_closed" type="checkbox" /> {{ tr('目标失效时阻断 (Fail-Closed)') }}</label>
          <label v-if="form.action === 'proxy'" class="ar-check"><input v-model="form.bypass_tailscale" type="checkbox" /> {{ tr('放行 Tailscale 网段直连') }}</label>
          <label v-if="form.action === 'proxy'" class="ar-check"><input v-model="form.bypass_lan_whitelist" type="checkbox" /> {{ tr('放行全局内网/NAS 直连白名单') }}</label>
          <label v-if="isWindows" class="ar-check" :title="formKillSwitchDisabledReason ?? undefined">
            <input
              type="checkbox"
              :checked="form.kill_switch"
              :disabled="Boolean(formKillSwitchDisabledReason)"
              data-testid="app-rule-kill-switch-toggle"
              @change="onKillSwitchToggle($event)"
            />
            {{ tr('按应用持久化 WFP Kill Switch') }}
          </label>
        </div>
        <p v-if="isWindows && formKillSwitchDisabledReason" class="ar-hint">{{ formKillSwitchDisabledReason }}</p>

        <!-- Split-lanes (up to 16) -->
        <div v-if="form.action === 'proxy'" class="ar-split-section">
          <div class="ar-section-head">
            <strong>{{ tr('大流量副通道例外 ({0}/16)', { 0: form.split_lanes.length }) }}</strong>
            <button type="button" class="btn small" data-testid="app-rule-add-split-lane" @click="startAddSplitLane()">
              {{ tr('添加副通道') }}
            </button>
          </div>
          <p class="ar-hint">{{ tr('按优先级从上到下匹配衍生子进程名、自定义域名或 4 套内置预设；DNS 端口 53/853 永不直连绕过。') }}</p>

          <div v-for="(lane, idx) in form.split_lanes" :key="lane.id" class="ar-lane-row">
            <div class="min0">
              <div class="ar-rule-head">
                <span class="ar-rule-name">{{ lane.name || lane.id }}</span>
                <span class="ar-chip">{{ lane.action === 'target' ? (lane.target || tr('备用目标')) : lane.action === 'default_rules' ? tr('默认分流') : lane.action === 'block' ? tr('阻止') : tr('直连') }}</span>
                <span v-for="p in lane.presets" :key="p" class="ar-chip">{{ presetLabel(p) }}</span>
              </div>
              <div class="ar-rule-sub mono">
                {{ [
                  lane.child_processes.length ? `${tr('子进程')}: ${lane.child_processes.join(', ')}` : '',
                  lane.domains.length ? `${tr('域名')}: ${lane.domains.slice(0, 3).join(', ')}` : '',
                ].filter(Boolean).join(' · ') }}
              </div>
            </div>
            <div class="ar-rule-actions">
              <button type="button" class="btn small" :disabled="idx === 0" @click="moveSplitLane(idx, -1)">↑</button>
              <button type="button" class="btn small" :disabled="idx === form.split_lanes.length - 1" @click="moveSplitLane(idx, 1)">↓</button>
              <button type="button" class="btn small" @click="startEditSplitLane(idx)">{{ tr('编辑') }}</button>
              <button type="button" class="btn small" @click="removeSplitLane(idx)">{{ tr('删除') }}</button>
            </div>
          </div>

          <!-- Inline split-lane editor -->
          <div v-if="editingLaneIndex !== null" class="ar-lane-editor" data-testid="split-lane-editor">
            <div class="ar-grid">
              <label class="ar-field">
                <span>{{ tr('副通道名称') }}</span>
                <input v-model="laneForm.name" class="input" type="text" :placeholder="tr('例如：开发包下载')" />
              </label>
              <label class="ar-field">
                <span>{{ tr('副通道出站') }}</span>
                <select v-model="laneForm.action" class="input">
                  <option value="direct">{{ tr('受控直连') }}</option>
                  <option value="default_rules">{{ tr('跟随默认分流') }}</option>
                  <option value="target">{{ tr('指定备用策略组/节点') }}</option>
                  <option value="block">{{ tr('阻止') }}</option>
                </select>
              </label>
            </div>
            <label v-if="laneForm.action === 'target'" class="ar-field">
              <span>{{ tr('备用目标') }}</span>
              <input v-model="laneForm.target" class="input" list="ar-group-options" :placeholder="tr('输入或选择策略组/节点')" />
            </label>
            <div class="ar-field">
              <span>{{ tr('4 套内置高流量预设（点击预览域名）') }}</span>
              <div class="ar-preset-list">
                <div v-for="preset in presets" :key="preset.id" class="ar-preset-item">
                  <label class="ar-check">
                    <input
                      type="checkbox"
                      :checked="laneForm.presets.includes(preset.id as SplitLanePreset)"
                      @change="toggleLanePreset(preset.id as SplitLanePreset)"
                    />
                    <span>{{ presetLabel(preset.id) }}</span>
                  </label>
                  <button
                    type="button"
                    class="btn small"
                    @click="previewPresetId = previewPresetId === preset.id ? null : preset.id"
                  >
                    {{ previewPresetId === preset.id ? tr('收起域名') : tr('预览 ({0})', { 0: preset.domains.length }) }}
                  </button>
                </div>
              </div>
              <div v-if="previewPresetId" class="ar-preset-preview">
                <div class="ar-hint">{{ presetDesc(previewPresetId) }}</div>
                <div class="mono ar-preset-domains">
                  {{ (presets.find((p) => p.id === previewPresetId)?.domains ?? []).join(', ') }}
                </div>
              </div>
            </div>
            <div class="ar-grid">
              <label class="ar-field">
                <span>{{ tr('衍生子进程名（逗号分隔）') }}</span>
                <input v-model="laneForm.childProcessesText" class="input mono" placeholder="git.exe, cargo.exe, npm" />
              </label>
              <label class="ar-field">
                <span>{{ tr('自定义域名（精确 / +. / *.，每行一条）') }}</span>
                <textarea v-model="laneForm.domainsText" class="input ar-textarea mono" rows="2" placeholder="+.npmjs.org" />
              </label>
            </div>
            <div class="ar-rule-actions">
              <button type="button" class="btn small" @click="editingLaneIndex = null">{{ tr('取消') }}</button>
              <button type="button" class="btn small primary" data-testid="split-lane-commit" @click="commitSplitLane">
                {{ tr('确认副通道') }}
              </button>
            </div>
          </div>
        </div>
      </div>

      <template #footer>
        <button type="button" class="btn" @click="editorOpen = false">{{ tr('取消') }}</button>
        <button type="button" class="btn primary" :disabled="busy" data-testid="app-rule-save" @click="submitRule">
          {{ tr('保存规则') }}
        </button>
      </template>
    </Modal>

    <!-- Installed Apps & Running Processes Picker Modal -->
    <Modal
      v-if="pickerOpen"
      :open="pickerOpen"
      :title="tr('选择应用或运行中进程')"
      detent="tall"
      wide
      data-testid="app-rule-picker-modal"
      @close="pickerOpen = false"
    >
      <div class="ar-picker">
        <div class="ar-toolbar">
          <div class="ar-inline-controls">
            <button
              type="button"
              class="btn small"
              :class="{ primary: pickerTab === 'apps' }"
              @click="pickerTab = 'apps'"
            >
              {{ tr('已安装应用 ({0})', { 0: installedApps.length }) }}
            </button>
            <button
              type="button"
              class="btn small"
              :class="{ primary: pickerTab === 'processes' }"
              @click="pickerTab = 'processes'"
            >
              {{ tr('运行中进程 ({0})', { 0: runningProcesses.length }) }}
            </button>
          </div>
          <input v-model="pickerSearch" class="input ar-search" type="search" :placeholder="tr('搜索名称、路径或命令行')" />
        </div>

        <p v-if="pickerLoading" class="ar-hint">{{ tr('正在读取列表…') }}</p>
        <p v-else-if="pickerReason" class="ar-hint">
          {{ pickerReason === 'sandbox' ? tr('当前沙盒模式不支持枚举系统进程') : tr('当前平台不支持枚举应用进程') }}
        </p>

        <div v-else-if="pickerTab === 'apps'" class="ar-picker-list">
          <div v-for="app in filteredInstalledApps" :key="`${app.name}-${app.process_name}-${app.package_family ?? ''}`" class="ar-picker-row">
            <div class="ar-picker-app min0">
              <img v-if="app.icon" :src="app.icon" alt="" class="ar-app-icon" />
              <div class="min0">
                <div class="ar-rule-head">
                  <span class="ar-rule-name">{{ app.name }}</span>
                  <span v-if="app.is_msix" class="ar-chip">MSIX</span>
                  <span v-if="app.protected" class="ar-chip warn">{{ tr('防环路受保护') }}</span>
                </div>
                <div class="ar-rule-sub mono">{{ app.package_family || app.path || app.process_name }}</div>
              </div>
            </div>
            <button type="button" class="btn small" :disabled="app.protected" @click="pickInstalledApp(app)">
              {{ tr('选择') }}
            </button>
          </div>
        </div>

        <div v-else class="ar-picker-list">
          <div v-for="proc in filteredRunningProcesses" :key="proc.name" class="ar-proc-group">
            <div class="ar-picker-row">
              <div class="min0">
                <div class="ar-rule-head">
                  <span class="ar-rule-name">{{ proc.name }}</span>
                  <span v-if="proc.is_shared_runtime" class="ar-chip">{{ tr('共享运行时') }}</span>
                  <span v-if="proc.protected" class="ar-chip warn">{{ tr('防环路受保护') }}</span>
                </div>
                <div class="ar-rule-sub mono">{{ proc.path || proc.msix_package_family || proc.name }}</div>
              </div>
              <button type="button" class="btn small" :disabled="proc.protected" @click="pickRunningProcess(proc)">
                {{ tr('选择') }}
              </button>
            </div>
            <div
              v-for="inst in proc.active_instances ?? []"
              :key="inst.pid"
              class="ar-instance-row"
            >
              <div class="min0">
                <div class="ar-rule-sub mono">PID {{ inst.pid }} · {{ inst.cmdline_sanitized || inst.name }}</div>
                <div v-if="inst.cwd" class="ar-rule-sub mono">CWD: {{ inst.cwd }}</div>
              </div>
              <button
                type="button"
                class="btn small"
                :disabled="inst.protected"
                @click="pickRunningProcess(proc, inst)"
              >
                {{ tr('预填过滤') }}
              </button>
            </div>
          </div>
        </div>
      </div>
    </Modal>

    <!-- Global LAN / NAS Whitelist Modal -->
    <Modal
      v-if="lanModalOpen"
      :open="lanModalOpen"
      :title="tr('全局内网 / NAS 直连白名单')"
      :subtitle="tr('最多 32 条私有网段；自动排除默认网关，严禁放行 53 / 853 端口')"
      detent="medium"
      wide
      data-testid="lan-whitelist-modal"
      @close="lanModalOpen = false"
    >
      <div class="ar-form">
        <p v-if="lanError" class="ar-error" role="alert">{{ lanError }}</p>
        <div class="ar-grid">
          <input v-model="newLanCidr" class="input mono" :placeholder="tr('私有 IP / CIDR，如 192.168.1.0/24')" />
          <input v-model="newLanPorts" class="input mono" :placeholder="tr('可选端口（逗号分隔，禁 53/853）')" />
          <input v-model="newLanNote" class="input" :placeholder="tr('备注（如 NAS）')" />
          <button type="button" class="btn small primary" @click="addLanEntry">{{ tr('添加条目') }}</button>
        </div>

        <div v-for="(entry, idx) in lanDraft" :key="`${entry.cidr}-${idx}`" class="ar-picker-row">
          <div class="min0 mono">
            {{ entry.cidr }}
            <span v-if="entry.ports?.length"> : {{ entry.ports.join(',') }}</span>
            <span v-if="entry.note" class="ar-hint"> ({{ entry.note }})</span>
          </div>
          <button type="button" class="btn small" @click="removeLanEntry(idx)">{{ tr('移除') }}</button>
        </div>
      </div>

      <template #footer>
        <button type="button" class="btn" @click="lanModalOpen = false">{{ tr('取消') }}</button>
        <button type="button" class="btn primary" :disabled="busy" @click="saveLanWhitelist">{{ tr('保存白名单') }}</button>
      </template>
    </Modal>

    <!-- Cross-Subscription Static Proxies Modal (R3) -->
    <Modal
      v-if="staticModalOpen"
      :open="staticModalOpen"
      :title="tr('跨订阅静态节点')"
      :subtitle="tr('最多 64 个单节点快照；切换订阅后仍可供应用规则固定出站')"
      detent="tall"
      wide
      data-testid="static-proxies-modal"
      @close="staticModalOpen = false"
    >
      <div class="ar-form">
        <p v-if="staticError" class="ar-error" role="alert">{{ staticError }}</p>
        <div class="ar-grid">
          <label class="ar-field">
            <span>{{ tr('静态节点名称') }}</span>
            <input
              v-model="staticForm.name"
              class="input"
              data-testid="static-proxy-name-input"
              :placeholder="tr('例如：JP-Static-01')"
            />
          </label>
          <label class="ar-field">
            <span>{{ tr('来源说明（可选）') }}</span>
            <input
              v-model="staticForm.source_profile"
              class="input"
              data-testid="static-proxy-source-input"
              :placeholder="tr('例如：主订阅快照')"
            />
          </label>
        </div>
        <label class="ar-field">
          <span>{{ tr('单节点 YAML（Clash proxies 条目对象）') }}</span>
          <textarea
            v-model="staticForm.raw_yaml"
            class="input ar-textarea mono"
            rows="4"
            data-testid="static-proxy-yaml-input"
            placeholder="name: JP-Static-01&#10;type: vless&#10;server: example.com&#10;port: 443"
          />
        </label>
        <div class="ar-rule-actions">
          <button
            v-if="editingStaticIndex !== null"
            type="button"
            class="btn small"
            @click="resetStaticForm"
          >
            {{ tr('取消编辑') }}
          </button>
          <button
            type="button"
            class="btn small primary"
            data-testid="static-proxy-commit-btn"
            @click="commitStaticProxy"
          >
            {{ editingStaticIndex !== null ? tr('更新静态节点') : tr('添加到列表') }}
          </button>
        </div>

        <div v-if="!staticDraft.length" class="ar-empty">
          <span>{{ tr('尚未添加跨订阅静态节点') }}</span>
        </div>
        <div v-for="(sp, idx) in staticDraft" :key="`${sp.id}-${idx}`" class="ar-picker-row">
          <div class="min0">
            <div class="ar-rule-head">
              <span class="ar-rule-name">{{ sp.name }}</span>
              <span v-if="sp.source_profile" class="ar-chip">{{ sp.source_profile }}</span>
            </div>
            <div class="ar-rule-sub mono" :data-testid="`static-proxy-summary-${idx}`">
              {{ summarizeStaticProxyYaml(sp.raw_yaml) }}
            </div>
          </div>
          <div class="ar-rule-actions">
            <button type="button" class="btn small" @click="startEditStaticProxy(idx)">{{ tr('编辑') }}</button>
            <button type="button" class="btn small" @click="removeStaticProxy(idx)">{{ tr('移除') }}</button>
          </div>
        </div>
      </div>

      <template #footer>
        <button type="button" class="btn" @click="staticModalOpen = false">{{ tr('取消') }}</button>
        <button type="button" class="btn primary" :disabled="busy" data-testid="static-proxy-save-btn" @click="saveStaticProxies">
          {{ tr('保存静态节点') }}
        </button>
      </template>
    </Modal>

    <!-- Per-App Persistent WFP Kill Switch Risk Confirmation Modal (R8) -->
    <Modal
      v-if="killSwitchConfirmOpen"
      :open="killSwitchConfirmOpen"
      :title="tr('确认开启按应用持久化 WFP Kill Switch')"
      detent="auto"
      @close="cancelEnableKillSwitch"
    >
      <div class="ar-form" data-testid="app-rule-kill-switch-confirm-modal">
        <p class="ar-hint">
          {{ tr('开启后将通过 Windows 原生 WFP 注册持久化阻断规则（仅作用于当前规则配置的程序路径或 MSIX PackageFamily）。') }}
        </p>
        <p class="ar-hint">
          {{ tr('当 Billow 服务停止、意外崩溃、引擎离线、系统重启或绑定目标失效时，该应用将被持久化阻断联网以防止直连泄漏。') }}
        </p>
        <p class="ar-hint">
          {{ tr('如需紧急恢复联网，可在「设置 › TUN 与接管」点击「紧急解除网络锁」，或在管理员终端执行 billow-service unlock-all。') }}
        </p>
      </div>
      <template #footer>
        <button type="button" class="btn" data-testid="app-rule-kill-switch-cancel" @click="cancelEnableKillSwitch">
          {{ tr('取消') }}
        </button>
        <button type="button" class="btn primary" data-testid="app-rule-kill-switch-confirm" @click="confirmEnableKillSwitch">
          {{ tr('确认开启') }}
        </button>
      </template>
    </Modal>
  </div>
</template>

<style scoped>
.app-rules-panel {
  display: flex;
  flex-direction: column;
  gap: var(--group-gap, 16px);
  width: 100%;
  max-width: 1020px;
  min-width: 0;
}

.ar-notice {
  display: flex;
  align-items: flex-start;
  gap: 10px;
  padding: 12px 14px;
  border-radius: 10px;
  font-size: 13px;
  line-height: 1.45;
  color: var(--text);
  background: var(--surface-2);
}

.ar-notice.warn {
  background: var(--fair-soft);
}

.ar-degrade-list {
  margin: 4px 0 0;
  padding-left: 18px;
  font-size: 12.5px;
  color: var(--text-2);
}

.ar-inline-controls,
.ar-toolbar {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 8px;
}

.ar-select {
  min-width: 120px;
}

.ar-target-input {
  min-width: 180px;
}

.ar-search {
  min-width: 160px;
  flex: 1 1 180px;
}

.ar-empty {
  padding: 20px 16px;
  font-size: 13px;
  color: var(--text-2);
  text-align: center;
}

.ar-rule-row {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  padding: 12px 16px;
  border-top: 1px solid var(--separator);
  min-width: 0;
}

.app-rules-panel.compact .ar-rule-row {
  flex-direction: column;
  align-items: stretch;
}

.ar-rule-info {
  display: flex;
  flex-direction: column;
  gap: 4px;
}

.ar-rule-head {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 6px;
}

.ar-rule-name {
  font-weight: 600;
  font-size: 13.5px;
  color: var(--text);
}

.ar-rule-sub {
  font-size: 12px;
  color: var(--text-2);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.ar-badge,
.ar-chip {
  font-size: 11px;
  line-height: 1.4;
  padding: 1px 7px;
  border-radius: 999px;
  background: var(--surface-2);
  color: var(--text-2);
}

.ar-badge.proxy {
  background: var(--accent-soft);
  color: var(--accent-ink);
}

.ar-badge.direct {
  background: var(--good-soft);
  color: var(--good-ink);
}

.ar-badge.block,
.ar-chip.warn {
  background: var(--fair-soft);
  color: var(--fair-ink);
}

.ar-rule-actions {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 6px;
  flex: none;
}

.ar-form {
  display: flex;
  flex-direction: column;
  gap: 14px;
}

.ar-grid {
  display: grid;
  grid-template-columns: repeat(auto-fit, minmax(220px, 1fr));
  gap: 10px 12px;
}

.ar-field {
  display: flex;
  flex-direction: column;
  gap: 5px;
  font-size: 12.5px;
  color: var(--text-2);
  min-width: 0;
}

.ar-inline-select {
  display: flex;
  align-items: center;
  gap: 6px;
  min-width: 0;
}

.ar-inline-select > .input {
  flex: 1 1 auto;
  min-width: 0;
}

.ar-inline-select > .btn {
  flex: none;
  white-space: nowrap;
}

.ar-textarea {
  resize: vertical;
  min-height: 54px;
}

.ar-picker-bar {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 8px;
}

.ar-picker-bar .ar-resolve-box {
  display: flex;
  align-items: center;
  flex: 1 1 260px;
  gap: 6px;
  min-width: 0;
}

.ar-picker-bar .ar-resolve-box > .input {
  flex: 1 1 auto;
  min-width: 0;
}

.ar-picker-bar .ar-resolve-box > .btn {
  flex: none;
  white-space: nowrap;
}

.ar-section-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  flex-wrap: wrap;
  gap: 8px;
  padding-top: 6px;
  border-top: 1px solid var(--separator);
  font-size: 13px;
}

.ar-mini-select {
  width: auto;
  min-width: 140px;
}

.ar-checks {
  display: flex;
  flex-wrap: wrap;
  gap: 10px 18px;
}

.ar-check {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  font-size: 13px;
  color: var(--text);
  cursor: pointer;
}

.ar-hint {
  margin: 0;
  font-size: 12px;
  color: var(--text-2);
}

.ar-error {
  margin: 0;
  padding: 8px 10px;
  border-radius: 8px;
  background: var(--poor-soft);
  color: var(--poor-ink);
  font-size: 12.5px;
}

.ar-split-section {
  display: flex;
  flex-direction: column;
  gap: 10px;
}

.ar-lane-row {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
  padding: 8px 0;
  border-top: 1px solid var(--separator);
}

.ar-lane-editor {
  display: flex;
  flex-direction: column;
  gap: 10px;
  padding-top: 10px;
  border-top: 1px dashed var(--separator);
}

.ar-preset-list {
  display: flex;
  flex-direction: column;
  gap: 6px;
}

.ar-preset-item {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
}

.ar-preset-preview {
  margin-top: 6px;
  padding: 8px 10px;
  border-radius: 8px;
  background: var(--surface-2);
}

.ar-preset-domains {
  margin-top: 4px;
  font-size: 11.5px;
  color: var(--text);
  word-break: break-all;
}

.ar-picker {
  display: flex;
  flex-direction: column;
  gap: 12px;
}

.ar-picker-list {
  display: flex;
  flex-direction: column;
  max-height: 420px;
  overflow: auto;
}

.ar-picker-row {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
  padding: 8px 4px;
  border-top: 1px solid var(--separator);
  min-width: 0;
}

.ar-picker-app {
  display: flex;
  align-items: center;
  gap: 10px;
}

.ar-app-icon {
  width: 24px;
  height: 24px;
  border-radius: 6px;
  object-fit: contain;
  flex: none;
}

.ar-proc-group {
  display: flex;
  flex-direction: column;
}

.ar-instance-row {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
  padding: 6px 4px 6px 20px;
  background: var(--surface-2);
  border-top: 1px solid var(--separator);
}
</style>
