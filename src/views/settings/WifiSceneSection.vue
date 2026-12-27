<script setup lang="ts">
import { computed, onMounted, ref } from 'vue'
import Icon from '../../components/Icon.vue'
import Segmented from '../../components/Segmented.vue'
import SelectField from '../../components/SelectField.vue'
import Toggle from '../../components/Toggle.vue'
import EditorDialog from '../../components/settings/EditorDialog.vue'
import SettingsRow from '../../components/settings/SettingsRow.vue'
import SettingsSection from '../../components/settings/SettingsSection.vue'
import { tr } from '../../lib/i18n'
import { useStore } from '../../lib/store'
import {
  defaultWifiSceneCapabilities,
  type Mode,
  type SceneConditionKind,
  type SceneNodeSelection,
  type SceneRule,
  type WifiSceneAction,
  type WifiSceneCapabilities,
} from '../../lib/types'

/** Cross-platform multi-rule network scene automation (R11): shown on the Network page. */
defineProps<{ compact?: boolean }>()
const store = useStore()

const wifi = computed(() => store.wifiScene.value)
const wifiBusy = computed(() => Boolean(store.busy.wifiScene))
const wifiRefreshing = ref(false)
const ssidDraft = ref('')
const isIosOnDemand = computed(() => store.isIos.value || wifi.value.platform_mode === 'ios_on_demand')

const capabilities = computed<WifiSceneCapabilities>(
  () => wifi.value.capabilities ?? defaultWifiSceneCapabilities(isIosOnDemand.value ? 'ios_on_demand' : wifi.value.platform_mode),
)
const supportsFullRules = computed(() => capabilities.value.background_full_actions && !isIosOnDemand.value)

const WIFI_ACTIONS = computed<{ id: WifiSceneAction; label: string }[]>(() => [
  { id: 'direct', label: tr('切换直连') },
  { id: 'disconnect', label: tr('断开连接') },
])

const rules = computed<SceneRule[]>(() => wifi.value.rules ?? [])

const savedBadge = computed(() => {
  if (wifi.value.enabled) return undefined
  if (rules.value.length) return tr('已保存 {0} 条规则', { 0: rules.value.length })
  if (wifi.value.trusted_ssids.length) return tr('已保存 {0} 个', { 0: wifi.value.trusted_ssids.length })
  return undefined
})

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
    return tr('读取当前 Wi-Fi 名称（SSID）需要定位权限，仅在开启场景自动化时按需申请')
  }
  return tr('缺少读取 Wi-Fi 名称（SSID）的权限，授权前保持当前代理状态不变')
})

const currentSsidTrusted = computed(() => {
  const ssid = wifi.value.current_ssid
  return Boolean(ssid && wifi.value.trusted_ssids.includes(ssid))
})

const networkKindLabel = computed(() => {
  switch (wifi.value.current_network_kind) {
    case 'wifi':
      return tr('Wi-Fi')
    case 'cellular':
      return tr('蜂窝网络')
    case 'wired':
      return tr('有线网络')
    case 'none':
      return tr('无网络')
    default:
      return ''
  }
})

function conditionLabel(kind: SceneConditionKind): string {
  switch (kind) {
    case 'wifi_ssid':
      return tr('指定 Wi-Fi')
    case 'cellular':
      return tr('蜂窝网络')
    case 'wired':
      return tr('有线网络')
    case 'default_fallback':
      return tr('默认回退')
  }
}

function modeLabel(mode: Mode): string {
  return mode === 'rule' ? tr('规则模式') : mode === 'global' ? tr('全局模式') : tr('直连模式')
}

function ruleSummary(rule: SceneRule): string {
  const cond =
    rule.condition === 'wifi_ssid'
      ? rule.ssids.length
        ? `Wi-Fi: ${rule.ssids.join(', ')}`
        : tr('未填写 Wi-Fi')
      : conditionLabel(rule.condition)

  const parts: string[] = []
  if (rule.actions.disconnect) {
    parts.push(tr('断开代理'))
  } else {
    if (rule.actions.profile_id) {
      const profile = store.snapshot.value.profiles.find((p) => p.id === rule.actions.profile_id)
      parts.push(tr('切配置：{0}', { 0: profile?.name ?? rule.actions.profile_id }))
    }
    if (rule.actions.mode) {
      parts.push(modeLabel(rule.actions.mode))
    }
    if (rule.actions.node_selections?.length) {
      parts.push(
        rule.actions.node_selections.map((sel) => `${sel.group} → ${sel.node}`).join('、'),
      )
    }
  }
  return `${cond} · ${parts.length ? parts.join(' + ') : tr('未配置动作')}`
}

