<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, ref, watch } from 'vue'
import { ruleKindSearchText } from '../../lib/clashKeywords'
import { tr } from '../../lib/i18n'
import { useStore } from '../../lib/store'
import {
  visualRuleSupportsNoResolve,
  type VisualRule,
  type VisualRulePosition,
  type VisualRuleScope,
  type VisualRuleType,
} from '../../lib/types'
import { registerLayer } from '../../lib/ui/focus'
import {
  analyzeVisualRuleInput,
  findDuplicateVisualRule,
  getVisualRuleGroups,
  getVisualRuleTypeMeta,
  prepareVisualRuleCandidate,
  VISUAL_RULE_MAX_NOTE_LENGTH,
  visualRuleNoteCharCount,
  type VisualRuleInputSuggestion,
} from '../../lib/visualRules'
import Icon from '../Icon.vue'
import Modal from '../Modal.vue'
import Segmented from '../Segmented.vue'
import SelectField, { type SelectOption } from '../SelectField.vue'
import Toggle from '../Toggle.vue'
import { MANUAL_POLICY, rulePolicyOptions } from './text'

export interface VisualRulePrefill {
  rule_type?: VisualRuleType
  value?: string
  policy?: string
  no_resolve?: boolean
  note?: string
  /** A new rule is enabled unless this says otherwise. */
  enabled?: boolean
}

/**
 * One custom rule: target and policy, a type that follows the target, the rest folded. It starts from `rule` or `prefill`
 * when created, checks against `rules` and hands the result to the page; it saves nothing.
 */
const props = defineProps<{
  /** The rule being edited; a new one without it. */
  rule?: VisualRule | null
  prefill?: VisualRulePrefill | null
  /** Rules it must not repeat. */
  rules: readonly VisualRule[]
  /** Profile a rule can be limited to. */
  profileId: string | null
  /** A new rule starts limited to that profile. */
  forProfile?: boolean
  submitLabel?: string
  primary?: boolean
  busy?: boolean
  compact?: boolean
}>()
const emit = defineEmits<{ submit: [rule: Omit<VisualRule, 'id'>]; cancel: []; editExisting: [ruleId: string] }>()

const store = useStore()
const profiles = computed(() => store.snapshot.value.profiles)

const start = props.rule
const wanted = props.prefill
const type = ref<VisualRuleType>(start?.rule_type ?? wanted?.rule_type ?? 'DOMAIN-SUFFIX')
const value = ref(start?.value ?? wanted?.value ?? '')
const policy = ref(start?.policy ?? (wanted?.policy || 'DIRECT'))
const policyManual = ref(false)
const noResolve = ref(
  start?.no_resolve ??
    (visualRuleSupportsNoResolve(type.value) && (wanted?.no_resolve ?? (type.value === 'IP-CIDR' || type.value === 'IP-CIDR6'))),
)
const position = ref<VisualRulePosition>(start?.position === 'before_match' ? 'before_match' : 'prepend')
const note = ref(start?.note ?? wanted?.note ?? '')
const scope = ref<'global' | 'profile'>((start ? start.scope.kind === 'profile' : props.forProfile && props.profileId) ? 'profile' : 'global')
const scopeProfileId = ref(start?.scope.kind === 'profile' ? start.scope.profile_id : props.profileId)
/** Options that are in use stay in sight. */
const advancedOpen = ref(Boolean(note.value) || (Boolean(start) && (scope.value === 'profile' || position.value === 'before_match')))
const error = ref<string | null>(null)
const errorField = ref<'value' | 'policy' | 'note' | 'general' | null>(null)
/** The rule a new one would repeat. One with another scope may be repeated on purpose, e.g. to route one profile differently. */
const duplicate = ref<{ id: string; allowed: boolean } | null>(null)

const typePickerOpen = ref(false)
const typePickerQuery = ref('')
const typeTriggerRef = ref<HTMLButtonElement | null>(null)
const typePopoverRef = ref<HTMLDivElement | null>(null)
const typeSearchRef = ref<HTMLInputElement | null>(null)
const typePopoverStyle = ref<Record<string, string>>({})
const typeFlipAbove = ref(false)
let releaseTypeLayer: (() => void) | null = null

