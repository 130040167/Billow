import { flushPromises, mount } from '@vue/test-utils'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { h, nextTick } from 'vue'
import { createDemoBackend } from '../lib/demo'
import { createStore, STORE } from '../lib/store'
import type { NodeItem } from '../lib/types'
import ProxiesView from '../views/ProxiesView.vue'
import ProxyNodeGrid, { NODE_ROW } from './ProxyNodeGrid.vue'

const cleanups: (() => void)[] = []
afterEach(() => {
  cleanups.splice(0).forEach((cleanup) => cleanup())
  document.body.innerHTML = ''
  localStorage.clear()
  vi.restoreAllMocks()
  vi.unstubAllGlobals()
})

function setup(count: number, deferOffscreen = false) {
  const nodes: NodeItem[] = Array.from({ length: count }, (_, i) => ({
    name: `node ${i}`, node_type: 'ss', tags: [], selected: false, delay_ms: null, failed: false,
  }))
  const host = document.createElement('main')
  host.className = 'main'
  document.body.append(host)
  Object.defineProperty(host, 'clientHeight', { value: 600 })
  const wrapper = mount(ProxyNodeGrid, {
    attachTo: host,
    props: { nodes, dense: false, deferOffscreen },
    slots: {
      default: ({ nodes }: { nodes: NodeItem[] }) => nodes.map((node) => h('div', { class: 'node', 'data-node': node.name }, [h('button', node.name)])),
    },
  })
  // Layout is absent in happy-dom: simulate the document position as the parent scrolls.
  vi.spyOn(wrapper.element, 'getBoundingClientRect').mockImplementation(() => ({ top: -host.scrollTop } as DOMRect))
  cleanups.push(() => { wrapper.unmount(); host.remove() })
  return { wrapper, host, nodes }
}

describe('proxy grid windowing', () => {
  it('covers the first group after a fast scroll in either direction before the next frame', async () => {
    const { wrapper, host } = setup(95)
    await nextTick()
    expect(wrapper.findAll('.node').length).toBeLessThan(30)
    // A fling can cross the whole overscan buffer before the next animation frame.
    const { height, gap } = NODE_ROW.desktopCard
    for (const row of [35, 85, 0]) {
      expect((wrapper.element as HTMLElement).style.minHeight).toBe(`${95 * (height + gap) - gap}px`)
      host.scrollTop = row * (height + gap)
      host.dispatchEvent(new Event('scroll'))
      await nextTick()
      expect(wrapper.find(`[data-node="node ${row}"]`).exists()).toBe(true)
      expect(wrapper.find(`[data-node="node ${row + 9}"]`).exists()).toBe(true)
    }
  })

  it('bounds DOM size and reveals the last node without truncating the data', async () => {
    const { wrapper, nodes } = setup(2000)
    expect(wrapper.findAll('.node').length).toBeLessThan(30)
    expect(wrapper.text()).not.toContain('node 1999')

    await wrapper.vm.reveal('node 1999')
    expect(wrapper.find('[data-node="node 1999"]').exists()).toBe(true)
    expect(wrapper.findAll('.node').length).toBeLessThan(30)
    expect(nodes).toHaveLength(2000)
    await wrapper.setProps({ nodes: [nodes[1999]!] })
    expect(wrapper.findAll('.node')).toHaveLength(1)
    expect((wrapper.element as HTMLElement).style.minHeight).toBe('')
    expect(wrapper.findAll('.node-spacer')).toHaveLength(0)
  })
})

