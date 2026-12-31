<script setup lang="ts">
import { computed, watch } from 'vue'
import GroupedList from '../components/GroupedList.vue'
import ListRow from '../components/ListRow.vue'
import ToolResult from '../components/network-check/ToolResult.vue'
import { useRecentResults, type RecentResult } from '../components/network-check/recent'
import { tr } from '../lib/i18n'
import type { DiagnosticsTab } from '../lib/navigation'
import { useStore } from '../lib/store'
import { haptic } from '../lib/ui/haptics'

/** The diagnostic tools beside troubleshooting: one row each, with the last result and its age. */
const props = defineProps<{ compact?: boolean }>()
const store = useStore()
const { bandwidth, services, leak, exitIp } = useRecentResults(store)
const connected = computed(() => store.snapshot.value.connected)

interface Tool {
  id: Exclude<DiagnosticsTab, 'troubleshooting'>
  icon: string
  title: string
  /** Does nothing without a connection, unless there is a last result to look at. */
  online?: boolean
  /** What it is for; read out while there is no result. */
  hint: string
  open: () => void
  recent?: RecentResult | null
  resultId?: string
}

const tools = computed<Tool[]>(() => {
  return [
    {
      id: 'dns-query', icon: 'search', title: tr('DNS 查询'), hint: tr('解析域名与记录'),
      open: () => store.openDnsQuery(),
    },
    {
      id: 'exit-ip', icon: 'globe', online: true, title: tr('出口 IP'), hint: tr('当前出口与归属地'),
      open: () => store.openExitIpSheet(), resultId: 'exit-ip', recent: exitIp.value,
    },
    {
      id: 'service-check', icon: 'check-circle', online: true, title: tr('服务可用性检测'), hint: tr('ChatGPT、Netflix 等能否使用'),
      open: () => store.openNetworkCheck('services'), resultId: 'service', recent: services.value,
    },
    {
      id: 'leak-test', icon: 'shield-check', online: true, title: tr('泄漏检测'), hint: tr('检查 DNS、IPv6 与 WebRTC'),
      open: () => store.openNetworkCheck('leak'), resultId: 'leak', recent: leak.value,
    },
    {
      id: 'bandwidth-test', icon: 'zap', online: true, title: tr('带宽测速'), hint: tr('下载与上传速度'),
      open: () => store.openBandwidthTest(), resultId: 'bandwidth', recent: bandwidth.value,
    },
  ]
})

function launch(tool: Tool) {
  if (store.isIos.value) haptic('light')
  tool.open()
}

// A link to one tool lands on this page with the tool open.
watch(
  () => store.tabs.diagnostics,
  (tab) => {
    const tool = tools.value.find((item) => item.id === tab)
    if (!tool) return
    store.setTab('diagnostics', 'troubleshooting')
    tool.open()
  },
  { immediate: true },
)
</script>

<template>
  <GroupedList :title="tr('其他工具')" class="tools" data-testid="tool-grid">
    <ListRow
      v-for="tool in tools"
      :key="tool.id"
      nav
      :title="tool.title"
      :icon="tool.icon"
      :disabled="!connected && tool.online && !tool.recent"
      :data-tool="tool.id"
      :data-testid="'tool-' + tool.id"
      @click="launch(tool)"
    >
      <!-- Phones have no room beside the name, so the result goes below it. -->
      <template v-if="props.compact && tool.recent" #subtitle>
        <ToolResult :recent="tool.recent" :data-testid="`tool-${tool.resultId}-recent`" />
      </template>
      <template #value>
        <span
          v-if="tool.recent?.tag"
          class="tool-tag"
          :class="tool.recent.tag.tone"
          :title="tool.recent.tag.title"
          :data-testid="`tool-${tool.resultId}-tag`"
        >{{ tool.recent.tag.text }}</span>
        <span v-if="!tool.recent" class="sr-only" :data-testid="tool.resultId && `tool-${tool.resultId}-recent`">{{ tool.hint }}</span>
        <ToolResult v-else-if="!props.compact" :recent="tool.recent" :data-testid="`tool-${tool.resultId}-recent`" />
      </template>
    </ListRow>
  </GroupedList>
</template>

<style scoped>
.tools :deep(.list-row-title) {
  font-weight: 540;
}
.tools :deep(.list-row-value) {
  display: flex;
}
.tool-tag {
  flex: none;
}
.tool-tag:not(:last-child) {
  margin-right: 12px;
}
.tool-tag.warn {
  color: var(--fair-ink);
}
</style>