const ruleTypeGroups = computed(() => getVisualRuleGroups())
const selectedTypeMeta = computed(() => getVisualRuleTypeMeta(type.value))
const filteredTypeGroups = computed(() => {
  const needle = typePickerQuery.value.trim().toLowerCase()
  if (!needle) return ruleTypeGroups.value
  return ruleTypeGroups.value
    .map((group) => ({
      ...group,
      types: group.types.filter(
        (meta) =>
          ruleKindSearchText(meta.type).toLowerCase().includes(needle) ||
          meta.description.toLowerCase().includes(needle) ||
          meta.example.toLowerCase().includes(needle),
      ),
    }))
    .filter((group) => group.types.length > 0)
})

/** The type follows the target until the user picks one; a rule that already has a type keeps it. */
const AUTO_TYPES: readonly VisualRuleType[] = ['DOMAIN', 'DOMAIN-SUFFIX', 'IP-CIDR', 'IP-CIDR6', 'IP-ASN']
const typeManual = ref(Boolean(start) || Boolean(wanted?.rule_type && !AUTO_TYPES.includes(wanted.rule_type)))

const suggestion = computed<VisualRuleInputSuggestion | null>(() => analyzeVisualRuleInput(type.value, value.value))
/** A whole rule line also changes the policy, so filling that in stays a choice. */
const smartSuggestion = computed(() =>
  typeManual.value || suggestion.value?.kind === 'standard-line' ? suggestion.value : null,
)

const noteCharCount = computed(() => visualRuleNoteCharCount(note.value))

const POSITION_OPTIONS = computed((): readonly { id: VisualRulePosition; label: string }[] =>
  props.compact
    ? [{ id: 'prepend', label: tr('前置') }, { id: 'before_match', label: tr('兜底前') }]
    : [{ id: 'prepend', label: tr('前置（订阅规则之前）') }, { id: 'before_match', label: tr('兜底前（MATCH / FINAL 之前）') }],
)

const FORM_SCOPE_OPTIONS = computed((): readonly { id: 'global' | 'profile'; label: string }[] => {
  const opts: { id: 'global' | 'profile'; label: string }[] = [
    { id: 'global', label: tr('全局生效') },
  ]
  const boundProfileId = scopeProfileId.value ?? props.profileId
  if (boundProfileId) {
    const found = profiles.value.find((p) => p.id === boundProfileId)
    const label = found ? found.name : tr('配置 {0}', { 0: boundProfileId })
    opts.push({ id: 'profile', label: tr('仅「{0}」', { 0: label }) })
  }
  return opts
})

const policyOptions = computed<SelectOption[]>(() => {
  const options = rulePolicyOptions(store)
  const current = policy.value.trim()
  if (current && !options.some((option) => option.value === current)) {
    options.push({ value: current, label: current, hint: tr('自定义'), icon: 'edit' })
  }
  return [...options, { value: MANUAL_POLICY, label: tr('手动输入策略名…'), icon: 'edit' }]
})

const advancedSummary = computed(() => {
  const parts: string[] = []
  if (scope.value === 'profile') {
    const pid = scopeProfileId.value ?? props.profileId
    const found = pid ? profiles.value.find((p) => p.id === pid) : null
    parts.push(found ? tr('仅「{0}」', { 0: found.name }) : tr('仅当前配置'))
  }
  if (position.value === 'before_match') {
    parts.push(tr('兜底前'))
  }
  if (visualRuleSupportsNoResolve(type.value) && noResolve.value) {
    parts.push('no-resolve')
  }
  if (note.value.trim()) parts.push(tr('有备注'))
  return parts.join(' · ')
})

// ── Grouped rule type picker logic ──────────────────────────────────────────

