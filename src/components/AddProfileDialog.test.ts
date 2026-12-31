import { flushPromises, mount } from '@vue/test-utils'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { createDemoBackend } from '../lib/demo'
import { createStore, STORE } from '../lib/store'
import AddProfileDialog from './AddProfileDialog.vue'

const cleanups: (() => void)[] = []

afterEach(() => {
  cleanups.splice(0).forEach((cleanup) => cleanup())
  document.body.innerHTML = ''
  localStorage.clear()
  vi.restoreAllMocks()
  vi.useRealTimers()
})

async function settle(ms = 400) {
  await vi.advanceTimersByTimeAsync(ms)
  await flushPromises()
}

async function mountDialog(options?: { profiles?: boolean }) {
  vi.useFakeTimers()
  const backend = createDemoBackend({ profiles: options?.profiles })
  const store = createStore(backend)
  const wrapper = mount(AddProfileDialog, { attachTo: document.body, global: { provide: { [STORE]: store } } })
  cleanups.push(() => {
    wrapper.unmount()
    store.stop()
  })
  store.start()
  await settle(200)
  store.adding.value = true
  await flushPromises()
  return { wrapper, store, backend }
}

function q<T extends HTMLElement = HTMLElement>(selector: string): T | null {
  return document.body.querySelector<T>(selector)
}

async function chooseKind(kind: 'url' | 'file' | 'qr' | 'composite' | 'node') {
  q(`[data-testid="add-profile-kind"] [data-value="${kind}"]`)!.click()
  await flushPromises()
}

async function typeLink(value: string) {
  const input = q<HTMLInputElement>('[data-testid="add-url-input"]')!
  input.value = value
  input.dispatchEvent(new Event('input', { bubbles: true }))
  await flushPromises()
}

describe('AddProfileDialog: one entry for links, files and QR codes (R5, R8)', () => {

  it('recognises subscription, install and node links in the same field', async () => {
    await mountDialog()
    await typeLink('https://sub.example.org/feed')
    expect(q('[data-testid="add-url-kind"]')!.dataset.linkKind).toBe('subscription')
    expect(q('[data-testid="add-submit"]')!.textContent).toContain('添加订阅')

    await typeLink('clash://install-config?url=https%3A%2F%2Fa.example.com%2Fs')
    expect(q('[data-testid="add-url-kind"]')!.dataset.linkKind).toBe('install')
    expect(q('[data-testid="add-submit"]')!.textContent).toContain('导入订阅')

    await typeLink('vless://11111111-1111-1111-1111-111111111111@n.example.com:443?security=tls#N')
    expect(q('[data-testid="add-node-detected"]')).not.toBeNull()
    expect(q('[data-testid="add-url-kind"]')).toBeNull()
    expect(q('[data-testid="add-to-custom-nodes"]')).not.toBeNull()
    expect(q('[data-testid="add-enable-custom-nodes"]')).toBeNull()
  })

  it('adds a subscription, closes and enables it when nothing is active', async () => {
    const { store, backend } = await mountDialog({ profiles: false })
    const enable = vi.spyOn(backend, 'enable')
    await typeLink('https://first.example.com/sub.yaml')
    q<HTMLFormElement>('[data-testid="add-url"]')!.dispatchEvent(new Event('submit', { bubbles: true, cancelable: true }))
    await settle(1000)
    expect(store.snapshot.value.profiles.some((item) => item.source === 'https://first.example.com/sub.yaml')).toBe(true)
    expect(store.adding.value).toBe(false)
    expect(enable).toHaveBeenCalledTimes(1)
  })

  it('shows a rejected link as an inline error inside the link form', async () => {
    const { store } = await mountDialog()
    const existing = store.snapshot.value.profiles.find((item) => item.kind === 'subscription')!
    await typeLink(existing.source)
    q<HTMLFormElement>('[data-testid="add-url"]')!.dispatchEvent(new Event('submit', { bubbles: true, cancelable: true }))
    await settle(400)
    const error = q('[data-testid="add-url"] .field-error')!
    expect(error.getAttribute('role')).toBe('alert')
    expect(error.textContent).toContain('该订阅已存在')
    expect(q<HTMLInputElement>('[data-testid="add-url-input"]')!.getAttribute('aria-invalid')).toBe('true')
    expect(store.adding.value).toBe(true)
  })
})

describe('AddProfileDialog clipboard prompt and composite profile tab (R3, R8)', () => {

  it('creates a composite profile with member selection, keyword filters, dedup and auto-resync', async () => {
    const { store, backend } = await mountDialog()
    const saveSpy = vi.spyOn(backend, 'compositeProfileSave')

    await chooseKind('composite')
    expect(q('[data-testid="add-composite"]')).not.toBeNull()

    // Validation catches empty name
    q<HTMLFormElement>('[data-testid="add-composite"]')!.dispatchEvent(new Event('submit', { bubbles: true, cancelable: true }))
    await flushPromises()
    expect(q('[data-testid="composite-error"]')).not.toBeNull()
    expect(saveSpy).not.toHaveBeenCalled()

    // Fill name, select two member profiles, add include/exclude keywords
    const nameInput = q<HTMLInputElement>('[data-testid="composite-name-input"]')!
    nameInput.value = '亚洲组合'
    nameInput.dispatchEvent(new Event('input', { bubbles: true }))

    const member1 = q<HTMLInputElement>('[data-testid="composite-member-p1"]')!
    const member2 = q<HTMLInputElement>('[data-testid="composite-member-p2"]')!
    member1.click()
    member2.click()

    const inc = q<HTMLInputElement>('[data-testid="composite-include-keywords"]')!
    inc.value = '香港, 日本'
    inc.dispatchEvent(new Event('input', { bubbles: true }))

    const exc = q<HTMLInputElement>('[data-testid="composite-exclude-keywords"]')!
    exc.value = '德国'
    exc.dispatchEvent(new Event('input', { bubbles: true }))
    await flushPromises()

    q<HTMLFormElement>('[data-testid="add-composite"]')!.dispatchEvent(new Event('submit', { bubbles: true, cancelable: true }))
    await settle(400)

    expect(saveSpy).toHaveBeenCalledWith({
      name: '亚洲组合',
      config: {
        member_ids: ['p1', 'p2'],
        include_custom_nodes: false,
        include_keywords: ['香港', '日本'],
        exclude_keywords: ['德国'],
        dedup: 'prefix_source',
        auto_resync: true,
      },
    })
    const created = store.snapshot.value.profiles.find((p) => p.name === '亚洲组合')
    expect(created?.kind).toBe('composite')
    expect(created?.composite?.member_ids).toEqual(['p1', 'p2'])
    expect(store.adding.value).toBe(false)
  })
})
