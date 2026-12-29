<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, ref, watch } from 'vue'
import { splitNodeName } from '../lib/ui/nodeName'
import { withoutFlag } from '../lib/ui/visuals'
import { tr } from '../lib/i18n'
import Icon from './Icon.vue'
import FlagText from './FlagText.vue'
import NodeNameParts from './NodeNameParts.vue'

/**
 * Exit-first proxy chain display:
 * - Prioritizes the final exit server name (`flex: 1 1 auto; min-width: 0`) so it
 *   never collapses to 1–3 chars behind policy groups or relay hops.
 * - On narrow viewports (`< 300px` container), folds policy groups and relay text
 *   cleanly behind a compact `链式` marker (or `+N` count), both plain text, while wide desktop slots
 *   show `relay → exit` with relay truncating first.
 * - Tap-to-expand `[data-testid="chain-detail"]` renders as a viewport-clamped
 *   floating popover with horizontal non-wrapping step role badges (`策略组`/`中转`/`出口`),
 *   so it never stretches or distorts parent card rows.
 */
const props = defineProps<{
  hops: readonly string[]
  /** Known policy group names so real transit servers are distinguished from groups. */
  groups?: ReadonlySet<string>
  variant?: 'inline' | 'steps'
  /** In a narrow slot, fold policy groups and relay text cleanly to preserve exit legibility. */
  fold?: boolean
  /** Allow tapping anywhere on a multi-hop inline chain to toggle full path details. */
  expandable?: boolean
  /** Only where the traffic leaves: no policy group and no hop count. A transit server is still named. */
  exitOnly?: boolean
  /** The host draws the exit's flag beside the path, so the name leaves its emoji out. */
  marked?: boolean
}>()

const BUILTIN_POLICIES = new Set(['direct', 'reject', 'reject-drop', 'pass', 'pass-rule', 'compatible'])

function isGroupHop(hop: string): boolean {
  if (!props.groups || props.groups.size === 0) return true
  return props.groups.has(hop) || hop === 'GLOBAL'
}

function isRelayServer(hop: string, index: number): boolean {
  if (index >= props.hops.length - 1) return false
  if (!props.groups || props.groups.size === 0) return false
  if (isGroupHop(hop)) return false
  return !BUILTIN_POLICIES.has(hop.toLowerCase())
}

const exit = computed(() => props.hops[props.hops.length - 1] ?? '')
const exitParts = computed(() => splitNodeName((props.marked ? withoutFlag(exit.value) : exit.value) || '—'))
const relayServers = computed(() =>
  props.hops.filter((hop, index) => isRelayServer(hop, index)),
)
const lastRelay = computed(() => relayServers.value[relayServers.value.length - 1] ?? '')
const hasRelay = computed(() => Boolean(lastRelay.value))

/** Normal chain: `via` is hops[0]; Chained proxy: `via` is only a leading policy group, if any. */
const via = computed(() => {
  if (props.exitOnly || props.hops.length <= 1) return ''
  if (hasRelay.value) {
    return isGroupHop(props.hops[0]!) ? props.hops[0]! : ''
  }
  return props.hops[0]!
})

const hidden = computed(() => {
  if (props.exitOnly) return 0
  if (hasRelay.value) {
    return Math.max(0, props.hops.length - (via.value ? 3 : 2))
  }
  return Math.max(0, props.hops.length - 2)
})

const full = computed(() => props.hops.join(' → '))

const canExpand = computed(
  () =>
    props.variant !== 'steps' &&
    props.hops.length > 1 &&
    (!props.exitOnly || hasRelay.value) &&
    (Boolean(props.expandable) || hasRelay.value || hidden.value > 0 || Boolean(props.fold)),
)
const interactive = computed(() => props.expandable && canExpand.value)

const rootEl = ref<HTMLElement | null>(null)
const detailEl = ref<HTMLElement | null>(null)
const expanded = ref(false)
const popoverStyle = ref<Record<string, string>>({})

function updatePopoverPosition() {
  if (typeof window === 'undefined' || !rootEl.value) {
    popoverStyle.value = {}
    return
  }
  const rect = rootEl.value.getBoundingClientRect()
  const vw = window.innerWidth || 390
  const vh = window.innerHeight || 844
  const margin = 16
  const maxW = Math.min(340, Math.max(220, vw - margin * 2))
  const measuredW = detailEl.value?.offsetWidth || Math.min(280, maxW)
  const measuredH = detailEl.value?.offsetHeight || 120

  // Graceful fallback in jsdom/happy-dom where layout rects are zeroed.
  if (rect.width === 0 && rect.height === 0) {
    popoverStyle.value = { left: `${margin}px`, top: `${margin}px` }
    return
  }

  let left = rect.left
  if (left + measuredW > vw - margin) {
    left = vw - margin - measuredW
  }
  left = Math.max(margin, left)

  const gap = 6
  const spaceBelow = vh - rect.bottom - margin
  const placeAbove = spaceBelow < measuredH + gap && rect.top > measuredH + margin
  const top = placeAbove
    ? Math.max(margin, rect.top - measuredH - gap)
    : Math.min(vh - margin - measuredH, rect.bottom + gap)

  popoverStyle.value = {
    left: `${Math.round(left)}px`,
    top: `${Math.round(Math.max(margin, top))}px`,
  }
}

function closeExpanded() {
  expanded.value = false
}

function toggleExpanded(event: Event) {
  if (!canExpand.value) return
  event.stopPropagation()
  event.preventDefault()
  expanded.value = !expanded.value
}

function onChainClick(event: Event) {
  if (interactive.value) toggleExpanded(event)
}

