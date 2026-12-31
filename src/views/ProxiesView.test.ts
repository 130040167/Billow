import { flushPromises, mount } from '@vue/test-utils'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { createDemoBackend } from '../lib/demo'
import { applyLocale } from '../lib/i18n'
import { createStore, STORE } from '../lib/store'
import type { NodeGroup } from '../lib/types'
import ProxiesView from './ProxiesView.vue'

const cleanups: (() => void)[] = []
afterEach(() => {
  cleanups.splice(0).forEach((cleanup) => cleanup())
  document.body.innerHTML = ''
  localStorage.clear()
  vi.restoreAllMocks()
  vi.unstubAllGlobals()
})

function group(name: string, now: string, nodes: [string, number | null, boolean?][]): NodeGroup {
  return {
    name,
    kind: 'manual',
    group_type: 'select',
    now,
    sort: 'default',
    pinnable: false,
    fixed: null,
    hidden: false,
    icon: null,
    nodes: nodes.map(([node, delay, failed]) => ({
      name: node,
      node_type: 'vless',
      tags: ['UDP'],
      selected: node === now,
      delay_ms: delay,
      failed: Boolean(failed),
    })),
  }
}

async function mountProxies(compact = false) {
  const store = createStore(createDemoBackend())
  store.snapshot.value = {
    ...store.snapshot.value,
    connected: true,
    kernel_running: true,
    active_id: 'demo',
    node_catalog: [
      group('节点选择', '日本 01', [['香港 01', 120], ['日本 01', 450], ['美国 01', 900], ['新加坡 01', null, true], ['德国 01', null]]),
      group('流媒体', '香港 01', [['香港 01', 120], ['日本 01', 450]]),
      group('OpenAI', '美国 01', [['美国 01', 900]]),
    ],
  }
  const wrapper = mount(ProxiesView, {
    attachTo: document.body,
    props: { compact },
    global: { provide: { [STORE]: store } },
  })
  cleanups.push(() => {
    wrapper.unmount()
    store.stop()
  })
  await flushPromises()
  return { wrapper, store }
}

/** Opens a group's ··· menu and returns one of its items (teleported or in place). */
async function groupMenuItem(wrapper: Awaited<ReturnType<typeof mountProxies>>['wrapper'], name: string, testId: string) {
  if (wrapper.get(`[data-testid="group-more-${name}"]`).attributes('aria-expanded') !== 'true') {
    await wrapper.get(`[data-testid="group-more-${name}"]`).trigger('click')
    await flushPromises()
  }
  return document.querySelector<HTMLButtonElement>(`[data-testid="${testId}"]`)
}

async function openDisplay(wrapper: Awaited<ReturnType<typeof mountProxies>>['wrapper'], filters = false) {
  await wrapper.get('[data-testid="toggle-proxy-filters"]').trigger('click')
  await flushPromises()
  const section = wrapper.find('[data-testid="toggle-filter-section"]')
  if (filters && section.attributes('aria-expanded') === 'false') await section.trigger('click')
  await flushPromises()
}

