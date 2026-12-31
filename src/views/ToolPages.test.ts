import { flushPromises, mount, type VueWrapper } from '@vue/test-utils'
import { afterEach, describe, expect, it, vi } from 'vitest'
import type { Component } from 'vue'
import { createDemoBackend } from '../lib/demo'
import { applyLocale } from '../lib/i18n'
import { createStore, STORE } from '../lib/store'
import type { NavTarget } from '../lib/navigation'
import ConnectionsView from './ConnectionsView.vue'
import LogsView from './LogsView.vue'
import RulesView from './RulesView.vue'

type Store = ReturnType<typeof createStore>

const settle = async (ms = 0) => {
  await new Promise((resolve) => setTimeout(resolve, ms))
  await flushPromises()
}

const mounted: { wrapper: VueWrapper; store: Store }[] = []

afterEach(() => {
  for (const { wrapper, store } of mounted.splice(0)) {
    wrapper.unmount()
    store.stop()
  }
  document.body.innerHTML = ''
  document.documentElement.classList.remove('compact')
  localStorage.clear()
  applyLocale('zh-CN')
})

async function mountPage(view: Component, options: { connected?: boolean; os?: string; compact?: boolean; statistics?: boolean; place?: NavTarget } = {}) {
  const backend = createDemoBackend({ os: options.os, platform: options.os === 'android' ? 'android' : 'desktop', statistics: options.statistics })
  const store = createStore(backend)
  store.start()
  await settle()
  if (options.connected) {
    await store.connect()
    await settle(50)
  }
  if (options.compact) document.documentElement.classList.add('compact')
  if (options.place) store.go(options.place)
  const wrapper = mount(view, {
    props: { compact: Boolean(options.compact) },
    attachTo: document.body,
    global: { provide: { [STORE]: store } },
  })
  mounted.push({ wrapper, store })
  // Tabs of a page load on demand.
  if (options.place) await vi.dynamicImportSettled()
  await settle(200)
  return { wrapper, store, backend }
}

describe('tool pages', () => {
  it('asks for confirmation before closing every connection or clearing logs', async () => {
    const conn = await mountPage(ConnectionsView, { connected: true })
    await settle(100)
    const close = vi.spyOn(conn.backend, 'closeConnections')
    await conn.wrapper.get('[data-testid="page-toolbar-more"]').trigger('click')
    await flushPromises()
    ;(document.body.querySelector('[data-testid="disconnect-all"]') as HTMLElement).click()
    await flushPromises()
    expect(close).not.toHaveBeenCalled()
    expect(document.body.querySelector('[data-testid="confirm-disconnect-all"]')).not.toBeNull()

    const logs = await mountPage(LogsView, { connected: true })
    await settle(50)
    const clearLogs = vi.spyOn(logs.backend, 'clearLogs')
    await logs.wrapper.get('[data-testid="page-toolbar-more"]').trigger('click')
    await flushPromises()
    ;(document.body.querySelector('[data-testid="clear-logs"]') as HTMLElement).click()
    await flushPromises()
    expect(clearLogs).not.toHaveBeenCalled()
    expect(document.body.querySelector('[data-testid="confirm-clear-logs"]')).not.toBeNull()
  })
})

