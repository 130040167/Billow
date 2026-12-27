<script setup lang="ts">
import { computed, ref } from 'vue'
import Icon from '../../components/Icon.vue'
import Segmented from '../../components/Segmented.vue'
import Toggle from '../../components/Toggle.vue'
import EditorDialog from '../../components/settings/EditorDialog.vue'
import SettingsRow from '../../components/settings/SettingsRow.vue'
import SettingsSection from '../../components/settings/SettingsSection.vue'
import { tr } from '../../lib/i18n'
import { useSettingsSave } from '../../lib/settings/save'
import { useStore } from '../../lib/store'
import { emptySniffPorts, isPortEntry, splitList } from '../../lib/types'

/** Domain sniffing: how the kernel learns which domain a connection belongs to. Shown on the DNS & sniffing page. */
const store = useStore()
const { current, save } = useSettingsSave()
const settings = computed(() => store.snapshot.value.settings)
const config = computed(() => store.snapshot.value.config_values)
const busy = computed(() => Boolean(store.busy.settings))
// ── Sniffer (R33): the switch here, the details in their own editor.
const snifferOn = computed(() => current.value.sniffer ?? config.value.sniffer ?? false)
type OverrideChoice = '' | 'on' | 'off'
const OVERRIDE_CHOICES = computed<{ id: OverrideChoice; label: string; accessibleLabel: string }[]>(() => [
  { id: '', label: tr('按配置'), accessibleLabel: tr('跟随配置') },
  { id: 'on', label: tr('已开启'), accessibleLabel: tr('覆盖') },
  { id: 'off', label: tr('已关闭'), accessibleLabel: tr('不覆盖') },
])
const SNIFF_PORTS = [
  { key: 'http', title: () => tr('HTTP 端口'), config: 'sniff_http_ports' },
  { key: 'tls', title: () => tr('TLS 端口'), config: 'sniff_tls_ports' },
  { key: 'quic', title: () => tr('QUIC 端口'), config: 'sniff_quic_ports' },
] as const
const sniffSaved = computed(() => {
  const s = settings.value
  return { ports: { ...s.sniff_ports }, force: s.sniff_force_domain, skip: s.sniff_skip_domain, override: s.sniff_override_destination }
})
const sniffOverridden = computed(
  () => JSON.stringify(sniffSaved.value) !== JSON.stringify({ ports: emptySniffPorts(), force: null, skip: null, override: null }),
)
const sniffOpen = ref(false)
const sniffText = ref({ http: '', tls: '', quic: '', force: '', skip: '' })
const sniffOverride = ref<OverrideChoice>('')
const sniffError = ref<{ key: keyof typeof sniffSaved.value.ports; message: string } | null>(null)
function openSniff() {
  const value = sniffSaved.value
  sniffText.value = {
    http: (value.ports.http ?? []).join(', '),
    tls: (value.ports.tls ?? []).join(', '),
    quic: (value.ports.quic ?? []).join(', '),
    force: (value.force ?? []).join('\n'),
    skip: (value.skip ?? []).join('\n'),
  }
  sniffOverride.value = value.override == null ? '' : value.override ? 'on' : 'off'
  sniffError.value = null
  sniffOpen.value = true
}
const listOrNull = (items: string[]) => (items.length ? items : null)
const domainLines = (text: string) => listOrNull(text.split(/[\n,，]/).map((item) => item.trim()).filter(Boolean))
const sniffDraft = computed(() => ({
  ports: {
    http: listOrNull(splitList(sniffText.value.http)),
    tls: listOrNull(splitList(sniffText.value.tls)),
    quic: listOrNull(splitList(sniffText.value.quic)),
  },
  force: domainLines(sniffText.value.force),
  skip: domainLines(sniffText.value.skip),
  override: sniffOverride.value === '' ? null : sniffOverride.value === 'on',
}))
const sniffDirty = computed(() => JSON.stringify(sniffDraft.value) !== JSON.stringify(sniffSaved.value))
async function saveSniff() {
  const draft = sniffDraft.value
  for (const field of SNIFF_PORTS) {
    const bad = draft.ports[field.key]?.find((item) => !isPortEntry(item))
    if (bad) {
      sniffError.value = {
        key: field.key,
        message: tr('{0}中的「{1}」无效，请填 1–65535 的端口或“起-止”范围，例如 443 或 8000-9000', { 0: field.title(), 1: bad }),
      }
      return
    }
  }
  sniffError.value = null
  const saved = await save({
    sniff_ports: draft.ports,
    sniff_force_domain: draft.force,
    sniff_skip_domain: draft.skip,
    sniff_override_destination: draft.override,
  })
  if (saved) sniffOpen.value = false
}
</script>

