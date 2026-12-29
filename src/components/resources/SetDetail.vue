<script setup lang="ts">
import { computed, defineAsyncComponent, inject, nextTick, onBeforeUnmount, reactive, ref, shallowRef, watch } from 'vue'
import { delayText, delayTone, protocolLabel, protocolSearchTerms } from '../../lib/format'
import { tr } from '../../lib/i18n'
import { isInlineSet, useResources, type SetAction } from '../../lib/resources'
import { matchesTokens, splitQueryTokens } from '../../lib/search'
import { useStore } from '../../lib/store'
import type { ProviderDetail, ProviderRow } from '../../lib/types'
import { nodeNameTails, splitNodeName } from '../../lib/ui/nodeName'
import { useVirtualList } from '../../lib/ui/virtual'
import { useWindowedRows } from '../../lib/ui/windowedRows'
import EmptyState from '../EmptyState.vue'
import HighlightText from '../HighlightText.vue'
import Icon from '../Icon.vue'
import Modal from '../Modal.vue'
import NodeNameParts from '../NodeNameParts.vue'
import SubscriptionUsage from '../SubscriptionUsage.vue'
import { ruleFormat } from './text'

const NodeShareModal = defineAsyncComponent(() => import('../NodeShareModal.vue'))

/** Nodes of a proxy set or rules of a rule set, with its source and its own update and check. */
const props = defineProps<{ row: ProviderRow | null; compact?: boolean }>()
const emit = defineEmits<{ close: [] }>()
const store = useStore()
const resources = useResources(store)
const snap = computed(() => store.snapshot.value)
const { rowBusy, isPending, progressOf: stateOf } = resources
const connectionBack = inject<(() => void) | null>('connectionBack', null)
const ruleBack = inject<(() => void) | null>('ruleBack', null)
let disposed = false
let detailVersion = 0

async function returnToConnection() {
  emit('close')
  await nextTick()
  if (connectionBack) connectionBack()
  else store.go('connections')
}

async function returnToRule() {
  emit('close')
  await nextTick()
  if (ruleBack) ruleBack()
  else store.go('rules')
}

async function runDetailAction(action: SetAction) {
  const row = detail.value?.row
  if (!row) return
  const version = detailVersion
  const ok = await resources.runOne(row, action)
  if (!ok || disposed || detailVersion !== version) return
  await openDetail(resources.rows.value.find((item) => item.kind === row.kind && item.name === row.name) ?? row, true)
}

// ── Single-node delay test & node detail inside proxy provider detail ──
const inspectNodeName = ref<string | null>(null)
const testingDetailProxy = reactive<Record<string, boolean>>({})
const detailProxyDelays = reactive<Record<string, { delay_ms: number | null; alive: boolean | null }>>({})

function resolvedDetailProxyDelay(proxy: { name: string; delay_ms: number | null; alive: boolean | null }) {
  return detailProxyDelays[proxy.name] ?? { delay_ms: proxy.delay_ms, alive: proxy.alive }
}

async function testDetailProxy(nodeName: string) {
  if (!snap.value.kernel_running || testingDetailProxy[nodeName] || store.testing.value) return
  testingDetailProxy[nodeName] = true
  const openedRow = detail.value?.row ?? null
  try {
    const result = await store.testNode(nodeName)
    if (disposed) return
    let matched: { delay_ms: number | null; alive: boolean | null } | null = null
    if (result) {
      for (const group of result.node_catalog) {
        const found = group.nodes.find((n) => n.name === nodeName)
        if (found) {
          matched = {
            delay_ms: found.delay_ms,
            alive: found.failed ? false : found.delay_ms != null ? true : null,
          }
          break
        }
      }
    }
    if (matched) {
      detailProxyDelays[nodeName] = matched
    } else if (openedRow && detail.value?.row === openedRow) {
      try {
        const refreshed = await store.backend.providerDetail(openedRow.kind, openedRow.name)
        if (!disposed && detail.value?.row === openedRow) {
          const found = refreshed.proxies.find((p) => p.name === nodeName)
          if (found) {
            detailProxyDelays[nodeName] = { delay_ms: found.delay_ms, alive: found.alive }
          }
          detail.value = { row: openedRow, data: refreshed, error: null }
        }
      } catch {
        // Keep current detail modal state if refresh fails transiently.
      }
    }
  } finally {
    delete testingDetailProxy[nodeName]
  }
}

