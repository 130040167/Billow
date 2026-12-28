<script setup lang="ts">
import { computed, onMounted, ref, watch } from 'vue'
import AppUpdateProgress from '../../components/AppUpdateProgress.vue'
import Icon from '../../components/Icon.vue'
import Modal from '../../components/Modal.vue'
import Segmented from '../../components/Segmented.vue'
import SelectField from '../../components/SelectField.vue'
import Toggle from '../../components/Toggle.vue'
import SettingsRow from '../../components/settings/SettingsRow.vue'
import SettingsSection from '../../components/settings/SettingsSection.vue'
import { t, tr } from '../../lib/i18n'
import { formatBytes, formatKernelVersion } from '../../lib/format'
import { useSettingsSave } from '../../lib/settings/save'
import { useServerMode } from '../../lib/webSession'
import { useStore } from '../../lib/store'
import {
  defaultExternalController,
  emptySniffPorts,
  RUNTIME_LOG_LEVELS,
  type ExternalControllerSettings,
  type KernelChannel,
  type KernelEngine,
  type RuntimeLogLevel,
} from '../../lib/types'

defineProps<{ compact?: boolean }>()
const store = useStore()
const serverMode = useServerMode()
const { current, save } = useSettingsSave()
const snap = computed(() => store.snapshot.value)
const kernel = computed(() => store.kernel.value)
const edition = computed(() => serverMode.value ? null : store.app.value?.edition ?? null)
const serverEngines = [
  { id: 'mihomo', label: 'Mihomo' },
  { id: 'rust', label: 'Rust' },
] as const
const isMobile = computed(() => store.isAndroid.value || store.isIos.value)
const showExternalController = computed(() => !isMobile.value || serverMode.value)

// ── External Controller API (R12): default off with loopback isolation & mandatory secret for LAN.
const extCtrl = computed<ExternalControllerSettings>(
  () => current.value.external_controller ?? defaultExternalController(),
)
const extBind = ref(extCtrl.value.bind || '127.0.0.1')
const extPort = ref(String(extCtrl.value.port || 9090))
const extSecret = ref(extCtrl.value.secret || '')
const extSecretVisible = ref(false)
const extError = ref<string | null>(null)
const extFocused = ref(false)

watch(
  extCtrl,
  (next) => {
    if (extFocused.value) return
    extBind.value = next.bind || '127.0.0.1'
    extPort.value = String(next.port || 9090)
    extSecret.value = next.secret || ''
  },
  { deep: true },
)

const EXT_BIND_OPTIONS = computed(() => [
  { id: '127.0.0.1', label: tr('仅本机（127.0.0.1）') },
  { id: '0.0.0.0', label: tr('局域网（0.0.0.0）') },
])

function isLoopbackBind(addr: string): boolean {
  const cleaned = addr.trim().toLowerCase()
  return !cleaned || cleaned === '127.0.0.1' || cleaned === 'localhost' || cleaned === '::1' || cleaned === '[::1]'
}

const extIsLan = computed(() => !isLoopbackBind(extBind.value))
const extDirty = computed(
  () =>
    extBind.value.trim() !== (extCtrl.value.bind || '127.0.0.1') ||
    extPort.value.trim() !== String(extCtrl.value.port || 9090) ||
    extSecret.value !== (extCtrl.value.secret || ''),
)

function generateExtSecret() {
  const alphabet = 'ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789'
  const bytes = new Uint8Array(24)
  if (typeof crypto !== 'undefined' && typeof crypto.getRandomValues === 'function') {
    crypto.getRandomValues(bytes)
  } else {
    for (let i = 0; i < bytes.length; i++) bytes[i] = Math.floor(Math.random() * 256)
  }
  extSecret.value = Array.from(bytes, (b) => alphabet[b % alphabet.length]).join('')
  extSecretVisible.value = true
  extError.value = null
}

function validateExtController(enabled: boolean): ExternalControllerSettings | null {
  const bind = extBind.value.trim() || '127.0.0.1'
  const rawPort = extPort.value.trim()
  const port = Number(rawPort)
  if (!/^\d+$/.test(rawPort) || !Number.isInteger(port) || port < 1 || port > 65535) {
    extError.value = tr('端口必须是 1–65535 的整数')
    return null
  }
  const secret = extSecret.value.trim()
  if (enabled && !isLoopbackBind(bind) && !secret) {
    extError.value = tr('开放至局域网（非 127.0.0.1）时必须设置非空密钥 Secret')
    return null
  }
  extError.value = null
  return {
    ...extCtrl.value,
    enabled,
    bind,
    port,
    secret,
  }
}