<template>
  <SettingsSection data-testid="sniffer-settings">
    <SettingsRow
      :title="tr('域名嗅探')"
      :description="tr('识别直连 IP 的域名，按域名分流')"
      :badge="settings.sniffer != null ? tr('已覆盖') : undefined"
      setting="sniffer"
    >
      <Toggle :model-value="snifferOn" :busy="busy" :label="tr('域名嗅探')" @update:model-value="(on) => save({ sniffer: on })" />
    </SettingsRow>
    <!-- Details layer on whichever sniffer block is on; while it is off they stay saved but hidden (R33). -->
    <SettingsRow
      v-if="snifferOn"
      nav
      nested
      :title="tr('嗅探选项')"
      :value="sniffOverridden ? tr('已自定义') : tr('跟随配置')"
      setting="sniffer-options"
      data-testid="sniff-advanced"
      @open="openSniff"
    />
  </SettingsSection>

  <EditorDialog
    :open="sniffOpen"
    :title="tr('嗅探选项')"
    :subtitle="tr('留空的项跟随配置文件')"
    :dirty="sniffDirty"
    :saving="busy"
    save-testid="save-sniff"
    cancel-testid="undo-sniff"
    @save="saveSniff"
    @close="sniffOpen = false"
  >
    <div class="form-stack">
      <div class="sniff-ports">
        <label v-for="field in SNIFF_PORTS" :key="field.key" class="field">
          <span>{{ field.key.toUpperCase() }}</span>
          <input
            v-model="sniffText[field.key]"
            class="input mono"
            spellcheck="false"
            :placeholder="config[field.config]?.join(', ') || '—'"
            :aria-invalid="sniffError?.key === field.key || undefined"
            :aria-describedby="sniffError?.key === field.key ? 'sniff-error' : 'sniff-port-help'"
            @input="sniffError = null"
            :aria-label="tr('{0} 嗅探端口', { 0: field.key.toUpperCase() })"
            :data-testid="`sniff-ports-${field.key}`"
          />
        </label>
      </div>
      <p v-if="sniffError" id="sniff-error" class="field-error small" role="alert" data-testid="sniff-error">
        <Icon name="alert" :size="13" /><span>{{ sniffError.message }}</span>
      </p>
      <p v-show="!sniffError" id="sniff-port-help" class="muted small">{{ tr('端口或“起-止”范围，逗号分隔') }}</p>
      <label class="field">
        <span>{{ tr('强制嗅探域名') }}</span>
        <textarea v-model="sniffText.force" class="input list-input mono" rows="2" :placeholder="tr('每行一个')" spellcheck="false" :aria-label="tr('强制嗅探域名')" data-testid="sniff-force-domain" />
        <span v-if="config.sniff_force_domain?.length" class="muted small field-note">{{ tr('配置中为 {0}', { 0: config.sniff_force_domain.join('、') }) }}</span>
      </label>
      <label class="field">
        <span>{{ tr('跳过嗅探域名') }}</span>
        <textarea v-model="sniffText.skip" class="input list-input mono" rows="2" :placeholder="tr('每行一个')" spellcheck="false" :aria-label="tr('跳过嗅探域名')" data-testid="sniff-skip-domain" />
        <span v-if="config.sniff_skip_domain?.length" class="muted small field-note">{{ tr('配置中为 {0}', { 0: config.sniff_skip_domain.join('、') }) }}</span>
      </label>
      <div class="field">
        <span>{{ tr('用嗅探结果覆盖目标') }}</span>
        <Segmented v-model="sniffOverride" block :options="OVERRIDE_CHOICES" size="sm" :label="tr('用嗅探结果覆盖目标')" data-testid="sniff-override" />
        <span class="muted small field-note">
          {{ tr('用嗅探到的域名替换连接的目标地址') }}{{ config.sniff_override_destination == null ? '' : tr(' · 配置中为{0}', { 0: config.sniff_override_destination ? tr('覆盖') : tr('不覆盖') }) }}
        </span>
      </div>
    </div>
  </EditorDialog>
</template>

<style scoped>
.sniff-ports {
  display: grid;
  grid-template-columns: repeat(3, minmax(0, 1fr));
  gap: 8px;
}

.sniff-ports .input {
  padding-inline: 8px;
}
</style>
