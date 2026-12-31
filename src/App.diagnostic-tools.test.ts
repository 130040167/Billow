import { DOMWrapper, flushPromises, mount } from '@vue/test-utils'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { nextTick } from 'vue'
import App from './App.vue'
import { createDemoBackend } from './lib/demo'
import type { NavTarget } from './lib/navigation'
import type { Store } from './lib/store'

async function settle(ms = 1000) {
  await vi.advanceTimersByTimeAsync(ms)
  await flushPromises()
  await nextTick()
}

const mounted: { unmount: () => void }[] = []

async function mountApp(options: Parameters<typeof createDemoBackend>[0] = {}, width = 1200) {
  vi.useFakeTimers()
  const backend = createDemoBackend(options)
  const wrapper = mount(App, { props: { backend, width }, attachTo: document.body })
  mounted.push(wrapper)
  await settle(50)
  return { wrapper, backend }
}

type Wrapper = Awaited<ReturnType<typeof mountApp>>['wrapper']

function storeOf(wrapper: Wrapper): Store {
  return (wrapper.vm as unknown as { store: Store }).store
}

function body() {
  return new DOMWrapper(document.body)
}

async function connect(wrapper: Wrapper) {
  await wrapper.find('[data-testid="power"]').trigger('click')
  await settle(1500)
}

async function openPage(wrapper: Wrapper, page: NavTarget) {
  storeOf(wrapper).go(page)
  await vi.dynamicImportSettled()
  await settle(150)
}

/** Open a page's ··· (or another menu button) and hand back one of its entries. */
async function menuItem(wrapper: Wrapper, item: string, trigger = 'page-toolbar-more') {
  await wrapper.get(`[data-testid="${trigger}"]`).trigger('click')
  await settle(40)
  return body().get(`[role="menu"] [data-testid="${item}"]`)
}

afterEach(() => {
  mounted.splice(0).forEach((wrapper) => wrapper.unmount())
  localStorage.clear()
  document.body.innerHTML = ''
  vi.restoreAllMocks()
  vi.useRealTimers()
})

vi.setConfig({ testTimeout: 40_000 })

