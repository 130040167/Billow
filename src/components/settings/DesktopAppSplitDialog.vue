<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import EmptyState from '../EmptyState.vue'
import Icon from '../Icon.vue'
import Modal from '../Modal.vue'
import Segmented from '../Segmented.vue'
import { tr } from '../../lib/i18n'
import { useStore } from '../../lib/store'
import {
  defaultDesktopAppSplit,
  type DesktopAppSplit,
  type DesktopAppSplitMode,
  type DesktopInstalledAppList,
  type DesktopProcessList,
} from '../../lib/types'

const props = defineProps<{ open: boolean }>()
const emit = defineEmits<{ close: [] }>()

const store = useStore()
const snap = computed(() => store.snapshot.value)
const desktopSplit = computed<DesktopAppSplit>(
  () => snap.value.settings.desktop_app_split ?? defaultDesktopAppSplit(),
)
const busy = computed(() => Boolean(store.busy.desktopAppSplit) || Boolean(store.busy.settings))
const supported = computed(() => !store.isAndroid.value && !store.isIos.value && !snap.value.packet_tunnel)

const sourceTab = ref<'processes' | 'installed'>('processes')
const query = ref('')
const manualInput = ref('')
const manualError = ref<string | null>(null)

const processList = ref<DesktopProcessList | null>(null)
const processLoading = ref(false)
const processError = ref<string | null>(null)

const installedList = ref<DesktopInstalledAppList | null>(null)
const installedLoading = ref(false)
const installedError = ref<string | null>(null)

const MODES = computed<{ id: DesktopAppSplitMode; label: string }[]>(() => [
  { id: 'exclude', label: tr('绕过选中应用') },
  { id: 'include', label: tr('仅代理选中应用') },
])
const SOURCES = computed<{ id: 'processes' | 'installed'; label: string }[]>(() => [
  { id: 'processes', label: tr('运行中进程') },
  { id: 'installed', label: tr('已安装应用') },
])

const selectedSet = computed(() => new Set(desktopSplit.value.processes.map((item) => item.toLowerCase())))
function isSelected(name: string): boolean {
  return selectedSet.value.has(name.toLowerCase())
}

const filteredProcesses = computed(() => {
  const list = processList.value?.processes ?? []
  const q = query.value.trim().toLowerCase()
  if (!q) return list
  return list.filter(
    (entry) => entry.name.toLowerCase().includes(q) || (entry.path ?? '').toLowerCase().includes(q),
  )
})

const filteredInstalled = computed(() => {
  const list = installedList.value?.apps ?? []
  const q = query.value.trim().toLowerCase()
  if (!q) return list
  return list.filter(
    (entry) =>
      entry.name.toLowerCase().includes(q) ||
      entry.process_name.toLowerCase().includes(q) ||
      (entry.path ?? '').toLowerCase().includes(q),
  )
})

const protectedInput = computed(() => {
  const value = manualInput.value.trim().toLowerCase()
  if (!value) return false
  return Boolean(
    processList.value?.processes.some(
      (proc) => proc.protected && (proc.name.toLowerCase() === value || proc.path?.toLowerCase() === value),
    ) ||
      installedList.value?.apps.some(
        (app) => app.protected && (app.process_name.toLowerCase() === value || app.path?.toLowerCase() === value),
      ),
  )
})

async function refreshProcesses() {
  if (!supported.value || processLoading.value) return
  processLoading.value = true
  processError.value = null
  try {
    processList.value = await store.listDesktopProcesses()
  } catch (error) {
    processError.value = error instanceof Error ? error.message : String(error)
  } finally {
    processLoading.value = false
  }
}

async function refreshInstalled(force = false) {
  if (!supported.value || installedLoading.value) return
  installedLoading.value = true
  installedError.value = null
  try {
    installedList.value = await store.listDesktopInstalledApps(force)
  } catch (error) {
    installedError.value = error instanceof Error ? error.message : String(error)
  } finally {
    installedLoading.value = false
  }
}

