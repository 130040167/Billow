import { flushPromises, mount } from '@vue/test-utils'
import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { createDemoBackend } from '../lib/demo'
import { applyLocale } from '../lib/i18n'
import { createStore, STORE } from '../lib/store'
import type { VisualRule } from '../lib/types'
import VisualRulesModal from './VisualRulesModal.vue'

const cleanups: (() => void)[] = []

afterEach(() => {
  cleanups.splice(0).forEach((stop) => stop())
  document.body.innerHTML = ''
  localStorage.clear()
  applyLocale('zh-CN')
  vi.restoreAllMocks()
})

function find<T extends HTMLElement = HTMLElement>(selector: string): T {
  const el = document.querySelector<T>(selector)
  if (!el) throw new Error(`missing ${selector}`)
  return el
}

async function click(selector: string) {
  find(selector).click()
  await flushPromises()
}

/** Less frequent actions sit in the ··· menu once there are rules. */
async function more(id: string) {
  await click('[data-testid="visual-rules-more"]')
  await click(`[data-testid="${id}"]`)
}

async function setInput(selector: string, value: string) {
  const input = find<HTMLInputElement | HTMLTextAreaElement>(selector)
  input.value = value
  input.dispatchEvent(new Event('input', { bubbles: true }))
  input.dispatchEvent(new Event('change', { bubbles: true }))
  await flushPromises()
}

async function mountModal(options?: {
  rules?: VisualRule[]
  compact?: boolean
  profileId?: string | null
  connected?: boolean
  locale?: 'zh-CN' | 'en'
}) {
  const backend = createDemoBackend({ latin: options?.locale === 'en' })
  const store = createStore(backend)
  await store.start()
  if (options?.connected) {
    await store.connect()
  }
  if (options?.rules?.length) {
    await store.saveVisualRules(options.rules)
  }
  if (options?.locale) {
    applyLocale(options.locale)
  }
  const wrapper = mount(VisualRulesModal, {
    attachTo: document.body,
    props: {
      open: true,
      profileId: options?.profileId ?? 'p1',
      compact: options?.compact ?? false,
    },
    global: { provide: { [STORE]: store } },
  })
  cleanups.push(() => {
    wrapper.unmount()
    store.stop()
  })
  await flushPromises()
  return { backend, store, wrapper }
}

