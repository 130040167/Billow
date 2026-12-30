import { DOMWrapper, flushPromises, mount } from '@vue/test-utils'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { h, nextTick } from 'vue'
import { createDemoBackend } from '../lib/demo'
import { FAVORITE_NODES_STORAGE_KEY } from '../lib/proxyFilters'
import { createStore, STORE } from '../lib/store'
import type { NodeItem } from '../lib/types'
import ProxiesView from '../views/ProxiesView.vue'
import { nodeNameLayout, nodeNameTails } from '../lib/ui/nodeName'
import ProxyNodeGrid, { NODE_ROW } from './ProxyNodeGrid.vue'
import { DENSITY_ROWS, installDensity, setDensityPreference } from '../lib/ui/density'
import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'
import NetworkCheckDialog from './NetworkCheckDialog.vue'

const cleanups: (() => void)[] = []
afterEach(() => {
  cleanups.splice(0).forEach((cleanup) => cleanup())
  document.body.innerHTML = ''
  localStorage.clear()
  vi.restoreAllMocks()
  vi.unstubAllGlobals()
})

function setup(count: number, withHeader = false) {
  const nodes: NodeItem[] = Array.from({ length: count }, (_, i) => ({
    name: `node ${i}`, node_type: 'ss', tags: [], selected: false, delay_ms: null, failed: false,
  }))
  const host = document.createElement('main')
  host.className = 'main'
  document.body.append(host)
  Object.defineProperty(host, 'clientHeight', { value: 600 })
  const wrapper = mount(ProxyNodeGrid, {
    attachTo: host,
    props: { nodes, dense: false },
    slots: {
      default: ({ nodes }: { nodes: NodeItem[] }) => nodes.map((node) => h('div', { class: 'node', 'data-node': node.name }, [h('button', node.name)])),
      ...(withHeader ? { header: h('p', '自动选择延迟最低的节点') } : {}),
    },
  })
  // Layout is absent in happy-dom: simulate the document position as the parent scrolls.
  vi.spyOn(wrapper.element, 'getBoundingClientRect').mockImplementation(() => ({ top: -host.scrollTop } as DOMRect))
  cleanups.push(() => { wrapper.unmount(); host.remove() })
  return { wrapper, host, nodes }
}


/** Selectors whose subject (last compound) is a `.node` row and that declare a (min/max) height. */
function rowHeightOverrides(css: string): string[] {
  const hits: string[] = []
  const source = css.replace(/\/\*[\s\S]*?\*\//g, '')
  for (const match of source.matchAll(/([^{}]+)\{([^{}]*)\}/g)) {
    const body = match[2]!
    if (!/(?:^|[\s;])(?:min-|max-)?height\s*:/.test(body)) continue
    for (const selector of splitTopLevel(match[1]!.trim(), ',')) {
      const subject = splitTopLevel(selector.trim(), ' ').filter(Boolean).pop() ?? ''
      // A pseudo-element (separator hairline, glow) is not the row box itself.
      if (subject.includes('::')) continue
      if (/\.node(?![-\w])/.test(subject.replace(/:(?:not|is|where|has)\([^)]*\)/g, ''))) hits.push(selector.trim())
    }
  }
  return hits
}

function splitTopLevel(text: string, separator: string): string[] {
  const parts: string[] = []
  let depth = 0
  let current = ''
  for (const char of text.replace(/\s*([>+~])\s*/g, ' ')) {
    if (char === '(') depth += 1
    if (char === ')') depth -= 1
    if (depth === 0 && (separator === ' ' ? /\s/.test(char) : char === separator)) {
      parts.push(current)
      current = ''
    } else {
      current += char
    }
  }
  parts.push(current)
  return parts
}