describe('Clash keywords keep their config spelling (R3)', () => {
  const RULES = [
    { kind: 'DomainSuffix', payload: 'kernel.com' },
    { kind: 'DOMAIN-SUFFIX', payload: 'config.com' },
    { kind: 'IPCIDR', payload: '10.0.0.0/8' },
    { kind: 'IPCIDR', payload: '2001:db8::/32' },
    { kind: 'AND', payload: '((Domain,a.com) && (Network,tcp))' },
    { kind: 'ProcessNameWildcard', payload: '*chrome*' },
    { kind: 'VendorThing', payload: 'x' },
    { kind: 'Match', payload: '' },
  ].map((rule, index) => ({ ...rule, proxy: 'DIRECT', hit_count: null, last_hit: null, key: `k${index}`, disabled: false }))

  async function mountRules(compact = false) {
    const page = await mountPage(RulesView, { connected: true, compact })
    page.backend.rules = async () => ({ rules: RULES, error: null, disabled: [] })
    page.wrapper.unmount()
    const mountAgain = async () => {
      const wrapper = mount(RulesView, { props: { compact }, attachTo: document.body, global: { provide: { [STORE]: page.store } } })
      mounted.push({ wrapper, store: page.store })
      await settle(100)
      return wrapper
    }
    return { ...page, wrapper: await mountAgain(), mountAgain }
  }
  const tags = (wrapper: VueWrapper) => wrapper.findAll('[data-testid="rule-kind-tag"]').map((tag) => tag.text())
  const payloads = (wrapper: VueWrapper) => wrapper.findAll('.rule-payload-text').map((el) => el.text())

  it('lists, filters and searches rule types', async () => {
    const { wrapper } = await mountRules()
    expect(tags(wrapper)).toEqual([
      'DOMAIN-SUFFIX', 'DOMAIN-SUFFIX', 'IP-CIDR', 'IP-CIDR6', 'AND', 'PROCESS-NAME-WILDCARD', 'VendorThing', 'MATCH',
    ])
    expect(wrapper.findAll('[data-testid="rule-kind-tag"]')[5]!.attributes('title')).toContain('PROCESS-NAME-WILDCARD')

    const search = wrapper.get('input[data-page-search]')
    for (const query of ['DOMAIN-SUFFIX', 'domainsuffix', '域名后缀']) {
      await search.setValue(query)
      expect(payloads(wrapper)).toEqual(['kernel.com', 'config.com'])
    }
    await search.setValue('')

    await wrapper.get('[data-testid="toggle-rule-filters"]').trigger('click')
    await wrapper.get('[data-testid="rule-kind-filter"]').trigger('click')
    await flushPromises()
    const options = [...document.body.querySelectorAll<HTMLElement>('[role="option"]')]
    const values = options.map((el) => el.dataset.optionValue)
    expect(values.filter((value) => value === 'DOMAIN-SUFFIX')).toHaveLength(1)
    expect(options.map((el) => el.textContent).join()).not.toContain('域名后缀')
    options.find((el) => el.dataset.optionValue === 'DOMAIN-SUFFIX')!.click()
    await flushPromises()
    expect(payloads(wrapper)).toEqual(['kernel.com', 'config.com'])

    // A closed panel still names the active filter and lets it go in one tap.
    await wrapper.get('[data-testid="toggle-rule-filters"]').trigger('click')
    expect(wrapper.find('[data-testid="rule-filter-panel"]').exists()).toBe(false)
    const chips = wrapper.get('[data-testid="rule-active-chips"]')
    expect(chips.text()).toContain('DOMAIN-SUFFIX')
    await chips.get('[data-testid^="rule-active-chip-"]').trigger('click')
    expect(tags(wrapper)).toHaveLength(RULES.length)
  })

  it('copies rules in config syntax and restores the type filter on return', async () => {
    const { wrapper, store, mountAgain } = await mountRules()
    const copy = vi.spyOn(store, 'copyText').mockResolvedValue(undefined as never)
    for (const button of wrapper.findAll('[data-testid="rule-copy"]')) await button.trigger('click')
    expect(copy.mock.calls.map(([text]) => text)).toEqual([
      'DOMAIN-SUFFIX,kernel.com,DIRECT', 'DOMAIN-SUFFIX,config.com,DIRECT', 'IP-CIDR,10.0.0.0/8,DIRECT', 'IP-CIDR6,2001:db8::/32,DIRECT',
      'AND,((DOMAIN,a.com),(NETWORK,tcp)),DIRECT', 'PROCESS-NAME-WILDCARD,*chrome*,DIRECT', 'VendorThing,x,DIRECT', 'MATCH,DIRECT',
    ])

    store.ruleReturn.value = {
      sessionId: store.connectionSessionId.value, profileId: store.snapshot.value.active_id, targetPage: 'resources',
      query: '', kindFilter: 'IP-CIDR6', proxyFilter: 'all', disabledOnly: false, listScrollTop: 0, limit: 1,
      matcherOpen: false, matchTarget: '', matchPort: '', matchProcess: '',
      sort: 'order', matchSrcIp: '', matchNetwork: '', matchResolveDns: false, matchExtraOpen: false, matchResult: null,
    }
    wrapper.unmount()
    expect(payloads(await mountAgain())).toEqual(['2001:db8::/32'])
  })

  it('connections show and copy config syntax but export raw values', async () => {
    localStorage.setItem('billow:conn-visible-cols', JSON.stringify({ rule: true }))
    const { wrapper, store, backend } = await mountPage(ConnectionsView, { connected: true })
    const row = { ...store.snapshot.value.connections[0]!, id: 'v6', rule: 'IPCIDR', rule_payload: '2001:db8::/32' }
    const origin = backend.state.bind(backend)
    backend.state = async () => ({ ...(await origin()), connections: [row], connection_total: 1 })
    await store.refresh()
    await flushPromises()
    const search = wrapper.get('[data-testid="connection-search"]')
    for (const query of ['ip-cidr6', 'IPCIDR', '网段']) {
      await search.setValue(query)
      await flushPromises()
      expect(wrapper.get('[data-testid="connection-row"]').text()).toContain('IP-CIDR6')
    }

    const exported = vi.spyOn(backend, 'exportConnections').mockResolvedValue('/tmp/x')
    for (const type of ['csv', 'json']) {
      await wrapper.get('[data-testid="page-toolbar-more"]').trigger('click')
      await flushPromises()
      document.body.querySelector<HTMLElement>(`[data-testid="export-connections-${type}"]`)!.click()
      await flushPromises()
    }
    expect(exported.mock.calls[0]![1]).toContain(',IPCIDR,2001:db8::/32,')
    expect(JSON.parse(exported.mock.calls[1]![1])[0]).toMatchObject({ rule: 'IPCIDR', rule_payload: '2001:db8::/32' })

    await wrapper.get('[data-testid="connection-row"]').trigger('click')
    await flushPromises()
    expect(document.body.querySelector('.conn-detail-grid')!.textContent).toContain('IP-CIDR6 (2001:db8::/32)')
    const copy = vi.spyOn(store, 'copyText').mockResolvedValue(undefined as never)
    document.body.querySelector<HTMLElement>('[data-testid="copy-connection"]')!.click()
    await flushPromises()
    expect(copy.mock.calls[0]![0]).toContain('规则: IP-CIDR6 (2001:db8::/32)')
  })
})