// ── Provider detail sheet ──
const detail = shallowRef<{ row: ProviderRow; data: ProviderDetail | null; error: string | null } | null>(null)
const detailQuery = ref('')
const detailSearchLabel = computed(() => detail.value?.row.kind === 'proxy' ? tr('搜索节点、协议或 UDP') : tr('搜索规则'))
const detailNeedle = computed(() => detailQuery.value.trim().toLowerCase())
const detailTokens = computed(() => splitQueryTokens(detailQuery.value))
const detailProxies = computed(() => {
  const rows = detail.value?.data?.proxies ?? []
  if (!detailTokens.value.length) return rows
  return rows.filter((row) =>
    matchesTokens(`${row.name} ${protocolSearchTerms(row.node_type).join(' ')} ${row.tags.join(' ')}`, detailTokens.value),
  )
})
const detailNameTail = computed(() => nodeNameTails(detail.value?.data?.proxies.map((proxy) => proxy.name) ?? []))
const proxyList = ref<HTMLElement | null>(null)
const { rows: proxyRows, before: proxyBefore, after: proxyAfter, enabled: windowProxies, onTab: tabProxy } = useWindowedRows(
  detailProxies, proxyList, { height: 60, parent: '.modal-body' },
)

/** Large rule-set details are virtualized so thousands of entries stay smooth without manual paging. */
const DETAIL_RULE_ROW = 36
const detailRulesScroller = ref<HTMLElement | null>(null)
/** The backend previews the first rows of a large set; searching it must ask for all of them. */
const detailPartial = computed(() => {
  const data = detail.value?.data
  return !!data && data.kind === 'rule' && data.total > data.rules.length
})
const detailSearch = shallowRef<{ query: string; data: ProviderDetail | null; error: string | null; pending: boolean } | null>(null)
let searchTimer: ReturnType<typeof setTimeout> | null = null
let searchVersion = 0
watch([detailNeedle, detailPartial], ([needle, partial]) => {
  if (searchTimer) clearTimeout(searchTimer)
  searchTimer = null
  const version = ++searchVersion
  if (!needle || !partial || !detail.value) {
    detailSearch.value = null
    return
  }
  const row = detail.value.row
  // Earlier matches stay visible until the new ones arrive.
  detailSearch.value = { query: needle, data: detailSearch.value?.data ?? null, error: null, pending: true }
  searchTimer = setTimeout(async () => {
    searchTimer = null
    try {
      const data = await store.backend.providerDetail(row.kind, row.name, needle)
      if (!disposed && version === searchVersion) detailSearch.value = { query: needle, data, error: null, pending: false }
    } catch (err) {
      if (!disposed && version === searchVersion) detailSearch.value = { query: needle, data: null, error: err instanceof Error ? err.message : String(err), pending: false }
    }
  }, 250)
})
/** Still waiting for the full-set search of the current text. */
const detailSearching = computed(() => !!detailSearch.value?.pending)
const detailRules = computed(() => {
  const needle = detailNeedle.value
  if (needle && detailPartial.value) return detailSearch.value?.data?.rules ?? []
  const rows = detail.value?.data?.rules ?? []
  return detailTokens.value.length ? rows.filter((rule) => matchesTokens(rule, detailTokens.value)) : rows
})
const detailRulesVirtual = useVirtualList(
  computed(() => detailRules.value.length),
  DETAIL_RULE_ROW,
  10,
  detailRulesScroller,
)
const visibleDetailRules = computed(() =>
  detailRules.value.slice(detailRulesVirtual.window.value.start, detailRulesVirtual.window.value.end),
)
watch(detailRulesScroller, (el) => detailRulesVirtual.measure(el))
watch(detailNeedle, () => {
  detailRulesVirtual.reset(detailRulesScroller.value)
})
/** Matches across the whole set, which can exceed the rows sent back. */
const detailRuleCount = computed(() =>
  detailNeedle.value && detailPartial.value ? detailSearch.value?.data?.total ?? 0 : detailRules.value.length,
)
const detailNotice = computed(() =>
  detailNeedle.value && detailPartial.value ? detailSearch.value?.error ?? detailSearch.value?.data?.notice ?? null : detail.value?.data?.notice ?? null,
)