async function updateSplit(patch: Partial<DesktopAppSplit>) {
  if (!supported.value) return
  const next: DesktopAppSplit = {
    enabled: desktopSplit.value.enabled,
    mode: desktopSplit.value.mode,
    processes: [...desktopSplit.value.processes],
    ...patch,
  }
  await store.setDesktopAppSplit(next)
}

function toggleProcess(name: string, isProtected: boolean) {
  if (isProtected || busy.value) return
  const lower = name.toLowerCase()
  const next = isSelected(name)
    ? desktopSplit.value.processes.filter((item) => item.toLowerCase() !== lower)
    : [...desktopSplit.value.processes, name]
  void updateSplit({ enabled: true, processes: next })
}

function removeProcess(target: string) {
  if (busy.value) return
  const next = desktopSplit.value.processes.filter((item) => item !== target)
  void updateSplit({ processes: next })
}

function addManualProcess() {
  if (busy.value || protectedInput.value) return
  const value = manualInput.value.trim()
  if (!value) {
    manualError.value = tr('请输入进程名或完整路径')
    return
  }
  if (/[,()\r\n]/.test(value)) {
    manualError.value = tr('进程名称或路径不能包含逗号或括号')
    return
  }
  if (isSelected(value)) {
    manualInput.value = ''
    manualError.value = null
    return
  }
  manualError.value = null
  manualInput.value = ''
  void updateSplit({ enabled: true, processes: [...desktopSplit.value.processes, value] })
}

watch(
  () => props.open,
  (open) => {
    if (!open || !supported.value) return
    void refreshProcesses()
    if (sourceTab.value === 'installed' && !installedList.value && !installedLoading.value) {
      void refreshInstalled(false)
    }
  },
)

watch(sourceTab, (tab) => {
  if (props.open && tab === 'installed' && !installedList.value && !installedLoading.value && supported.value) {
    void refreshInstalled(false)
  }
})
</script>

