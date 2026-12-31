import { flushPromises, mount } from '@vue/test-utils'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { defineComponent, h, provide, ref } from 'vue'
import { createDemoBackend } from '../lib/demo'
import { createStore, STORE } from '../lib/store'
import NodeShareModal from './NodeShareModal.vue'

const cleanups: (() => void)[] = []

afterEach(() => {
  cleanups.splice(0).forEach((stop) => stop())
  document.body.innerHTML = ''
  localStorage.clear()
  vi.restoreAllMocks()
})

function find<T extends Element = HTMLElement>(selector: string): T {
  const el = document.querySelector<T>(selector)
  if (!el) throw new Error(`missing ${selector}`)
  return el
}

describe('NodeShareModal (R7, R10)', () => {

  it('renders subscription node detail, masks secrets by default, toggles reveal, and handles unsupported protocols (R2)', async () => {
    const writeText = vi.fn().mockResolvedValue(undefined)
    Object.defineProperty(navigator, 'clipboard', {
      configurable: true,
      value: { writeText },
    })

    const backend = createDemoBackend()
    const store = createStore(backend)
    await store.start()

    const open = ref(false)
    const nodeName = ref<string | null>(null)

    const Harness = defineComponent({
      setup() {
        provide(STORE, store)
        return () =>
          h(NodeShareModal, {
            open: open.value,
            nodeName: nodeName.value,
            onClose: () => {
              open.value = false
            },
          })
      },
    })

    const wrapper = mount(Harness, { attachTo: document.body })
    cleanups.push(() => {
      wrapper.unmount()
      store.stop()
    })
    await flushPromises()

    vi.spyOn(backend, 'nodeDetail').mockResolvedValueOnce({
      name: 'HK-Sub-01',
      protocol: 'vless',
      source: 'provider_cache',
      provider: 'AirportA',
      server: 'hk.example.com',
      port: 443,
      transport: 'ws',
      tls: true,
      sni: 'cdn.example.com',
      udp: true,
      dialer_proxy: 'Relay-01',
      tags: ['UDP', 'WS'],
      insecure: ['cert_unverified'],
      fields: [
        { key: 'server', value: 'hk.example.com', sensitive: false },
        { key: 'uuid', value: '11111111-2222-3333-4444-555555555555', sensitive: true },
      ],
      share_uri: 'vless://11111111-2222-3333-4444-555555555555@hk.example.com:443?security=tls#HK-Sub-01',
      share_unsupported_reason: null,
      has_sensitive_fields: true,
      stripped_keys: ['dialer-proxy'],
      raw_yaml: 'name: HK-Sub-01\ntype: vless\nserver: hk.example.com\nport: 443',
    })

    nodeName.value = 'HK-Sub-01'
    open.value = true
    await vi.waitFor(() => {
      expect(document.querySelector('[data-testid="node-share-qr-svg"]')).not.toBeNull()
    })

    expect(find('[data-testid="node-detail-basic"]').textContent).toContain('hk.example.com:443')
    expect(find('[data-testid="node-detail-basic"]').textContent).toContain('Relay-01')
    // The row shows only the protocol, so every other tag is listed here.
    expect(find('[data-testid="node-detail-basic"]').textContent).toContain('标签UDP · WS')
    expect(find('[data-testid="node-detail-insecure"]').textContent).toContain('安全风险')
    expect(find('[data-testid="node-detail-stripped"]').textContent).toContain('dialer-proxy')
    expect(find<HTMLDetailsElement>('[data-testid="node-detail-fields"]').open).toBe(false)
    expect(find('[data-testid="node-detail-fields"] summary').textContent).toContain('完整参数')
    expect(find('[data-testid="node-share-toggle-secrets"]').getAttribute('aria-label')).toBe('显示敏感字段')

    // Sensitive fields and URI userinfo are masked by default
    expect(find('[data-testid="node-field-uuid"]').textContent?.trim()).toBe('••••••••')
    expect(find('[data-testid="node-share-uri"]').textContent).not.toContain('11111111-2222-3333-4444-555555555555')
    expect(find('[data-testid="node-share-uri"]').textContent).toContain('••••••@hk.example.com:443')

    // Copy URI still copies the real share URI
    find<HTMLButtonElement>('[data-testid="node-share-copy-uri"]').click()
    await flushPromises()
    expect(writeText).toHaveBeenCalledWith(
      'vless://11111111-2222-3333-4444-555555555555@hk.example.com:443?security=tls#HK-Sub-01',
    )

    // Toggle reveals secrets and hides them again
    find<HTMLButtonElement>('[data-testid="node-share-toggle-secrets"]').click()
    await flushPromises()
    expect(find('[data-testid="node-field-uuid"]').textContent?.trim()).toBe('11111111-2222-3333-4444-555555555555')
    expect(find('[data-testid="node-share-uri"]').textContent).toContain('11111111-2222-3333-4444-555555555555')
    find<HTMLButtonElement>('[data-testid="node-share-toggle-secrets"]').click()
    await flushPromises()
    expect(find('[data-testid="node-field-uuid"]').textContent?.trim()).toBe('••••••••')

    // Unsupported URI protocol falls back gracefully with reason and no QR
    vi.spyOn(backend, 'nodeDetail').mockResolvedValueOnce({
      name: 'WG-Runtime',
      protocol: 'wireguard',
      source: 'runtime_only',
      provider: null,
      server: null,
      port: null,
      transport: null,
      tls: null,
      sni: null,
      udp: true,
      dialer_proxy: null,
      tags: ['UDP'],
      insecure: [],
      fields: [{ key: 'type', value: 'wireguard', sensitive: false }],
      share_uri: null,
      share_unsupported_reason: 'WireGuard 协议暂不支持标准 URI 分享',
      has_sensitive_fields: false,
      stripped_keys: [],
      raw_yaml: null,
    })

    nodeName.value = 'WG-Runtime'
    await vi.waitFor(() => {
      expect(document.querySelector('[data-testid="node-share-fallback"]')).not.toBeNull()
    })
    expect(find('[data-testid="node-share-fallback"]').textContent).toContain('该协议不支持标准 URI 分享')
    expect(document.querySelector('[data-testid="node-share-qr"]')).toBeNull()
    expect(document.querySelector('[data-testid="node-share-copy-yaml"]')).toBeNull()
  })
})