async function openDetail(row: ProviderRow, keepSearch = false) {
  const version = ++detailVersion
  if (!keepSearch) detailQuery.value = ''
  detailRulesVirtual.reset(detailRulesScroller.value)
  detail.value = { row, data: null, error: null }
  try {
    const data = await store.backend.providerDetail(row.kind, row.name)
    if (!disposed && version === detailVersion && detail.value?.row === row) {
      if (row.kind === 'proxy') {
        for (const proxy of data.proxies) {
          delete detailProxyDelays[proxy.name]
        }
      }
      detail.value = { row, data, error: null }
      void nextTick(() => detailRulesVirtual.measure(detailRulesScroller.value))
    }
  } catch (err) {
    if (!disposed && version === detailVersion && detail.value?.row === row) detail.value = { row, data: null, error: err instanceof Error ? err.message : String(err) }
  }
}

/** First token of a classical rule ("DOMAIN-SUFFIX,x") is its type; plain domain/IP lists have none. */
function ruleParts(rule: string): { type: string; rest: string } {
  const comma = rule.indexOf(',')
  const head = comma > 0 ? rule.slice(0, comma) : ''
  return /^[A-Z][A-Z0-9-]+$/.test(head) ? { type: head, rest: rule.slice(comma + 1) } : { type: '', rest: rule }
}

watch(
  () => props.row,
  (row) => {
    detailVersion += 1
    for (const key of Object.keys(detailProxyDelays)) delete detailProxyDelays[key]
    if (row) void openDetail(row)
    else detail.value = null
  },
  { immediate: true },
)

onBeforeUnmount(() => {
  disposed = true
  if (searchTimer) clearTimeout(searchTimer)
})
</script>

