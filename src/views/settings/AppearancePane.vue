<script setup lang="ts">
import { computed } from 'vue'
import Icon from '../../components/Icon.vue'
import Segmented from '../../components/Segmented.vue'
import SettingsRow from '../../components/settings/SettingsRow.vue'
import SettingsSection from '../../components/settings/SettingsSection.vue'
import { tr } from '../../lib/i18n'
import { PALETTE_LIST } from '../../lib/palettes'
import { useStore } from '../../lib/store'
import { density, densityPreference, setDensityPreference, type DensityPreference } from '../../lib/ui/density'
import type { ThemePreference } from '../../lib/types'

/** 外观: theme, interface density (desktop) and the accent palette. */
const props = defineProps<{ compact?: boolean }>()
const store = useStore()

const THEMES = computed<{ id: ThemePreference; label: string; icon: string }[]>(() => [
  { id: 'system', label: tr('自动'), icon: 'laptop' },
  { id: 'light', label: tr('浅色'), icon: 'sun' },
  { id: 'dark', label: tr('深色'), icon: 'moon' },
])
// Phone and tablet layouts keep their touch sizes, so there is nothing to choose there.
const showDensity = computed(() => !props.compact && !store.isAndroid.value && !store.isIos.value)
const DENSITIES = computed<{ id: DensityPreference; label: string }[]>(() => [
  { id: 'auto', label: tr('自动') },
  { id: 'compact', label: tr('紧凑') },
  { id: 'standard', label: tr('标准') },
  { id: 'comfortable', label: tr('宽松') },
])
const densityDescription = computed(() =>
  densityPreference.value === 'auto'
    ? tr('当前为{0}，随屏幕和窗口调整', { 0: DENSITIES.value.find((item) => item.id === density.value)!.label })
    : tr('固定使用所选密度，只保存在本机'),
)
const PALETTE_OPTIONS = computed(() =>
  PALETTE_LIST.map((meta) => ({
    id: meta.id,
    label: tr(meta.name),
    grad: meta.light.grad,
    darkGrad: meta.dark.grad,
    brandTile: meta.light.brandTile,
    darkBrandTile: meta.dark.brandTile,
  })),
)

// A single tab stop for the color group. Arrow keys follow the visible order.
function movePalette(event: KeyboardEvent, index: number) {
  const options = PALETTE_OPTIONS.value
  const count = options.length
  let next: number
  switch (event.key) {
    case 'ArrowRight':
    case 'ArrowDown':
      next = (index + 1) % count
      break
    case 'ArrowLeft':
    case 'ArrowUp':
      next = (index + count - 1) % count
      break
    case 'Home':
      next = 0
      break
    case 'End':
      next = count - 1
      break
    default:
      return
  }
  event.preventDefault()
  void store.setPalette(options[next]!.id)
  const group = (event.currentTarget as HTMLElement).parentElement
  group?.querySelectorAll<HTMLButtonElement>('[role="radio"]')[next]?.focus()
}
</script>

<template>
  <div class="settings-cols" data-testid="appearance-settings">
    <div class="settings-col">
      <SettingsSection>
        <SettingsRow :title="tr('主题')" setting="theme" :stacked="compact">
          <Segmented :model-value="store.theme.value" :options="THEMES" size="sm" :label="tr('主题')" @update:model-value="store.setTheme" />
        </SettingsRow>
        <SettingsRow v-if="showDensity" :title="tr('界面密度')" :description="densityDescription" setting="density" data-testid="density-setting">
          <Segmented
            :model-value="densityPreference"
            :options="DENSITIES"
            size="sm"
            :label="tr('界面密度')"
            data-testid="density-select"
            @update:model-value="setDensityPreference"
          />
        </SettingsRow>
      </SettingsSection>
    </div>
    <div class="settings-col">
      <SettingsSection>
        <SettingsRow
          :title="tr('配色方案')"
          setting="palette"
          stacked
          data-testid="palette-setting"
        >
          <div class="palette-picker" role="radiogroup" :aria-label="tr('配色方案')" data-testid="palette-picker">
            <button
              v-for="(item, index) in PALETTE_OPTIONS"
              :key="item.id"
              type="button"
              role="radio"
              class="palette-chip"
              :class="{ active: store.palette.value === item.id }"
              :aria-checked="store.palette.value === item.id"
              :tabindex="store.palette.value === item.id ? 0 : -1"
              :data-value="item.id"
              :style="{
                '--pv-grad-a': item.grad[0],
                '--pv-grad-b': item.grad[1],
                '--pv-dark-grad-a': item.darkGrad[0],
                '--pv-dark-grad-b': item.darkGrad[1],
                '--pv-brand-a': item.brandTile[0],
                '--pv-brand-c': item.brandTile[2],
                '--pv-dark-brand-a': item.darkBrandTile[0],
                '--pv-dark-brand-c': item.darkBrandTile[2],
              }"
              @click="store.setPalette(item.id)"
              @keydown="movePalette($event, index)"
            >
              <span class="palette-preview" aria-hidden="true">
                <Icon v-if="store.palette.value === item.id" name="check" :size="21" :stroke="2.8" />
              </span>
              <span class="palette-label">{{ item.label }}</span>
            </button>
          </div>
        </SettingsRow>
      </SettingsSection>
    </div>
  </div>
</template>
