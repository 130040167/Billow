import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'
import { flushPromises, mount, type VueWrapper } from '@vue/test-utils'
import { afterEach, describe, expect, it, vi } from 'vitest'
import type { Component } from 'vue'
import { createDemoBackend } from '../lib/demo'
import { applyLocale } from '../lib/i18n'
import { createStore, STORE } from '../lib/store'
import { addBandwidthResult, lastLeakCheck, saveServiceCheck } from '../lib/toolResults'
import { normalizeBandwidthTestResult } from '../lib/types'
import AppsView from './AppsView.vue'
import ConnectionsView from './ConnectionsView.vue'
import LogsView from './LogsView.vue'
import ResourcesView from './ResourcesView.vue'
import RulesView from './RulesView.vue'
import ToolsView from './ToolsView.vue'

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

async function mountPage(view: Component, options: { connected?: boolean; os?: string; compact?: boolean; statistics?: boolean } = {}) {
  const backend = createDemoBackend({ os: options.os, platform: options.os === 'android' ? 'android' : 'desktop', statistics: options.statistics })
  const store = createStore(backend)
  store.start()
  await settle()
  if (options.connected) {
    await store.connect()
    await settle(50)
  }
  if (options.compact) document.documentElement.classList.add('compact')
  const wrapper = mount(view, {
    props: { compact: Boolean(options.compact) },
    attachTo: document.body,
    global: { provide: { [STORE]: store } },
  })
  mounted.push({ wrapper, store })
  await settle(200)
  return { wrapper, store, backend }
}

const PAGES: { name: string; view: Component; title: string; os?: string; menu: boolean }[] = [
  { name: 'connections', view: ConnectionsView, title: '连接', menu: true },
  { name: 'rules', view: RulesView, title: '规则', menu: true },
  { name: 'resources', view: ResourcesView, title: '资源', menu: true },
  { name: 'logs', view: LogsView, title: '日志', menu: true },
  { name: 'apps', view: AppsView, title: '应用访问控制', os: 'android', menu: true },
]

