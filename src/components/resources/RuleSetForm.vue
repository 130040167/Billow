<script setup lang="ts">
import { computed, reactive, ref, watch } from 'vue'
import { tr } from '../../lib/i18n'
import { useResources } from '../../lib/resources'
import { useStore } from '../../lib/store'
import type { VisualRuleProvider, VisualRuleProviderBehavior, VisualRuleProviderFormat } from '../../lib/types'
import Icon from '../Icon.vue'
import Modal from '../Modal.vue'
import Segmented from '../Segmented.vue'
import SelectField from '../SelectField.vue'
import Toggle from '../Toggle.vue'
import { isHttpUrl, MANUAL_POLICY, policyOptions, primaryGroup } from './text'
import { useUnsavedGuard } from './unsaved'
import UnsavedDialog from './UnsavedDialog.vue'

/** Add or edit one custom rule set. `item` is null for a new one. */
const props = defineProps<{ open: boolean; item: VisualRuleProvider | null; compact?: boolean }>()
const emit = defineEmits<{ close: []; remove: [item: VisualRuleProvider] }>()
const store = useStore()
const resources = useResources(store)

const BEHAVIORS: readonly { id: VisualRuleProviderBehavior; label: string }[] = [
  { id: 'domain', label: 'domain' },
  { id: 'ipcidr', label: 'ipcidr' },
  { id: 'classical', label: 'classical' },
]
const FORMATS: readonly { id: VisualRuleProviderFormat; label: string }[] = [
  { id: 'mrs', label: 'MRS' },
  { id: 'yaml', label: 'YAML' },
  { id: 'text', label: 'TEXT' },
]

const blank = (): VisualRuleProvider => ({
  id: '',
  enabled: true,
  name: '',
  url: '',
  behavior: 'domain',
  format: 'mrs',
  interval: 86400,
  policy: primaryGroup(store) ?? 'DIRECT',
  no_resolve: false,
  pack_id: null,
  note: '',
})
const draft = reactive(blank())
const saving = ref(false)
const error = ref<string | null>(null)
const policyManual = ref(false)
const moreOpen = ref(false)
const policies = computed(() => policyOptions(store, draft.policy, true))
let base: VisualRuleProvider | null = null
let opened = ''

watch(
  () => props.open,
  (open) => {
    if (!open) return
    base = props.item ? { ...props.item } : null
    Object.assign(draft, blank(), props.item ?? {})
    draft.interval ||= 86400
    opened = JSON.stringify(draft)
    error.value = null
    policyManual.value = false
    // Options that differ from the defaults stay in sight.
    moreOpen.value = draft.interval !== 86400 || draft.no_resolve || Boolean(draft.note)
  },
  { immediate: true },
)
watch(
  () => draft.behavior,
  (next) => {
    if (next === 'classical' && draft.format === 'mrs') draft.format = 'yaml'
    if (next === 'domain') draft.no_resolve = false
  },
)

const guard = useUnsavedGuard(store, {
  dirty: () => props.open && JSON.stringify(draft) !== opened,
  busy: () => saving.value,
  discard: () => emit('close'),
})
const beforeClose = () => guard.request()
function close() {
  if (guard.request()) emit('close')
}

function selectPolicy(value: string | number) {
  error.value = null
  policyManual.value = value === MANUAL_POLICY
  if (!policyManual.value) draft.policy = String(value)
}

function problem(entry: VisualRuleProvider): string | null {
  if (!entry.name || /[\r\n,]/.test(entry.name)) return tr('请填写有效的规则集名称（不可为空或包含逗号）')
  if (!isHttpUrl(entry.url)) return tr('请填写合法的 http(s) 规则集 URL')
  if (entry.behavior === 'classical' && entry.format === 'mrs') return tr('MRS 格式仅支持 domain 或 ipcidr 行为，请改选 YAML 或 TEXT')
  if (!entry.policy) return tr('请选择或填写目标路由策略')
  return null
}

async function save() {
  if (saving.value) return
  const entry: VisualRuleProvider = {
    ...draft,
    name: draft.name.trim(),
    url: draft.url.trim(),
    policy: draft.policy.trim(),
    note: draft.note.trim(),
    interval: Math.max(60, Math.trunc(Number(draft.interval) || 86400)),
    no_resolve: draft.behavior !== 'domain' && draft.no_resolve,
  }
  error.value = problem(entry)
  if (error.value) return
  saving.value = true
  const failure = await resources.saveCustom('rule', base, entry)
  saving.value = false
  if (failure) error.value = tr(failure)
  else emit('close')
}
</script>

