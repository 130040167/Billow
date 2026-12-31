<script setup lang="ts">
import { computed, onBeforeUnmount, ref, useId } from 'vue'
import { formatSpeed } from '../lib/format'
import { tr } from '../lib/i18n'

/**
 * Dual-series real-time traffic area chart: independent smooth curves for
 * download (primary data color) and upload (secondary semantic color),
 * translucent gradient area fills, quiet peak reference, and a fixed-height
 * hover/touch readout that never shifts surrounding layout (R3).
 */
const props = withDefaults(
  defineProps<{
    up: number[]
    down: number[]
    height?: number
    hideLegend?: boolean
    showPeak?: boolean
    /**
     * Samples collected since connecting. When set, the x axis covers only the
     * session so far, up to the whole window.
     */
    samples?: number
    /**
     * Current rates from the live snapshot. While no sample has been collected,
     * the lines run level at these, matching the rates shown beside the chart.
     */
    live?: { up?: number | null; down?: number | null }
  }>(),
  { height: 76, hideLegend: false, showPeak: true, samples: undefined, live: undefined },
)

const W = 600
const H = computed(() => props.height)
const uid = useId().replace(/[^a-zA-Z0-9_-]/g, '')
const downGradId = `chart-down-${uid}`
const upGradId = `chart-up-${uid}`
const chartEl = ref<HTMLElement | null>(null)
const hoverIndex = ref<number | null>(null)

/** Room above and below the curves so stroke caps and dots never clip. */
const PAD_TOP = 6
const PAD_BOTTOM = 4

/**
 * Share of the plot kept under the zero line, so idle never hugs the bottom edge,
 * and the smallest axis scale, so a lone few-KB/s blip stays a gentle bump instead
 * of a full-height spike over a flat line.
 */
const BASELINE = 0.14
const MIN_SCALE = 16 * 1024

/** Samples collected since connecting, capped to the window; null when the host does not track a session. */
function collectedOf(values: number[]): number | null {
  if (props.samples == null) return null
  return Math.min(values.length, Math.max(0, Math.floor(props.samples)))
}

/** Shortest axis, so the first seconds draw a calm line instead of one steep ramp across the chart. */
const MIN_SLOTS = 8

/**
 * The drawn slots, one per second. Until `MIN_SLOTS` seconds are collected, the
 * line leads in level from the oldest reading; that part is never inspected.
 */
function windowOf(values: number[], live: number | null | undefined): number[] {
  const collected = collectedOf(values)
  if (collected == null) return values
  const recent = collected ? values.slice(values.length - collected) : [Math.max(0, live ?? 0)]
  return [...Array<number>(Math.max(0, MIN_SLOTS - recent.length)).fill(recent[0]!), ...recent]
}

const upVals = computed(() => windowOf(props.up, props.live?.up))
const downVals = computed(() => windowOf(props.down, props.live?.down))

/** Highest single-direction rate in the window, shown as 峰值; `peak` below is the rounded axis ceiling. */
const highest = computed(() => Math.max(0, ...downVals.value, ...upVals.value))

const peak = computed(() => {
  const max = Math.max(MIN_SCALE, highest.value)
  // Round the scale up to a tidy step so curves do not rescale every second.
  const steps = [1, 2, 5]
  let unit = 1024
  while (true) {
    for (const step of steps) {
      if (step * unit >= max) return step * unit
    }
    unit *= 10
  }
})

/** Share of the plot height for a rate: square root above a lifted baseline, so a quiet session still shows movement. */
function shareOf(value: number): number {
  return BASELINE + (1 - BASELINE) * Math.sqrt(Math.min(1, Math.max(0, value / peak.value)))
}

function yOfShare(share: number): number {
  return H.value - PAD_BOTTOM - share * (H.value - PAD_TOP - PAD_BOTTOM)
}

/**
 * Drawn shares. Interior points are eased with a 1-2-1 kernel so a single blip in an
 * idle minute reads as a soft hill; the newest and oldest points stay exact.
 */
function sharesOf(values: number[]): number[] {
  const raw = values.map(shareOf)
  if (raw.length < 3) return raw
  return raw.map((share, index) =>
    index === 0 || index === raw.length - 1 ? share : (raw[index - 1]! + 2 * share + raw[index + 1]!) / 4,
  )
}

function pointsOf(values: number[]): { x: number; y: number }[] {
  if (values.length < 2) return []
  const dx = W / (values.length - 1)
  return sharesOf(values).map((share, index) => ({ x: index * dx, y: yOfShare(share) }))
}