describe('off-screen grids', () => {
  it('recounts parked rows when a resize or layout change alters the number of columns', async () => {
    let resize!: (entries: { contentRect: { width: number } }[]) => void
    const disconnect = vi.fn()
    vi.stubGlobal('IntersectionObserver', class { observe() {} disconnect() {} })
    vi.stubGlobal('ResizeObserver', class {
      constructor(callback: typeof resize) { resize = callback }
      observe() {}
      disconnect = disconnect
    })
    vi.spyOn(HTMLElement.prototype, 'getBoundingClientRect').mockImplementation(function (this: HTMLElement) {
      return { top: this.classList.contains('main') ? 0 : 1500, width: 960 } as DOMRect
    })
    const style = vi.spyOn(window, 'getComputedStyle').mockReturnValue({ gridTemplateColumns: '474px 474px' } as CSSStyleDeclaration)
    const { wrapper } = setup(40)
    const spacerHeight = () => (wrapper.get('.node-spacer').element as HTMLElement).style.height
    await nextTick()
    const { height, gap } = NODE_ROW.desktopCard
    expect(spacerHeight()).toBe(`${20 * (height + gap) - gap}px`)
    style.mockReturnValue({ gridTemplateColumns: '650px' } as CSSStyleDeclaration)
    resize([{ contentRect: { width: 650 } }])
    await nextTick()
    expect(spacerHeight()).toBe(`${40 * (height + gap) - gap}px`)
    await wrapper.setProps({ list: true })
    await nextTick()
    expect(spacerHeight()).toBe(`${40 * NODE_ROW.desktopList.height}px`)
    await wrapper.vm.reveal('node 30')
    expect(disconnect).toHaveBeenCalledOnce()
    expect(wrapper.findAll('.node')).toHaveLength(40)
  })

  it('defers small off-screen groups restored together until they approach the viewport', async () => {
    let intersect!: (entries: { isIntersecting: boolean }[]) => void
    vi.stubGlobal('IntersectionObserver', class {
      constructor(callback: typeof intersect) { intersect = callback }
      observe() {}
      disconnect() {}
    })
    vi.spyOn(HTMLElement.prototype, 'getBoundingClientRect').mockImplementation(function (this: HTMLElement) {
      return { top: this.classList.contains('main') ? 0 : 1500, width: 960 } as DOMRect
    })
    vi.spyOn(window, 'getComputedStyle').mockReturnValue({ gridTemplateColumns: '650px' } as CSSStyleDeclaration)
    const { height, gap } = NODE_ROW.desktopCard
    const small = setup(6, true).wrapper
    await nextTick()
    expect(small.findAll('.node')).toHaveLength(0)
    expect((small.get('.node-spacer').element as HTMLElement).style.height).toBe(`${6 * (height + gap) - gap}px`)
    intersect([{ isIntersecting: true }])
    await nextTick()
    expect(small.findAll('.node')).toHaveLength(6)
    expect(small.find('.node-spacer').exists()).toBe(false)
  })
})

/** Opens or closes the 显示 menu; opening it also unfolds the filters. */
async function toggleDisplay(wrapper: ReturnType<typeof mount>) {
  await wrapper.get('[data-testid="toggle-proxy-filters"]').trigger('click')
  await flushPromises()
  const section = wrapper.find('[data-testid="toggle-filter-section"]')
  if (section.exists() && section.attributes('aria-expanded') === 'false') await section.trigger('click')
  await flushPromises()
}