describe('tool pages share one large title + PageToolbar structure (R6)', () => {
  for (const page of PAGES) {
    for (const compact of [false, true]) {
      it(`${page.name} (${compact ? 'phone' : 'desktop'}) renders the large title, shared toolbar and its ··· menu`, async () => {
        const { wrapper } = await mountPage(page.view, { connected: true, os: page.os, compact })
        expect(wrapper.get('.large-title-header h1').text()).toBe(page.title)
        const toolbar = wrapper.get('.page-toolbar')
        expect(toolbar.find('input[data-page-search]').exists()).toBe(true)
        // No page keeps its own copy of the search field or header "···" anchor.
        expect(wrapper.findAll('.page-toolbar').length).toBe(1)
        expect(wrapper.find('header .menu-anchor').exists()).toBe(false)
        expect(wrapper.find('.search-kbd').exists()).toBe(false)
        expect(toolbar.find('[data-testid="page-toolbar-more"]').exists()).toBe(page.menu)
        if (page.menu) {
          await toolbar.get('[data-testid="page-toolbar-more"]').trigger('click')
          await flushPromises()
          expect(document.body.querySelector('[role="menu"]')).not.toBeNull()
        }
      })
    }
  }

  it('highlights search hits with one shared <mark> renderer and shows the match count', async () => {
    const { wrapper } = await mountPage(RulesView, { connected: true })
    await settle(100)
    const input = wrapper.get('.page-toolbar input[type="search"]')
    await input.setValue('openai')
    await flushPromises()
    expect(wrapper.findAll('[data-testid="rule-row"] mark').some((mark) => mark.text().toLowerCase() === 'openai')).toBe(true)
    expect(wrapper.get('.page-toolbar-count').text()).toMatch(/^\d+ \/ \d+$/)
    await wrapper.get('.page-toolbar .search button.icon-btn').trigger('click')
    expect((input.element as HTMLInputElement).value).toBe('')
    expect(wrapper.find('[data-testid="rule-row"] mark').exists()).toBe(false)
  })

  it('keeps the connections scroll position and selected row while the list refreshes rapidly', async () => {
    const { wrapper, store } = await mountPage(ConnectionsView, { connected: true })
    await settle(100)
    const rows = wrapper.findAll('[data-testid="connection-row"]')
    expect(rows.length).toBeGreaterThan(2)
    const target = rows[1]!
    const id = target.attributes('data-connection-id')
    await target.trigger('click')
    await flushPromises()
    const scroller = wrapper.get('[data-testid="connection-scroll"]').element as HTMLElement
    scroller.scrollTop = 40
    for (let i = 0; i < 6; i += 1) {
      await store.refresh()
      await settle(5)
    }
    expect(scroller.scrollTop).toBe(40)
    // Demo connections churn: a still-open connection keeps its selection, a closed one keeps the detail open as "disconnected".
    if (store.snapshot.value.connections.some((row) => row.id === id)) {
      const selected = wrapper.get('[data-testid="connection-row"][aria-selected="true"]')
      expect(selected.attributes('data-connection-id')).toBe(id)
    } else {
      expect(document.body.querySelector('[data-testid="detail-disconnected"]')).not.toBeNull()
    }
  })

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

  it('keeps mobile ConnectionsView toolbar to one row + filter sheet and desktop table full-width fluid', async () => {
    const mobile = await mountPage(ConnectionsView, { connected: true, compact: true })
    const toolbar = mobile.wrapper.get('.page-toolbar')
    expect(toolbar.find('[role="radiogroup"], .page-toolbar-filters').exists()).toBe(false)
    expect(toolbar.find('[data-testid="connection-tab"]').exists()).toBe(true)
    expect(toolbar.find('.conn-sort, [data-testid="connection-sort"]').exists()).toBe(false)
    expect(toolbar.find('[data-testid="toggle-conn-filters"]').exists()).toBe(true)
    await toolbar.get('[data-testid="toggle-conn-filters"]').trigger('click')
    await flushPromises()
    expect(document.body.querySelector('[data-testid="conn-filter-drawer"] [data-testid="connection-view-mode"]')).not.toBeNull()
    expect(document.body.querySelector('[data-testid="conn-filter-drawer"] [data-testid="connection-route-filter"]')).not.toBeNull()

    const desktop = await mountPage(ConnectionsView, { connected: true, compact: false })
    expect(desktop.wrapper.find('.conn-table th.col-host').exists()).toBe(true)
    expect(desktop.wrapper.find('.conn-table colgroup col').attributes('style') ?? '').not.toContain('px')
    expect(desktop.wrapper.find('.conn-toolbar [data-testid="page-toolbar-more"]').exists()).toBe(true)
  })

  it('renders clean compact mobile log rows without inline menus while preserving desktop row actions', async () => {
    const mobile = await mountPage(LogsView, { connected: true, compact: true })
    await settle(80)
    expect(mobile.wrapper.findAll('.log-line').length).toBeGreaterThan(0)
    expect(mobile.wrapper.find('[data-testid="log-line-more"]').exists()).toBe(false)
    expect(mobile.wrapper.find('[data-testid="copy-log-line"]').exists()).toBe(false)
    const detail = mobile.wrapper.get('button.log-time')
    expect(detail.attributes('aria-haspopup')).toBe('dialog')
    expect(detail.attributes('aria-label')).toContain('日志详情')
    expect(mobile.wrapper.find('.log-compact-chevron').exists()).toBe(false)

    await mobile.wrapper.get('.log-line').trigger('click')
    await flushPromises()
    expect(document.body.querySelector('[data-testid="log-detail-body"]')).not.toBeNull()

    const desktop = await mountPage(LogsView, { connected: true, compact: false })
    await settle(80)
    expect(desktop.wrapper.findAll('[data-testid="copy-log-line"]').length).toBeGreaterThan(0)
    expect(desktop.wrapper.findAll('[data-testid="log-line-more"]').length).toBeGreaterThan(0)
  })

  it('exposes on-demand bandwidth test entry in ToolsView and triggers store.openBandwidthTest (R8)', async () => {
    const { wrapper, store } = await mountPage(ToolsView, { connected: true, compact: true })
    const btn = wrapper.get('[data-testid="tool-bandwidth-test"]')
    expect(btn.text()).toContain('带宽测速')
    expect(store.bandwidthTestRequest.value).toBeNull()
    await btn.trigger('click')
    await flushPromises()
    expect(store.bandwidthTestRequest.value).toMatchObject({ node: null })
  })

  it('lists the tools below troubleshooting and shows the last results with their time, without a request (R10)', async () => {
    const { wrapper, store, backend } = await mountPage(ToolsView, { connected: true, compact: true, statistics: false })
    expect(wrapper.findAll('[data-testid="tool-grid"] [data-tool]').map((item) => item.attributes('data-tool'))).toEqual([
      'dns-query', 'exit-ip', 'service-check', 'leak-test', 'bandwidth-test',
    ])
    expect(wrapper.find('[data-testid="tool-grid"] .sgroup-head').exists()).toBe(false)
    expect(wrapper.get('[data-testid="tool-service-recent"]').text()).toContain('Netflix')
    expect(wrapper.get('[data-testid="tool-leak-recent"]').text()).toContain('WebRTC')
    expect(wrapper.get('[data-testid="tool-bandwidth-recent"]').classes()).toContain('sr-only')
    const requests = (['bandwidthTest', 'serviceProbe', 'serviceProbeGroup', 'leakTest', 'exitIp'] as const).map((name) => vi.spyOn(backend, name))
    const row = (id: string) => wrapper.get(`[data-testid="tool-${id}-recent"]`).text().replace(/\u00a0/g, ' ')
    expect(row('bandwidth')).toBe('下载与上传速度')

    const signature = store.exitIpSignature.value
    const at = Date.now() - 5 * 60_000
    addBandwidthResult({
      node: null, label: null, source_id: 'cloudflare', download_only: false, max_bytes: 1, max_duration_ms: 1, signature,
      result: normalizeBandwidthTestResult({
        url: 'https://speed.cloudflare.com/__down', bytes_received: 9, avg_bps: 12_500_000, stop_reason: 'max_bytes', download_stop_reason: 'max_bytes',
        upload: { bytes_sent: 9, elapsed_ms: 1, avg_bps: 2_500_000, peak_bps: 2_500_000, stop_reason: 'max_bytes' },
      }),
    }, at)
    const item = (id: string, status: 'available' | 'failed', reason: string | null = null) =>
      ({ id, name: id, status, region: null, reason, elapsed_ms: 1, at, signature, exit: null })
    const run = (...items: ReturnType<typeof item>[]) => ({ node: null, services: ['claude', 'steam'], items, error: null })
    saveServiceCheck({ at, label: null, runs: [run(item('claude', 'available'), item('steam', 'failed', 'timeout'))] })
    lastLeakCheck.write({
      at, signature: 'another exit', exit: null,
      checks: (['dns', 'ipv6', 'webrtc'] as const).map((id) => ({ id, status: id === 'dns' ? 'risk' : 'safe', reason: '', evidence: [], suggestions: [] })),
    })
    await flushPromises()
    expect(row('bandwidth')).toBe('↓ 100 ↑ 20.0 Mbps · 5 分钟前')
    expect(wrapper.get('[data-testid="tool-bandwidth-recent"]').classes()).toContain('tool-result')
    expect(row('service')).toBe('1/2 可用 · 5 分钟前')
    expect(row('leak')).toBe('1 项有风险 · 5 分钟前')
    expect(wrapper.find('[data-testid="tool-bandwidth-tag"]').exists()).toBe(false)
    expect(wrapper.get('[data-testid="tool-leak-tag"]').text()).toBe('可能已过期')

    // A cancelled check has no score to show, but a problem it found comes first.
    saveServiceCheck({ at, label: null, runs: [run(item('claude', 'available'), item('steam', 'failed', 'cancelled'))] })
    await flushPromises()
    expect(row('service')).toBe('已取消，未完成 · 5 分钟前')
    // As earlier versions saved it, without any result.
    saveServiceCheck({ at, label: null, runs: [{ ...run(), error: 'cancelled' }] })
    await flushPromises()
    expect(row('service')).toBe('已取消，未完成 · 5 分钟前')
    saveServiceCheck({ at, label: null, runs: [run(item('claude', 'failed', 'timeout'), item('steam', 'failed', 'cancelled'))] })
    const leakRecord = (dns: 'safe' | 'risk') => lastLeakCheck.write({
      at, signature: 'another exit', exit: null,
      checks: (['dns', 'ipv6', 'webrtc'] as const).map((id) => ({ id, status: id === 'dns' ? dns : 'incomplete', reason: id === 'dns' ? '' : 'cancelled', evidence: [], suggestions: [] })),
    })
    leakRecord('safe')
    await flushPromises()
    expect(row('service')).toBe('1 项异常，已取消 · 5 分钟前')
    expect(row('leak')).toBe('已取消，未完成 · 5 分钟前')
    leakRecord('risk')
    await flushPromises()
    expect(row('leak')).toBe('1 项有风险，已取消 · 5 分钟前')

    await store.selectNode('节点选择', '日本 01')
    await settle(50)
    for (const id of ['bandwidth', 'service', 'leak']) expect(wrapper.get(`[data-testid="tool-${id}-tag"]`).text(), id).toBe('可能已过期')
    for (const request of requests) expect(request).not.toHaveBeenCalled()
  })
})

