<script setup lang="ts">
import { computed, reactive, ref, watch } from 'vue'
import { tr } from '../../lib/i18n'
import { useResources } from '../../lib/resources'
import { useStore } from '../../lib/store'
import type { VisualProxyProvider } from '../../lib/types'
import Icon from '../Icon.vue'
import Modal from '../Modal.vue'
import Toggle from '../Toggle.vue'
import { isHttpUrl, manualGroups } from './text'
import { useUnsavedGuard } from './unsaved'
import UnsavedDialog from './UnsavedDialog.vue'

/** Add or edit one custom proxy set. `item` is null for a new one. */
const props = defineProps<{ open: boolean; item: VisualProxyProvider | null; compact?: boolean }>()
const emit = defineEmits<{ close: []; remove: [item: VisualProxyProvider] }>()
const store = useStore()
const resources = useResources(store)
const groups = computed(() => manualGroups(store))

const CHECK_URL = 'https://www.gstatic.com/generate_204'
const blank = (): VisualProxyProvider => ({
  id: '',
  enabled: true,
  name: '',
  url: '',
  interval: 3600,
  health_check_enable: true,
  health_check_url: CHECK_URL,
  health_check_interval: 300,
  filter: '',
  exclude_filter: '',
  override_prefix: '',
  target_groups: [],
  note: '',
})
const draft = reactive(blank())
const saving = ref(false)
const error = ref<string | null>(null)
const moreOpen = ref(false)
let base: VisualProxyProvider | null = null
let opened = ''