describe('editing instead of repeating a rule (R10)', () => {
  const rule = (id: string, value: string, scope: VisualRule['scope'] = { kind: 'global' }): VisualRule => ({
    id, enabled: true, scope, rule_type: 'DOMAIN-SUFFIX', value, policy: 'DIRECT', no_resolve: false, note: '', position: 'prepend',
  })
  const add = async (value: string) => {
    await click('[data-testid="visual-rules-add-toggle"]')
    await setInput('[data-testid="visual-rule-value"]', value)
    await click('[data-testid="visual-rule-add"]')
  }

  it('offers the existing rule when a new one repeats it', async () => {
    await mountModal({ rules: [rule('a', 'one.test'), rule('b', 'two.test')] })
    await add('two.test')
    expect(find('[data-testid="visual-rule-error"]').textContent).toContain('已存在相同的启用规则')
    // Within one scope a second copy cannot be saved at all.
    expect(document.querySelector('[data-testid="visual-rule-add-anyway"]')).toBeNull()
    await click('[data-testid="visual-rule-edit-existing"]')
    expect(find('[data-testid="visual-rule-form"] h3').textContent).toBe('编辑分流规则')
    expect(find<HTMLInputElement>('[data-testid="visual-rule-value"]').value).toBe('two.test')
    expect(document.activeElement).toBe(find('[data-testid="visual-rule-value"]'))
  })

  it('points out the same rule in the other scope, and still lets a profile differ on purpose', async () => {
    const { store } = await mountModal({ rules: [rule('a', 'one.test', { kind: 'profile', profile_id: 'p1' })] })
    await add('one.test')
    expect(find('[data-testid="visual-rule-error"]').textContent).toContain('「星河云」的规则中已有相同的规则')
    expect(find('[data-testid="visual-rule-edit-existing"]')).toBeTruthy()
    await click('[data-testid="visual-rule-add-anyway"]')
    expect(document.querySelector('[data-testid="visual-rule-form"]')).toBeNull()
    expect(document.querySelectorAll('.vr-row')).toHaveLength(2)
    expect(store.visualRules.value.rules).toHaveLength(1)
  })

  it('falls back to a new rule with a reason when the requested one is gone', async () => {
    const { wrapper } = await mountModal({ rules: [rule('a', 'one.test')] })
    await wrapper.setProps({ edit: { id: 'gone' }, prefill: { value: 'api.one.test' } })
    await flushPromises()
    expect(find('[data-testid="visual-rule-form"] h3').textContent).toBe('添加分流规则')
    expect(find<HTMLInputElement>('[data-testid="visual-rule-value"]').value).toBe('api.one.test')
    expect(find('[data-testid="visual-rule-notice"]').textContent).toContain('已被删除')
  })

  it('keeps the form as a new rule when the edited one is deleted elsewhere', async () => {
    const { wrapper, store } = await mountModal({ rules: [rule('a', 'one.test'), rule('b', 'two.test')] })
    await wrapper.setProps({ embedded: true })
    const [first, second] = store.visualRules.value.rules
    await wrapper.setProps({ edit: { id: first!.id } })
    await flushPromises()
    await store.saveVisualRules([second!])
    await flushPromises()
    expect(find('[data-testid="visual-rule-form"] h3').textContent).toBe('添加分流规则')
    expect(find('[data-testid="visual-rule-notice"]').textContent).toContain('已被删除')
    await setInput('[data-testid="visual-rule-value"]', 'three.test')
    await click('[data-testid="visual-rule-add"]')
    expect(document.querySelectorAll('.vr-row')).toHaveLength(2)
    expect(document.body.textContent).toContain('three.test')
  })

  /** The rule list on its page, with the first rule open for editing and a second place that saves rules. */
  async function editFirst(rules = [rule('a', 'one.test'), rule('b', 'two.test')]) {
    const { wrapper, store } = await mountModal({ rules })
    await wrapper.setProps({ embedded: true })
    await wrapper.setProps({ edit: { id: store.visualRules.value.rules[0]!.id } })
    await flushPromises()
    const elsewhere = async (change: (rules: VisualRule[]) => VisualRule[]) => {
      await store.saveVisualRules(change(store.visualRules.value.rules.map((item) => ({ ...item }))))
      await flushPromises()
    }
    return { store, elsewhere }
  }
  const field = (id: string) => find<HTMLInputElement>(`[data-testid="${id}"]`)
  const save = async (store: Awaited<ReturnType<typeof mountModal>>['store'], done: (rules: VisualRule[]) => boolean) => {
    await click('[data-testid="visual-rules-save"]')
    await vi.waitFor(() => expect(done(store.visualRules.value.rules)).toBe(true))
  }

  it('follows a change made elsewhere while the form is untouched', async () => {
    const { store, elsewhere } = await editFirst()
    await elsewhere(([first, second]) => [{ ...first!, value: 'moved.test', note: '同事改的' }, second!])
    expect(field('visual-rule-value').value).toBe('moved.test')
    expect(field('visual-rule-note').value).toBe('同事改的')
    expect(document.querySelector('[data-testid="visual-rule-notice"]')).toBeNull()

    // Saving one more change keeps what was written elsewhere.
    await setInput('[data-testid="visual-rule-value"]', 'mine.test')
    await click('[data-testid="visual-rule-add"]')
    await save(store, (rules) => rules[0]!.value === 'mine.test')
    expect(store.visualRules.value.rules.map(({ value, note }) => [value, note])).toEqual([['mine.test', '同事改的'], ['two.test', '']])
  })

  it('keeps a changed form when its rule changes elsewhere, says so and lets the user choose', async () => {
    const { store, elsewhere } = await editFirst()
    await setInput('[data-testid="visual-rule-value"]', 'mine.test')
    // Another rule is none of this form's business, and is not lost either.
    await elsewhere(([first, second]) => [first!, { ...second!, note: '另一条' }])
    expect(document.querySelector('[data-testid="visual-rule-notice"]')).toBeNull()

    await elsewhere(([first, second]) => [{ ...first!, policy: 'REJECT' }, second!])
    expect(field('visual-rule-value').value).toBe('mine.test')
    expect(find('[data-testid="visual-rule-notice"]').textContent).toContain('已在别处被修改')
    expect(store.visualRules.value.rules[0]!.policy).toBe('REJECT')

    await click('[data-testid="visual-rule-load-saved"]')
    expect(field('visual-rule-value').value).toBe('one.test')
    expect(find('[data-testid="visual-rule-policy"]').textContent).toContain('REJECT')
    expect(document.querySelector('[data-testid="visual-rule-notice"]')).toBeNull()

    // The other choice: submitting replaces that version, and only that rule.
    await setInput('[data-testid="visual-rule-value"]', 'mine.test')
    await elsewhere(([first, second]) => [{ ...first!, policy: 'DIRECT' }, second!])
    expect(find('[data-testid="visual-rule-notice"]')).toBeTruthy()
    await click('[data-testid="visual-rule-add"]')
    await save(store, (rules) => rules[0]!.value === 'mine.test')
    expect(store.visualRules.value.rules.map(({ value, policy, note }) => [value, policy, note]))
      .toEqual([['mine.test', 'REJECT', ''], ['two.test', 'DIRECT', '另一条']])
  })

  it('turns a changed form into a new rule when its rule is deleted elsewhere, instead of bringing it back', async () => {
    const { store, elsewhere } = await editFirst([{ ...rule('a', 'one.test'), enabled: false }, rule('b', 'two.test')])
    const id = store.visualRules.value.rules[0]!.id
    await setInput('[data-testid="visual-rule-value"]', 'mine.test')
    await elsewhere(([, second]) => [second!])
    expect(find('[data-testid="visual-rule-form"] h3').textContent).toBe('添加分流规则')
    expect(field('visual-rule-value').value).toBe('mine.test')
    expect(find('[data-testid="visual-rule-notice"]').textContent).toContain('已被删除')
    expect(document.querySelectorAll('.vr-row')).toHaveLength(1)

    await click('[data-testid="visual-rule-add"]')
    await save(store, (rules) => rules.length === 2)
    const added = store.visualRules.value.rules.find((item) => item.value === 'mine.test')!
    expect(added.id).not.toBe(id)
    // It was off before, and stays off.
    expect(added.enabled).toBe(false)
  })

  it('says so when the rule changes elsewhere while the list has unsaved changes', async () => {
    const { store, elsewhere } = await editFirst()
    await setInput('[data-testid="visual-rule-value"]', 'mine.test')
    await click('[data-testid="visual-rule-add"]')
    await click('[data-testid="visual-rule-edit-0"]')
    expect(field('visual-rule-value').value).toBe('mine.test')
    await elsewhere(([first, second]) => [{ ...first!, note: '别处' }, second!])
    // The form shows an unsaved version of the rule, so it is not replaced behind the user's back.
    expect(field('visual-rule-value').value).toBe('mine.test')
    await click('[data-testid="visual-rule-load-saved"]')
    expect([field('visual-rule-value').value, field('visual-rule-note').value]).toEqual(['one.test', '别处'])
    expect(store.visualRules.value.rules[0]!.value).toBe('one.test')
  })

  it('asks before a request from elsewhere replaces a form in use', async () => {
    const { wrapper, store } = await mountModal({ rules: [rule('a', 'one.test')] })
    await click('[data-testid="visual-rules-add-toggle"]')
    await setInput('[data-testid="visual-rule-value"]', 'draft.test')
    await wrapper.setProps({ edit: { id: store.visualRules.value.rules[0]!.id } })
    await flushPromises()
    expect(find<HTMLInputElement>('[data-testid="visual-rule-value"]').value).toBe('draft.test')
    expect(document.querySelector('[data-testid="keep-editing"]')).not.toBeNull()
  })
})