<template>
  <Modal
    :open="open"
    wide
    detent="tall"
    :title="tr('应用分流')"
    :subtitle="tr('按已安装应用、运行中进程或路径分流；自动排除 Billow 和内核进程')"
    @close="emit('close')"
  >
    <div class="split-dialog" data-testid="desktop-app-split-dialog">
      <p class="muted small split-scope" data-testid="desktop-app-split-scope">
        {{ tr('TUN 模式下可按进程名/路径精确分流全部应用流量；仅开启系统代理时，仅对遵循系统代理的应用生效且需开启进程匹配。Billow 与内核进程会自动排除以防回环。') }}
      </p>

      <div class="split-toolbar">
        <Segmented
          :model-value="desktopSplit.mode"
          :options="MODES"
          size="sm"
          :disabled="busy"
          :label="tr('分流模式')"
          data-testid="desktop-app-split-mode"
          @update:model-value="(m) => updateSplit({ mode: m })"
        />
        <Segmented
          v-model="sourceTab"
          :options="SOURCES"
          size="sm"
          :label="tr('浏览来源')"
          data-testid="desktop-app-split-source"
        />
      </div>

      <div v-if="desktopSplit.processes.length" class="split-selected" data-testid="desktop-app-split-list">
        <span
          v-for="proc in desktopSplit.processes"
          :key="proc"
          class="chip split-chip"
          data-testid="desktop-app-split-item"
          :data-process="proc"
        >
          <span class="mono small ellipsis" :title="proc">{{ proc }}</span>
          <button
            type="button"
            class="icon-btn xs"
            :disabled="busy"
            :aria-label="tr('删除 {0}', { 0: proc })"
            data-testid="desktop-app-split-remove"
            @click="removeProcess(proc)"
          >
            <Icon name="x" :size="12" />
          </button>
        </span>
        <button
          type="button"
          class="link-btn small"
          :disabled="busy"
          data-testid="desktop-app-split-clear"
          @click="updateSplit({ processes: [] })"
        >{{ tr('清空已选规则') }}</button>
      </div>

      <form class="split-manual" @submit.prevent="addManualProcess">
        <input
          v-model="manualInput"
          class="input sm mono grow"
          type="text"
          spellcheck="false"
          :placeholder="tr('手动添加进程名或完整路径（例如 curl 或 /Applications/WeChat.app）')"
          :aria-label="tr('手动添加进程名或完整路径')"
          :disabled="busy"
          data-testid="desktop-app-split-manual-input"
          @input="manualError = null"
        />
        <button
          type="submit"
          class="btn sm"
          :disabled="busy || !manualInput.trim() || protectedInput || isSelected(manualInput.trim())"
          data-testid="desktop-app-split-add"
        >{{ tr('添加规则') }}</button>
      </form>
      <p v-if="manualError" class="field-error small" role="alert" data-testid="desktop-app-split-manual-error">
        <Icon name="alert" :size="13" /><span>{{ manualError }}</span>
      </p>

      <div class="split-search-row">
        <label class="split-search grow">
          <Icon name="search" :size="14" />
          <input
            v-model="query"
            class="input sm grow"
            type="search"
            spellcheck="false"
            :placeholder="sourceTab === 'installed' ? tr('筛选已安装应用或进程名') : tr('筛选运行中进程或路径')"
            :aria-label="tr('搜索进程或应用')"
            data-testid="desktop-app-split-search"
          />
        </label>
        <button
          type="button"
          class="icon-btn sm"
          :title="tr('刷新列表')"
          :aria-label="tr('刷新列表')"
          :disabled="processLoading || installedLoading"
          data-testid="desktop-app-split-refresh"
          @click="sourceTab === 'installed' ? refreshInstalled(true) : refreshProcesses()"
        >
          <Icon name="refresh" :size="15" :class="{ spin: processLoading || installedLoading }" />
        </button>
      </div>

      <div v-if="sourceTab === 'processes'" class="split-grid-wrap" data-testid="desktop-app-split-picker">
        <p v-if="processError" class="field-error small" role="alert">
          <Icon name="alert" :size="13" /><span>{{ processError }}</span>
        </p>
        <ul v-else-if="filteredProcesses.length" class="split-grid">
          <li v-for="proc in filteredProcesses" :key="`${proc.name}|${proc.path ?? ''}`">
            <button
              type="button"
              class="split-proc-card"
              :class="{ selected: isSelected(proc.name), protected: proc.protected }"
              :disabled="proc.protected || busy"
              :aria-pressed="isSelected(proc.name)"
              :data-testid="`desktop-process-${proc.name}`"
              @click="toggleProcess(proc.name, proc.protected)"
            >
              <span class="split-proc-avatar" aria-hidden="true">{{ proc.name.slice(0, 1).toUpperCase() }}</span>
              <span class="split-proc-main">
                <span class="mono small ellipsis" :title="proc.name">{{ proc.name }}</span>
                <span v-if="proc.path" class="muted small ellipsis split-proc-path" :title="proc.path">{{ proc.path }}</span>
              </span>
              <span v-if="proc.protected" class="srow-badge" data-testid="desktop-process-protected">{{ tr('已保护') }}</span>
              <Icon v-else-if="isSelected(proc.name)" name="check" :size="15" class="split-proc-check" />
            </button>
          </li>
        </ul>
        <EmptyState
          v-else
          compact
          variant="no-match"
          :title="processLoading ? tr('正在读取运行中进程…') : tr('未找到匹配的运行中进程')"
        />
      </div>

      <div v-else class="split-grid-wrap" data-testid="desktop-installed-apps-picker">
        <p v-if="installedError" class="field-error small" role="alert">
          <Icon name="alert" :size="13" /><span>{{ installedError }}</span>
        </p>
        <p v-else-if="installedList && !installedList.supported" class="muted small" data-testid="desktop-installed-unsupported">
          {{ installedList.reason || tr('当前系统暂不支持扫描已安装应用，可切换到「运行中进程」或手动输入路径。') }}
        </p>
        <ul v-else-if="filteredInstalled.length" class="split-grid">
          <li v-for="app in filteredInstalled" :key="`${app.name}|${app.process_name}|${app.path ?? ''}`">
            <button
              type="button"
              class="split-proc-card"
              :class="{ selected: isSelected(app.process_name), protected: app.protected }"
              :disabled="app.protected || busy"
              :aria-pressed="isSelected(app.process_name)"
              :data-testid="`desktop-installed-${app.process_name}`"
              @click="toggleProcess(app.process_name, app.protected)"
            >
              <span class="split-proc-avatar" aria-hidden="true">
                <img v-if="app.icon" :src="app.icon" alt="" />
                <span v-else>{{ app.name.slice(0, 1).toUpperCase() }}</span>
              </span>
              <span class="split-proc-main">
                <span class="small strong ellipsis" :title="app.name">{{ app.name }}</span>
                <span class="mono muted small ellipsis split-proc-path" :title="app.path || app.process_name">{{ app.process_name }}</span>
              </span>
              <span v-if="app.protected" class="srow-badge">{{ tr('已保护') }}</span>
              <Icon v-else-if="isSelected(app.process_name)" name="check" :size="15" class="split-proc-check" />
            </button>
          </li>
        </ul>
        <EmptyState
          v-else
          compact
          variant="no-match"
          :title="installedLoading ? tr('正在扫描本机已安装应用…') : tr('未找到匹配的已安装应用')"
        />
      </div>
    </div>
  </Modal>
