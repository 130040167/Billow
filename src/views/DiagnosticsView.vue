<script setup lang="ts">
import { computed, defineAsyncComponent, ref } from 'vue'
import Icon from '../components/Icon.vue'
import LargeTitleHeader from '../components/LargeTitleHeader.vue'
import ScrollTabs from '../components/ScrollTabs.vue'
import { useRecentResults } from '../components/network-check/recent'
import { t, tr } from '../lib/i18n'
import { useStore } from '../lib/store'
import ToolsView from './ToolsView.vue'

const BandwidthTestDialog = defineAsyncComponent(() => import('../components/BandwidthTestDialog.vue'))
const DnsQueryDialog = defineAsyncComponent(() => import('../components/DnsQueryDialog.vue'))
const ExitIpSheet = defineAsyncComponent(() => import('../components/ExitIpSheet.vue'))
const NetworkCheckDialog = defineAsyncComponent(() => import('../components/NetworkCheckDialog.vue'))
const TrafficStatsDialog = defineAsyncComponent(() => import('../components/TrafficStatsDialog.vue'))
const TroubleshootingPanel = defineAsyncComponent(() => import('../components/TroubleshootingPanel.vue'))

/**
 * Desktop inline diagnostics workbench (R7): integrates troubleshooting,
 * DNS query, exit IP, service availability, leak test, bandwidth test and
 * traffic stats directly in the main viewport without nested modal layers.
 * Compact/phone viewports keep the list + bottom sheet ToolsView.
 */
defineProps<{ compact?: boolean }>()
const store = useStore()
const snap = computed(() => store.snapshot.value)
const { bandwidth, services, leak } = useRecentResults(store)

type WorkbenchToolId =
  | 'troubleshoot'
  | 'dns-query'
  | 'exit-ip'
  | 'service-check'
  | 'leak-test'
  | 'bandwidth-test'
  | 'traffic-stats'

const activeTool = ref<WorkbenchToolId>('troubleshoot')

interface WorkbenchNavItem {
  id: WorkbenchToolId
  title: string
  icon: string
  recent?: string | null
  tag?: { text: string; tone: string } | null
}

const navItems = computed<WorkbenchNavItem[]>(() => {
  const connected = snap.value.connected
  const ip = connected && store.exitIp.value?.ip ? store.exitIp.value.ip : null
  return [
    {
      id: 'troubleshoot',
      icon: 'activity',
      title: tr('连接排障'),
    },
    {
      id: 'dns-query',
      icon: 'search',
      title: tr('DNS 查询'),
    },
    {
      id: 'exit-ip',
      icon: 'globe',
      title: tr('出口 IP'),
      recent: ip,
      tag: ip && store.exitIpStale.value ? { text: t('exitIp.changed'), tone: 'warn' } : null,
    },
    {
      id: 'service-check',
      icon: 'check-circle',
      title: tr('服务可用性检测'),
      recent: services.value?.text ?? null,
      tag: services.value?.tag ?? null,
    },
    {
      id: 'leak-test',
      icon: 'shield-check',
      title: tr('泄漏检测'),
      recent: leak.value?.text ?? null,
      tag: leak.value?.tag ?? null,
    },
    {
      id: 'bandwidth-test',
      icon: 'zap',
      title: tr('带宽测速'),
      recent: bandwidth.value?.text ?? null,
      tag: bandwidth.value?.tag ?? null,
    },
    {
      id: 'traffic-stats',
      icon: 'bar-chart',
      title: tr('流量统计'),
    },
  ]
})

const currentMeta = computed(
  () => navItems.value.find((item) => item.id === activeTool.value) ?? navItems.value[0]!,
)

function selectTool(id: WorkbenchToolId) {
  activeTool.value = id
}
</script>

