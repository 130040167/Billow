import { flushPromises, mount, type VueWrapper } from '@vue/test-utils'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { createDemoBackend } from '../lib/demo'
import { geoKeys, geoUrlError, type GeoUpdate } from '../lib/geo'
import { createStore, STORE, type Store } from '../lib/store'
import { defaultGeoUrls } from '../lib/types'
import LogsView from './LogsView.vue'
import ProfilesView from './ProfilesView.vue'
import RulesView from './RulesView.vue'

const cleanups: (() => void)[] = []
afterEach(() => {
  cleanups.splice(0).forEach((cleanup) => cleanup())
  document.body.replaceChildren()
  localStorage.clear()
  vi.restoreAllMocks()
  vi.useRealTimers()
})

async function settle(ms = 0) {
  await vi.advanceTimersByTimeAsync(ms)
  await flushPromises()
}

/** Rule sets with GEO are a tab of 规则, proxy sets a tab of 配置. */
async function mountSets(store: Store, scope: 'rule' | 'proxy', compact = false) {
  if (scope === 'rule') store.setTab('rules', 'sets')
  else store.setTab('profiles', 'providers')
  const wrapper = mount(scope === 'rule' ? RulesView : ProfilesView, {
    props: { compact },
    attachTo: document.body,
    global: { provide: { [STORE]: store } },
  })
  cleanups.push(() => {
    wrapper.unmount()
    store.stop()
  })
  await vi.dynamicImportSettled()
  await flushPromises()
  return wrapper
}

async function setup() {
  vi.useFakeTimers()
  const backend = createDemoBackend()
  const store = createStore(backend)
  await mountSets(store, 'rule')
  store.start()
  await settle(300)
  return { backend, store }
}

const button = (id: string) => document.querySelector<HTMLButtonElement>(`[data-testid="${id}"]`)!
const field = (key: string) => document.querySelector<HTMLTextAreaElement>(`#geo-url-${key}`)!
const close = () => document.querySelector<HTMLButtonElement>('.modal-head .icon-btn')!.click()

async function edit(key: string, url: string) {
  const input = field(key)
  input.focus()
  input.value = url
  input.dispatchEvent(new Event('input'))
  input.blur()
  await settle()
}

async function openEditor() {
  button('open-geo-settings').querySelector('button')!.click()
  await settle()
  const toggle = document.querySelector<HTMLButtonElement>('.geo-disclosure')!
  if (toggle.getAttribute('aria-expanded') === 'false') toggle.click()
  await settle()
}

