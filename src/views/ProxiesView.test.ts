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

type Wrapper = Awaited<ReturnType<typeof mountProxies>>['wrapper']

/** Shows a group the way a user does: from the list, or on phones from the list behind the group's name. */
async function openGroup(wrapper: Wrapper, name: string) {
  const switcher = wrapper.find('[data-testid="group-switch"]')
  if (switcher.exists()) await switcher.trigger('click')
  await flushPromises()
  document.querySelector<HTMLElement>(`[data-testid="jump-group-${name}"]`)!.click()
  await flushPromises()
}

const shownGroups = (wrapper: Wrapper) => wrapper.findAll('[data-group-card]').map((item) => item.attributes('data-group-card'))

async function openDisplay(wrapper: Awaited<ReturnType<typeof mountProxies>>['wrapper'], filters = false) {
  await wrapper.get('[data-testid="toggle-proxy-filters"]').trigger('click')
  await flushPromises()
  const section = wrapper.find('[data-testid="toggle-filter-section"]')
  if (filters && section.attributes('aria-expanded') === 'false') await section.trigger('click')
  await flushPromises()
}

describe('proxy group navigation', () => {
  it('lists every group with its server and latency beside the nodes of one group', async () => {
    const { wrapper, store } = await mountProxies()
    const list = wrapper.get('[data-testid="proxy-group-list"]')
    expect(list.attributes('aria-label')).toBe('3 个代理组')
    expect(list.findAll('.group-item').map((item) => item.text().replace(/\s+/g, ' '))).toEqual(['节点选择日本 01450 ms', '流媒体香港 01120 ms', 'OpenAI美国 01900 ms'])
    expect(shownGroups(wrapper)).toEqual(['节点选择'])
    expect(list.get('[aria-current]').attributes('data-testid')).toBe('jump-group-节点选择')

    const testGroup = vi.spyOn(store, 'selectNode').mockResolvedValue(undefined)
    await openGroup(wrapper, '流媒体')
    expect(shownGroups(wrapper)).toEqual(['流媒体'])
    expect(list.get('.selected').text()).toContain('流媒体')
    expect(wrapper.findAll('.node')).toHaveLength(2)
    // One click switches the node of the group on show.
    await wrapper.get('[data-testid="node-select-日本 01"]').trigger('click')
    expect(testGroup).toHaveBeenCalledWith('流媒体', '日本 01')
  })

  it('comes back to the last group and reads what older versions left expanded without changing it', async () => {
    const legacy = JSON.stringify(['已删除的组', '节点选择', 'OpenAI'])
    localStorage.setItem('billow:proxy-open', legacy)
    const first = await mountProxies()
    expect(shownGroups(first.wrapper)).toEqual(['OpenAI'])
    await openGroup(first.wrapper, '流媒体')
    expect(localStorage.getItem('billow:proxy-group')).toBe('"流媒体"')
    expect(localStorage.getItem('billow:proxy-open')).toBe(legacy)
    expect(shownGroups((await mountProxies()).wrapper)).toEqual(['流媒体'])

    for (const damaged of ['{ not json', '42', '["没有这个组"]']) {
      localStorage.setItem('billow:proxy-group', damaged)
      localStorage.setItem('billow:proxy-open', damaged)
      expect(shownGroups((await mountProxies()).wrapper)).toEqual(['节点选择'])
    }
  })

  it('moves the focus through the list with the arrow keys and opens a group on activation', async () => {
    const { wrapper } = await mountProxies()
    const rows = wrapper.findAll('[data-testid^="jump-group-"]')
    expect(rows.map((item) => item.attributes('tabindex'))).toEqual(['0', '-1', '-1'])
    ;(rows[0]!.element as HTMLElement).focus()
    await rows[0]!.trigger('keydown', { key: 'End' })
    expect(document.activeElement).toBe(rows[2]!.element)
    await rows[2]!.trigger('keydown', { key: 'ArrowUp' })
    expect(document.activeElement).toBe(rows[1]!.element)
    expect(shownGroups(wrapper)).toEqual(['节点选择'])
    await rows[1]!.trigger('click')
    expect(shownGroups(wrapper)).toEqual(['流媒体'])
    expect(rows.map((item) => item.attributes('tabindex'))).toEqual(['-1', '0', '-1'])

    await rows[1]!.trigger('keydown', { key: 'F10', shiftKey: true })
    await flushPromises()
    expect(document.querySelector('[data-testid="context-menu"]')!.getAttribute('aria-label')).toContain('流媒体')
  })

  it('opens the last group on phones and switches from the list behind its name', async () => {
    localStorage.setItem('billow:proxy-group', '"流媒体"')
    const { wrapper, store } = await mountProxies(true)
    const switcher = wrapper.get('[data-testid="group-switch"]')
    expect(switcher.text().replace(/\s+/g, ' ')).toBe('流媒体香港 01120 ms')
    expect(document.querySelector('[data-testid="proxy-group-list"]')).toBeNull()
    await openGroup(wrapper, 'OpenAI')
    expect(shownGroups(wrapper)).toEqual(['OpenAI'])
    expect(document.querySelector('[data-testid="proxy-group-list"]')).toBeNull()

    // A long list can be narrowed by name; hidden groups stay out of it.
    const names = Array.from({ length: 48 }, (_, i) => '🇸🇬 新加坡实验性 IEPL 专线 · 流媒体加速 ' + String(i + 1).padStart(2, '0'))
    const catalog = names.map((name) => group(name, '香港 01', [['香港 01', 30], ['东京 01', 60]]))
    store.snapshot.value = { ...store.snapshot.value, node_catalog: [...catalog, { ...catalog[0]!, name: '隐藏分组', hidden: true }] }
    await flushPromises()
    await wrapper.get('[data-testid="group-switch"]').trigger('click')
    await flushPromises()
    expect(document.querySelectorAll('.group-item')).toHaveLength(48)
    await new DOMWrapper(document.querySelector<HTMLInputElement>('[data-testid="group-filter"]')!).setValue('加速 47')
    const matches = document.querySelectorAll<HTMLElement>('.group-item')
    expect(matches).toHaveLength(1)
    expect(matches[0]!.querySelector('.node-name-tail')!.textContent).toContain('47')
    matches[0]!.querySelector('button')!.click()
    await flushPromises()
    expect(shownGroups(wrapper)).toEqual([names[46]])
  })

  it('gives the list its own column only when the panel has room for it', async () => {
    let resize!: () => void
    vi.stubGlobal('ResizeObserver', class {
      constructor(private callback: () => void) {}
      observe(element: Element) { if (element.classList.contains('proxies')) resize = this.callback }
      unobserve() {}
      disconnect() {}
    })
    const { wrapper } = await mountProxies()
    const width = async (value: number) => {
      Object.defineProperty(wrapper.element, 'clientWidth', { configurable: true, value })
      resize()
      await flushPromises()
    }
    await width(648)
    expect(wrapper.find('[data-testid="proxy-group-list"]').exists()).toBe(false)
    expect(wrapper.find('[data-testid="group-switch"]').exists()).toBe(true)
    expect(wrapper.find('.group-head [role="radiogroup"]').exists()).toBe(true)
    await width(828)
    expect(wrapper.find('[data-testid="proxy-group-list"]').exists()).toBe(true)
    expect(wrapper.find('[data-testid="group-switch"]').exists()).toBe(false)
  })

  it('searches every group, lists the matches by group and leaves the search when a group is picked', async () => {
    const { wrapper, store } = await mountProxies()
    const search = wrapper.get<HTMLInputElement>('[data-testid="node-search"]')
    await search.setValue('日本')
    expect(shownGroups(wrapper)).toEqual(['节点选择', '流媒体'])
    expect(wrapper.findAll('.node').map((node) => node.attributes('data-node'))).toEqual(['日本 01', '日本 01'])
    expect(wrapper.get('.page-header-count').text()).toBe('2')
    // The list keeps every group but marks none: the results are not one group's.
    expect(wrapper.findAll('.group-item')).toHaveLength(3)
    expect(wrapper.find('.group-item.selected').exists()).toBe(false)

    const select = vi.spyOn(store, 'selectNode').mockResolvedValue(undefined)
    await wrapper.get('[data-group-card="流媒体"] [data-testid="node-select-日本 01"]').trigger('click')
    expect(select).toHaveBeenCalledWith('流媒体', '日本 01')
    await wrapper.get('[data-testid="open-group-流媒体"]').trigger('click')
    expect(search.element.value).toBe('')
    expect(shownGroups(wrapper)).toEqual(['流媒体'])

    // A group's own name finds it too.
    await search.setValue('openai')
    expect(shownGroups(wrapper)).toEqual(['OpenAI'])
    expect(wrapper.find('.node').exists()).toBe(false)
    await search.setValue('没有这个节点')
    expect(wrapper.get('[data-testid="no-match"]').text()).toContain('没有匹配的节点')
    await wrapper.get('[data-testid="reset-proxy-filters"]').trigger('click')
    expect(shownGroups(wrapper)).toEqual(['流媒体'])
  })

  it('shows a linked group with all its nodes, also an automatic one that is not listed', async () => {
    const { wrapper, store } = await mountProxies()
    const auto = { ...group('自动选择', '香港 01', [['香港 01', 120], ['日本 01', 450]]), kind: 'auto' as const, group_type: 'url-test' }
    store.snapshot.value = { ...store.snapshot.value, node_catalog: [...store.snapshot.value.node_catalog, auto] }
    await flushPromises()
    expect(wrapper.find('[data-testid="jump-group-自动选择"]').exists()).toBe(false)
    expect(wrapper.get('[data-testid="reveal-auto-groups"]').text()).toBe('显示 1 个自动组')

    await wrapper.get('[data-testid="node-search"]').setValue('美国')
    store.focusGroup.value = '自动选择'
    await flushPromises()
    expect((wrapper.get('[data-testid="node-search"]').element as HTMLInputElement).value).toBe('')
    expect(shownGroups(wrapper)).toEqual(['自动选择'])
    expect(wrapper.findAll('.node')).toHaveLength(2)
    expect(wrapper.find('[data-testid="jump-group-自动选择"]').exists()).toBe(true)
    // A detour: the next visit starts from the group chosen by hand.
    expect(localStorage.getItem('billow:proxy-group')).toBeNull()

    const linked = createStore(createDemoBackend())
    linked.snapshot.value = store.snapshot.value
    linked.focusGroup.value = 'OpenAI'
    const landing = mount(ProxiesView, { attachTo: document.body, global: { provide: { [STORE]: linked } } })
    cleanups.push(() => { landing.unmount(); linked.stop() })
    // Right from the first render, so the page never flashes another group.
    expect(landing.get('[data-group-card]').attributes('data-group-card')).toBe('OpenAI')
  })

  it('goes to the global group in global mode, back afterwards, and explains direct mode', async () => {
    const { wrapper, store } = await mountProxies()
    const base = store.snapshot.value
    const node_catalog = [...base.node_catalog, group('GLOBAL', '节点选择', [['节点选择', null], ['香港 01', 120]])]
    store.snapshot.value = { ...base, node_catalog }
    await openGroup(wrapper, '流媒体')
    expect(wrapper.find('[data-testid="jump-group-GLOBAL"]').exists()).toBe(false)

    store.snapshot.value = { ...base, node_catalog, mode: 'global' }
    await flushPromises()
    expect(shownGroups(wrapper)).toEqual(['GLOBAL'])
    expect(wrapper.findAll('.group-item')[0]!.text()).toContain('GLOBAL')
    // An entry that is a group shows where it leads and opens in place.
    expect(wrapper.get('[data-node="节点选择"] [data-testid="node-via"]').text()).toBe('→ 日本 01')
    await wrapper.get('[data-testid="open-auto-节点选择"]').trigger('click')
    expect(shownGroups(wrapper)).toEqual(['节点选择'])

    const setMode = vi.spyOn(store, 'setMode').mockResolvedValue(undefined as never)
    store.snapshot.value = { ...base, node_catalog, mode: 'direct' }
    await flushPromises()
    expect(shownGroups(wrapper)).toEqual(['流媒体'])
    expect(wrapper.get('[data-testid="proxies-direct-bar"]').text()).toContain('直连模式')
    await wrapper.get('[data-testid="proxies-switch-rule"]').trigger('click')
    expect(setMode).toHaveBeenCalledWith('rule')
  })

  it('starts a newly chosen group from its top', async () => {
    const main = document.createElement('main')
    main.className = 'main'
    document.body.append(main)
    const store = createStore(createDemoBackend())
    store.snapshot.value = { ...store.snapshot.value, node_catalog: [group('节点选择', 'A', [['A', 1]]), group('流媒体', 'A', [['A', 1]])] }
    const wrapper = mount(ProxiesView, { attachTo: main, global: { provide: { [STORE]: store } } })
    cleanups.push(() => { wrapper.unmount(); store.stop() })
    main.scrollTop = 900
    await openGroup(wrapper, '流媒体')
    expect(main.scrollTop).toBe(0)
  })
})

