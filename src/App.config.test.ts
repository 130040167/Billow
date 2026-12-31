import { DOMWrapper, flushPromises, mount } from '@vue/test-utils'
import { afterEach, describe, expect, it, vi } from 'vitest'
import App from './App.vue'
import { createDemoBackend } from './lib/demo'
import type { Store } from './lib/store'
import type { KernelSettings } from './lib/types'

// Regression coverage for docs/requirements/2026-11-08-mihomo-config.md (R22–R26)
// and docs/requirements/2026-11-19-mihomo-support-gaps.md (R32–R35).

async function settle(ms = 1000) {
  await vi.advanceTimersByTimeAsync(ms)
  await flushPromises()
}

const mounted: { unmount: () => void }[] = []

async function mountApp(options: Parameters<typeof createDemoBackend>[0] = {}, width = 1200) {
  vi.useFakeTimers()
  const backend = createDemoBackend(options)
  const saved: KernelSettings[] = []
  const save = backend.saveSettings.bind(backend)
  backend.saveSettings = (settings) => {
    saved.push(JSON.parse(JSON.stringify(settings)))
    return save(settings)
  }
  const wrapper = mount(App, { props: { backend, width }, attachTo: document.body })
  mounted.push(wrapper)
  await settle(50)
  return { wrapper, backend, saved }
}

type Wrapper = Awaited<ReturnType<typeof mountApp>>['wrapper']

const body = () => new DOMWrapper(document.body)
const storeOf = (wrapper: Wrapper) => (wrapper.vm as unknown as { store: Store }).store

async function openPane(wrapper: Wrapper, tab: Parameters<Store['openSettings']>[0]) {
  storeOf(wrapper).openSettings(tab)
  await flushPromises()
}

const openKernelSettings = (wrapper: Wrapper) => openPane(wrapper, 'kernel')

/** Opens an editor dialog from its settings row; the dialog renders into <body>. */
async function openEditor(wrapper: Wrapper, testid: string) {
  await wrapper.find(`[data-testid="${testid}"]`).trigger('click')
  await flushPromises()
}

function rowWith(wrapper: Wrapper, title: string) {
  return wrapper.findAll('.srow').find((row) => row.find('.srow-title').exists() && row.find('.srow-title').text().startsWith(title))!
}

/** 全部跟随配置 lives on the kernel page behind a confirmation. */
async function resetAllOverrides(wrapper: Wrapper) {
  await openKernelSettings(wrapper)
  await wrapper.find('[data-testid="reset-overrides"]').trigger('click')
  await flushPromises()
  await body().find('[data-testid="confirm-reset-overrides"]').trigger('click')
  await settle(400)
}

afterEach(() => {
  mounted.splice(0).forEach((wrapper) => wrapper.unmount())
  localStorage.clear()
  document.body.innerHTML = ''
  vi.useRealTimers()
})

describe('LAN sharing', () => {

  it('R23: saves a user and an allow-list, and refuses half-filled or unreadable input', async () => {
    const { wrapper, saved } = await mountApp()
    await openPane(wrapper, 'network')
    await rowWith(wrapper, '局域网连接').find('[role="switch"]').trigger('click')
    await settle(400)
    const before = saved.length
    await openEditor(wrapper, 'open-lan-access')

    await body().find('[data-testid="lan-user"]').setValue('alice')
    await body().find('[data-testid="save-lan"]').trigger('click')
    await flushPromises()
    expect(saved.length).toBe(before)
    expect(body().find('[data-testid="lan-error"]').text()).toContain('用户名和密码需要同时填写')

    await body().find('[data-testid="lan-pass"]').setValue('s3cret')
    await body().find('[data-testid="lan-ips"]').setValue('192.168.1.0/24, phone')
    await body().find('[data-testid="save-lan"]').trigger('click')
    await flushPromises()
    expect(saved.length).toBe(before)
    expect(body().text()).toContain('无法识别「phone」')

    await body().find('[data-testid="lan-ips"]').setValue('192.168.1.0/24，10.0.0.8')
    await body().find('[data-testid="save-lan"]').trigger('click')
    await settle(400)
    const last = saved[saved.length - 1]!
    expect(last.lan_auth).toEqual(['alice:s3cret'])
    expect(last.lan_allowed_ips).toEqual(['192.168.1.0/24', '10.0.0.8'])
    expect(body().find('[data-testid="save-lan"]').exists()).toBe(false)
    const access = rowWith(wrapper, '访问控制')
    expect(access.find('.srow-badge').exists()).toBe(false)
    expect(access.get('.srow-desc').text()).toBe('需要密码 · 限 2 个地址')
  })
})

