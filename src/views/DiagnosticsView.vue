<script setup lang="ts">
import { computed, defineAsyncComponent, ref } from 'vue'
import Icon from '../components/Icon.vue'
import LargeTitleHeader from '../components/LargeTitleHeader.vue'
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
  icon: string
  title: string
  subtitle: string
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
      subtitle: tr('检查接管、DNS、出口与服务'),
    },
    {
      id: 'dns-query',
      icon: 'network',
      title: tr('DNS 查询'),
      subtitle: tr('解析域名与直连 / 代理对照'),
    },
    {
      id: 'exit-ip',
      icon: 'globe',
      title: tr('出口 IP'),
      subtitle: tr('当前出口、归属地与纯净度'),
      recent: ip,
      tag: ip && store.exitIpStale.value ? { text: t('exitIp.changed'), tone: 'warn' } : null,
    },
    {
      id: 'service-check',
      icon: 'grid',
      title: tr('服务可用性检测'),
      subtitle: tr('ChatGPT、Netflix 等服务解锁状态'),
      recent: services.value?.text ?? null,
      tag: services.value?.tag ?? null,
    },
    {
      id: 'leak-test',
      icon: 'shield',
      title: tr('泄漏检测'),
      subtitle: tr('检查 DNS、IPv6 与 WebRTC'),
      recent: leak.value?.text ?? null,
      tag: leak.value?.tag ?? null,
    },
    {
      id: 'bandwidth-test',
      icon: 'url-test',
      title: tr('带宽测速'),
      subtitle: tr('单目标与批量节点下载 / 上传测速'),
      recent: bandwidth.value?.text ?? null,
      tag: bandwidth.value?.tag ?? null,
    },
    {
      id: 'traffic-stats',
      icon: 'bar-chart',
      title: tr('流量统计'),
      subtitle: tr('按日 / 周 / 月查看用量与洞察'),
      recent: store.app.value?.traffic_history ? tr('记录中') : tr('未记录'),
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
      <nav class="diag-rail" :aria-label="tr('诊断工具')" data-testid="tool-grid">
        <button
          v-for="item in navItems"
          :key="item.id"
          type="button"
          class="diag-rail-item"
          :class="{ active: activeTool === item.id }"
          :aria-current="activeTool === item.id ? 'page' : undefined"
          :data-tool="item.id"
          :data-testid="'tool-' + item.id"
          @click="selectTool(item.id)"
        >
          <span class="diag-rail-icon"><Icon :name="item.icon" :size="18" /></span>
          <span class="diag-rail-text">
            <span class="diag-rail-title">
              {{ item.title }}
              <span v-if="item.tag" class="diag-rail-tag" :class="item.tag.tone">{{ item.tag.text }}</span>
            </span>
            <span v-if="item.recent" class="diag-rail-meta ellipsis" :class="{ mono: item.id === 'exit-ip' }">{{ item.recent }}</span>
          </span>
        </button>
      </nav>

      <section class="diag-stage" :aria-label="currentMeta.title" data-testid="diagnostics-stage">
        <header class="diag-stage-head">
          <h2>{{ currentMeta.title }}</h2>
          <p class="muted small">{{ currentMeta.subtitle }}</p>
        </header>

        <div class="diag-stage-body">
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
        </div>
      </section>
    </div>
  </div>
</template>

<style scoped>
.diag-workbench {
  display: grid;
  grid-template-columns: 224px minmax(0, 1fr);
  gap: 20px;
  align-items: start;
  width: 100%;
  min-width: 0;
}

.diag-rail {
  display: flex;
  flex-direction: column;
  gap: 4px;
  position: sticky;
  top: 0;
}

.diag-rail-item {
  display: flex;
  align-items: center;
  gap: 10px;
  width: 100%;
  padding: 10px 12px;
  border-radius: var(--radius-control);
  text-align: left;
  color: var(--text-2);
  transition: background var(--dur-fast) var(--ease), color var(--dur-fast) var(--ease);
}

.diag-rail-item:hover {
  background: var(--hover);
  color: var(--text);
}

.diag-rail-item.active {
  background: var(--accent-soft);
  color: var(--accent-ink);
  font-weight: 600;
}

.diag-rail-icon {
  display: inline-grid;
  place-items: center;
  flex: none;
  width: 20px;
  height: 20px;
}

.diag-rail-text {
  display: flex;
  flex-direction: column;
  gap: 2px;
  min-width: 0;
  flex: 1;
}

.diag-rail-title {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  font-size: var(--text-md);
  line-height: 1.3;
}

.diag-rail-tag {
  font-size: var(--text-xs);
  font-weight: 560;
  color: var(--text-3);
}

.diag-rail-tag.warn {
  color: var(--fair-ink);
}

.diag-rail-meta {
  font-size: var(--text-xs);
  color: var(--text-3);
  font-variant-numeric: tabular-nums;
}

.diag-stage {
  display: flex;
  flex-direction: column;
  gap: 16px;
  min-width: 0;
  padding: 18px 22px 22px;
  border-radius: var(--radius-card);
  background: var(--surface);
  border: 1px solid var(--card-border);
}

.diag-stage-head {
  display: flex;
  flex-direction: column;
  gap: 3px;
  padding-bottom: 12px;
  border-bottom: 1px solid var(--separator);
}

.diag-stage-head h2 {
  margin: 0;
  font-size: var(--text-lg);
  font-weight: 640;
}

.diag-stage-head p {
  margin: 0;
}

.diag-stage-body {
  min-width: 0;
}

@container main (max-width: 820px) {
  .diag-workbench {
    grid-template-columns: minmax(0, 1fr);
    gap: 14px;
  }

  .diag-rail {
    position: static;
    flex-direction: row;
    overflow-x: auto;
    padding-bottom: 2px;
  }

  .diag-rail-item {
    width: auto;
    flex: none;
    padding: 8px 12px;
  }

  .diag-rail-meta {
    display: none;
  }
}
</style>