describe('proxy grid windowing', () => {
  it('coalesces rapid scrolling and only measures grid tracks again after a resize', async () => {
    const frames: FrameRequestCallback[] = []
    vi.stubGlobal('requestAnimationFrame', (callback: FrameRequestCallback) => frames.push(callback))
    vi.stubGlobal('ResizeObserver', undefined)
    const { host, wrapper } = setup(2000)
    await nextTick()
    const style = vi.spyOn(window, 'getComputedStyle')
    const { height, gap } = NODE_ROW.desktopCard
    for (const y of [300, 5000, 2000 * (height + gap) - gap - host.clientHeight]) {
      host.scrollTop = y
      host.dispatchEvent(new Event('scroll'))
    }
    expect(frames).toHaveLength(1)
    frames.shift()!(0)
    await nextTick()
    expect(wrapper.find('[data-node="node 1999"]').exists()).toBe(true)
    expect(style).not.toHaveBeenCalled()
    window.dispatchEvent(new Event('resize'))
    frames.shift()!(16)
    expect(style).toHaveBeenCalledWith(wrapper.element)
  })

  it('renders a small group without layout reads or scroll observers', async () => {
    const measure = vi.spyOn(window, 'getComputedStyle')
    const observer = vi.fn()
    vi.stubGlobal('ResizeObserver', observer)
    const { wrapper } = setup(12)
    await nextTick()
    expect(wrapper.findAll('.node')).toHaveLength(12)
    expect(measure).not.toHaveBeenCalled()
    expect(observer).not.toHaveBeenCalled()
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
    expect(wrapper.findAll('.node-spacer')).toHaveLength(0)
  })

  it('keeps group explanations above the spacer when scrolling to a distant node', async () => {
    const { wrapper } = setup(2000, true)
    await wrapper.vm.reveal('node 1999')
    expect(wrapper.element.firstElementChild?.className).toBe('node-grid-header')
    expect(wrapper.find('.node-grid-header').text()).toBe('自动选择延迟最低的节点')
  })

  it('tabs into the next window and back instead of skipping unmounted nodes', async () => {
    const { wrapper } = setup(2000)
    // Grids decide on mount whether they are on screen; the cards follow in the same tick.
    await nextTick()
    const buttons = wrapper.findAll('button')
    const nextIndex = buttons.length
    await buttons[buttons.length - 1]!.trigger('keydown', { key: 'Tab' })
    await nextTick()
    expect(document.activeElement?.textContent).toBe(`node ${nextIndex}`)
    const first = wrapper.find('button')
    const previous = Number(first.text().split(' ')[1]) - 1
    await first.trigger('keydown', { key: 'Tab', shiftKey: true })
    await nextTick()
    expect(document.activeElement?.textContent).toBe(`node ${previous}`)
  })

  it('navigates across columns and rows with Arrow keys, Home and End on both small and virtualized grids', async () => {
    // 1. Small 3-column grid (9 nodes).
    const small = setup(9)
    await nextTick()
    vi.spyOn(window, 'getComputedStyle').mockReturnValue({
      gridTemplateColumns: '320px 320px 320px',
      paddingTop: '0',
    } as CSSStyleDeclaration)

    const btnAt = (idx: number) => small.wrapper.get<HTMLButtonElement>(`[data-node="node ${idx}"] button`)
    btnAt(0).element.focus()
    await btnAt(0).trigger('keydown', { key: 'ArrowRight' })
    expect(document.activeElement).toBe(btnAt(1).element)

    await btnAt(1).trigger('keydown', { key: 'ArrowDown' })
    expect(document.activeElement).toBe(btnAt(4).element)

    await btnAt(4).trigger('keydown', { key: 'ArrowLeft' })
    expect(document.activeElement).toBe(btnAt(3).element)

    await btnAt(3).trigger('keydown', { key: 'ArrowUp' })
    expect(document.activeElement).toBe(btnAt(0).element)

    await btnAt(0).trigger('keydown', { key: 'End' })
    expect(document.activeElement).toBe(btnAt(8).element)

    await btnAt(8).trigger('keydown', { key: 'Home' })
    expect(document.activeElement).toBe(btnAt(0).element)

    // 2. Virtualized 3-column grid (240 nodes): moving to an already-mounted neighbor does not recenter-jump scrollTop,
    // while jumping to an unmounted distant row (End) reveals and mounts the target row.
    const large = setup(240)
    await nextTick()
    large.host.scrollTop = 120
    const first = large.wrapper.get<HTMLButtonElement>('[data-node="node 0"] button')
    first.element.focus()
    await first.trigger('keydown', { key: 'ArrowRight' })
    await nextTick()
    expect(document.activeElement?.textContent).toBe('node 1')
    expect(large.host.scrollTop).toBe(120)

    await large.wrapper.get<HTMLButtonElement>('[data-node="node 1"] button').trigger('keydown', { key: 'End' })
    await nextTick()
    expect(document.activeElement?.textContent).toBe('node 239')
    const scrollAfterEnd = large.host.scrollTop
    expect(scrollAfterEnd).toBeGreaterThan(120)
    await large.wrapper.get<HTMLButtonElement>('[data-node="node 239"] button').trigger('keydown', { key: 'ArrowUp' })
    await nextTick()
    expect(document.activeElement?.textContent).toBe('node 236')
    expect(large.host.scrollTop).toBe(scrollAfterEnd)
  })

  it('releases its observers and pending animation frame on page departure', async () => {
    const disconnect = vi.fn()
    vi.stubGlobal('ResizeObserver', class { observe() {} disconnect = disconnect })
    const cancel = vi.spyOn(window, 'cancelAnimationFrame')
    const { wrapper, host } = setup(2000)
    host.dispatchEvent(new Event('scroll'))
    wrapper.unmount()
    expect(disconnect).toHaveBeenCalledOnce()
    expect(cancel).toHaveBeenCalled()
    // No leftover handler should schedule more work.
    const request = vi.spyOn(window, 'requestAnimationFrame')
    host.dispatchEvent(new Event('scroll'))
    expect(request).not.toHaveBeenCalled()
  })
})

describe('phone row height', () => {
  it('windows phone list rows at the one-line row height and keeps --node-height aligned across the 80-node threshold', async () => {
    const { wrapper } = setup(120)
    await wrapper.setProps({ compact: true })
    await nextTick()
    expect((wrapper.element as HTMLElement).style.getPropertyValue('--node-height')).toBe(`${NODE_ROW.phoneList.height}px`)
    expect(NODE_ROW.phoneList.height).toBe(48)
    await wrapper.setProps({ dense: true })
    await nextTick()
    expect((wrapper.element as HTMLElement).style.getPropertyValue('--node-height')).toBe(`${NODE_ROW.phoneGrid.height}px`)
    expect((wrapper.element as HTMLElement).style.getPropertyValue('--node-gap')).toBe(`${NODE_ROW.phoneGrid.gap}px`)

    // Below vs above 80-node virtualization threshold share the exact same desktop card height.
    const small = setup(40)
    const large = setup(120)
    await nextTick()
    expect((small.wrapper.element as HTMLElement).style.getPropertyValue('--node-height')).toBe(
      (large.wrapper.element as HTMLElement).style.getPropertyValue('--node-height'),
    )
  })
})