function onOutsidePointerDown(event: Event) {
  const target = event.target as Node | null
  if (
    (rootEl.value && target && rootEl.value.contains(target)) ||
    (detailEl.value && target && detailEl.value.contains(target))
  ) {
    return
  }
  closeExpanded()
}

function onEscapeKeydown(event: KeyboardEvent) {
  if (event.key === 'Escape') closeExpanded()
}

function onViewportChange() {
  closeExpanded()
}

function detachListeners() {
  if (typeof document !== 'undefined') {
    document.removeEventListener('pointerdown', onOutsidePointerDown, true)
    document.removeEventListener('keydown', onEscapeKeydown)
    document.removeEventListener('scroll', onViewportChange, true)
  }
  if (typeof window !== 'undefined') {
    window.removeEventListener('resize', onViewportChange)
  }
}

watch(expanded, (open) => {
  if (typeof document === 'undefined') return
  if (open) {
    updatePopoverPosition()
    void nextTick(updatePopoverPosition)
    document.addEventListener('pointerdown', onOutsidePointerDown, true)
    document.addEventListener('keydown', onEscapeKeydown)
    document.addEventListener('scroll', onViewportChange, true)
    window.addEventListener('resize', onViewportChange)
  } else {
    detachListeners()
  }
})

watch(() => full.value, () => {
  if (expanded.value) expanded.value = false
})

onBeforeUnmount(() => {
  detachListeners()
})

function stepRole(hop: string, index: number): { kind: 'exit' | 'relay' | 'group' | ''; label: string } {
  if (index === props.hops.length - 1) {
    return { kind: 'exit', label: props.hops.length > 1 ? tr('出口') : '' }
  }
  if (isRelayServer(hop, index)) {
    return { kind: 'relay', label: tr('中转') }
  }
  if (props.groups && props.groups.size > 0 && isGroupHop(hop)) {
    return { kind: 'group', label: tr('策略组') }
  }
  return { kind: '', label: '' }
}
</script>

<template>
  <ol v-if="variant === 'steps'" class="chain-steps" data-testid="chain-steps">
    <li
      v-for="(hop, index) in hops"
      :key="`${index}:${hop}`"
      :class="stepRole(hop, index).kind"
    >
      <span class="chain-step-name"><FlagText :text="hop" /></span>
      <span
        v-if="stepRole(hop, index).label"
        class="chain-step-role"
      >{{ stepRole(hop, index).label }}</span>
    </li>
  </ol>
  <span ref="rootEl" v-else :class="[fold ? 'chain-box' : 'chain-wrap', { 'chain-expanded': expanded }]">
    <span
      class="chain"
      :class="{ 'is-chained': hasRelay, 'chain-expandable': interactive }"
      :title="full || undefined"
      :role="interactive ? 'button' : undefined"
      :tabindex="interactive ? 0 : undefined"
      :aria-label="interactive ? full : undefined"
      :aria-expanded="canExpand ? expanded : undefined"
      data-testid="chain-path"
      @click="onChainClick"
      @keydown.enter="onChainClick"
      @keydown.space="onChainClick"
    >
      <template v-if="via">
        <span class="chain-via"><FlagText :text="via" /></span>
        <span
          v-if="hidden"
          class="chain-more mono chain-trigger"
          :aria-label="tr('经过另外 {0} 跳', { 0: hidden })"
          :title="tr('点击查看完整链路')"
          data-testid="chain-expand-trigger"
          @click="toggleExpanded"
        >+{{ hidden }}</span>
        <span
          v-if="fold && !hasRelay && (!expandable || hops.length > 2)"
          class="chain-count mono chain-trigger"
          :title="tr('点击查看完整链路')"
          data-testid="chain-expand-trigger"
          @click="toggleExpanded"
        >+{{ hops.length - 1 }}</span>
        <Icon name="chevron-right" :size="12" class="chain-sep" :class="{ 'chain-via-sep': hasRelay }" />
      </template>
      <template v-else-if="hasRelay && hidden">
        <span
          class="chain-more mono chain-trigger"
          :aria-label="tr('经过另外 {0} 跳', { 0: hidden })"
          :title="tr('点击查看完整链路')"
          data-testid="chain-expand-trigger"
          @click="toggleExpanded"
        >+{{ hidden }}</span>
      </template>
      <template v-if="hasRelay">
        <span
          class="chain-relay-badge chain-trigger"
          :title="tr('点击查看完整链路')"
          data-testid="chain-relay-badge"
          @click="toggleExpanded"
        ><Icon name="link" :size="10" :stroke="2" class="chain-relay-glyph" />{{ tr('链式') }}</span>
        <span class="chain-relay" data-testid="chain-relay"><FlagText :text="lastRelay" /></span>
        <span class="chain-relay-arrow" aria-hidden="true">→</span>
      </template>
      <span class="chain-exit"><NodeNameParts :parts="exitParts" /></span>
    </span>
    <Teleport to="body">
      <div
        v-if="expanded"
        ref="detailEl"
        class="chain-detail"
        :style="popoverStyle"
        role="status"
        :aria-label="full"
        data-testid="chain-detail"
        @click="toggleExpanded"
      >
        <div
          v-for="(hop, index) in hops"
          :key="`d:${index}:${hop}`"
          class="chain-detail-row"
          :class="stepRole(hop, index).kind"
        >
          <span class="chain-detail-dot" aria-hidden="true" />
          <span class="chain-detail-name"><FlagText :text="hop" /></span>
          <span v-if="stepRole(hop, index).label" class="chain-detail-role chain-step-role">{{ stepRole(hop, index).label }}</span>
        </div>
      </div>
    </Teleport>
  </span>
</template>

<style scoped>
.chain-expandable,
.chain-trigger {
  cursor: pointer;
}

.chain-relay-glyph {
  flex: none;
  opacity: 0.85;
}
</style>