function updateTypePopoverPosition() {
  const trigger = typeTriggerRef.value
  if (!trigger) return
  const rect = trigger.getBoundingClientRect()
  const vw = window.innerWidth || 1024
  const vh = window.innerHeight || 768
  const gap = 6
  const margin = 10
  const spaceBelow = Math.max(0, vh - rect.bottom - margin)
  const spaceAbove = Math.max(0, rect.top - margin)
  const placeAbove = spaceBelow < 320 && spaceAbove > spaceBelow
  typeFlipAbove.value = placeAbove

  const minWidth = Math.max(Math.round(rect.width), 300)
  const maxWidth = Math.min(Math.max(minWidth, 380), vw - margin * 2)
  const left = Math.max(margin, Math.min(Math.round(rect.left), vw - minWidth - margin))
  const availableSpace = Math.min(380, Math.max(140, (placeAbove ? spaceAbove : spaceBelow) - gap))

  typePopoverStyle.value = {
    minWidth: `${minWidth}px`,
    maxWidth: `${maxWidth}px`,
    maxHeight: `${Math.round(availableSpace)}px`,
    left: `${left}px`,
    ...(placeAbove
      ? { bottom: `${Math.round(vh - rect.top + gap)}px` }
      : { top: `${Math.round(rect.bottom + gap)}px` }),
  }
}

function onTypeOutsideMousedown(event: Event) {
  const target = event.target
  if (!(target instanceof Node)) return
  if (typePopoverRef.value?.contains(target)) return
  if (typeTriggerRef.value?.contains(target)) return
  closeTypePicker(false)
}

function attachTypeListeners() {
  document.addEventListener('mousedown', onTypeOutsideMousedown)
  window.addEventListener('resize', updateTypePopoverPosition)
  releaseTypeLayer = registerLayer(() => closeTypePicker(true))
}

function detachTypeListeners() {
  document.removeEventListener('mousedown', onTypeOutsideMousedown)
  window.removeEventListener('resize', updateTypePopoverPosition)
  releaseTypeLayer?.()
  releaseTypeLayer = null
}

function openTypePicker() {
  if (typePickerOpen.value) return
  typePickerQuery.value = ''
  if (!props.compact) updateTypePopoverPosition()
  typePickerOpen.value = true
}

function closeTypePicker(restoreFocus = false) {
  if (!typePickerOpen.value) return
  typePickerOpen.value = false
  typePickerQuery.value = ''
  if (restoreFocus) {
    void nextTick(() => typeTriggerRef.value?.focus({ preventScroll: true }))
  }
}

function toggleTypePicker() {
  if (typePickerOpen.value) closeTypePicker(true)
  else openTypePicker()
}

function selectRuleType(nextType: VisualRuleType) {
  typeManual.value = true
  const changed = type.value !== nextType
  type.value = nextType
  if (!visualRuleSupportsNoResolve(nextType)) {
    noResolve.value = false
  } else if (changed && !props.rule && (nextType === 'IP-CIDR' || nextType === 'IP-CIDR6')) {
    noResolve.value = true
  }
  clearError()
  closeTypePicker(true)
}

watch([typePickerOpen, () => props.compact], ([isOpen, compact]) => {
  if (compact) {
    detachTypeListeners()
    return
  }
  if (isOpen) {
    attachTypeListeners()
    void nextTick(() => {
      updateTypePopoverPosition()
      typeSearchRef.value?.focus({ preventScroll: true })
    })
  } else {
    detachTypeListeners()
  }
})

onBeforeUnmount(() => {
  detachTypeListeners()
})

watch(type, (next) => {
  if (!visualRuleSupportsNoResolve(next)) noResolve.value = false
})

function clearError() {
  error.value = null
  errorField.value = null
  duplicate.value = null
}
watch(scope, clearError)

function onPolicySelect(next: string | number) {
  clearError()
  policyManual.value = next === MANUAL_POLICY
  if (!policyManual.value) policy.value = String(next)
}