describe('row geometry matches the painted rows', () => {
  it('aligns both spacers and reveals the last long name through card, list and phone layout changes', async () => {
    const { wrapper } = setup(2000)
    for (const [props, row, stacked] of [
      [{ longNames: true }, NODE_ROW.desktopCard, true],
      [{ list: true }, NODE_ROW.desktopList, false],
      [{ list: false, compact: true }, NODE_ROW.phoneLong, true],
      [{ dense: true }, NODE_ROW.phoneGrid, true],
    ] as const) {
      await wrapper.setProps(props)
      expect(wrapper.classes().includes('stacked')).toBe(stacked)
      const style = (wrapper.element as HTMLElement).style
      expect(style.getPropertyValue('--node-height')).toBe(`${row.height}px`)
      expect(style.getPropertyValue('--node-gap')).toBe(`${row.gap}px`)
      await wrapper.vm.reveal('node 1000')
      const cards = wrapper.findAll('.node')
      const first = Number(cards[0]!.attributes('data-node')!.split(' ')[1])
      const remaining = 2000 - first - cards.length
      expect(wrapper.findAll('.node-spacer').map((item) => (item.element as HTMLElement).style.height)).toEqual(
        [first, remaining].map((count) => `${count * (row.height + row.gap) - row.gap}px`),
      )
      await wrapper.vm.reveal('node 1999')
      expect(wrapper.findAll('.node').at(-1)!.attributes('data-node')).toBe('node 1999')
      expect(wrapper.findAll('.node-spacer')).toHaveLength(1)
    }
  })

  it('scrolls a windowed phone grid with the same stride the CSS paints (no 50/56 drift)', async () => {
    const { wrapper, host } = setup(400)
    await wrapper.setProps({ compact: true, dense: true })
    await nextTick()
    // Two columns: row N starts at N * (height + gap).
    vi.spyOn(window, 'getComputedStyle').mockReturnValue({ gridTemplateColumns: '150px 150px', paddingTop: '0' } as CSSStyleDeclaration)
    const stride = NODE_ROW.phoneGrid.height + NODE_ROW.phoneGrid.gap
    host.scrollTop = stride * 50
    host.dispatchEvent(new Event('scroll'))
    await new Promise((resolve) => requestAnimationFrame(() => resolve(null)))
    await nextTick()
    const first = wrapper.find('.node').attributes('data-node')
    // Three rows of overscan above the viewport top, two nodes per row.
    expect(first).toBe(`node ${(50 - 3) * 2}`)
    const spacer = wrapper.find('.node-spacer').element as HTMLElement
    expect(spacer.style.height).toBe(`${(50 - 3) * stride - NODE_ROW.phoneGrid.gap}px`)
  })

  it('pins every row to --node-height instead of a looser min-height', () => {
    const source = readFileSync(resolve(process.cwd(), 'src/components/ProxyNodeGrid.vue'), 'utf8')
    expect(source).toMatch(/:deep\(\.node\)\s*\{[^}]*height:\s*var\(--node-height\)/)
    const page = readFileSync(resolve(process.cwd(), 'src/views/ProxiesView.vue'), 'utf8')
    const style = page.slice(page.indexOf('<style'))
    // The page stylesheet must not re-introduce row heights that disagree with NODE_ROW,
    // whatever the selector shape (`.node {`, `.nodes.list .node.selected {`, `:is(...) .node:hover {`).
    expect(rowHeightOverrides(style)).toEqual([])
  })

  it('flags any page rule whose subject is a node row and sets a height', () => {
    const css = `
      .page.proxies .nodes.list .node.selected { min-height: 60px; }
      .compact .page.proxies .node:hover { height: 50px }
      @media (max-width: 600px) { :is(.a, .b) .node.located { max-height: 10px; } }
      .page.proxies .node .node-name { height: 12px; }
      .page.proxies .node-fav { height: 20px; }
      .page.proxies .nodes.list .node + .node::after { height: 0.5px; }
      .page.proxies .node { color: red; line-height: 1.2; }
    `
    expect(rowHeightOverrides(css)).toEqual([
      '.page.proxies .nodes.list .node.selected',
      '.compact .page.proxies .node:hover',
      ':is(.a, .b) .node.located',
    ])
  })

  it('tracks desktop density tiers across virtualized cards, list rows and parked spacers while leaving phones untouched', async () => {
    vi.spyOn(navigator, 'userAgent', 'get').mockReturnValue('Mozilla/5.0 (Windows NT 10.0; Win64; x64)')
    vi.stubGlobal('screen', { width: 1920, height: 1080 })
    vi.stubGlobal('innerWidth', 1280)
    vi.stubGlobal('innerHeight', 800)
    vi.stubGlobal('devicePixelRatio', 1)
    const releaseDensity = installDensity()
    cleanups.push(() => {
      releaseDensity()
      setDensityPreference('comfortable')
      localStorage.clear()
      document.documentElement.removeAttribute('data-density')
      document.documentElement.removeAttribute('data-low-dpi')
    })

    const { wrapper } = setup(400)
    const style = (wrapper.element as HTMLElement).style
    for (const tier of ['compact', 'standard', 'comfortable'] as const) {
      setDensityPreference(tier)
      await nextTick()
      const card = DENSITY_ROWS[tier].nodeCard
      expect(style.getPropertyValue('--node-height')).toBe(`${card.height}px`)
      expect(style.getPropertyValue('--node-gap')).toBe(`${card.gap}px`)
      await wrapper.vm.reveal('node 399')
      expect(wrapper.findAll('.node').at(-1)!.attributes('data-node')).toBe('node 399')

      await wrapper.setProps({ list: true })
      await nextTick()
      expect(wrapper.classes()).not.toContain('stacked')
      expect(style.getPropertyValue('--node-height')).toBe(`${DENSITY_ROWS[tier].nodeList}px`)
      expect(style.getPropertyValue('--node-gap')).toBe('0px')
      await wrapper.setProps({ list: false })
      await nextTick()
      expect(wrapper.classes()).toContain('stacked')
    }

    // Parked off-screen grid updates its placeholder height as density changes.
    vi.stubGlobal('IntersectionObserver', class { observe() {} disconnect() {} })
    vi.stubGlobal('ResizeObserver', class { observe() {} disconnect() {} })
    vi.spyOn(HTMLElement.prototype, 'getBoundingClientRect').mockImplementation(function (this: HTMLElement) {
      return { top: this.classList.contains('main') ? 0 : 1800, bottom: 2200, width: 960, height: 400 } as DOMRect
    })
    vi.spyOn(window, 'getComputedStyle').mockReturnValue({ gridTemplateColumns: '300px 300px' } as CSSStyleDeclaration)
    const parkedGrid = setup(40)
    const spacerHeight = () => (parkedGrid.wrapper.get('[data-testid="node-grid-parked"]').element as HTMLElement).style.height
    setDensityPreference('compact')
    await nextTick()
    expect(spacerHeight()).toBe(`${20 * (DENSITY_ROWS.compact.nodeCard.height + DENSITY_ROWS.compact.nodeCard.gap) - DENSITY_ROWS.compact.nodeCard.gap}px`)
    setDensityPreference('comfortable')
    await nextTick()
    expect(spacerHeight()).toBe(`${20 * (DENSITY_ROWS.comfortable.nodeCard.height + DENSITY_ROWS.comfortable.nodeCard.gap) - DENSITY_ROWS.comfortable.nodeCard.gap}px`)

    // Compact phone layouts stay pinned to NODE_ROW phone heights regardless of desktop density.
    setDensityPreference('compact')
    await wrapper.setProps({ compact: true, dense: true })
    await nextTick()
    expect(style.getPropertyValue('--node-height')).toBe(`${NODE_ROW.phoneGrid.height}px`)
    expect(style.getPropertyValue('--node-gap')).toBe(`${NODE_ROW.phoneGrid.gap}px`)
  })
})