describe('VisualRulesModal redesign (R4)', () => {
  it('offers one set of empty-state actions and shows save once there is a rule', async () => {
    const { store } = await mountModal()
    const actions = () => Array.from(find('[data-testid="visual-rules-toolbar"]').querySelectorAll('button'))
      .map(button => button.textContent?.trim())
    expect(actions()).toEqual(['添加规则', '批量导入', '常用模板'])
    expect(document.querySelector('[data-testid="visual-rules-search"]')).toBeNull()
    expect(document.querySelector('[data-testid="visual-rules-save"]')).toBeNull()
    await click('[data-testid="visual-rules-add-toggle"]')
    expect(document.querySelector('[data-testid="visual-rules-empty"]')).toBeNull()
    await setInput('[data-testid="visual-rule-value"]', 'office.example')
    await click('[data-testid="visual-rule-add"]')
    await click('[data-testid="visual-rules-save"]')
    await vi.waitFor(() => expect(store.visualRules.value.rules).toHaveLength(1))
  })

  it('keeps save available after deleting the last stored rule', async () => {
    const { store } = await mountModal({ rules: [{
      id: 'r1', enabled: true, scope: { kind: 'global' }, rule_type: 'DOMAIN-SUFFIX',
      value: 'office.example', policy: 'DIRECT', no_resolve: false, note: '', position: 'prepend',
    }] })
    await click('[data-testid="visual-rule-more-0"]')
    await click('[data-testid="visual-rule-delete-0"]')
    expect(find('[data-testid="visual-rules-empty"]')).toBeTruthy()
    await click('[data-testid="visual-rules-save"]')
    await vi.waitFor(() => expect(store.visualRules.value.rules).toHaveLength(0))
  })

  it('renders grouped Chinese rule types, sets the type from the target, and keeps advanced options folded by default', async () => {
    const { store } = await mountModal()

    // Modal starts clean with all collapsible panels closed
    expect(document.querySelector('[data-testid="visual-rule-form"]')).toBeNull()
    expect(document.querySelector('[data-testid="visual-rules-batch-panel"]')).toBeNull()
    expect(document.querySelector('[data-testid="visual-rules-presets-panel"]')).toBeNull()
    expect(document.querySelector('[data-testid="visual-rules-preview-panel"]')).toBeNull()

    // Open add form -> advanced options folded by default
    await click('[data-testid="visual-rules-add-toggle"]')
    expect(document.querySelector('[data-testid="visual-rule-form"]')).not.toBeNull()
    expect(document.querySelector('[data-testid="visual-rule-advanced-panel"]')).toBeNull()

    // Open grouped Chinese rule type picker -> 4 scenario groups covering all 16 types
    await click('[data-testid="visual-rule-type"]')
    const groups = Array.from(document.querySelectorAll('.vr-type-group-head')).map((el) => el.textContent?.trim())
    expect(groups).toEqual(['域名匹配', 'IP 与地区', '应用与端口', '外部规则集'])
    expect(document.querySelectorAll('[data-testid="visual-rule-type-popover"] [role="option"]')).toHaveLength(16)

    // Filter inside picker by Chinese name
    await setInput('[data-testid="visual-rule-type-search"]', '进程')
    const filteredOpts = Array.from(
      document.querySelectorAll<HTMLElement>('[data-testid="visual-rule-type-popover"] [role="option"]'),
    ).map((el) => el.dataset.optionValue)
    expect(filteredOpts).toEqual(['PROCESS-NAME', 'PROCESS-PATH'])

    await setInput('[data-testid="visual-rule-type-search"]', '')
    await click('[data-testid="visual-rule-type"]')

    // A pasted address becomes its site without another click
    await setInput('[data-testid="visual-rule-value"]', 'https://api.openai.com/v1/responses')
    expect(document.querySelector('[data-testid="visual-rule-smart-hint"]')).toBeNull()
    expect(find<HTMLInputElement>('[data-testid="visual-rule-value"]').value).toBe('api.openai.com')

    // Add rule and verify semantic row (config type + monospace value + semantic tone)
    await click('[data-testid="visual-rule-add"]')
    const firstRow = find('[data-testid="visual-rule-row-0"]')
    expect(firstRow.textContent).toContain('DOMAIN-SUFFIX')
    expect(firstRow.textContent).toContain('api.openai.com')
    expect(firstRow.querySelector('.vr-policy-badge.tone-direct')).not.toBeNull()

    // So does an IP, and typing it neither moves the caret nor adds the mask early
    await click('[data-testid="visual-rules-add-toggle"]')
    const target = find<HTMLInputElement>('[data-testid="visual-rule-value"]')
    target.value = '192.168.10.2'
    target.dispatchEvent(new Event('input', { bubbles: true }))
    await flushPromises()
    expect(target.value).toBe('192.168.10.2')
    expect(find('[data-testid="visual-rule-type-auto"]').textContent).toBe('按匹配值自动判断')
    target.dispatchEvent(new Event('change', { bubbles: true }))
    await flushPromises()
    expect(find('[data-testid="visual-rule-type"]').textContent).toContain('IP-CIDR匹配 IPv4 地址或网段')
    expect(find<HTMLInputElement>('[data-testid="visual-rule-value"]').value).toBe('192.168.10.2/32')
    await click('[data-testid="visual-rule-add"]')

    await click('[data-testid="visual-rules-save"]')
    await vi.waitFor(() => {
      expect(store.visualRules.value.rules.some((r) => r.value === 'api.openai.com')).toBe(true)
      expect(store.visualRules.value.rules.some((r) => r.rule_type === 'IP-CIDR' && r.value === '192.168.10.2/32')).toBe(true)
    })
  })

  it('sets the type from the target until the user picks one (R6)', async () => {
    await mountModal()
    await click('[data-testid="visual-rules-add-toggle"]')
    // Target and policy come first, the type after them
    const order = [...document.querySelectorAll<HTMLElement>('[data-testid="visual-rule-form"] .field')].map((field) =>
      field.querySelector<HTMLElement>('[data-testid^="visual-rule-"]:not([data-testid="visual-rule-type-auto"])')!.dataset.testid)
    expect(order).toEqual(['visual-rule-value', 'visual-rule-policy', 'visual-rule-type'])

    const type = () => find('[data-testid="visual-rule-type"] .vr-type-trigger-code').textContent
    const value = () => find<HTMLInputElement>('[data-testid="visual-rule-value"]').value
    for (const [input, wantedType, wantedValue] of [
      ['1.2.3.4', 'IP-CIDR', '1.2.3.4/32'],
      ['10.0.0.0/8', 'IP-CIDR', '10.0.0.0/8'],
      ['AS13335', 'IP-ASN', '13335'],
      ['2001:db8::1', 'IP-CIDR6', '2001:db8::1/128'],
      ['https://claude.ai/chat', 'DOMAIN-SUFFIX', 'claude.ai'],
    ]) {
      await setInput('[data-testid="visual-rule-value"]', input!)
      expect([type(), value()]).toEqual([wantedType, wantedValue])
    }

    // Tidying drops the AS prefix; correcting the number that is left keeps the type
    await setInput('[data-testid="visual-rule-value"]', 'AS13335')
    await setInput('[data-testid="visual-rule-value"]', '15169')
    expect([type(), value()]).toEqual(['IP-ASN', '15169'])
    await setInput('[data-testid="visual-rule-value"]', '')
    await setInput('[data-testid="visual-rule-value"]', '4134')
    expect([type(), value()]).toEqual(['IP-ASN', '4134'])
    // Anything else is judged afresh
    await setInput('[data-testid="visual-rule-value"]', 'claude.ai')
    expect([type(), value()]).toEqual(['DOMAIN-SUFFIX', 'claude.ai'])

    // The user's own choice stays, whatever is typed next
    await click('[data-testid="visual-rule-type"]')
    await click('[role="option"][data-option-value="DOMAIN-KEYWORD"]')
    await setInput('[data-testid="visual-rule-value"]', '5.6.7.8')
    expect([type(), value()]).toEqual(['DOMAIN-KEYWORD', '5.6.7.8'])
    expect(document.querySelector('[data-testid="visual-rule-type-auto"]')).toBeNull()
    expect(find('[data-testid="visual-rule-smart-hint"]').textContent).toContain('IP-CIDR')
  })

  it('enforces mutually exclusive panels and parses batch paste import with duplicate and invalid feedback', async () => {
    const existing: VisualRule[] = [
      {
        id: 'vr1',
        enabled: true,
        scope: { kind: 'global' },
        rule_type: 'DOMAIN-SUFFIX',
        value: 'existing.example',
        policy: 'DIRECT',
        no_resolve: false,
        note: '',
        position: 'prepend',
      },
    ]
    await mountModal({ rules: existing })

    await click('[data-testid="visual-rules-add-toggle"]')
    expect(document.querySelector('[data-testid="visual-rule-form"]')).not.toBeNull()

    // A panel takes the toolbar's place and its back button brings it back
    expect(document.querySelector('[data-testid="visual-rules-toolbar"]')).toBeNull()
    expect(document.activeElement).toBe(find('[data-testid="visual-rule-value"]'))
    await click('[data-testid="visual-rule-cancel-edit"]')
    expect(document.querySelector('[data-testid="visual-rule-form"]')).toBeNull()
    expect(document.activeElement).toBe(find('[data-testid="visual-rules-add-toggle"]'))

    await more('visual-rules-batch-toggle')
    expect(document.querySelector('[data-testid="visual-rules-toolbar"]')).toBeNull()
    expect(document.querySelector('[data-testid="visual-rules-batch-panel"]')).not.toBeNull()

    await setInput(
      '[data-testid="visual-rules-batch-input"]',
      [
        '# batch list',
        'https://github.com/billow',
        '10.0.0.0/8',
        'DOMAIN-KEYWORD,ads,REJECT',
        'existing.example',
        'bad line with spaces',
      ].join('\n'),
    )

    const summary = find('[data-testid="visual-rules-batch-summary"]').textContent ?? ''
    expect(summary).toContain('可导入 3 条')
    expect(summary).toContain('跳过重复 1 条')
    expect(summary).toContain('无效 1 行')
    expect(find('[data-testid="visual-rules-batch-issues"]').textContent).toContain('bad line with spaces')

    await click('[data-testid="visual-rules-batch-submit"]')
    expect(document.querySelector('[data-testid="visual-rules-batch-panel"]')).toBeNull()
    expect(document.querySelectorAll('[data-testid^="visual-rule-row-"]')).toHaveLength(4)

    await more('visual-rules-presets-toggle')
    expect(document.querySelector('[data-testid="visual-rules-presets-panel"]')).not.toBeNull()
    await click('[data-testid="visual-rules-presets-panel"] [data-panel-back]')
    await more('visual-rules-preview-toggle')
    expect(document.querySelector('[data-testid="visual-rules-presets-panel"]')).toBeNull()
    expect(document.querySelector('[data-testid="visual-rules-preview-panel"]')).not.toBeNull()
  })

  it('supports keyword, scope, status, and policy filters plus multi-select bulk actions', async () => {
    const seed: VisualRule[] = [
      {
        id: 'vr1',
        enabled: true,
        scope: { kind: 'global' },
        rule_type: 'DOMAIN-SUFFIX',
        value: 'openai.com',
        policy: '节点选择',
        no_resolve: false,
        note: 'AI service',
        position: 'prepend',
      },
      {
        id: 'vr2',
        enabled: false,
        scope: { kind: 'profile', profile_id: 'p1' },
        rule_type: 'IP-CIDR',
        value: '192.168.0.0/16',
        policy: 'DIRECT',
        no_resolve: true,
        note: 'LAN',
        position: 'prepend',
      },
      {
        id: 'vr3',
        enabled: true,
        scope: { kind: 'global' },
        rule_type: 'DOMAIN-KEYWORD',
        value: 'adservice',
        policy: 'REJECT',
        no_resolve: false,
        note: 'Ad block',
        position: 'before_match',
      },
    ]
    await mountModal({ rules: seed })

    // Keyword search matches note & Chinese type label
    await setInput('[data-testid="visual-rules-search"]', 'AI service')
    expect(document.querySelectorAll('[data-testid^="visual-rule-row-"]')).toHaveLength(1)
    expect(find('[data-testid="visual-rule-row-0"]').textContent).toContain('openai.com')

    await setInput('[data-testid="visual-rules-search"]', 'IPv4 网段')
    expect(document.querySelectorAll('[data-testid^="visual-rule-row-"]')).toHaveLength(1)
    expect(find('[data-testid="visual-rule-row-1"]').textContent).toContain('192.168.0.0/16')

    // Filters stay folded until asked for
    expect(document.querySelector('[data-testid="visual-rules-filter-bar"]')).toBeNull()
    await click('[data-testid="visual-rules-filter-toggle"]')
    await click('[data-testid="visual-rules-reset-filters"]')
    expect(document.querySelectorAll('[data-testid^="visual-rule-row-"]')).toHaveLength(3)

    // Filter by status (disabled)
    await click('[data-testid="visual-rules-status-filter"]')
    await click('[role="option"][data-option-value="disabled"]')
    expect(find('[data-testid="visual-rules-filter-toggle"]').textContent).toContain('1')
    expect(document.querySelectorAll('[data-testid^="visual-rule-row-"]')).toHaveLength(1)
    await click('[data-testid="visual-rules-reset-filters"]')

    // Filter by policy (REJECT)
    await click('[data-testid="visual-rules-policy-filter"]')
    await click('[role="option"][data-option-value="REJECT"]')
    expect(document.querySelectorAll('[data-testid^="visual-rule-row-"]')).toHaveLength(1)
    await click('[data-testid="visual-rules-reset-filters"]')

    // Multi-select bulk actions: select all -> disable -> enable -> change policy -> delete one
    await more('visual-rules-select-mode')
    expect(find('[data-testid="visual-rules-bulk-bar"]')).toBeTruthy()
    await click('[data-testid="visual-rules-select-all"]')
    expect(find('[data-testid="visual-rules-bulk-bar"]').textContent).toContain('已选 3 条')

    await click('[data-testid="visual-rules-bulk-disable"]')
    expect(document.querySelectorAll('.vr-row.disabled')).toHaveLength(3)

    await click('[data-testid="visual-rules-bulk-enable"]')
    expect(document.querySelectorAll('.vr-row.disabled')).toHaveLength(0)

    await click('[data-testid="visual-rules-bulk-policy"]')
    await click('[role="option"][data-option-value="DIRECT"]')
    await click('[data-testid="visual-rules-bulk-policy-apply"]')
    const badges = Array.from(document.querySelectorAll('.vr-policy-badge')).map((el) => el.textContent?.trim())
    expect(badges).toEqual(['DIRECT', 'DIRECT', 'DIRECT'])

    // Uncheck all, then select only row 0 and bulk delete
    await click('[data-testid="visual-rules-select-all"]')
    await click('[data-testid="visual-rule-select-0"]')
    await click('[data-testid="visual-rules-bulk-delete"]')
    expect(document.querySelectorAll('[data-testid^="visual-rule-row-"]')).toHaveLength(2)
    await click('[data-testid="visual-rules-select-done"]')
    expect(document.querySelector('[data-testid="visual-rules-bulk-bar"]')).toBeNull()
  })

  it('provides inline missing-policy quick-fix and renders grouped prepend / before_match preview', async () => {
    const seed: VisualRule[] = [
      {
        id: 'vr-bad',
        enabled: true,
        scope: { kind: 'global' },
        rule_type: 'DOMAIN-SUFFIX',
        value: 'broken.example',
        policy: 'DeletedGroup',
        no_resolve: false,
        note: '',
        position: 'prepend',
      },
      {
        id: 'vr-bm',
        enabled: true,
        scope: { kind: 'profile', profile_id: 'p1' },
        rule_type: 'DOMAIN-SUFFIX',
        value: 'fallback.example',
        policy: 'DIRECT',
        no_resolve: false,
        note: '',
        position: 'before_match',
      },
    ]
    await mountModal({ rules: seed })

    // Warning banner + row inline quick-fix selector appear
    expect(find('[data-testid="visual-rules-missing-warning"]')).toBeTruthy()
    expect(find('[data-testid="visual-rule-warning-0"]')).toBeTruthy()

    // Quick-fix policy in place to DIRECT -> warning clears immediately
    await click('[data-testid="visual-rule-quickfix-0"]')
    await click('[role="option"][data-option-value="DIRECT"]')
    expect(document.querySelector('[data-testid="visual-rule-warning-0"]')).toBeNull()
    expect(document.querySelector('[data-testid="visual-rules-missing-warning"]')).toBeNull()

    // Open preview -> both prepend and before_match sections render separately
    await more('visual-rules-preview-toggle')
    await vi.waitFor(() => {
      expect(document.querySelector('[data-testid="visual-rules-preview-prepend"]')).not.toBeNull()
      expect(document.querySelector('[data-testid="visual-rules-preview-before-match"]')).not.toBeNull()
    })
    expect(find('[data-testid="visual-rules-preview-prepend"]').textContent).toContain(
      'DOMAIN-SUFFIX,broken.example,DIRECT',
    )
    expect(find('[data-testid="visual-rules-preview-before-match"]').textContent).toContain(
      'DOMAIN-SUFFIX,fallback.example,DIRECT',
    )
  })

  it('works cleanly in compact mobile sheet mode and renders English without stray CJK', async () => {
    const seed: VisualRule[] = [
      {
        id: 'vr-compact',
        enabled: true,
        scope: { kind: 'global' },
        rule_type: 'DOMAIN-SUFFIX',
        value: 'example.com',
        policy: 'DIRECT',
        no_resolve: false,
        note: '',
        position: 'prepend',
      },
    ]
    await mountModal({ rules: seed, compact: true, locale: 'en' })

    const modalEl = find('[data-testid="visual-rules-modal"]')
    expect(modalEl.textContent).not.toMatch(/[\u3400-\u9fff]/)
    await click('[data-testid="visual-rules-filter-toggle"]')
    expect(find('[data-testid="visual-rules-scope-filter"]').classList.contains('scrollable')).toBe(true)

    await click('[data-testid="visual-rules-add-toggle"]')
    await click('[data-testid="visual-rule-advanced-toggle"]')
    expect(find('[data-testid="visual-rule-scope"]').classList.contains('scrollable')).toBe(true)
    const positionSeg = find('[data-testid="visual-rule-position"]')
    expect(positionSeg.classList.contains('scrollable')).toBe(true)
    const positionLabels = Array.from(positionSeg.querySelectorAll('.segment')).map((el) => el.textContent?.trim())
    expect(positionLabels).toEqual(['Prepend', 'Before MATCH'])

    await click('[data-testid="visual-rule-type"]')
    // Compact mode renders grouped rule type options inside a sheet modal
    expect(document.querySelectorAll('[role="option"]').length).toBeGreaterThanOrEqual(16)
    expect(document.body.textContent).not.toMatch(/[\u3400-\u9fff]/)
    await click('[role="option"][data-option-value="DOMAIN-SUFFIX"]')

    await click('[data-testid="visual-rule-cancel-edit"]')
    await more('visual-rules-batch-toggle')
    expect(find('[data-testid="visual-rules-batch-scope"]').classList.contains('scrollable')).toBe(true)
    expect(find('[data-testid="visual-rules-batch-position"]').classList.contains('scrollable')).toBe(true)
  })

  it('preserves explicit no-resolve semantics when auto-filling pasted IP-CIDR standard rules and keeps manual IP-CIDR default-on', async () => {
    const { store } = await mountModal()

    // 1. Pasting IP-CIDR standard rule without no-resolve keeps no_resolve === false
    await click('[data-testid="visual-rules-add-toggle"]')
    await setInput('[data-testid="visual-rule-value"]', 'IP-CIDR,1.2.3.4/32,DIRECT')
    await click('[data-testid="visual-rule-smart-apply"]')
    await click('[data-testid="visual-rule-advanced-toggle"]')
    const desktopPosSeg = find('[data-testid="visual-rule-position"]')
    expect(desktopPosSeg.classList.contains('scrollable')).toBe(true)
    expect(Array.from(desktopPosSeg.querySelectorAll('.segment')).map((el) => el.textContent?.trim())).toEqual([
      '前置（订阅规则之前）',
      '兜底前（MATCH / FINAL 之前）',
    ])
    expect(find('[data-testid="visual-rule-no-resolve"]').getAttribute('aria-checked')).toBe('false')
    await click('[data-testid="visual-rule-add"]')

    // 2. Pasting IP-CIDR6 standard rule WITH no-resolve sets no_resolve === true
    await click('[data-testid="visual-rules-add-toggle"]')
    await setInput('[data-testid="visual-rule-value"]', 'IP-CIDR6,2001:db8::/32,DIRECT,no-resolve')
    await click('[data-testid="visual-rule-smart-apply"]')
    await click('[data-testid="visual-rule-advanced-toggle"]')
    expect(find('[data-testid="visual-rule-no-resolve"]').getAttribute('aria-checked')).toBe('true')
    await click('[data-testid="visual-rule-add"]')

    // 3. Manually picking IP-CIDR from the type picker in new-rule mode still defaults no_resolve to true
    await click('[data-testid="visual-rules-add-toggle"]')
    await click('[data-testid="visual-rule-type"]')
    await click('[role="option"][data-option-value="IP-CIDR"]')
    await setInput('[data-testid="visual-rule-value"]', '10.20.0.0/16')
    await click('[data-testid="visual-rule-advanced-toggle"]')
    expect(find('[data-testid="visual-rule-no-resolve"]').getAttribute('aria-checked')).toBe('true')
    await click('[data-testid="visual-rule-add"]')

    await click('[data-testid="visual-rules-save"]')
    await vi.waitFor(() => {
      const r1 = store.visualRules.value.rules.find((r) => r.value === '1.2.3.4/32')
      const r2 = store.visualRules.value.rules.find((r) => r.value === '2001:db8::/32')
      const r3 = store.visualRules.value.rules.find((r) => r.value === '10.20.0.0/16')
      expect(r1?.rule_type).toBe('IP-CIDR')
      expect(r1?.no_resolve).toBe(false)
      expect(r2?.rule_type).toBe('IP-CIDR6')
      expect(r2?.no_resolve).toBe(true)
      expect(r3?.rule_type).toBe('IP-CIDR')
      expect(r3?.no_resolve).toBe(true)
    })
  })

  it('auto-expands advanced options when editing before_match rules, protects unsaved edits on close, and skips duplicate conflicts on bulk enable', async () => {
    const seed: VisualRule[] = [
      {
        id: 'vr-enabled',
        enabled: true,
        scope: { kind: 'global' },
        rule_type: 'DOMAIN-SUFFIX',
        value: 'dup.example',
        policy: 'DIRECT',
        no_resolve: false,
        note: '',
        position: 'prepend',
      },
      {
        id: 'vr-disabled-dup',
        enabled: false,
        scope: { kind: 'global' },
        rule_type: 'DOMAIN-SUFFIX',
        value: 'dup.example',
        policy: 'REJECT',
        no_resolve: false,
        note: '',
        position: 'before_match',
      },
    ]
    const { wrapper } = await mountModal({ rules: seed })

    // Editing a before_match rule auto-expands advanced options
    await click('[data-testid="visual-rule-edit-1"]')
    expect(document.querySelector('[data-testid="visual-rule-advanced-panel"]')).not.toBeNull()
    await click('[data-testid="visual-rule-cancel-edit"]')

    // Bulk enable skips same-scope duplicate conflict and surfaces inline error
    await more('visual-rules-select-mode')
    await click('[data-testid="visual-rule-select-1"]')
    await click('[data-testid="visual-rules-bulk-enable"]')
    expect(find('[data-testid="visual-rule-error"]').textContent).toContain('重复规则')
    expect(document.querySelector('[data-testid="visual-rule-row-1"]')?.classList.contains('disabled')).toBe(true)

    // Make an unsaved edit and attempt to close -> discard confirmation modal intercepts
    await click('[data-testid="visual-rules-select-done"]')
    await more('visual-rules-presets-toggle')
    await click('[data-testid="visual-rule-preset-cn-ip-direct"]')
    find<HTMLButtonElement>('.modal-head .icon-btn').click()
    await flushPromises()
    expect(document.querySelector('[data-testid="discard-visual-rules"]')).not.toBeNull()
    await click('[data-testid="discard-visual-rules"]')
    expect(wrapper.emitted('close')).toBeTruthy()
  })

  it('keeps the note folded with the other options until there is one, and unfolds it when editing', async () => {
    await mountModal()
    await click('[data-testid="visual-rules-add-toggle"]')
    expect(document.querySelector('[data-testid="visual-rule-note"]')).toBeNull()
    await setInput('[data-testid="visual-rule-value"]', 'office.example')
    await click('[data-testid="visual-rule-advanced-toggle"]')
    await setInput('[data-testid="visual-rule-note"]', 'Office')
    await click('[data-testid="visual-rule-add"]')
    await click('[data-testid="visual-rule-edit-0"]')
    expect(find<HTMLInputElement>('[data-testid="visual-rule-note"]').value).toBe('Office')
    // Never two filled buttons: the footer saves, the panel only adds.
    expect(document.querySelectorAll('.modal .btn.primary')).toHaveLength(1)
  })

  it('supports embedded full-page workspace mode with a leave guard (R4)', async () => {
    const backend = createDemoBackend()
    const store = createStore(backend)
    await store.start()
    const wrapper = mount(VisualRulesModal, {
      attachTo: document.body,
      props: {
        open: true,
        embedded: true,
        profileId: 'p1',
      },
      global: { provide: { [STORE]: store } },
    })
    cleanups.push(() => {
      wrapper.unmount()
      store.stop()
    })
    await flushPromises()

    // Embedded renders inline card workspace with no outer modal dialog
    expect(document.querySelector('[data-testid="visual-rules-workspace"]')).not.toBeNull()
    expect(document.querySelector('[role="dialog"]')).toBeNull()
    const vm = wrapper.vm as unknown as { isDirty: boolean; requestLeave: (cb: () => void) => boolean }
    expect(vm.isDirty).toBe(false)

    // Add a draft rule -> becomes dirty, save keeps workspace mounted and clears isDirty
    await click('[data-testid="visual-rules-add-toggle"]')
    await setInput('[data-testid="visual-rule-value"]', 'embed.example')
    await click('[data-testid="visual-rule-add"]')
    expect(vm.isDirty).toBe(true)

    // requestLeave intercepts while dirty, cancelling keeps draft, confirming discards and invokes callback
    const proceed = vi.fn()
    expect(vm.requestLeave(proceed)).toBe(false)
    await flushPromises()
    expect(document.querySelector('[data-testid="discard-visual-rules"]')).not.toBeNull()
    // Cancel discard -> stays dirty
    document.querySelector<HTMLButtonElement>('[role="dialog"] .modal-foot .btn.ghost')!.click()
    await flushPromises()
    expect(proceed).not.toHaveBeenCalled()
    expect(vm.isDirty).toBe(true)

    // Save persists rules without closing embedded workspace and clears isDirty
    await click('[data-testid="visual-rules-save"]')
    await vi.waitFor(() => expect(store.visualRules.value.rules.some((r) => r.value === 'embed.example')).toBe(true))
    expect(document.querySelector('[data-testid="visual-rules-workspace"]')).not.toBeNull()
    expect(vm.isDirty).toBe(false)

    // Discarding drops the draft and goes on to where the user was heading
    await click('[data-testid="visual-rules-add-toggle"]')
    await setInput('[data-testid="visual-rule-value"]', 'unsaved.example')
    expect(vm.isDirty).toBe(true)
    expect(vm.requestLeave(proceed)).toBe(false)
    await flushPromises()
    await click('[data-testid="discard-visual-rules"]')
    expect(proceed).toHaveBeenCalledTimes(1)
    expect(vm.isDirty).toBe(false)
  })

  it('asks before a page change or a tray jump drops unsaved rules, and lets a jump made while saving wait for the result', async () => {
    const backend = createDemoBackend()
    const store = createStore(backend)
    await store.start()
    store.go('rules')
    const wrapper = mount(VisualRulesModal, {
      attachTo: document.body,
      props: { open: true, embedded: true, profileId: 'p1' },
      global: { provide: { [STORE]: store } },
    })
    cleanups.push(() => {
      wrapper.unmount()
      store.stop()
    })
    await flushPromises()
    const draft = async (value: string) => {
      await click('[data-testid="visual-rules-add-toggle"]')
      await setInput('[data-testid="visual-rule-value"]', value)
      await click('[data-testid="visual-rule-add"]')
    }

    await draft('kept.example')
    store.go('proxies')
    await flushPromises()
    expect(store.page.value).toBe('rules')
    await click('[data-testid="keep-editing"]')
    expect(store.page.value).toBe('rules')

    const save = backend.saveVisualRules.bind(backend)
    let release!: () => void
    vi.spyOn(backend, 'saveVisualRules').mockImplementationOnce(async (rules) => {
      await new Promise<void>((resolve) => { release = resolve })
      return save(rules)
    })
    await click('[data-testid="visual-rules-save"]')
    store.go('proxies')
    await flushPromises()
    expect(store.page.value).toBe('rules')
    release()
    await vi.waitFor(() => expect(store.page.value).toBe('proxies'))
    expect(store.visualRules.value.rules.some((rule) => rule.value === 'kept.example')).toBe(true)
    expect(document.querySelector('[data-testid="discard-visual-rules"]')).toBeNull()

    // A failed save still has something to lose, so the same jump asks.
    store.go('rules')
    await flushPromises()
    await draft('failed.example')
    vi.spyOn(backend, 'saveVisualRules').mockRejectedValueOnce(new Error('磁盘已满'))
    await click('[data-testid="visual-rules-save"]')
    store.go('proxies')
    await vi.waitFor(() => expect(document.querySelector('[data-testid="discard-visual-rules"]')).not.toBeNull())
    expect(store.page.value).toBe('rules')
    await click('[data-testid="discard-visual-rules"]')
    await vi.waitFor(() => expect(store.page.value).toBe('proxies'))
  })

  it('scopes embedded PanelShell footer styles with :deep() and clears mobile dock and soft keyboard (R4)', async () => {
    const backend = createDemoBackend()
    const store = createStore(backend)
    await store.start()
    const wrapper = mount(VisualRulesModal, {
      attachTo: document.body,
      props: { open: true, embedded: true, profileId: 'p1' },
      global: { provide: { [STORE]: store } },
    })
    cleanups.push(() => {
      wrapper.unmount()
      store.stop()
    })
    await flushPromises()

    // Add a draft rule so the sticky embedded footer renders
    await click('[data-testid="visual-rules-add-toggle"]')
    await setInput('[data-testid="visual-rule-value"]', 'sticky-footer.example')
    await click('[data-testid="visual-rule-add"]')

    const workspace = find('[data-testid="visual-rules-workspace"]')
    const scopeAttr = Array.from(workspace.attributes).find((attr) => attr.name.startsWith('data-v-'))?.name
    expect(scopeAttr).toBeTruthy()
    const footer = workspace.querySelector('.vr-embed-footer')
    expect(footer).not.toBeNull()
    expect(footer!.matches(`[${scopeAttr}] .vr-embed-footer`)).toBe(true)

    const vrSource = readFileSync(resolve(process.cwd(), 'src/components/VisualRulesModal.vue'), 'utf8')
    expect(vrSource).toContain(':deep(.vr-embed-footer)')
    expect(vrSource).toMatch(/:global\(\.compact \.vr-workspace \.vr-embed-footer\)\s*\{[^}]*bottom:\s*var\(--dock-clearance\)/)
    expect(vrSource).toMatch(
      /:global\(html\[data-keyboard\] \.compact \.vr-workspace \.vr-embed-footer\)\s*\{[^}]*bottom:\s*var\(--ime-lift,\s*0px\)/,
    )

    const ovSource = readFileSync(resolve(process.cwd(), 'src/components/OverrideLibraryModal.vue'), 'utf8')
    expect(ovSource).toContain(':deep(.ov-embed-head)')
    expect(ovSource).toContain(':deep(.ov-embed-title)')
    expect(ovSource).toContain(':deep(.ov-embed-footer)')
    expect(ovSource).toMatch(/:global\(\.compact \.ov-workspace \.ov-embed-footer\)\s*\{[^}]*bottom:\s*var\(--dock-clearance\)/)
    expect(ovSource).toMatch(
      /:global\(html\[data-keyboard\] \.compact \.ov-workspace \.ov-embed-footer\)\s*\{[^}]*bottom:\s*var\(--ime-lift,\s*0px\)/,
    )
  })
})
