<script setup lang="ts">
import { computed } from 'vue'

/** Live samples keep a stable progress axis. Finished curves use measured time. */
export interface RateSample {
  /** Progress of the phase, 0 to 1. */
  at: number
  elapsedMs: number
  bps: number
}

const props = defineProps<{
  download: readonly RateSample[]
  /** Null when the run has no upload. */
  upload: readonly RateSample[] | null
  running: boolean
}>()

const W = 600
const H = 64
const series = computed(() => {
  const phases = [
    { id: 'download', samples: props.download },
    { id: 'upload', samples: props.upload ?? [] },
  ].filter(({ samples }) => samples.length > 1 && samples.at(-1)!.elapsedMs > samples[0]!.elapsedMs)
  const peak = phases.reduce((max, { samples }) => samples.reduce((top, sample) => Math.max(top, sample.bps), max), 0)
  if (!peak) return []
  const split = props.running ? Boolean(props.upload) : phases.length === 2
  const width = split ? W / 2 - 4 : W
  return phases.map(({ id, samples }) => {
    const from = split && id === 'upload' ? W / 2 + 4 : 0
    const start = samples[0]!.elapsedMs
    const duration = samples.at(-1)!.elapsedMs - start
    const points = samples.map(({ at, elapsedMs, bps }) => {
      const x = props.running ? at : (elapsedMs - start) / duration
      const y = H - 2 - (bps / peak) * (H - 6)
      return { x: (from + Math.min(1, Math.max(0, x)) * width).toFixed(1), y: y.toFixed(1) }
    })
    const line = points.map(({ x, y }) => `${x},${y}`).join(' ')
    return { id, line, area: `${points[0]!.x},${H} ${line} ${points.at(-1)!.x},${H}` }
  })
})
</script>

<template>
  <figure v-if="series.length" class="curve" data-testid="bandwidth-curve" aria-hidden="true">
    <svg :viewBox="`0 0 ${W} ${H}`" preserveAspectRatio="none">
      <line v-if="series.length === 2" class="split" :x1="W / 2" y1="0" :x2="W / 2" :y2="H" />
      <line class="base" x1="0" :y1="H - 1" :x2="W" :y2="H - 1" />
      <g v-for="item in series" :key="item.id" :class="item.id">
        <polygon :points="item.area" />
        <polyline :points="item.line" />
      </g>
    </svg>
  </figure>
</template>

<style scoped>
.curve {
  margin: 0;
  min-width: 0;
}

.curve svg {
  display: block;
  width: 100%;
  height: 56px;
}

.curve line {
  stroke: var(--separator);
  vector-effect: non-scaling-stroke;
}

.curve polyline {
  fill: none;
  stroke: currentColor;
  stroke-width: 1.75;
  stroke-linejoin: round;
  vector-effect: non-scaling-stroke;
}

.curve polygon {
  fill: currentColor;
  opacity: 0.12;
}

.download {
  color: var(--data-down);
}

.upload {
  color: var(--data-up);
}
</style>
