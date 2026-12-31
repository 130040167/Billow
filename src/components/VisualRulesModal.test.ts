import { flushPromises, mount } from '@vue/test-utils'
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
})

describe('VisualRulesModal redesign (R4)', () => {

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
})