/** Typing only changes the type; the text itself waits for `tidyValue`, so the caret never jumps. */
function detectType() {
  clearError()
  if (typeManual.value) return
  // Tidying drops the `AS` prefix, so digits alone still mean the number the user is editing.
  if (type.value === 'IP-ASN' && /^\d*$/.test(value.value.trim())) return
  const found = analyzeVisualRuleInput('DOMAIN-SUFFIX', value.value)
  if (found?.kind === 'standard-line') return
  const next = found?.suggestedType ?? 'DOMAIN-SUFFIX'
  if (next === type.value) return
  type.value = next
  noResolve.value = visualRuleSupportsNoResolve(next) && (found?.suggestedNoResolve ?? false)
}

/** `https://claude.ai/chat` → `claude.ai`, `1.2.3.4` → `1.2.3.4/32`, once the user is done typing. */
function tidyValue() {
  if (typeManual.value) return
  const found = analyzeVisualRuleInput(type.value, value.value)
  if (found && found.kind !== 'standard-line' && found.suggestedType === type.value) value.value = found.suggestedValue
}

function applySmartSuggestion() {
  const chosen = smartSuggestion.value
  if (!chosen) return
  if (chosen.kind === 'standard-line') typeManual.value = true
  type.value = chosen.suggestedType
  value.value = chosen.suggestedValue
  if (chosen.suggestedPolicy) {
    policyManual.value = false
    policy.value = chosen.suggestedPolicy
  }
  if (!visualRuleSupportsNoResolve(chosen.suggestedType)) noResolve.value = false
  else if (chosen.suggestedNoResolve !== undefined) noResolve.value = chosen.suggestedNoResolve
  clearError()
}

function currentScope(): VisualRuleScope {
  const id = scopeProfileId.value ?? props.profileId
  return scope.value === 'profile' && id ? { kind: 'profile', profile_id: id } : { kind: 'global' }
}

/** False when the rule is not valid or already there; the reason is shown. */
function submit(repeat = false): boolean {
  clearError()
  tidyValue()
  const prepared = prepareVisualRuleCandidate(
    {
      enabled: props.rule?.enabled ?? props.prefill?.enabled ?? true,
      scope: currentScope(),
      rule_type: type.value,
      value: value.value,
      policy: policy.value,
      no_resolve: visualRuleSupportsNoResolve(type.value) && noResolve.value,
      note: note.value,
      position: position.value,
    },
    [...props.rules],
    props.rule?.id ?? null,
  )
  if (prepared.error || !prepared.rule) {
    error.value = prepared.error?.message ?? tr('规则格式无效')
    errorField.value = prepared.error?.field ?? 'general'
    if (errorField.value === 'note') advancedOpen.value = true
    if (prepared.error?.duplicateId) duplicate.value = { id: prepared.error.duplicateId, allowed: false }
    return false
  }
  const same = props.rule || repeat ? null : findDuplicateVisualRule(props.rules, prepared.rule, props.profileId)
  if (same) {
    const owner = same.scope.kind === 'profile' ? same.scope.profile_id : null
    error.value = owner
      ? tr('「{0}」的规则中已有相同的规则', { 0: profiles.value.find((p) => p.id === owner)?.name ?? owner })
      : tr('全局规则中已有相同的规则')
    errorField.value = 'value'
    duplicate.value = { id: same.id, allowed: true }
    return false
  }
  emit('submit', prepared.rule)
  return true
}

const filled = computed(() => Boolean(value.value.trim()))
const state = () => JSON.stringify([type.value, value.value, policy.value, noResolve.value, position.value, note.value, scope.value])
const initial = state()
const changed = computed(() => state() !== initial)
defineExpose({ submit: () => submit(), filled, changed, scope: currentScope })
</script>