async function refreshWifiScene() {
  if (wifiRefreshing.value) return
  wifiRefreshing.value = true
  try {
    await store.refreshWifiSceneStatus()
  } finally {
    wifiRefreshing.value = false
  }
}

function mirroredSsidsOf(list: SceneRule[]): string[] {
  return Array.from(
    new Set(list.filter((r) => r.enabled && r.condition === 'wifi_ssid').flatMap((r) => r.ssids)),
  )
}

async function saveWifi(
  patch: Partial<{ enabled: boolean; trusted_ssids: string[]; action: WifiSceneAction; rules?: SceneRule[] }>,
) {
  const nextRules = patch.rules !== undefined ? patch.rules : wifi.value.rules
  const hasExplicitRules = Array.isArray(nextRules)
  await store.saveWifiSceneSettings({
    enabled: patch.enabled ?? wifi.value.enabled,
    trusted_ssids:
      patch.trusted_ssids ?? (hasExplicitRules ? mirroredSsidsOf(nextRules) : wifi.value.trusted_ssids),
    action: patch.action ?? wifi.value.action,
    ...(hasExplicitRules ? { rules: nextRules } : {}),
  })
}

// ── Quick trusted SSID helpers (shared by iOS & simple desktop workflow)
function addTrustedSsid(raw: string) {
  if (wifiBusy.value) return
  const cleaned = raw.trim()
  if (!cleaned) return
  if (wifi.value.trusted_ssids.includes(cleaned)) {
    ssidDraft.value = ''
    return
  }
  ssidDraft.value = ''
  const nextSsids = [...wifi.value.trusted_ssids, cleaned]
  if (isIosOnDemand.value) {
    const nextRules: SceneRule[] = [
      {
        id: 'ios-trusted-wifi',
        name: tr('信任 Wi-Fi'),
        enabled: true,
        condition: 'wifi_ssid',
        ssids: nextSsids,
        actions: { disconnect: true },
      },
    ]
    void saveWifi({ trusted_ssids: nextSsids, rules: nextRules })
    return
  }
  // Update or create the default trusted-Wi-Fi rule so quick-add and multi-rule stay in sync.
  const existing = [...rules.value]
  const legacyIdx = existing.findIndex((r) => r.id === 'legacy-trusted-wifi')
  if (legacyIdx >= 0) {
    const prev = existing[legacyIdx]!
    existing[legacyIdx] = { ...prev, ssids: [...prev.ssids, cleaned] }
    void saveWifi({ rules: existing, trusted_ssids: nextSsids })
  } else {
    const action: WifiSceneAction = wifi.value.action
    existing.push({
      id: existing.length === 0 ? 'legacy-trusted-wifi' : `scene-${Date.now()}`,
      name: tr('信任 Wi-Fi'),
      enabled: true,
      condition: 'wifi_ssid',
      ssids: [cleaned],
      actions: action === 'disconnect' ? { disconnect: true } : { mode: 'direct', disconnect: false },
    })
    void saveWifi({ rules: existing, trusted_ssids: nextSsids })
  }
}

function removeTrustedSsid(ssid: string) {
  if (wifiBusy.value) return
  const nextSsids = wifi.value.trusted_ssids.filter((item) => item !== ssid)
  if (isIosOnDemand.value) {
    const nextRules: SceneRule[] = nextSsids.length
      ? [
          {
            id: 'ios-trusted-wifi',
            name: tr('信任 Wi-Fi'),
            enabled: true,
            condition: 'wifi_ssid',
            ssids: nextSsids,
            actions: { disconnect: true },
          },
        ]
      : []
    void saveWifi({ trusted_ssids: nextSsids, rules: nextRules })
    return
  }
  const nextRules = rules.value
    .map((rule) =>
      rule.condition === 'wifi_ssid'
        ? { ...rule, ssids: rule.ssids.filter((item) => item !== ssid) }
        : rule,
    )
    .filter((rule) => rule.condition !== 'wifi_ssid' || rule.ssids.length > 0)
  void saveWifi({ trusted_ssids: nextSsids, rules: nextRules })
}