describe('ProxiesView native layout', () => {
  it('summarises each group in one line: name, pick, test, menu and expand, without a latency', async () => {
    const { wrapper } = await mountProxies()
    const head = wrapper.get('[data-group-card="节点选择"] .group-head')
    const toggle = head.get('.group-toggle')
    expect(toggle.get('.group-mark').attributes('aria-hidden')).toBe('true')
    expect(head.findAll('button').map((button) => button.attributes('data-testid'))).toEqual([
      'group-toggle-节点选择', 'test-group-节点选择', 'group-more-节点选择',
    ])
    expect(toggle.get('.group-name strong').text()).toBe('节点选择')
    const pick = toggle.get('[data-testid="group-now"]')
    expect(pick.get('.group-choice-name').text()).toBe('日本 01')
    expect(pick.find('[data-testid="group-choice-failed"]').exists()).toBe(false)
    // The latency is in the tooltip and in what screen readers get, not in sight.
    expect(pick.attributes('title')).toBe('日本 01 · 450 ms')
    expect(pick.get('.sr-only').text()).toContain('450 ms')
    expect(toggle.findAll('span:not(.sr-only)').filter((item) => !item.element.children.length).map((item) => item.text()).join()).not.toContain('ms')
    expect(head.find('[data-testid="test-group-节点选择"]').exists()).toBe(true)
    expect(head.find('.group-chevron').exists()).toBe(true)
    expect(toggle.attributes('aria-expanded')).toBe('true')

    await head.get('.group-chevron').trigger('click')
    expect(wrapper.get('[data-group-card="节点选择"]').classes()).not.toContain('open')
  })

  it('refreshes a chained group header when the nested group entry measurement arrives', async () => {
    const { wrapper, store } = await mountProxies()
    const available = group('Available', '自建落地', [['自建落地', null]])
    const landing = group('自建落地', '香港|exit-01', [['香港|exit-01', 305]])
    landing.nodes[0]!.dialer_proxy = '【AAA】 HK Hong Kong 01'
    store.snapshot.value = {
      ...store.snapshot.value,
      node_catalog: [available, landing],
    }
    await flushPromises()

    const pick = () => wrapper.get('[data-group-card="Available"] [data-testid="group-now"]')
    expect(pick().get('.group-choice-name').text()).toBe('自建落地')
    expect(pick().attributes('title')).toContain('305 ms')

    store.activeTest.value = { kind: 'node' }
    store.pendingTests.value = new Set(['自建落地'])
    store.testResults.value['自建落地'] = { delay: 48, failed: false }
    store.pendingTests.value.delete('自建落地')
    await flushPromises()
    expect(pick().attributes('title')).toContain('48 ms')

    store.activeTest.value = null
    store.testResults.value = {}
    const testedAvailable = {
      ...available,
      nodes: available.nodes.map((node) => ({ ...node, delay_ms: 48 })),
    }
    store.snapshot.value = {
      ...store.snapshot.value,
      node_catalog: [testedAvailable, landing],
    }
    await flushPromises()
    expect(pick().attributes('title')).toContain('48 ms')
  })

  it('colours node latency by tone and keeps untested nodes as a one-tap test', async () => {
    const { wrapper, store } = await mountProxies()
    const card = wrapper.get('[data-group-card="节点选择"]')
    const tone = (name: string) => card.get(`[data-node="${name}"] .delay`).classes()
    expect(tone('香港 01')).toContain('good')
    expect(tone('日本 01')).toContain('fair')
    expect(tone('美国 01')).toContain('poor')
    expect(tone('新加坡 01')).toContain('fail')
    expect(tone('德国 01')).toContain('untested')

    const testNode = vi.spyOn(store, 'testNode').mockResolvedValue(undefined as never)
    await card.get('[data-testid="test-node-德国 01"]').trigger('click')
    expect(testNode).toHaveBeenCalledWith('德国 01')
  })

  it('highlights the current node and locates it directly from the toolbar, clearing filters that hide it', async () => {
    vi.useFakeTimers()
    try {
      const { wrapper } = await mountProxies()
      const selected = wrapper.get('[data-group-card="节点选择"] [data-node="日本 01"]')
      expect(selected.classes()).toContain('selected')
      expect(selected.get('[data-testid="node-select-日本 01"]').attributes('aria-pressed')).toBe('true')

      await wrapper.get('[data-testid="node-search"]').setValue('香港')
      expect(wrapper.find('[data-group-card="节点选择"] [data-node="日本 01"]').exists()).toBe(false)

      await wrapper.get('[data-testid="locate-active-node"]').trigger('click')
      await flushPromises()
      expect((wrapper.get('[data-testid="node-search"]').element as HTMLInputElement).value).toBe('')
      const located = wrapper.get('[data-group-card="节点选择"] [data-node="日本 01"]')
      expect(located.classes()).toContain('located')

      vi.advanceTimersByTime(1700)
      await flushPromises()
      expect(wrapper.get('[data-group-card="节点选择"] [data-node="日本 01"]').classes()).not.toContain('located')
    } finally {
      vi.useRealTimers()
    }
  })

  it('only offers disconnected speed tests when the backend can start a probe kernel', async () => {
    const { wrapper, store } = await mountProxies()
    store.snapshot.value = { ...store.snapshot.value, connected: false, kernel_running: false, offline_node_test: true }
    await flushPromises()
    expect(wrapper.get('[data-testid="test-all"]').classes()).toContain('ghost')
    expect(wrapper.get('[data-testid="proxies-connect-bar"] .proxies-connect-text').text()).toBe('未连接，切换节点在连接后生效')
    expect(wrapper.get('[data-testid="test-group-节点选择"]').attributes('disabled')).toBeUndefined()
    expect(wrapper.get('[data-testid="test-node-香港 01"]').attributes('disabled')).toBeUndefined()

    store.snapshot.value = { ...store.snapshot.value, offline_node_test: false }
    await flushPromises()
    expect(wrapper.find('[data-testid="test-all"]').exists()).toBe(false)
    expect(wrapper.get('[data-testid="proxies-connect-bar"]').text()).toContain('未连接，测速和切换在连接后生效')
    expect(wrapper.get('[data-testid="test-group-节点选择"]').attributes('disabled')).toBeDefined()
    expect(wrapper.get('[data-testid="test-node-香港 01"]').attributes('disabled')).toBeDefined()
    expect(wrapper.get('[data-testid="test-node-香港 01"]').attributes('title')).toBe('连接后才能测速')
  })

  it('shows speed test progress in place and lets the user cancel it', async () => {
    const { wrapper, store } = await mountProxies()
    const testAll = vi.spyOn(store, 'testAll').mockResolvedValue(undefined as never)
    await wrapper.get('[data-testid="test-all"]').trigger('click')
    expect(testAll).toHaveBeenCalledTimes(1)

    store.activeTest.value = { kind: 'group', group: '节点选择' }
    store.busy.testAll = true
    store.testProgress.value = { tested: 2, total: 5 }
    await flushPromises()
    expect(wrapper.get('[data-testid="test-progress"]').text()).toContain('2/5')
    expect(wrapper.get('[data-group-card="节点选择"] [data-testid="group-test-progress"]').text()).toContain('2/5')
    const fill = wrapper.get('[data-testid="proxy-toolbar"] .test-progress-fill').element as HTMLElement
    expect(fill.style.width).toBe('40%')
    expect(wrapper.find('[data-testid="test-all"]').exists()).toBe(false)

    const cancel = vi.spyOn(store, 'cancelNodeTest').mockResolvedValue(true)
    await wrapper.get('[data-testid="cancel-node-test"]').trigger('click')
    expect(cancel).toHaveBeenCalledTimes(1)
  })
})

