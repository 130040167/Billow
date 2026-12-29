<script setup lang="ts">
import { computed, defineAsyncComponent, provide, ref } from 'vue'
import PageHeader, { type PageTab } from '../components/PageHeader.vue'
import { t, tr } from '../lib/i18n'
import { provideTabMemory, type ActivityTab } from '../lib/navigation'
import { useStore } from '../lib/store'
import ConnectionsView from './ConnectionsView.vue'
import LogsView from './LogsView.vue'

const TrafficStatsDialog = defineAsyncComponent(() => import('../components/TrafficStatsDialog.vue'))

/** Connections, logs and traffic stats. Each tab keeps its search and filters while another one is open. */
defineProps<{ compact?: boolean }>()
const store = useStore()
provideTabMemory()

/** The place beside the tabs where the open tab puts its search and actions. */
const toolbarHost = ref<HTMLElement | null>(null)
provide('activityToolbar', toolbarHost)

const snap = computed(() => store.snapshot.value)
const tabs = computed<PageTab[]>(() => [
  {
    id: 'connections',
    label: tr('连接'),
    count: snap.value.connected ? snap.value.connection_total || snap.value.connections.length || undefined : undefined,
  },
  { id: 'logs', label: tr('日志') },
  { id: 'traffic', label: t('traffic.title') },
])
const active = computed(() => store.tabs.activity)
</script>

<template>
  <div class="page activity">
    <PageHeader
      :title="tr('活动')"
      :tabs="tabs"
      :tab="active"
      panel-id="activity-panel"
      @update:tab="store.setTab('activity', $event as ActivityTab)"
    >
      <template #tools><div ref="toolbarHost" class="activity-tools" /></template>
    </PageHeader>
    <div id="activity-panel" class="tab-panel" role="tabpanel" :aria-labelledby="`activity-panel-tab-${active}`">
      <ConnectionsView v-if="active === 'connections'" embedded :compact="compact" />
      <LogsView v-else-if="active === 'logs'" embedded :compact="compact" />
      <TrafficStatsDialog v-else :key="store.trafficStatsRequest.value" />
    </div>
  </div>
</template>
