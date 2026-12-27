<script setup lang="ts">
import { computed, onMounted, ref } from 'vue'
import Icon from '../../components/Icon.vue'
import Segmented from '../../components/Segmented.vue'
import Toggle from '../../components/Toggle.vue'
import SettingsRow from '../../components/settings/SettingsRow.vue'
import SettingsSection from '../../components/settings/SettingsSection.vue'
import { tr } from '../../lib/i18n'
import { useStore } from '../../lib/store'
import type { WifiSceneAction } from '../../lib/types'

/** Wi-Fi scene automation (R5): shown on the Network page. */
defineProps<{ compact?: boolean }>()
const store = useStore()

// ── Cross-platform Wi-Fi / SSID scene automation (R5)
const wifi = computed(() => store.wifiScene.value)
const wifiBusy = computed(() => Boolean(store.busy.wifiScene))
const wifiRefreshing = ref(false)
const ssidDraft = ref('')
const isIosOnDemand = computed(() => store.isIos.value || wifi.value.platform_mode === 'ios_on_demand')

const WIFI_ACTIONS = computed<{ id: WifiSceneAction; label: string }[]>(() => [
  { id: 'direct', label: tr('切换直连') },
  { id: 'disconnect', label: tr('断开连接') },
])

const savedNetworks = computed(() =>
  !wifi.value.enabled && wifi.value.trusted_ssids.length
    ? tr('已保存 {0} 个', { 0: wifi.value.trusted_ssids.length })
    : undefined,
)
const needsPermission = computed(() =>
  !isIosOnDemand.value && (wifi.value.permission === 'denied' || wifi.value.permission === 'restricted'),
)

const wifiPermissionHint = computed(() => {
  if (wifi.value.permission === 'restricted') {
    return tr('当前系统环境暂无法探测 Wi-Fi 名称（如缺少 nmcli / iwgetid），Wi-Fi 场景将保持待命')
  }
  if (store.isMac.value) {
    return tr('macOS 14+ 需要为 Billow 开启定位权限才能读取当前 Wi-Fi 名称（SSID），授权前不会误判切换')
  }
  if (store.isAndroid.value) {
    return tr('读取当前 Wi-Fi 名称（SSID）需要定位权限，仅在开启 Wi-Fi 场景自动化时按需申请')
  }
  return tr('缺少读取 Wi-Fi 名称（SSID）的权限，授权前保持当前代理状态不变')
})

const currentSsidTrusted = computed(() => {
  const ssid = wifi.value.current_ssid
  return Boolean(ssid && wifi.value.trusted_ssids.includes(ssid))
})

async function refreshWifiScene() {
  if (wifiRefreshing.value) return
  wifiRefreshing.value = true
  try {
    await store.refreshWifiSceneStatus()
  } finally {
    wifiRefreshing.value = false
  }
}

async function saveWifi(patch: Partial<{ enabled: boolean; trusted_ssids: string[]; action: WifiSceneAction }>) {
  await store.saveWifiSceneSettings({
    enabled: patch.enabled ?? wifi.value.enabled,
    trusted_ssids: patch.trusted_ssids ?? wifi.value.trusted_ssids,
    action: patch.action ?? wifi.value.action,
  })
}

function addTrustedSsid(raw: string) {
  if (wifiBusy.value) return
  const cleaned = raw.trim()
  if (!cleaned) return
  if (wifi.value.trusted_ssids.includes(cleaned)) {
    ssidDraft.value = ''
    return
  }
  ssidDraft.value = ''
  void saveWifi({ trusted_ssids: [...wifi.value.trusted_ssids, cleaned] })
}

function removeTrustedSsid(ssid: string) {
  if (wifiBusy.value) return
  void saveWifi({ trusted_ssids: wifi.value.trusted_ssids.filter((item) => item !== ssid) })
}

function addCurrentWifiSsid() {
  if (wifiBusy.value || !wifi.value.current_ssid || currentSsidTrusted.value) return
  addTrustedSsid(wifi.value.current_ssid)
}

function requestWifiPermission() {
  void store.requestWifiScenePermission(!store.isAndroid.value)
}