describe('Diagnostic tools polish (R1–R5)', () => {

  describe('R2: Rules match tester, RULE-SET penetration, skipped disabled, uncertain & locate highlight', () => {
    it('disables rule matcher when disconnected, validates input, penetrates RULE-SET, shows skipped/uncertain, and highlights located row', async () => {
      const { wrapper } = await mountApp()
      await openPage(wrapper, 'rules')

      // Matching needs a running kernel. The offline view offers connection and top-level custom rules tab.
      expect(wrapper.find('.rules [data-testid="rule-match-toggle"]').exists()).toBe(false)
      expect(wrapper.find('[data-testid="rule-matcher-panel"]').exists()).toBe(false)
      expect(wrapper.find('[data-testid="empty-connect"]').exists()).toBe(true)
      expect(wrapper.find('[data-testid="rules-tab-custom"]').exists()).toBe(true)

      await openPage(wrapper, 'home')
      await connect(wrapper)
      await openPage(wrapper, 'rules')
      await settle(150)

      await wrapper.find('.rules [data-testid="page-toolbar-more"]').trigger('click')
      await settle(20)
      await wrapper.find('[data-testid="rule-match-toggle"]').trigger('click')
      await settle(40)
      expect(wrapper.find('[data-testid="rule-matcher-panel"]').exists()).toBe(true)

      // Invalid port validation shows error without mutating rule list.
      const initialRowCount = wrapper.findAll('[data-testid="rule-row"]').length
      await wrapper.find('[data-testid="rule-match-target"]').setValue('api.github.com')
      await wrapper.find('[data-testid="rule-match-extra-toggle"]').trigger('click')
      await settle(20)
      await wrapper.find('[data-testid="rule-match-port"]').setValue('99999')
      await wrapper.find('[data-testid="rule-match-form"]').trigger('submit')
      await settle(40)
      expect(wrapper.find('[data-testid="rule-match-error"]').exists()).toBe(true)
      expect(wrapper.findAll('[data-testid="rule-row"]').length).toBe(initialRowCount)

      // Valid domain match.
      await wrapper.find('[data-testid="rule-match-port"]').setValue('443')
      await wrapper.find('[data-testid="rule-match-process"]').setValue('curl')
      await wrapper.find('[data-testid="rule-match-form"]').trigger('submit')
      await settle(120)
      expect(wrapper.find('[data-testid="rule-match-error"]').exists()).toBe(false)
      expect(wrapper.find('[data-testid="rule-match-hit"]').exists()).toBe(true)

      // Locate matched rule clears blocking search filter and highlights the row.
      await wrapper.find('[data-testid="rule-toolbar"] input[type="search"]').setValue('no-such-filter-xyz')
      await settle(40)
      expect(wrapper.findAll('[data-testid="rule-row"]')).toHaveLength(0)
      await wrapper.find('[data-testid="rule-match-locate"]').trigger('click')
      await settle(60)
      expect(wrapper.find('[data-rule-highlighted="true"]').exists()).toBe(true)

      // Temporarily disabling the matched rule causes the next match to record it in skipped_disabled.
      const firstHitToggle = wrapper.find('[data-rule-highlighted="true"] [data-testid="rule-toggle"]')
      expect(firstHitToggle.exists()).toBe(true)
      await firstHitToggle.trigger('click')
      await settle(120)
      await wrapper.find('[data-testid="rule-match-form"]').trigger('submit')
      await settle(120)
      expect(wrapper.find('[data-testid="rule-match-skipped"]').exists()).toBe(true)
      expect(wrapper.find('[data-testid="rule-match-skipped"]').text()).toContain('github.com')

      // RULE-SET penetration: site000001.cn penetrates cn-domains (sub_rule) with preceding uncertain (telegram IPCIDR).
      await wrapper.find('[data-testid="rule-match-port"]').setValue('')
      await wrapper.find('[data-testid="rule-match-process"]').setValue('')
      await wrapper.find('[data-testid="rule-match-target"]').setValue('site000001.cn')
      await wrapper.find('[data-testid="rule-match-form"]').trigger('submit')
      await settle(120)
      expect(wrapper.find('[data-testid="rule-match-hit"]').text()).toContain('cn-domains')
      const subRule = wrapper.find('[data-testid="rule-match-sub-rule"]')
      expect(subRule.exists()).toBe(true)
      expect(subRule.text()).toContain('site000001.cn')
      const uncertain = wrapper.find('[data-testid="rule-match-uncertain"]')
      expect(uncertain.exists()).toBe(true)
      expect(uncertain.text()).toContain('telegram')
    })
  })
})

describe('Smart connection diagnostics', () => {

  it('R5/R7: prefills DNS query across pages from Connections detail and switches kernel log level from Logs DBG nudge', async () => {
    const { wrapper, backend } = await mountApp({ stableConnections: 1 })
    await connect(wrapper)
    await openPage(wrapper, 'connections')
    await settle(80)

    // Click first connection row to open desktop non-blocking side inspector and trigger DNS lookup for its host.
    const row = wrapper.get('[data-testid="connection-row"]')
    await row.trigger('click')
    await flushPromises()
    const dnsBtn = body().find('[data-testid="dns-query-conn"]')
    expect(dnsBtn.exists()).toBe(true)
    await dnsBtn.trigger('click')
    await vi.dynamicImportSettled()
    await flushPromises()

    const dnsInput = body().find('[data-testid="dns-query-name"]')
    expect(dnsInput.exists()).toBe(true)
    expect((dnsInput.element as HTMLInputElement).value.trim().length).toBeGreaterThan(0)
    await body().find('.modal-head .icon-btn').trigger('click')
    await flushPromises()

    // Switch to Logs, filter DBG while kernel level is info -> DBG nudge banner appears and one-click switches to debug.
    const setLogLevelSpy = vi.spyOn(backend, 'setRuntimeLogLevel')
    await openPage(wrapper, 'logs')
    await settle(100)
    await (await menuItem(wrapper, 'log-level-debug', 'toggle-log-filters')).trigger('click')
    await flushPromises()
    const enableDebugBtn = wrapper.find('[data-testid="logs-enable-debug"]')
    expect(enableDebugBtn.exists()).toBe(true)
    await enableDebugBtn.trigger('click')
    await settle(200)
    expect(setLogLevelSpy).toHaveBeenCalledWith('debug')
  })
})