describe('batch editors', () => {
  async function openDns(wrapper: Wrapper) {
    storeOf(wrapper).openSettings('dns')
    await flushPromises()
  }

  it('keeps batch-edited DNS policies when switching back to the list, including YAML and #suffix servers', async () => {
    const { wrapper, saved } = await mountApp()
    await openDns(wrapper)
    await openEditor(wrapper, 'open-dns-policy')
    await body().find('[data-testid="toggle-policy-batch"]').trigger('click')
    await body().find('[data-testid="policy-batch-textarea"]').setValue(
      "+.corp.example = 180.76.76.76, 223.5.5.5\n'+.e6yun.com': [180.76.76.76]\ngeosite:cn = https://doh.pub/dns-query#DIRECT # note\n'+.a.com': [https://example.com/dns-query#h3=true]",
    )
    await body().find('[data-testid="toggle-policy-batch"]').trigger('click')
    const values = body().findAll('[data-testid="policy-list"] input').map((input) => (input.element as HTMLInputElement).value)
    expect(values).toEqual([
      '+.corp.example', '180.76.76.76, 223.5.5.5',
      '+.e6yun.com', '180.76.76.76',
      'geosite:cn', 'https://doh.pub/dns-query#DIRECT',
      '+.a.com', 'https://example.com/dns-query#h3=true',
    ])
    await body().find('[data-testid="save-dns-policy"]').trigger('click')
    await settle(400)
    expect(saved.at(-1)?.dns.nameserver_policy['+.e6yun.com']).toEqual(['180.76.76.76'])
  })

  it('refuses to leave batch mode while a line cannot be read', async () => {
    const { wrapper } = await mountApp()
    await openDns(wrapper)
    await openEditor(wrapper, 'open-dns-policy')
    await body().find('[data-testid="toggle-policy-batch"]').trigger('click')
    await body().find('[data-testid="policy-batch-textarea"]').setValue('+.ok.com = 1.1.1.1\n+.missing.com')
    expect(body().find('[data-testid="policy-batch-invalid"]').text()).toContain('第 2 行')
    expect(body().get('[data-testid="preset-cn-policy"]').attributes('disabled')).toBeDefined()
    await body().find('[data-testid="toggle-policy-batch"]').trigger('click')
    expect(body().find('[data-testid="policy-batch-textarea"]').exists()).toBe(true)
    expect((body().get('[data-testid="policy-batch-textarea"]').element as HTMLTextAreaElement).value).toContain('+.missing.com')
  })
})

/** The demo overview waits on a timer; fake timers must run it. */
async function overviewOf(backend: ReturnType<typeof createDemoBackend>) {
  const pending = backend.configOverview()
  await settle(200)
  return pending
}

