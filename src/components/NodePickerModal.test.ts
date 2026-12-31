import { flushPromises, mount } from '@vue/test-utils'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { createDemoBackend } from '../lib/demo'
import { applyLocale } from '../lib/i18n'
import { createStore, STORE } from '../lib/store'
import type { NodeGroup } from '../lib/types'
import NodePickerModal from './NodePickerModal.vue'

const cleanups: (() => void)[] = []

function makeGroup(): NodeGroup {
  return {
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
      { name: '自动选择', node_type: 'url-test', tags: [], selected: false, delay_ms: 85, failed: false },
      { name: '🇭🇰 香港 01', node_type: 'ss', tags: ['UDP'], selected: true, delay_ms: 150, failed: false },
      { name: '🇯🇵 东京 02', node_type: 'vless', tags: ['UDP'], selected: false, delay_ms: 90, failed: false },
      { name: '🇺🇸 洛杉矶 01', node_type: 'trojan', tags: [], selected: false, delay_ms: 210, failed: false },
      { name: '🇸🇬 新加坡 01', node_type: 'vless', tags: ['UDP'], selected: false, delay_ms: null, failed: true },
      { name: 'DIRECT', node_type: 'direct', tags: [], selected: false, delay_ms: null, failed: false },
    ],
  }
}

async function mountPicker(groupOverride?: NodeGroup) {
  const backend = createDemoBackend()
  const store = createStore(backend)
  const group = groupOverride ?? makeGroup()
  store.snapshot.value = {
    ...store.snapshot.value,
    connected: true,
    kernel_running: true,
    node_catalog: [
      group,
      {
        name: '自动选择',
        kind: 'auto',
        group_type: 'url-test',
        now: '🇯🇵 东京 02',
        sort: 'default',
        pinnable: true,
        fixed: null,
        hidden: false,
        icon: null,
        nodes: group.nodes.slice(1, 5),
      },
    ],
  }
  const onClose = vi.fn()
  const wrapper = mount(NodePickerModal, {
    props: { open: true, group },
    attrs: { onClose },
    attachTo: document.body,
    global: { provide: { [STORE]: store } },
  })
  cleanups.push(() => {
    wrapper.unmount()
    store.stop()
  })
  await flushPromises()
  return { wrapper, store, backend, onClose, group }
}

function pickerNodeOrder(): string[] {
  return [...document.querySelectorAll<HTMLElement>('[data-testid="node-picker-list"] [data-picker-node]')].map(
    (el) => el.dataset.pickerNode ?? '',
  )
}

function findEl(selector: string): HTMLElement {
  const el = document.querySelector<HTMLElement>(selector)
  if (!el) throw new Error(`Missing element: ${selector}`)
  return el
}

async function openFilters() {
  findEl('[data-testid="node-picker-filter-toggle"]').click()
  await flushPromises()
}

async function openMenu() {
  findEl('[data-testid="node-picker-more"]').click()
  await flushPromises()
}

afterEach(() => {
  cleanups.splice(0).forEach((cleanup) => cleanup())
  applyLocale('zh-CN')
  document.body.innerHTML = ''
  localStorage.clear()
  vi.restoreAllMocks()
})

describe('NodePickerModal T4 virtualization, keyboard nav, anti-jump & compact head (R3, R4)', () => {

  it('freezes delay sort while testing and offers cancel & retest-failed controls', async () => {
    const { store } = await mountPicker()
    await openFilters()
    findEl('[data-testid="node-picker-sort"] [data-value="delay"]').click()
    await flushPromises()

    const beforeOrder = pickerNodeOrder()
    const retestSpy = vi.spyOn(store, 'retestFailedNodes').mockResolvedValue(undefined)
    await openMenu()
    findEl('[data-testid="node-picker-retest-failed"]').click()
    expect(retestSpy).toHaveBeenCalledWith('节点选择')

    store.activeTest.value = { kind: 'group', group: '节点选择' }
    await flushPromises()
    store.testResults.value = { '🇺🇸 洛杉矶 01': { delay: 10, failed: false } }
    await flushPromises()
    // Order stays frozen while testing is in-flight.
    expect(pickerNodeOrder()).toEqual(beforeOrder)

    const cancelSpy = vi.spyOn(store, 'cancelNodeTest').mockImplementation(async () => {
      store.activeTest.value = null
      return true
    })
    findEl('[data-testid="node-picker-cancel-test"]').click()
    await flushPromises()
    expect(cancelSpy).toHaveBeenCalledTimes(1)
    // After testing ends, the faster node rises to the top.
    expect(pickerNodeOrder()[0]).toBe('🇺🇸 洛杉矶 01')
  })

  it('reaches the fastest node and the Proxies page from the menu, and shows 恢复自动 only for a fixed group', async () => {
    const { store, onClose } = await mountPicker()
    expect(document.querySelector('[data-testid="node-picker-unfix"]')).toBeNull()
    const select = vi.spyOn(store, 'selectNode').mockResolvedValue(undefined)
    await openMenu()
    const fastest = findEl('[data-testid="node-picker-fastest"]')
    expect(fastest.textContent).toContain('90 ms')
    fastest.click()
    await flushPromises()
    expect(select).toHaveBeenCalledWith('节点选择', '🇯🇵 东京 02')
    await openMenu()
    findEl('[data-testid="node-picker-open-proxies"]').click()
    await flushPromises()
    expect(onClose).toHaveBeenCalled()
    expect(store.page.value).toBe('proxies')

    cleanups.splice(0).forEach((cleanup) => cleanup())
    document.body.innerHTML = ''
    const fixed = await mountPicker({ ...makeGroup(), kind: 'auto', group_type: 'url-test', pinnable: true, fixed: '🇭🇰 香港 01' })
    const unfix = vi.spyOn(fixed.store, 'unfixGroup').mockResolvedValue(undefined as never)
    findEl('.modal-foot [data-testid="node-picker-unfix"]').click()
    await flushPromises()
    expect(unfix).toHaveBeenCalledWith('节点选择')
  })
})