async function toggleExternalController(enabled: boolean) {
  const payload = validateExtController(enabled)
  if (!payload) return
  await save({ external_controller: payload }, { quiet: false })
}

async function saveExternalController() {
  const payload = validateExtController(extCtrl.value.enabled)
  if (!payload) return
  await save({ external_controller: payload }, { quiet: false })
}

const extApiHost = computed(() => (extIsLan.value ? '127.0.0.1' : extCtrl.value.bind || '127.0.0.1'))
const extApiUrl = computed(() => `http://${extApiHost.value}:${extCtrl.value.port || 9090}`)
const zashboardUrl = computed(() => {
  const params = new URLSearchParams({
    http: 'true',
    hostname: extApiHost.value,
    port: String(extCtrl.value.port || 9090),
    ...(extCtrl.value.secret ? { secret: extCtrl.value.secret } : {}),
  })
  return `https://board.zash.run.place/#/setup?${params.toString()}`
})
const metacubexdUrl = computed(() => {
  const params = new URLSearchParams({
    http: 'true',
    hostname: extApiHost.value,
    port: String(extCtrl.value.port || 9090),
    ...(extCtrl.value.secret ? { secret: extCtrl.value.secret } : {}),
  })
  return `https://metacubex.github.io/metacubexd/#/setup?${params.toString()}`
})

async function copyExtApi() {
  await store.copyText(extApiUrl.value, tr('已复制外置控制 API 地址'))
}
async function copyExtSecret() {
  if (!extCtrl.value.secret) return
  await store.copyText(extCtrl.value.secret, tr('已复制控制接口密钥'))
}
async function copyZashboardLink() {
  await store.copyText(zashboardUrl.value, tr('已复制 Zashboard 快捷连接链接'))
}
async function copyMetaCubeXdLink() {
  await store.copyText(metacubexdUrl.value, tr('已复制 MetaCubeXD 快捷连接链接'))
}
const activeEngine = computed<KernelEngine>(() => edition.value ?? snap.value.engine)
const canUpdateMihomo = computed(() => !store.isIos.value && edition.value !== 'rust')
const visibleIosEngines = computed(() => {
  const target = edition.value ?? store.iosSelected.value ?? snap.value.engine
  const matched = store.iosEngines.value.filter((row) => row.engine === target)
  return matched.length ? matched : store.iosEngines.value.slice(0, 1)
})

const engines = computed(() => store.engines.value)
const engineName = (id: string | null) => (id === 'rust' ? 'Rust' : id === 'mihomo' ? 'Mihomo' : '—')
const installedVersion = computed(() => {
  const version = activeEngine.value === 'mihomo'
    ? kernel.value.version ?? engines.value?.mihomo.version : engines.value?.rust.version
  return formatKernelVersion(version)
})
const runningVersion = computed(() =>
  snap.value.kernel_running && snap.value.running_engine === activeEngine.value
    ? formatKernelVersion(snap.value.engine_version) : null,
)
const currentVersion = computed(() => runningVersion.value ?? installedVersion.value)
const engineIssue = computed(() => {
  if (activeEngine.value === 'mihomo') {
    if (!kernel.value.ready && engines.value?.mihomo.available === false) return tr('当前安装包未找到 Mihomo')
  } else if (engines.value?.rust.available === false) {
    return tr('当前安装包未找到 Rust 内核')
  }
  return ''
})
const engineStatus = computed(() => {
  const state = snap.value
  if (!state.kernel_running) return tr('未运行')
  if (state.running_engine && state.running_engine !== activeEngine.value) {
    return tr('当前运行 {0}', { 0: [engineName(state.running_engine), formatKernelVersion(state.engine_version)].filter(Boolean).join(' ') })
  }
  const status = state.connected ? tr('正在承载流量') : tr('已启动')
  if (runningVersion.value && installedVersion.value && runningVersion.value !== installedVersion.value) {
    return tr('{0} · 已安装 {1}', { 0: status, 1: installedVersion.value })
  }
  return status
})
const kernelIssues = computed(() => {
  const issues = [
    !store.isIos.value && engineIssue.value,
    snap.value.failure && tr(snap.value.failure),
    canUpdateMihomo.value && kernel.value.failure && tr(kernel.value.failure),
  ]
  return [...new Set(issues.filter((text): text is string => Boolean(text)))]
})
onMounted(() => {
  void store.refreshEngines()
})
watch(() => store.busy.kernel, (busy, wasBusy) => {
  if (wasBusy && !busy) void store.refreshEngines()
})
watch(store.isIos, (ios) => {
  if (ios) void store.refreshIosVpn()
}, { immediate: true })