describe('GEO download URLs', () => {
  it('validates without truncating, blocks downloads and confirms leaving a draft', async () => {
    const { backend } = await setup()
    const save = vi.spyOn(backend, 'saveSettings')
    const update = vi.spyOn(backend, 'upgradeGeo')
    await openEditor()
    expect(document.querySelectorAll('.geo-disclosure svg')).toHaveLength(1)
    expect(document.querySelectorAll('.geo-url-row label')).toHaveLength(4)
    for (const url of ['file:///tmp/foo', 'https://', 'https:///path', 'http://a b', 'http://a\nb']) {
      expect(geoUrlError(url)).toBeTruthy()
    }
    expect(geoUrlError('HTTP://nas:8080/country.mmdb')).toBe('')
    expect(geoUrlError('http://[fd00::2]/geoip.dat')).toBe('')
    const max = 'https://example.org/'.padEnd(1000, '界')
    expect(geoUrlError(max)).toBe('')
    await edit('geoip', max + 'a')
    await edit('mmdb', 'https://example.org/country')
    expect(field('geoip').value).toBe(max + 'a')
    expect(field('geoip').getAttribute('aria-invalid')).toBe('true')
    expect(button('save-geo-urls').disabled).toBe(true)
    expect(button('upgrade-geo-geoip').disabled).toBe(true)
    button('upgrade-geo').click()
    expect(update).not.toHaveBeenCalled()
    close()
    await settle()
    button('continue-geo-edit').click()
    await settle()
    expect(field('mmdb').value).toContain('country')
    button('cancel-geo-urls').click()
    await settle()
    expect(field('geoip').value).toBe('')
    expect(field('mmdb').value).toBe('')
    await edit('asn', max)
    close()
    await settle()
    button('discard-geo-urls').click()
    await settle()
    await openEditor()
    expect(field('asn').value).toBe('')
    expect(save).not.toHaveBeenCalled()
  })

  it('retains a rejected draft, saves the group, clears one, then confirms a URL-only reset', async () => {
    const { store, backend } = await setup()
    const seed = store.saveSettings({ geo_auto_update: true, geodata_mode: true, geodata_loader: 'standard', geo_source: 'testingcf' })
    await settle(400)
    await seed
    await openEditor()
    const save = vi.spyOn(backend, 'saveSettings').mockRejectedValueOnce(new Error('https://user:secret@example.org/?token=1'))
    const log = vi.spyOn(console, 'error').mockImplementation(() => {})
    const update = vi.spyOn(backend, 'upgradeGeo')
    await edit('geoip', 'https://example.org/ip')
    await edit('geosite', 'https://example.org/site')
    expect(save).not.toHaveBeenCalled()
    button('save-geo-urls').click()
    await settle(400)
    expect(String(log.mock.calls)).not.toContain('secret')
    expect(button('geo-save-error').textContent).toContain('保存失败')
    expect(field('geosite').value).toContain('/site')
    button('upgrade-geo-geoip').click()
    expect(update).not.toHaveBeenCalled()
    button('save-geo-urls').click()
    await settle(400)
    expect(save).toHaveBeenCalledTimes(2)
    close()
    await settle()
    await openEditor()
    expect(field('geoip').value).toBe('https://example.org/ip')
    await edit('geoip', '')
    button('save-geo-urls').click()
    await settle(400)
    expect(store.snapshot.value.settings.geo_urls).toEqual({ ...defaultGeoUrls(), geosite: 'https://example.org/site' })
    button('reset-geo-urls').click()
    await settle()
    expect(store.snapshot.value.settings.geo_urls.geosite).toContain('/site')
    button('confirm-reset-geo-urls').click()
    await settle(400)
    expect(store.snapshot.value.settings).toMatchObject({
      geo_urls: defaultGeoUrls(), geo_auto_update: true, geodata_mode: true, geodata_loader: 'standard', geo_source: 'testingcf',
    })
  })

  it('distinguishes private downloads from synced and active Packet Tunnel files', async () => {
    const { backend } = await setup()
    const files = await backend.geoFiles()
    const update = vi.spyOn(backend, 'upgradeGeo')
    await openEditor()
    for (const sync of ['failed', 'reconnect', 'synced'] as const) {
      update.mockImplementationOnce(async (_keys, _once, progress) => {
        const item = { file: files[0], error: null, mirror: null }
        progress({ ...item, sync: 'pending' })
        await new Promise((resolve) => setTimeout(resolve, 100))
        return { files, results: [{ ...item, sync }], activation_failed: sync === 'failed' }
      })
      button('upgrade-geo-geoip').click()
      await settle()
      expect(button('geo-file-list').textContent).toContain('已下载，等待同步')
      await settle(150)
      const status = { failed: '已下载，同步或重载失败', reconnect: '已同步，重新连接后生效', synced: '已同步' }
      expect(button('geo-file-list').textContent).toContain(status[sync])
      expect(button('geo-modal-report').textContent).toContain('已下载 1 项')
      expect(button('geo-modal-report').textContent).not.toContain('成功 1 项')
    }
  })

  it('streams partial success, ignores late progress, and retries only failures via the requested source', async () => {
    const { backend, store } = await setup()
    const urls = { ...defaultGeoUrls(), geoip: 'https://custom.invalid/ip?token=secret' }
    const seed = store.saveSettings({ geo_urls: urls })
    await settle(400)
    await seed
    const files = await backend.geoFiles()
    const next = files.map((file) => file.key === 'mmdb' || file.key === 'geosite' ? { ...file, size: 2048 } : file)
    const results: GeoUpdate[] = next.map((file) => ({
      file, mirror: null, error: file.key === 'geoip' ? urls.geoip : file.key === 'asn' ? 'network' : null,
    }))
    let late!: (item: GeoUpdate) => void
    const update = vi.spyOn(backend, 'upgradeGeo').mockImplementationOnce(async (_keys, _once, progress) => {
      late = progress
      progress(results[1])
      await new Promise((resolve) => setTimeout(resolve, 200))
      return { files: next, results, activation_failed: false }
    })
    button('upgrade-geo').click()
    button('upgrade-geo').click()
    await settle()
    expect(update).toHaveBeenCalledOnce()
    expect(button('geo-files').textContent).toContain('更新成功')
    expect(button('geo-files').textContent).toContain('更新中')
    await settle(300)
    expect(button('geo-error').textContent).toContain('成功 2 项 · 失败 2 项')
    expect(button('geo-error').textContent).toContain('自定义地址')
    expect(button('geo-card').textContent).not.toContain('secret')
    button('geo-edit').click()
    await settle()
    expect(document.activeElement).toBe(field('geoip'))
    close()
    await settle()
    update.mockRejectedValueOnce(new Error(urls.geoip))
    button('geo-retry').click()
    await settle()
    expect(update).toHaveBeenLastCalledWith(['geoip', 'asn'], false, expect.any(Function))
    expect(button('geo-card').textContent).not.toContain('secret')
    button('geo-switch-jsdelivr').click()
    await settle(500)
    expect(update).toHaveBeenLastCalledWith(['geoip', 'asn'], true, expect.any(Function))
    late(results[0])
    await settle()
    expect(button('geo-error')).toBeNull()
    expect(button('geo-files').textContent).toContain('jsDelivr')
    expect(store.snapshot.value.settings.geo_urls).toEqual(urls)
    expect(store.snapshot.value.settings.geo_source).toBe('')
    await openEditor()
    expect(field('geoip').value).toBe(urls.geoip)
    button('upgrade-geo-geoip').click()
    await settle(500)
    expect(update).toHaveBeenLastCalledWith(['geoip'], false, expect.any(Function))
    expect(button('geo-files').textContent).toContain('自定义地址')
    expect(update.mock.calls[0][0]).toEqual(geoKeys)
  })

  it('keeps section heads free of actions and renders GEO files as a clean borderless metadata strip (R5)', async () => {
    const { readFileSync } = await import('node:fs')
    const { resolve } = await import('node:path')
    const resourcesVue = readFileSync(resolve(process.cwd(), 'src/views/ResourcesView.vue'), 'utf8')
    const toolsCss = readFileSync(resolve(process.cwd(), 'src/styles/views/rules.css'), 'utf8')
    // Section heads carry no actions of their own; updates live in the page toolbar and its menu.
    expect(resourcesVue).not.toContain('res-head-action')
    expect(toolsCss).not.toMatch(/\.geo-chips\s*\{[^}]*border/)
    expect(toolsCss).not.toMatch(/\.geo-chips li\s*\{[^}]*border-radius:\s*var\(--radius-pill\);/)
  })
})

