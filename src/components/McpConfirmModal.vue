<script setup lang="ts">
import { computed, onBeforeUnmount, ref, watch } from 'vue'
import { tr } from '../lib/i18n'
import { useStore } from '../lib/store'
import Icon from './Icon.vue'
import Modal from './Modal.vue'

const store = useStore()
const pending = computed(() => store.mcpPendingConfirms.value)
const current = computed(() => pending.value[0] ?? null)
const nowMs = ref(Date.now())
const busy = ref(false)
let timer: ReturnType<typeof setInterval> | null = null

function startTimer() {
  stopTimer()
  nowMs.value = Date.now()
  timer = setInterval(() => {
    nowMs.value = Date.now()
    const item = current.value
    if (item && nowMs.value >= item.expiresAtMs) {
      store.mcpPendingConfirms.value = store.mcpPendingConfirms.value.filter(
        (entry) => entry.requestId !== item.requestId,
      )
    }
  }, 500)
}

function stopTimer() {
  if (timer !== null) {
    clearInterval(timer)
    timer = null
  }
}

watch(
  () => current.value?.requestId ?? null,
  (id) => {
    if (id) startTimer()
    else stopTimer()
  },
  { immediate: true },
)

onBeforeUnmount(stopTimer)

const remainingSecs = computed(() => {
  if (!current.value) return 0
  return Math.max(0, Math.ceil((current.value.expiresAtMs - nowMs.value) / 1000))
})

const formattedArgs = computed(() => {
  if (!current.value) return ''
  try {
    return JSON.stringify(current.value.redactedArgs ?? {}, null, 2)
  } catch {
    return String(current.value.redactedArgs ?? '')
  }
})

const transportLabel = computed(() => {
  if (!current.value) return ''
  const raw = current.value.transport.toLowerCase()
  if (raw === 'http' || raw === 'streamable_http') return tr('本地 HTTP')
  return tr('CLI stdio')
})

async function decide(approved: boolean) {
  const item = current.value
  if (!item || busy.value) return
  busy.value = true
  try {
    await store.respondMcpConfirmation(item.requestId, approved)
  } finally {
    busy.value = false
  }
}
</script>

<template>
  <Modal
    v-if="current"
    :open="Boolean(current)"
    :title="tr('MCP 高危操作确认')"
    :subtitle="pending.length > 1 ? tr('待确认队列：剩余 {0} 项', { 0: pending.length }) : tr('超时将自动拒绝，请核对调用方与影响范围')"
    :close-on-backdrop="false"
    detent="auto"
    data-testid="mcp-confirm-modal"
    @close="decide(false)"
  >
    <div class="mcp-confirm">
      <div class="mcp-confirm-banner" role="alert">
        <Icon name="shield" :size="18" class="mcp-confirm-icon" />
        <div class="min0">
          <div class="mcp-confirm-action">{{ current.actionSummary || current.tool }}</div>
          <p v-if="current.impactSummary" class="mcp-confirm-impact">{{ current.impactSummary }}</p>
        </div>
      </div>

      <dl class="mcp-confirm-meta">
        <div>
          <dt>{{ tr('调用方') }}</dt>
          <dd class="mono">{{ current.clientName }} ({{ transportLabel }})</dd>
        </div>
        <div>
          <dt>{{ tr('工具名称') }}</dt>
          <dd class="mono">{{ current.tool }}</dd>
        </div>
        <div>
          <dt>{{ tr('剩余确认时间') }}</dt>
          <dd class="mono" :class="{ urgent: remainingSecs <= 10 }">
            {{ tr('{0} 秒后自动拒绝', { 0: remainingSecs }) }}
          </dd>
        </div>
      </dl>

      <div class="mcp-confirm-args">
        <div class="mcp-confirm-args-label">{{ tr('调用参数（已脱敏）') }}</div>
        <pre class="mcp-confirm-pre mono">{{ formattedArgs }}</pre>
      </div>
    </div>

    <template #footer>
      <button
        type="button"
        class="btn"
        :disabled="busy"
        data-testid="mcp-confirm-deny"
        @click="decide(false)"
      >
        {{ tr('拒绝') }}
      </button>
      <button
        type="button"
        class="btn primary"
        :disabled="busy || remainingSecs <= 0"
        data-testid="mcp-confirm-approve"
        @click="decide(true)"
      >
        {{ tr('批准执行') }}
      </button>
    </template>
  </Modal>
</template>

<style scoped>
.mcp-confirm {
  display: flex;
  flex-direction: column;
  gap: 14px;
  min-width: 0;
}

.mcp-confirm-banner {
  display: flex;
  align-items: flex-start;
  gap: 10px;
  padding: 12px;
  border-radius: 10px;
  background: var(--fair-soft);
  color: var(--text);
}

.mcp-confirm-icon {
  flex: none;
  margin-top: 2px;
  color: var(--fair-ink);
}

.mcp-confirm-action {
  font-weight: 600;
  font-size: 14px;
  line-height: 1.4;
  word-break: break-word;
}

.mcp-confirm-impact {
  margin: 4px 0 0;
  font-size: 12.5px;
  color: var(--text-2);
  line-height: 1.45;
  word-break: break-word;
}

.mcp-confirm-meta {
  display: grid;
  grid-template-columns: repeat(auto-fit, minmax(160px, 1fr));
  gap: 10px 14px;
  margin: 0;
}

.mcp-confirm-meta dt {
  font-size: 11.5px;
  color: var(--text-3);
  margin-bottom: 2px;
}

.mcp-confirm-meta dd {
  margin: 0;
  font-size: 13px;
  color: var(--text);
  word-break: break-all;
}

.mcp-confirm-meta dd.urgent {
  color: var(--poor-ink);
  font-weight: 600;
}

.mcp-confirm-args-label {
  font-size: 12px;
  color: var(--text-2);
  margin-bottom: 6px;
}

.mcp-confirm-pre {
  margin: 0;
  padding: 10px 12px;
  max-height: 180px;
  overflow: auto;
  border-radius: 8px;
  background: var(--surface-2);
  font-size: 12px;
  line-height: 1.45;
  white-space: pre-wrap;
  word-break: break-word;
}
</style>