watch(
  () => props.open,
  (open) => {
    if (!open) return
    base = props.item ? { ...props.item, target_groups: [...props.item.target_groups] } : null
    Object.assign(draft, blank(), base ?? {})
    draft.target_groups = [...draft.target_groups]
    draft.interval ||= 3600
    draft.health_check_url ||= CHECK_URL
    draft.health_check_interval ||= 300
    opened = JSON.stringify(draft)
    error.value = null
    // Options that differ from the defaults stay in sight.
    moreOpen.value =
      draft.interval !== 3600 || !draft.health_check_enable || draft.health_check_url !== CHECK_URL ||
      draft.health_check_interval !== 300 || draft.target_groups.length > 0 ||
      Boolean(draft.filter || draft.exclude_filter || draft.override_prefix || draft.note)
  },
  { immediate: true },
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

function toggleGroup(name: string) {
  draft.target_groups = draft.target_groups.includes(name)
    ? draft.target_groups.filter((group) => group !== name)
    : [...draft.target_groups, name]
}

function problem(entry: VisualProxyProvider): string | null {
  if (!entry.name || /[\r\n,]/.test(entry.name)) return tr('请填写有效的代理集名称（不可为空或包含逗号）')
  if (entry.name.toLowerCase() === 'default') return tr('代理集名称不能使用保留名 default')
  if (!isHttpUrl(entry.url)) return tr('请填写合法的 http(s) 代理集 URL')
  if (entry.health_check_enable && !isHttpUrl(entry.health_check_url)) {
    moreOpen.value = true
    return tr('请填写合法的 http(s) 健康检查 URL')
  }
  return null
}

async function save() {
  if (saving.value) return
  const entry: VisualProxyProvider = {
    ...draft,
    name: draft.name.trim(),
    url: draft.url.trim(),
    interval: Math.max(60, Math.trunc(Number(draft.interval) || 3600)),
    health_check_url: draft.health_check_enable ? draft.health_check_url.trim() || CHECK_URL : '',
    health_check_interval: Math.max(30, Math.trunc(Number(draft.health_check_interval) || 300)),
    filter: draft.filter.trim(),
    exclude_filter: draft.exclude_filter.trim(),
    override_prefix: draft.override_prefix.trim(),
    target_groups: [...draft.target_groups],
    note: draft.note.trim(),
  }
  error.value = problem(entry)
  if (error.value) return
  saving.value = true
  const failure = await resources.saveCustom('proxy', base, entry)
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
    :title="item ? tr('编辑自定义代理集') : tr('添加自定义代理集')"
    :before-close="beforeClose"
    @close="emit('close')"
  >
    <form id="visual-proxy-provider-form" novalidate class="vp-form" data-testid="visual-proxy-provider-modal" @submit.prevent="save">
      <label class="field">
        <span class="small muted">{{ tr('代理集名称') }}</span>
        <input
          v-model="draft.name"
          type="text"
          class="input"
          :placeholder="tr('例如：backup-airport')"
          spellcheck="false"
          autocomplete="off"
          data-testid="vpp-name"
          @input="error = null"
        />
      </label>
      <label class="field">
        <span class="small muted">{{ tr('远程代理集订阅 URL') }}</span>
        <input
          v-model="draft.url"
          type="url"
          class="input mono"
          placeholder="https://example.com/provider.yaml"
          spellcheck="false"
          autocomplete="off"
          data-testid="vpp-url"
          @input="error = null"
        />
      </label>
      <details class="vp-more" :open="moreOpen" data-testid="vpp-more" @toggle="moreOpen = ($event.target as HTMLDetailsElement).open">
        <summary class="vp-more-summary small">
          <Icon name="chevron-right" :size="14" class="vp-more-chevron" />
          {{ tr('高级选项') }}
        </summary>
        <div class="vp-more-body">
          <label class="field">
            <span class="small muted">{{ tr('更新间隔（秒）') }}</span>
            <input
              v-model.number="draft.interval"
              type="number"
              min="60"
              step="60"
              class="input mono"
              data-testid="vpp-interval"
            />
          </label>
          <div class="vp-toggle-row">
            <span class="small">{{ tr('启用健康检查') }}</span>
            <Toggle
              v-model="draft.health_check_enable"
              :label="tr('启用健康检查')"
              data-testid="vpp-hc-enable"
            />
          </div>
          <div v-if="draft.health_check_enable" class="vp-form-grid">
            <label class="field">
              <span class="small muted">{{ tr('健康检查 URL') }}</span>
              <input
                v-model="draft.health_check_url"
                type="url"
                class="input mono"
                placeholder="https://www.gstatic.com/generate_204"
                spellcheck="false"
                data-testid="vpp-hc-url"
                @input="error = null"
              />
            </label>
            <label class="field">
              <span class="small muted">{{ tr('检查间隔（秒）') }}</span>
              <input
                v-model.number="draft.health_check_interval"
                type="number"
                min="30"
                step="30"
                class="input mono"
                data-testid="vpp-hc-interval"
              />
            </label>
          </div>
          <div class="vp-form-grid">
            <label class="field">
              <span class="small muted">{{ tr('包含过滤词（正则，可选）') }}</span>
              <input
                v-model="draft.filter"
                type="text"
                class="input mono"
                placeholder="HK|SG|JP"
                spellcheck="false"
                data-testid="vpp-filter"
              />
            </label>
            <label class="field">
              <span class="small muted">{{ tr('排除过滤词（正则，可选）') }}</span>
              <input
                v-model="draft.exclude_filter"
                type="text"
                class="input mono"
                placeholder="剩余流量|到期"
                spellcheck="false"
                data-testid="vpp-exclude-filter"
              />
            </label>
          </div>
          <div class="vp-form-grid">
            <label class="field">
              <span class="small muted">{{ tr('节点名前缀（可选）') }}</span>
              <input
                v-model="draft.override_prefix"
                type="text"
                class="input"
                :placeholder="tr('例如：[备用] ')"
                data-testid="vpp-prefix"
              />
            </label>
            <label class="field">
              <span class="small muted">{{ tr('备注（可选）') }}</span>
              <input
                v-model="draft.note"
                type="text"
                class="input"
                :placeholder="tr('用途说明')"
                data-testid="vpp-note"
              />
            </label>
          </div>
          <div v-if="groups.length" class="field">
            <span class="small muted">{{ tr('注入到策略组（留空则注入默认手动策略组）') }}</span>
            <div class="vp-group-chips">
              <button
                v-for="group in groups"
                :key="group.name"
                type="button"
                class="chip-btn"
                :class="{ active: draft.target_groups.includes(group.name) }"
                :aria-pressed="draft.target_groups.includes(group.name)"
                @click="toggleGroup(group.name)"
              >
                {{ group.name }}
              </button>
        </div>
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
        data-testid="vpp-remove"
        @click="emit('remove', item)"
      >{{ tr('删除') }}</button>
      <button type="button" class="btn ghost" :disabled="saving" @click="close">{{ tr('取消') }}</button>
      <button
        type="button"
        class="btn primary"
        :disabled="saving"
        :aria-busy="saving || undefined"
        data-testid="vpp-save"
        @click="save"
      >
        <span v-if="saving" class="spinner xs" aria-hidden="true" />
        {{ tr('保存') }}
      </button>
    </template>
  </Modal>
  <UnsavedDialog
    :open="guard.asking.value"
    :message="tr('代理集还没有保存，放弃后无法恢复。')"
    discard-test-id="discard-vpp"
    @keep="guard.keep"
    @discard="guard.discard"
  />
</template>