async function chooseMenu(wrapper: VueWrapper, trigger: string, item: string) {
  await wrapper.get(`[data-testid="${trigger}"]`).trigger('click')
  await flushPromises()
  document.body.querySelector<HTMLElement>(`[data-testid="${item}"]`)!.click()
  await flushPromises()
}

describe('ResourcesView R6 & R9 workflows', () => {
  async function setupConnected(scope: 'rule' | 'proxy') {
    const backend = createDemoBackend()
    const store = createStore(backend)
    store.start()
    await flushPromises()
    await store.connect()
    await flushPromises()
    const wrapper = await mountSets(store, scope)
    await vi.waitFor(() => {
      expect(wrapper.find('[data-testid^="open-provider-"]').exists()).toBe(true)
    })
    return { backend, store, wrapper }
  }

  it('uses standard SettingsSection and SettingsRow inside the GEO settings modal (R1, R6)', async () => {
    const { wrapper } = await setupConnected('rule')
    await wrapper.get('[data-testid="open-geo-settings"] .list-row-hit').trigger('click')
    await flushPromises()
    const modal = document.querySelector('[data-testid="geo-settings"]')!
    expect(modal.querySelectorAll('.sgroup').length).toBeGreaterThanOrEqual(3)
    expect(modal.querySelectorAll('.srow').length).toBeGreaterThanOrEqual(4)
  })

  it('hides the GEO row when the search leaves it out (R6, R12)', async () => {
    const { wrapper } = await setupConnected('rule')
    const geo = () => (wrapper.get('[data-testid="geo-card"]').element as HTMLElement).style.display
    const search = wrapper.get('[data-page-search]')
    expect(geo()).toBe('')
    await search.setValue('zzzz')
    expect(geo()).toBe('none')
    expect(wrapper.text()).toContain('没有匹配的规则集')
    await search.setValue('geoip')
    expect(geo()).toBe('')
    await search.setValue('')
    expect(geo()).toBe('')
  })

  it('starts GEO after the sets of both pages when 全部更新 runs on both at once, and retries failures (R5, R6)', async () => {
    const { backend, store, wrapper } = await setupConnected('rule')
    const providerAction = vi.spyOn(backend, 'providerAction')
    const upgradeGeo = vi.spyOn(backend, 'upgradeGeo')

    let activeProviders = 0
    let geoStartedDuringProvider = false
    // Inject one failure on the first rule set to verify the retry banner
    let firstFailed = false
    providerAction.mockImplementation(async (kind, _name, action) => {
      activeProviders += 1
      try {
        await new Promise((resolve) => setTimeout(resolve, kind === 'proxy' ? 60 : 5))
        if (kind === 'rule' && action === 'update' && !firstFailed) {
          firstFailed = true
          throw new Error('upstream timeout')
        }
      } finally {
        activeProviders -= 1
      }
    })
    upgradeGeo.mockImplementation(async (keys) => {
      if (activeProviders > 0) geoStartedDuringProvider = true
      const files = await backend.geoFiles()
      return {
        files,
        results: keys.map((key) => ({
          file: files.find((f) => f.key === key)!,
          error: null,
          mirror: null,
        })),
        activation_failed: false,
      }
    })

    const proxies = await mountSets(store, 'proxy')
    await proxies.get('[data-testid="update-all-resources"]').trigger('click')
    await wrapper.get('[data-testid="update-all-resources"]').trigger('click')
    await vi.waitFor(() => {
      expect(wrapper.find('[data-testid="update-all-report"]').exists()).toBe(true)
    })
    expect(geoStartedDuringProvider).toBe(false)
    expect(providerAction).toHaveBeenCalledWith('proxy', expect.any(String), 'update')
    expect(providerAction).toHaveBeenCalledWith('rule', expect.any(String), 'update')
    expect(upgradeGeo).toHaveBeenCalledTimes(1)

    await wrapper.get('[data-testid="retry-all-failed"]').trigger('click')
    await vi.waitFor(() => {
      expect(wrapper.find('[data-testid="update-all-report"]').exists()).toBe(false)
    })
  })

  it('opens a set asked for before the page has loaded, again when its list is already known, and only once', async () => {
    const backend = createDemoBackend()
    const store = createStore(backend)
    store.start()
    await flushPromises()
    await store.connect()
    await flushPromises()
    const detail = () => document.querySelector('[data-testid="provider-detail"]')
    // The jump from a connection sets the request first; page, tab and list arrive later.
    let release!: () => void
    const held = new Promise<void>((resolve) => { release = resolve })
    const providers = backend.providers.bind(backend)
    vi.spyOn(backend, 'providers').mockImplementation(async () => {
      await held
      return providers()
    })
    store.openProvider('rule', 'telegram')
    const first = await mountSets(store, 'rule')
    expect(detail()).toBeNull()
    release()
    await vi.waitFor(() => expect(detail()).not.toBeNull())
    expect(store.focusProvider.value).toBeNull()
    first.unmount()
    expect(detail()).toBeNull()

    // Coming back without a request leaves it closed; a new one opens from the known list.
    const second = await mountSets(store, 'rule')
    expect(detail()).toBeNull()
    second.unmount()
    store.openProvider('rule', 'telegram')
    await mountSets(store, 'rule')
    await vi.waitFor(() => expect(detail()).not.toBeNull())
  })

  it('supports single-node delay testing and node inspection inside proxy provider detail modal (R6)', async () => {
    const { store, wrapper } = await setupConnected('proxy')
    const testNode = vi.spyOn(store, 'testNode')
    const proxyOpenBtn = wrapper.find('[data-testid^="open-provider-"] .list-row-hit')
    expect(proxyOpenBtn.exists()).toBe(true)
    await proxyOpenBtn.trigger('click')
    await vi.waitFor(() => {
      expect(document.querySelector('[data-testid="test-detail-proxy"]')).not.toBeNull()
    })

    document.querySelector<HTMLButtonElement>('[data-testid="test-detail-proxy"]')!.click()
    await flushPromises()
    expect(testNode).toHaveBeenCalledTimes(1)

    document.querySelector<HTMLButtonElement>('[data-testid="inspect-detail-proxy"]')!.click()
    await vi.waitFor(() => {
      expect(document.body.textContent).toContain('节点')
    })
  })

  it('manages custom visual rule/proxy providers with validation and one-click curated rule packs (R9)', async () => {
    const { store, wrapper } = await setupConnected('rule')

    // 1. Add custom rule provider: reject invalid URL inline without crashing, then save valid provider
    await chooseMenu(wrapper, 'add-resource', 'add-visual-rule-provider')
    await flushPromises()
    const setField = (testId: string, val: string) => {
      const el = document.querySelector<HTMLInputElement>(`[data-testid="${testId}"]`)!
      el.value = val
      el.dispatchEvent(new Event('input', { bubbles: true }))
    }
    setField('vrp-name', 'custom-dev')
    setField('vrp-url', 'not-a-valid-url')
    document.querySelector<HTMLButtonElement>('[data-testid="vrp-save"]')!.click()
    await flushPromises()
    expect(document.querySelector('[data-testid="visual-provider-form-error"]')?.textContent).toContain('URL')

    setField('vrp-url', 'https://example.com/custom-dev.mrs')
    document.querySelector<HTMLButtonElement>('[data-testid="vrp-save"]')!.click()
    await vi.waitFor(() => {
      expect(store.snapshot.value.visual_providers.rule_providers.some((r) => r.name === 'custom-dev')).toBe(true)
    })
    expect(wrapper.findAll('[data-testid="visual-rule-provider-row"]')).toHaveLength(1)

    // Toggle off & delete custom rule provider
    await wrapper.get('[data-testid="toggle-visual-rule-provider"]').trigger('click')
    await vi.waitFor(() => {
      expect(store.snapshot.value.visual_providers.rule_providers[0]?.enabled).toBe(false)
    })
    await wrapper.get('[data-testid="delete-visual-rule-provider"]').trigger('click')
    await flushPromises()
    expect(store.snapshot.value.visual_providers.rule_providers).toHaveLength(1)
    document.querySelector<HTMLButtonElement>('[data-testid="confirm-remove-provider"]')!.click()
    await vi.waitFor(() => {
      expect(store.snapshot.value.visual_providers.rule_providers).toHaveLength(0)
    })

    // 2. One-click curated rule packs: open, inspect upstream metadata, apply AI pack, then remove
    await chooseMenu(wrapper, 'add-resource', 'open-curated-packs')
    await vi.waitFor(() => {
      expect(document.querySelector('[data-testid="curated-pack-row-ai"]')).not.toBeNull()
    })
    expect(document.querySelector('[data-testid="curated-pack-row-ai"]')?.textContent).toContain('github.com')

    document.querySelector<HTMLButtonElement>('[data-testid="apply-curated-pack-ai"]')!.click()
    await vi.waitFor(() => {
      expect(store.snapshot.value.visual_providers.rule_providers.some((r) => r.pack_id === 'ai')).toBe(true)
    })
    expect(document.querySelector('[data-testid="remove-curated-pack-ai"]')).not.toBeNull()

    document.querySelector<HTMLButtonElement>('[data-testid="remove-curated-pack-ai"]')!.click()
    await vi.waitFor(() => {
      expect(store.snapshot.value.visual_providers.rule_providers.some((r) => r.pack_id === 'ai')).toBe(false)
    })
  })

  it('refuses a reserved proxy set name and saves the corrected one', async () => {
    const { store, wrapper } = await setupConnected('proxy')
    const setField = (testId: string, val: string) => {
      const el = document.querySelector<HTMLInputElement>(`[data-testid="${testId}"]`)!
      el.value = val
      el.dispatchEvent(new Event('input', { bubbles: true }))
    }
    await wrapper.get('[data-testid="add-visual-proxy-provider"]').trigger('click')
    await flushPromises()
    setField('vpp-name', 'default')
    setField('vpp-url', 'https://example.com/sub.yaml')
    document.querySelector<HTMLButtonElement>('[data-testid="vpp-save"]')!.click()
    await flushPromises()
    expect(document.querySelector('[data-testid="visual-provider-form-error"]')?.textContent).toContain('default')

    setField('vpp-name', 'backup-pool')
    document.querySelector<HTMLButtonElement>('[data-testid="vpp-save"]')!.click()
    await vi.waitFor(() => {
      expect(store.snapshot.value.visual_providers.proxy_providers.some((p) => p.name === 'backup-pool')).toBe(true)
    })
    expect(wrapper.findAll('[data-testid="visual-proxy-provider-row"]')).toHaveLength(1)
  })

  it('includes custom visual providers in search count and failed filter without false empty state, and clears hidden health-check URL when disabled (R6, R9)', async () => {
    const { backend, store, wrapper } = await setupConnected('proxy')
    const saveSpy = vi.spyOn(backend, 'saveVisualProviders')

    // Add a proxy provider with an invalid hidden health_check_url while health_check_enable is turned off
    await wrapper.get('[data-testid="add-visual-proxy-provider"]').trigger('click')
    await flushPromises()
    const setField = (testId: string, val: string) => {
      const el = document.querySelector<HTMLInputElement>(`[data-testid="${testId}"]`)!
      el.value = val
      el.dispatchEvent(new Event('input', { bubbles: true }))
    }
    setField('vpp-name', 'custom-hidden-hc')
    setField('vpp-url', 'https://example.com/custom-nodes.yaml')
    setField('vpp-hc-url', 'not-a-url')
    document.querySelector<HTMLButtonElement>('[data-testid="vpp-hc-enable"]')!.click()
    await flushPromises()
    document.querySelector<HTMLButtonElement>('[data-testid="vpp-save"]')!.click()
    await vi.waitFor(() => {
      expect(store.snapshot.value.visual_providers.proxy_providers.some((p) => p.name === 'custom-hidden-hc')).toBe(true)
    })
    const submitted = saveSpy.mock.calls.at(-1)?.[0]?.proxy_providers.find((p) => p.name === 'custom-hidden-hc')
    expect(submitted?.health_check_enable).toBe(false)
    expect(submitted?.health_check_url).toBe('')
    const savedProxy = store.snapshot.value.visual_providers.proxy_providers.find((p) => p.name === 'custom-hidden-hc')!
    expect(savedProxy.health_check_enable).toBe(false)
    expect(savedProxy.health_check_url).not.toContain('not-a-url')

    // Search for the custom provider: visibleCount includes it and noMatch stays false
    await wrapper.get('[data-testid="provider-search"]').setValue('custom-hidden-hc')
    await flushPromises()
    expect(wrapper.find('[data-testid="provider-no-match"]').exists()).toBe(false)
    expect(wrapper.findAll('[data-testid="visual-proxy-provider-row"]')).toHaveLength(1)
    expect(wrapper.get('.page-header-count').text()).toMatch(/^1 ?\/ ?\d+$/)

    // Inject a visual_provider_warnings entry and switch to "异常" (failed) filter
    await wrapper.get('[data-testid="provider-search"]').setValue('')
    await flushPromises()
    const issues = () => Number(wrapper.find('[data-testid="provider-filter-failed"]').text().match(/\d+/)?.[0] ?? 0)
    const before = wrapper.find('[data-testid="provider-filter-failed"]').exists() ? issues() : 0
    store.stop()
    store.snapshot.value = {
      ...store.snapshot.value,
      visual_provider_warnings: [
        { provider_id: savedProxy.id, provider_name: savedProxy.name, kind: 'proxy', reason: 'fetch failed' },
      ],
    }
    await flushPromises()
    expect(issues()).toBe(before + 1)
    await wrapper.get('[data-testid="provider-filter-failed"]').trigger('click')
    await flushPromises()
    expect(wrapper.find('[data-testid="provider-no-match"]').exists()).toBe(false)
    expect(wrapper.findAll('[data-testid="visual-proxy-provider-row"]')).toHaveLength(1)
  })
})