<template>
  <form
    class="vr-panel vr-form-card stack-sm"
    novalidate
    data-testid="visual-rule-form"
    @submit.prevent="submit()"
  >
    <div class="vr-panel-head">
      <button type="button" class="icon-btn sm" :aria-label="tr('返回')" :title="tr('返回')" data-panel-back data-testid="visual-rule-cancel-edit" @click="emit('cancel')">
        <Icon name="chevron-left" :size="16" />
      </button>
      <h3>{{ rule ? tr('编辑分流规则') : tr('添加分流规则') }}</h3>
    </div>

    <div class="vr-form-primary-grid">
      <!-- Match Value -->
      <label class="field">
        <span>{{ tr('匹配值') }}</span>
        <input
          v-model="value"
          type="text"
          class="mono"
          spellcheck="false"
          :placeholder="typeManual ? selectedTypeMeta.example : tr('域名、IP 或网址')"
          :aria-invalid="errorField === 'value' ? 'true' : undefined"
          data-testid="visual-rule-value"
          @input="detectType"
          @change="tidyValue"
        />
      </label>

      <!-- Target Policy -->
      <div class="field">
        <div class="field-label-row">
          <span>{{ tr('目标策略') }}</span>
          <button
            v-if="policyManual"
            type="button"
            class="link-btn small"
            @click="policyManual = false"
          >
            {{ tr('从列表选择') }}
          </button>
        </div>
        <SelectField
          v-if="!policyManual"
          :model-value="policy"
          :options="policyOptions"
          :sheet="compact"
          :label="tr('目标策略')"
          class="field-select"
          data-testid="visual-rule-policy"
          @update:model-value="onPolicySelect"
        />
        <input
          v-else
          v-model="policy"
          type="text"
          spellcheck="false"
          :placeholder="tr('例如：节点选择 或 DIRECT')"
          :aria-invalid="errorField === 'policy' ? 'true' : undefined"
          data-testid="visual-rule-policy-manual"
          @input="clearError"
        />
      </div>
    </div>

    <!-- Smart Input Suggestion Bar -->
    <div
      v-if="smartSuggestion"
      class="vr-smart-hint"
      role="status"
      data-testid="visual-rule-smart-hint"
    >
      <span class="small grow">{{ smartSuggestion.reason }}</span>
      <button
        type="button"
        class="btn ghost xs vr-smart-apply"
        data-testid="visual-rule-smart-apply"
        @click="applySmartSuggestion"
      >
        {{ smartSuggestion.actionLabel }}
      </button>
    </div>

    <!-- Grouped Rule Type Picker -->
    <div class="field">
      <div class="field-label-row">
        <span>{{ tr('规则类型') }}</span>
        <span v-if="!typeManual && filled" class="muted small vr-type-auto" data-testid="visual-rule-type-auto">{{ tr('按匹配值自动判断') }}</span>
      </div>
      <button
        ref="typeTriggerRef"
        type="button"
        role="combobox"
        class="input select-trigger vr-type-trigger"
        :class="{ open: typePickerOpen }"
        :aria-haspopup="compact ? 'dialog' : 'listbox'"
        :aria-expanded="typePickerOpen"
        :aria-label="`${tr('规则类型')}：${selectedTypeMeta.type}（${selectedTypeMeta.description}）`"
        data-testid="visual-rule-type"
        @click="toggleTypePicker"
      >
        <span class="vr-type-trigger-code mono">{{ selectedTypeMeta.type }}</span>
        <span class="vr-type-trigger-desc" :title="selectedTypeMeta.description">{{ selectedTypeMeta.description }}</span>
        <Icon name="chevron-down" :size="14" class="select-chevron" />
      </button>
    </div>

    <!-- Progressive Disclosure: Advanced Options -->
    <div class="vr-advanced-block">
      <button
        type="button"
        class="vr-advanced-toggle"
        :aria-expanded="advancedOpen"
        data-testid="visual-rule-advanced-toggle"
        @click="advancedOpen = !advancedOpen"
      >
        <Icon :name="advancedOpen ? 'chevron-down' : 'chevron-right'" :size="14" />
        <span>{{ tr('高级选项') }}</span>
        <span v-if="!advancedOpen && advancedSummary" class="vr-advanced-summary muted small">{{ advancedSummary }}</span>
      </button>

      <div
        v-if="advancedOpen"
        class="vr-advanced-panel stack-sm"
        data-testid="visual-rule-advanced-panel"
      >
        <!-- Note (aligned to backend 120-char limit) -->
        <label class="field">
          <div class="field-label-row">
            <span>{{ tr('备注') }}</span>
            <span
              v-if="noteCharCount >= 90"
              class="muted small mono"
              :class="{ 'vr-note-over': noteCharCount > VISUAL_RULE_MAX_NOTE_LENGTH }"
            >
              {{ noteCharCount }}/{{ VISUAL_RULE_MAX_NOTE_LENGTH }}
            </span>
          </div>
          <input
            v-model="note"
            type="text"
            :maxlength="VISUAL_RULE_MAX_NOTE_LENGTH"
            :placeholder="tr('便于记录规则用途')"
            :aria-invalid="errorField === 'note' ? 'true' : undefined"
            data-testid="visual-rule-note"
            @input="clearError"
          />
        </label>
        <div v-if="FORM_SCOPE_OPTIONS.length > 1" class="vr-adv-row">
          <span class="small muted vr-adv-label">{{ tr('生效范围') }}</span>
          <Segmented
            v-model="scope"
            :options="FORM_SCOPE_OPTIONS"
            size="sm"
            scrollable
            :label="tr('规则作用域')"
            data-testid="visual-rule-scope"
          />
        </div>

        <div class="vr-adv-row">
          <span class="small muted vr-adv-label">{{ tr('插入位置') }}</span>
          <Segmented
            v-model="position"
            :options="POSITION_OPTIONS"
            size="sm"
            scrollable
            :label="tr('插入位置')"
            data-testid="visual-rule-position"
          />
        </div>
        <p class="muted small vr-inline-note">
          <span>{{ tr('前置规则优先级高于订阅原规则；兜底前规则仅在订阅规则均未命中时生效') }}</span>
        </p>

        <div v-if="visualRuleSupportsNoResolve(type)" class="vr-adv-row">
          <span class="small muted vr-adv-label mono">no-resolve</span>
          <div class="vr-no-resolve">
            <Toggle
              v-model="noResolve"
              label="no-resolve"
              data-testid="visual-rule-no-resolve"
            />
            <span class="small muted">{{ tr('跳过 DNS 解析，直接按目标 IP 匹配') }}</span>
          </div>
        </div>
      </div>
    </div>

    <p
      v-if="type === 'PROCESS-NAME' || type === 'PROCESS-PATH'"
      class="muted small vr-inline-note"
      data-testid="visual-rule-process-hint"
    >
      <span>{{ tr('提示：iOS 等不支持进程名识别的系统会忽略 PROCESS-NAME 规则，但不影响保存与桌面端生效。') }}</span>
    </p>

    <p v-if="error" class="field-error small" role="alert" data-testid="visual-rule-error">
      <Icon name="alert" :size="13" />
      <span>{{ error }}</span>
    </p>
    <div v-if="duplicate" class="vr-duplicate">
      <button type="button" class="btn sm" data-testid="visual-rule-edit-existing" @click="emit('editExisting', duplicate.id)">{{ tr('编辑已有规则') }}</button>
      <button v-if="duplicate.allowed" type="button" class="btn ghost sm" data-testid="visual-rule-add-anyway" @click="submit(true)">{{ tr('仍然添加') }}</button>
    </div>

    <div class="vr-form-foot">
      <button
        type="submit"
        class="btn sm"
        :class="{ primary }"
        :disabled="busy"
        :aria-busy="busy || undefined"
        data-testid="visual-rule-add"
      >
        {{ submitLabel ?? (rule ? tr('更新规则') : tr('添加到列表')) }}
      </button>
    </div>
  </form>

  <!-- Grouped Rule Type Picker: Desktop Popover -->
  <Teleport to="body">
    <div
      v-if="typePickerOpen && !compact"
      ref="typePopoverRef"
      class="vr-type-popover"
      :class="{ above: typeFlipAbove }"
      :style="typePopoverStyle"
      data-focus-portal
      data-testid="visual-rule-type-popover"
    >
      <div class="select-search">
        <Icon name="search" :size="13" />
        <input
          ref="typeSearchRef"
          v-model="typePickerQuery"
          type="search"
          :placeholder="tr('搜索规则类型或示例…')"
          :aria-label="tr('筛选规则类型')"
          data-testid="visual-rule-type-search"
        />
        <button
          v-if="typePickerQuery"
          type="button"
          class="icon-btn xs"
          :aria-label="tr('清空')"
          @click="typePickerQuery = ''"
        >
          <Icon name="x" :size="12" />
        </button>
      </div>
      <div class="vr-type-list" role="listbox" :aria-label="tr('规则类型')">
        <div v-for="group in filteredTypeGroups" :key="group.id" class="vr-type-group" role="group" :aria-label="group.label">
          <div class="vr-type-group-head">{{ group.label }}</div>
          <button
            v-for="meta in group.types"
            :key="meta.type"
            type="button"
            role="option"
            class="vr-type-opt"
            :class="{ selected: meta.type === type }"
            :aria-selected="meta.type === type"
            :aria-label="`${meta.type}（${meta.description}）`"
            :data-option-value="meta.type"
            @click="selectRuleType(meta.type)"
          >
            <span class="vr-type-opt-code mono">{{ meta.type }}</span>
            <span class="vr-type-opt-desc muted small">{{ meta.description }} · {{ meta.example }}</span>
          </button>
        </div>
        <p v-if="!filteredTypeGroups.length" class="select-empty muted small">{{ tr('无匹配项') }}</p>
      </div>
    </div>
  </Teleport>

  <!-- Grouped Rule Type Picker: Mobile Sheet -->
  <Modal
    v-if="compact"
    :open="typePickerOpen"
    :title="tr('选择规则类型')"
    @close="closeTypePicker(false)"
  >
    <div class="stack-sm">
      <div class="search">
        <Icon name="search" :size="14" />
        <input
          v-model="typePickerQuery"
          type="search"
          :placeholder="tr('搜索规则类型或示例…')"
          :aria-label="tr('筛选规则类型')"
          data-testid="visual-rule-type-search"
        />
        <button
          v-if="typePickerQuery"
          type="button"
          class="icon-btn xs"
          :aria-label="tr('清空')"
          @click="typePickerQuery = ''"
        >
          <Icon name="x" :size="12" />
        </button>
      </div>
      <div class="vr-type-list vr-type-list-sheet" role="listbox" :aria-label="tr('规则类型')">
        <div v-for="group in filteredTypeGroups" :key="group.id" class="vr-type-group" role="group" :aria-label="group.label">
          <div class="vr-type-group-head">{{ group.label }}</div>
          <button
            v-for="meta in group.types"
            :key="meta.type"
            type="button"
            role="option"
            class="vr-type-opt"
            :class="{ selected: meta.type === type }"
            :aria-selected="meta.type === type"
            :aria-label="`${meta.type}（${meta.description}）`"
            :data-option-value="meta.type"
            @click="selectRuleType(meta.type)"
          >
            <span class="vr-type-opt-code mono">{{ meta.type }}</span>
            <span class="vr-type-opt-desc muted small">{{ meta.description }} · {{ meta.example }}</span>
          </button>
        </div>
        <p v-if="!filteredTypeGroups.length" class="select-empty muted small">{{ tr('无匹配项') }}</p>
      </div>
    </div>
  </Modal>