<template>
  <Modal
    :open="Boolean(detail)"
    wide
    detent="tall"
    :title="detail?.row.name ?? ''"
    :subtitle="detail ? (detail.row.kind === 'proxy'
      ? tr('代理集 · {0} 个节点', { 0: detail.data ? detail.data.total : detail.row.count })
      : tr('规则集 · {0} 条规则{1}{2}', { 0: (detail.data?.total || detail.row.count).toLocaleString(), 1: detail.row.behavior ? ` · ${detail.row.behavior}` : '', 2: ruleFormat(detail.row) ? ` · ${ruleFormat(detail.row)}` : '' })) : ''"
    @close="emit('close')"
  >
    <div v-if="detail" class="provider-detail" data-testid="provider-detail">
      <SubscriptionUsage v-if="detail.row.total || detail.row.expire" class="detail-usage" :profile="detail.row" quota-notice />
      <div v-if="detail.data?.source && detail.data.source !== 'inline'" class="detail-source-row">
        <p class="muted small mono ellipsis detail-source grow" :title="detail.data.source">{{ detail.data.source }}</p>
        <button
          type="button"
          class="icon-btn sm"
          :title="tr('复制来源地址')"
          :aria-label="tr('复制来源地址')"
          data-testid="copy-provider-source"
          @click="store.copyText(detail.data.source, tr('已复制来源地址'))"
        >
          <Icon name="copy" :size="13" />
        </button>
      </div>
      <div v-if="detail.data && (detail.data.proxies.length || detail.data.rules.length)" class="search">
        <Icon name="search" :size="16" />
        <input v-model="detailQuery" type="search" :placeholder="detailSearchLabel" :aria-label="detailSearchLabel" />
        <span v-if="detailNeedle && detailSearching" class="spinner xs" :aria-label="tr('正在搜索全部规则')" />
        <span v-else-if="detailNeedle" class="small muted mono" data-testid="provider-match-count">
          {{ (detail.row.kind === 'proxy' ? detailProxies.length : detailRuleCount).toLocaleString() }}
        </span>
        <button
          v-if="detailQuery"
          type="button"
          class="icon-btn sm"
          :aria-label="tr('清空搜索')"
          data-testid="clear-provider-search"
          @click="detailQuery = ''"
        >
          <Icon name="x" :size="14" />
        </button>
      </div>
      <p v-if="detail.error" class="field-error" role="alert">{{ tr(detail.error) }}</p>
      <div v-else-if="!detail.data" class="detail-loading muted small"><span class="spinner xs" /> {{ tr('正在读取…') }}</div>
      <template v-else>
        <p v-if="detailNotice" class="small detail-notice" :class="detailPartial && !detailSearch?.error ? 'muted' : 'field-error'" data-testid="provider-notice">{{ tr(detailNotice) }}</p>
        <ul v-if="detail.row.kind === 'proxy'" ref="proxyList" class="detail-list" :class="{ windowed: windowProxies }" @keydown.tab="tabProxy">
          <li v-if="proxyBefore" class="window-spacer" aria-hidden="true" :style="{ height: `${proxyBefore}px` }" />
          <li v-for="{ item: proxy, index } in proxyRows" :data-window-index="index" :key="proxy.name" class="detail-proxy">
            <span class="grow min0">
              <strong class="node-name" :title="proxy.name">
                <NodeNameParts :parts="splitNodeName(proxy.name, detailNameTail(proxy.name, compact ? 6 : 10), detailQuery)" />
              </strong>
              <span class="node-meta">
                <span class="node-type">{{ protocolLabel(proxy.node_type) || proxy.node_type }}</span>
                <span v-for="tag in proxy.tags" :key="tag" class="node-tag" :class="{ udp: tag === 'UDP' }">{{ tag }}</span>
              </span>
            </span>
            <span
              v-if="resolvedDetailProxyDelay(proxy).delay_ms != null || resolvedDetailProxyDelay(proxy).alive === false"
              class="delay"
              :class="delayTone(resolvedDetailProxyDelay(proxy).delay_ms, resolvedDetailProxyDelay(proxy).alive === false)"
            >{{ delayText(resolvedDetailProxyDelay(proxy).delay_ms, resolvedDetailProxyDelay(proxy).alive === false) }}</span>
            <div class="detail-proxy-actions">
              <button
                type="button"
                class="icon-btn xs detail-copy-btn"
                :disabled="!snap.kernel_running || testingDetailProxy[proxy.name] || store.testing.value"
                :aria-busy="testingDetailProxy[proxy.name] || undefined"
                :title="tr('测试节点延迟')"
                :aria-label="tr('测试 {0} 延迟', { 0: proxy.name })"
                data-testid="test-detail-proxy"
                @click="testDetailProxy(proxy.name)"
              >
                <span v-if="testingDetailProxy[proxy.name]" class="spinner xs" aria-hidden="true" />
                <Icon v-else name="zap" :size="13" />
              </button>
              <button
                type="button"
                class="icon-btn xs detail-copy-btn"
                :title="tr('查看节点详情')"
                :aria-label="tr('查看 {0} 详情', { 0: proxy.name })"
                data-testid="inspect-detail-proxy"
                @click="inspectNodeName = proxy.name"
              >
                <Icon name="info" :size="13" />
              </button>
              <button
                type="button"
                class="icon-btn xs detail-copy-btn"
                :title="tr('复制节点名')"
                :aria-label="tr('复制节点名')"
                data-testid="copy-detail-proxy"
                @click="store.copyText(proxy.name, tr('已复制节点名'))"
              >
                <Icon name="copy" :size="13" />
              </button>
            </div>
          </li>
          <li v-if="proxyAfter" class="window-spacer" aria-hidden="true" :style="{ height: `${proxyAfter}px` }" />
          <li v-if="!detailProxies.length" class="detail-empty-item">
            <EmptyState
              compact
              :variant="detailQuery ? 'no-match' : 'no-data'"
              icon="globe"
              :title="detailQuery ? tr('没有匹配的节点') : tr('这个代理集还没有节点')"
              :description="detailQuery ? tr('换一个关键词或清空搜索条件。') : tr('可以尝试更新代理集或检查配置中的来源地址。')"
            />
          </li>
        </ul>
        <template v-else-if="detail.data.rules.length">
          <div v-if="!detailRules.length" class="detail-empty-box">
            <div v-if="detailSearching" class="detail-loading muted small">
              <span class="spinner xs" aria-hidden="true" />
              <span>{{ tr('正在搜索全部 {0} 条…', { 0: detail.data.total.toLocaleString() }) }}</span>
            </div>
            <EmptyState
              v-else
              compact
              variant="no-match"
              :title="tr('没有匹配的规则')"
              :description="tr('换一个关键词或清空搜索条件。')"
            >
              <template #action>
                <button type="button" class="btn ghost sm" @click="detailQuery = ''">{{ tr('清空搜索') }}</button>
              </template>
            </EmptyState>
          </div>
          <ol
            v-else
            ref="detailRulesScroller"
            class="detail-list detail-rules detail-rules-virtual mono"
            data-testid="detail-rules-list"
            @scroll="detailRulesVirtual.onScroll"
          >
            <li
              v-if="detailRulesVirtual.offset.value"
              class="detail-virtual-spacer"
              aria-hidden="true"
              :style="{ height: `${detailRulesVirtual.offset.value}px` }"
            />
            <li
              v-for="(rule, offsetIdx) in visibleDetailRules"
              :key="detailRulesVirtual.window.value.start + offsetIdx"
              class="detail-rule-row"
              :data-rule-row="detailRulesVirtual.window.value.start + offsetIdx"
            >
              <span v-if="ruleParts(rule).type" class="rule-type">{{ ruleParts(rule).type }}</span>
              <span class="ellipsis grow" :title="rule">
                <HighlightText :text="ruleParts(rule).rest" :query="detailQuery" />
              </span>
              <button
                type="button"
                class="icon-btn xs detail-copy-btn"
                :title="tr('复制规则')"
                :aria-label="tr('复制规则')"
                data-testid="copy-detail-rule"
                @click="store.copyText(rule, tr('已复制规则'))"
              >
                <Icon name="copy" :size="13" />
              </button>
            </li>
            <li
              v-if="detailRulesVirtual.tail.value"
              class="detail-virtual-spacer"
              aria-hidden="true"
              :style="{ height: `${detailRulesVirtual.tail.value}px` }"
            />
          </ol>
          <p v-if="detailPartial && !detailNotice && !detailNeedle" class="muted small detail-preview-note" data-testid="detail-preview-cap">
            {{ tr('共 {0} 条，当前已载入前 {1} 条预览；输入关键词可搜索整份规则集', { 0: detail.data.total.toLocaleString(), 1: detailRules.length.toLocaleString() }) }}
          </p>
        </template>
        <EmptyState
          v-else
          compact
          variant="no-data"
          icon="route"
          :title="tr('这个规则集还没有规则')"
          :description="tr('可以尝试更新规则集，或检查配置中的来源地址。')"
          data-testid="detail-rules-empty"
        />
      </template>
    </div>
    <template
      v-if="detail && (detail.row.kind === 'proxy' || !isInlineSet(detail.row) || store.connectionReturn.value?.targetPage === 'resources' || store.ruleReturn.value?.targetPage === 'resources')"
      #footer
    >
      <button
        v-if="store.connectionReturn.value?.targetPage === 'resources'"
        type="button"
        class="btn ghost"
        data-testid="provider-return-connection"
        @click="returnToConnection"
      >
        <Icon name="chevron-left" :size="15" />{{ tr('返回连接') }} </button>
      <button
        v-else-if="store.ruleReturn.value && store.ruleReturn.value.targetPage === 'resources'"
        type="button"
        class="btn ghost"
        data-testid="provider-return-rule"
        @click="returnToRule"
      >
        <Icon name="chevron-left" :size="15" />{{ tr('返回规则') }} </button>
      <template v-if="detail && detail.row.kind === 'proxy'">
        <button
          v-if="!isInlineSet(detail.row)"
          type="button"
          class="btn ghost"
          :disabled="!snap.kernel_running || rowBusy(detail.row)"
          :aria-busy="(isPending(detail.row) && stateOf(detail.row)?.action === 'update') || undefined"
          :aria-label="isPending(detail.row) && stateOf(detail.row)?.action === 'update' ? tr('更新中') : tr('更新代理集')"
          data-testid="detail-update-proxy"
          @click="runDetailAction('update')"
        >
          <span v-if="isPending(detail.row) && stateOf(detail.row)?.action === 'update'" class="spinner sm" aria-hidden="true" />
          <Icon v-else name="refresh" :size="15" />{{ isPending(detail.row) && stateOf(detail.row)?.action === 'update' ? tr('更新中') : compact ? tr('更新') : tr('更新代理集') }}
        </button>
        <button
          type="button"
          class="btn primary"
          :disabled="!snap.kernel_running || rowBusy(detail.row)"
          :aria-busy="(isPending(detail.row) && stateOf(detail.row)?.action === 'healthcheck') || undefined"
          @click="runDetailAction('healthcheck')"
        >
          <span v-if="isPending(detail.row) && stateOf(detail.row)?.action === 'healthcheck'" class="spinner sm" aria-hidden="true" />
          <Icon v-else name="zap" :size="15" />{{ isPending(detail.row) && stateOf(detail.row)?.action === 'healthcheck' ? tr('检查中') : tr('健康检查') }}
        </button>
      </template>
      <button
        v-else-if="detail && !isInlineSet(detail.row)"
        type="button"
        class="btn primary"
        :disabled="!snap.kernel_running || rowBusy(detail.row)"
        :aria-busy="isPending(detail.row) || undefined"
        @click="runDetailAction('update')"
      >
        <span v-if="isPending(detail.row)" class="spinner sm" aria-hidden="true" />
        <Icon v-else name="refresh" :size="15" />{{ isPending(detail.row) ? tr('更新中') : tr('更新规则集') }}
      </button>
    </template>
  </Modal>

    <NodeShareModal
      v-if="inspectNodeName"
      open
      :node-name="inspectNodeName"
      @close="inspectNodeName = null"
    />
</template>

<style scoped>
.detail-proxy-actions {
  display: inline-flex;
  align-items: center;
  gap: 2px;
  flex: none;
}

.detail-rules-virtual {
  flex: 1 1 0;
  min-height: 112px;
  overflow-y: auto;
}

.detail-rule-row {
  height: 36px;
  min-height: 36px;
  box-sizing: border-box;
}

.detail-virtual-spacer {
  padding: 0 !important;
  min-height: 0 !important;
  border-top: 0 !important;
  pointer-events: none;
}

.detail-empty-item {
  border-top: 0 !important;
  padding: 0 !important;
  display: block !important;
}

.detail-preview-note {
  margin: 6px 0 0;
  text-align: center;
}
</style>