describe('ProxiesView competitive parity enhancements (R2)', () => {

  it('tests the group and switches to its fastest node from the menu, also while folded', async () => {
    const { wrapper, store } = await mountProxies()
    const testGroup = vi.spyOn(store, 'testGroup').mockResolvedValue(undefined as never)
    const select = vi.spyOn(store, 'selectNode').mockResolvedValue(undefined)
    await wrapper.get('[data-testid="group-toggle-节点选择"]').trigger('click')
    ;(await groupMenuItem(wrapper, '节点选择', 'group-menu-test-节点选择'))!.click()
    expect(testGroup).toHaveBeenCalledWith('节点选择')
    await flushPromises()
    const fastest = await groupMenuItem(wrapper, '节点选择', 'pick-fastest-节点选择')
    expect(fastest!.textContent).toContain('120 ms')
    // What used to sit in the header is read at the top of the menu.
    expect(document.querySelector('[data-testid="menu-info"]')!.textContent).toContain('可用 3/4')
    fastest!.click()
    await flushPromises()
    expect(select).toHaveBeenCalledWith('节点选择', '香港 01')

    // Already on the fastest: the item says so instead of vanishing.
    const done = await groupMenuItem(wrapper, '流媒体', 'pick-fastest-流媒体')
    expect(done!.getAttribute('aria-disabled')).toBe('true')
    expect(done!.textContent).toContain('已是最快')
  })

  it('resumes automatic selection of a pinned group from its menu, open or folded, in ZH and EN', async () => {
    const store = createStore(createDemoBackend())
    store.snapshot.value = {
      ...store.snapshot.value,
      connected: true,
      kernel_running: true,
      active_id: 'demo',
      node_catalog: [
        {
          name: '节点选择',
          kind: 'manual',
          group_type: 'select',
          now: '日本 01',
          sort: 'default',
          pinnable: false,
          fixed: '日本 01',
          hidden: false,
          icon: null,
          nodes: [
            { name: '香港 01', node_type: 'vless', tags: ['UDP'], selected: false, delay_ms: 45, failed: false },
            { name: '日本 01', node_type: 'trojan', tags: ['UDP'], selected: true, delay_ms: 190, failed: false },
            { name: '新加坡 01', node_type: 'vless', tags: ['UDP'], selected: false, delay_ms: null, failed: true },
          ],
        },
        {
          name: '自动选择',
          kind: 'auto',
          group_type: 'url-test',
          now: '日本 01',
          sort: 'default',
          pinnable: true,
          fixed: '日本 01',
          hidden: false,
          icon: null,
          nodes: [
            { name: '香港 01', node_type: 'vless', tags: ['UDP'], selected: false, delay_ms: 45, failed: false },
            { name: '日本 01', node_type: 'trojan', tags: ['UDP'], selected: true, delay_ms: 190, failed: false },
            { name: '新加坡 01', node_type: 'vless', tags: ['UDP'], selected: false, delay_ms: null, failed: true },
          ],
        },
      ],
    }
    const wrapper = mount(ProxiesView, {
      attachTo: document.body,
      props: { compact: true },
      global: { provide: { [STORE]: store } },
    })
    cleanups.push(() => {
      wrapper.unmount()
      store.stop()
      applyLocale('zh-CN')
    })
    await flushPromises()

    await wrapper.get('[data-testid="toggle-options"]').trigger('click')
    await flushPromises()
    document.querySelector<HTMLButtonElement>('[data-testid="toggle-show-auto-groups"]')!.click()
    document.querySelector<HTMLButtonElement>('[data-testid="close-proxy-filters"]')!.click()
    await flushPromises()

    const head = wrapper.get('[data-group-card="自动选择"] .group-head')
    expect(head.get('[data-testid="group-fixed-自动选择"]').text()).toBe('已固定')
    const unfix = vi.spyOn(store, 'unfixGroup').mockResolvedValue(undefined as never)
    for (const [index, [locale, label]] of ([['zh-CN', '恢复自动'], ['en', 'Resume automatic']] as const).entries()) {
      applyLocale(locale)
      await flushPromises()
      // The header itself keeps the same two buttons whatever state the group is in.
      expect(head.findAll('button').filter((button) => !button.element.closest('.menu'))).toHaveLength(2)
      const item = await groupMenuItem(wrapper, '自动选择', 'unfix-group-自动选择')
      expect(item!.textContent).toContain(label)
      // An automatic group has no manual fastest pick.
      expect(document.querySelector('[data-testid="pick-fastest-自动选择"]')).toBeNull()
      item!.click()
      await flushPromises()
      expect(unfix).toHaveBeenCalledTimes(index + 1)
      expect(unfix).toHaveBeenLastCalledWith('自动选择')
      await wrapper.get('[data-testid="group-toggle-自动选择"]').trigger('click')
    }
  })
})