function changeLegacyAction(action: WifiSceneAction) {
  const existing = [...rules.value]
  const legacyIdx = existing.findIndex((r) => r.id === 'legacy-trusted-wifi')
  if (legacyIdx >= 0) {
    const prev = existing[legacyIdx]!
    existing[legacyIdx] = {
      ...prev,
      actions: action === 'disconnect' ? { disconnect: true } : { mode: 'direct', disconnect: false },
    }
    void saveWifi({ action, rules: existing })
  } else {
    void saveWifi({ action })
  }
}

function addCurrentWifiSsid() {
  if (wifiBusy.value || !wifi.value.current_ssid || currentSsidTrusted.value) return
  addTrustedSsid(wifi.value.current_ssid)
}

function requestWifiPermission() {
  void store.requestWifiScenePermission(!store.isAndroid.value)
}

// ── Multi-rule operations (R11)
function toggleRuleEnabled(id: string, enabled: boolean) {
  const next = rules.value.map((rule) => (rule.id === id ? { ...rule, enabled } : rule))
  void saveWifi({ rules: next })
}

function moveRule(index: number, delta: -1 | 1) {
  const target = index + delta
  if (target < 0 || target >= rules.value.length) return
  const next = [...rules.value]
  const [moved] = next.splice(index, 1)
  next.splice(target, 0, moved!)
  void saveWifi({ rules: next })
}

function deleteRule(id: string) {
  const next = rules.value.filter((rule) => rule.id !== id)
  // Explicitly pass `rules: []` when deleting the last rule (R11 backend contract).
  void saveWifi({ rules: next, trusted_ssids: mirroredSsidsOf(next) })
}

// ── Rule editor dialog
const ruleDialogOpen = ref(false)
const editingRuleId = ref<string | null>(null)
const draftName = ref('')
const draftCondition = ref<SceneConditionKind>('wifi_ssid')
const draftSsids = ref<string[]>([])
const draftSsidInput = ref('')
const draftDisconnect = ref(false)
const draftProfileId = ref('')
const draftMode = ref<'' | Mode>('')
const draftNodeSelections = ref<SceneNodeSelection[]>([])
const draftNewGroup = ref('')
const draftNewNode = ref('')
const ruleError = ref<string | null>(null)

const conditionOptions = computed(() =>
  capabilities.value.conditions.map((cond) => ({ id: cond, label: conditionLabel(cond) })),
)
const profileOptions = computed(() => [
  { value: '', label: tr('保持当前配置') },
  ...store.snapshot.value.profiles.map((p) => ({ value: p.id, label: p.name })),
])
const modeOptions = computed(() => [
  { value: '', label: tr('保持当前模式') },
  { value: 'rule', label: tr('规则模式') },
  { value: 'global', label: tr('全局模式') },
  { value: 'direct', label: tr('直连模式') },
])
const manualGroups = computed(() =>
  store.nodeCatalog.value.filter((g) => !g.hidden && g.kind === 'manual'),
)
const groupOptions = computed(() => [
  { value: '', label: tr('选择代理组') },
  ...manualGroups.value.map((g) => ({ value: g.name, label: g.name })),
])
const nodesForDraftGroup = computed(() => {
  const group = manualGroups.value.find((g) => g.name === draftNewGroup.value)
  return group ? group.nodes.map((n) => ({ value: n.name, label: n.name })) : []
})

function openNewRule() {
  editingRuleId.value = null
  draftName.value = ''
  draftCondition.value = capabilities.value.conditions[0] ?? 'wifi_ssid'
  draftSsids.value = []
  draftSsidInput.value = ''
  draftDisconnect.value = false
  draftProfileId.value = ''
  draftMode.value = 'direct'
  draftNodeSelections.value = []
  draftNewGroup.value = ''
  draftNewNode.value = ''
  ruleError.value = null
  ruleDialogOpen.value = true
}