describe('ProxiesView native layout', () => {
  it('heads the group with its name, node count, locate, test and menu', async () => {
    const { wrapper } = await mountProxies()
    const head = wrapper.get('[data-group-card="节点选择"] .group-head')
    expect(head.get('h2').text()).toBe('节点选择5 个节点')
    expect(head.findAll('button').map((button) => button.attributes('data-testid'))).toEqual([
      'locate-active-node', 'test-group-节点选择', 'group-more-节点选择',
    ])
    const row = wrapper.get('[data-testid="jump-group-节点选择"]')
    expect(row.get('.group-mark').attributes('aria-hidden')).toBe('true')
    expect(row.get('.group-row-now').text()).toBe('日本 01')
    expect(row.get('.group-delay').text()).toBe('450 ms')
    expect(row.get('.group-delay').classes()).toContain('fair')
    // A plain choice needs no explanation under the name.
    expect(wrapper.find('.group-notes').exists()).toBe(false)
  })

  it('shows the image from the config once painted and falls back to the built-in sign', async () => {
    const { wrapper, store } = await mountProxies()
    const [first, ...rest] = store.snapshot.value.node_catalog
    store.snapshot.value = { ...store.snapshot.value, node_catalog: [{ ...first!, icon: 'https://icons.example.com/a.png' }, ...rest] }
    await flushPromises()
    const mark = () => wrapper.get('[data-testid="jump-group-节点选择"] .group-mark')
    expect(mark().get('img').attributes('src')).toBe('https://icons.example.com/a.png')
    expect(mark().find('svg').exists()).toBe(true)
    Object.defineProperty(mark().get('img').element, 'naturalWidth', { value: 32 })
    await mark().get('img').trigger('load')
    expect(mark().find('svg').exists()).toBe(false)
    await mark().get('img').trigger('error')
    expect(mark().find('img').exists()).toBe(false)
    expect(mark().find('svg').exists()).toBe(true)
  })

  it('keeps regular nodes free of hand-drawn flags and counts them by latency in the group menu', async () => {
    const { wrapper } = await mountProxies()
    expect(wrapper.find('[data-node="日本 01"] .node-flag').exists()).toBe(false)
    expect(wrapper.find('[data-node="日本 01"] .region-flag').exists()).toBe(false)
    await groupMenuItem(wrapper, '节点选择', 'group-menu-test-节点选择')
    expect(document.querySelector('[data-testid="menu-info"]')!.textContent).toContain('快 1 · 中等 1 · 慢 1 · 超时 1 · 未测 1')
  })

  it('refreshes a chained group in the list when the nested group entry measurement arrives', async () => {
    const { wrapper, store } = await mountProxies()
    const available = group('Available', '自建落地', [['自建落地', null]])
    const landing = group('自建落地', '香港|exit-01', [['香港|exit-01', 305]])
    landing.nodes[0]!.dialer_proxy = '【AAA】 HK Hong Kong 01'
    store.snapshot.value = {
      ...store.snapshot.value,
      node_catalog: [available, landing],
    }
    await flushPromises()

    const delay = () => wrapper.get('[data-testid="jump-group-Available"] .group-delay')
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
    expect(wrapper.get('.nodes').classes()).not.toContain('stacked')
    expect(card.get('.node-select .node-name').text()).toBe('德国 01')
    expect(card.findAll('button').map((button) => button.classes()[0])).toEqual(['node-select', 'icon-btn', 'delay'])
    expect(card.get('.node-fav').attributes('tabindex')).toBeUndefined()
    expect(card.get('.delay').classes()).toContain('untested')
    store.testResults.value['德国 01'] = { delay: 128, failed: false }
    await flushPromises()
    expect(card.get('.delay').text()).toBe('128 ms')
    expect(card.get('.delay').classes()).not.toContain('untested')
    const proxiesVue = readFileSync(resolve(process.cwd(), 'src/views/ProxiesView.vue'), 'utf8')
    const hover = proxiesVue.slice(proxiesVue.indexOf('@media (hover: hover) {\n  .page.proxies .node :is(.node-fav:not'))
    const block = hover.slice(0, hover.indexOf('\n}\n'))
    expect(block).toMatch(/\.node :is\(\.node-fav:not\(\.active\), \.node-open-auto, \.delay\.untested:not\(\.busy\)\)\s*\{[^}]*opacity:\s*0;/)
    expect(block).toMatch(/\.node:is\(:hover, :focus-within\) :is\(\.node-fav, \.node-open-auto, \.delay\.untested:not\(\.busy\)\)\s*\{[^}]*opacity:\s*1;/)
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

  it('highlights the current node and locates it from the group header, clearing filters that hide it', async () => {
    vi.useFakeTimers()
    try {
      const { wrapper } = await mountProxies()
      const selected = wrapper.get('[data-group-card="节点选择"] [data-node="日本 01"]')
      expect(selected.classes()).toContain('selected')
      expect(selected.get('[data-testid="node-select-日本 01"]').attributes('aria-pressed')).toBe('true')

      await openDisplay(wrapper, true)
      await wrapper.get('[data-testid="region-filter-HK"]').trigger('click')
      expect(wrapper.find('[data-group-card="节点选择"] [data-node="日本 01"]').exists()).toBe(false)

      await wrapper.get('[data-testid="locate-active-node"]').trigger('click')
      await flushPromises()
      expect(wrapper.find('[data-testid="active-filter-count"]').exists()).toBe(false)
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
    expect(wrapper.get('[data-testid="test-all"]').classes()).not.toContain('primary')
    expect(wrapper.get('[data-testid="proxies-connect-bar"]').text()).toContain('测速可用')
    expect(wrapper.get('[data-testid="test-group-节点选择"]').attributes('disabled')).toBeUndefined()
    expect(wrapper.get('[data-testid="test-node-香港 01"]').attributes('disabled')).toBeUndefined()

    store.snapshot.value = { ...store.snapshot.value, offline_node_test: false }
    await flushPromises()
    expect(wrapper.find('[data-testid="test-all"]').exists()).toBe(false)
    expect(wrapper.get('[data-testid="proxies-connect-bar"]').text()).toContain('连接后即可测速')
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
    const fill = wrapper.get('[data-group-card="节点选择"] .test-progress-fill').element as HTMLElement
    expect(fill.style.width).toBe('40%')
    expect(wrapper.find('[data-testid="test-all"]').exists()).toBe(false)

    const cancel = vi.spyOn(store, 'cancelNodeTest').mockResolvedValue(true)
    await wrapper.get('[data-testid="cancel-node-test"]').trigger('click')
    expect(cancel).toHaveBeenCalledTimes(1)
  })

  it('keeps search, one 显示 menu and the test in the header, with every option and its current value inside', async () => {
    const { wrapper } = await mountProxies()
    const toolbar = wrapper.get('[data-testid="proxy-toolbar"]')
    expect(toolbar.findAll('button').map((button) => button.attributes('data-testid')))
      .toEqual(['toggle-proxy-filters', 'test-all', 'proxies-more-trigger'])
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

  it('keeps filters while moving between groups and says so when one leaves nothing', async () => {
    const { wrapper } = await mountProxies()
    await openDisplay(wrapper, true)
    await wrapper.get('[data-testid="region-filter-HK"]').trigger('click')
    expect(wrapper.get('[data-testid="group-count"]').text()).toBe('1 / 5 个节点')
    await openGroup(wrapper, 'OpenAI')
    expect(wrapper.get('[data-testid="group-count"]').text()).toBe('0 / 1 个节点')
    expect(wrapper.get('[data-testid="no-match"]').text()).toContain('当前筛选：香港')
    await wrapper.get('[data-testid="reset-proxy-filters"]').trigger('click')
    expect(wrapper.findAll('.node')).toHaveLength(1)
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

  it('explains a chained route under the group name with expandable relay details', async () => {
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

    const path = wrapper.get('[data-group-card="节点选择"] [data-testid="group-path"]')
    expect(path.get('.chain-exit').text()).toContain('落地 01')
    const relayBadge = path.get('[data-testid="chain-relay-badge"]')
    expect(relayBadge.text()).toBe('链式')

    await relayBadge.trigger('click')
    await flushPromises()
    const detail = document.body.querySelector<HTMLElement>('[data-testid="chain-detail"]')
    expect(detail).not.toBeNull()
    expect(detail!.textContent).toContain('中转 01')
    expect(detail!.textContent).toContain('落地 01')
  })

  it('keeps proxies styling isolated from shared tokens, palettes, and base sheets', () => {
    const shared = ['src/styles/tokens.css', 'src/styles/palettes.css', 'src/styles/base.css']
      .map((file) => readFileSync(resolve(process.cwd(), file), 'utf8'))
      .join('\n')
    expect(shared).not.toMatch(/\.page\.proxies|\.proxies-toolbar|\.group-toggle|\.nodes[\s.:{]/)
  })

  it('draws the nodes as cells of one plain group with the current one tinted', () => {
    const css = readFileSync(resolve(process.cwd(), 'src/views/ProxiesView.vue'), 'utf8')
    expect(css).toMatch(/\n\.page\.proxies \.node-card \{[^}]*border-radius: var\(--radius-card\);[^}]*background: var\(--card-bg\);/)
    const cell = css.match(/\n\.page\.proxies \.node \{([^}]*)\}/)![1]!
    expect(cell).toContain('inset -1px -1px 0 var(--separator)')
    expect(cell).not.toMatch(/border|background:/)
    expect(css).toMatch(/\.node:is\(\.selected, \.switching, \.batch-selected\):hover \{\s*background: var\(--accent-soft\);/)
    expect(css.slice(css.indexOf('<style>'))).not.toMatch(/gradient\(/)
    // As many columns as fit, never one narrower than a usual name with its latency.
    expect(css).toMatch(/\n\.page\.proxies \.nodes \{[^}]*repeat\(auto-fill, minmax\(min\(100%, 230px\), 1fr\)\)/)
    // The header and, on phones, the group's name stay on screen over an opaque canvas.
    expect(css).toMatch(/\.shell:not\(\.compact\) \.page\.proxies \.proxies-toolbar \{[^}]*position: sticky;[^}]*background: var\(--bg\);/)
    expect(css).toMatch(/\.compact \.page\.proxies \.group-head:has\(> \.group-head-controls\) \{[^}]*position: sticky;\s*top: var\(--safe-top\);[^}]*background: var\(--bg\);/)
    // Phone buttons answer across the full touch height whatever they look like.
    expect(css).toMatch(/\.compact \.page\.proxies \.node > button:not\(\.node-select\)::after \{[^}]*var\(--touch-min\)/)
  })

  it('locates the current node in the middle of the panel', async () => {
    const { wrapper } = await mountProxies()
    const node = wrapper.get('[data-node="日本 01"]').element
    const scroll = vi.fn()
    Object.defineProperty(node, 'scrollIntoView', { value: scroll })
    await wrapper.get('[data-testid="locate-active-node"]').trigger('click')
    await flushPromises()
    expect(scroll).toHaveBeenCalledWith({ block: 'center', behavior: 'smooth' })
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
    expect(row.find('.node-check').exists()).toBe(true)
    const full = 'VLESS · UDP · Reality · Vision · 链式（前置：中转 01）'
    expect(row.get('[data-testid="node-meta"]').attributes('title')).toBe(full)
    expect(row.get('.node-select').attributes('aria-label')).toBe(`日本 01, ${full}`)
  })

  it('says how a phone tests: the group from its header, everything from the page menu', async () => {
    const { wrapper, store } = await mountProxies(true)
    expect(wrapper.find('.btn.primary').exists()).toBe(false)
    const testGroup = vi.spyOn(store, 'testGroup').mockResolvedValue(undefined as never)
    await wrapper.get('[data-testid="test-group-节点选择"]').trigger('click')
    expect(testGroup).toHaveBeenCalledWith('节点选择')
    const testAll = vi.spyOn(store, 'testAll').mockResolvedValue(undefined as never)
    await openMore(wrapper)
    document.querySelector<HTMLElement>('[data-testid="test-all"]')!.click()
    expect(testAll).toHaveBeenCalledTimes(1)
    await flushPromises()

    store.activeTest.value = { kind: 'all' }
    await flushPromises()
    const cancel = vi.spyOn(store, 'cancelNodeTest').mockResolvedValue(true)
    await wrapper.get('.group-head [data-testid="cancel-node-test"]').trigger('click')
    expect(cancel).toHaveBeenCalledTimes(1)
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
    const locate = () => mobile.wrapper.get('[data-testid="locate-active-node"]')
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
    it(`toggles the Home pin from the group menu (${compact ? 'phone' : 'desktop'})`, async () => {
      const { wrapper, store } = await mountProxies(compact)
      const toggle = vi.spyOn(store, 'toggleHomePinnedGroup')
      await openGroup(wrapper, '流媒体')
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
    await openGroup(wrapper, 'OpenAI')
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
    await openGroup(wrapper, '流媒体')
    expect(await groupMenuItem(wrapper, '流媒体', 'retest-failed-group-流媒体')).toBeNull()
    await openGroup(wrapper, '节点选择')
    const retest = await groupMenuItem(wrapper, '节点选择', 'retest-failed-group-节点选择')
    expect(retest!.textContent).toContain('重测失败')

    const spy = vi.spyOn(store, 'retestFailedNodes').mockResolvedValue(undefined as never)
    retest!.click()
    expect(spy).toHaveBeenCalledWith('节点选择')
  })

  it('tests the group and switches to its fastest node from the menu', async () => {
    const { wrapper, store } = await mountProxies()
    const testGroup = vi.spyOn(store, 'testGroup').mockResolvedValue(undefined as never)
    const select = vi.spyOn(store, 'selectNode').mockResolvedValue(undefined)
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
    await openGroup(wrapper, '流媒体')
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
    expect(wrapper.find('[data-testid="jump-group-自动选择"]').exists()).toBe(false)

    await openDisplay(wrapper)
    const toggle = wrapper.get('[data-testid="toggle-show-auto-groups"]')
    expect(toggle.attributes('aria-checked')).toBe('false')
    await toggle.trigger('click')
    await flushPromises()
    expect(toggle.attributes('aria-checked')).toBe('true')
    expect(localStorage.getItem('billow:proxy-show-auto-groups')).toBe('true')
    expect(wrapper.find('[data-testid="jump-group-自动选择"]').exists()).toBe(true)

    // Turn off again -> hides auto group
    await toggle.trigger('click')
    await flushPromises()
    expect(wrapper.find('[data-testid="jump-group-自动选择"]').exists()).toBe(false)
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

  it('resumes automatic selection of a pinned group from its menu or the note under its name, in ZH and EN', async () => {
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

    await openGroup(wrapper, '自动选择')
    const head = wrapper.get('[data-group-card="自动选择"] .group-head')
    const note = wrapper.get('[data-testid="group-fixed-自动选择"]')
    expect(note.text()).toContain('已固定使用 日本 01')
    const unfix = vi.spyOn(store, 'unfixGroup').mockResolvedValue(undefined as never)
    for (const [index, [locale, label]] of ([['zh-CN', '恢复自动'], ['en', 'Resume automatic']] as const).entries()) {
      applyLocale(locale)
      await flushPromises()
      // The header itself keeps the same buttons whatever state the group is in: switch, locate, test, menu.
      expect(head.findAll('button').filter((button) => !button.element.closest('.menu'))).toHaveLength(4)
      const item = await groupMenuItem(wrapper, '自动选择', 'unfix-group-自动选择')
      expect(item!.textContent).toContain(label)
      // An automatic group has no manual fastest pick.
      expect(document.querySelector('[data-testid="pick-fastest-自动选择"]')).toBeNull()
      item!.click()
      await flushPromises()
      expect(unfix).toHaveBeenCalledTimes(index + 1)
      expect(unfix).toHaveBeenLastCalledWith('自动选择')
    }
    await note.get('button').trigger('click')
    expect(unfix).toHaveBeenCalledTimes(3)
  })

  it('opens the same group menu by right-clicking a group in the list', async () => {
    const { wrapper, store } = await mountProxies(false)
    await wrapper.get('[data-testid="jump-group-流媒体"]').trigger('contextmenu')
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
})

describe('ProxiesView actions on hidden nodes', () => {
  async function pickForBandwidth(wrapper: Wrapper) {
    await openMore(wrapper)
    document.querySelector<HTMLElement>('[data-testid="proxies-batch-bandwidth"]')!.click()
    await flushPromises()
  }
  const selectShown = (wrapper: Wrapper) => wrapper.get<HTMLButtonElement>('[data-testid="batch-select-current-group"]')
  const picked = (wrapper: Wrapper) => wrapper.findAll('.node.batch-selected').map((item) => item.attributes('data-node'))

  async function start(wrapper: Wrapper, store: Awaited<ReturnType<typeof mountProxies>>['store']) {
    store.snapshot.value = { ...store.snapshot.value, settings: { ...store.snapshot.value.settings, node_probe: true } }
    await flushPromises()
    await wrapper.get('[data-testid="start-batch-bandwidth"]').trigger('click')
    await flushPromises()
    return store.bandwidthTestRequest.value?.nodes
  }

  it('selects only the filtered nodes of the current group for a bandwidth test', async () => {
    const { wrapper, store } = await mountProxies()
    await openDisplay(wrapper, true)
    await wrapper.get('[data-testid="region-filter-JP"]').trigger('click')
    await pickForBandwidth(wrapper)
    expect(selectShown(wrapper).text()).toBe('选当前组1')
    await selectShown(wrapper).trigger('click')
    expect(wrapper.get('[data-testid="batch-bandwidth-bar"]').text()).toContain('已选 1 个')
    expect(await start(wrapper, store)).toEqual(['日本 01'])
  })

  it('selects every search result, across groups and once each, instead of the group shown before', async () => {
    const { wrapper, store } = await mountProxies()
    await pickForBandwidth(wrapper)
    await wrapper.get('[data-testid="node-search"]').setValue('美国')
    expect(shownGroups(wrapper)).toEqual(['节点选择', 'OpenAI'])
    expect(selectShown(wrapper).text()).toBe('选搜索结果1')
    await selectShown(wrapper).trigger('click')
    expect(picked(wrapper)).toEqual(['美国 01', '美国 01'])

    // A pick stays when it leaves the list, and the bar says so.
    await wrapper.get('[data-testid="node-search"]').setValue('香港')
    expect(wrapper.get('[data-testid="batch-bandwidth-bar"]').text()).toContain('已选 1 个，其中 1 个不在当前列表')
    expect(await start(wrapper, store)).toEqual(['美国 01'])
  })

  it('leaves nodes hidden by 隐藏超时 out of the bandwidth test', async () => {
    const { wrapper, store } = await mountProxies()
    await openDisplay(wrapper, true)
    await wrapper.get('[data-testid="hide-failed-nodes"]').trigger('click')
    await pickForBandwidth(wrapper)
    await selectShown(wrapper).trigger('click')
    expect(await start(wrapper, store)).toEqual(['香港 01', '日本 01', '美国 01', '德国 01'])
  })

  it('turns the selection off and says why when nothing on show can be tested', async () => {
    const { wrapper, store } = await mountProxies()
    const reason = () => wrapper.get('[data-testid="batch-empty-reason"]').text()
    await pickForBandwidth(wrapper)
    expect(selectShown(wrapper).element.disabled).toBe(false)
    expect(wrapper.find('[data-testid="batch-empty-reason"]').exists()).toBe(false)

    await wrapper.get('[data-testid="node-search"]').setValue('没有这个节点')
    expect(selectShown(wrapper).element.disabled).toBe(true)
    expect(reason()).toBe('搜索结果中没有可测速的节点')
    expect(selectShown(wrapper).attributes('aria-describedby')).toBe('batch-empty-reason')

    await wrapper.get('[data-testid="node-search"]').setValue('')
    await openDisplay(wrapper, true)
    await wrapper.get('[data-testid="region-filter-JP"]').trigger('click')
    await openGroup(wrapper, 'OpenAI')
    expect(selectShown(wrapper).element.disabled).toBe(true)
    expect(reason()).toBe('当前筛选下没有可测速的节点')

    await wrapper.get('[data-testid="region-filter-JP"]').trigger('click')
    store.snapshot.value = {
      ...store.snapshot.value,
      node_catalog: [...store.snapshot.value.node_catalog, group('嵌套', '节点选择', [['节点选择', null], ['DIRECT', null]])],
    }
    await flushPromises()
    await openGroup(wrapper, '嵌套')
    expect(reason()).toBe('这个组没有可测速的节点')
  })

  it('keeps hidden nodes out of the bandwidth test and 选最快 of a group opened from the list', async () => {
    const { wrapper, store } = await mountProxies()
    store.snapshot.value = { ...store.snapshot.value, settings: { ...store.snapshot.value.settings, node_probe: true } }
    await openDisplay(wrapper, true)
    await wrapper.get('[data-testid="region-filter-US"]').trigger('click')
    const item = async (name: string, testId: string) => {
      await wrapper.get(`[data-testid="jump-group-${name}"]`).trigger('contextmenu')
      await flushPromises()
      return document.querySelector<HTMLButtonElement>(`[data-testid="${testId}-${name}"]`)!
    }

    const batch = await item('节点选择', 'group-batch-bandwidth')
    expect(batch.querySelector('.menu-badge')!.textContent).toBe('1')
    batch.click()
    await flushPromises()
    expect(store.bandwidthTestRequest.value?.nodes).toEqual(['美国 01'])
    store.closeBandwidthTest()

    // 香港 01 is faster, but the filter hides it.
    const selectNode = vi.spyOn(store, 'selectNode').mockResolvedValue(undefined)
    ;(await item('节点选择', 'pick-fastest')).click()
    expect(selectNode).toHaveBeenCalledWith('节点选择', '美国 01')

    for (const testId of ['group-batch-bandwidth', 'pick-fastest']) {
      const blocked = await item('流媒体', testId)
      expect(blocked.getAttribute('aria-disabled') === 'true' || blocked.disabled).toBe(true)
      expect(blocked.textContent).toContain('没有显示的节点')
    }
  })
})

describe('ProxiesView on phones while something is running', () => {
  it('keeps a way to cancel the latency test while searching, also without results', async () => {
    const { wrapper, store } = await mountProxies(true)
    const cancel = vi.spyOn(store, 'cancelNodeTest').mockResolvedValue(true)
    store.activeTest.value = { kind: 'all' }
    store.testProgress.value = { tested: 2, total: 5 }
    await flushPromises()
    for (const text of ['', '日本', '没有这个节点']) {
      await wrapper.get('[data-testid="node-search"]').setValue(text)
      const buttons = wrapper.findAll('[data-testid="cancel-node-test"]')
      expect(buttons).toHaveLength(1)
      await buttons[0]!.trigger('click')
    }
    expect(cancel).toHaveBeenCalledTimes(3)
    expect(wrapper.get('.search-test-cancel').text()).toContain('2/5')

    store.snapshot.value = { ...store.snapshot.value, node_catalog: store.snapshot.value.node_catalog.map((item) => ({ ...item, hidden: true })) }
    await flushPromises()
    expect(wrapper.findAll('[data-testid="cancel-node-test"]')).toHaveLength(1)

    store.activeTest.value = null
    await flushPromises()
    expect(wrapper.find('[data-testid="cancel-node-test"]').exists()).toBe(false)
  })

  it('docks the bandwidth selection at the bottom, away from the group header at the top', () => {
    const css = readFileSync(resolve(process.cwd(), 'src/views/ProxiesView.vue'), 'utf8')
    expect(css).toMatch(/\n\.compact \.page\.proxies \.batch-bandwidth-bar \{\s*top: auto;\s*bottom: calc\(var\(--dock-clearance\)[^}]*order: 1;/)
  })
})

describe('ProxiesView repeated links to one group', () => {
  it('follows a second link to the same group right after the user moved on', async () => {
    const { wrapper, store } = await mountProxies()
    store.go('proxies')
    const link = async () => {
      store.go('proxies', 'OpenAI')
      await flushPromises()
      expect(shownGroups(wrapper)).toEqual(['OpenAI'])
      expect((wrapper.get('[data-testid="node-search"]').element as HTMLInputElement).value).toBe('')
    }
    await link()
    await openGroup(wrapper, '流媒体')
    expect(store.focusGroup.value).toBeNull()
    await link()
    await wrapper.get('[data-testid="node-search"]').setValue('日本')
    await link()
  })
})