const CHANNELS = computed<{ id: KernelChannel; label: string }[]>(() => [
  { id: 'stable', label: tr('稳定版') },
  { id: 'preview', label: tr('预览版') },
])
const LOG_LEVELS = computed(() => [
  { value: '', label: tr('按配置（{0}）', { 0: snap.value.config_values.log_level ?? 'info' }) },
  { value: 'debug', label: tr('调试') },
  { value: 'info', label: tr('信息') },
  { value: 'warning', label: tr('警告') },
  { value: 'error', label: tr('错误') },
  { value: 'silent', label: tr('静默') },
])

async function onLogLevelChange(raw: string | number) {
  const value = String(raw)
  if (!value) {
    await save({ log_level: null })
    return
  }
  if ((RUNTIME_LOG_LEVELS as readonly string[]).includes(value)) {
    await store.setRuntimeLogLevel(value as RuntimeLogLevel)
    return
  }
  await save({ log_level: value })
}

const updateOffered = computed(() => store.isAndroid.value && Boolean(store.appUpdate.offer.value))
const updateBusy = computed(() => (store.isAndroid.value ? store.appUpdate.busy.value : Boolean(store.busy.kernel)))
const updateLabel = computed(() => {
  if (store.isAndroid.value && ['downloading', 'installing'].includes(store.appUpdate.status.value)) return tr('更新中')
  if (updateBusy.value) return tr('检查中')
  return updateOffered.value ? tr('下载') : tr('检查更新')
})
const updateSubtitle = computed(() => {
  if (!store.isAndroid.value) return ''
  const status = store.appUpdate.status.value
  if (store.appUpdate.busy.value) return ''
  if (status === 'error' && store.appUpdate.error.value) return tr('更新失败：') + store.appUpdate.error.value
  if (store.appUpdate.offer.value) return tr('发现新版本 v{0}，内核随应用一并更新', { 0: store.appUpdate.offer.value.version })
  if (status === 'current') return tr('当前 Billow 与内核均已是最新版本')
  return tr('随 Billow 一同更新')
})
async function onCheckUpdate() {
  if (!store.isAndroid.value) {
    await store.refreshKernel()
    return
  }
  if (store.appUpdate.offer.value) {
    await store.appUpdate.install()
    return
  }
  await store.appUpdate.check(false)
}

/** Both controllers currently expose `/debug/gc` at debug log level. */
const debugLogging = computed(() => (snap.value.settings.log_level ?? snap.value.config_values.log_level ?? 'info') === 'debug')

/** 重启内核 drops live connections, so it runs only after the user confirms (R35). */
const confirmRestart = ref(false)
function restartConfirmed() {
  confirmRestart.value = false
  void store.restartKernel()
}

