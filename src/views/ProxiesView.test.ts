import { DOMWrapper, flushPromises, mount } from '@vue/test-utils'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'
import { createDemoBackend } from '../lib/demo'
import { applyLocale } from '../lib/i18n'
import { createStore, STORE } from '../lib/store'
import { closeTopLayer } from '../lib/ui/focus'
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

async function openMore(wrapper: Awaited<ReturnType<typeof mountProxies>>['wrapper']) {
  await wrapper.get('[data-testid="proxies-more-trigger"]').trigger('click')
  await flushPromises()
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

describe('proxy group navigation', () => {
  async function mountStrip(compact = false) {
    let measure!: () => void
    vi.stubGlobal('ResizeObserver', class {
      constructor(private callback: () => void) {}
      observe(element: Element) {
        if (element.classList.contains('group-pills-track')) measure = this.callback
      }
      unobserve() {}
      disconnect() {}
    })
    const { wrapper, store } = await mountProxies(compact)
    const bar = wrapper.get('[data-testid="group-jump-bar"]')
    const track = bar.get('.group-pills-track')
    const row = wrapper.get('.proxy-group-nav-row')
    async function resize(content: number, width: number) {
      Object.defineProperty(track.element, 'scrollWidth', { configurable: true, value: content })
      Object.defineProperty(row.element, 'clientWidth', { configurable: true, value: width })
      measure()
      await flushPromises()
    }
    return { wrapper, store, bar, resize }
  }

  it('shows the jump menu only when the names exceed the whole available width', async () => {
    const { wrapper, resize } = await mountStrip()
    const trigger = () => wrapper.find('[data-testid="group-jump-all"]')
    await resize(320, 330)
    expect(trigger().exists()).toBe(false)
    expect(wrapper.get('.proxy-group-nav-row').classes()).not.toContain('overflowing')
    await resize(360, 330)
    expect(trigger().text()).toBe('全部')
    expect(wrapper.get('.proxy-group-nav-row').classes()).toContain('overflowing')
    await trigger().trigger('click')
    await flushPromises()
    expect(document.querySelector('[role="listbox"]')).not.toBeNull()
    await resize(360, 361)
    expect(trigger().exists()).toBe(false)
    expect(wrapper.get('.proxy-group-nav-row').classes()).not.toContain('overflowing')
    expect(document.querySelector('[role="listbox"]')).toBeNull()
    expect(closeTopLayer()).toBe(false)
  })

  it.each([false, true])('jumps by group name without replacing the node filter or exposing hidden groups (compact %s)', async (compact) => {
    const { wrapper, store, bar, resize } = await mountStrip(compact)
    const names = Array.from({ length: 48 }, (_, i) => '🇸🇬 新加坡实验性 IEPL 专线 · 流媒体加速 ' + String(i + 1).padStart(2, '0'))
    const catalog = names.map((name) => group(name, '香港 01', [['香港 01', 30], ['东京 01', 60]]))
    const hidden = { ...catalog[0]!, name: '隐藏分组', hidden: true }
    const auto = { ...catalog[0]!, name: '自动选择', kind: 'auto' as const, group_type: 'url-test' }
    store.snapshot.value = { ...store.snapshot.value, node_catalog: [...catalog, hidden, auto] }
    await flushPromises()
    const nodeSearch = wrapper.get('[data-testid="node-search"]')
    await nodeSearch.setValue('香港')
    await flushPromises()
    await resize(3800, 340)
    expect(bar.findAll('.group-pill')).toHaveLength(48)
    expect(bar.findAll('[aria-current]')).toHaveLength(1)
    const trigger = wrapper.get('[data-testid="group-jump-all"]')
    const target = wrapper.get(`[data-group-card="${names[46]}"]`)
    const scrollCard = vi.fn()
    const scrollTab = vi.fn()
    Object.defineProperty(target.element, 'scrollIntoView', { value: scrollCard })
    Object.defineProperty(bar.findAll('button')[46]!.element, 'scrollIntoView', { value: scrollTab })
    await trigger.trigger('click')
    await flushPromises()
    expect(document.querySelectorAll('[role="option"]')).toHaveLength(48)
    const field = new DOMWrapper(document.querySelector<HTMLInputElement>('input[role="combobox"]')!)
    expect(field.attributes('placeholder')).toBe('搜索分组')
    await field.setValue('加速 47')
    await flushPromises()
    const matches = document.querySelectorAll<HTMLElement>('[role="option"]')
    expect(matches).toHaveLength(1)
    expect(matches[0]!.dataset.optionValue).toBe(names[46])
    expect(matches[0]!.querySelector('mark')?.textContent).toBe('加速 47')
    await field.trigger('keydown', { key: 'Enter' })
    await flushPromises()
    expect(trigger.attributes('aria-expanded')).toBe('false')
    expect((nodeSearch.element as HTMLInputElement).value).toBe('香港')
    expect(bar.get('[aria-current] .node-name-tail').text()).toBe('47')
    // A second scrollIntoView on a tab would cancel the main page's scroll.
    expect(scrollCard).toHaveBeenCalledWith({ block: 'start', behavior: 'instant' })
    expect(scrollTab).not.toHaveBeenCalled()
    expect(target.get('.group-name strong').text()).toBe(names[46])
    expect(target.get('.group-name .node-name-tail').text()).toBe('47')
    await nodeSearch.setValue('')
    await flushPromises()
    expect(target.classes()).toContain('open')
    await trigger.trigger('click')
    await flushPromises()
    document.querySelector<HTMLElement>('[role="option"][aria-selected="true"]')!.click()
    await flushPromises()
    expect(scrollCard).toHaveBeenCalledTimes(2)
  })

  it('moves keyboard focus across the strip without expanding a group until activation', async () => {
    const { bar, resize } = await mountStrip()
    await resize(800, 320)
    const jumps = bar.findAll('button')
    expect(jumps.map((item) => item.attributes('tabindex'))).toEqual(['0', '-1', '-1'])
    await jumps[0]!.trigger('keydown', { key: 'End' })
    expect(document.activeElement).toBe(jumps[2]!.element)
    expect(jumps[2]!.attributes('aria-expanded')).toBe('false')
    await jumps[2]!.trigger('keydown', { key: 'ArrowLeft' })
    expect(document.activeElement).toBe(jumps[1]!.element)
    await jumps[1]!.trigger('click')
    expect(jumps[0]!.attributes('aria-expanded')).toBe('true')
    expect(bar.findAll('[aria-current]')).toHaveLength(1)
    expect(bar.get('[aria-current]').element).toBe(jumps[1]!.element)
  })
})

describe('ProxiesView native layout', () => {
  it('summarises each group in one header row: name, current node · latency, test, menu and expand', async () => {
    const { wrapper } = await mountProxies()
    const head = wrapper.get('[data-group-card="节点选择"] .group-head')
    const toggle = head.get('.group-toggle')
    expect(toggle.get('.group-mark').attributes('aria-hidden')).toBe('true')
    expect(toggle.find('.group-now .region-flag').exists()).toBe(false)
    expect(head.findAll('button').map((button) => button.attributes('data-testid'))).toEqual([
      'group-toggle-节点选择', 'test-group-节点选择', 'group-more-节点选择',
    ])
    expect(toggle.get('.group-name strong').text()).toBe('节点选择')
    expect(toggle.get('.group-now .group-now-name').text()).toContain('日本 01')
    const delay = toggle.get('.group-now .group-delay')
    expect(delay.text()).toBe('450 ms')
    expect(delay.classes()).toContain('fair')
    expect(head.find('[data-testid="test-group-节点选择"]').exists()).toBe(true)
    expect(head.find('.group-chevron').exists()).toBe(true)
    expect(toggle.attributes('aria-expanded')).toBe('true')

    await head.get('.group-chevron').trigger('click')
    expect(wrapper.get('[data-group-card="节点选择"]').classes()).not.toContain('open')
  })

  it('shows the image from the config once painted and falls back to the built-in sign', async () => {
    const { wrapper, store } = await mountProxies()
    const [first, ...rest] = store.snapshot.value.node_catalog
    store.snapshot.value = { ...store.snapshot.value, node_catalog: [{ ...first!, icon: 'https://icons.example.com/a.png' }, ...rest] }
    await flushPromises()
    const mark = () => wrapper.get('[data-group-card="节点选择"] .group-toggle .group-mark')
    expect(mark().get('img').attributes('src')).toBe('https://icons.example.com/a.png')
    expect(mark().find('svg').exists()).toBe(true)
    Object.defineProperty(mark().get('img').element, 'naturalWidth', { value: 32 })
    await mark().get('img').trigger('load')
    expect(mark().find('svg').exists()).toBe(false)
    await mark().get('img').trigger('error')
    expect(mark().find('img').exists()).toBe(false)
    expect(mark().find('svg').exists()).toBe(true)
  })

  it('keeps regular nodes free of hand-drawn flags and shares nodes out by latency', async () => {
    const { wrapper } = await mountProxies()
    expect(wrapper.find('[data-node="日本 01"] .node-flag').exists()).toBe(false)
    expect(wrapper.find('[data-node="日本 01"] .region-flag').exists()).toBe(false)
    const spread = wrapper.get('[data-group-card="节点选择"] [data-testid="latency-spread"]')
    expect(spread.attributes('aria-hidden')).toBe('true')
    expect(spread.find('.fair').exists()).toBe(true)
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

    const delay = () => wrapper.get('[data-group-card="Available"] .group-head .group-delay')
    expect(delay().text()).toBe('305 ms')

    store.activeTest.value = { kind: 'node' }
    store.pendingTests.value = new Set(['自建落地'])
    store.testResults.value['自建落地'] = { delay: 48, failed: false }
    store.pendingTests.value.delete('自建落地')
    await flushPromises()
    expect(delay().text()).toBe('48 ms')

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
    expect(delay().text()).toBe('48 ms')
  })

  it('keeps the idle star and zap in the action row as hover or keyboard focus reveals them', async () => {
    const { wrapper, store } = await mountProxies()
    const card = wrapper.get('[data-node="德国 01"]')
    expect(wrapper.get('.nodes').classes()).toContain('stacked')
    expect(card.get('.node-select .node-name').text()).toBe('德国 01')
    expect(card.findAll('button').map((button) => button.classes()[0])).toEqual(['node-select', 'icon-btn', 'delay'])
    expect(card.get('.node-fav').attributes('tabindex')).toBeUndefined()
    expect(card.get('.delay').classes()).toContain('untested')
    store.testResults.value['德国 01'] = { delay: 128, failed: false }
    await flushPromises()
    expect(card.get('.delay').text()).toBe('128 ms')
    expect(card.get('.delay').classes()).not.toContain('untested')
    const proxiesVue = readFileSync(resolve(process.cwd(), 'src/views/ProxiesView.vue'), 'utf8')
    const hover = proxiesVue.slice(proxiesVue.indexOf('@media (hover: hover) {\n  .page.proxies .node :is(.node-fav'))
    const block = hover.slice(0, hover.indexOf('\n}\n'))
    expect(block).toMatch(/\.node :is\(\.node-fav, \.node-open-auto, \.delay\.untested:not\(\.busy\)\)\s*\{[^}]*opacity:\s*0;/)
    expect(block).toMatch(/\.node:is\(:hover, :focus-within\) :is\(\.node-fav, \.node-open-auto, \.delay\.untested:not\(\.busy\)\)\s*\{[^}]*opacity:\s*1;/)
    expect(block).not.toMatch(/margin[^:]*:\s*-/)
    // Only untested slots fade; measured tones (good/fair/poor/fail) are never hidden, and the button is never removed from the tab order.
    expect(block).not.toMatch(/\.delay(?!\.untested)[^{]*\{[^}]*opacity:\s*0;/)
    expect(block).not.toMatch(/visibility|display:\s*none|tabindex/)
  })

  it('splits a node name before its number and keeps it whole in its text, title, label and highlights', async () => {
    const { wrapper, store } = await mountProxies()
    const names = ['【AAA】🇭🇰 Hong Kong IEPL Line 01', '【AAA】🇭🇰 Hong Kong IEPL Line 02']
    const [group] = store.snapshot.value.node_catalog
    store.snapshot.value = {
      ...store.snapshot.value,
      node_catalog: [{ ...group!, nodes: names.map((name, index) => ({ ...group!.nodes[0]!, name, node_type: 'ss', tags: ['UDP'], selected: index === 0 })) }],
    }
    await flushPromises()
    const card = () => wrapper.get(`[data-node="${names[1]}"]`)
    expect(card().get('.node-name-tail').text()).toBe('Line 02')
    expect(card().get('.node-name').element.textContent).toBe(names[1])
    expect(card().get('.node-name').attributes('title')).toBe(names[1])
    expect(card().get('.node-select').attributes('aria-label')).toBe(`${names[1]}, SS · UDP`)

    // A match across the split stays one mark.
    await wrapper.get('[data-testid="node-search"]').setValue('iepl line')
    await flushPromises()
    expect(card().findAll('mark').map((mark) => mark.text())).toEqual(['IEPL Line'])
    expect(card().get('.node-name').element.textContent).toBe(names[1])
  })

  it('treats brackets as ordinary name text on a card and its automatic target', async () => {
    const { wrapper, store } = await mountProxies(true)
    const bare = '🇸🇬 新加坡实验性 IEPL 专线 1'
    const tagged = '【AAA】🇸🇬 新加坡实验性 IEPL 专线 2'
    const auto = group('自动选择', tagged, [[bare, 180], [tagged, 55]])
    store.snapshot.value = {
      ...store.snapshot.value,
      node_catalog: [
        group('节点选择', bare, [['自动选择', 55], [bare, 180], [tagged, 55]]),
        { ...auto, kind: 'auto', group_type: 'url-test' },
      ],
    }
    await flushPromises()
    const grid = wrapper.get('[data-group-card="节点选择"] .nodes')
    expect(grid.classes()).toContain('stacked')
    expect(grid.get(`[data-node="${bare}"] .node-name`).text()).toBe(bare)
    for (const caption of [grid.get(`[data-node="${tagged}"] .node-name`), grid.get('.node-via-target')]) {
      expect(caption.get('.node-name-head').text()).toContain('【AAA】🇸🇬')
      expect(caption.get('.node-name-tail').text()).toContain('专线 2')
      expect(caption.text()).toContain(tagged)
    }
    await wrapper.get('[data-testid="node-search"]').setValue('AAA】🇸🇬 专线 2')
    await flushPromises()
    const hits = wrapper.get('[data-group-card="节点选择"]').findAll('.node')
    expect(hits).toHaveLength(1)
    expect(hits[0]!.get('.node-name').attributes('title')).toBe(tagged)
    expect(hits[0]!.get('.node-name-head mark').text()).toBe('AAA】🇸🇬')
  })

  it('shows and searches only controller-reported sources and keeps the full node name for actions', async () => {
    const { wrapper, store } = await mountProxies(true)
    const local = '【AAA】🇸🇬 新加坡实验性 IEPL 专线 1'
    const plain = '🇸🇬 新加坡实验性 IEPL 专线 2'
    const remote = '【AAA】🇸🇬 新加坡实验性 IEPL 专线 3 · Premium Streaming · Dedicated Line'
    const selection = group('节点选择', local, [[local, 120], [plain, 80], [remote, 95]])
    selection.nodes[1]!.provider_name = 'AAA'
    selection.nodes[2]!.provider_name = 'SAMPLE'
    store.snapshot.value = { ...store.snapshot.value, node_catalog: [selection] }
    await flushPromises()

    const row = (name: string) => wrapper.get(`[data-node="${name}"]`)
    expect(row(local).find('.node-provider').exists()).toBe(false)
    expect(row(local).get('.node-meta').text()).toBe('VLESS')
    expect(row(plain).get('.node-provider').text()).toBe('AAA')
    expect(row(plain).get('.node-meta').attributes('title')).toBe('AAA · VLESS · UDP')
    expect(row(remote).get('.node-provider').text()).toBe('SAMPLE')
    expect(row(remote).get('.node-name').attributes('title')).toBe(remote)
    expect(row(remote).get('.node-select').attributes('aria-label')).toBe(`${remote}, SAMPLE · VLESS · UDP`)

    await wrapper.get('[data-testid="node-search"]').setValue('sample 专线')
    await flushPromises()
    expect(wrapper.findAll('.node')).toHaveLength(1)
    expect(row(remote).get('.node-provider mark').text()).toBe('SAMPLE')
    const copy = vi.spyOn(store, 'copyText').mockResolvedValue(true)
    await row(remote).get('.node-more').trigger('click')
    await flushPromises()
    document.querySelector<HTMLButtonElement>('[data-testid="mobile-sheet-copy"]')!.click()
    await flushPromises()
    expect(copy).toHaveBeenCalledWith(remote, expect.any(String))
    const select = vi.spyOn(store, 'selectNode').mockResolvedValue(undefined)
    await row(remote).get('.node-select').trigger('click')
    expect(select).toHaveBeenCalledWith('节点选择', remote)
  })

  it('keeps a tested favourite manageable from the two-column phone view and restores the source in the default view', async () => {
    localStorage.setItem('billow:proxy-view', JSON.stringify('dense'))
    const { wrapper, store } = await mountProxies(true)
    const first = '🇯🇵 日本实验性 IEPL 专线 11 | x1.5 | Netflix'
    const other = '🇯🇵 日本实验性 IEPL 专线 21 | x1.5 | Netflix'
    const selection = group('节点选择', first, [[first, null], [other, null]])
    selection.nodes[0]!.provider_name = 'AAA'
    store.snapshot.value = { ...store.snapshot.value, node_catalog: [selection] }
    store.toggleFavoriteNode('节点选择', first)
    await flushPromises()
    const row = () => wrapper.get(`[data-node="${first}"]`)
    expect(wrapper.get('.nodes').classes()).toEqual(expect.arrayContaining(['dense', 'stacked']))
    expect(row().get('.node-provider').text()).toBe('AAA')
    expect(row().get('.node-name').element.textContent).toBe(first)
    expect(row().get('.node-name-tail').text()).toContain('11')
    expect(row().get('.node-name .sr-only').text()).toBe('| x1.5 | Netflix')

    store.testResults.value[first] = { delay: 1290, failed: false }
    await flushPromises()
    expect(row().get('.delay').text()).toBe('1290 ms')
    // Phones keep favouriting in the sheet; the state is still read out with the name.
    expect(row().find('.node-fav').exists()).toBe(false)
    expect(row().get('.node-name-tail').text()).toContain('11')
    expect(row().get('.node-select').attributes('aria-label')).toContain(`已收藏, ${first}, AAA · VLESS`)
    await row().get('.node-more').trigger('click')
    await flushPromises()
    expect(document.querySelector('[data-testid="mobile-node-sheet"]')?.closest('.modal')?.textContent).toContain('AAA · VLESS')
    document.querySelector<HTMLButtonElement>('[data-testid="mobile-sheet-favorite"]')!.click()
    await flushPromises()
    expect(store.isFavoriteNode('节点选择', first)).toBe(false)
    await wrapper.get('[data-testid="toggle-options"]').trigger('click')
    await flushPromises()
    const view = document.querySelector('[data-testid="proxy-view-switch"]')!
    expect(view.querySelector('[data-value="dense"]')?.getAttribute('aria-checked')).toBe('true')
    view.querySelector<HTMLButtonElement>('[data-value="card"]')!.click()
    document.querySelector<HTMLButtonElement>('[data-testid="close-proxy-filters"]')!.click()
    await flushPromises()
    expect(localStorage.getItem('billow:proxy-view')).toBe('"card"')
    expect(wrapper.get('.nodes').classes()).not.toContain('dense')
    expect(row().get('.node-provider').text()).toBe('AAA')
    expect(row().get('.node-type').text()).toBe('VLESS')
    expect(row().get('.node-name').element.textContent).toBe(first)
  })

  it('reads the visible state of smart groups and auto entries out with the node name', async () => {
    const { wrapper, store } = await mountProxies()
    const [group] = store.snapshot.value.node_catalog
    const node = { ...group!.nodes[0]!, node_type: 'ss', tags: ['UDP'], selected: false }
    const auto = (name: string, group_type: string, now: string) => ({
      ...group!, name, group_type, kind: 'auto' as const, now, nodes: [{ ...node, name: 'HK', selected: now === 'HK' }, { ...node, name: 'JP' }],
    })
    const show = async (kernel_running: boolean) => {
      store.snapshot.value = {
        ...store.snapshot.value,
        kernel_running,
        node_catalog: [
          { ...group!, nodes: ['Sites', 'Fast', 'Idle'].map((name) => ({ ...node, name })) },
          auto('Sites', 'smart', 'HK'),
          auto('Fast', 'url-test', 'HK'),
          auto('Idle', 'url-test', ''),
        ],
      }
      await flushPromises()
    }
    const entry = (name: string) => wrapper.get(`[data-group-card="${group!.name}"] [data-node="${name}"]`)
    const label = (name: string) => entry(name).get('.node-select').attributes('aria-label')
    await show(true)
    expect(label('Sites')).toContain('按站点选择出口')
    expect(label('Fast')).toContain('→ HK')
    expect(label('Idle')).toContain('→ 等待测速')
    for (const name of ['Sites', 'Fast', 'Idle']) expect(label(name)).toContain(entry(name).get('.node-via-target').text())
    await show(false)
    expect(label('Idle')).toContain('→ 连接后显示')

    store.snapshot.value = { ...store.snapshot.value, node_catalog: [{ ...group!, group_type: 'smart', kind: 'auto', now: 'HK', nodes: auto('', 'smart', 'HK').nodes }] }
    await flushPromises()
    expect(label('HK')).toBe('最近常用, HK, SS · UDP')
    expect(label('JP')).toBe('JP, SS · UDP')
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

  it('says it is disconnected in one line with a text link that connects, in both languages', async () => {
    const { wrapper, store } = await mountProxies()
    expect(wrapper.find('[data-testid="proxies-connect-bar"]').exists()).toBe(false)
    store.snapshot.value = { ...store.snapshot.value, connected: false, kernel_running: false, offline_node_test: true }
    await flushPromises()
    const link = () => wrapper.get('[data-testid="proxies-connect"]')
    expect(link().text()).toBe('连接')
    expect(link().classes()).toEqual(['link-btn'])
    expect(link().find('svg').exists()).toBe(false)
    expect(wrapper.findAll('.page.proxies .btn.primary')).toHaveLength(0)
    applyLocale('en')
    cleanups.push(() => applyLocale('zh-CN'))
    await flushPromises()
    expect(wrapper.get('[data-testid="proxies-connect-bar"]').text()).toMatch(/^Offline\. .*Connect$/)
    const connect = vi.spyOn(store, 'connect').mockResolvedValue(undefined as never)
    await link().trigger('click')
    expect(connect).toHaveBeenCalledTimes(1)
  })

  it('marks a group under test so its header keeps the controls that otherwise wait for hover', async () => {
    const { wrapper, store } = await mountProxies()
    const classes = (name: string) => wrapper.get(`[data-group-card="${name}"]`).classes()
    expect(classes('节点选择')).not.toContain('testing')
    store.activeTest.value = { kind: 'group', group: '节点选择' }
    await flushPromises()
    expect(classes('节点选择')).toContain('testing')
    expect(classes('流媒体')).not.toContain('testing')

    const css = readFileSync(resolve(process.cwd(), 'src/views/ProxiesView.vue'), 'utf8')
    const rule = css.match(/\n  (\.shell:not\(\.compact\)[^{]*\.group:not\([^{]*)\{\s*opacity: 0;/)![1]!
    for (const part of ['.page.proxies:not(.touch-device)', '.group:not(:hover, .testing)', ':not(.menu-open)', ':not(:has(:focus-visible))', '.group-count', '.group-test', '.group-more']) {
      expect(rule).toContain(part)
    }
    // Hidden by opacity alone: Tab still reaches them. Only devices that can hover hide them.
    expect(css.lastIndexOf('@media', css.indexOf(rule))).toBe(css.lastIndexOf('@media (hover: hover) {', css.indexOf(rule)))
    // Expanding does not depend on hover.
    expect(rule).not.toContain('.group-chevron')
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

  it('keeps search, locate and one 显示 menu in the toolbar, with every option and its current value inside', async () => {
    const { wrapper, store } = await mountProxies()
    const toolbar = wrapper.get('[data-testid="proxy-toolbar"]')
    expect(toolbar.findAll('button').filter((button) => !button.classes().includes('group-pill')).map((button) => button.attributes('data-testid')))
      .toEqual(['locate-active-node', 'toggle-proxy-filters'])
    expect(toolbar.find('[data-testid="group-jump-bar"]').exists()).toBe(true)
    // The primary action is the only filled button.
    expect(wrapper.findAll('.btn.primary').map((button) => button.attributes('data-testid'))).toEqual(['test-all'])

    const trigger = toolbar.get('[data-testid="toggle-proxy-filters"]')
    await openDisplay(wrapper)
    expect(trigger.attributes('aria-expanded')).toBe('true')
    const panel = () => toolbar.find('[data-testid="proxy-filter-drawer"]')
    expect(panel().attributes('role')).toBe('dialog')
    expect(panel().element).toBe(document.activeElement)
    expect(document.querySelector('[aria-modal="true"]')).toBeNull()
    expect(panel().get('[data-testid="proxy-test-url-btn"]').text()).toContain('HTTP · gstatic.com')

    // Changes apply at once, keep the menu open and are remembered under the same keys.
    await panel().get('[data-testid="proxy-sort"] [data-value="delay"]').trigger('click')
    expect(localStorage.getItem('billow:proxy-sort')).toBe('"delay"')
    expect(panel().get('[data-testid="proxy-sort"] [data-value="delay"]').attributes('aria-checked')).toBe('true')
    await panel().get('[data-testid="proxy-view-switch"] [data-value="list"]').trigger('click')
    expect(localStorage.getItem('billow:proxy-view')).toBe('"list"')
    expect(wrapper.get('.nodes').classes()).toContain('list')
    const expand = panel().get('[data-testid="toggle-all"]')
    expect(expand.attributes('aria-checked')).toBe('false')
    await expand.trigger('click')
    expect(expand.attributes('aria-checked')).toBe('true')
    expect(wrapper.findAll('.group.open')).toHaveLength(store.snapshot.value.node_catalog.length)

    await panel().trigger('keydown', { key: 'Escape' })
    expect(panel().exists()).toBe(false)
    expect(document.activeElement).toBe(trigger.element)

    await trigger.trigger('click')
    await flushPromises()
    document.body.dispatchEvent(new MouseEvent('mousedown', { bubbles: true }))
    await flushPromises()
    expect(panel().exists()).toBe(false)
    expect(closeTopLayer()).toBe(false)
  })

  it('counts active filters on the 显示 button, clears them in one click and keeps the search', async () => {
    const { wrapper } = await mountProxies()
    expect(wrapper.find('[data-testid="clear-active-filters"]').exists()).toBe(false)
    await wrapper.get('[data-testid="node-search"]').setValue('01')
    await openDisplay(wrapper)
    // The filters stay folded until asked for, and that choice is remembered.
    expect(wrapper.find('[data-testid="hide-failed-nodes"]').exists()).toBe(false)
    await wrapper.get('[data-testid="toggle-filter-section"]').trigger('click')
    expect(localStorage.getItem('billow:proxy-filters-open')).toBe('true')
    await wrapper.get('[data-testid="hide-failed-nodes"]').trigger('click')
    await wrapper.get('[data-testid="region-filter-HK"]').trigger('click')
    await flushPromises()
    expect(wrapper.get('[data-testid="active-filter-count"]').text()).toBe('2')
    expect(wrapper.get('[data-testid="toggle-proxy-filters"]').attributes('aria-label')).toBe('显示选项，已筛选：香港、隐藏超时')
    expect(localStorage.getItem('billow:proxy-hide-failed')).toBe('true')

    await wrapper.get('[data-testid="clear-active-filters"]').trigger('click')
    await flushPromises()
    expect(wrapper.find('[data-testid="active-filter-count"]').exists()).toBe(false)
    expect(localStorage.getItem('billow:proxy-hide-failed')).toBe('false')
    expect((wrapper.get('[data-testid="node-search"]').element as HTMLInputElement).value).toBe('01')
    expect(wrapper.findAll('[data-group-card="节点选择"] .node')).toHaveLength(5)
  })

  it('opens phone filters in the shared Modal sheet that closes from Done, the backdrop, Escape, a swipe down or system back', async () => {
    const { wrapper } = await mountProxies(true)
    const toolbar = wrapper.get('[data-testid="proxy-toolbar"]')
    const options = toolbar.get('[data-testid="toggle-options"]')
    expect(options.attributes('aria-expanded')).toBe('false')
    const body = () => new DOMWrapper(document.body)

    const open = async () => {
      await options.trigger('click')
      await flushPromises()
      const dialog = body().get('[role="dialog"][aria-modal="true"]')
      expect(dialog.attributes('data-detent')).toBe('medium')
      const sheet = dialog.get('[data-testid="proxy-filter-drawer"]')
      expect(sheet.classes()).toContain('sheet')
      // Rendered through the shared Modal, outside the sticky toolbar.
      expect(toolbar.find('[data-testid="proxy-filter-drawer"]').exists()).toBe(false)
      expect(dialog.get('.modal-head h2').text()).toBe('显示')
      expect(sheet.find('[data-testid="proxy-sort"]').exists()).toBe(true)
      expect(sheet.find('[data-testid="proxy-region-filters"]').exists()).toBe(true)
      return dialog
    }
    const closed = async () => {
      await flushPromises()
      expect(document.querySelector('[data-testid="proxy-filter-drawer"]')).toBeNull()
      expect(options.attributes('aria-expanded')).toBe('false')
    }

    const dialog = await open()
    await dialog.get('[data-testid="close-proxy-filters"]').trigger('click')
    await closed()

    await open()
    await body().get('.overlay').trigger('mousedown')
    await closed()

    // Focus stays trapped inside the sheet: Tab from the last control wraps to the first.
    const trapped = await open()
    const focusable = trapped.element.querySelectorAll<HTMLElement>('button:not([disabled])')
    const last = focusable[focusable.length - 1]!
    last.focus()
    document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Tab', bubbles: true, cancelable: true }))
    expect(document.activeElement).toBe(focusable[0])
    document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true, cancelable: true }))
    await closed()

    // Swipe down on the sheet header dismisses it like every other bottom sheet.
    document.documentElement.classList.add('compact')
    try {
      const swiped = await open()
      const head = swiped.get('.modal-head').element
      const touch = (type: string, y: number) => {
        const event = new Event(type, { bubbles: true, cancelable: true }) as Event & { touches: { clientX: number; clientY: number }[] }
        Object.defineProperty(event, 'touches', { value: type === 'touchend' ? [] : [{ clientX: 100, clientY: y }] })
        head.dispatchEvent(event)
      }
      touch('touchstart', 100)
      touch('touchmove', 140)
      touch('touchmove', 260)
      touch('touchend', 260)
      await closed()
    } finally {
      document.documentElement.classList.remove('compact')
    }

    await open()
    expect(closeTopLayer()).toBe(true)
    await closed()
    expect(closeTopLayer()).toBe(false)

    // A filter chosen in the sheet stays announced on the button and can be cleared there.
    const withFilter = await open()
    await withFilter.get('[data-testid="hide-failed-nodes"]').trigger('click')
    await withFilter.get('[data-testid="close-proxy-filters"]').trigger('click')
    await closed()
    expect(toolbar.get('[data-testid="active-filter-count"]').text()).toBe('1')
    await toolbar.get('[data-testid="clear-active-filters"]').trigger('click')
    expect(toolbar.find('[data-testid="active-filter-count"]').exists()).toBe(false)
  })

  it('never restores a phone filter sheet left open on a previous visit', async () => {
    localStorage.setItem('billow:proxy-options-open', 'true')
    const { wrapper } = await mountProxies(true)
    expect(wrapper.find('[data-testid="proxy-filter-drawer"]').exists()).toBe(false)
  })

  it('renders exit-first ChainPath headers with fold enabled and expandable relay details', async () => {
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
          now: '落地 01',
          sort: 'default',
          pinnable: false,
          fixed: null,
          hidden: false,
          icon: null,
          nodes: [
            {
              name: '落地 01',
              node_type: 'vless',
              tags: ['UDP', 'chained'],
              dialer_proxy: '中转 01',
              selected: true,
              delay_ms: 95,
              failed: false,
            },
          ],
        },
      ],
    }
    const wrapper = mount(ProxiesView, {
      attachTo: document.body,
      props: { compact: false },
      global: { provide: { [STORE]: store } },
    })
    cleanups.push(() => {
      wrapper.unmount()
      store.stop()
    })
    await flushPromises()

    const head = wrapper.get('[data-group-card="节点选择"] .group-head')
    // Exit-first fold container is active on both desktop and compact so @container rules govern legibility.
    expect(head.find('.group-now .chain-box').exists()).toBe(true)
    expect(head.get('.group-now .chain-exit').text()).toContain('落地 01')
    const relayBadge = head.get('[data-testid="chain-relay-badge"]')
    expect(relayBadge.text()).toBe('链式')

    await relayBadge.trigger('click')
    await flushPromises()
    const detail = document.body.querySelector<HTMLElement>('[data-testid="chain-detail"]')
    expect(detail).not.toBeNull()
    expect(detail!.textContent).toContain('中转 01')
    expect(detail!.textContent).toContain('落地 01')
    // Expanding chain details must not toggle the group card closed.
    expect(wrapper.get('[data-group-card="节点选择"]').classes()).toContain('open')
  })

  it('keeps proxies styling isolated from shared tokens, palettes, and base sheets', () => {
    const shared = ['src/styles/tokens.css', 'src/styles/palettes.css', 'src/styles/base.css']
      .map((file) => readFileSync(resolve(process.cwd(), file), 'utf8'))
      .join('\n')
    expect(shared).not.toMatch(/\.page\.proxies|\.proxies-toolbar|\.group-toggle|\.nodes[\s.:{]/)
  })

  it('keeps desktop auto/smart group cues flush beside ChainPath and strips box fill from chained node metadata', () => {
    const proxiesVue = readFileSync(resolve(process.cwd(), 'src/views/ProxiesView.vue'), 'utf8')
    const sharedCss = readFileSync(resolve(process.cwd(), 'src/styles/views/proxies.css'), 'utf8')
    expect(proxiesVue).toMatch(/\n\.page\.proxies\s+\.group-now\s*\{[^}]*container-type:\s*inline-size;/)
    expect(proxiesVue).toMatch(/\n\.page\.proxies\s+\.group-now\s+\.chain-box\s*\{[^}]*flex:\s*0 1 auto;[^}]*container-type:\s*normal;/)
    expect(sharedCss).toMatch(/\.node-tag\.chained\s*\{[^}]*background:\s*transparent;/)
  })

  it('draws nodes with one hairline edge and no fill, marks the picked one by tint and gives touch controls 44px', () => {
    const proxiesVue = readFileSync(resolve(process.cwd(), 'src/views/ProxiesView.vue'), 'utf8')
    const style = proxiesVue.slice(proxiesVue.indexOf('<style>')).replace(/\/\*[\s\S]*?\*\//g, '')
    const body = (selector: string) => {
      const start = style.indexOf(`\n${selector} {`)
      expect(start, selector).toBeGreaterThan(-1)
      return style.slice(style.indexOf('{', start) + 1, style.indexOf('}', start))
    }
    expect(proxiesVue).not.toContain('var(--hero-glow)')
    // Cards and their nodes share one quiet edge, which high contrast darkens.
    expect(body('.page.proxies .group')).toContain('border: 1px solid var(--card-border-subtle);')
    expect(body('.page.proxies .group')).not.toContain('box-shadow')
    expect(body('.page.proxies .node')).toContain('border: 1px solid var(--card-border-subtle);')
    expect(body('.page.proxies .node')).not.toMatch(/(^|\s)(background|box-shadow):/)
    expect(body('.page.proxies .node.switching,\n.page.proxies .node.selected')).toMatch(/^\s*border-color: var\(--accent-border\);\s*background: var\(--accent-soft\);\s*$/)
    expect(body('.page.proxies .node.selected .node-name')).toContain('color: var(--accent-ink);')
    expect(style).toMatch(/@media \(hover: hover\) \{\s*\.page\.proxies \.node:hover:not\(\.locked\) \{\s*background: var\(--hover\);/)
    expect(style).toMatch(/\.node-select:focus-visible::before \{\s*outline: 2px solid var\(--accent-ring\);/)
    expect(style).toMatch(/@media \(prefers-contrast: more\), \(forced-colors: active\) \{\s*\.page\.proxies \.node\.selected \{\s*outline:/)
    // Rows of a list are told apart by separators, so their edge is off; the batch ring is a shadow of its own.
    for (const [, head, rule] of style.matchAll(/([^{}]+)\{([^{}]*)\}/g)) {
      if (!head!.split(',').some((part) => /\.node(\.[\w-]+)*$/.test(part.trim()))) continue
      if (/box-shadow:/.test(rule!) && !/located/.test(head!)) expect(head!.trim()).toBe('.page.proxies .node.batch-selected')
    }
    expect(style).toMatch(/:is\(\.page\.proxies \.nodes\.list, \.compact \.page\.proxies \.nodes:not\(\.dense\)\) \.node \{\s*border-color: transparent;/)
    // A picked batch node wins over the one in use at equal specificity (R10).
    expect(style.indexOf('\n.page.proxies .node.batch-selected {')).toBeGreaterThan(style.indexOf('\n.page.proxies .node.selected {'))

    expect(body('.page.proxies .node-more')).toMatch(/width: var\(--touch-min\);[^}]*height: var\(--touch-min\);/)
    expect(style).toMatch(/\.compact \.page\.proxies :is\(\.group-more, \.group-chevron\)\s*\{[^}]*height:\s*var\(--touch-min\);/)
    // Sticky headers dock below the toolbar.
    expect(body('.page.proxies .group.open .group-head')).toMatch(/position:\s*sticky;[^}]*top:\s*var\(--toolbar-h\);[^}]*z-index:\s*3;[^}]*background:\s*var\(--surface\);/)
    expect(style).toMatch(/\.compact\s+\.page\.proxies\s+\.group\.open\s+\.group-head\s*\{[^}]*top:\s*calc\(var\(--safe-top\) \+ var\(--toolbar-h\)\);/)
    expect(body('.page.proxies .proxies-toolbar')).toContain('background: var(--glass);')
  })

  it('goes from 2 to 5 or more columns with the panel width, 4 in the default window', () => {
    const proxiesVue = readFileSync(resolve(process.cwd(), 'src/views/ProxiesView.vue'), 'utf8')
    const grid = String.raw`\s*\.shell:not\(\.compact\) \.page\.proxies \.nodes:not\(\.list\) \{\s*grid-template-columns: `
    expect(proxiesVue).toMatch(new RegExp(String.raw`\n${grid}repeat\(2, `))
    // The panel of a 1280px window is about 1040 to 1070px wide beside the open sidebar.
    for (const [width, columns] of [[740, '3, '], [960, '4, '], [1300, 'auto-fill, minmax\\(232px, ']] as const) {
      expect(proxiesVue).toMatch(new RegExp(String.raw`@container main \(min-width: ${width}px\) \{${grid}repeat\(${columns}`))
    }
  })

  it('keeps only ··· on a phone group header, with the size and the latency test in its menu', async () => {
    const { wrapper, store } = await mountProxies(true)
    const head = wrapper.get('[data-group-card="节点选择"] .group-head')
    expect(head.findAll('button').map((button) => button.attributes('data-testid'))).toEqual(['group-toggle-节点选择', 'group-more-节点选择'])
    expect(head.find('.group-count').exists()).toBe(false)
    expect(head.find('.group-health').exists()).toBe(true)
    const test = vi.spyOn(store, 'testGroup').mockResolvedValue(undefined as never)
    const item = await groupMenuItem(wrapper, '节点选择', 'group-menu-test-节点选择')
    expect(item!.closest('[role="menu"], .menu')!.textContent).toContain('5 个节点')
    item!.click()
    await flushPromises()
    expect(test).toHaveBeenCalledWith('节点选择')
  })

  it('clears the sticky group header height in locateActiveNode, docks open groups in scrollToGroup, and raises z-index while group menu is open', async () => {
    const { wrapper } = await mountProxies(false)
    const toolbar = wrapper.get('[data-testid="proxy-toolbar"]').element as HTMLElement
    const groupCard = wrapper.get('[data-group-card="节点选择"]').element as HTMLElement
    const groupHead = wrapper.get('[data-group-card="节点选择"] .group-head').element as HTMLElement
    const activeNode = wrapper.get('[data-group-card="节点选择"] [data-node="日本 01"]').element as HTMLElement

    vi.spyOn(toolbar, 'getBoundingClientRect').mockReturnValue({ height: 84, top: 0, bottom: 84 } as DOMRect)
    vi.spyOn(groupHead, 'getBoundingClientRect').mockReturnValue({ height: 54, top: 84, bottom: 138 } as DOMRect)
    const scrollNode = vi.fn()
    Object.defineProperty(activeNode, 'scrollIntoView', { value: scrollNode })

    await wrapper.get('[data-testid="locate-active-node"]').trigger('click')
    await flushPromises()
    // 84 (toolbar) + 54 (sticky group head) + 12 (TOOLBAR_GAP) = 150px
    expect(activeNode.style.scrollMarginTop).toBe('150px')
    expect(scrollNode).toHaveBeenCalledWith({ block: 'center', behavior: 'smooth' })

    // Jumping to an open group docks its sticky header flush under the toolbar (84px).
    const secondCard = wrapper.get('[data-group-card="流媒体"]').element as HTMLElement
    const scrollGroup = vi.fn()
    Object.defineProperty(secondCard, 'scrollIntoView', { value: scrollGroup })
    await wrapper.get('[data-testid="jump-group-流媒体"]').trigger('click')
    await flushPromises()
    expect(secondCard.style.scrollMarginTop).toBe('84px')
    expect(scrollGroup).toHaveBeenCalledWith({ block: 'start', behavior: 'smooth' })

    // Collapsing a scrolled-past open group snaps it below the toolbar with breathing room (84 + 12 = 96px).
    vi.spyOn(groupCard, 'getBoundingClientRect').mockReturnValue({ top: -120, bottom: 200, height: 320 } as DOMRect)
    const scrollFirst = vi.fn()
    Object.defineProperty(groupCard, 'scrollIntoView', { value: scrollFirst })
    await wrapper.get('[data-testid="group-toggle-节点选择"]').trigger('click')
    await flushPromises()
    expect(groupCard.style.scrollMarginTop).toBe('96px')
    expect(scrollFirst).toHaveBeenCalledWith({ block: 'start', behavior: 'instant' })

    // Opening a group menu marks its sticky header with .menu-open so the menu paints above later sticky headers.
    const secondHead = wrapper.get('[data-group-card="流媒体"] .group-head')
    expect(secondHead.classes()).not.toContain('menu-open')
    await wrapper.get('[data-testid="group-more-流媒体"]').trigger('click')
    await flushPromises()
    expect(secondHead.classes()).toContain('menu-open')
  })

  it('keeps hover-free touch action triggers and long-press sheet on wide-screen landscape tablets (compact=false)', async () => {
    vi.useFakeTimers()
    try {
      const { wrapper, store } = await mountProxies(false)
      // Desktop mouse layout has no resident .node-more trigger.
      expect(wrapper.classes()).not.toContain('touch-device')
      expect(wrapper.find('[data-testid="node-actions-日本 01"]').exists()).toBe(false)

      // Landscape iPad / Android tablet uses wide layout (compact=false) with touch interactions enabled.
      const info = await store.backend.appInfo()
      store.app.value = { ...info, platform: 'ios' }
      await flushPromises()

      expect(wrapper.classes()).toContain('touch-device')
      const moreBtn = wrapper.get('[data-testid="node-actions-日本 01"]')
      await moreBtn.trigger('click')
      await flushPromises()
      expect(document.querySelector('[data-testid="mobile-node-sheet"]')).not.toBeNull()
      document.querySelector<HTMLButtonElement>('[data-testid="mobile-sheet-favorite"]')!.click()
      await flushPromises()
      expect(store.isFavoriteNode('节点选择', '日本 01')).toBe(true)

      // Long-press also opens the touch action sheet on wide-screen tablets.
      const card = wrapper.get('[data-group-card="节点选择"] [data-node="香港 01"]')
      await card.trigger('pointerdown', { button: 0, pointerType: 'touch', clientX: 80, clientY: 120 })
      await vi.advanceTimersByTimeAsync(500)
      await flushPromises()
      expect(document.querySelector('[data-testid="mobile-node-sheet"]')).not.toBeNull()
    } finally {
      vi.useRealTimers()
    }
  })
})

describe('ProxiesView focused rows (R3)', () => {
  it('shows only name, protocol and latency on a row and keeps the full list in the title and label', async () => {
    const { wrapper, store } = await mountProxies()
    const [first] = store.snapshot.value.node_catalog
    const nodes = first!.nodes.map((node) => ({ ...node, tags: ['UDP', 'Reality', 'Vision', 'chained'], dialer_proxy: '中转 01' }))
    store.snapshot.value = { ...store.snapshot.value, node_catalog: [{ ...first!, nodes }] }
    await flushPromises()
    const row = wrapper.get('[data-node="日本 01"]')
    expect(row.text().replace(/\s+/g, ' ')).toMatch(/^日本 01 ?VLESS ?450 ms$/)
    // The one in use is told by its tint and state, not by another icon.
    expect(row.find('svg.node-check, .node-select svg').exists()).toBe(false)
    expect(row.classes()).toContain('selected')
    expect(row.get('.node-select').attributes('aria-pressed')).toBe('true')
    const full = 'VLESS · UDP · Reality · Vision · 链式（前置：中转 01）'
    expect(row.get('[data-testid="node-meta"]').attributes('title')).toBe(full)
    expect(row.get('.node-select').attributes('aria-label')).toBe(`日本 01, ${full}`)
  })

  it('keeps counts in the accessible names and titles without crowding the group navigation', async () => {
    const { wrapper } = await mountProxies()
    expect(wrapper.find('.page-header p').exists()).toBe(false)
    expect(wrapper.get('.page-header-actions > .sr-only').text()).toBe('3 个代理组')
    expect(wrapper.find('.group-pill-count').exists()).toBe(false)
    const jumps = wrapper.findAll('.group-pill')
    // Names only: the icons are in the group headers.
    expect(jumps.some((item) => item.find('.group-mark, svg').exists())).toBe(false)
    expect(jumps.map((item) => item.attributes('aria-current'))).toEqual(['location', undefined, undefined])
    expect(jumps.map((item) => item.get('.sr-only').text())).toEqual(['5 个节点', '2 个节点', '1 个节点'])
    expect(jumps[0]!.attributes('title')).toBe('节点选择 · 5 个节点')
    expect(jumps[1]!.attributes('aria-expanded')).toBe('false')
    await jumps[1]!.trigger('click')
    expect(jumps[1]!.attributes('aria-expanded')).toBe('true')
  })

  it('marks groups with long names and avoids repeating DIRECT on the protocol line', async () => {
    const { wrapper, store } = await mountProxies()
    expect(wrapper.get('.nodes').classes()).not.toContain('long-names')
    store.snapshot.value = {
      ...store.snapshot.value,
      node_catalog: [group('节点选择', 'DIRECT', [['DIRECT', null], ['🇭🇰 Hong Kong 01 | x1.5', 42]])],
    }
    store.snapshot.value.node_catalog[0]!.nodes[0]!.node_type = 'direct'
    await flushPromises()
    expect(wrapper.get('.nodes').classes()).toContain('long-names')
    const direct = wrapper.get('[data-node="DIRECT"]')
    expect(direct.get('.node-select').attributes('aria-label')).toBe('DIRECT, UDP')
    expect(direct.find('.node-meta').exists()).toBe(false)
  })

  it('disables the toolbar locate button on desktop and phones when nothing is selected', async () => {
    const { wrapper, store } = await mountProxies()
    store.snapshot.value = {
      ...store.snapshot.value,
      node_catalog: store.snapshot.value.node_catalog.map((item) => ({ ...item, now: '', nodes: item.nodes.map((node) => ({ ...node, selected: false })) })),
    }
    await flushPromises()
    const locateBtn = wrapper.get('[data-testid="locate-active-node"]')
    expect(locateBtn.attributes('disabled')).toBeDefined()
    expect(locateBtn.attributes('title')).toBe('未选择')

    const mobile = await mountProxies(true)
    const locate = () => mobile.wrapper.get('[data-testid="proxy-toolbar"] [data-testid="locate-active-node"]')
    expect(locate().attributes('disabled')).toBeUndefined()
    mobile.store.snapshot.value = {
      ...mobile.store.snapshot.value,
      node_catalog: mobile.store.snapshot.value.node_catalog.map((item) => ({ ...item, now: '', nodes: item.nodes.map((node) => ({ ...node, selected: false })) })),
    }
    await flushPromises()
    expect(locate().attributes('disabled')).toBeDefined()
  })

  it.each([{ key: 'F10', shiftKey: true }, { key: 'ContextMenu' }])('opens the node menu from the keyboard ($key), enters the detail and returns focus', async (keys) => {
    const { wrapper } = await mountProxies()
    const select = wrapper.get<HTMLButtonElement>('[data-group-card="节点选择"] [data-testid="node-select-香港 01"]')
    expect(select.attributes('aria-keyshortcuts')).toBe('Shift+F10')
    select.element.focus()
    await select.trigger('keydown', { key: 'F10' })
    expect(document.querySelector('[data-testid="context-menu"]')).toBeNull()

    await select.trigger('keydown', keys)
    await flushPromises()
    const menu = () => document.querySelector<HTMLElement>('[data-testid="context-menu"]')
    expect(menu()!.contains(document.activeElement)).toBe(true)
    document.activeElement!.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true, cancelable: true }))
    await flushPromises()
    expect(menu()).toBeNull()
    expect(document.activeElement).toBe(select.element)

    await select.trigger('keydown', keys)
    await flushPromises()
    menu()!.querySelector<HTMLElement>('[data-menu-item="detail"]')!.click()
    await vi.dynamicImportSettled()
    await vi.waitFor(() => expect(document.querySelector('[role="dialog"]')?.textContent).toContain('香港 01'))
  })

  it('opens the phone action sheet from the same keys', async () => {
    const { wrapper } = await mountProxies(true)
    await wrapper.get('[data-testid="node-select-香港 01"]').trigger('keydown', { key: 'F10', shiftKey: true })
    await flushPromises()
    expect(document.querySelector('[data-testid="mobile-node-sheet"]')).not.toBeNull()
  })
})

describe('ProxiesView pin to Home (R4)', () => {
  afterEach(() => applyLocale('zh-CN'))

  for (const compact of [false, true]) {
    it(`toggles the Home pin from the menu of a folded group (${compact ? 'phone' : 'desktop'})`, async () => {
      const { wrapper, store } = await mountProxies(compact)
      const toggle = vi.spyOn(store, 'toggleHomePinnedGroup')
      expect(wrapper.get('[data-group-card="流媒体"]').classes()).not.toContain('open')
      const pin = () => groupMenuItem(wrapper, '流媒体', 'proxies-pin-group-流媒体')
      expect((await pin())!.textContent).toContain('在首页置顶')
      ;(await pin())!.click()
      await flushPromises()
      expect(toggle).toHaveBeenCalledWith('流媒体')
      expect(store.homePinnedGroups.value).toEqual(['流媒体'])
      expect((await pin())!.textContent).toContain('取消在首页置顶')

      // External changes (Home, sync) are reflected in the open menu.
      store.setHomePinnedGroups([])
      await flushPromises()
      expect((await pin())!.textContent).not.toContain('取消')
    })
  }

  it('labels the pin in English', async () => {
    applyLocale('en')
    const { wrapper } = await mountProxies()
    const pin = await groupMenuItem(wrapper, 'OpenAI', 'proxies-pin-group-OpenAI')
    expect(pin!.textContent).toContain('Pin to Home')
    pin!.click()
    await flushPromises()
    expect((await groupMenuItem(wrapper, 'OpenAI', 'proxies-pin-group-OpenAI'))!.textContent).toContain('Unpin from Home')
  })
})

describe('ProxiesView competitive parity enhancements (R2)', () => {
  it('offers retest failed in the group menu only for groups with failed nodes and calls store.retestFailedNodes(group)', async () => {
    const { wrapper, store } = await mountProxies()
    // 节点选择 has 新加坡 01 failed; 流媒体 has no failed nodes
    expect(await groupMenuItem(wrapper, '流媒体', 'retest-failed-group-流媒体')).toBeNull()
    await wrapper.get('[data-testid="group-more-流媒体"]').trigger('click')
    const retest = await groupMenuItem(wrapper, '节点选择', 'retest-failed-group-节点选择')
    expect(retest!.textContent).toContain('重测失败')

    const spy = vi.spyOn(store, 'retestFailedNodes').mockResolvedValue(undefined as never)
    retest!.click()
    expect(spy).toHaveBeenCalledWith('节点选择')
  })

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

  it('hides auto strategy groups by default and reveals them via the 显示 menu switch', async () => {
    const store = createStore(createDemoBackend())
    store.snapshot.value = {
      ...store.snapshot.value,
      connected: true,
      kernel_running: true,
      active_id: 'demo',
      node_catalog: [
        group('节点选择', '香港 01', [['香港 01', 80]]),
        {
          name: '自动选择',
          kind: 'auto',
          group_type: 'url-test',
          now: '香港 01',
          sort: 'default',
          pinnable: true,
          fixed: null,
          hidden: false,
          icon: null,
          nodes: [
            { name: '香港 01', node_type: 'vless', tags: ['UDP'], selected: true, delay_ms: 80, failed: false },
            { name: '日本 01', node_type: 'trojan', tags: ['UDP'], selected: false, delay_ms: 120, failed: false },
          ],
        },
      ],
    }
    const wrapper = mount(ProxiesView, {
      attachTo: document.body,
      props: { compact: false },
      global: { provide: { [STORE]: store } },
    })
    cleanups.push(() => {
      wrapper.unmount()
      store.stop()
    })
    await flushPromises()

    // Default off: auto group is hidden
    expect(wrapper.find('[data-group-card="自动选择"]').exists()).toBe(false)

    await openDisplay(wrapper)
    const toggle = wrapper.get('[data-testid="toggle-show-auto-groups"]')
    expect(toggle.attributes('aria-checked')).toBe('false')
    await toggle.trigger('click')
    await flushPromises()
    expect(toggle.attributes('aria-checked')).toBe('true')
    expect(localStorage.getItem('billow:proxy-show-auto-groups')).toBe('true')
    expect(wrapper.find('[data-group-card="自动选择"]').exists()).toBe(true)

    // Turn off again -> hides auto group
    await toggle.trigger('click')
    await flushPromises()
    expect(wrapper.find('[data-group-card="自动选择"]').exists()).toBe(false)
  })

  it('opens node detail/share modal and bandwidth test from desktop context menu (with in-place probe enable when off)', async () => {
    const { wrapper, store } = await mountProxies(false)
    store.snapshot.value = {
      ...store.snapshot.value,
      settings: { ...store.snapshot.value.settings, node_probe: true },
    }
    await flushPromises()
    vi.spyOn(store.backend, 'nodeDetail').mockResolvedValue({
      name: '香港 01',
      protocol: 'vless',
      source: 'profile',
      provider: null,
      server: 'hk.example.com',
      port: 443,
      transport: 'tcp',
      tls: true,
      sni: 'hk.example.com',
      udp: true,
      dialer_proxy: null,
      tags: ['UDP'],
      insecure: [],
      fields: [{ key: 'uuid', value: 'secret-uuid', sensitive: true }],
      share_uri: 'vless://secret-uuid@hk.example.com:443#HK',
      share_unsupported_reason: null,
      has_sensitive_fields: true,
      stripped_keys: [],
      raw_yaml: 'name: 香港 01\ntype: vless',
    })

    await wrapper.get('[data-group-card="节点选择"] [data-node="香港 01"]').trigger('contextmenu')
    await flushPromises()
    document.querySelector<HTMLElement>('[data-testid="context-menu"] [data-menu-item="bandwidth"]')!.click()
    await flushPromises()
    expect(store.bandwidthTestRequest.value).toMatchObject({ node: '香港 01', label: '香港 01' })

    await wrapper.get('[data-group-card="节点选择"] [data-node="香港 01"]').trigger('contextmenu')
    await flushPromises()
    document.querySelector<HTMLElement>('[data-testid="context-menu"] [data-menu-item="detail"]')!.click()
    await vi.dynamicImportSettled()
    await vi.waitFor(() => {
      expect(document.querySelector('[data-testid="node-detail-basic"]')).not.toBeNull()
    })
    expect(document.querySelector('[data-testid="node-field-uuid"]')?.textContent?.trim()).toBe('••••••••')
  })

  it('lists tags and the dialer that only the kernel reports in the node detail (R3)', async () => {
    const { wrapper, store } = await mountProxies(false)
    const base = {
      name: '香港 01',
      protocol: 'vless',
      source: 'profile' as const,
      provider: null,
      server: 'hk.example.com',
      port: 443,
      transport: 'tcp',
      tls: true,
      sni: null,
      udp: true,
      dialer_proxy: null,
      tags: ['UDP', 'Reality'],
      insecure: [],
      fields: [],
      share_uri: null,
      share_unsupported_reason: null,
      has_sensitive_fields: false,
      stripped_keys: [],
      raw_yaml: null,
    }
    vi.spyOn(store.backend, 'nodeDetail').mockResolvedValue(base)
    const report = (tags: string[], dialer_proxy: string | null) => {
      store.snapshot.value = {
        ...store.snapshot.value,
        node_catalog: store.snapshot.value.node_catalog.map((item) => ({
          ...item,
          nodes: item.nodes.map((node) => (node.name === '香港 01' ? { ...node, tags, dialer_proxy } : node)),
        })),
      }
    }
    report(['UDP', 'XUDP'], null)
    await flushPromises()
    await wrapper.get('[data-group-card="节点选择"] [data-node="香港 01"]').trigger('contextmenu')
    await flushPromises()
    document.querySelector<HTMLElement>('[data-testid="context-menu"] [data-menu-item="detail"]')!.click()
    await vi.dynamicImportSettled()
    const cell = (label: string) =>
      [...document.querySelectorAll('[data-testid="node-detail-basic"] .node-detail-cell')]
        .find((item) => item.querySelector('dt')?.textContent === label)
        ?.querySelector('dd')?.textContent
    await vi.waitFor(() => expect(cell('标签')).toBe('UDP · Reality · XUDP'))
    expect(cell('链式前置')).toBeUndefined()

    // A runtime dialer gets its own cell instead of a bare "chained" tag.
    report(['UDP', 'chained'], '日本 01')
    await flushPromises()
    expect(cell('标签')).toBe('UDP · Reality')
    expect(cell('链式前置')).toBe('日本 01')
  })

  it('supports mobile anti-misclick long press and node action drawer with test, probe, bandwidth, detail, favorite and pin', async () => {
    vi.useFakeTimers()
    try {
      const store = createStore(createDemoBackend())
      store.snapshot.value = {
        ...store.snapshot.value,
        connected: true,
        kernel_running: true,
        active_id: 'demo',
        settings: { ...store.snapshot.value.settings, node_probe: true },
        node_catalog: [
          {
            name: '自动选择',
            kind: 'auto',
            group_type: 'url-test',
            now: '香港 01',
            sort: 'default',
            pinnable: true,
            fixed: null,
            hidden: false,
            icon: null,
            nodes: [
              { name: '香港 01', node_type: 'vless', tags: ['UDP'], selected: true, delay_ms: 80, failed: false },
              { name: '日本 01', node_type: 'trojan', tags: ['UDP'], selected: false, delay_ms: 120, failed: false },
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
      })
      await flushPromises()

      const nodeCard = wrapper.get('[data-group-card="自动选择"] [data-node="日本 01"]')

      // Dragging >10px cancels long press (anti-misclick while scrolling)
      await nodeCard.trigger('pointerdown', { button: 0, pointerType: 'touch', clientX: 50, clientY: 100 })
      await nodeCard.trigger('pointermove', { clientX: 50, clientY: 120 })
      await vi.advanceTimersByTimeAsync(600)
      expect(document.querySelector('[data-testid="mobile-node-sheet"]')).toBeNull()

      // Holding still for 480ms opens mobile node action sheet
      await nodeCard.trigger('pointerdown', { button: 0, pointerType: 'touch', clientX: 50, clientY: 100 })
      await vi.advanceTimersByTimeAsync(500)
      await flushPromises()
      expect(document.querySelector('[data-testid="mobile-node-sheet"]')).not.toBeNull()
      expect(document.querySelector('[data-testid="mobile-sheet-pin"]')).not.toBeNull()
      expect(document.querySelector('[data-testid="mobile-sheet-test"]')).not.toBeNull()
      expect(document.querySelector('[data-testid="mobile-sheet-probe"]')).not.toBeNull()
      expect(document.querySelector('[data-testid="mobile-sheet-bandwidth"]')).not.toBeNull()
      expect(document.querySelector('[data-testid="mobile-sheet-detail"]')).not.toBeNull()

      // Trigger probe from mobile action sheet
      document.querySelector<HTMLButtonElement>('[data-testid="mobile-sheet-probe"]')!.click()
      await flushPromises()
      expect(store.networkCheck.value).toMatchObject({ tab: 'services', nodes: ['日本 01'], label: '日本 01' })

      // Lightweight trigger button also opens mobile action sheet and supports favorite + pin
      await wrapper.get('[data-testid="node-actions-日本 01"]').trigger('click')
      await flushPromises()
      document.querySelector<HTMLButtonElement>('[data-testid="mobile-sheet-favorite"]')!.click()
      await flushPromises()
      expect(store.isFavoriteNode('自动选择', '日本 01')).toBe(true)

      const selectSpy = vi.spyOn(store, 'selectNode').mockResolvedValue(undefined as never)
      await wrapper.get('[data-testid="node-actions-日本 01"]').trigger('click')
      await flushPromises()
      document.querySelector<HTMLButtonElement>('[data-testid="mobile-sheet-pin"]')!.click()
      await flushPromises()
      expect(selectSpy).toHaveBeenCalledWith('自动选择', '日本 01')

      // Holding > 830ms before releasing still suppresses the trailing click (no accidental node switch)
      selectSpy.mockClear()
      await nodeCard.trigger('pointerdown', { button: 0, pointerType: 'touch', clientX: 50, clientY: 100 })
      await vi.advanceTimersByTimeAsync(1200)
      await flushPromises()
      expect(document.querySelector('[data-testid="mobile-node-sheet"]')).not.toBeNull()
      await nodeCard.trigger('pointerup')
      await wrapper.get('[data-testid="node-select-日本 01"]').trigger('click')
      await flushPromises()
      expect(selectSpy).not.toHaveBeenCalled()

      // The finger lifts over the open sheet: without its emulated click the sheet stays open
      const lift = () => new Event('touchend', { bubbles: true, cancelable: true })
      await nodeCard.trigger('pointerdown', { button: 0, pointerType: 'touch', clientX: 50, clientY: 100 })
      await vi.advanceTimersByTimeAsync(700)
      await nodeCard.trigger('pointerup')
      const afterHold = lift()
      nodeCard.element.dispatchEvent(afterHold)
      expect(afterHold.defaultPrevented).toBe(true)
      // A tap keeps its click
      const afterTap = lift()
      await nodeCard.trigger('pointerdown', { button: 0, pointerType: 'touch', clientX: 50, clientY: 100 })
      await nodeCard.trigger('pointerup')
      nodeCard.element.dispatchEvent(afterTap)
      expect(afterTap.defaultPrevented).toBe(false)

      // After the post-release suppression window clears, a normal tap selects the node
      await vi.advanceTimersByTimeAsync(400)
      await wrapper.get('[data-testid="node-select-日本 01"]').trigger('click')
      await flushPromises()
      expect(selectSpy).toHaveBeenCalledWith('自动选择', '日本 01')
    } finally {
      vi.useRealTimers()
    }
  })

  it('keeps the retest-failed item of a group with its unfiltered count when hideFailed is enabled (R2)', async () => {
    const store = createStore(createDemoBackend())
    store.snapshot.value = {
      ...store.snapshot.value,
      connected: true,
      kernel_running: true,
      active_id: 'demo',
      node_catalog: [
        group('节点选择', '日本 01', [
          ['香港 01', 80],
          ['日本 01', 120],
          ['新加坡 01', null, true],
          ['德国 01', null, true],
        ]),
      ],
    }
    const wrapper = mount(ProxiesView, {
      attachTo: document.body,
      props: { compact: false },
      global: { provide: { [STORE]: store } },
    })
    cleanups.push(() => {
      wrapper.unmount()
      store.stop()
    })
    await flushPromises()

    // Both failed nodes leave the visible list, yet the menu still counts and retests them.
    await openDisplay(wrapper, true)
    await wrapper.get('[data-testid="hide-failed-nodes"]').trigger('click')
    await flushPromises()
    expect(wrapper.find('[data-group-card="节点选择"] [data-node="新加坡 01"]').exists()).toBe(false)
    expect(wrapper.find('[data-group-card="节点选择"] [data-node="德国 01"]').exists()).toBe(false)
    const retest = await groupMenuItem(wrapper, '节点选择', 'retest-failed-group-节点选择')
    expect(retest!.querySelector('.menu-badge')!.textContent).toBe('2')

    const spy = vi.spyOn(store, 'retestFailedNodes').mockResolvedValue(undefined as never)
    retest!.click()
    expect(spy).toHaveBeenCalledWith('节点选择')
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

  it('opens the same group menu by right-clicking a header', async () => {
    const { wrapper, store } = await mountProxies(false)
    await wrapper.get('[data-group-card="流媒体"] .group-head').trigger('contextmenu')
    await flushPromises()
    const pin = document.querySelector<HTMLElement>('[data-testid="context-menu"] [data-menu-item="pin"]')!
    pin.click()
    await flushPromises()
    expect(store.homePinnedGroups.value).toEqual(['流媒体'])
  })
})

describe('ProxiesView R3/R8/R10 upgrades: TCPing badge, in-place probe enable, test URL editor and batch bandwidth', () => {
  it('renders TCPing delay indicator for tcping nodes and keeps HTTP delays clean', async () => {
    const { wrapper, store } = await mountProxies(false)
    const [first, ...rest] = store.snapshot.value.node_catalog
    store.snapshot.value = {
      ...store.snapshot.value,
      node_catalog: [
        {
          ...first!,
          nodes: first!.nodes.map((node) =>
            node.name === '香港 01'
              ? { ...node, delay_ms: 48, delay_kind: 'tcping' }
              : node.name === '日本 01'
                ? { ...node, delay_ms: 120, delay_kind: 'http' }
                : node,
          ),
        },
        ...rest,
      ],
    }
    await flushPromises()

    const hk = wrapper.get('[data-node="香港 01"] .delay')
    expect(hk.find('[data-testid="delay-kind-tcping"]').text()).toBe('TCP')
    expect(hk.text()).toContain('48 ms')
    expect(hk.attributes('title')).toContain('TCPing')

    const jp = wrapper.get('[data-node="日本 01"] .delay')
    expect(jp.find('[data-testid="delay-kind-tcping"]').exists()).toBe(false)
    expect(jp.text()).toBe('120 ms')
  })

  it('prompts to enable node_probe in place and continues into probe or bandwidth test without leaving ProxiesView', async () => {
    const { wrapper, store } = await mountProxies(false)
    store.snapshot.value = {
      ...store.snapshot.value,
      settings: { ...store.snapshot.value.settings, node_probe: false },
    }
    await flushPromises()

    const ensureSpy = vi.spyOn(store, 'ensureNodeProbe').mockImplementation(async () => {
      store.snapshot.value = {
        ...store.snapshot.value,
        settings: { ...store.snapshot.value.settings, node_probe: true },
      }
      return true
    })

    // Triggering bandwidth test when node_probe is off opens the in-place confirmation modal.
    await wrapper.get('[data-group-card="节点选择"] [data-node="香港 01"]').trigger('contextmenu')
    await flushPromises()
    document.querySelector<HTMLElement>('[data-testid="context-menu"] [data-menu-item="bandwidth"]')!.click()
    await flushPromises()

    expect(store.bandwidthTestRequest.value).toBeNull()
    expect(document.querySelector('[data-testid="enable-node-probe-modal"]')).not.toBeNull()
    document.querySelector<HTMLButtonElement>('[data-testid="confirm-enable-node-probe"]')!.click()
    await flushPromises()

    expect(ensureSpy).toHaveBeenCalledTimes(1)
    expect(document.querySelector('[data-testid="enable-node-probe-modal"]')).toBeNull()
    expect(store.bandwidthTestRequest.value).toMatchObject({ node: '香港 01', label: '香港 01' })
    expect(store.page.value).toBe('home') // never navigated away to settings
  })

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

  it('provides batch bandwidth test entry for both multi-selected nodes and a whole group', async () => {
    const { wrapper, store } = await mountProxies(false)
    store.snapshot.value = {
      ...store.snapshot.value,
      settings: { ...store.snapshot.value.settings, node_probe: true },
    }
    await flushPromises()

    // 1. Multi-select batch bandwidth mode from ··· menu.
    await openMore(wrapper)
    document.querySelector<HTMLElement>('[data-testid="proxies-batch-bandwidth"]')!.click()
    await flushPromises()
    expect(wrapper.find('[data-testid="batch-bandwidth-bar"]').exists()).toBe(true)

    await wrapper.get('[data-testid="node-select-香港 01"]').trigger('click')
    await wrapper.get('[data-testid="node-select-日本 01"]').trigger('click')
    await flushPromises()
    await wrapper.get('[data-testid="start-batch-bandwidth"]').trigger('click')
    await flushPromises()

    expect(store.bandwidthTestRequest.value).toMatchObject({
      nodes: ['香港 01', '日本 01'],
      start: true,
    })
    expect(wrapper.find('[data-testid="batch-bandwidth-bar"]').exists()).toBe(false)

    // 2. Whole-group batch bandwidth from group header ··· menu.
    store.closeBandwidthTest()
    await wrapper.get('[data-testid="group-more-节点选择"]').trigger('click')
    await flushPromises()
    document.querySelector<HTMLElement>('[data-testid="group-batch-bandwidth-节点选择"]')!.click()
    await flushPromises()
    expect(store.bandwidthTestRequest.value).toMatchObject({
      label: '节点选择',
      start: true,
      nodes: expect.arrayContaining(['香港 01', '日本 01', '美国 01']),
    })
  })

  it('adds only the nodes that search leaves on the page to the batch', async () => {
    const { wrapper, store } = await mountProxies(false)
    store.snapshot.value = {
      ...store.snapshot.value,
      settings: { ...store.snapshot.value.settings, node_probe: true },
    }
    await openMore(wrapper)
    document.querySelector<HTMLElement>('[data-testid="proxies-batch-bandwidth"]')!.click()
    await flushPromises()
    await wrapper.get('[data-testid="node-search"]').setValue('日本')
    await flushPromises()
    await wrapper.get('[data-testid="batch-select-current-group"]').trigger('click')
    await wrapper.get('[data-testid="start-batch-bandwidth"]').trigger('click')
    await flushPromises()
    const nodes = store.bandwidthTestRequest.value?.nodes ?? []
    expect(nodes.length).toBeGreaterThan(0)
    expect(nodes.filter((name) => !name.includes('日本'))).toEqual([])
  })
})