describe('node name tails', () => {
  const tails = (names: string[], fill?: number) => {
    const start = nodeNameTails(names)
    return names.map((name) => name.slice(start(name, fill)))
  }

  it('keeps the number that tells alike names apart, with whole words before it', () => {
    expect(tails(['【AAA】🇭🇰 Hong Kong 01', '【AAA】🇭🇰 Hong Kong 11'])).toEqual(['Kong 01', 'Kong 11'])
    expect(tails(['HK Line 01 | x1.5 | Netflix', 'HK Line 02 | x1.5 | Netflix'])).toEqual(['01 | x1.5 | Netflix', '02 | x1.5 | Netflix'])
    expect(tails(['Hong Kong 01', 'Hong Kong 02'], 14)).toEqual(['', ''])
  })

  it('falls back to the last words when the difference is too far from the end or absent', () => {
    const ending = ' | IEPL Dedicated Line | Netflix | x1.5'
    expect(tails([`HK 01${ending}`, `HK 02${ending}`])).toEqual(['x1.5', 'x1.5'])
    expect(tails(['🇺🇸 美国 洛杉矶 CN2 GIA 高速 02'])).toEqual(['高速 02'])
    expect(tails(['香港', ''])).toEqual(['', ''])
  })

  it('allows a card to omit a long shared suffix while other layouts keep their usual tail', () => {
    const names = [1, 2].map((n) => `🇭🇰 香港实验性 IEPL 专线 ${n} | 流媒体加速 | 双栈网络 | 原生 IP | Disney+ · Netflix`)
    const cut = nodeNameTails(names)
    for (const name of names) {
      expect(cut(name, 10, 'card')).toBe(name.length)
      expect(name.slice(cut(name))).toBe('Netflix')
    }
  })

  it('keeps complete line numbers in two-column titles even when the last digit and description are shared', () => {
    const names = [1, 11, 21].map((n) => `🇯🇵 日本实验性 IEPL 专线 ${n} | x1.5 | Netflix`)
    const { compact } = nodeNameLayout(names)
    expect(names.map(compact)).toEqual([1, 11, 21].map((n) => `🇯🇵 日本实验性 IEPL 专线 ${n}`))
    expect(compact('【AAA】🇸🇬 新加坡实验性 IEPL 专线 11')).toBe('【AAA】🇸🇬 新加坡实验性 IEPL 专线 11')
  })

  it('keeps the same number visible in different regions even when their names start identically', () => {
    const names = ['【AAA】🇸🇬 新加坡实验性 IEPL 专线 4', '【AAA】🇯🇵 日本实验性 IEPL 专线 4']
    const { compact, tail } = nodeNameLayout(names)
    for (const name of names) {
      expect(compact(name)).toBe(name)
      expect(name.slice(tail(name, 4, 'card'))).toBe('4')
      expect(name.slice(tail(name, 10, 'card'))).toBe('专线 4')
    }
  })

  it('never cuts inside an emoji', () => {
    const line = '高速专线'.repeat(4)
    expect(tails([`${line}👨‍👩‍👧‍👦🇭🇰`, `${line}👨‍👩‍👧‍👦🇯🇵`])).toEqual(['🇭🇰', '🇯🇵'])
    expect(tails([`${line}👨‍👩‍👧‍👦01`, `${line}👨‍👩‍👧01`])).toEqual(['👨‍👩‍👧‍👦01', '👨‍👩‍👧01'])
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

  it('waits as a placeholder below the viewport and renders once it scrolls near', async () => {
    let notify: ((entries: { isIntersecting: boolean }[]) => void) | null = null
    vi.stubGlobal('IntersectionObserver', class {
      constructor(callback: (entries: { isIntersecting: boolean }[]) => void) { notify = callback }
      observe() {}
      disconnect() {}
    })
    const host = document.createElement('main')
    host.className = 'main'
    document.body.append(host)
    Object.defineProperty(host, 'clientHeight', { value: 600 })
    vi.spyOn(HTMLElement.prototype, 'getBoundingClientRect').mockImplementation(function (this: HTMLElement) {
      return (this === host ? { top: 0, bottom: 600, height: 600 } : { top: 3000, bottom: 3400, height: 400 }) as DOMRect
    })
    const nodes = Array.from({ length: 40 }, (_, i) => ({ name: `n${i}`, node_type: 'ss', tags: [], selected: false, delay_ms: null, failed: false }))
    const wrapper = mount(ProxyNodeGrid, {
      attachTo: host,
      props: { nodes, dense: false },
      slots: { default: ({ nodes }: { nodes: NodeItem[] }) => nodes.map((node) => h('div', { class: 'node', 'data-node': node.name })) },
    })
    cleanups.push(() => { wrapper.unmount(); host.remove() })
    await nextTick()
    expect(wrapper.find('[data-testid="node-grid-parked"]').exists()).toBe(true)
    expect(wrapper.findAll('.node')).toHaveLength(0)
    notify!([{ isIntersecting: true }])
    await nextTick()
    expect(wrapper.findAll('.node')).toHaveLength(40)
  })

  it('unparks immediately when filtering shrinks a parked grid to or below PARK_MIN', async () => {
    vi.stubGlobal('IntersectionObserver', class {
      observe() {}
      disconnect() {}
    })
    const host = document.createElement('main')
    host.className = 'main'
    document.body.append(host)
    Object.defineProperty(host, 'clientHeight', { value: 600 })
    vi.spyOn(HTMLElement.prototype, 'getBoundingClientRect').mockImplementation(function (this: HTMLElement) {
      return (this === host ? { top: 0, bottom: 600, height: 600 } : { top: 3000, bottom: 3400, height: 400 }) as DOMRect
    })
    const nodes = Array.from({ length: 40 }, (_, i) => ({ name: `n${i}`, node_type: 'ss', tags: [], selected: false, delay_ms: null, failed: false }))
    const wrapper = mount(ProxyNodeGrid, {
      attachTo: host,
      props: { nodes, dense: false },
      slots: { default: ({ nodes }: { nodes: NodeItem[] }) => nodes.map((node) => h('div', { class: 'node', 'data-node': node.name })) },
    })
    cleanups.push(() => { wrapper.unmount(); host.remove() })
    await nextTick()
    expect(wrapper.find('[data-testid="node-grid-parked"]').exists()).toBe(true)

    await wrapper.setProps({ nodes: nodes.slice(0, 3) })
    await nextTick()
    expect(wrapper.find('[data-testid="node-grid-parked"]').exists()).toBe(false)
    expect(wrapper.findAll('.node')).toHaveLength(3)
  })

  it('reflects pinned favorite re-ordering immediately inside a windowed grid', async () => {
    const { wrapper, nodes } = setup(120)
    await nextTick()
    expect(wrapper.findAll('.node')[0]!.attributes('data-node')).toBe('node 0')

    const reordered = [nodes[119]!, ...nodes.slice(0, 119)]
    await wrapper.setProps({ nodes: reordered })
    await nextTick()
    expect(wrapper.findAll('.node')[0]!.attributes('data-node')).toBe('node 119')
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

  it('pins favorites per group via inline star and context menu, and sorts by live testResults latency', async () => {
    const { wrapper, store } = await mountProxies()

    expect(groupNodeOrder(wrapper, '节点选择')).toEqual(['🇭🇰 香港 01', '🇯🇵 日本 01', '🇺🇸 美国 01', '🇸🇬 新加坡 01'])

    // Favorite US node in 节点选择 via inline star button -> pinned to top in 节点选择 only.
    await wrapper.find('[data-group-card="节点选择"] [data-testid="fav-node-🇺🇸 美国 01"]').trigger('click')
    await flushPromises()
    expect(groupNodeOrder(wrapper, '节点选择')[0]).toBe('🇺🇸 美国 01')
    expect(JSON.parse(localStorage.getItem(FAVORITE_NODES_STORAGE_KEY) ?? '{}')).toEqual({
      节点选择: ['🇺🇸 美国 01'],
    })

    // Open filter drawer and switch to delay sort -> favorite stays pinned first; remaining sort by live testResults latency.
    await toggleDisplay(wrapper)
    await wrapper.find('[data-testid="proxy-sort"] [data-value="delay"]').trigger('click')
    await flushPromises()
    expect(groupNodeOrder(wrapper, '节点选择')).toEqual(['🇺🇸 美国 01', '🇯🇵 日本 01', '🇭🇰 香港 01', '🇸🇬 新加坡 01'])

    // Live streamed testResults re-orders non-favorited nodes immediately without waiting for snapshot.
    store.testResults.value = { '🇭🇰 香港 01': { delay: 25, failed: false } }
    await flushPromises()
    expect(groupNodeOrder(wrapper, '节点选择')).toEqual(['🇺🇸 美国 01', '🇭🇰 香港 01', '🇯🇵 日本 01', '🇸🇬 新加坡 01'])

    // Unfavorite via desktop right-click ContextMenu.
    await wrapper.find('[data-group-card="节点选择"] [data-node="🇺🇸 美国 01"]').trigger('contextmenu')
    await flushPromises()
    const favMenuItem = document.querySelector<HTMLElement>('[data-testid="context-menu"] [data-menu-item="favorite"]')
    expect(favMenuItem?.textContent).toContain('取消收藏')
    favMenuItem?.click()
    await flushPromises()
    expect(store.isFavoriteNode('节点选择', '🇺🇸 美国 01')).toBe(false)
    expect(groupNodeOrder(wrapper, '节点选择')).toEqual(['🇭🇰 香港 01', '🇯🇵 日本 01', '🇺🇸 美国 01', '🇸🇬 新加坡 01'])
  })

  it('renders dynamic region filter chips, combines with protocol filter, and clears empty results in one click', async () => {
    const { wrapper } = await mountProxies()

    await toggleDisplay(wrapper)

    const regionBar = wrapper.find('[data-testid="proxy-region-filters"]')
    expect(regionBar.exists()).toBe(true)
    expect(regionBar.find('[data-testid="region-filter-HK"]').exists()).toBe(true)
    expect(regionBar.find('[data-testid="region-filter-JP"]').exists()).toBe(true)
    expect(regionBar.find('[data-testid="region-filter-US"]').exists()).toBe(true)
    expect(regionBar.find('[data-testid="region-filter-SG"]').exists()).toBe(true)
    expect(regionBar.find('[data-testid="region-filter-DE"]').exists()).toBe(false)

    // Select JP region -> both groups keep only JP nodes.
    await regionBar.find('[data-testid="region-filter-JP"]').trigger('click')
    await flushPromises()
    expect(groupNodeOrder(wrapper, '节点选择')).toEqual(['🇯🇵 日本 01'])

    // Closing the menu leaves the filter announced on its button.
    await toggleDisplay(wrapper)
    expect(wrapper.find('[data-testid="proxy-region-filters"]').exists()).toBe(false)
    expect(wrapper.get('[data-testid="active-filter-count"]').text()).toBe('1')

    // Re-open drawer and combine JP region with Trojan protocol (only US is Trojan) -> empty state with one-click reset.
    await toggleDisplay(wrapper)
    await wrapper.find('[data-testid="quick-filter-proto:Trojan"]').trigger('click')
    await flushPromises()
    expect(wrapper.find('[data-testid="no-match"]').exists()).toBe(true)

    await wrapper.find('[data-testid="reset-proxy-filters"]').trigger('click')
    await flushPromises()
    expect(wrapper.find('[data-testid="no-match"]').exists()).toBe(false)
    expect(groupNodeOrder(wrapper, '节点选择')).toHaveLength(4)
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

  it('shows standalone group jump bar on 3+ groups even while filtering, supports mobile/custom mode switcher, dialer fallback, all-auto default open, hide-failed empty guidance, quota dedupe, and ChainPath touch detail', async () => {
    const backend = createDemoBackend()
    const store = createStore(backend)
    store.snapshot.value = {
      ...store.snapshot.value,
      active_id: null,
      custom_profile_active: true,
      connected: true,
      kernel_running: true,
      node_catalog: [
        {
          name: '自动选择',
          kind: 'auto',
          group_type: 'url-test',
          now: '🇭🇰 落地 01',
          sort: 'default',
          pinnable: true,
          fixed: '🇭🇰 落地 01',
          hidden: false,
          icon: null,
          nodes: [
            { name: '🇭🇰 落地 01', node_type: '', tags: [], dialer_proxy: '🇸🇬 中转 01', selected: true, delay_ms: 88, failed: false },
            { name: '🇸🇬 中转 01', node_type: 'vless', tags: ['UDP'], selected: false, delay_ms: null, failed: true },
            { name: '剩余流量：50 GB', node_type: 'ss', tags: [], selected: false, delay_ms: null, failed: false },
          ],
        },
        {
          name: '故障转移',
          kind: 'auto',
          group_type: 'fallback',
          now: '🇭🇰 落地 01',
          sort: 'default',
          pinnable: true,
          fixed: null,
          hidden: false,
          icon: null,
          nodes: [
            { name: '🇭🇰 落地 01', node_type: '', tags: [], dialer_proxy: '🇸🇬 中转 01', selected: true, delay_ms: 88, failed: false },
            { name: '剩余流量：50 GB', node_type: 'ss', tags: [], selected: false, delay_ms: null, failed: false },
          ],
        },
        {
          name: '负载均衡',
          kind: 'auto',
          group_type: 'load-balance',
          now: '🇭🇰 落地 01',
          sort: 'default',
          pinnable: false,
          fixed: null,
          hidden: false,
          icon: null,
          nodes: [
            { name: '🇭🇰 落地 01', node_type: '', tags: [], dialer_proxy: '🇸🇬 中转 01', selected: true, delay_ms: 88, failed: false },
          ],
        },
      ],
    }

    const wrapper = mount(ProxiesView, {
      props: { compact: true },
      attachTo: document.body,
      global: { provide: { [STORE]: store } },
    })
    cleanups.push(() => {
      wrapper.unmount()
      store.stop()
    })
    await flushPromises()

    // All-auto config opens the first group by default.
    expect(wrapper.find('[data-group-card="自动选择"]').classes()).toContain('open')

    // Mobile & custom-profile mode switcher is rendered.
    expect(wrapper.find('[data-testid="proxies-mobile-mode"]').exists()).toBe(true)

    // Standalone group jump bar is visible even without opening filter drawer.
    expect(wrapper.find('[data-testid="proxy-filter-drawer"]').exists()).toBe(false)
    expect(wrapper.find('[data-testid="group-jump-bar"]').exists()).toBe(true)

    // An empty node_type renders no protocol line; the relay stays in the label and title.
    const nodeCard = wrapper.find('[data-group-card="自动选择"] [data-node="🇭🇰 落地 01"]')
    expect(nodeCard.find('[data-testid="node-meta"]').exists()).toBe(false)
    expect(nodeCard.get('.node-select').attributes('aria-label')).toContain('链式（前置：🇸🇬 中转 01）')
    expect(nodeCard.get('.node-name').attributes('title')).toContain('链式（前置：🇸🇬 中转 01）')
    expect(nodeCard.find('.node-type').exists()).toBe(false)

    // Touch ChainPath expansion reveals full chain detail without toggling group collapse.
    const relayBadge = wrapper.find('[data-group-card="自动选择"] [data-testid="chain-relay-badge"]')
    expect(relayBadge.exists()).toBe(true)
    await relayBadge.trigger('click')
    await flushPromises()
    expect(document.body.querySelector('[data-testid="chain-detail"]')?.textContent).toContain('🇸🇬 中转 01')
    expect(wrapper.find('[data-group-card="自动选择"]').classes()).toContain('open')

    // Expand second group -> identical info-node quota banner is deduplicated (shown only once).
    await wrapper.find('[data-testid="group-toggle-故障转移"]').trigger('click')
    await flushPromises()
    expect(wrapper.findAll('[data-testid="group-info"]')).toHaveLength(1)

    // Filtering to a failed-only node while hideFailed is active shows explicit hide-failed empty guidance.
    await wrapper.find('[data-testid="toggle-options"]').trigger('click')
    await flushPromises()
    // Phone filters open in the shared Modal sheet teleported to <body>.
    const sheet = new DOMWrapper(document.body).get('[role="dialog"] [data-testid="proxy-filter-drawer"]')
    await sheet.get('[data-testid="hide-failed-nodes"]').trigger('click')
    await sheet.get('[data-testid="region-filter-SG"]').trigger('click')
    await flushPromises()
    expect(wrapper.find('[data-testid="no-match"]').text()).toContain('超时')
    expect(wrapper.find('[data-testid="show-failed-nodes-empty"]').exists()).toBe(true)
    await wrapper.find('[data-testid="show-failed-nodes-empty"]').trigger('click')
    await flushPromises()
    expect(wrapper.find('[data-testid="no-match"]').exists()).toBe(false)
    expect(wrapper.find('[data-node="🇸🇬 中转 01"]').exists()).toBe(true)
  })

  it('preserves active search/region filters when jumping via group-jump-bar on desktop and captures frozen state when mounted or switched to delay mid-test', async () => {
    const backend = createDemoBackend()
    const store = createStore(backend)
    localStorage.setItem('billow:proxy-sort', JSON.stringify('delay'))
    store.snapshot.value = {
      ...store.snapshot.value,
      connected: true,
      kernel_running: true,
      node_catalog: [
        {
          name: '主力组',
          kind: 'manual',
          group_type: 'select',
          now: '🇭🇰 香港 01',
          sort: 'default',
          pinnable: false,
          fixed: null,
          hidden: false,
          icon: null,
          nodes: [
            { name: '🇭🇰 香港 01', node_type: 'ss', tags: ['UDP'], selected: true, delay_ms: 150, failed: false },
            { name: '🇯🇵 日本 01', node_type: 'vless', tags: ['UDP'], selected: false, delay_ms: 80, failed: false },
          ],
        },
        {
          name: '流媒体',
          kind: 'manual',
          group_type: 'select',
          now: '🇭🇰 香港 01',
          sort: 'default',
          pinnable: false,
          fixed: null,
          hidden: false,
          icon: null,
          nodes: [
            { name: '🇭🇰 香港 01', node_type: 'ss', tags: ['UDP'], selected: true, delay_ms: 150, failed: false },
            { name: '🇯🇵 日本 01', node_type: 'vless', tags: ['UDP'], selected: false, delay_ms: 80, failed: false },
          ],
        },
        {
          name: 'AI 服务',
          kind: 'manual',
          group_type: 'select',
          now: '🇭🇰 香港 01',
          sort: 'default',
          pinnable: false,
          fixed: null,
          hidden: false,
          icon: null,
          nodes: [
            { name: '🇭🇰 香港 01', node_type: 'ss', tags: ['UDP'], selected: true, delay_ms: 150, failed: false },
            { name: '🇯🇵 日本 01', node_type: 'vless', tags: ['UDP'], selected: false, delay_ms: 80, failed: false },
          ],
        },
      ],
    }
    // Start a latency test BEFORE ProxiesView mounts to verify immediate freeze capture.
    store.activeTest.value = { kind: 'all' }

    const wrapper = mount(ProxiesView, {
      attachTo: document.body,
      global: { provide: { [STORE]: store } },
    })
    cleanups.push(() => {
      wrapper.unmount()
      store.stop()
    })
    await flushPromises()

    // Order is frozen immediately upon mount mid-test (JP 80ms ahead of HK 150ms).
    expect(groupNodeOrder(wrapper, '主力组')).toEqual(['🇯🇵 日本 01', '🇭🇰 香港 01'])
    store.testResults.value = { '🇭🇰 香港 01': { delay: 15, failed: false } }
    await flushPromises()
    expect(groupNodeOrder(wrapper, '主力组')).toEqual(['🇯🇵 日本 01', '🇭🇰 香港 01'])

    // Open filter drawer; switching sort to default then back to delay mid-test captures the current delay order and keeps it frozen.
    await toggleDisplay(wrapper)
    await wrapper.find('[data-testid="proxy-sort"] [data-value="default"]').trigger('click')
    await flushPromises()
    expect(groupNodeOrder(wrapper, '主力组')).toEqual(['🇭🇰 香港 01', '🇯🇵 日本 01'])
    await wrapper.find('[data-testid="proxy-sort"] [data-value="delay"]').trigger('click')
    await flushPromises()
    expect(groupNodeOrder(wrapper, '主力组')).toEqual(['🇭🇰 香港 01', '🇯🇵 日本 01'])
    store.testResults.value = { '🇭🇰 香港 01': { delay: 15, failed: false }, '🇯🇵 日本 01': { delay: 5, failed: false } }
    await flushPromises()
    // Still frozen at HK first until test finishes!
    expect(groupNodeOrder(wrapper, '主力组')).toEqual(['🇭🇰 香港 01', '🇯🇵 日本 01'])
    store.activeTest.value = null
    await flushPromises()
    expect(groupNodeOrder(wrapper, '主力组')).toEqual(['🇯🇵 日本 01', '🇭🇰 香港 01'])

    // Apply a region filter and jump to AI 服务 via standalone group-jump-bar -> filter MUST stay active!
    expect(wrapper.find('[data-testid="proxy-filter-drawer"]').exists()).toBe(true)
    await wrapper.find('[data-testid="region-filter-HK"]').trigger('click')
    await flushPromises()
    expect(wrapper.find('[data-testid="group-jump-bar"]').exists()).toBe(true)

    await wrapper.find('[data-testid="jump-group-AI 服务"]').trigger('click')
    await flushPromises()
    expect(wrapper.find('[data-testid="region-filter-HK"]').attributes('aria-pressed')).toBe('true')
    expect(wrapper.find('[data-group-card="AI 服务"]').classes()).toContain('open')
    expect(groupNodeOrder(wrapper, 'AI 服务')).toEqual(['🇭🇰 香港 01'])
  })
})

describe('ProxiesView insecure marks, auto-hidden nodes and per-node checks (R1, R4, R6, R9)', () => {
  const insecureNode = (over: Partial<NodeItem>): NodeItem => ({
    name: '', node_type: 'vmess', tags: [], selected: false, delay_ms: null, failed: false, ...over,
  })

  async function mountWith(options: { marks?: boolean; probe?: boolean; compact?: boolean; hiddenCount?: number } = {}) {
    const backend = createDemoBackend()
    const store = createStore(backend)
    const info = await backend.appInfo()
    store.app.value = { ...info, insecure_node_marks: Boolean(options.marks) }
    const marks = (reasons: string[]) => (options.marks ? { insecure: reasons } : {})
    store.snapshot.value = {
      ...store.snapshot.value,
      active_id: 'demo-profile',
      connected: true,
      kernel_running: true,
      settings: { ...store.snapshot.value.settings, node_probe: Boolean(options.probe) },
      node_catalog: [
        {
          name: '节点选择',
          kind: 'manual',
          group_type: 'select',
          now: '香港 01',
          sort: 'default',
          pinnable: false,
          fixed: null,
          hidden: false,
          icon: null,
          nodes: [
            insecureNode({ name: '香港 01', selected: true, ...marks(['plaintext']) }),
            insecureNode({ name: '日本 01', ...marks(['cert_unverified', 'weak_cipher']) }),
            insecureNode({ name: '美国 01', node_type: 'trojan' }),
            insecureNode({ name: '新加坡 01', node_type: 'trojan', ...(options.hiddenCount ? { auto_hidden: true } : {}) }),
            insecureNode({ name: 'DIRECT', node_type: 'direct' }),
          ],
        },
      ],
    }
    const wrapper = mount(ProxiesView, {
      props: { compact: Boolean(options.compact) },
      attachTo: document.body,
      global: { provide: { [STORE]: store } },
    })
    cleanups.push(() => {
      wrapper.unmount()
      store.stop()
    })
    await flushPromises()
    return { wrapper, store, backend }
  }

  function nodeNames(wrapper: ReturnType<typeof mount>): string[] {
    return wrapper.findAll('[data-group-card="节点选择"] .node[data-node]').map((el) => el.attributes('data-node') ?? '')
  }

  it('renders no insecure/auto-hidden marks while off and offers in-place node_probe enable on probe actions (R8)', async () => {
    const { wrapper, store, backend } = await mountWith()
    expect(wrapper.find('[data-testid^="node-insecure-"]').exists()).toBe(false)
    await toggleDisplay(wrapper)
    expect(wrapper.find('[data-testid="hide-insecure-nodes"]').exists()).toBe(false)
    expect(wrapper.find('[data-testid="auto-hidden-nodes"]').exists()).toBe(false)
    expect(wrapper.find('[data-testid="auto-hidden-cue"]').exists()).toBe(false)

    await wrapper.find('[data-node="日本 01"]').trigger('contextmenu')
    await flushPromises()
    const probe = document.querySelector<HTMLElement>('[data-testid="context-menu"] [data-menu-item="probe"]')!
    expect(document.querySelector('[data-testid="context-menu"]')!.textContent).toContain('需开启节点探针')
    const requests = [vi.spyOn(backend, 'serviceProbe'), vi.spyOn(backend, 'serviceProbeGroup')]
    probe.click()
    await flushPromises()
    // Opens in-place enable modal instead of forcing navigation to Settings (R8).
    expect(store.networkCheck.value).toBeNull()
    expect(document.querySelector('[data-testid="enable-node-probe-modal"]')).not.toBeNull()
    for (const request of requests) expect(request).not.toHaveBeenCalled()

    const ensureSpy = vi.spyOn(store, 'ensureNodeProbe').mockImplementation(async () => {
      store.snapshot.value = {
        ...store.snapshot.value,
        settings: { ...store.snapshot.value.settings, node_probe: true },
      }
      return true
    })
    document.querySelector<HTMLElement>('[data-testid="confirm-enable-node-probe"]')!.click()
    await flushPromises()
    expect(ensureSpy).toHaveBeenCalledTimes(1)
    expect(store.networkCheck.value).toMatchObject({ nodes: ['日本 01'] })
    const dialog = mount(NetworkCheckDialog, { attachTo: document.body, global: { provide: { [STORE]: store } } })
    await flushPromises()
    expect(document.querySelector('[data-testid="network-check-probe-off"]')).toBeNull()
    dialog.unmount()

    await wrapper.find('[data-node="日本 01"]').trigger('contextmenu')
    await flushPromises()
    document.querySelector<HTMLElement>('[data-testid="context-menu"] [data-menu-item="copy"]')?.click()
    await flushPromises()

    // Group context menu exposes batch bandwidth test, probe, and custom test URL.
    await wrapper.find('[data-group-card="节点选择"] .group-head').trigger('contextmenu')
    await flushPromises()
    expect(document.querySelector('[data-testid="context-menu"] [data-menu-item="batch-bandwidth"]')).not.toBeNull()
    expect(document.querySelector('[data-testid="context-menu"] [data-menu-item="probe"]')).not.toBeNull()
  })

  it('marks insecure nodes with their reasons and hides them from view while keeping the selected node', async () => {
    const { wrapper, store } = await mountWith({ marks: true })
    const badge = wrapper.find('[data-testid="node-insecure-日本 01"]')
    expect(badge.exists()).toBe(true)
    expect(badge.attributes('title')).toBe('不安全：跳过证书验证、弱加密或无加密')
    const toast = vi.spyOn(store, 'toast')
    await badge.trigger('click')
    expect(toast).toHaveBeenCalledWith(expect.stringContaining('跳过证书验证'), 'info')
    expect(store.snapshot.value.node_catalog[0]!.now).toBe('香港 01')

    await toggleDisplay(wrapper)
    const chip = wrapper.find('[data-testid="hide-insecure-nodes"]')
    expect(chip.text()).toContain('2')
    await chip.trigger('click')
    await flushPromises()
    expect(nodeNames(wrapper)).toEqual(['香港 01', '美国 01', '新加坡 01', 'DIRECT'])
    expect(JSON.parse(localStorage.getItem('billow:proxy-hide-insecure') ?? 'false')).toBe(true)

    // Turning the marks off drops the filter and the badges with them.
    store.app.value = { ...store.app.value!, insecure_node_marks: false }
    await flushPromises()
    expect(nodeNames(wrapper)).toContain('日本 01')
    expect(wrapper.find('[data-testid="hide-insecure-nodes"]').exists()).toBe(false)
    expect(wrapper.find('[data-testid^="node-insecure-"]').exists()).toBe(false)
  })

  it('marks auto-hidden nodes on the 显示 button, lets the user peek and restores them', async () => {
    const { wrapper, backend } = await mountWith({ hiddenCount: 1 })
    expect(nodeNames(wrapper)).not.toContain('新加坡 01')
    const trigger = wrapper.get('[data-testid="toggle-proxy-filters"]')
    expect(trigger.find('[data-testid="auto-hidden-cue"]').exists()).toBe(true)
    expect(trigger.attributes('aria-label')).toContain('已自动隐藏 1 个节点')
    // The filters unfold by themselves while something is hidden.
    await trigger.trigger('click')
    await flushPromises()
    const peek = wrapper.find('[data-testid="auto-hidden-nodes"]')
    expect(peek.text()).toContain('已自动隐藏 1 个')
    await peek.trigger('click')
    await flushPromises()
    expect(nodeNames(wrapper)).toContain('新加坡 01')
    expect(wrapper.find('[data-node="新加坡 01"]').classes()).toContain('auto-hidden-node')

    const restore = vi.spyOn(backend, 'restoreAutoHidden')
    await wrapper.find('[data-testid="restore-auto-hidden"]').trigger('click')
    await flushPromises()
    expect(restore).toHaveBeenCalledWith('demo-profile')
  })

  it('offers 检测服务可用性 in node and group menus only while per-node checks are on', async () => {
    const { wrapper, store } = await mountWith({ probe: true })
    await wrapper.find('[data-node="日本 01"]').trigger('contextmenu')
    await flushPromises()
    document.querySelector<HTMLElement>('[data-testid="context-menu"] [data-menu-item="probe"]')!.click()
    await flushPromises()
    expect(store.networkCheck.value).toMatchObject({ tab: 'services', nodes: ['日本 01'], label: '日本 01' })
    // Probing never changes the selection.
    expect(store.snapshot.value.node_catalog[0]!.now).toBe('香港 01')

    store.closeNetworkCheck()
    await wrapper.find('[data-group-card="节点选择"] .group-head').trigger('contextmenu')
    await flushPromises()
    document.querySelector<HTMLElement>('[data-testid="context-menu"] [data-menu-item="probe"]')!.click()
    await flushPromises()
    expect(store.networkCheck.value).toMatchObject({
      tab: 'services',
      nodes: ['香港 01', '日本 01', '美国 01', '新加坡 01'],
      label: '节点选择',
    })

    // The entry needs a running kernel.
    store.closeNetworkCheck()
    store.snapshot.value = { ...store.snapshot.value, kernel_running: false, connected: false }
    await flushPromises()
    await wrapper.find('[data-node="日本 01"]').trigger('contextmenu')
    await flushPromises()
    const item = document.querySelector<HTMLElement>('[data-testid="context-menu"] [data-menu-item="probe"]')
    expect(item?.getAttribute('aria-disabled') ?? String((item as HTMLButtonElement | null)?.disabled)).toMatch(/true/)
  })

  it('offers the group check in the group menu on phones', async () => {
    const { wrapper, store } = await mountWith({ probe: true, compact: true })
    await wrapper.find('[data-testid="group-more-节点选择"]').trigger('click')
    await flushPromises()
    const entry = document.querySelector<HTMLElement>('[data-menu-item="probe"]')
    expect(entry?.textContent).toContain('检测服务可用性')
    entry!.click()
    await flushPromises()
    expect(store.networkCheck.value?.nodes).toEqual(['香港 01', '日本 01', '美国 01', '新加坡 01'])
  })
})