</template>

<style scoped>
.vr-panel {
  min-width: 0;
  padding: 14px var(--row-pad-x);
  border: 1px solid var(--card-border-subtle);
  border-radius: var(--radius-card);
  background: var(--card-bg);
}

.vr-panel-head {
  display: flex;
  align-items: center;
  gap: 8px;
}

/* The arrow lines up with the fields below, not its larger pointer target. */
.vr-panel-head > .icon-btn {
  margin-left: -7px;
}
:global(.compact .vr-panel-head > .icon-btn) {
  margin-left: -14px;
}

.vr-type-auto {
  font-weight: 400;
}

.vr-panel-head h3 {
  flex: 1;
  min-width: 0;
  font-size: var(--text-lg);
  font-weight: 650;
}

.vr-inline-note {
  display: flex;
  align-items: center;
  gap: 6px;
  margin: 0;
}

.vr-duplicate {
  display: flex;
  flex-wrap: wrap;
  gap: 8px;
}
:global(.compact .vr-duplicate .btn) {
  min-height: var(--touch-min);
}

.vr-form-foot {
  display: flex;
  justify-content: flex-end;
  align-items: center;
  gap: 8px;
  padding-top: 4px;
}

.vr-form-primary-grid {
  display: grid;
  grid-template-columns: minmax(220px, 1.45fr) minmax(190px, 1fr);
  gap: 10px;
}