/** Monotone cubic Hermite curve: smooth without overshooting zero or peaks. */
function smoothLine(values: number[]): string {
  const pts = pointsOf(values)
  const n = pts.length
  if (n < 2) return ''
  if (n === 2) {
    return `M${pts[0]!.x.toFixed(1)},${pts[0]!.y.toFixed(1)} L${pts[1]!.x.toFixed(1)},${pts[1]!.y.toFixed(1)}`
  }
  const dx: number[] = []
  const dy: number[] = []
  const m: number[] = []
  for (let i = 0; i < n - 1; i++) {
    const dxi = pts[i + 1]!.x - pts[i]!.x
    const dyi = pts[i + 1]!.y - pts[i]!.y
    dx.push(dxi)
    dy.push(dyi)
    m.push(dxi > 0 ? dyi / dxi : 0)
  }
  const tangents: number[] = [m[0]!]
  for (let i = 1; i < n - 1; i++) {
    if (m[i - 1]! * m[i]! <= 0) tangents.push(0)
    else tangents.push((m[i - 1]! + m[i]!) / 2)
  }
  tangents.push(m[n - 2]!)
  for (let i = 0; i < n - 1; i++) {
    const slope = m[i]!
    if (slope === 0) {
      tangents[i] = 0
      tangents[i + 1] = 0
    } else {
      const a = tangents[i]! / slope
      const b = tangents[i + 1]! / slope
      const hypot = Math.hypot(a, b)
      if (hypot > 3) {
        const scale = 3 / hypot
        tangents[i] = scale * a * slope
        tangents[i + 1] = scale * b * slope
      }
    }
  }
  const parts = [`M${pts[0]!.x.toFixed(1)},${pts[0]!.y.toFixed(1)}`]
  for (let i = 0; i < n - 1; i++) {
    const p0 = pts[i]!
    const p1 = pts[i + 1]!
    const step = dx[i]! / 3
    const c1x = p0.x + step
    const c1y = p0.y + tangents[i]! * step
    const c2x = p1.x - step
    const c2y = p1.y - tangents[i + 1]! * step
    parts.push(`C${c1x.toFixed(1)},${c1y.toFixed(1)} ${c2x.toFixed(1)},${c2y.toFixed(1)} ${p1.x.toFixed(1)},${p1.y.toFixed(1)}`)
  }
  return parts.join(' ')
}

function areaOf(linePath: string): string {
  if (!linePath) return ''
  return `${linePath} L${W},${H.value} L0,${H.value} Z`
}

function last(values: number[]): number {
  return values[values.length - 1] ?? 0
}

const downShares = computed(() => sharesOf(downVals.value))
const upShares = computed(() => sharesOf(upVals.value))
const downLine = computed(() => smoothLine(downVals.value))
const upLine = computed(() => smoothLine(upVals.value))
const downArea = computed(() => areaOf(downLine.value))
const upArea = computed(() => areaOf(upLine.value))
const baselineY = computed(() => yOfShare(BASELINE))
const sampleCount = computed(() => Math.min(downVals.value.length, upVals.value.length))

/** First slot holding real (or live-seeded) data; hovering never reads the lead-in before it. */
const firstDataIndex = computed(() => {
  const collected = collectedOf(props.down)
  if (collected == null) return 0
  return Math.max(0, sampleCount.value - Math.max(1, collected))
})

const inspected = computed(() => {
  const idx = hoverIndex.value
  const count = sampleCount.value
  if (idx == null || count < 2) return null
  const clamped = Math.min(Math.max(firstDataIndex.value, idx), count - 1)
  const downVal = downVals.value[clamped] ?? 0
  const upVal = upVals.value[clamped] ?? 0
  const ratioX = clamped / (count - 1)
  const downY = yOfShare(downShares.value[clamped] ?? BASELINE)
  const upY = yOfShare(upShares.value[clamped] ?? BASELINE)
  const secsAgo = count - 1 - clamped
  return {
    xPct: ratioX * 100,
    svgX: ratioX * W,
    downY,
    upY,
    downVal,
    upVal,
    when: secsAgo === 0 ? tr('当前') : tr('{0} 秒前', { 0: secsAgo }),
  }
})

let touchActive = false

function updateHoverFromEvent(event: PointerEvent) {
  const el = chartEl.value
  const count = sampleCount.value
  if (!el || count < 2) return
  const rect = el.getBoundingClientRect()
  if (rect.width <= 0) return
  const ratio = Math.min(1, Math.max(0, (event.clientX - rect.left) / rect.width))
  hoverIndex.value = Math.round(ratio * (count - 1))
}

function onOutsidePointerDown(event: Event) {
  const target = event.target as Node | null
  if (chartEl.value && target && chartEl.value.contains(target)) return
  clearTouchOutside()
  hoverIndex.value = null
}

function clearTouchOutside() {
  touchActive = false
  if (typeof document !== 'undefined') {
    document.removeEventListener('pointerdown', onOutsidePointerDown, true)
  }
}