describe('TUN route addresses (R32)', () => {
  async function openTun(wrapper: Wrapper) {
    storeOf(wrapper).openSettings('tun')
    await flushPromises()
  }

  it('saves 不走 TUN 的地址 into the running config, refuses an unreadable entry and is cleared by both resets', async () => {
    const { wrapper, backend, saved } = await mountApp()
    await openTun(wrapper)
    expect(wrapper.find('[data-testid="open-tun-route-exclude"]').exists()).toBe(true)
    expect(wrapper.find('[data-testid="open-tun-route-include"]').exists()).toBe(true)
    const editExclude = async (value: string) => {
      await openEditor(wrapper, 'open-tun-route-exclude')
      await body().find('[data-testid="tun-route-exclude-address-input"]').setValue(value)
      await body().find('[data-testid="tun-route-exclude-address-save"]').trigger('click')
      await settle(400)
    }

    await editExclude('192.168.0.0/16')
    expect(saved.at(-1)!.tun.route_exclude_address).toEqual(['192.168.0.0/16'])
    expect(saved.at(-1)!.tun.route_address).toBeNull()
    expect(rowWith(wrapper, '不走 TUN 的地址').find('.srow-badge').text()).toBe('已覆盖')
    expect(rowWith(wrapper, '不走 TUN 的地址').text()).toContain('192.168.0.0/16')
    const overview = await overviewOf(backend)
    expect((overview.effective.tun as Record<string, unknown>)['route-exclude-address']).toEqual(['192.168.0.0/16'])
    storeOf(wrapper).openConfig('overview')
    await settle(300)
    const row = body().find('.cfg-row[data-path="tun.route-exclude-address"]')
    expect(row.text()).toContain('192.168.0.0/16')
    expect(row.attributes('data-source')).toBe('billow')
    await body().find('.modal-foot .btn.primary').trigger('click')
    await flushPromises()

    // An unreadable entry keeps the dialog open and names the line.
    const count = saved.length
    await editExclude('300.1.1.0/24')
    expect(saved.length).toBe(count)
    expect(body().find('[data-testid="tun-route-exclude-address-error"]').text()).toContain('「300.1.1.0/24」')
    const unchanged = await overviewOf(backend)
    expect((unchanged.effective.tun as Record<string, unknown>)['route-exclude-address']).toEqual(['192.168.0.0/16'])
    await body().find('[data-testid="editor-cancel"]').trigger('click')
    await flushPromises()

    // TUN 恢复默认 drops the override.
    await wrapper.find('[data-testid="reset-tun"]').trigger('click')
    await flushPromises()
    await body().find('[data-testid="confirm-reset-tun"]').trigger('click')
    await settle(400)
    expect(saved.at(-1)!.tun.route_exclude_address).toBeNull()

    // 全部跟随配置 on the kernel page clears it too.
    await editExclude('10.0.0.0/8')
    expect(saved.at(-1)!.tun.route_exclude_address).toEqual(['10.0.0.0/8'])
    await resetAllOverrides(wrapper)
    expect(saved.at(-1)!.tun.route_exclude_address).toBeNull()
    expect(saved.at(-1)!.tun.route_address).toBeNull()
  })
})

describe('extra listeners, outbound interface and routing mark (R34)', () => {
  const net = (testid: string) => body().find(`[data-testid="${testid}"]`)

  it('saves a SOCKS port into the running config, lists it for LAN devices and refuses a clash with the mixed port', async () => {
    const { wrapper, backend, saved } = await mountApp()
    await openPane(wrapper, 'network')
    await openEditor(wrapper, 'open-extra-ports')
    await net('port-socks_port').setValue('7891')
    await net('save-net').trigger('click')
    await settle(400)
    expect(saved.at(-1)!.socks_port).toBe(7891)
    expect((await overviewOf(backend)).effective['socks-port']).toBe(7891)
    expect(rowWith(wrapper, '更多端口与出口').text()).toContain('已自定义 1 项')

    await rowWith(wrapper, '局域网连接').find('[role="switch"]').trigger('click')
    await settle(400)
    expect(wrapper.find('[data-testid="lan-extra-address"]').text()).toContain('SOCKS')
    expect(wrapper.find('[data-testid="lan-extra-address"]').text()).toContain('192.168.1.23:7891')

    const count = saved.length
    await openEditor(wrapper, 'open-extra-ports')
    await net('port-http_port').setValue('7890')
    await net('save-net').trigger('click')
    await settle(400)
    expect(saved.length).toBe(count)
    expect(net('net-error').text()).toContain('HTTP 端口 7890 与混合端口重复')
    expect((await overviewOf(backend)).effective.port).toBeUndefined()
    await net('undo-net').trigger('click')
    await flushPromises()

    storeOf(wrapper).openConfig('overview')
    await settle(300)
    const row = body().find('.cfg-row[data-path="socks-port"]')
    expect(row.text()).toContain('7891')
    expect(row.attributes('data-source')).toBe('billow')
    await body().find('.modal-foot .btn.primary').trigger('click')
    await flushPromises()

    // An interface name with a space is refused; 全部跟随配置 clears every new item.
    await openEditor(wrapper, 'open-extra-ports')
    await net('interface-choice').find('[data-value="custom"]').trigger('click')
    await net('interface-name').setValue('Wi Fi')
    await net('save-net').trigger('click')
    await flushPromises()
    expect(net('net-error').text()).toContain('不能包含空格')
    await net('interface-name').setValue('en0')
    await net('save-net').trigger('click')
    await settle(400)
    expect(saved.at(-1)!.interface_name).toBe('en0')
    await resetAllOverrides(wrapper)
    const last = saved.at(-1)!
    expect([last.socks_port, last.http_port, last.redir_port, last.tproxy_port, last.interface_name, last.routing_mark]).toEqual([
      null, null, null, null, null, null,
    ])
  })
})
