<script lang="ts">
import { delayText } from '../lib/format'
import { tr } from '../lib/i18n'
import type { NodeDelaySample } from '../lib/types'

export interface DelayHistorySummary {
  count: number
  validCount: number
  timeoutCount: number
  average: number | null
  min: number | null
  max: number | null
  latest: NodeDelaySample | null
}

/** Computes session latency trend statistics for a node's recent samples (R8). */
export function summarizeDelayHistory(samples: readonly NodeDelaySample[]): DelayHistorySummary {
  const count = samples.length
  if (!count) {
    return { count: 0, validCount: 0, timeoutCount: 0, average: null, min: null, max: null, latest: null }
  }
  let sum = 0
  let validCount = 0
  let timeoutCount = 0
  let min: number | null = null
  let max: number | null = null

  for (const sample of samples) {
    if (sample.failed || sample.delay == null || !Number.isFinite(sample.delay) || sample.delay < 0) {
      timeoutCount += 1
      continue
    }
    validCount += 1
    sum += sample.delay
    if (min === null || sample.delay < min) min = sample.delay
    if (max === null || sample.delay > max) max = sample.delay
  }

  return {
    count,
    validCount,
    timeoutCount,
    average: validCount > 0 ? Math.round(sum / validCount) : null,
    min,
    max,
    latest: samples[count - 1] ?? null,
  }
}

/** Compact single-line summary for tooltips and accessible labels. */
export function formatDelayHistoryTitle(samples: readonly NodeDelaySample[]): string {
  if (samples.length < 2) return ''
  const summary = summarizeDelayHistory(samples)
  const parts: string[] = []
  if (summary.latest) {
    const latestText = delayText(summary.latest.delay, summary.latest.failed) || tr('超时')
    parts.push(tr('最近 {0}', { 0: latestText }))
  }
  if (summary.average !== null) {
    parts.push(tr('均值 {0}', { 0: `${summary.average} ms` }))
  }
  parts.push(tr('超时 {0} 次', { 0: summary.timeoutCount }))
  return parts.join(' · ')
}
</script>

<script setup lang="ts">
import { computed } from 'vue'
import { delayTone } from '../lib/format'

const props = withDefaults(
  defineProps<{
    samples: readonly NodeDelaySample[]
    compact?: boolean
    showSummary?: boolean
  }>(),
  {
    compact: false,
    showSummary: true,
  },
)

const visible = computed(() => props.samples.length >= 2)
const summary = computed(() => summarizeDelayHistory(props.samples))
const titleText = computed(() => formatDelayHistoryTitle(props.samples))

const svgWidth = computed(() => (props.compact ? 38 : 72))
const svgHeight = computed(() => (props.compact ? 14 : 20))

interface SparkBar {
  index: number
  x: number
  y: number
  width: number
  height: number
  tone: string
  timeout: boolean
  delay: number | null
}

const bars = computed<SparkBar[]>(() => {
  const list = props.samples
  if (list.length < 2) return []
  const w = svgWidth.value
  const h = svgHeight.value
  const gap = props.compact ? 1.5 : 2
  const count = list.length
  const maxBarWidth = props.compact ? 4 : 6
  const barWidth = Math.min(maxBarWidth, Math.max(2, (w - gap * (count - 1)) / count))
  const totalWidth = count * barWidth + (count - 1) * gap
  const offsetX = Math.max(0, w - totalWidth)
  const scaleMax = Math.max(summary.value.max ?? 0, 120)
  const minBarHeight = props.compact ? 3 : 4

  return list.map((sample, index) => {
    const x = Number((offsetX + index * (barWidth + gap)).toFixed(2))
    const isTimeout = sample.failed || sample.delay == null || !Number.isFinite(sample.delay) || sample.delay < 0
    if (isTimeout) {
      const barH = Math.max(minBarHeight, Math.round(h * 0.42))
      return {
        index,
        x,
        y: Number((h - barH).toFixed(2)),
        width: Number(barWidth.toFixed(2)),
        height: barH,
        tone: 'timeout',
        timeout: true,
        delay: null,
      }
    }
    const ratio = Math.min(1, Math.max(0, sample.delay! / scaleMax))
    const barH = Math.max(minBarHeight, Math.round(minBarHeight + ratio * (h - minBarHeight)))
    const tone = delayTone(sample.delay, false)
    return {
      index,
      x,
      y: Number((h - barH).toFixed(2)),
      width: Number(barWidth.toFixed(2)),
      height: barH,
      tone: tone === 'good' || tone === 'fair' ? tone : 'poor',
      timeout: false,
      delay: sample.delay,
    }
  })
})