describe('tool pages while disconnected and the logs toolbar (R5)', () => {
  const DISCONNECTED: { name: string; view: Component }[] = [
    { name: 'connections', view: ConnectionsView },
    { name: 'rules', view: RulesView },
    { name: 'resources', view: ResourcesView },
    { name: 'logs', view: LogsView },
  ]
  for (const page of DISCONNECTED) {
    for (const compact of [false, true]) {
      it(`${page.name} (${compact ? 'phone' : 'desktop'}) shows one solid primary (connect) in a compact empty state`, async () => {
        const { wrapper, store } = await mountPage(page.view, { compact })
        expect(store.snapshot.value.connected).toBe(false)
        const primaries = wrapper.findAll('.btn.primary').filter((button) => !button.element.closest('[hidden]'))
        expect(primaries.map((button) => button.attributes('data-testid'))).toEqual([
          page.name === 'logs' ? 'logs-empty-connect' : 'empty-connect',
        ])
        const empty = wrapper.get('.empty-state')
        expect(empty.classes()).toContain('compact')
        expect(empty.classes()).toContain('unavailable')
        // The logs card shrinks to the empty state instead of a full-height blank panel.
        if (page.name === 'logs') expect(wrapper.get('[data-testid="log-card"]').classes()).toContain('is-idle')
      })
    }
  }

  it('keeps one routing editor and skips unusable search when disconnected', async () => {
    const { wrapper } = await mountPage(RulesView)
    const customTab = wrapper.get('[data-testid="rules-tab-custom"]')
    expect(customTab.text()).toContain('自定义规则')
    expect(wrapper.findAll('[data-testid="rules-tab-custom"]')).toHaveLength(1)
    expect(wrapper.find('[data-testid="open-visual-rules"]').exists()).toBe(false)
    expect(wrapper.find('input[data-page-search]').exists()).toBe(false)
    expect(customTab.classes()).not.toContain('primary')
  })

  it('names the combined filter 警告与错误 and sets it apart from single levels', async () => {
    const { wrapper } = await mountPage(LogsView, { connected: true })
    const segments = wrapper.findAll('.log-level-filter .segment')
    expect(segments.map((item) => item.attributes('data-value'))).toEqual(['all', 'issues', 'debug', 'info', 'warning', 'error'])
    expect(segments[1]!.text()).toContain('警告与错误')
    expect(wrapper.text()).not.toMatch(/异常 \d/)
  })

  it.each([
    ['desktop', false],
    ['phone', true],
  ])('keeps the kernel output level in the ··· menu on %s and leaves the view filter alone (R6)', async (_label, compact) => {
    const { wrapper, store } = await mountPage(LogsView, { connected: true, compact })
    if (compact) await wrapper.get('[data-testid="toggle-log-filters"]').trigger('click')
    await wrapper.get('.log-level-filter [data-value="info"]').trigger('click')
    const setLevel = vi.spyOn(store, 'setRuntimeLogLevel')
    const openLevels = async () => {
      await wrapper.get('[data-testid="page-toolbar-more"]').trigger('click')
      await flushPromises()
      const entry = document.body.querySelector<HTMLElement>('[data-testid="runtime-log-level-select"]')!
      const label = entry.textContent
      entry.click()
      await flushPromises()
      return label
    }
    expect(await openLevels()).toContain('信息')
    document.body.querySelector<HTMLElement>('[data-testid="runtime-log-level-warning"]')!.click()
    await settle(400)
    expect(setLevel).toHaveBeenCalledWith('warning')
    expect(wrapper.get('.log-level-filter [data-value="info"]').classes()).toContain('active')
    expect(await openLevels()).toContain('警告')
  })

  it('leaves rule types and policies as plain text on phones, where the row menu filters by both', async () => {
    const { wrapper } = await mountPage(RulesView, { connected: true, compact: true })
    await settle(100)
    const row = wrapper.get('[data-testid="rule-row"]')
    expect(row.get('.rule-kind').element.tagName).toBe('SPAN')
    expect(row.get('.rule-proxy-badge').element.tagName).toBe('SPAN')
    const kind = row.get('.rule-kind').text()
    await row.get('[data-testid="rule-row-menu"]').trigger('click')
    await flushPromises()
    const menu = document.body.querySelector('[role="menu"]')!.textContent
    expect(menu).toContain(`仅看 ${kind}`)
    expect(menu).toContain('仅看策略')
  })

  it('folds the resource kinds behind one phone button that names the filter in effect and marks problems', async () => {
    const { wrapper } = await mountPage(ResourcesView, { connected: true, compact: true })
    await settle(100)
    expect(wrapper.find('[data-testid="provider-filter"]').exists()).toBe(false)
    const toggle = wrapper.get('[data-testid="toggle-resource-filters"]')
    expect(toggle.attributes('aria-label')).toBe('筛选 · 异常')
    expect(toggle.find('.menu-warn-dot').exists()).toBe(true)
    await toggle.trigger('click')
    await wrapper.get('[data-testid="provider-filter"] [data-value="rule"]').trigger('click')
    await toggle.trigger('click')
    expect(wrapper.find('[data-testid="provider-filter"]').exists()).toBe(false)
    expect(toggle.attributes('aria-label')).toBe('筛选 · 规则')
    expect(wrapper.text()).toContain('cn-domains')
    expect(wrapper.text()).not.toContain('机场订阅')
  })

  it('shows rule types, policies and log levels as text and colors only warnings and errors', async () => {
    const rules = await mountPage(RulesView, { connected: true })
    await settle(100)
    const row = rules.wrapper.get('[data-testid="rule-row"]')
    expect(row.find('.tag').exists()).toBe(false)
    for (const id of ['rule-kind-tag', 'rule-proxy-link']) expect(row.get(`[data-testid="${id}"]`).element.tagName).toBe('BUTTON')

    const css = ['rules', 'activity'].map((name) => readFileSync(resolve(process.cwd(), `src/styles/views/${name}.css`), 'utf8')).join('\n')
    for (const selector of ['.rule-kind', '.rule-proxy-badge', '.log-level']) {
      const own = [...css.matchAll(/([^{}]+)\{([^}]*)\}/g)].filter(([, head]) => new RegExp(`\\${selector}(?![-\\w])`).test(head!))
      expect(own.map(([, , body]) => body).join(), selector).not.toMatch(/background|border:/)
      expect(css, selector).toContain(`${selector}:focus-visible`)
      expect(css, selector).toContain(`${selector}:hover`)
    }
    const inks = [...css.matchAll(/([^{}]+)\{[^}]*color: var\(--(?:fair|poor|good|accent|tint-[a-z]+)-ink\)/g)]
      .map(([, head]) => head!).filter((head) => /\.log-level(?![-\w])|\.rule-(kind|proxy)/.test(head))
    expect(inks).toHaveLength(2)
    expect(inks[0]).toContain('.warning')
    expect(inks[1]).toContain('.error')
  })

  it('shows only actionable warning/error counts and keeps connection detail sections within one frame', async () => {
    const { readFileSync } = await import('node:fs')
    const { resolve } = await import('node:path')
    const toolsCss = readFileSync(resolve(process.cwd(), 'src/styles/views/activity.css'), 'utf8')
    expect(toolsCss).toMatch(/\.conn-filter-drawer\s*\{[^}]*box-shadow:\s*none;/)
    for (const block of ['conn-stat-item', 'conn-rule-box']) {
      const rule = toolsCss.match(new RegExp(`\\.${block}\\s*\\{[^}]*\\}`))![0]
      expect(rule, block).not.toMatch(/border(-\w+)?:|background:|box-shadow:/)
    }
    // Severity is shown on the level and the row. Long messages always keep the normal text colour.
    const messageRules = [...toolsCss.matchAll(/([^{}]*\.log-msg[^{}]*)\{([^}]*)\}/g)].filter(([, , body]) => /(^|[;\s])color:/.test(body!))
    expect(messageRules.map(([, head]) => head!.trim())).toEqual(['.log-msg'])
    expect(messageRules[0]![2]).toContain('color: var(--text);')
    for (const level of ['warning', 'error']) {
      expect(toolsCss).toContain(`:is(.log-line, .log-detail-meta).${level} .log-level`)
    }

    const { wrapper, store } = await mountPage(LogsView, { connected: true })
    // Keep live demo events from replacing the two snapshots under test.
    store.stop()
    store.snapshot.value = {
      ...store.snapshot.value,
      logs: [{ level: 'info', message: 'all clear', time_ms: Date.now() }],
    }
    await flushPromises()
    expect(wrapper.find('.large-title-header p').exists()).toBe(false)
    const levels = wrapper.get('.log-level-filter')
    expect(levels.text()).not.toMatch(/\d/)
    expect(levels.get('[data-value="info"]').attributes('aria-label')).toBe('信息 1')

    store.snapshot.value = {
      ...store.snapshot.value,
      logs: [
        { level: 'info', message: 'all clear', time_ms: Date.now() },
        { level: 'warning', message: 'dns slow', time_ms: Date.now() },
      ],
    }
    await flushPromises()
    expect(levels.get('[data-value="issues"]').text()).toBe('警告与错误 1')
    expect(levels.classes()).toContain('has-warnings')
    expect(levels.classes()).not.toContain('has-errors')
    expect(levels.get('[data-value="error"]').text()).toBe('错误')
    await wrapper.get('[data-testid="page-toolbar-more"]').trigger('click')
    await flushPromises()
    expect(document.body.querySelector('[role="menu"]')?.textContent).toContain('信息 1 · 警告 1')
  })
})

