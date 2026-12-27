<script setup lang="ts">
import { computed, ref } from 'vue'
import AppUpdateCard from '../../components/AppUpdateCard.vue'
import BrandMark from '../../components/BrandMark.vue'
import Icon from '../../components/Icon.vue'
import SettingsSection from '../../components/settings/SettingsSection.vue'
import { tr } from '../../lib/i18n'
import { REPO_LABEL, REPO_URL, openExternal } from '../../lib/links'
import { useServerMode } from '../../lib/webSession'
import { useStore } from '../../lib/store'

defineProps<{ compact?: boolean }>()
const store = useStore()
const serverMode = useServerMode()
const app = computed(() => store.app.value)
const product = computed(() => app.value?.edition === 'rust' ? 'Billow Rust' : 'Billow')
const isMobile = computed(() => store.isAndroid.value || store.isIos.value)
const resolvedDataDir = ref<string | null>(null)
const openingDataDir = ref(false)
const dataDir = computed(() => app.value?.data_dir?.trim() || resolvedDataDir.value || null)
const kernel = store.displayedKernel
const distinctKernelVersion = computed(() => {
  const kVer = kernel.value.version?.trim()
  if (!kVer) return null
  const appVer = app.value?.version?.trim()
  if (appVer && kVer.replace(/^v/i, '') === appVer.replace(/^v/i, '')) return null
  return kVer
})

function openRepo() {
  openExternal(REPO_URL).catch(() => store.toast(tr('无法打开浏览器，请访问 ') + REPO_URL, 'error'))
}

async function openDataDir() {
  if (openingDataDir.value) return
  openingDataDir.value = true
  try {
    const path = await store.openDataDir()
    if (path) resolvedDataDir.value = path
  } finally {
    openingDataDir.value = false
  }
}

async function copyDataDir() {
  if (!dataDir.value) return
  await store.copyText(dataDir.value, tr('已复制数据目录路径'))
}
</script>

<template>
  <div class="settings-cols">
    <div class="settings-col">
      <section class="about-hero" data-setting="about" data-testid="settings-about">
        <div class="about-hero-main">
          <BrandMark size="lg" />
          <div class="about-hero-text">
            <h3>{{ product }}</h3>
            <div class="about-hero-versions small muted">
              <span class="mono">v{{ app?.version ?? '—' }}</span>
              <span v-if="distinctKernelVersion">{{ kernel.label }} <span class="mono">{{ distinctKernelVersion }}</span></span>
            </div>
            <span class="muted small">GPL-3.0</span>
          </div>
        </div>
        <div class="about-hero-actions">
          <button
            type="button"
            :class="compact ? 'icon-btn' : 'btn ghost sm'"
            :title="REPO_URL"
            :aria-label="REPO_LABEL"
            data-testid="open-repo"
            @click="openRepo"
          >
            <Icon name="github" :size="compact ? 20 : 16" />
            <span v-if="!compact">GitHub</span>
          </button>
        </div>
      </section>

      <SettingsSection v-if="!serverMode">
        <AppUpdateCard />
      </SettingsSection>
    </div>
    <div class="settings-col">
      <SettingsSection>
        <div class="srow srow-datadir" data-setting="data-dir" data-testid="data-dir-row">
          <div class="datadir-head">
            <div class="srow-main">
              <span class="srow-title">{{ tr('数据目录') }}</span>
            </div>
            <div class="about-data-actions">
              <button
                v-if="!isMobile && !serverMode"
                type="button"
                class="btn sm"
                :disabled="openingDataDir"
                data-testid="open-data-dir"
                @click="openDataDir"
              >
                <span v-if="openingDataDir" class="spinner xs" aria-hidden="true" />
                <Icon v-else name="external" :size="14" />{{ tr('打开目录') }}
              </button>
              <button
                v-if="dataDir"
                type="button"
                class="btn ghost sm"
                data-testid="copy-data-dir"
                @click="copyDataDir"
              >
                <Icon name="copy" :size="14" />{{ tr('复制路径') }}
              </button>
            </div>
          </div>
          <code v-if="dataDir" class="data-dir-path mono" data-testid="data-dir-path">{{ dataDir }}</code>
          <span v-else-if="isMobile || serverMode" class="muted small">{{ tr('暂不可用') }}</span>
        </div>
      </SettingsSection>
    </div>
  </div>
</template>

<style scoped>
.about-data-actions {
  display: inline-flex;
  align-items: center;
  gap: 8px;
  flex-wrap: wrap;
  flex: none;
}
</style>