describe('ProxiesView R3/R8/R10 upgrades: TCPing badge, in-place probe enable, test URL editor and batch bandwidth', () => {

  it('supports editing global test URL, delay test mode and per-group test URL from the 显示 menu', async () => {
    const { wrapper, store } = await mountProxies(false)
    const saveSpy = vi.spyOn(store, 'saveSettings').mockResolvedValue(store.snapshot.value)

    await openDisplay(wrapper)
    await wrapper.get('[data-testid="proxy-test-url-btn"]').trigger('click')
    await flushPromises()
    expect(wrapper.find('[data-testid="proxy-filter-drawer"]').exists()).toBe(false)
    // The optional per-group address starts folded.
    expect(document.querySelector<HTMLDetailsElement>('.proxy-group-url')!.open).toBe(false)
    expect(document.querySelector('[data-testid="proxy-test-config-modal"]')).not.toBeNull()

    const modeTcp = document.querySelector<HTMLElement>('[data-testid="proxy-test-mode"] [data-value="tcping"]')!
    modeTcp.click()
    const urlInput = document.querySelector<HTMLInputElement>('[data-testid="proxy-test-url-input"]')!
    urlInput.value = 'https://cp.cloudflare.com/generate_204'
    urlInput.dispatchEvent(new Event('input', { bubbles: true }))
    const groupUrlInput = document.querySelector<HTMLInputElement>('[data-testid="proxy-group-test-url-input"]')!
    groupUrlInput.value = 'https://example.com/204'
    groupUrlInput.dispatchEvent(new Event('input', { bubbles: true }))
    await flushPromises()

    document.querySelector<HTMLButtonElement>('[data-testid="proxy-test-config-save"]')!.click()
    await flushPromises()

    expect(saveSpy).toHaveBeenCalledWith(
      expect.objectContaining({
        test_mode: 'tcping',
        test_url: 'https://cp.cloudflare.com/generate_204',
        group_test_urls: expect.objectContaining({ 节点选择: 'https://example.com/204' }),
      }),
    )
  })
})