// ── Everything Billow overrides on top of the profile, and the way back.
const FLAG_KEYS = ['allow_lan', 'ipv6', 'unified_delay', 'tcp_concurrent'] as const
const NET_KEYS = ['socks_port', 'http_port', 'redir_port', 'tproxy_port', 'interface_name', 'routing_mark'] as const
const overrideCount = computed(() => {
  const s = snap.value.settings
  const sniff =
    JSON.stringify({ ports: s.sniff_ports, force: s.sniff_force_domain, skip: s.sniff_skip_domain, override: s.sniff_override_destination }) !==
    JSON.stringify({ ports: emptySniffPorts(), force: null, skip: null, override: null })
  return [
    s.mixed_port,
    s.log_level,
    s.find_process_mode,
    s.test_url,
    s.test_timeout_ms,
    s.sniffer != null,
    s.keep_alive_interval != null,
    s.lan_auth.length,
    s.lan_allowed_ips.length,
    sniff,
    s.tun.route_address != null,
    s.tun.route_exclude_address != null,
    ...FLAG_KEYS.map((key) => s[key] != null),
    ...NET_KEYS.map((key) => s[key] != null),
  ].filter(Boolean).length
})
const confirmReset = ref(false)
const kernelAdvancedCount = computed(() => overrideCount.value + (showExternalController.value && extCtrl.value.enabled ? 1 : 0))
const kernelAdvancedSummary = computed(() =>
  showExternalController.value ? tr('日志级别与外置控制接口') : tr('日志级别与恢复默认'),
)
function resetOverrides() {
  confirmReset.value = false
  void save({
    sniffer: null,
    keep_alive_interval: null,
    lan_auth: [],
    lan_allowed_ips: [],
    mixed_port: null,
    allow_lan: null,
    ipv6: null,
    log_level: null,
    unified_delay: null,
    tcp_concurrent: null,
    find_process_mode: null,
    test_url: '',
    test_timeout_ms: 0,
    sniff_ports: emptySniffPorts(),
    sniff_force_domain: null,
    sniff_skip_domain: null,
    sniff_override_destination: null,
    socks_port: null,
    http_port: null,
    redir_port: null,
    tproxy_port: null,
    interface_name: null,
    routing_mark: null,
    // TUN routes are the one TUN item 全部跟随配置 also clears (R32).
    tun: { ...current.value.tun, route_address: null, route_exclude_address: null },
  }, tr('已全部恢复为跟随配置'))
}
</script>