describe('ProxiesView favorites, region filter chips & live latency sort (R6)', () => {
  async function mountProxies() {
    const backend = createDemoBackend()
    const store = createStore(backend)
    store.snapshot.value = {
      ...store.snapshot.value,
      connected: true,
      kernel_running: true,
      node_catalog: [
        {
          name: '节点选择',
          kind: 'manual',
          group_type: 'select',
          now: '🇭🇰 香港 01',
          sort: 'default',
          pinnable: false,
          fixed: null,
          hidden: false,
          icon: null,
          nodes: [
            { name: '🇭🇰 香港 01', node_type: 'ss', tags: ['UDP'], selected: true, delay_ms: 180, failed: false },
            { name: '🇯🇵 日本 01', node_type: 'vless', tags: ['UDP'], selected: false, delay_ms: 95, failed: false },
            { name: '🇺🇸 美国 01', node_type: 'trojan', tags: [], selected: false, delay_ms: 220, failed: false },
            { name: '🇸🇬 新加坡 01', node_type: 'vless', tags: ['UDP'], selected: false, delay_ms: null, failed: true },
          ],
        },
        {
          name: '流媒体',
          kind: 'manual',
          group_type: 'select',
          now: '🇯🇵 日本 01',
          sort: 'default',
          pinnable: false,
          fixed: null,
          hidden: false,
          icon: null,
          nodes: [
            { name: '🇭🇰 香港 01', node_type: 'ss', tags: ['UDP'], selected: false, delay_ms: 180, failed: false },
            { name: '🇯🇵 日本 01', node_type: 'vless', tags: ['UDP'], selected: true, delay_ms: 95, failed: false },
          ],
        },
      ],
    }
    const wrapper = mount(ProxiesView, {
      attachTo: document.body,
      global: { provide: { [STORE]: store } },
    })
    cleanups.push(() => {
      wrapper.unmount()
      store.stop()
    })
    await flushPromises()
    return { wrapper, store }
  }

  function groupNodeOrder(wrapper: ReturnType<typeof mount>, groupName: string): string[] {
    return wrapper
      .findAll(`[data-group-card="${groupName}"] .node[data-node]`)
      .map((el) => el.attributes('data-node') ?? '')
  }

  it('keeps the flag and original node name without laying out a duplicate emoji', async () => {
    const { wrapper } = await mountProxies()
    const name = wrapper.get('[data-group-card="节点选择"] [data-node="🇭🇰 香港 01"] .node-name')
    expect(name.element.textContent).toBe('🇭🇰 香港 01')
    expect(name.get('.flag-emoji').attributes('aria-label')).toBe('🇭🇰')
    expect(name.get('.flag-emoji img').attributes('src')).toBeTruthy()
    expect(name.get('.flag-emoji-text').attributes('hidden')).toBeDefined()
  })

  it('freezes delay sort and hide-failed during active latency tests, exposes cancel & retest-failed, and shows node switching state', async () => {
    const { wrapper, store } = await mountProxies()

    // Open filter drawer, switch to delay sort and hide failed -> SG (already failed) is hidden.
    await toggleDisplay(wrapper)
    await wrapper.find('[data-testid="proxy-sort"] [data-value="delay"]').trigger('click')
    await wrapper.find('[data-testid="hide-failed-nodes"]').trigger('click')
    await flushPromises()
    expect(groupNodeOrder(wrapper, '节点选择')).toEqual(['🇯🇵 日本 01', '🇭🇰 香港 01', '🇺🇸 美国 01'])

    // Retest-failed item is available inside the proxies-more-trigger overflow menu when failed nodes exist.
    await wrapper.find('[data-testid="proxies-more-trigger"]').trigger('click')
    await flushPromises()
    const retestBtn = wrapper.find('[data-testid="retest-failed"]')
    expect(retestBtn.exists()).toBe(true)
    expect(retestBtn.get('.menu-badge').text()).toBe('1')
    const retestSpy = vi.spyOn(store, 'retestFailedNodes').mockResolvedValue(undefined)
    await retestBtn.trigger('click')
    await flushPromises()
    expect(retestSpy).toHaveBeenCalledTimes(1)

    // Simulate active test -> order & hide-failed stay frozen even when streamed delays arrive or a node newly fails.
    store.activeTest.value = { kind: 'all' }
    await flushPromises()
    store.testResults.value = {
      '🇺🇸 美国 01': { delay: 12, failed: false },
      '🇯🇵 日本 01': { delay: null, failed: true },
    }
    await flushPromises()
    expect(groupNodeOrder(wrapper, '节点选择')).toEqual(['🇯🇵 日本 01', '🇭🇰 香港 01', '🇺🇸 美国 01'])

    // Cancel button appears during testing and calls store.cancelNodeTest().
    const cancelBtn = wrapper.find('[data-testid="cancel-node-test"]')
    expect(cancelBtn.exists()).toBe(true)
    const cancelSpy = vi.spyOn(store, 'cancelNodeTest').mockImplementation(async () => {
      store.activeTest.value = null
      return true
    })
    await cancelBtn.trigger('click')
    await flushPromises()
    expect(cancelSpy).toHaveBeenCalledTimes(1)

    // After testing ends, the list re-sorts and applies hideFailed cleanly.
    expect(groupNodeOrder(wrapper, '节点选择')).toEqual(['🇺🇸 美国 01', '🇭🇰 香港 01'])

    // Clicking a node shows switching state and guards against double clicks while in-flight.
    let resolveSelect!: () => void
    const selectSpy = vi.spyOn(store, 'selectNode').mockImplementation(
      () =>
        new Promise((resolve) => {
          resolveSelect = () => resolve(store.snapshot.value)
        }),
    )
    const selectBtn = wrapper.find('[data-group-card="节点选择"] [data-testid="node-select-🇺🇸 美国 01"]')
    await selectBtn.trigger('click')
    await flushPromises()
    expect(wrapper.find('[data-group-card="节点选择"] [data-node="🇺🇸 美国 01"] [data-testid="node-switching"]').exists()).toBe(true)
    await selectBtn.trigger('click')
    expect(selectSpy).toHaveBeenCalledTimes(1)
    resolveSelect()
    await flushPromises()
    expect(wrapper.find('[data-testid="node-switching"]').exists()).toBe(false)
  })
})