.vr-form-primary-grid > .field {
  min-width: 0;
}

.vr-type-trigger {
  justify-content: space-between;
  gap: 8px;
}

.vr-type-trigger-code {
  flex: none;
  font-weight: 500;
}

.vr-type-trigger-desc {
  flex: 1 1 0;
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  text-align: right;
  font-size: max(var(--font-min), 11px);
  color: var(--muted);
}

.vr-smart-hint {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 8px;
  color: var(--text-2);
}

.vr-smart-apply {
  flex: none;
}

.vr-note-over {
  color: var(--poor-ink);
}

.vr-advanced-toggle {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  border: 0;
  background: transparent;
  padding: 2px 0;
  color: var(--text-2);
  font-size: var(--type-footnote);
  font-weight: 500;
  cursor: pointer;
}

:global(.compact .vr-advanced-toggle) {
  min-height: var(--touch-min);
}

.vr-advanced-toggle:hover {
  color: var(--text);
}

.vr-advanced-summary {
  font-weight: 400;
}

.vr-advanced-panel {
  margin-top: 10px;
  min-width: 0;
}

.vr-adv-row {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 8px;
  min-width: 0;
  max-width: 100%;
}

.vr-adv-label {
  min-width: 68px;
}

.vr-no-resolve {
  display: inline-flex;
  align-items: center;
  gap: 8px;
  min-width: 0;
  max-width: 100%;
}