onMounted(() => {
  void refreshWifiScene()
})

</script>

<template>
  <SettingsSection data-testid="wifi-scene-section">
    <SettingsRow
      :title="tr('Wi-Fi 场景自动化')"
      :description="!wifi.enabled && !isIosOnDemand ? tr('连入受信任 Wi-Fi 时自动切直连或断开代理，离开后自动恢复') : undefined"
      :badge="savedNetworks"
      setting="wifi-scene"
      data-testid="wifi-scene-row"
    >
      <template v-if="isIosOnDemand" #description>
        <span :data-testid="wifi.enabled ? 'wifi-scene-ios-note' : undefined">
          {{ tr('iOS 按需连接会在受信任 Wi-Fi 下断开 VPN，离开后自动恢复') }}
        </span>
      </template>
      <Toggle
        :model-value="wifi.enabled"
        :busy="wifiBusy"
        :label="tr('启用 Wi-Fi 场景自动化')"
        data-testid="wifi-scene-toggle"
        @update:model-value="(on) => saveWifi({ enabled: on })"
      />
    </SettingsRow>

    <template v-if="wifi.enabled">
      <SettingsRow
        v-if="!isIosOnDemand"
        :title="tr('接入受信任 Wi-Fi 时的动作')"
        :description="wifi.action === 'direct' ? tr('保持内核运行，离开后恢复原模式') : tr('离开后自动恢复连接')"
        :stacked="compact"
        data-testid="wifi-scene-action-row"
      >
        <Segmented
          :model-value="wifi.action"
          :options="WIFI_ACTIONS"
          size="sm"
          :disabled="wifiBusy"
          :label="tr('接入受信任 Wi-Fi 时的动作')"
          data-testid="wifi-scene-action"
          @update:model-value="(action) => saveWifi({ action })"
        />
      </SettingsRow>
      <div class="srow srow-form wifi-ssid-block" data-testid="wifi-scene-ssids">
        <div class="wifi-current-bar">
          <p v-if="needsPermission" class="wifi-scene-note warn small" role="status" data-testid="wifi-scene-permission">
            <Icon name="alert" :size="14" />
            <span>{{ wifiPermissionHint }}</span>
          </p>
          <span v-else class="small wifi-current-label" data-testid="wifi-current-ssid">
            <span v-if="wifi.active && wifi.active_ssid" class="wifi-scene-note ok" role="status" data-testid="wifi-scene-active">
              {{ tr('已在 {0} 生效', { 0: wifi.active_ssid }) }}
            </span>
            <template v-else-if="wifi.current_ssid">
              {{ tr('当前 Wi-Fi：') }} <strong class="mono">{{ wifi.current_ssid }}</strong>
            </template>
            <template v-else-if="isIosOnDemand">
              {{ tr('受信任 Wi-Fi 名称（区分大小写）') }}
            </template>
            <template v-else>
              <span class="muted">{{ tr('当前未检测到 Wi-Fi 名称') }}</span>
            </template>
          </span>
          <div v-if="!isIosOnDemand" class="wifi-current-actions">
            <button
              v-if="wifi.permission === 'denied'"
              type="button"
              class="btn sm"
              :disabled="Boolean(store.busy.wifiScenePermission)"
              data-testid="wifi-scene-request-permission"
              @click="requestWifiPermission"
            >
              <span v-if="store.busy.wifiScenePermission" class="spinner xs" aria-hidden="true" />
              {{ store.isAndroid.value ? tr('申请定位权限') : tr('打开权限设置') }}
            </button>
            <button
              v-else-if="wifi.current_ssid && !currentSsidTrusted"
              type="button"
              class="btn ghost sm"
              :disabled="wifiBusy"
              data-testid="wifi-scene-add-current"
              @click="addCurrentWifiSsid"
            >
              {{ tr('添加当前 Wi-Fi') }}
            </button>
            <button
              type="button"
              class="icon-btn sm"
              :disabled="wifiRefreshing || wifiBusy"
              :title="tr('刷新当前 Wi-Fi')"
              :aria-label="tr('刷新当前 Wi-Fi')"
              data-testid="wifi-scene-refresh"
              @click="refreshWifiScene"
            >
              <Icon name="refresh" :size="14" :class="{ spin: wifiRefreshing }" />
            </button>
          </div>
        </div>

        <p v-if="wifi.overridden" class="wifi-scene-note muted small" role="status" data-testid="wifi-scene-overridden">
          {{ tr('已手动切换，离开当前 Wi-Fi 前不再自动调整') }}
        </p>
        <form class="wifi-ssid-form" @submit.prevent="addTrustedSsid(ssidDraft)">
          <input
            v-model="ssidDraft"
            class="input sm grow"
            spellcheck="false"
            autocomplete="off"
            autocapitalize="off"
            autocorrect="off"
            :placeholder="tr('受信任 Wi-Fi 名称')"
            :aria-label="tr('受信任 Wi-Fi 名称')"
            data-testid="wifi-ssid-input"
          />
          <button
            type="submit"
            class="btn sm"
            :disabled="!ssidDraft.trim() || wifiBusy || wifi.trusted_ssids.includes(ssidDraft.trim())"
            data-testid="wifi-ssid-add"
          >
            {{ tr('添加') }}
          </button>
        </form>

        <div v-if="wifi.trusted_ssids.length" class="wifi-ssid-chips" data-testid="wifi-ssid-list">
          <span
            v-for="ssid in wifi.trusted_ssids"
            :key="ssid"
            class="trusted-ssid"
            :class="{ active: wifi.active_ssid === ssid }"
            data-testid="wifi-ssid-item"
            :data-ssid="ssid"
          >
            <span class="mono">{{ ssid }}</span>
            <button
              type="button"
              class="icon-btn xs"
              :disabled="wifiBusy"
              :title="tr('移除')"
              :aria-label="tr('移除 {0}', { 0: ssid })"
              data-testid="wifi-ssid-remove"
              :data-ssid="ssid"
              @click="removeTrustedSsid(ssid)"
            >
              <Icon name="x" :size="12" />
            </button>
          </span>
        </div>
        <p v-else class="muted small" data-testid="wifi-ssid-empty">{{ tr('添加受信任的网络后生效') }}</p>
      </div>
    </template>
  </SettingsSection>