const latestLabel = computed(() => {
  const latest = summary.value.latest
  if (!latest) return ''
  return delayText(latest.delay, latest.failed) || tr('超时')
})
</script>

<template>
  <span
    v-if="visible"
    class="latency-sparkline"
    :class="{ compact }"
    :title="titleText"
    :aria-label="titleText"
    data-testid="latency-sparkline"
  >
    <svg
      class="latency-sparkline-svg"
      :width="svgWidth"
      :height="svgHeight"
      :viewBox="`0 0 ${svgWidth} ${svgHeight}`"
      aria-hidden="true"
      data-testid="latency-sparkline-chart"
    >
      <rect
        v-for="bar in bars"
        :key="bar.index"
        class="spark-bar"
        :class="bar.tone"
        :x="bar.x"
        :y="bar.y"
        :width="bar.width"
        :height="bar.height"
        rx="1.2"
        :data-sample-state="bar.timeout ? 'timeout' : 'ok'"
        :data-delay="bar.delay ?? 'timeout'"
        data-testid="latency-sparkline-point"
      />
    </svg>

    <span v-if="showSummary" class="latency-sparkline-summary" data-testid="latency-sparkline-summary">
      <span v-if="!compact && latestLabel" class="spark-stat" data-testid="latency-sparkline-latest">
        {{ tr('最近 {0}', { 0: latestLabel }) }}
      </span>
      <span v-if="summary.average !== null" class="spark-stat" data-testid="latency-sparkline-avg">
        {{ tr('均值 {0}', { 0: `${summary.average} ms` }) }}
      </span>
      <span
        v-if="!compact || summary.timeoutCount > 0 || summary.average === null"
        class="spark-stat"
        :class="{ 'has-timeout': summary.timeoutCount > 0 }"
        data-testid="latency-sparkline-timeouts"
      >
        {{ tr('超时 {0} 次', { 0: summary.timeoutCount }) }}
      </span>
    </span>
  </span>
</template>

<style scoped>
.latency-sparkline {
  display: inline-flex;
  align-items: center;
  gap: 8px;
  min-width: 0;
  color: var(--text-2);
  font-size: var(--type-caption);
  font-variant-numeric: tabular-nums;
}

.latency-sparkline.compact {
  flex: none;
  gap: 6px;
  color: var(--text-3);
  font-size: max(var(--font-min), 11px);
}

.latency-sparkline-svg {
  flex: none;
  display: block;
  overflow: visible;
}

.spark-bar.good {
  fill: var(--good);
}

.spark-bar.fair {
  fill: var(--fair);
}

.spark-bar.poor {
  fill: color-mix(in srgb, var(--poor) 76%, var(--fair));
}

.spark-bar.timeout {
  fill: var(--poor-soft);
  stroke: var(--poor);
  stroke-width: 1;
}

.latency-sparkline-summary {
  display: inline-flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 4px 8px;
  min-width: 0;
  line-height: 1.3;
}

.latency-sparkline.compact .latency-sparkline-summary {
  flex-wrap: nowrap;
  gap: 6px;
  white-space: nowrap;
}

.spark-stat {
  white-space: nowrap;
}

.spark-stat.has-timeout {
  color: var(--poor-ink);
  font-weight: 560;
}
</style>