/* Grouped Rule Type Picker Popover & List */
.vr-type-popover {
  position: fixed;
  z-index: var(--z-select);
  display: flex;
  flex-direction: column;
  border-radius: var(--radius-panel);
  border: 1px solid var(--card-border);
  background: var(--overlay-surface);
  box-shadow: var(--shadow-lg);
  overflow: hidden;
}

.vr-type-list {
  overflow-y: auto;
  padding: 6px;
  display: flex;
  flex-direction: column;
  gap: 8px;
  max-height: 320px;
}

.vr-type-list-sheet {
  max-height: 60dvh;
  padding: 0;
}

.vr-type-group {
  display: flex;
  flex-direction: column;
  gap: 2px;
}

.vr-type-group-head {
  padding: 4px 8px 2px;
  font-size: max(var(--font-min), 11px);
  font-weight: 600;
  color: var(--muted);
  letter-spacing: 0.02em;
}

.vr-type-opt {
  display: flex;
  flex-direction: column;
  gap: 2px;
  width: 100%;
  padding: 7px 9px;
  border: 0;
  border-radius: var(--radius-sm);
  background: transparent;
  color: var(--text);
  text-align: left;
  cursor: pointer;
  transition: background var(--dur-fast) var(--ease);
}

.vr-type-opt:hover {
  background: var(--hover);
}

.vr-type-opt.selected {
  background: var(--accent-soft);
}

.vr-type-opt-code {
  font-size: 13px;
  font-weight: 500;
}

.vr-type-opt-desc {
  font-size: max(var(--font-min), 11.5px);
  line-height: 1.35;
}

@media (max-width: 720px) {
  .vr-form-primary-grid {
    grid-template-columns: 1fr;
  }
}

@media (prefers-reduced-motion: reduce) {
  .vr-type-opt {
    transition: none;
  }
}
</style>
