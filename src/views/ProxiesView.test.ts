import { flushPromises, mount } from '@vue/test-utils'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { createDemoBackend } from '../lib/demo'
import { applyLocale } from '../lib/i18n'
import { createStore, STORE } from '../lib/store'
import type { NodeGroup } from '../lib/types'
import NodePickerModal from '../components/NodePickerModal.vue'
import NodeShareModal from '../components/NodeShareModal.vue'
import ProfilesView from './ProfilesView.vue'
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

describe('ProxiesView & ProfilesView T4 visual anchors, exposed region strip & latency history (R1, R8)', () => {
  it('restores group jump icon capsules, header latency health bar, node count and selected checkmark', async () => {
    const { wrapper } = await mountProxies(false)

    // Group jump capsules carry GroupMark icons on desktop (> 2 groups).
    const jumpBar = wrapper.get('[data-testid="group-jump-bar"]')
    expect(jumpBar.findAll('.group-pill .group-pill-mark').length).toBe(3)

    // Group header shows node count and proportional latency health spread bar.
    const head = wrapper.get('[data-group-card="节点选择"] .group-head')
    expect(head.get('[data-testid="group-node-count"]').text()).toBe('5 个节点')
    const spread = head.get('[data-testid="latency-spread"]')
    expect(spread.find('.good').exists()).toBe(true)
    expect(spread.find('.fair').exists()).toBe(true)
    expect(spread.find('.poor').exists()).toBe(true)
    expect(spread.find('.failed').exists()).toBe(true)
    expect(spread.find('.untested').exists()).toBe(true)

    // Selected node shows checkmark icon; unselected nodes do not.
    expect(wrapper.find('[data-group-card="节点选择"] [data-node="日本 01"] [data-testid="node-selected-check"]').exists()).toBe(true)
    expect(wrapper.find('[data-group-card="节点选择"] [data-node="香港 01"] [data-testid="node-selected-check"]').exists()).toBe(false)

    // Compact mode keeps jump pills without desktop icon clutter and hides desktop-only spread bar.
    const compact = await mountProxies(true)
    expect(compact.wrapper.findAll('[data-testid="group-jump-bar"] .group-pill-mark')).toHaveLength(0)
    expect(compact.wrapper.find('[data-group-card="节点选择"] [data-testid="latency-spread"]').exists()).toBe(false)
    expect(compact.wrapper.get('[data-group-card="节点选择"] [data-testid="group-node-count"]').text()).toBe('5')
  })

  it('exposes the horizontal region filter strip below toolbar when >= 2 regions exist and hides it for 0-1 regions', async () => {
    const { wrapper, store } = await mountProxies(false)

    // Multi-region catalog exposes the strip immediately without opening 显示 menu.
    const regionBar = wrapper.get('[data-testid="proxy-region-bar"]')
    expect(regionBar.get('[data-testid="proxy-region-chip-all"]').text()).toContain('全部')
    expect(regionBar.get('[data-testid="proxy-region-chip-HK"] .region-flag').attributes('data-region')).toBe('HK')
    expect(regionBar.get('[data-testid="proxy-region-chip-HK"]').text()).toContain('香港')
    expect(regionBar.get('[data-testid="proxy-region-chip-JP"]').text()).toContain('日本')

    // Clicking HK filters visible nodes across groups to HK only; clicking again clears.
    await regionBar.get('[data-testid="proxy-region-chip-HK"]').trigger('click')
    await flushPromises()
    expect(wrapper.findAll('[data-group-card="节点选择"] .node[data-node]').map((el) => el.attributes('data-node'))).toEqual(['香港 01'])
    expect(wrapper.get('[data-testid="active-filter-count"]').text()).toBe('1')

    // Clicking the active chip again cancels the filter.
    await regionBar.get('[data-testid="proxy-region-chip-HK"]').trigger('click')
    await flushPromises()
    expect(wrapper.findAll('[data-group-card="节点选择"] .node[data-node]').length).toBe(5)

    // Clicking a chip then toolbar clear button resets cleanly.
    await regionBar.get('[data-testid="proxy-region-chip-JP"]').trigger('click')
    await flushPromises()
    expect(wrapper.findAll('[data-group-card="节点选择"] .node[data-node]').map((el) => el.attributes('data-node'))).toEqual(['日本 01'])
    await wrapper.get('[data-testid="clear-active-filters"]').trigger('click')
    await flushPromises()
    expect(wrapper.findAll('[data-group-card="节点选择"] .node[data-node]').length).toBe(5)

    // Single-region catalog automatically hides the exposed region bar.
    store.snapshot.value = {
      ...store.snapshot.value,
      node_catalog: [
        group('节点选择', '香港 01', [['香港 01', 60], ['香港 02', 85]]),
      ],
    }
    await flushPromises()
    expect(wrapper.find('[data-testid="proxy-region-bar"]').exists()).toBe(false)
  })

  it('shows LatencySparkline and stability summary on desktop hover/focus, mobile sheet, NodeShareModal and NodePickerModal only when >= 2 samples exist', async () => {
    const { wrapper, store } = await mountProxies(false)

    // 0 or 1 sample: no hover popover.
    store.nodeDelayHistory.value = {
      '香港 01': [{ delay: 100, failed: false, at: 1000 }],
    }
    await flushPromises()
    await wrapper.get('[data-group-card="节点选择"] [data-node="香港 01"]').trigger('mouseenter')
    await flushPromises()
    expect(wrapper.find('[data-testid="node-delay-history-popover"]').exists()).toBe(false)

    // 3 samples including 1 timeout: 100 ms, timeout, 140 ms -> avg = 120 ms, timeouts = 1.
    store.nodeDelayHistory.value = {
      '香港 01': [
        { delay: 100, failed: false, at: 1000 },
        { delay: null, failed: true, at: 2000 },
        { delay: 140, failed: false, at: 3000 },
      ],
      '新加坡 01': [
        { delay: null, failed: true, at: 1000 },
        { delay: null, failed: true, at: 2000 },
      ],
    }
    await flushPromises()

    const hkNode = wrapper.get('[data-group-card="节点选择"] [data-node="香港 01"]')
    await hkNode.trigger('mouseenter')
    await flushPromises()
    const popover = wrapper.get('[data-testid="node-delay-history-popover"]')
    const points = popover.findAll('[data-testid="latency-sparkline-point"]')
    expect(points).toHaveLength(3)
    expect(points.map((pt) => pt.attributes('data-sample-state'))).toEqual(['ok', 'timeout', 'ok'])
    expect(popover.get('[data-testid="latency-sparkline-latest"]').text()).toBe('最近 140 ms')
    expect(popover.get('[data-testid="latency-sparkline-avg"]').text()).toBe('均值 120 ms')
    expect(popover.get('[data-testid="latency-sparkline-timeouts"]').text()).toBe('超时 1 次')

    await hkNode.trigger('mouseleave')
    await flushPromises()
    expect(wrapper.find('[data-testid="node-delay-history-popover"]').exists()).toBe(false)

    // Keyboard focus triggers the same popover; all-timeout samples omit NaN/0ms average.
    const sgNode = wrapper.get('[data-group-card="节点选择"] [data-node="新加坡 01"]')
    await sgNode.trigger('focusin')
    await flushPromises()
    const sgPopover = wrapper.get('[data-testid="node-delay-history-popover"]')
    expect(sgPopover.findAll('[data-testid="latency-sparkline-point"]')).toHaveLength(2)
    expect(sgPopover.find('[data-testid="latency-sparkline-avg"]').exists()).toBe(false)
    expect(sgPopover.get('[data-testid="latency-sparkline-timeouts"]').text()).toBe('超时 2 次')
    await sgNode.trigger('focusout')
    await flushPromises()
    expect(wrapper.find('[data-testid="node-delay-history-popover"]').exists()).toBe(false)

    // NodePickerModal renders compact sparkline & summary for >= 2 samples only.
    const picker = mount(NodePickerModal, {
      attachTo: document.body,
      props: { open: true, group: store.snapshot.value.node_catalog[0]! },
      global: { provide: { [STORE]: store } },
    })
    cleanups.push(() => picker.unmount())
    await flushPromises()
    const hkPickerRow = document.querySelector<HTMLElement>('[data-node-item="香港 01"]')!
    expect(hkPickerRow.querySelectorAll('[data-testid="latency-sparkline-point"]')).toHaveLength(3)
    expect(hkPickerRow.querySelector('[data-testid="latency-sparkline-avg"]')?.textContent?.trim()).toBe('均值 120 ms')
    expect(hkPickerRow.querySelector('[data-testid="latency-sparkline-timeouts"]')?.textContent?.trim()).toBe('超时 1 次')
    const jpPickerRow = document.querySelector<HTMLElement>('[data-node-item="日本 01"]')!
    expect(jpPickerRow.querySelector('[data-testid="latency-sparkline"]')).toBeNull()

    // NodeShareModal (node detail) displays latency history section for >= 2 samples.
    const detailSpy = vi.spyOn(store.backend, 'nodeDetail').mockResolvedValue({
      name: '香港 01',
      protocol: 'vless',
      source: 'profile',
      server: 'hk.example.com',
      port: 443,
      transport: 'ws',
      tls: true,
      sni: 'hk.example.com',
      udp: true,
      tags: ['UDP'],
      insecure: [],
      fields: [],
      has_sensitive_fields: false,
      stripped_keys: [],
      share: {
        name: '香港 01',
        protocol: 'vless',
        uri: 'vless://demo@hk.example.com:443#HK',
        yaml: 'name: 香港 01\ntype: vless\n',
        has_secret: false,
      },
    } as never)
    const detailModal = mount(NodeShareModal, {
      attachTo: document.body,
      props: { open: true, nodeName: '香港 01' },
      global: { provide: { [STORE]: store } },
    })
    cleanups.push(() => detailModal.unmount())
    await flushPromises()
    expect(detailSpy).toHaveBeenCalledWith('香港 01')
    const detailHistory = document.querySelector<HTMLElement>('[data-testid="node-detail-latency-history"]')!
    expect(detailHistory).not.toBeNull()
    expect(detailHistory.querySelectorAll('[data-testid="latency-sparkline-point"]')).toHaveLength(3)
    expect(detailHistory.querySelector('[data-testid="latency-sparkline-avg"]')?.textContent?.trim()).toBe('均值 120 ms')
    expect(detailHistory.querySelector('[data-testid="latency-sparkline-timeouts"]')?.textContent?.trim()).toBe('超时 1 次')

    // Mobile node sheet shows latency history when >= 2 samples exist.
    const mobile = await mountProxies(true)
    mobile.store.nodeDelayHistory.value = {
      '香港 01': [
        { delay: 90, failed: false, at: 1000 },
        { delay: 110, failed: false, at: 2000 },
      ],
    }
    await flushPromises()
    await mobile.wrapper.get('[data-testid="node-actions-香港 01"]').trigger('click')
    await flushPromises()
    const mobileHistory = document.querySelector<HTMLElement>('[data-testid="mobile-node-history"]')!
    expect(mobileHistory).not.toBeNull()
    expect(mobileHistory.querySelector('[data-testid="latency-sparkline-avg"]')?.textContent?.trim()).toBe('均值 100 ms')
  })

  it('restores source domain, node count and relative updated time on ProfilesView active card and list rows', async () => {
    const store = createStore(createDemoBackend())
    const now = Date.now()
    store.snapshot.value = {
      ...store.snapshot.value,
      active_id: 'sub-1',
      profiles: [
        {
          id: 'sub-1',
          name: '主力机场',
          kind: 'subscription',
          source: 'https://sub.example.net/api/v1/client/subscribe?token=abc',
          user_agent: '',
          current: true,
          updated_ms: now - 300_000,
          last_success_ms: now - 300_000,
          proxy_count: 42,
          used: 10 * 1024 ** 3,
          total: 100 * 1024 ** 3,
          expire: null,
          interval_hours: 12,
          override_text: '',
          override_ids: [],
          override_error: null,
          failure: null,
          age_recipients: [],
        },
        {
          id: 'sub-2',
          name: '备用线路',
          kind: 'subscription',
          source: 'https://backup.vendor.org/sub',
          user_agent: '',
          current: false,
          updated_ms: now - 7_200_000,
          last_success_ms: now - 7_200_000,
          proxy_count: 18,
          used: null,
          total: null,
          expire: null,
          interval_hours: 24,
          override_text: '',
          override_ids: [],
          override_error: null,
          failure: null,
          age_recipients: [],
        },
      ],
    }
    const wrapper = mount(ProfilesView, {
      attachTo: document.body,
      global: { provide: { [STORE]: store } },
    })
    cleanups.push(() => {
      wrapper.unmount()
      store.stop()
    })
    await flushPromises()

    const activeCard = wrapper.get('[data-profile="sub-1"]')
    expect(activeCard.get('[data-testid="profile-source"]').text()).toBe('sub.example.net')
    expect(activeCard.get('[data-testid="profile-node-count"]').text()).toBe('42 个节点')
    expect(activeCard.get('[data-testid="profile-updated"]').text()).toContain('更新于')

    const otherRow = wrapper.get('[data-profile="sub-2"]')
    expect(otherRow.get('[data-testid="profile-source"]').text()).toBe('backup.vendor.org')
    expect(otherRow.get('[data-testid="profile-node-count"]').text()).toBe('18 个节点')
    expect(otherRow.get('[data-testid="profile-updated"]').text()).toContain('更新于')
  })
})