describe('RulesView & LogsView R6 closures and VisualRulesModal frameless list', () => {
  async function mountConnectedView(view: typeof RulesView | typeof LogsView, compact = false) {
    const backend = createDemoBackend()
    const store = createStore(backend)
    store.start()
    await flushPromises()
    await store.connect()
    await flushPromises()
    const wrapper = mount(view, {
      props: { compact },
      attachTo: document.body,
      global: { provide: { [STORE]: store } },
    })
    cleanups.push(() => {
      wrapper.unmount()
      store.stop()
    })
    await new Promise((resolve) => setTimeout(resolve, 220))
    await flushPromises()
    return { backend, store, wrapper }
  }

  it('RulesView exposes direct matcher button, prefills VisualRulesModal from match result, uses atomic restore, and drops verbose row notes (R6)', async () => {
    const { backend, store, wrapper } = await mountConnectedView(RulesView)

    // Direct 1st-level rule-match-toggle without opening ··· menu
    const toggleBtn = wrapper.get('[data-testid="rule-match-toggle"]')
    await toggleBtn.trigger('click')
    await flushPromises()
    expect(wrapper.find('[data-testid="rule-matcher-panel"]').exists()).toBe(true)

    // Run a match, then open the prefilled rule form right under the result
    await wrapper.get('[data-testid="rule-match-target"]').setValue('api.openai.com')
    await wrapper.get('[data-testid="rule-match-form"]').trigger('submit')
    await vi.waitFor(() => {
      expect(wrapper.find('[data-testid="rule-match-create-visual-rule"]').exists()).toBe(true)
    })
    const openForm = async () => {
      await wrapper.get('[data-testid="rule-match-create-visual-rule"]').trigger('click')
      await vi.waitFor(() => expect(wrapper.find('[data-testid="visual-rule-form"]').exists()).toBe(true))
    }
    await openForm()
    expect(wrapper.get('[data-testid="rules-tab-running"]').attributes('aria-selected')).toBe('true')
    expect(document.querySelector('[role="dialog"]')).toBeNull()
    expect(wrapper.get<HTMLInputElement>('[data-testid="visual-rule-value"]').element.value).toBe('api.openai.com')
    expect(wrapper.get('[data-testid="visual-rule-type"]').text()).toContain('DOMAIN-SUFFIX')

    // Once changed, the form is not dropped by a tab change without asking
    await wrapper.get('[data-testid="visual-rule-value"]').setValue('openai.com')
    await wrapper.get('[data-testid="rules-tab-custom"]').trigger('click')
    await flushPromises()
    expect(wrapper.get('[data-testid="rules-tab-running"]').attributes('aria-selected')).toBe('true')
    document.querySelector<HTMLButtonElement>('[data-testid="keep-editing"]')!.click()
    await flushPromises()
    expect(wrapper.get<HTMLInputElement>('[data-testid="visual-rule-value"]').element.value).toBe('openai.com')

    // A jump the user took back leaves no way back behind, which would later reset the list
    await wrapper.get('[data-testid="rule-open-provider"]').trigger('click')
    await flushPromises()
    document.querySelector<HTMLButtonElement>('[data-testid="keep-editing"]')!.click()
    await flushPromises()
    expect(store.isAt('rule-providers')).toBe(false)
    expect(store.ruleReturn.value).toBeNull()

    // Saving stores the rule and matches the same address again
    const match = vi.spyOn(store, 'matchRule')
    await wrapper.get('[data-testid="visual-rule-add"]').trigger('click')
    await vi.waitFor(() => {
      expect(store.visualRules.value.rules.some((rule) => rule.value === 'openai.com')).toBe(true)
      expect(match).toHaveBeenCalled()
    })
    await vi.waitFor(() => expect(wrapper.find('[data-testid="visual-rule-form"]').exists()).toBe(false))

    // The same rule again is not saved twice: the saved one opens for editing instead (R10).
    await openForm()
    await wrapper.get('[data-testid="visual-rule-value"]').setValue('openai.com')
    await wrapper.get('[data-testid="visual-rule-add"]').trigger('click')
    await flushPromises()
    expect(wrapper.get('[data-testid="visual-rule-error"]').text()).toContain('已存在相同的启用规则')
    const request = vi.spyOn(store, 'openRulesAction').mockImplementation(() => {})
    await wrapper.get('[data-testid="visual-rule-edit-existing"]').trigger('click')
    expect(request).toHaveBeenCalledWith('custom', { editRuleId: store.visualRules.value.rules.find((rule) => rule.value === 'openai.com')!.id })
    request.mockRestore()
    await wrapper.get('[data-testid="visual-rule-cancel-edit"]').trigger('click')
    await flushPromises()

    // Verify VisualRulesModal drops --table-frame border from .vr-list (R1)
    const { readFileSync } = await import('node:fs')
    const { resolve } = await import('node:path')
    const vrModalSrc = readFileSync(resolve(process.cwd(), 'src/components/VisualRulesModal.vue'), 'utf8')
    expect(vrModalSrc).not.toContain('--table-frame')

    // Disable two rules, verify verbose text is absent, and verify atomic restoreAllDisabledRules is called
    await vi.waitFor(() => {
      expect(wrapper.findAll('[data-testid="rule-toggle"]').length).toBeGreaterThanOrEqual(2)
    })
    await wrapper.findAll('[data-testid="rule-toggle"]')[0]!.trigger('click')
    await vi.waitFor(() => {
      expect(wrapper.findAll('[data-testid="rule-off-tag"]').length).toBe(1)
    })
    await wrapper.findAll('[data-testid="rule-toggle"]')[1]!.trigger('click')
    await vi.waitFor(() => {
      expect(wrapper.findAll('[data-testid="rule-off-tag"]').length).toBe(2)
    })
    expect(wrapper.text()).not.toContain('临时，重启后恢复')
    expect(wrapper.text()).not.toContain('内核规则，不可禁用')
    expect(wrapper.find('[data-testid="rule-off-tag"]').text()).toBe('已禁用')

    const atomicSpy = vi.spyOn(backend, 'restoreAllDisabledRules')
    const singleSpy = vi.spyOn(backend, 'setRuleDisabled')
    await chooseMenu(wrapper, 'page-toolbar-more', 'rule-restore-all-disabled')
    await vi.waitFor(() => {
      expect(wrapper.findAll('[data-testid="rule-off-tag"]')).toHaveLength(0)
    })
    await wrapper.get('[data-testid="page-toolbar-more"]').trigger('click')
    await flushPromises()
    expect(document.querySelector('[data-testid="refresh-rules"]')).not.toBeNull()
    expect(document.querySelector('[data-testid="rule-restore-all-disabled"]')).toBeNull()
    expect(atomicSpy).toHaveBeenCalledTimes(1)
    expect(singleSpy).not.toHaveBeenCalled()
    expect(store.snapshot.value.connected).toBe(true)
  })

  it('RulesView opens a requested rule with every option, saves it in place and asks before changes are lost (R10)', async () => {
    const { store, wrapper } = await mountConnectedView(RulesView)
    const rule = {
      id: '', enabled: true, scope: { kind: 'profile' as const, profile_id: 'p1' }, rule_type: 'IP-CIDR' as const,
      value: '203.0.113.0/24', policy: 'DIRECT', no_resolve: true, note: '办公网络', position: 'before_match' as const,
    }
    await store.saveVisualRules([rule, { ...rule, rule_type: 'DOMAIN', value: 'a.test', no_resolve: false, note: '', position: 'prepend' }])
    const saved = store.visualRules.value.rules[0]!
    store.openRulesAction('custom', { editRuleId: saved.id, prefill: { value: 'fallback.test' } })
    await vi.dynamicImportSettled()
    await vi.waitFor(() => expect(wrapper.find('[data-testid="visual-rule-form"]').exists()).toBe(true))
    expect(wrapper.get('[data-testid="visual-rule-form"] h3').text()).toBe('编辑分流规则')
    expect(wrapper.get<HTMLInputElement>('[data-testid="visual-rule-value"]').element.value).toBe('203.0.113.0/24')

    // Untouched, it does not hold the user back.
    store.setTab('rules', 'running')
    await flushPromises()
    expect(store.tabs.rules).toBe('running')
    store.openRulesAction('custom', { editRuleId: saved.id })
    await vi.waitFor(() => expect(wrapper.find('[data-testid="visual-rule-form"]').exists()).toBe(true))
    await wrapper.get('[data-testid="visual-rule-note"]').setValue('办公网络 2')
    store.go('home')
    await flushPromises()
    expect(store.page.value).not.toBe('home')
    document.querySelector<HTMLButtonElement>('[data-testid="keep-editing"]')!.click()
    await flushPromises()

    await wrapper.get('.vr-embed-footer .btn.primary').trigger('click')
    await vi.waitFor(() => expect(store.visualRules.value.rules[0]!.note).toBe('办公网络 2'))
    expect(store.visualRules.value.rules).toHaveLength(2)
    expect(store.visualRules.value.rules[0]).toEqual({ ...saved, note: '办公网络 2' })
  })

  it('RulesView offers unified Running/Custom tabs offline & online, consumes openRulesAction, and guards dirty edits on page leave (R4)', async () => {
    const backend = createDemoBackend()
    const store = createStore(backend)
    store.start()
    await flushPromises()
    expect(store.snapshot.value.kernel_running).toBe(false)

    // Pre-stage an openRulesAction('custom') request (e.g. from Command Palette or ProfilesView) before RulesView mounts
    store.openRulesAction('custom', { prefill: { rule_type: 'DOMAIN-SUFFIX', value: 'palette.example', policy: 'DIRECT' } })
    const wrapper = mount(RulesView, {
      attachTo: document.body,
      global: { provide: { [STORE]: store } },
    })
    cleanups.push(() => {
      wrapper.unmount()
      store.stop()
    })
    await vi.dynamicImportSettled()
    await flushPromises()

    expect(wrapper.find('[data-testid="rules-tab-running"]').exists()).toBe(true)
    expect(wrapper.get('[data-testid="rules-tab-custom"]').attributes('aria-selected')).toBe('true')
    await vi.waitFor(() => {
      expect(document.querySelector('[data-testid="visual-rules-workspace"]')).not.toBeNull()
      expect(document.querySelector<HTMLInputElement>('[data-testid="visual-rule-value"]')?.value).toBe('palette.example')
    })

    // A form that was only filled in for the user holds nothing to lose
    store.go('home')
    await flushPromises()
    expect(store.page.value).toBe('home')

    // Navigating away via store.go('home') is intercepted by store.registerLeaveGuard while dirty
    store.page.value = 'rules'
    const value = document.querySelector<HTMLInputElement>('[data-testid="visual-rule-value"]')!
    value.value = 'edited.example'
    value.dispatchEvent(new Event('input', { bubbles: true }))
    await flushPromises()
    store.go('home')
    await flushPromises()
    expect(store.page.value).toBe('rules')
    expect(document.querySelector('[data-testid="discard-visual-rules"]')).not.toBeNull()

    // Confirming discard clears dirty state and completes navigation
    document.querySelector<HTMLButtonElement>('[data-testid="discard-visual-rules"]')!.click()
    await flushPromises()
    expect(store.page.value).toBe('home')
  })

  it('LogsView keeps the kernel level in the ··· menu, multi-select levels, -term exclusion, and removes traffic stats action (R6)', async () => {
    const { store, wrapper } = await mountConnectedView(LogsView)
    store.stop()
    const now = Date.now()
    store.snapshot.value = {
      ...store.snapshot.value,
      logs: [
        { level: 'debug', message: 'dbg handshake alpha', time_ms: now - 4000 },
        { level: 'info', message: 'info connect api.example.com', time_ms: now - 3000 },
        { level: 'warning', message: 'warn dns slow healthcheck', time_ms: now - 2000 },
        { level: 'error', message: 'err dial failed api.example.com', time_ms: now - 1000 },
      ],
    }
    await flushPromises()

    // Kernel output level sits in the ··· menu, apart from the view filter
    // The real call answers with a fresh demo snapshot, which would replace the four lines above.
    const setLevel = vi.spyOn(store, 'setRuntimeLogLevel').mockResolvedValue(undefined)
    await chooseMenu(wrapper, 'page-toolbar-more', 'runtime-log-level-select')
    document.body.querySelector<HTMLElement>('[data-testid="runtime-log-level-warning"]')!.click()
    await flushPromises()
    expect(setLevel).toHaveBeenCalledWith('warning')

    // Multi-select level filter: INF + WRN together
    await chooseMenu(wrapper, 'toggle-log-filters', 'log-level-info')
    await chooseMenu(wrapper, 'toggle-log-filters', 'log-level-warning')
    expect(wrapper.get('[data-testid="toggle-log-filters"]').text()).toBe('信息、警告')
    const shownText = wrapper.findAll('.log-line').map((el) => el.text())
    expect(shownText).toHaveLength(2)
    expect(shownText.join('\n')).toContain('info connect')
    expect(shownText.join('\n')).toContain('warn dns slow')

    // Reset to all & test -term exclusion filter
    await wrapper.get('.log-level-filter [data-value="all"]').trigger('click')
    await flushPromises()
    await wrapper.get('input[data-page-search]').setValue('api.example.com -failed')
    await flushPromises()
    const excludedRows = wrapper.findAll('.log-line').map((el) => el.text())
    expect(excludedRows).toHaveLength(1)
    expect(excludedRows[0]).toContain('info connect api.example.com')

    // Verify unrelated "查看流量统计" action is removed from row menu and detail modal
    await wrapper.get('[data-testid="log-line-more"]').trigger('click')
    await flushPromises()
    expect(document.body.querySelector('[role="menu"]')?.textContent).not.toContain('查看流量统计')
    // Open detail modal
    const detailItem = Array.from(document.body.querySelectorAll<HTMLElement>('[role="menuitem"]')).find((el) =>
      el.textContent?.includes('查看详情'),
    )
    detailItem?.click()
    await flushPromises()
    expect(document.body.querySelector('[data-testid="log-detail-body"]')).not.toBeNull()
    expect(document.body.querySelector('[data-testid="log-detail-traffic-stats"]')).toBeNull()
  })
})
