import { flushPromises, mount } from '@vue/test-utils'
import { computed, ref } from 'vue'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { createDemoBackend } from '../../lib/demo'
import { createStore, STORE } from '../../lib/store'
import { WEB_SESSION } from '../../lib/webSession'
import TailscalePane from './TailscalePane.vue'

const cleanups: Array<() => void> = []
afterEach(() => {
  cleanups.splice(0).forEach((stop) => stop())
  document.body.innerHTML = ''
  vi.restoreAllMocks()
  localStorage.clear()
})

async function setup(os = 'macos', server = false, mode: 'outbound' | 'client' = 'outbound') {
  const backend = createDemoBackend({ os, platform: os === 'android' ? 'android' : 'desktop' })
  const store = createStore(backend)
  await store.start()
  const save = vi.spyOn(backend, 'saveSettings')
  const wrapper = mount(TailscalePane, {
    attachTo: document.body,
    global: {
      provide: {
        [STORE]: store,
        [WEB_SESSION]: { isServerMode: computed(() => server), loggingOut: ref(false) },
      },
      stubs: { teleport: true },
    },
  })
  cleanups.push(() => {
    wrapper.unmount()
    store.stop()
  })
  if (mode === 'client') {
    await wrapper.get('[data-testid="tailscale-mode-switch"] [data-value="client"]').trigger('click')
    await flushPromises()
  }
  return { backend, store, save, wrapper }
}

describe('TailscalePane workspace (R1, R3, R4)', () => {

  it('copies a key-free template on mobile and adds a keyless Rust node once without changing overlay or starting login', async () => {
    const { store, wrapper } = await setup('ios', false, 'outbound')
    const copy = vi.spyOn(store, 'copyText')
    await wrapper.get('[data-testid="tailscale-copy-template"]').trigger('click')
    const yaml = copy.mock.calls[0]![0]
    expect(yaml).toContain('auth-key: ""')
    expect(yaml).toContain('type: tailscale')

    await store.setEngine('rust')
    await flushPromises()
    const login = vi.spyOn(store, 'tailscaleLogin')
    const overlay = store.customNodes.value.overlay_enabled
    const button = wrapper.get('[data-testid="tailscale-add"]')
    await button.trigger('click')
    await button.trigger('click')
    await vi.waitFor(() =>
      expect(store.customNodes.value.nodes.filter((node) => node.protocol === 'tailscale')).toHaveLength(1),
    )
    expect(wrapper.find('[data-testid="tailscale-add"]').exists()).toBe(false)
    expect(store.customNodes.value.overlay_enabled).toBe(overlay)
    expect(login).not.toHaveBeenCalled()
  })

  it('keeps the renamed node selected after editing when multiple Tailscale nodes exist', async () => {
    const { wrapper, store } = await setup('macos', false, 'outbound')
    await store.importCustomNodes('name: Office\ntype: tailscale\nhostname: office\nudp: true')
    await store.importCustomNodes('name: Lab\ntype: tailscale\nhostname: lab\nauth-key: tskey-lab\nudp: true')
    await flushPromises()

    // Select the second node ("Lab") and rename it via the in-place editor.
    await wrapper.get('[data-testid="tailscale-node-select"]').trigger('click')
    await flushPromises()
    const labOption = document.body.querySelector<HTMLElement>('[data-option-value="Lab"]')
    expect(labOption).not.toBeNull()
    labOption!.click()
    await flushPromises()
    expect(wrapper.get('[data-testid="tailscale-selected-node"]').text()).toContain('Lab')
    expect(wrapper.get('[data-testid="tailscale-overview"] .srow-desc').text()).toContain('lab')

    await wrapper.get('[data-testid="tailscale-edit-node"]').trigger('click')
    await flushPromises()
    await wrapper.get('[data-testid="custom-node-name"]').setValue('Lab-Renamed')
    await wrapper.get('[data-testid="custom-node-save"]').trigger('click')
    await vi.waitFor(() =>
      expect(store.customNodes.value.nodes.some((n) => n.name === 'Lab-Renamed')).toBe(true),
    )
    await flushPromises()
    expect(wrapper.get('[data-testid="tailscale-overview"]').text()).toContain('Lab-Renamed')
  })

  async function setupRustOnline(server = false, withAuthKey = true) {
    const ctx = await setup('macos', server, 'outbound')
    await ctx.store.setEngine('rust')
    const yaml = withAuthKey
      ? 'name: Office\ntype: tailscale\nhostname: billow-dev\nauth-key: tskey-auth-demo\nudp: true\naccept-routes: true'
      : 'name: Office\ntype: tailscale\nhostname: billow-dev\nudp: true'
    await ctx.store.importCustomNodes(yaml)
    await ctx.store.setCustomNodesOverlay(true)
    await ctx.store.connect()
    await flushPromises()
    return ctx
  }

  it('requires a user gesture for each native login step, validates HTTPS origin, and clears state on profile changes', async () => {
    const { wrapper, store } = await setupRustOnline(false, false)
    const request = vi.spyOn(store, 'tailscaleLogin')
    const origin = 'https://login.tailscale.com'
    expect(request).not.toHaveBeenCalled()

    await wrapper.get('[data-testid="tailscale-hero-primary"]').trigger('click')
    await flushPromises()
    expect(request).toHaveBeenCalledWith('Office', false, undefined)
    expect(wrapper.get('[data-testid="tailscale-login-origin"]').text()).toBe(origin)

    await wrapper.get('[data-testid="tailscale-open"]').trigger('click')
    await flushPromises()
    expect(request).toHaveBeenLastCalledWith('Office', false, origin)

    expect(wrapper.findAll('button').filter((button) => button.text() === '确认授权')).toHaveLength(1)
    await wrapper.get('[data-testid="tailscale-hero-primary"]').trigger('click')
    await vi.waitFor(() => expect(wrapper.get('[data-testid="tailscale-overview-badge"]').text()).toBe('已在线'))

    store.snapshot.value = { ...store.snapshot.value, active_id: 'another-profile' }
    await flushPromises()
    expect(wrapper.find('[data-testid="tailscale-login-origin"]').exists()).toBe(false)
  })

  it('opens confirmed HTTPS auth_url only on click in router mode and rejects javascript: URLs without leaking tokens', async () => {
    const { wrapper, store } = await setupRustOnline(true, false)
    const request = vi.spyOn(store, 'tailscaleLogin')
    const open = vi.spyOn(window, 'open').mockReturnValue(null)
    const origin = 'https://control.example.org'
    const link = `${origin}/register/private`
    request
      .mockResolvedValueOnce({ status: 'pending', origin, auth_url: 'javascript:alert(1)' })
      .mockResolvedValueOnce({ status: 'pending', origin, auth_url: link })

    await wrapper.get('[data-testid="tailscale-hero-primary"]').trigger('click')
    await flushPromises()
    expect(wrapper.find('[data-testid="tailscale-open"]').exists()).toBe(false)

    await wrapper.get('[data-testid="tailscale-hero-primary"]').trigger('click')
    await flushPromises()
    expect(wrapper.html()).not.toContain('/register/private')
    expect(open).not.toHaveBeenCalled()

    await wrapper.get('[data-testid="tailscale-open"]').trigger('click')
    expect(open).toHaveBeenCalledWith(link, '_blank', 'noopener,noreferrer')
  })
})