<template>
  <div class="page diagnostics">
    <LargeTitleHeader :title="tr('诊断')" />

    <ToolsView v-if="compact" />

    <div v-else class="diag-workbench" data-testid="diagnostics-workbench">
      <ScrollTabs
        tag="nav"
        class="diag-nav-bar"
        :active="activeTool"
        arrows
        :aria-label="tr('诊断工具')"
        data-testid="tool-grid"
      >
        <button
          v-for="item in navItems"
          :key="item.id"
          type="button"
          class="diag-tab"
          :class="{ active: activeTool === item.id }"
          :aria-current="activeTool === item.id ? 'page' : undefined"
          :data-tool="item.id"
          :data-testid="'tool-' + item.id"
          :title="item.recent ? `${item.title} · ${item.recent}` : undefined"
          @click="selectTool(item.id)"
        >
          <Icon navigation :name="item.icon" :size="15" class="diag-tab-icon" />
          <span class="diag-tab-title">{{ item.title }}</span>
          <span v-if="item.tag" class="diag-tab-tag" :class="item.tag.tone">{{ item.tag.text }}</span>
          <span v-if="item.recent" class="sr-only">{{ item.recent }}</span>
        </button>
      </ScrollTabs>

      <section class="diag-stage" :aria-label="currentMeta.title" data-testid="diagnostics-stage">
        <h2 class="diag-stage-title">{{ currentMeta.title }}</h2>
        <TroubleshootingPanel v-if="activeTool === 'troubleshoot'" embedded />
        <DnsQueryDialog
          v-else-if="activeTool === 'dns-query'"
          embedded
          :open="true"
          :running="snap.kernel_running"
          :query="store.dnsQuery"
          :compare="store.dnsCompareQuery"
        />
        <ExitIpSheet
          v-else-if="activeTool === 'exit-ip'"
          embedded
          @open-tool="(tool) => selectTool(tool)"
        />
        <NetworkCheckDialog
          v-else-if="activeTool === 'service-check'"
          key="workbench-services"
          embedded
          initial-tab="services"
          hide-tabs
          @open-bandwidth="() => selectTool('bandwidth-test')"
        />
        <NetworkCheckDialog
          v-else-if="activeTool === 'leak-test'"
          key="workbench-leak"
          embedded
          initial-tab="leak"
          hide-tabs
          @open-bandwidth="() => selectTool('bandwidth-test')"
        />
        <BandwidthTestDialog
          v-else-if="activeTool === 'bandwidth-test'"
          embedded
          @open-service-check="() => selectTool('service-check')"
        />
        <TrafficStatsDialog v-else-if="activeTool === 'traffic-stats'" embedded />
      </section>
    </div>
  </div>
</template>

<style scoped>
.diag-workbench {
  display: flex;
  flex-direction: column;
  gap: 18px;
  width: 100%;
  min-width: 0;
}

.diag-workbench :deep(.diag-nav-bar) {
  gap: clamp(12px, 1.6vw, 22px);
  box-shadow: inset 0 -1px var(--table-row);
}

.diag-tab {
  position: relative;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  gap: 7px;
  height: var(--tab-h);
  padding: 0 3px;
  color: var(--text-3);
  font-size: var(--text-md);
  font-weight: 540;
  white-space: nowrap;
  flex: none;
  transition: color var(--dur-fast) var(--ease);
}

.diag-tab::after {
  content: '';
  position: absolute;
  right: 0;
  bottom: 0;
  left: 0;
  height: 2px;
  border-radius: 2px 2px 0 0;
  background: transparent;
  transition: background var(--dur-fast) var(--ease);
}

.diag-tab:hover:not(.active) {
  color: var(--text);
}

.diag-tab.active {
  color: var(--accent-ink);
  font-weight: 620;
}

.diag-tab.active::after {
  background: var(--accent);
}

.diag-tab:focus-visible {
  outline-offset: -3px;
  border-radius: var(--radius-sm);
}

.diag-tab-tag {
  font-size: var(--text-xs);
  font-weight: 560;
  color: var(--text-3);
}

.diag-tab-tag.warn {
  color: var(--fair-ink);
}

.diag-stage {
  position: relative;
  min-width: 0;
  max-width: 960px;
  padding: 22px 26px 26px;
  border: 1px solid var(--card-border-subtle);
  border-radius: var(--radius-card);
  background: var(--surface);
  box-shadow: var(--card-highlight);
}

.diag-stage-title {
  display: flex;
  align-items: center;
  min-height: var(--control-h);
  margin: 0 0 16px;
  font-size: var(--type-title-3);
  font-weight: 660;
}

/* A tool's own actions share the line with its name, always in the same corner. */
.diag-stage :deep(.diag-embed-shell) {
  display: flex;
  flex-direction: column;
  gap: 16px;
}
.diag-stage :deep(.diag-embed-footer) {
  display: flex;
  position: absolute;
  top: 22px;
  right: 26px;
  align-items: center;
  gap: 6px;
}
/* Two or three choices hug their labels instead of spanning the panel. */
.diag-stage :deep(.segmented.block) {
  width: fit-content;
  max-width: 100%;
}
.diag-stage :deep(.segmented.block .segment) {
  padding-inline: 16px;
}
</style>
