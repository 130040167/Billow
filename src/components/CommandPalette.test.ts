import { flushPromises, mount } from '@vue/test-utils'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { nextTick } from 'vue'
import CommandPalette from './CommandPalette.vue'

async function settle() {
  await flushPromises()
  await nextTick()
  await flushPromises()
}

function mountPalette(props: Record<string, unknown> = {}) {
  const trigger = document.createElement('button')
  trigger.textContent = '命令'
  document.body.appendChild(trigger)
  trigger.focus()
  const wrapper = mount(CommandPalette, { attachTo: document.body, props })
  return { wrapper, trigger }
}

function option(key: string) {
  return document.body.querySelector<HTMLElement>(`[data-command="${key}"]`)
}

function search(value: string) {
  const input = document.body.querySelector<HTMLInputElement>('.palette-search input')
  if (!input) throw new Error('palette input missing')
  input.value = value
  input.dispatchEvent(new Event('input', { bubbles: true }))
  return input
}

afterEach(() => {
  document.body.innerHTML = ''
  localStorage.removeItem('billow:palette-recent')
  vi.restoreAllMocks()
})

describe('CommandPalette', () => {

  it('never lists irreversible actions, even when a caller supplies one', async () => {
    const { wrapper } = mountPalette({
      actions: [
        { id: 'refresh', label: '刷新订阅', icon: 'refresh' },
        { id: 'remove', label: '删除配置', icon: 'trash' },
        { id: 'clear-logs', label: '清空日志', icon: 'trash' },
      ],
    })
    await settle()
    expect(option('action:refresh')).not.toBeNull()
    expect(option('action:remove')).toBeNull()
    expect(option('action:clear-logs')).toBeNull()
    expect(document.body.textContent).not.toContain('删除配置')
    expect(document.body.textContent).not.toContain('清空日志')
    wrapper.unmount()
  })

  it('searches profiles, proxy groups and manual nodes only when a query is entered', async () => {
    const { wrapper } = mountPalette({
      platform: 'desktop',
      connected: true,
      systemProxy: true,
      tun: false,
      profiles: [
        {
          id: 'p1',
          name: '星河云',
          kind: 'subscription',
          source: 'https://example.com',
          current: true,
          failure: null,
          override_text: '',
          override_error: null,
          used: null,
          total: null,
          expire: null,
          last_success_ms: null,
          interval_hours: 0,
          updated_ms: null,
          proxy_count: 10,
          age_recipients: [],
          user_agent: '',
        },
        {
          id: 'p2',
          name: '备用机场',
          kind: 'subscription',
          source: 'https://backup.example.com',
          current: false,
          failure: null,
          override_text: '',
          override_error: null,
          used: null,
          total: null,
          expire: null,
          last_success_ms: null,
          interval_hours: 0,
          updated_ms: null,
          proxy_count: 8,
          age_recipients: [],
          user_agent: '',
        },
      ],
      nodeCatalog: [
        {
          name: '节点选择',
          kind: 'manual',
          now: '香港 01',
          sort: 'default',
          group_type: 'select',
          icon: null,
          nodes: [
            { name: '香港 01', delay_ms: 42, failed: false, selected: true, node_type: 'vless', tags: ['UDP', 'Reality'] },
            { name: '日本 02', delay_ms: 68, failed: false, selected: false, node_type: 'trojan', tags: ['UDP'] },
          ],
        },
      ],
    })
    await settle()
    // Empty query stays concise: no profile or node spam.
    expect(option('profile:p2')).toBeNull()
    expect(option('node:节点选择:日本 02')).toBeNull()
    expect(option('action:toggle-system-proxy')?.textContent).toContain('关闭系统代理')
    expect(option('action:toggle-tun')?.textContent).toContain('开启 TUN 模式')

    search('备用')
    await nextTick()
    expect(option('profile:p2')).not.toBeNull()
    option('profile:p2')?.click()
    expect(wrapper.emitted('select-profile')).toEqual([['p2']])

    search('日本 02')
    await nextTick()
    const nodeOpt = option('node:节点选择:日本 02')
    expect(nodeOpt).not.toBeNull()
    expect(nodeOpt?.textContent).toContain('68 ms')
    nodeOpt?.click()
    expect(wrapper.emitted('select-node')).toEqual([['节点选择', '日本 02']])
    wrapper.unmount()
  })
})
