<script setup lang="ts">
import { computed } from 'vue'
import { tr } from '../lib/i18n'
import { useStore } from '../lib/store'
import AppUpdateProgress from './AppUpdateProgress.vue'
import SettingsRow from './settings/SettingsRow.vue'
import Toggle from './Toggle.vue'

const store = useStore()
const update = store.appUpdate
const { status, offer, busy, error } = update
const rowTitle = computed(() => {
  if (status.value === 'ready') return tr('更新已就绪')
  if (status.value === 'downloading') return tr('正在下载更新')
  if (status.value === 'installing') return tr('正在安装更新')
  if (status.value === 'checking') return tr('正在检查新版本…')
  if (offer.value) return tr('发现新版本 v{0}', { 0: offer.value.version })
  if (status.value === 'current') return tr('已是最新版本')
  return tr('应用更新')
})
const installationNote = computed(() => {
  if (status.value === 'ready') return tr('更新已安装，重启后生效')
  if (offer.value?.kind === 'android') return tr('下载新版 APK 后由 Android 确认安装，已有配置会保留。')
  if (offer.value?.kind === 'ios') return tr('下载新版 IPA 后自行签名安装。')
  if (offer.value) return tr('更新下载完成后会断开代理连接并安装，请先保存正在进行的工作。')
  return ''
})
</script>

<template>
  <div class="update-row sgroup-part" data-testid="app-update" data-setting="app-update">
    <div class="srow" data-testid="app-update-check-row">
      <div class="srow-main" role="status">
        <span class="srow-title">{{ rowTitle }}</span>
        <span v-if="!store.backend.live && !offer && !busy && !error" class="srow-desc">{{ tr('应用更新在安装版中可用') }}</span>
      </div>
      <button v-if="status === 'ready'" type="button" class="btn primary sm" @click="update.restart()">{{ tr('重启应用') }}</button>
      <button v-else-if="!busy && offer" type="button" class="btn primary sm" @click="update.install()">
        {{ offer.kind === 'desktop' ? tr('安装') : tr('下载') }}
      </button>
      <button v-else-if="!busy && store.backend.live" type="button" class="btn sm" @click="update.check()">
        {{ tr('检查更新') }}
      </button>
      <span v-else-if="status === 'checking'" class="spinner sm" aria-hidden="true" />
    </div>
    <AppUpdateProgress />
    <div v-if="error || offer || installationNote" class="update-notes small">
      <p v-if="error" class="field-error" role="alert">{{ tr('更新失败：') }}{{ error }}</p>
      <p v-if="installationNote" class="muted">{{ installationNote }}</p>
      <details v-if="offer?.body">
        <summary>{{ tr('版本说明') }}</summary>
        <p>{{ offer.body }}</p>
      </details>
    </div>
    <SettingsRow v-if="store.backend.live" :title="tr('启动时检查更新')" data-testid="app-update-auto-row">
      <Toggle
        :model-value="update.automatic.value"
        :label="tr('启动时检查更新')"
        data-testid="automatic-app-updates"
        @update:model-value="update.setAutomatic"
      />
    </SettingsRow>
  </div>
</template>

<style scoped>
.update-notes {
  display: grid;
  gap: 6px;
  padding: 0 var(--space-4) var(--space-3);
  overflow-wrap: anywhere;
}
.update-notes summary {
  cursor: pointer;
  line-height: var(--touch-min);
  color: var(--text-2);
  font-weight: 560;
}
.update-notes details p {
  white-space: pre-wrap;
  user-select: text;
}
</style>
