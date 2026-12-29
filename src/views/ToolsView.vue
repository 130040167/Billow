<script setup lang="ts">
import { computed } from 'vue'
import Icon from '../components/Icon.vue'
import { useRecentResults, type RecentResult } from '../components/network-check/recent'
import { t, tr } from '../lib/i18n'
import { useStore } from '../lib/store'
import { haptic } from '../lib/ui/haptics'

const store = useStore()
const { bandwidth, services, leak } = useRecentResults(store)
const connected = computed(() => store.snapshot.value.connected)

interface Tool {
  id: string
  icon: string
  title: string
  open: () => void
  hint: string
  recent?: RecentResult | null
  resultId?: string
}

const tools = computed<Tool[]>(() => {
  const ip = connected.value && store.exitIp.value?.ip
  return [
    {
      id: 'dns-query', icon: 'network', title: tr('DNS 查询'), hint: tr('解析域名与记录'),
      open: () => store.openDnsQuery(),
    },
    {
      id: 'exit-ip', icon: 'globe', title: tr('出口 IP'), hint: tr('当前出口与归属地'),
      open: () => store.openExitIpSheet(),
      recent: ip ? {
        text: ip,
        tag: store.exitIpStale.value
          ? { text: t('exitIp.changed'), tone: 'warn', title: tr('出口已变化，结果可能已过期') }
          : null,
      } : null,
    },
    {
      id: 'service-check', icon: 'grid', title: tr('服务可用性检测'), hint: tr('ChatGPT、Netflix 等能否使用'),
      open: () => store.openNetworkCheck('services'), resultId: 'service', recent: services.value,
    },
    {
      id: 'leak-test', icon: 'shield', title: tr('泄漏检测'), hint: tr('检查 DNS、IPv6 与 WebRTC'),
      open: () => store.openNetworkCheck('leak'), resultId: 'leak', recent: leak.value,
    },
    {
      id: 'bandwidth-test', icon: 'bar-chart', title: tr('带宽测速'), hint: tr('下载与上传速度'),
      open: () => store.openBandwidthTest(), resultId: 'bandwidth', recent: bandwidth.value,
    },
  ]
})

function launch(open: () => void) {
  if (store.isIos.value) haptic('light')
  open()
}

const TOOL_TONES: Record<string, string> = {
  'dns-query': 'cyan',
  'exit-ip': 'violet',
  'service-check': 'good',
  'network-check': 'good',
  'leak-test': 'amber',
  'bandwidth-test': 'pink',
  'traffic-stats': 'cyan',
}
</script>

<template>
  <div class="sgroup-card tools-sections" data-testid="tool-grid">
    <button
      type="button"
      class="srow srow-nav"
      data-testid="tool-troubleshoot"
      @click="launch(store.openTroubleshooting)"
    >
      <span class="icon-tile tone-accent"><Icon name="activity" :size="17" /></span>
      <span class="srow-main">
        <span class="srow-title">{{ tr('连接排障') }}</span>
        <span class="sr-only">{{ tr('检查接管、DNS、出口与服务') }}</span>
      </span>
      <Icon name="chevron-right" :size="16" class="srow-chevron" />
    </button>
    <p v-if="!connected" class="settings-note tools-offline" role="note" data-testid="tools-offline">
      <Icon name="info" :size="14" />
      <span>{{ tr('当前未连接，以下工具需连接后使用，上次结果仍可查看') }}</span>
    </p>
    <button
      v-for="tool in tools"
      :key="tool.id"
      type="button"
      class="srow srow-nav"
      :data-tool="tool.id"
      :data-testid="'tool-' + tool.id"
      @click="launch(tool.open)"
    >
      <span class="icon-tile" :class="`tone-${TOOL_TONES[tool.id] ?? 'accent'}`"><Icon :name="tool.icon" :size="17" /></span>
      <span class="srow-main">
        <span class="srow-title">
          {{ tool.title }}
          <span
            v-if="tool.recent?.tag"
            class="tool-note"
            :class="tool.recent.tag.tone"
            :title="tool.recent.tag.title"
            :data-testid="'tool-' + (tool.resultId ?? tool.id) + '-tag'"
          >{{ tool.recent.tag.text }}</span>
        </span>
        <span
          :class="[
            tool.recent ? 'srow-desc tool-result' : 'sr-only',
            { mono: tool.recent && tool.id === 'exit-ip' },
          ]"
          :data-testid="tool.resultId ? 'tool-' + tool.resultId + '-recent' : undefined"
        >{{ tool.recent?.text ?? tool.hint }}</span>
      </span>
      <Icon name="chevron-right" :size="16" class="srow-chevron" />
    </button>
  </div>
</template>

<style scoped>
.tools-sections {
  container-type: inline-size;
  width: 100%;
  max-width: 760px;
  overflow: clip;
}
.tools-sections .srow {
  min-height: max(56px, var(--row-min-h));
}
.tool-note {
  font-size: var(--type-caption);
  font-weight: 500;
  color: var(--text-3);
}
.tool-note.warn {
  color: var(--fair-ink);
}
.tool-result {
  color: var(--text-2);
  font-variant-numeric: tabular-nums;
}
.tools-offline {
  margin: 0;
  padding: 4px var(--row-pad-x) 10px;
}
@container (min-width: 520px) {
  .tools-sections .srow-main {
    flex-direction: row;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
  }
  .srow-desc {
    max-width: 58%;
    text-align: right;
    font-size: var(--type-secondary);
  }
}
</style>
