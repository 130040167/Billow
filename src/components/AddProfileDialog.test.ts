import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'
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
  it('offers link, file, scan, composite and node sections in one scrollable segmented control, starting on the link form', async () => {
    await mountDialog()
    expect(q('[role="dialog"]')?.dataset.detent).toBe('auto')
    const kindControl = q('[data-testid="add-profile-kind"]')!
    expect(kindControl.classList.contains('block')).toBe(true)
    expect(kindControl.classList.contains('scrollable')).toBe(true)
    const segments = [...document.body.querySelectorAll<HTMLElement>('[data-testid="add-profile-kind"] [role="radio"]')]
    expect(segments.map((item) => item.dataset.value)).toEqual(['url', 'file', 'qr', 'composite', 'node'])
    expect(kindControl.querySelector('svg')).toBeNull()
    expect(segments[0]!.getAttribute('aria-checked')).toBe('true')
    expect(q('[data-testid="add-url"]')).not.toBeNull()
    expect(q('[data-testid="add-url-kind"]')!.dataset.linkKind).toBe('empty')

    await chooseKind('file')
    expect(q('[data-testid="add-url"]')).toBeNull()
    expect(q('[data-testid="add-file-input"]')).not.toBeNull()

    await chooseKind('qr')
    expect(q('[data-testid="add-qr-image"]')).not.toBeNull()
    expect(q('[data-testid="add-qr-clipboard"]')).not.toBeNull()
    // Browsers without a native scanner do not offer the camera.
    expect(q('[data-testid="add-qr-camera"]')).toBeNull()

    await chooseKind('composite')
    expect(q('[data-testid="add-composite"]')).not.toBeNull()
    expect(q('[data-testid="composite-name-input"]')).not.toBeNull()

    await chooseKind('node')
    expect(q('[data-testid="add-custom-node-manual"]')).not.toBeNull()
    expect(q('[data-testid="add-custom-node-entry"]')).not.toBeNull()
  })

  it('folds optional fields, opens them again while they hold a value and shows one primary button at most', async () => {
    const { store } = await mountDialog()
    const primaries = () => [...document.body.querySelectorAll<HTMLElement>('.modal .btn.primary')].map((el) => el.dataset.testid)
    const fold = (id: string) => q<HTMLDetailsElement>(`[data-testid="${id}"]`)!
    expect(fold('add-sub-more').open).toBe(false)
    expect(primaries()).toEqual(['add-submit'])
    await chooseKind('composite')
    expect(fold('composite-more').open).toBe(false)
    expect(primaries()).toEqual(['composite-submit'])
    await chooseKind('qr')
    expect(primaries()).toEqual([])
    await chooseKind('node')
    expect(primaries()).toEqual([])
    await chooseKind('file')
    expect(fold('add-blank-fold').open).toBe(false)
    expect(primaries()).toEqual([])
    fold('add-blank-fold').open = true
    fold('add-blank-fold').dispatchEvent(new Event('toggle'))
    await flushPromises()
    expect(primaries()).toEqual(['blank-profile-submit'])

    await chooseKind('url')
    const alias = q<HTMLInputElement>('[data-testid="add-sub-alias"]')!
    alias.value = '备用'
    alias.dispatchEvent(new Event('input', { bubbles: true }))
    store.adding.value = false
    await flushPromises()
    store.adding.value = true
    await flushPromises()
    expect(fold('add-sub-more').open).toBe(true)
  })

  it('opens the node form and the node import on the profiles page', async () => {
    const { store } = await mountDialog()
    for (const [entry, opened] of [['manual', 'custom-node-save'], ['entry', 'custom-node-import-input']]) {
      store.adding.value = true
      await flushPromises()
      await chooseKind('node')
      q(`[data-testid="add-custom-node-${entry}"]`)!.click()
      await flushPromises()
      expect(store.adding.value).toBe(false)
      expect(store.page.value).toBe('profiles')
      expect(q(`[data-testid="${opened}"]`)).not.toBeNull()
      q('.modal-head .icon-btn')!.click()
      await flushPromises()
      expect(q('[role="dialog"]')).toBeNull()
    }

    // Reopening after the feature was turned off falls back to the link form.
    const disabled = store.setCustomNodesFeatureEnabled(false)
    await settle(400)
    await disabled
    store.adding.value = true
    await flushPromises()
    expect(q('[data-testid="add-profile-kind"] [data-value="node"]')).toBeNull()
    expect(q('[data-testid="add-url"]')).not.toBeNull()
  })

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

  it('auto-enables custom nodes and hands off pasted node share links without redirecting to Settings (R8)', async () => {
    const { store } = await mountDialog()
    const disableTask = store.setCustomNodesFeatureEnabled(false)
    await settle(400)
    await disableTask
    expect(store.customNodesVisible.value).toBe(false)

    const nodeLink = 'vless://11111111-1111-1111-1111-111111111111@n.example.com:443?security=tls#AutoEnable'
    await typeLink(nodeLink)
    expect(q('[data-testid="add-to-custom-nodes"]')?.textContent).toContain('启用并导入自建节点')

    q<HTMLFormElement>('[data-testid="add-url"]')!.dispatchEvent(new Event('submit', { bubbles: true, cancelable: true }))
    await settle(400)

    expect(store.customNodesFeatureEnabled.value).toBe(true)
    expect(store.customNodeImportRequest.value).toBe(nodeLink)
    expect(store.adding.value).toBe(false)
    expect(store.page.value).toBe('profiles')
  })

  it('supports optional alias and auto-update interval when adding a subscription (R4)', async () => {
    const { store, backend } = await mountDialog()
    const renameSpy = vi.spyOn(backend, 'rename')
    const intervalSpy = vi.spyOn(backend, 'setInterval')

    await typeLink('https://alias.example.com/sub.yaml')
    const aliasInput = q<HTMLInputElement>('[data-testid="add-sub-alias"]')!
    aliasInput.value = '高速专线'
    aliasInput.dispatchEvent(new Event('input', { bubbles: true }))
    q<HTMLButtonElement>('[data-testid="add-sub-interval"]')!.click()
    await flushPromises()
    q<HTMLElement>('[role="option"][data-option-value="24"]')!.click()
    await flushPromises()

    q<HTMLFormElement>('[data-testid="add-url"]')!.dispatchEvent(new Event('submit', { bubbles: true, cancelable: true }))
    await settle(1000)

    const created = store.snapshot.value.profiles.find((p) => p.source === 'https://alias.example.com/sub.yaml')
    expect(created).toBeTruthy()
    expect(renameSpy).toHaveBeenCalledWith(created!.id, '高速专线')
    expect(intervalSpy).toHaveBeenCalledWith(created!.id, 24)
    expect(created?.name).toBe('高速专线')
    expect(created?.interval_hours).toBe(24)
    expect(store.adding.value).toBe(false)
  })

  it('creates a blank or standard template local profile directly from the file tab (R4)', async () => {
    const { store, backend } = await mountDialog()
    const addLocal = vi.spyOn(backend, 'addLocal')
    await chooseKind('file')

    // Empty name validation
    q<HTMLFormElement>('[data-testid="add-blank-profile"]')!.dispatchEvent(new Event('submit', { bubbles: true, cancelable: true }))
    await flushPromises()
    expect(q('[data-testid="blank-profile-error"]')?.textContent).toContain('请填写配置名称')
    expect(addLocal).not.toHaveBeenCalled()

    const nameInput = q<HTMLInputElement>('[data-testid="blank-profile-name"]')!
    nameInput.value = '我的规则模板'
    nameInput.dispatchEvent(new Event('input', { bubbles: true }))
    q<HTMLElement>('[data-testid="blank-profile-template"] [data-value="standard"]')!.click()
    await flushPromises()

    q<HTMLFormElement>('[data-testid="add-blank-profile"]')!.dispatchEvent(new Event('submit', { bubbles: true, cancelable: true }))
    await settle(600)

    expect(addLocal).toHaveBeenCalledTimes(1)
    expect(addLocal.mock.calls[0]![0]).toBe('我的规则模板')
    expect(addLocal.mock.calls[0]![1]).toContain('GEOIP,CN,DIRECT,no-resolve')
    expect(store.adding.value).toBe(false)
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

  it('imports a chosen YAML file from the file section', async () => {
    const { store, backend } = await mountDialog()
    const addLocal = vi.spyOn(backend, 'addLocal')
    await chooseKind('file')
    const input = q<HTMLInputElement>('[data-testid="add-file-input"]')!
    const file = new File(['proxies: []\n'], 'lab.yaml', { type: 'text/yaml' })
    Object.defineProperty(input, 'files', { value: [file], configurable: true })
    input.dispatchEvent(new Event('change', { bubbles: true }))
    await settle(600)
    expect(addLocal).toHaveBeenCalledWith('lab', 'proxies: []\n')
    expect(store.adding.value).toBe(false)
  })

  it('reports a clipboard without an image in the scan section', async () => {
    await mountDialog()
    vi.spyOn(navigator.clipboard, 'read').mockResolvedValue([])
    await chooseKind('qr')
    q('[data-testid="add-qr-clipboard"]')!.click()
    await settle(80)
    expect(q('[data-testid="add-qr-error"]')!.textContent).toContain('剪贴板中没有图片')
    // Leaving the section clears the stale error.
    await chooseKind('url')
    expect(q('[data-testid="add-qr-error"]')).toBeNull()
  })

  it('keeps flat borderless inset sections inside the modal, scrollable segment width reset, and reduced-motion opt-out (R1)', () => {
    const source = readFileSync(resolve(process.cwd(), 'src/components/AddProfileDialog.vue'), 'utf8')
    // No nested card inside Modal: fields and rows sit on the dialog itself.
    expect(source).not.toMatch(/\badd-(card|node-notice)\b/)
    expect(source).toMatch(/\.add-list-row\s*\{(?![^}]*(?:background:|border:|box-shadow:))/)
    expect(source).toMatch(/\.add-profile\s+:deep\(\.segmented\.scrollable\.block\s+\.segment\)\s*\{[^}]*width:\s*auto/)
    expect(source).toMatch(/@media \(prefers-reduced-motion: reduce\)/)
  })
})