function onPointerDown(event: PointerEvent) {
  updateHoverFromEvent(event)
  if (event.pointerType === 'touch' && hoverIndex.value != null && !touchActive) {
    touchActive = true
    if (typeof document !== 'undefined') {
      document.addEventListener('pointerdown', onOutsidePointerDown, true)
    }
  }
}

function onPointerMove(event: PointerEvent) {
  updateHoverFromEvent(event)
}

function onPointerLeave(event: PointerEvent) {
  if (event.pointerType === 'touch' && touchActive) return
  clearTouchOutside()
  hoverIndex.value = null
}

function onPointerCancel() {
  clearTouchOutside()
  hoverIndex.value = null
}

onBeforeUnmount(() => {
  clearTouchOutside()
})

// The chart is the summary of the last minute, so the accessible name carries the numbers.
const label = computed(() =>
  tr('最近一分钟流量，峰值 {0}，当前下载 {1}，上传 {2}', {
    0: formatSpeed(highest.value),
    1: formatSpeed(last(downVals.value)),
    2: formatSpeed(last(upVals.value)),
  }),
)
</script>

<template>
  <div class="chart-wrap" :class="{ idle: highest === 0 }">
    <!-- Fixed-height header row: swaps legend/peak for the hovered sample in place, never shifting layout. -->
    <div class="chart-head" :class="{ inspecting: Boolean(inspected) }">
      <div v-if="inspected" class="chart-readout mono" aria-hidden="true" data-testid="chart-tooltip">
        <span class="chart-when">{{ inspected.when }}</span>
        <span class="chart-val down">↓ {{ formatSpeed(inspected.downVal) }}</span>
        <span class="chart-val up">↑ {{ formatSpeed(inspected.upVal) }}</span>
      </div>
      <div v-else-if="!hideLegend" class="chart-legend" aria-hidden="true" data-testid="chart-legend">
        <span class="chart-legend-item down"><span class="chart-swatch down" />{{ tr('下载') }}</span>
        <span class="chart-legend-item up"><span class="chart-swatch up" />{{ tr('上传') }}</span>
      </div>
      <span class="chart-head-end">
        <span
          v-if="showPeak && highest > 0"
          class="chart-peak tabular"
          aria-hidden="true"
          :title="tr('最近一分钟内的最高速率（下载或上传）')"
          data-testid="chart-peak"
        >{{ tr('峰值') }} {{ formatSpeed(highest) }}</span>
        <slot name="head-end" />
      </span>
    </div>
    <div
      ref="chartEl"
      class="chart"
      @pointerdown="onPointerDown"
      @pointermove="onPointerMove"
      @pointerleave="onPointerLeave"
      @pointercancel="onPointerCancel"
    >
      <svg :viewBox="`0 0 ${W} ${H}`" preserveAspectRatio="none" :height="H" role="img" :aria-label="label">
        <defs>
          <linearGradient :id="downGradId" x1="0" y1="0" x2="0" y2="1">
            <stop offset="0%" stop-color="var(--data-down)" stop-opacity="0.24" />
            <stop offset="100%" stop-color="var(--data-down)" stop-opacity="0.01" />
          </linearGradient>
          <linearGradient :id="upGradId" x1="0" y1="0" x2="0" y2="1">
            <stop offset="0%" stop-color="var(--data-up)" stop-opacity="0.16" />
            <stop offset="100%" stop-color="var(--data-up)" stop-opacity="0.0" />
          </linearGradient>
        </defs>
        <line
          x1="0"
          :x2="W"
          :y1="baselineY"
          :y2="baselineY"
          class="chart-baseline"
          vector-effect="non-scaling-stroke"
        />
        <path :d="downArea" class="chart-area down" :fill="`url(#${downGradId})`" />
        <path :d="upArea" class="chart-area up" :fill="`url(#${upGradId})`" />
        <path :d="downLine" class="chart-line down" vector-effect="non-scaling-stroke" stroke-linecap="round" />
        <path :d="upLine" class="chart-line up" vector-effect="non-scaling-stroke" stroke-linecap="round" />
        <line
          v-if="inspected"
          :x1="inspected.svgX"
          :x2="inspected.svgX"
          y1="2"
          :y2="H - 2"
          class="chart-cursor"
          vector-effect="non-scaling-stroke"
        />
      </svg>
      <template v-if="inspected">
        <span class="chart-dot down" :style="{ left: `${inspected.xPct}%`, top: `${inspected.downY}px` }" aria-hidden="true" />
        <span class="chart-dot up" :style="{ left: `${inspected.xPct}%`, top: `${inspected.upY}px` }" aria-hidden="true" />
      </template>
    </div>
  </div>
</template>
