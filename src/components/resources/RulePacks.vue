<script setup lang="ts">
import { onBeforeUnmount, reactive, ref, shallowRef, watch } from 'vue'
import { tr } from '../../lib/i18n'
import { useResources } from '../../lib/resources'
import { useStore } from '../../lib/store'
import type { CuratedRulePack } from '../../lib/types'
import Modal from '../Modal.vue'
import SelectField from '../SelectField.vue'
import { policyOptions, primaryGroup } from './text'

/** Ready-made rule sets for common services, turned on with one policy each. */
const props = defineProps<{ open: boolean; compact?: boolean }>()
const emit = defineEmits<{ close: [] }>()
const store = useStore()
const resources = useResources(store)

const packs = shallowRef<CuratedRulePack[]>([])
const loading = ref(false)
const error = ref<string | null>(null)
/** Policies picked here and not applied yet. */
const chosen = reactive<Record<string, string>>({})
const busy = reactive<Record<string, boolean>>({})
let disposed = false
onBeforeUnmount(() => {
  disposed = true
})

/** Policy of an installed pack, or null. */
const installedPolicy = (id: string) =>
  store.snapshot.value.visual_providers.rule_providers.find((item) => item.pack_id === id)?.policy ?? null

function policyOf(pack: CuratedRulePack): string {
  if (chosen[pack.id]) return chosen[pack.id]!
  const main = primaryGroup(store)
  return installedPolicy(pack.id) ?? ((pack.default_policy === 'PROXY' && main) || pack.default_policy || main || 'DIRECT')
}

watch(
  () => props.open,
  async (open) => {
    if (!open) return
    for (const id of Object.keys(chosen)) delete chosen[id]
    error.value = null
    if (packs.value.length || loading.value) return
    loading.value = true
    try {
      packs.value = await store.curatedRulePacks()
    } catch (reason) {
      error.value = reason instanceof Error ? reason.message : String(reason)
    } finally {
      loading.value = false
    }
  },
  { immediate: true },
)

async function apply(pack: CuratedRulePack, enabled: boolean) {
  if (busy[pack.id]) return
  busy[pack.id] = true
  const saved = await resources.applyPack(pack.id, policyOf(pack).trim() || 'DIRECT', enabled)
  if (disposed) return
  delete busy[pack.id]
  if (saved) delete chosen[pack.id]
}
</script>

<template>
  <Modal
    :open="open"
    wide
    detent="tall"
    :title="tr('精选规则包')"
    @close="emit('close')"
  >
    <div class="vp-modal-body" data-testid="curated-packs-modal">
      <div v-if="loading" class="detail-loading muted small">
        <span class="spinner xs" aria-hidden="true" /> {{ tr('正在载入精选规则包…') }}
      </div>
      <p v-else-if="error" class="field-error small" role="alert">{{ error }}</p>
      <ul v-else class="vp-pack-list">
        <li
          v-for="pack in packs"
          :key="pack.id"
          class="vp-pack-row"
          :data-testid="`curated-pack-row-${pack.id}`"
        >
          <div class="vp-pack-info grow min0">
            <div class="vp-title-line">
              <strong>{{ tr(pack.name) }}</strong>
              <span v-if="installedPolicy(pack.id) !== null" class="vp-installed-tag small">{{ tr('已启用') }}</span>
              <span class="muted small">{{ tr('{0} 个规则集', { 0: pack.providers.length }) }}</span>
            </div>
            <p class="small muted vp-pack-desc">{{ tr(pack.description) }}</p>
            <p class="small muted vp-pack-source">
              <span class="mono">{{ pack.upstream_repo }}</span>
              <span>·</span>
              <span>{{ tr(pack.update_strategy) }}</span>
            </p>
          </div>
          <div class="vp-pack-controls">
            <SelectField
              :model-value="policyOf(pack)"
              :options="policyOptions(store, policyOf(pack))"
              :sheet="compact"
              size="sm"
              :label="tr('{0} 路由策略', { 0: tr(pack.name) })"
              class="vp-pack-policy"
              :data-testid="`curated-pack-policy-${pack.id}`"
              @update:model-value="(val) => (chosen[pack.id] = String(val))"
            />
            <button
              v-if="installedPolicy(pack.id) === null || installedPolicy(pack.id) !== policyOf(pack)"
              type="button"
              class="btn sm"
              :disabled="Boolean(busy[pack.id])"
              :aria-busy="busy[pack.id] || undefined"
              :data-testid="`apply-curated-pack-${pack.id}`"
              @click="apply(pack, true)"
            >
              <span v-if="busy[pack.id]" class="spinner xs" aria-hidden="true" />
              {{ installedPolicy(pack.id) !== null ? tr('更新策略') : tr('启用') }}
            </button>
            <button
              v-if="installedPolicy(pack.id) !== null"
              type="button"
              class="btn ghost sm danger-text"
              :disabled="Boolean(busy[pack.id])"
              :data-testid="`remove-curated-pack-${pack.id}`"
              @click="apply(pack, false)"
            >
              {{ tr('移除') }}
            </button>
          </div>
        </li>
      </ul>
    </div>
  </Modal>
</template>