</template>

<style scoped>
.wifi-scene-note {
  display: inline-flex;
  align-items: flex-start;
  gap: 6px;
  margin: 0;
}
.wifi-scene-note > svg {
  flex: none;
  margin-top: 2px;
}
.wifi-scene-note.ok {
  color: var(--good-ink);
}
.wifi-scene-note.warn {
  flex: 1 1 220px;
  color: var(--fair-ink);
}
.wifi-ssid-block {
  display: flex;
  flex-direction: column;
  align-items: stretch;
  gap: 12px;
  padding-top: 8px;
}
.wifi-current-bar {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  flex-wrap: wrap;
}
.wifi-current-label {
  min-width: 0;
  overflow-wrap: anywhere;
}
.wifi-current-actions {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  margin-left: auto;
}
.wifi-ssid-form {
  display: flex;
  align-items: center;
  gap: 8px;
}
.wifi-ssid-chips {
  display: flex;
  flex-wrap: wrap;
  gap: 6px;
}
.trusted-ssid {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  padding-left: 10px;
  max-width: 100%;
  overflow-wrap: anywhere;
  border-radius: var(--radius-control);
  background: var(--surface-2);
  color: var(--text);
  font-size: var(--text-sm);
}
.trusted-ssid.active {
  background: var(--accent-soft);
  color: var(--accent-ink);
}
.trusted-ssid .icon-btn {
  flex: none;
}
.settings-phone .wifi-current-actions button,
.settings-phone .wifi-ssid-form > *,
.settings-phone .trusted-ssid .icon-btn {
  min-height: var(--touch-min);
}
.settings-phone .trusted-ssid .icon-btn,
.settings-phone .wifi-current-actions .icon-btn {
  min-width: var(--touch-min);
}
</style>