function openEditRule(rule: SceneRule) {
  editingRuleId.value = rule.id
  draftName.value = rule.name
  draftCondition.value = rule.condition
  draftSsids.value = [...rule.ssids]
  draftSsidInput.value = ''
  draftDisconnect.value = Boolean(rule.actions.disconnect)
  draftProfileId.value = rule.actions.profile_id ?? ''
  draftMode.value = rule.actions.mode ?? ''
  draftNodeSelections.value = (rule.actions.node_selections ?? []).map((sel) => ({ ...sel }))
  draftNewGroup.value = ''
  draftNewNode.value = ''
  ruleError.value = null
  ruleDialogOpen.value = true
}

function addDraftSsid(raw?: string) {
  const val = (raw ?? draftSsidInput.value).trim()
  if (!val) return
  if (!draftSsids.value.includes(val)) draftSsids.value = [...draftSsids.value, val]
  if (raw === undefined) draftSsidInput.value = ''
  ruleError.value = null
}

function addDraftNodeSelection() {
  const group = draftNewGroup.value.trim()
  const node = draftNewNode.value.trim()
  if (!group || !node) return
  const next = draftNodeSelections.value.filter((sel) => sel.group !== group)
  next.push({ group, node })
  draftNodeSelections.value = next
  draftNewGroup.value = ''
  draftNewNode.value = ''
  ruleError.value = null
}

async function saveRuleDialog() {
  if (draftSsidInput.value.trim()) addDraftSsid()
  if (draftCondition.value === 'wifi_ssid' && draftSsids.value.length === 0) {
    ruleError.value = tr('请至少添加一个 Wi-Fi 名称（SSID）')
    return
  }
  const hasAction =
    draftDisconnect.value ||
    Boolean(draftProfileId.value) ||
    Boolean(draftMode.value) ||
    draftNodeSelections.value.length > 0
  if (!hasAction) {
    ruleError.value = tr('请至少配置一个触发动作（切换配置、模式、节点或断开代理）')
    return
  }

  const rule: SceneRule = {
    id: editingRuleId.value ?? `scene-${Date.now()}`,
    name: draftName.value.trim() || conditionLabel(draftCondition.value),
    enabled: true,
    condition: draftCondition.value,
    ssids: draftCondition.value === 'wifi_ssid' ? [...draftSsids.value] : [],
    actions: draftDisconnect.value
      ? { disconnect: true }
      : {
          disconnect: false,
          ...(draftProfileId.value ? { profile_id: draftProfileId.value } : { profile_id: null }),
          ...(draftMode.value ? { mode: draftMode.value } : { mode: null }),
          ...(draftNodeSelections.value.length ? { node_selections: [...draftNodeSelections.value] } : { node_selections: [] }),
        },
  }

  const existing = [...rules.value]
  const idx = editingRuleId.value ? existing.findIndex((r) => r.id === editingRuleId.value) : -1
  if (idx >= 0) {
    rule.enabled = existing[idx]!.enabled
    existing[idx] = rule
  } else {
    existing.push(rule)
  }

  ruleError.value = null
  await saveWifi({ rules: existing })
  ruleDialogOpen.value = false
}

onMounted(() => {
  void refreshWifiScene()
})
</script>