<template>
  <Modal
    :open="open"
    wide
    detent="medium"
    :title="item ? tr('编辑自定义规则集') : tr('添加自定义规则集')"
    :before-close="beforeClose"
    @close="emit('close')"
  >
    <form id="visual-rule-provider-form" novalidate class="vp-form" data-testid="visual-rule-provider-modal" @submit.prevent="save">
      <div class="vp-form-grid">
        <label class="field">
          <span class="small muted">{{ tr('规则集名称') }}</span>
          <input
            v-model="draft.name"
            type="text"
            class="input"
            :placeholder="tr('例如：my-ai-rules')"
            spellcheck="false"
            autocomplete="off"
            data-testid="vrp-name"
            @input="error = null"
          />
        </label>
        <div class="field">
          <span class="small muted">{{ tr('目标路由策略') }}</span>
          <div v-if="policyManual" class="vp-manual-policy">
            <input
              v-model="draft.policy"
              type="text"
              class="input grow"
              :placeholder="tr('输入策略组名或 DIRECT / REJECT')"
              spellcheck="false"
              data-testid="vrp-policy-manual"
              @input="error = null"
            />
            <button type="button" class="btn ghost sm" @click="policyManual = false">{{ tr('列表') }}</button>
          </div>
          <SelectField
            v-else
            :model-value="draft.policy"
            :options="policies"
            :sheet="compact"
            size="sm"
            :label="tr('目标路由策略')"
            data-testid="vrp-policy"
            @update:model-value="selectPolicy"
          />
        </div>
      </div>
      <label class="field">
        <span class="small muted">{{ tr('远程规则集 URL') }}</span>
        <input
          v-model="draft.url"
          type="url"
          class="input mono"
          placeholder="https://example.com/rules.mrs"
          spellcheck="false"
          autocomplete="off"
          data-testid="vrp-url"
          @input="error = null"
        />
      </label>
      <div class="vp-form-grid">
        <div class="field">
          <span class="small muted">{{ tr('行为类型') }}</span>
          <Segmented
            v-model="draft.behavior"
            :options="BEHAVIORS"
            size="sm"
            :label="tr('行为类型')"
            data-testid="vrp-behavior"
          />
        </div>
        <div class="field">
          <span class="small muted">{{ tr('文件格式') }}</span>
          <Segmented
            v-model="draft.format"
            :options="FORMATS"
            size="sm"
            :label="tr('文件格式')"
            data-testid="vrp-format"
          />
        </div>
      </div>
      <details class="vp-more" :open="moreOpen" data-testid="vrp-more" @toggle="moreOpen = ($event.target as HTMLDetailsElement).open">
        <summary class="vp-more-summary small">
          <Icon name="chevron-right" :size="14" class="vp-more-chevron" />
          {{ tr('高级选项') }}
        </summary>
        <div class="vp-more-body">
          <div class="vp-form-grid">
            <label class="field">
              <span class="small muted">{{ tr('更新间隔（秒）') }}</span>
              <input
                v-model.number="draft.interval"
                type="number"
                min="60"
                step="60"
                class="input mono"
                data-testid="vrp-interval"
              />
            </label>
            <label class="field">
              <span class="small muted">{{ tr('备注（可选）') }}</span>
              <input
                v-model="draft.note"
                type="text"
                class="input"
                :placeholder="tr('用途说明')"
                data-testid="vrp-note"
              />
            </label>
          </div>
          <div v-if="draft.behavior !== 'domain'" class="vp-toggle-row">
            <span class="small">{{ tr('跳过 DNS 解析（no-resolve）') }}</span>
            <Toggle
              v-model="draft.no_resolve"
              :label="tr('跳过 DNS 解析')"
              data-testid="vrp-no-resolve"
            />
          </div>
        </div>
      </details>
      <p v-if="error" class="field-error small" role="alert" data-testid="visual-provider-form-error">
        {{ error }}
      </p>
    </form>
    <template #footer>
      <button
        v-if="item"
        type="button"
        class="btn ghost danger-text set-form-remove"
        :disabled="saving"
        data-testid="vrp-remove"
        @click="emit('remove', item)"
      >{{ tr('删除') }}</button>
      <button type="button" class="btn ghost" :disabled="saving" @click="close">{{ tr('取消') }}</button>
      <button
        type="button"
        class="btn primary"
        :disabled="saving"
        :aria-busy="saving || undefined"
        data-testid="vrp-save"
        @click="save"
      >
        <span v-if="saving" class="spinner xs" aria-hidden="true" />
        {{ tr('保存') }}
      </button>
    </template>
  </Modal>
  <UnsavedDialog
    :open="guard.asking.value"
    :message="tr('规则集还没有保存，放弃后无法恢复。')"
    discard-test-id="discard-vrp"
    @keep="guard.keep"
    @discard="guard.discard"
  />
</template>