</template>

<style scoped>
.split-dialog {
  display: flex;
  flex-direction: column;
  gap: 12px;
}
.split-scope {
  margin: 0;
  line-height: 1.5;
}
.split-toolbar {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
}
.split-selected {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 6px;
}
.split-chip {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  padding-right: 4px;
  max-width: 100%;
}
.split-manual {
  display: flex;
  align-items: center;
  gap: 8px;
}
.split-search-row {
  display: flex;
  align-items: center;
  gap: 8px;
}
.split-search {
  display: flex;
  align-items: center;
  gap: 8px;
  color: var(--text-3);
}
.split-grid-wrap {
  min-height: 200px;
}
.split-grid {
  list-style: none;
  margin: 0;
  padding: 0;
  display: grid;
  grid-template-columns: repeat(auto-fill, minmax(min(230px, 100%), 1fr));
  gap: 6px;
}
.split-proc-card {
  display: flex;
  align-items: center;
  gap: 10px;
  width: 100%;
  padding: 8px 10px;
  border-radius: var(--radius-control);
  background: var(--sunken);
  color: var(--text);
  text-align: left;
  transition: background var(--dur-fast) var(--ease);
}
.split-proc-card:hover:not(:disabled) {
  background: var(--hover);
}
.split-proc-card.selected {
  background: var(--accent-soft);
  color: var(--accent-ink);
}
.split-proc-card:disabled {
  opacity: 0.6;
  cursor: not-allowed;
}
.split-proc-avatar {
  display: inline-grid;
  place-items: center;
  flex: none;
  width: 26px;
  height: 26px;
  border-radius: 7px;
  background: var(--surface);
  color: var(--text-2);
  font-size: var(--text-sm);
  font-weight: 640;
  overflow: hidden;
}
.split-proc-avatar img {
  width: 100%;
  height: 100%;
  object-fit: contain;
}
.split-proc-main {
  display: flex;
  flex-direction: column;
  gap: 2px;
  min-width: 0;
  flex: 1;
}
.split-proc-path {
  font-size: var(--text-xs);
}
.split-proc-check {
  flex: none;
  color: var(--accent-ink);
}
</style>
