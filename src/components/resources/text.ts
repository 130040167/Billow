import type { Store } from '../../lib/store'
import { tr } from '../../lib/i18n'
import { LANDING_GROUP_NAME, type ProviderRow } from '../../lib/types'
import type { SelectOption } from '../SelectField.vue'

/** MrsRule → MRS, YamlRule → YAML: the file format named the way configs write it. */
export const ruleFormat = (row: ProviderRow) => row.format.replace(/Rule$/, '').toUpperCase()

export const MANUAL_POLICY = '__manual__'

export const manualGroups = (store: Store) =>
  store.nodeCatalog.value.filter((group) => !group.hidden && group.name !== 'GLOBAL')

/** The group new rules go to by default. */
export function primaryGroup(store: Store): string | null {
  const groups = manualGroups(store)
  return groups.find((group) => group.kind === 'manual' && group.name !== LANDING_GROUP_NAME)?.name ?? groups[0]?.name ?? null
}

/** Policies a rule set can point at. A saved one that is gone from the profile stays selectable. */
export function policyOptions(store: Store, currentValue?: string, includeManual = false): SelectOption[] {
  const options: SelectOption[] = [
    { value: 'DIRECT', label: 'DIRECT', hint: tr('直连'), icon: 'zap' },
    { value: 'REJECT', label: 'REJECT', hint: tr('拦截'), icon: 'shield' },
    { value: 'REJECT-DROP', label: 'REJECT-DROP', hint: tr('静默丢弃'), icon: 'shield' },
    { value: 'PASS', label: 'PASS', hint: tr('跳过匹配'), icon: 'arrow-right' },
  ]
  const has = (value: string) => options.some((option) => option.value === value)
  const groups = manualGroups(store)
  for (const group of groups) {
    if (!has(group.name)) {
      options.push({ value: group.name, label: group.name, hint: tr('代理组'), groupIcon: group.icon, groupType: group.group_type || 'select' })
    }
  }
  if (!groups.length) options.push({ value: 'PROXY', label: 'PROXY', hint: tr('默认代理组'), icon: 'globe' })
  const current = currentValue?.trim()
  if (current && !has(current)) options.push({ value: current, label: current, hint: tr('自定义'), icon: 'edit' })
  if (includeManual) options.push({ value: MANUAL_POLICY, label: tr('手动输入策略名…'), icon: 'edit' })
  return options
}

export function isHttpUrl(raw: string): boolean {
  const trimmed = raw.trim()
  if (!trimmed || /\s/.test(trimmed)) return false
  try {
    const parsed = new URL(trimmed)
    return (parsed.protocol === 'http:' || parsed.protocol === 'https:') && Boolean(parsed.hostname)
  } catch {
    return false
  }
}

/** Policies a custom rule can point at. */
export function rulePolicyOptions(store: Store): SelectOption[] {
  const seen = new Set<string>()
  const options: SelectOption[] = [
    { value: 'DIRECT', label: 'DIRECT', hint: tr('直连'), icon: 'zap' },
    { value: 'REJECT', label: 'REJECT', hint: tr('拦截'), icon: 'shield' },
    { value: 'REJECT-DROP', label: 'REJECT-DROP', hint: tr('静默丢弃'), icon: 'shield' },
    { value: 'PASS', label: 'PASS', hint: tr('跳过匹配'), icon: 'arrow-right' },
  ]
  for (const opt of options) seen.add(String(opt.value))
  for (const group of store.nodeCatalog.value) {
    if (group.hidden || seen.has(group.name)) continue
    seen.add(group.name)
    options.push({
      value: group.name,
      label: group.name,
      hint: tr('代理组'),
      groupIcon: group.icon,
      groupType: group.group_type || 'select',
    })
  }
  if (store.enabledCustomNodes.value.length > 0 && !seen.has(LANDING_GROUP_NAME)) {
    seen.add(LANDING_GROUP_NAME)
    options.push({ value: LANDING_GROUP_NAME, label: LANDING_GROUP_NAME, hint: tr('自建'), icon: 'layers' })
  }
  return options
}
