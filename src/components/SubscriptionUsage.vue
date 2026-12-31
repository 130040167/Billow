<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import { daysLeft, formatBytes, formatDate, usagePercent } from '../lib/format'
import { tr } from '../lib/i18n'
import type { ProfileItem } from '../lib/types'

const props = defineProps<{
  profile: Pick<ProfileItem, 'used' | 'total' | 'expire'>
  /** Spell out a quota of 85% and above; pages with their own notice leave it off. */
  quotaNotice?: boolean
  /** Name the expiry only once it is a week away or less. */
  nearExpiry?: boolean
  /** Text only, for a row of a list. */
  plain?: boolean
}>()
const percent = computed(() => usagePercent(props.profile.used, props.profile.total))
const remaining = computed(() => {
  const { used, total } = props.profile
  if (used == null || total == null || total <= 0) return undefined
  return tr('剩余 {0}', { 0: formatBytes(Math.max(0, total - used)) })
})
// Update at the next countdown boundary even when the subscription stays on screen.
const days = ref<number | null>(null)
watch(() => props.profile.expire, (expire, _, onCleanup) => {
  let timer: ReturnType<typeof setTimeout> | undefined
  function refresh() {
    const now = Date.now()
    days.value = expire ? daysLeft(expire, now) : null
    if (!expire || expire * 1000 <= now) return
    const day = 86_400_000
    timer = setTimeout(refresh, (expire * 1000 - now) % day || day)
  }
  refresh()
  onCleanup(() => clearTimeout(timer))
}, { immediate: true })

const expiry = computed(() => {
  const { expire } = props.profile
  if (!expire || days.value == null) return null
  const date = formatDate(expire)
  if (days.value < 0) return { date, state: 'expired', text: date + ' · ' + tr('已过期') }
  if (days.value === 1) return { date, state: 'expiring', text: tr('{0} 到期 · 剩 1 天', { 0: date }) }
  if (days.value <= 7) return { date, state: 'expiring', text: tr('{0} 到期 · 剩 {1} 天', { 0: date, 1: days.value }) }
  return { date, state: 'valid', text: tr('{0} 到期', { 0: date }) }
})
const notice = computed(() => {
  const value = percent.value
  if (!props.quotaNotice || value == null || value < 85) return null
  return value >= 100 ? tr('流量已用完') : tr('流量不足 · 已用 {0}%', { 0: Math.floor(value) })
})
const danger = computed(() => expiry.value?.state === 'expired' || (percent.value ?? 0) >= 98)
</script>

<template>
  <component :is="plain ? 'span' : 'div'" v-if="percent != null || expiry" class="usage" :class="{ plain }">
    <div
      v-if="percent != null && !plain"
      class="usage-bar"
      role="progressbar"
      :aria-label="tr('订阅流量用量')"
      aria-valuemin="0"
      aria-valuemax="100"
      :aria-valuenow="Math.round(percent)"
      :aria-valuetext="remaining"
    >
      <span
        :style="{ width: `${percent > 0 ? Math.max(percent, 1.5) : 0}%` }"
        :class="{ danger, warn: percent >= 85 && !danger }"
      />
    </div>
    <component :is="plain ? 'span' : 'div'" class="usage-text">
      <span v-if="percent != null" class="mono" :title="remaining">
        <strong>{{ formatBytes(profile.used) }}</strong> / {{ formatBytes(profile.total) }}
      </span>
      <span v-else>{{ tr('不限流量') }}</span>
      <span
        v-if="notice"
        :class="(percent ?? 0) >= 98 ? 'text-error' : 'text-warn'"
        data-testid="profile-quota-low"
      >{{ notice }}</span>
      <span
        v-if="expiry && !(nearExpiry && expiry.state === 'valid')"
        :class="{ 'text-error': expiry.state === 'expired', 'text-warn': expiry.state === 'expiring' }"
        :data-status="expiry.state"
        :title="expiry.date"
        data-testid="profile-expiry"
      >{{ expiry.text }}</span>
      <!-- Shown in place of an unknown expiry. -->
      <slot v-else-if="!notice" />
    </component>
  </component>
</template>

<style scoped>
.usage {
  display: flex;
  flex-direction: column;
  gap: var(--space-2);
  min-width: 0;
}
.usage-bar {
  display: block;
  height: 5px;
  overflow: hidden;
  border-radius: var(--radius-pill);
  background: var(--control-track);
}
.usage-bar > span {
  display: block;
  height: 100%;
  border-radius: inherit;
  background: var(--flow-gradient);
  transition: width var(--dur-base) var(--ease);
}
.usage-bar > span.warn {
  background: var(--flow-gradient-warn);
}
.usage-bar > span.danger {
  background: var(--poor);
}
.usage-text {
  align-items: baseline;
  gap: 4px 10px;
  margin: 0;
  color: var(--text-3);
  font-size: var(--type-secondary);
}
.usage-text strong {
  color: var(--text);
  font-weight: 620;
}
.usage.plain .usage-text {
  flex-wrap: nowrap;
  justify-content: flex-end;
  gap: 14px;
  font-size: inherit;
}
/* Beside the actions of a narrow panel the expiry moves below the figures. */
@container main (max-width: 640px) {
  .usage.plain .usage-text {
    flex-wrap: wrap;
    gap: 0 10px;
  }
}
.compact .usage.plain .usage-text {
  flex-wrap: wrap;
  justify-content: flex-start;
  gap: 0 10px;
}
/* The update state of a row takes some of the width, and an expiry must stay readable beside it. */
.compact .usage.plain .usage-text > span {
  white-space: normal;
}
.usage.plain strong {
  color: inherit;
  font-weight: inherit;
}
.text-warn,
.text-error {
  font-weight: 600;
}
</style>