<template>
  <SettingsSection data-testid="wifi-scene-section">
    <SettingsRow
      :title="supportsFullRules ? tr('网络场景自动化') : tr('Wi-Fi 场景自动化')"
      :description="!wifi.enabled && !isIosOnDemand ? tr('按 Wi-Fi SSID、蜂窝或有线网络按顺序自动切换配置、模式、节点或断开代理') : undefined"
      :badge="savedBadge"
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
        :label="tr('启用场景自动化')"
        data-testid="wifi-scene-toggle"
        @update:model-value="(on) => saveWifi({ enabled: on })"
      />
    </SettingsRow>

    <template v-if="wifi.enabled">
      <p
        v-if="capabilities.limitation_note"
        class="srow srow-info wifi-scene-note muted small"
        role="note"
        data-testid="wifi-scene-limitation"
      >
        <Icon name="info" :size="14" />
        <span>{{ tr(capabilities.limitation_note) }}</span>
      </p>

      <SettingsRow
        v-if="!isIosOnDemand && rules.length <= 1 && (!rules.length || rules[0]?.id === 'legacy-trusted-wifi')"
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
          @update:model-value="changeLegacyAction"
        />
      </SettingsRow>

      <div class="srow srow-form wifi-ssid-block" data-testid="wifi-scene-ssids">
        <div class="wifi-current-bar">
          <p v-if="needsPermission" class="wifi-scene-note warn small" role="status" data-testid="wifi-scene-permission">
            <Icon name="alert" :size="14" />
            <span>{{ wifiPermissionHint }}</span>
          </p>
          <span v-else class="small wifi-current-label" data-testid="wifi-current-ssid">
            <span v-if="wifi.active && (wifi.active_rule_name || wifi.active_ssid)" class="wifi-scene-note ok" role="status" data-testid="wifi-scene-active">
              {{ wifi.active_ssid ? tr('已在 {0} 生效', { 0: wifi.active_ssid }) : tr('已触发规则：{0}', { 0: wifi.active_rule_name! }) }}
            </span>
            <template v-else-if="wifi.current_ssid">
              {{ tr('当前 Wi-Fi：') }} <strong class="mono">{{ wifi.current_ssid }}</strong>
            </template>
            <template v-else-if="networkKindLabel && !isIosOnDemand">
              {{ tr('当前网络：') }} <strong>{{ networkKindLabel }}</strong>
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
              :title="tr('刷新当前网络状态')"
              :aria-label="tr('刷新当前网络状态')"
              data-testid="wifi-scene-refresh"
              @click="refreshWifiScene"
            >
              <Icon name="refresh" :size="14" :class="{ spin: wifiRefreshing }" />
            </button>
          </div>
        </div>

        <p v-if="wifi.overridden" class="wifi-scene-note muted small" role="status" data-testid="wifi-scene-overridden">
          {{ tr('已手动切换，离开当前场景前不再自动调整') }}
        </p>

        <!-- Ordered multi-rule list on platforms supporting full scene rules (Desktop & Android) -->
        <div v-if="supportsFullRules" class="scene-rules-wrap" data-testid="wifi-scene-rules">
          <div class="scene-rules-head">
            <span class="small muted">{{ tr('场景规则（按顺序匹配第一条）') }}</span>
            <button
              type="button"
              class="btn sm tonal"
              :disabled="wifiBusy"
              data-testid="wifi-scene-rule-add"
              @click="openNewRule"
            >
              <Icon name="plus" :size="14" />{{ tr('新建规则') }}
            </button>
          </div>
          <ul v-if="rules.length" class="scene-rules-list">
            <li
              v-for="(rule, index) in rules"
              :key="rule.id"
              class="scene-rule-row"
              :class="{ active: wifi.active && wifi.active_rule_id === rule.id, disabled: !rule.enabled }"
              data-testid="wifi-scene-rule-item"
              :data-rule-id="rule.id"
            >
              <Toggle
                :model-value="rule.enabled"
                :disabled="wifiBusy"
                :label="rule.name"
                @update:model-value="(on) => toggleRuleEnabled(rule.id, on)"
              />
              <div class="scene-rule-main">
                <span class="scene-rule-name">
                  {{ rule.name }}
                  <span v-if="wifi.active && wifi.active_rule_id === rule.id" class="scene-rule-live">{{ tr('生效中') }}</span>
                </span>
                <span class="muted small scene-rule-desc">{{ ruleSummary(rule) }}</span>
              </div>
              <div class="scene-rule-actions">
                <button
                  type="button"
                  class="icon-btn xs"
                  :disabled="wifiBusy || index === 0"
                  :title="tr('上移')"
                  :aria-label="tr('上移')"
                  data-testid="wifi-scene-rule-up"
                  @click="moveRule(index, -1)"
                >
                  <Icon name="chevron-up" :size="13" />
                </button>
                <button
                  type="button"
                  class="icon-btn xs"
                  :disabled="wifiBusy || index === rules.length - 1"
                  :title="tr('下移')"
                  :aria-label="tr('下移')"
                  data-testid="wifi-scene-rule-down"
                  @click="moveRule(index, 1)"
                >
                  <Icon name="chevron-down" :size="13" />
                </button>
                <button
                  type="button"
                  class="icon-btn xs"
                  :disabled="wifiBusy"
                  :title="tr('编辑')"
                  :aria-label="tr('编辑')"
                  data-testid="wifi-scene-rule-edit"
                  @click="openEditRule(rule)"
                >
                  <Icon name="edit" :size="13" />
                </button>
                <button
                  type="button"
                  class="icon-btn xs danger-text"
                  :disabled="wifiBusy"
                  :title="tr('删除')"
                  :aria-label="tr('删除')"
                  data-testid="wifi-scene-rule-delete"
                  @click="deleteRule(rule.id)"
                >
                  <Icon name="x" :size="13" />
                </button>
              </div>
            </li>
          </ul>
        </div>

        <!-- Quick trusted Wi-Fi bar (always shown on iOS, and available for fast SSID adding on desktop/Android) -->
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
        <p v-else-if="!rules.length" class="muted small" data-testid="wifi-ssid-empty">{{ tr('添加受信任的网络或新建场景规则后生效') }}</p>
      </div>
    </template>

    <EditorDialog
      :open="ruleDialogOpen"
      :title="editingRuleId ? tr('编辑场景规则') : tr('新建场景规则')"
      :subtitle="tr('按列表顺序匹配，离开匹配网络后恢复进入前状态')"
      wide
      :dirty="true"
      :saving="wifiBusy"
      save-testid="wifi-scene-rule-save"
      @save="saveRuleDialog"
      @close="ruleDialogOpen = false"
    >
      <div class="form-stack" data-testid="wifi-scene-rule-dialog">
        <label class="field">
          <span>{{ tr('规则名称') }}</span>
          <input
            v-model="draftName"
            class="input"
            :placeholder="tr('例如：公司网络 / 家庭 Wi-Fi')"
            data-testid="scene-rule-name"
          />
        </label>

        <div class="field">
          <span>{{ tr('触发条件') }}</span>
          <Segmented
            v-model="draftCondition"
            :options="conditionOptions"
            size="sm"
            :label="tr('触发条件')"
            data-testid="scene-rule-condition"
          />
        </div>

        <div v-if="draftCondition === 'wifi_ssid'" class="field">
          <span>{{ tr('匹配 Wi-Fi（SSID）') }}</span>
          <div class="wifi-ssid-form">
            <input
              v-model="draftSsidInput"
              class="input sm grow"
              spellcheck="false"
              :placeholder="tr('输入 Wi-Fi 名称')"
              data-testid="scene-rule-ssid-input"
              @keydown.enter.prevent="addDraftSsid()"
            />
            <button
              v-if="wifi.current_ssid && !draftSsids.includes(wifi.current_ssid)"
              type="button"
              class="btn ghost sm"
              @click="addDraftSsid(wifi.current_ssid)"
            >{{ tr('当前 Wi-Fi') }}</button>
            <button
              type="button"
              class="btn sm"
              :disabled="!draftSsidInput.trim()"
              data-testid="scene-rule-ssid-add"
              @click="addDraftSsid()"
            >{{ tr('添加') }}</button>
          </div>
          <div v-if="draftSsids.length" class="wifi-ssid-chips">
            <span v-for="ssid in draftSsids" :key="ssid" class="trusted-ssid">
              <span class="mono">{{ ssid }}</span>
              <button type="button" class="icon-btn xs" :aria-label="tr('移除 {0}', { 0: ssid })" @click="draftSsids = draftSsids.filter((s) => s !== ssid)">
                <Icon name="x" :size="12" />
              </button>
            </span>
          </div>
        </div>

        <div class="scene-rule-toggle-row">
          <div class="grow">
            <div class="small strong">{{ tr('断开代理连接') }}</div>
            <div class="muted small">{{ tr('触发时暂停接管，离开后自动重连') }}</div>
          </div>
          <Toggle
            :model-value="draftDisconnect"
            :label="tr('断开代理连接')"
            data-testid="scene-rule-disconnect"
            @update:model-value="(on) => { draftDisconnect = on; ruleError = null }"
          />
        </div>

        <template v-if="!draftDisconnect">
          <label class="field">
            <span>{{ tr('切换配置（可选）') }}</span>
            <SelectField
              :model-value="draftProfileId"
              :options="profileOptions"
              :sheet="compact"
              :label="tr('切换配置')"
              data-testid="scene-rule-profile"
              @update:model-value="(v) => { draftProfileId = String(v); ruleError = null }"
            />
          </label>

          <label class="field">
            <span>{{ tr('切换出站模式（可选）') }}</span>
            <SelectField
              :model-value="draftMode"
              :options="modeOptions"
              :sheet="compact"
              :label="tr('切换出站模式')"
              data-testid="scene-rule-mode"
              @update:model-value="(v) => { draftMode = String(v) as '' | Mode; ruleError = null }"
            />
          </label>

          <div v-if="manualGroups.length" class="field">
            <span>{{ tr('指定代理组节点（可选）') }}</span>
            <div class="wifi-ssid-form">
              <SelectField
                :model-value="draftNewGroup"
                :options="groupOptions"
                :sheet="compact"
                size="sm"
                :label="tr('代理组')"
                @update:model-value="(v) => { draftNewGroup = String(v); draftNewNode = '' }"
              />
              <SelectField
                v-if="draftNewGroup"
                :model-value="draftNewNode"
                :options="[{ value: '', label: tr('选择节点') }, ...nodesForDraftGroup]"
                :sheet="compact"
                size="sm"
                :label="tr('目标节点')"
                @update:model-value="(v) => { draftNewNode = String(v) }"
              />
              <button
                type="button"
                class="btn sm"
                :disabled="!draftNewGroup || !draftNewNode"
                @click="addDraftNodeSelection"
              >{{ tr('添加') }}</button>
            </div>
            <div v-if="draftNodeSelections.length" class="wifi-ssid-chips">
              <span v-for="sel in draftNodeSelections" :key="sel.group" class="trusted-ssid">
                <span class="small">{{ sel.group }} → {{ sel.node }}</span>
                <button
                  type="button"
                  class="icon-btn xs"
                  :aria-label="tr('移除 {0}', { 0: sel.group })"
                  @click="draftNodeSelections = draftNodeSelections.filter((s) => s.group !== sel.group)"
                >
                  <Icon name="x" :size="12" />
                </button>
              </span>
            </div>
          </div>
        </template>

        <p v-if="ruleError" class="field-error small" role="alert" data-testid="scene-rule-error">
          <Icon name="alert" :size="13" /><span>{{ ruleError }}</span>
        </p>
      </div>
    </EditorDialog>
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
.scene-rules-wrap {
  display: flex;
  flex-direction: column;
  gap: 8px;
}
.scene-rules-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
}
.scene-rules-list {
  list-style: none;
  margin: 0;
  padding: 0;
  display: flex;
  flex-direction: column;
  gap: 4px;
}
.scene-rule-row {
  display: flex;
  align-items: center;
  gap: 10px;
  padding: 8px 10px;
  border-radius: var(--radius-control);
  background: var(--surface-2);
}
.scene-rule-row.active {
  background: var(--accent-soft);
}
.scene-rule-row.disabled {
  opacity: 0.6;
}
.scene-rule-main {
  display: flex;
  flex-direction: column;
  gap: 2px;
  min-width: 0;
  flex: 1;
}
.scene-rule-name {
  font-size: var(--text-md);
  font-weight: 560;
  display: inline-flex;
  align-items: center;
  gap: 6px;
}
.scene-rule-live {
  font-size: var(--text-xs);
  color: var(--good-ink);
  font-weight: 600;
}
.scene-rule-desc {
  overflow-wrap: anywhere;
}
.scene-rule-actions {
  display: inline-flex;
  align-items: center;
  gap: 2px;
  flex: none;
}
.scene-rule-toggle-row {
  display: flex;
  align-items: center;
  gap: 12px;
  padding: 4px 0;
}
.wifi-ssid-form {
  display: flex;
  align-items: center;
  gap: 8px;
  flex-wrap: wrap;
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
