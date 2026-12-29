<script lang="ts">
import type { NodeRegionId } from '../lib/proxyFilters'

interface Shape { d: string; fill?: string; stroke?: string; width?: number }

/** Windows has no flag emoji, so the flags are drawn. Simplified to read at 16–28px. */
const dot = (x: number, y: number, r: number) => `M${x - r} ${y}a${r} ${r} 0 1 0 ${2 * r} 0a${r} ${r} 0 1 0-${2 * r} 0Z`
const field = (fill: string): Shape => ({ d: 'M0 0h24v18H0Z', fill })
const rows = (a: string, b: string, c: string): Shape[] => [field(b), { d: 'M0 0h24v6H0Z', fill: a }, { d: 'M0 12h24v6H0Z', fill: c }]
const columns = (a: string, b: string, c: string, side = 8): Shape[] => [field(b), { d: `M0 0h${side}v18H0Z`, fill: a }, { d: `M${24 - side} 0h${side}v18h-${side}Z`, fill: c }]
const petal = (turn: number): Shape => {
  const at = (r: number, angle: number) => {
    const rad = ((turn + angle) * Math.PI) / 180
    return `${(12 + r * Math.sin(rad)).toFixed(2)} ${(9 - r * Math.cos(rad)).toFixed(2)}`
  }
  return { d: `M${at(0.6, 0)}Q${at(4.2, -38)} ${at(5.9, 4)}Q${at(4.4, 30)} ${at(0.6, 0)}Z`, fill: '#fff' }
}
const union = (w: number, h: number): Shape[] => [
  { d: `M0 0h${w}v${h}H0Z`, fill: '#1f3a8a' },
  { d: `M0 0L${w} ${h}M${w} 0L0 ${h}`, stroke: '#fff', width: h / 5 },
  { d: `M0 0L${w} ${h}M${w} 0L0 ${h}`, stroke: '#cf142b', width: h / 14 },
  { d: `M${w / 2} 0v${h}M0 ${h / 2}h${w}`, stroke: '#fff', width: h / 3.2 },
  { d: `M${w / 2} 0v${h}M0 ${h / 2}h${w}`, stroke: '#cf142b', width: h / 5.4 },
]

const FLAGS: Partial<Record<NodeRegionId, Shape[]>> = {
  HK: [field('#de2910'), ...[0, 72, 144, 216, 288].map(petal)],
  TW: [field('#e5002d'), { d: 'M0 0h12v9H0Z', fill: '#1b2f8f' }, { d: dot(6, 4.5, 1.7), fill: '#fff' }, { d: 'M6 1.3v6.4M2.8 4.5h6.4M3.7 2.2l4.6 4.6M8.3 2.2L3.7 6.8', stroke: '#fff', width: 0.7 }],
  JP: [field('#fff'), { d: dot(12, 9, 5), fill: '#c8102e' }],
  SG: [field('#fff'), { d: 'M0 0h24v9H0Z', fill: '#e4263a' }, { d: dot(6, 4.5, 3), fill: '#fff' }, { d: dot(7.4, 4.5, 2.7), fill: '#e4263a' }, { d: [[9, 2.6], [10.9, 4], [10.2, 6.1], [7.9, 6.1], [7.2, 4]].map(([x, y]) => dot(x!, y!, 0.55)).join(''), fill: '#fff' }],
  US: [field('#fff'), { d: 'M0 1.3h24M0 3.9h24M0 6.5h24M0 9.1h24M0 11.7h24M0 14.3h24M0 16.9h24', stroke: '#c5253a', width: 1.35 }, { d: 'M0 0h11v9.8H0Z', fill: '#2f3d78' }, { d: [2, 5.5, 9].flatMap((x) => [2, 4.9, 7.8].map((y) => dot(x, y, 0.7))).join(''), fill: '#fff' }],
  GB: union(24, 18),
  KR: [field('#fff'), { d: 'M7.6 9a4.4 4.4 0 0 1 8.8 0Z', fill: '#cd2e3a' }, { d: 'M7.6 9a4.4 4.4 0 0 0 8.8 0Z', fill: '#0f47a0' }, { d: dot(9.8, 9, 2.2), fill: '#cd2e3a' }, { d: dot(14.2, 9, 2.2), fill: '#0f47a0' }, { d: 'M3 5l2.4-2.6M4.2 6l2.4-2.6M18.6 2.4L21 5M17.4 3.4L19.8 6M3 13l2.4 2.6M4.2 12l2.4 2.6M18.6 15.6L21 13M17.4 14.6l2.4-2.6', stroke: '#1c1c1c', width: 0.9 }],
  DE: rows('#1c1c1c', '#dd0000', '#ffce00'),
  FR: columns('#1f3b9b', '#fff', '#ef4135'),
  CA: [...columns('#d52b1e', '#fff', '#d52b1e', 6), { d: 'M12 3.2l1.2 2.2 1.4-.6-.4 3 1.6-1.4.5 1.1 1.5-.2-.7 2 .7.7-3.2 2.2.2 1.1-2.4-.3V15.4h-.8V13l-2.4.3.2-1.1L6.2 10l.7-.7-.7-2 1.5.2.5-1.1 1.6 1.4-.4-3 1.4.6Z', fill: '#d52b1e' }],
  AU: [field('#1f3a8a'), ...union(12, 9), { d: dot(6, 13.6, 1.5) + dot(18, 3.6, 1) + dot(15.2, 8, 1) + dot(20.6, 7.2, 1) + dot(18, 14, 1.2), fill: '#fff' }],
  RU: rows('#fff', '#1c57a7', '#d52b1e'),
  IN: [...rows('#ff9933', '#fff', '#138808'), { d: dot(12, 9, 2.1), stroke: '#1a2a80', width: 0.8 }, { d: dot(12, 9, 0.6), fill: '#1a2a80' }],
  NL: rows('#ae1c28', '#fff', '#21468b'),
}
</script>

<script setup lang="ts">
withDefaults(defineProps<{ region: NodeRegionId; size?: number }>(), { size: 20 })
</script>

<template>
  <svg class="region-flag" :data-region="region" viewBox="0 0 24 18" :width="size" :height="size * 0.75" preserveAspectRatio="xMidYMid slice" aria-hidden="true">
    <path
      v-for="(shape, index) in FLAGS[region] ?? []"
      :key="index"
      :d="shape.d"
      :fill="shape.fill ?? 'none'"
      :stroke="shape.stroke"
      :stroke-width="shape.width"
    />
  </svg>
</template>