describe('AddProfileDialog clipboard prompt and composite profile tab (R3, R8)', () => {
  it('waits for an explicit paste when the WebView has no Permissions API', async () => {
    vi.spyOn(navigator, 'permissions', 'get').mockReturnValue(undefined as unknown as Permissions)
    const readText = vi.spyOn(navigator.clipboard, 'readText').mockResolvedValue('https://example.org/feed')
    await mountDialog()
    expect(readText).not.toHaveBeenCalled()
    expect(q('[data-testid="add-clipboard-banner"]')).toBeNull()

    q('[data-testid="paste-url"]')!.click()
    await flushPromises()
    expect(readText).toHaveBeenCalledTimes(1)
    expect(q<HTMLInputElement>('[data-testid="add-url-input"]')!.value).toBe('https://example.org/feed')
  })

  it('uses native readSystemClipboard in WKWebView/Tauri without Permissions API and re-checks on window focus (R4)', async () => {
    const win = window as unknown as Record<string, unknown>
    win.__TAURI_INTERNALS__ = {}
    cleanups.push(() => {
      delete win.__TAURI_INTERNALS__
    })
    vi.spyOn(navigator, 'permissions', 'get').mockReturnValue(undefined as unknown as Permissions)

    vi.useFakeTimers()
    const backend = createDemoBackend()
    const nativeRead = vi.spyOn(backend, 'readSystemClipboard').mockResolvedValue('')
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
    expect(nativeRead).toHaveBeenCalledTimes(1)
    expect(q('[data-testid="add-clipboard-banner"]')).toBeNull()

    // Window focus re-reads native clipboard and surfaces the newly copied subscription.
    nativeRead.mockResolvedValue('https://wkwebview.example.com/sub?token=secret123')
    window.dispatchEvent(new Event('focus'))
    await flushPromises()
    expect(nativeRead).toHaveBeenCalledTimes(2)
    expect(q('[data-testid="add-clipboard-banner"]')).not.toBeNull()
    expect(q('[data-testid="add-clipboard-preview"]')?.textContent).toContain('wkwebview.example.com')
    expect(q('[data-testid="add-clipboard-preview"]')?.textContent).not.toContain('secret123')
  })

  it('does not fall back to Web Clipboard API when native Tauri clipboard is empty on explicit paste, and falls back only on native error (R4)', async () => {
    const win = window as unknown as Record<string, unknown>
    win.__TAURI_INTERNALS__ = {}
    cleanups.push(() => {
      delete win.__TAURI_INTERNALS__
    })
    const webRead = vi.spyOn(navigator.clipboard, 'readText').mockRejectedValue(new DOMException('NotAllowed', 'NotAllowedError'))

    vi.useFakeTimers()
    const backend = createDemoBackend()
    const nativeRead = vi.spyOn(backend, 'readSystemClipboard').mockResolvedValue('')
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

    // Explicit paste with empty native clipboard reports "剪贴板为空" without invoking navigator.clipboard.readText()
    q('[data-testid="paste-url"]')!.click()
    await flushPromises()
    expect(webRead).not.toHaveBeenCalled()
    expect(store.toasts.value.some((t) => t.text === '剪贴板为空')).toBe(true)
    expect(store.toasts.value.some((t) => t.text.includes('无法读取剪贴板'))).toBe(false)

    // When native clipboard is unsupported (throws, e.g. mobile), explicit paste still falls back to Web Clipboard API
    nativeRead.mockRejectedValueOnce(new Error('unsupported on mobile'))
    webRead.mockResolvedValueOnce('https://mobile-fallback.example.com/sub')
    q('[data-testid="paste-url"]')!.click()
    await flushPromises()
    expect(webRead).toHaveBeenCalledTimes(1)
    expect(q<HTMLInputElement>('[data-testid="add-url-input"]')!.value).toBe('https://mobile-fallback.example.com/sub')
  })

  it('checks clipboard once with prior permission, redacts the preview and supports import and session dismiss', async () => {
    vi.useFakeTimers()
    vi.spyOn(navigator.permissions, 'query').mockResolvedValue({ state: 'granted' } as PermissionStatus)
    const readText = vi.spyOn(navigator.clipboard, 'readText').mockResolvedValue('https://clip.example.com/sub?token=topsecret999')

    const backend = createDemoBackend()
    const store = createStore(backend)
    const wrapper = mount(AddProfileDialog, { attachTo: document.body, global: { provide: { [STORE]: store } } })
    cleanups.push(() => {
      wrapper.unmount()
      store.stop()
    })
    store.start()
    await settle(200)

    // Dialog closed -> zero clipboard reads
    expect(readText).not.toHaveBeenCalled()

    store.adding.value = true
    await flushPromises()
    expect(readText).toHaveBeenCalledTimes(1)

    const banner = q('[data-testid="add-clipboard-banner"]')
    expect(banner).not.toBeNull()
    const preview = q('[data-testid="add-clipboard-preview"]')!.textContent ?? ''
    expect(preview).toContain('clip.example.com')
    expect(preview).not.toContain('topsecret999')

    // Zero polling over time
    await settle(30_000)
    expect(readText).toHaveBeenCalledTimes(1)

    // Dismissing suppresses the same URL when reopened in the same session
    q('[data-testid="add-clipboard-dismiss"]')!.click()
    await flushPromises()
    expect(q('[data-testid="add-clipboard-banner"]')).toBeNull()

    store.adding.value = false
    await flushPromises()
    store.adding.value = true
    await flushPromises()
    expect(readText).toHaveBeenCalledTimes(2)
    expect(q('[data-testid="add-clipboard-banner"]')).toBeNull()

    // New URL in clipboard triggers banner again and supports one-click import
    readText.mockResolvedValue('https://fresh.example.org/feed?key=mysecretkey')
    store.adding.value = false
    await flushPromises()
    store.adding.value = true
    await flushPromises()
    expect(q('[data-testid="add-clipboard-banner"]')).not.toBeNull()
    expect(q('[data-testid="add-clipboard-preview"]')!.textContent).not.toContain('mysecretkey')

    q('[data-testid="add-clipboard-import"]')!.click()
    await settle(600)
    expect(store.snapshot.value.profiles.some((p) => p.source === 'https://fresh.example.org/feed?key=mysecretkey')).toBe(true)
    expect(store.adding.value).toBe(false)

    // Permission denial silently skips with zero banner and zero error toast
    const toastsBefore = store.toasts.value.length
    readText.mockRejectedValue(new DOMException('Permission denied', 'NotAllowedError'))
    store.adding.value = true
    await flushPromises()
    expect(q('[data-testid="add-clipboard-banner"]')).toBeNull()
    expect(store.toasts.value.length).toBe(toastsBefore)
  })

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

  it('prunes stale deleted profile IDs from compositeMemberIds on reopen and before validating/submitting', async () => {
    const { store, backend } = await mountDialog()
    const saveSpy = vi.spyOn(backend, 'compositeProfileSave')

    await chooseKind('composite')
    q<HTMLInputElement>('[data-testid="composite-member-p1"]')!.click()
    await flushPromises()

    // Close without submitting, then delete p1 before reopening
    store.adding.value = false
    await flushPromises()
    const removeP1 = store.remove('p1')
    await settle(600)
    await removeP1
    expect(store.snapshot.value.profiles.some((p) => p.id === 'p1')).toBe(false)

    // Reopen: stale p1 is pruned, so submitting with no remaining selected member fails client validation
    store.adding.value = true
    await flushPromises()
    expect(q('[data-testid="composite-member-p1"]')).toBeNull()

    const nameInput = q<HTMLInputElement>('[data-testid="composite-name-input"]')!
    nameInput.value = '清理后组合'
    nameInput.dispatchEvent(new Event('input', { bubbles: true }))
    await flushPromises()

    q<HTMLFormElement>('[data-testid="add-composite"]')!.dispatchEvent(new Event('submit', { bubbles: true, cancelable: true }))
    await flushPromises()
    expect(q('[data-testid="composite-error"]')).not.toBeNull()
    expect(saveSpy).not.toHaveBeenCalled()

    // Even if a member is deleted while the dialog stays open, submitComposite prunes it before submitting
    const addExtra = store.addLocal('extra-member', 'proxies: []\n')
    await settle(600)
    await addExtra
    const remaining = store.snapshot.value.profiles.filter((p) => p.kind !== 'composite')
    expect(remaining.length).toBeGreaterThanOrEqual(2)
    const [firstRemaining, secondRemaining] = remaining
    q<HTMLInputElement>(`[data-testid="composite-member-${firstRemaining!.id}"]`)!.click()
    q<HTMLInputElement>(`[data-testid="composite-member-${secondRemaining!.id}"]`)!.click()
    await flushPromises()

    const removeFirst = store.remove(firstRemaining!.id)
    await settle(600)
    await removeFirst

    q<HTMLFormElement>('[data-testid="add-composite"]')!.dispatchEvent(new Event('submit', { bubbles: true, cancelable: true }))
    await settle(400)

    expect(saveSpy).toHaveBeenCalledTimes(1)
    expect(saveSpy).toHaveBeenCalledWith(
      expect.objectContaining({
        name: '清理后组合',
        config: expect.objectContaining({
          member_ids: [secondRemaining!.id],
        }),
      }),
    )
    const created = store.snapshot.value.profiles.find((p) => p.name === '清理后组合')
    expect(created?.composite?.member_ids).toEqual([secondRemaining!.id])
    expect(created?.composite?.missing_members ?? []).toEqual([])
  })
})