<template>
  <div class="settings-cols">
    <div class="settings-col">
      <SettingsSection>
        <div v-if="store.isIos.value" class="sgroup-part" role="group" :aria-label="tr('iOS 扩展')" data-testid="ios-vpn-card">
          <div class="srow kernel-summary" data-setting="kernel-engine">
            <div class="srow-main">
              <template v-for="row in visibleIosEngines" :key="row.engine">
                <span class="srow-title">{{ engineName(row.engine) }}</span>
                <span v-if="!row.installed" class="field-error small" role="alert">{{ tr('当前安装包未找到该扩展') }}</span>
                <span v-else-if="snap.connected && snap.running_engine === row.engine" class="srow-desc">
                  {{ [formatKernelVersion(snap.engine_version ?? row.engineVersion), tr('正在承载流量')].filter(Boolean).join(' · ') }}
                </span>
                <span v-else class="srow-desc">
                  {{ tr('已安装（未启动）') }}<template v-if="row.version"> · {{ tr('资源 {0}', { 0: row.version }) }}</template>
                </span>
                <span v-if="row.lastError" class="field-error small" role="alert">{{ tr('最后错误：{0}', { 0: row.lastError }) }}</span>
              </template>
              <span v-if="!visibleIosEngines.length" class="field-error small" role="alert" data-testid="ios-vpn-empty">
                {{ tr('未读取到扩展状态。请确认 App Group 与 Network Extension 权限已配置。') }}
              </span>
            </div>
            <button v-if="snap.connected" type="button" class="btn sm" :disabled="store.connecting.value" data-testid="ios-disconnect" @click="store.disconnect()">
              {{ tr('断开') }}
            </button>
            <button v-else type="button" class="btn primary sm" :disabled="store.connecting.value" data-testid="ios-connect" @click="store.connect()">
              {{ t('action.connect') }}
            </button>
          </div>
          <div class="ios-vpn-actions">
            <button type="button" class="btn ghost sm" :disabled="store.connecting.value" data-testid="ios-prepare" @click="store.prepareIosResources()">{{ tr('准备当前配置') }}</button>
            <button type="button" class="btn ghost sm" :disabled="store.connecting.value" data-testid="ios-reload" @click="store.reloadIos()">{{ tr('重载') }}</button>
          </div>
        </div>
        <div v-else class="sgroup-part" role="group" :aria-label="tr('内核引擎')" data-testid="engine-card">
          <SettingsRow
            v-if="serverMode && engines?.mihomo.available && engines.rust.available"
            :title="tr('内核引擎')"
          >
            <Segmented
              :model-value="activeEngine"
              :options="serverEngines"
              :label="tr('内核引擎')"
              :disabled="store.busy.engine || store.connecting.value"
              size="sm"
              data-testid="web-engine-select"
              @update:model-value="store.setEngine"
            />
          </SettingsRow>
          <div v-if="activeEngine === 'rust'" class="srow kernel-summary" data-setting="kernel-engine">
            <div class="srow-main">
              <span class="srow-title">{{ tr('Rust 内核') }} <span v-if="currentVersion" class="mono">{{ currentVersion }}</span></span>
              <span class="srow-desc">{{ engineStatus }}</span>
            </div>
          </div>
          <div v-if="canUpdateMihomo" class="srow kernel-summary" :data-setting="activeEngine === 'mihomo' ? 'kernel-engine' : undefined">
            <div class="srow-main">
              <span class="srow-title" data-setting="kernel-version">
                Mihomo <span class="mono">{{ activeEngine === 'mihomo' ? currentVersion : formatKernelVersion(kernel.version) }}</span>
              </span>
              <span v-if="activeEngine === 'mihomo'" class="srow-desc">{{ engineStatus }}</span>
            </div>
            <button
              type="button"
              class="btn sm"
              :class="{ primary: updateOffered }"
              :disabled="updateBusy"
              :aria-busy="updateBusy || undefined"
              data-setting="kernel-update"
              data-testid="kernel-check-update"
              @click="onCheckUpdate"
            >
              <span v-if="updateBusy" class="spinner xs" aria-hidden="true" />
              <Icon v-else-if="!compact || updateOffered" :name="updateOffered ? 'download' : 'refresh'" :size="15" />
              {{ updateLabel }}
            </button>
          </div>
          <AppUpdateProgress v-if="canUpdateMihomo && store.isAndroid.value" />
          <p
            v-if="canUpdateMihomo && updateSubtitle"
            class="kernel-notice small"
            :class="store.appUpdate.status.value === 'error' ? 'field-error' : 'muted'"
            :role="store.appUpdate.status.value === 'error' ? 'alert' : 'status'"
            data-testid="kernel-update-subtitle"
          >{{ updateSubtitle }}</p>
          <p v-if="!edition && snap.engine_identity" class="kernel-notice mono small muted" data-testid="engine-identity">{{ snap.engine_identity }}</p>
        </div>
        <p v-for="issue in kernelIssues" :key="issue" class="field-error small kernel-issue" role="alert">
          <Icon name="alert" :size="14" /><span>{{ issue }}</span>
        </p>
        <SettingsRow v-if="canUpdateMihomo" :title="tr('更新渠道')" :description="tr('预览版可能不稳定，下次连接时切换')" setting="kernel-channel">
          <Segmented
            :model-value="kernel.channel"
            :options="CHANNELS"
            size="sm"
            :label="tr('内核渠道')"
            :disabled="store.busy.kernel"
            @update:model-value="store.setChannel"
          />
        </SettingsRow>
        <SettingsRow
          nav
          :title="tr('生效配置')"
          :description="snap.active_id ? undefined : tr('启用一份配置后可查看')"
          :disabled="!snap.active_id"
          setting="effective-config"
          data-testid="settings-open-config"
          @open="store.openConfig()"
        />
        <SettingsRow
          v-if="snap.connected && snap.kernel_memory != null"
          :title="tr('内核内存占用')"
          data-testid="kernel-memory"
        >
          <span class="small muted">{{ formatBytes(snap.kernel_memory) }}</span>
        </SettingsRow>
        <SettingsRow
          :title="tr('重启内核')"
          :description="snap.connected ? tr('会中断现有连接') : tr('连接后可用')"
          setting="kernel-restart"
        >
          <button
            type="button"
            class="btn ghost sm"
            :disabled="!snap.connected || store.connecting.value"
            :aria-label="tr('重启内核')"
            data-testid="restart-kernel"
            @click="confirmRestart = true"
          >
            <Icon name="refresh" :size="15" :class="{ spin: store.restarting.value }" />{{ tr('重启') }}
          </button>
        </SettingsRow>
      </SettingsSection>
    </div>
    <div class="settings-col">
      <SettingsSection
        collapsible
        :custom-count="kernelAdvancedCount"
        :summary="kernelAdvancedSummary"
        data-testid="kernel-advanced"
      >
        <SettingsRow :title="tr('日志级别')" :badge="snap.settings.log_level ? tr('已覆盖') : undefined" setting="log-level">
          <SelectField
            :model-value="snap.settings.log_level ?? ''"
            :options="LOG_LEVELS"
            :sheet="compact"
            size="sm"
            :disabled="Boolean(store.busy.logLevel) || Boolean(store.busy.settings)"
            :label="tr('日志级别')"
            data-testid="log-level-select"
            @update:model-value="onLogLevelChange"
          />
        </SettingsRow>
        <SettingsRow
          v-if="debugLogging"
          :title="tr('回收内存')"
          setting="kernel-gc"
          data-testid="kernel-gc-row"
        >
          <button
            type="button"
            class="btn ghost sm"
            :disabled="!snap.kernel_running || store.busy.gc"
            data-testid="kernel-gc"
            @click="store.gcKernel()"
          >{{ tr('回收') }}</button>
        </SettingsRow>
        <div v-if="showExternalController" class="sgroup-part" data-testid="external-controller-section">
          <SettingsRow
            :title="tr('外置控制接口')"
            :description="extCtrl.enabled ? tr('变更监听地址或端口需重启内核') : tr('供 Zashboard、MetaCubeXD 等面板连接')"
            setting="external-controller"
            data-testid="external-controller-row"
          >
            <Toggle
              :model-value="extCtrl.enabled"
              :busy="Boolean(store.busy.settings)"
              :label="tr('启用外置控制接口')"
              data-testid="external-controller-toggle"
              @update:model-value="toggleExternalController"
            />
          </SettingsRow>

          <template v-if="extCtrl.enabled">
            <div class="srow srow-form ext-ctrl-form" data-testid="external-controller-editor">
              <div class="ext-ctrl-field">
                <span class="small muted">{{ tr('监听地址') }}</span>
                <Segmented
                  :model-value="extIsLan ? '0.0.0.0' : '127.0.0.1'"
                  :options="EXT_BIND_OPTIONS"
                  size="sm"
                  :label="tr('外置控制监听地址')"
                  data-testid="external-controller-bind"
                  @update:model-value="(val) => { extBind = String(val); extError = null }"
                />
              </div>

              <p v-if="extIsLan" class="ext-ctrl-warn small" role="note" data-testid="external-controller-lan-warning">
                <Icon name="alert" :size="14" />
                <span>{{ tr('绑定 0.0.0.0 会向局域网暴露控制 API，必须设置强密钥 Secret 以防止未授权访问。') }}</span>
              </p>

              <div class="ext-ctrl-grid">
                <label class="field">
                  <span>{{ tr('端口') }}</span>
                  <input
                    v-model="extPort"
                    class="input sm mono"
                    inputmode="numeric"
                    placeholder="9090"
                    :aria-label="tr('外置控制端口')"
                    data-testid="external-controller-port"
                    @focus="extFocused = true"
                    @blur="extFocused = false"
                    @input="extError = null"
                  />
                </label>

                <label class="field grow">
                  <span>{{ tr('访问密钥（Secret）') }}</span>
                  <div class="inline-field">
                    <div class="input-with-action grow">
                      <input
                        v-model="extSecret"
                        class="input sm mono"
                        :type="extSecretVisible ? 'text' : 'password'"
                        autocomplete="new-password"
                        spellcheck="false"
                        :placeholder="extIsLan ? tr('局域网监听必填') : tr('推荐设置密钥')"
                        :aria-label="tr('访问密钥')"
                        data-testid="external-controller-secret"
                        @focus="extFocused = true"
                        @blur="extFocused = false"
                        @input="extError = null"
                      />
                      <button
                        type="button"
                        class="icon-btn xs"
                        :aria-label="extSecretVisible ? tr('隐藏密钥') : tr('显示密钥')"
                        @click="extSecretVisible = !extSecretVisible"
                      >
                        <Icon :name="extSecretVisible ? 'eye-off' : 'eye'" :size="14" />
                      </button>
                    </div>
                    <button
                      type="button"
                      class="btn ghost sm"
                      data-testid="external-controller-generate-secret"
                      @click="generateExtSecret"
                    >
                      {{ tr('生成') }}
                    </button>
                  </div>
                </label>
              </div>

              <p v-if="extError" class="field-error small" role="alert" data-testid="external-controller-error">
                <Icon name="alert" :size="13" /><span>{{ extError }}</span>
              </p>

              <div class="ext-ctrl-actions">
                <button
                  v-if="extDirty"
                  type="button"
                  class="btn primary sm"
                  :disabled="Boolean(store.busy.settings)"
                  data-testid="external-controller-save"
                  @click="saveExternalController"
                >
                  {{ tr('保存配置') }}
                </button>
                <button type="button" class="btn ghost sm" data-testid="external-controller-copy-api" @click="copyExtApi">
                  <Icon name="copy" :size="13" />{{ tr('复制 API 地址') }}
                </button>
                <button
                  v-if="extCtrl.secret"
                  type="button"
                  class="btn ghost sm"
                  data-testid="external-controller-copy-secret"
                  @click="copyExtSecret"
                >
                  <Icon name="copy" :size="13" />{{ tr('复制 Secret') }}
                </button>
                <button type="button" class="btn tonal sm" data-testid="external-controller-copy-zashboard" @click="copyZashboardLink">
                  <Icon name="copy" :size="13" />{{ tr('复制 Zashboard 链接') }}
                </button>
                <button type="button" class="btn ghost sm" data-testid="external-controller-copy-metacubexd" @click="copyMetaCubeXdLink">
                  <Icon name="copy" :size="13" />MetaCubeXD
                </button>
              </div>
            </div>
          </template>
        </div>
        <SettingsRow
          :title="tr('全部跟随配置')"
          :description="overrideCount ? undefined : tr('当前没有覆盖项')"
          setting="kernel-reset"
        >
          <button type="button" class="btn ghost sm" :disabled="!overrideCount" data-testid="reset-overrides" @click="confirmReset = true">
            {{ tr('全部恢复') }}
          </button>
        </SettingsRow>
      </SettingsSection>
    </div>
  </div>

  <Modal :open="confirmRestart" :title="tr('重启内核')" @close="confirmRestart = false">
    <p class="small" data-testid="restart-kernel-note">{{ isMobile ? tr('内核会以当前生效配置重新启动，已建立的连接会中断；VPN 与出站模式保持不变。') : tr('内核会以当前生效配置重新启动，已建立的连接会中断；代理、TUN 与出站模式保持不变。') }}</p>
    <template #footer>
      <button type="button" class="btn ghost" data-testid="cancel-restart-kernel" @click="confirmRestart = false">{{ tr('取消') }}</button>
      <button type="button" class="btn danger" data-testid="confirm-restart-kernel" @click="restartConfirmed">{{ tr('重启') }}</button>
    </template>
  </Modal>
  <Modal :open="confirmReset" :title="tr('全部跟随配置')" @close="confirmReset = false">
    <p class="small">{{ tr('端口、局域网、嗅探、测速、日志等 {0} 项覆盖会被清除，改为使用每份配置自己的值。运行中的内核会自动重启。', { 0: overrideCount }) }}</p>
    <template #footer>
      <button type="button" class="btn ghost" @click="confirmReset = false">{{ tr('取消') }}</button>
      <button type="button" class="btn danger" data-testid="confirm-reset-overrides" @click="resetOverrides">{{ tr('全部恢复') }}</button>
    </template>
  </Modal>
</template>

<style scoped>
.ext-ctrl-form {
  display: flex;
  flex-direction: column;
  align-items: stretch;
  gap: 12px;
}
.ext-ctrl-field {
  display: flex;
  flex-direction: column;
  gap: 6px;
  align-items: flex-start;
}
.ext-ctrl-warn {
  display: inline-flex;
  align-items: flex-start;
  gap: 6px;
  margin: 0;
  color: var(--fair-ink);
}
.ext-ctrl-warn > svg {
  flex: none;
  margin-top: 2px;
}
.ext-ctrl-grid {
  display: grid;
  grid-template-columns: 110px minmax(0, 1fr);
  gap: 10px;
}
.ext-ctrl-grid .input {
  width: 100%;
  min-width: 0;
}
.ext-ctrl-actions {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 8px;
}
</style>