describe('low-frequency actions stay reachable from one menu (R6)', () => {
  const menuIds = () => [...document.body.querySelectorAll<HTMLElement>('[role="menu"] [data-testid]')].map((item) => item.dataset.testid!).filter((id) => id !== 'menu-info')
  const openMenu = async (wrapper: VueWrapper, trigger: string) => {
    await wrapper.get(`[data-testid="${trigger}"]`).trigger('click')
    await flushPromises()
    return menuIds()
  }

  it.each([['desktop', false], ['phone', true]])('rules keep custom rules in the top tab and re-enable a disabled rule in place on %s', async (_label, compact) => {
    const { wrapper, store } = await mountPage(RulesView, { connected: true, compact })
    await settle(100)
    const { rules } = await store.backend.rules()
    await store.backend.setRuleDisabled(rules[0]!.key!, true)
    expect(wrapper.find('[data-testid="rules-tab-custom"]').exists()).toBe(true)
    const initialMenu = await openMenu(wrapper, 'page-toolbar-more')
    expect(initialMenu).not.toContain('open-visual-rules')
    expect(initialMenu).toContain('refresh-rules')
    document.body.querySelector<HTMLElement>('[data-testid="refresh-rules"]')!.click()
    await settle(300)
    const row = wrapper.get('[data-rule-disabled="true"]')
    expect(row.get('[data-testid="rule-off-tag"]').text()).toBe('已禁用')
    // Unlike the other row actions, this one never waits for a hover.
    expect(row.get('[data-testid="rule-toggle"]').classes()).toContain('pinned')
    expect(await openMenu(wrapper, 'page-toolbar-more')).toEqual(expect.arrayContaining(['rule-restore-all-disabled', 'refresh-rules']))
  })

  it.each([['desktop', false], ['phone', true]])('resources keep one update, one add menu and one ··· menu on %s', async (_label, compact) => {
    const { wrapper } = await mountPage(ResourcesView, { connected: true, compact })
    expect(wrapper.findAll('[data-testid="update-all-resources"]')).toHaveLength(1)
    expect(wrapper.find('[data-testid="visual-providers-card"]').exists()).toBe(false)
    expect(await openMenu(wrapper, 'add-resource')).toEqual(['add-visual-rule-provider', 'add-visual-proxy-provider', 'open-curated-packs'])
    await wrapper.get('[data-testid="add-resource"]').trigger('click')
    await settle(50)
    expect(await openMenu(wrapper, 'page-toolbar-more')).toEqual(
      expect.arrayContaining(['refresh-providers', 'healthcheck-all-proxy', 'update-all-proxy', 'update-all-rule', 'update-all-geo']),
    )
  })

  it('shows row actions without hover on touch screens', () => {
    const css = readFileSync(resolve(process.cwd(), 'src/styles/views/rules.css'), 'utf8')
    const hidden = css.match(/@media not all and \(hover: none\) \{([\s\S]*?)\n\}/)?.[1] ?? ''
    for (const action of ['.rule-copy', '.provider-actions', '.vp-hover']) expect(hidden, action).toContain(action)
    expect(hidden).toContain('.rule-toggle:not(.pinned)')
    expect(hidden).toContain(':focus-within')
  })

  it('names the level on every row and keeps routine ones quiet', async () => {
    const { wrapper, store } = await mountPage(LogsView, { connected: true })
    store.stop()
    store.snapshot.value = {
      ...store.snapshot.value,
      logs: (['debug', 'info', 'warning', 'error'] as const).map((level, i) => ({ level, message: `line ${level}`, time_ms: 1000 + i })),
    }
    await flushPromises()
    const quiet = wrapper.findAll('.log-line').map((line) => line.get('.log-level').classes('quiet'))
    expect(quiet).toEqual([true, true, false, false])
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

  for (const language of ['zh-CN', 'en'] as const) {
    it(`lists, filters and searches rule types in ${language}`, async () => {
      applyLocale(language)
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
  }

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

  it('uses a wider default type column but keeps saved widths', async () => {
    const width = (wrapper: VueWrapper) => (wrapper.get('[data-testid="rule-scroll"]').element as HTMLElement).style.getPropertyValue('--col-rule-kind')
    const { wrapper, mountAgain } = await mountRules()
    expect(width(wrapper)).toBe('148px')
    wrapper.unmount()
    localStorage.setItem('billow:cols:rules', JSON.stringify({ kind: 124 }))
    expect(width(await mountAgain())).toBe('124px')
  })

  it('shows matched rule types in config syntax', async () => {
    const { wrapper, store, backend } = await mountRules()
    const hit = (kind: string, payload: string) => ({ row_index: 0, rule_key: 'k0', kind, payload, proxy: 'DIRECT', sub_rule: null })
    backend.matchRule = async () => ({
      normalized_host: 'kernel.com', normalized_ip: null, effective_port: null, effective_process: null, effective_src_ip: null, effective_network: null,
      matched: hit('DomainSuffix', 'kernel.com'),
      skipped_disabled: [hit('RuleSet', 'ads')],
      preceding_uncertain: [{ ...hit('IPCIDR', '2001:db8::/32'), reason: 'x', provider_name: null, needs_dns: false }],
      dns_used: false, resolved_ips: [], fake_ip_detected: false,
    })
    store.rulesMatcherRequest.value = { id: 1, target: 'kernel.com' }
    await settle(20)
    expect(wrapper.get('[data-testid="rule-match-hit"]').text()).toContain('DOMAIN-SUFFIX')
    expect(wrapper.get('[data-testid="rule-match-skipped"]').text()).toContain('RULE-SET')
    expect(wrapper.get('[data-testid="rule-match-uncertain"]').text()).toContain('IP-CIDR6')
  })

  it('connections table stacks the rule type over its content and keeps both reachable on hover', async () => {
    localStorage.setItem('billow:conn-visible-cols', JSON.stringify({ rule: true }))
    const { wrapper, store, backend } = await mountPage(ConnectionsView, { connected: true })
    const base = store.snapshot.value.connections[0]!
    const rows = [
      { ...base, id: 'suffix', rule: 'DomainSuffix', rule_payload: 'bilibili.com' },
      { ...base, id: 'match', rule: 'Match', rule_payload: '' },
    ]
    const origin = backend.state.bind(backend)
    backend.state = async () => ({ ...(await origin()), connections: rows, connection_total: 2 })
    await store.refresh()
    await flushPromises()
    const cell = wrapper.get('[data-connection-id="suffix"] .conn-rule-cell')
    expect(cell.get('.conn-rule-type').text()).toBe('DOMAIN-SUFFIX')
    expect(cell.get('.rule-payload-inline').text()).toBe('bilibili.com')
    expect(cell.attributes('title')).toBe('DOMAIN-SUFFIX (bilibili.com)')
    const match = wrapper.get('[data-connection-id="match"] .conn-rule-cell')
    expect(match.get('.conn-rule-type').text()).toBe('MATCH')
    expect(match.find('.rule-payload-inline').exists()).toBe(false)

    // The type column stays wide enough for DOMAIN-KEYWORD in the default 960×680 window.
    const css = readFileSync(resolve(process.cwd(), 'src/styles/views/activity.css'), 'utf8')
    expect(css).toMatch(/@container \(max-width: 1150px\) \{\s*\.table:not\(\.custom-cols\) th\.col-rule \{ width: 150px; \}/)
    const view = readFileSync(resolve(process.cwd(), 'src/views/ConnectionsView.vue'), 'utf8')
    expect(view).toMatch(/\.conn-rule-type,\n\.rule-payload-inline \{\n  display: block;/)
  })

  for (const compact of [false, true]) {
    it(`connections show and copy config syntax but export raw values (${compact ? 'phone' : 'desktop'})`, async () => {
      localStorage.setItem('billow:conn-visible-cols', JSON.stringify({ rule: true }))
      const { wrapper, store, backend } = await mountPage(ConnectionsView, { connected: true, compact })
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
  }
})

describe('AppsView Android anti-misclick and quick presets (R7)', () => {
  it('previews Android mode switches without immediately restarting VPN and offers quick presets (R7)', async () => {
    const { wrapper, backend } = await mountPage(AppsView, { connected: true, os: 'android', compact: true })
    const setRules = vi.spyOn(backend, 'setAppRules')
    expect(wrapper.find('[data-testid="apps-presets"]').exists()).toBe(true)

    // Switching mode tab must NOT immediately call setAppRules
    await wrapper.get('[data-testid="apps-mode"] [data-value="include"]').trigger('click')
    await settle(100)
    expect(setRules).not.toHaveBeenCalled()
    expect(wrapper.find('[data-testid="apps-mode-apply-bar"]').exists()).toBe(true)

    // Confirming applies the mode switch
    await wrapper.get('[data-testid="apps-mode-apply"]').trigger('click')
    await settle(100)
    expect(setRules).toHaveBeenCalledWith('include', expect.any(Array))
  })

  it('keeps Android mode preview active when a debounced edit from the previous mode finishes saving (R7)', async () => {
    const { wrapper, backend } = await mountPage(AppsView, { connected: true, os: 'android', compact: true })
    const setRules = vi.spyOn(backend, 'setAppRules')

    // Toggle an app in current exclude mode (starts 700ms debounce timer).
    const firstRow = wrapper.findAll('.app-row')[0]!
    await firstRow.trigger('click')

    // Within 700ms, switch to include mode to preview it: flushes exclude commit asynchronously.
    await wrapper.get('[data-testid="apps-mode"] [data-value="include"]').trigger('click')
    await settle(300)

    // The flushed exclude save completed, yet the previewed include mode and apply bar MUST remain intact.
    expect(setRules).toHaveBeenCalledTimes(1)
    expect(setRules).toHaveBeenCalledWith('exclude', expect.any(Array))
    expect(wrapper.find('[data-testid="apps-mode-apply-bar"]').exists()).toBe(true)
    expect(wrapper.get('[data-testid="apps-mode"] [data-value="include"]').attributes('aria-checked')).toBe('true')

    // Confirming apply now commits include mode.
    await wrapper.get('[data-testid="apps-mode-apply"]').trigger('click')
    await settle(300)
    expect(setRules).toHaveBeenCalledWith('include', expect.any(Array))
    expect(wrapper.find('[data-testid="apps-mode-apply-bar"]').exists()).toBe(false)
  })
})
