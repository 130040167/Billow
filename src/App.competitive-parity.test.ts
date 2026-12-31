import { DOMWrapper, flushPromises, mount } from '@vue/test-utils'
import { afterEach, describe, expect, it, vi } from 'vitest'
import App from './App.vue'
import { createDemoBackend } from './lib/demo'
import { applyLocale } from './lib/i18n'
import type { Store } from './lib/store'
import type { SyncStatus, WifiSceneStatus } from './lib/types'
import { applyInsets } from './lib/ui/insets'

/**
 * End-to-end competitive parity & cross-platform UX integration tests (R1–R8).
 */

async function settle(ms = 1000) {
  await vi.advanceTimersByTimeAsync(ms)
  await flushPromises()
}

async function settleAsync(ms = 200) {
  await vi.dynamicImportSettled()
  await settle(ms)
}

async function runWithTimers<T>(task: Promise<T>, ms = 600): Promise<T> {
  await settle(ms)
  return await task
}

const mounted: { unmount: () => void }[] = []

async function mountApp(options: Parameters<typeof createDemoBackend>[0] = {}, width = 1200) {
  vi.useFakeTimers()
  const backend = createDemoBackend(options)
  const wrapper = mount(App, { props: { backend, width }, attachTo: document.body })
  mounted.push(wrapper)
  await settle(80)
  return { wrapper, backend }
}

type Wrapper = Awaited<ReturnType<typeof mountApp>>['wrapper']

function storeOf(wrapper: Wrapper) {
  return (wrapper.vm as unknown as { store: Store }).store
}

function body() {
  return new DOMWrapper(document.body)
}

afterEach(() => {
  mounted.splice(0).forEach((wrapper) => wrapper.unmount())
  applyLocale('zh-CN')
  delete window.BillowInsets
  delete window.__billowInsets
  applyInsets({ top: 0, right: 0, bottom: 0, left: 0, ime: 0 })
  document.body.innerHTML = ''
  localStorage.clear()
  vi.useRealTimers()
})

vi.setConfig({ testTimeout: 25_000 })

describe('Competitive parity & cross-platform UX upgrade (R1–R8)', () => {
  it('R1: manages override library, links items per profile, enforces remote JS SHA-256 confirmation, and blocks invalid drafts', async () => {
    const { wrapper } = await mountApp()
    const store = storeOf(wrapper)
    store.go('profiles')
    await flushPromises()

    await wrapper.get('[data-testid="profiles-tab-overrides"]').trigger('click')
    await settleAsync(200)
    expect(wrapper.find('[data-testid="override-library-modal"]').exists()).toBe(true)

    // Failure boundary: empty name is rejected inline without closing the editor
    await body().get('[data-testid="add-local-override"]').trigger('click')
    await flushPromises()
    await body().get('[data-testid="override-item-save"]').trigger('click')
    await flushPromises()
    expect(body().find('[data-testid="override-item-error"]').text()).toContain('请填写覆写名称')
    expect(body().find('[data-testid="override-item-editor"]').exists()).toBe(true)

    // Create a local per-profile override item (toggle global off) and link it to p1
    await body().get('[data-testid="override-item-name"]').setValue('公司分流覆写')
    await body().get('[data-testid="override-item-global"]').trigger('click')
    await flushPromises()
    await body().get('[data-testid="override-item-save"]').trigger('click')
    await settle(400)

    const localItem = store.snapshot.value.override_library.find((item) => item.name === '公司分流覆写')
    expect(localItem).toBeDefined()
    expect(body().find(`[data-testid="override-item-${localItem!.id}"]`).exists()).toBe(true)

    await body().get(`[data-testid="override-bind-${localItem!.id}"]`).trigger('click')
    await settle(300)
    expect(body().get(`[data-testid="override-bind-${localItem!.id}"]`).attributes('aria-pressed')).toBe('true')
    expect(body().find('[data-testid="override-bound-order"]').exists()).toBe(false)

    // Failure boundary: remote override rejects non-http(s) URLs
    await body().get('[data-testid="add-local-override"]').trigger('click')
    await flushPromises()
    const source = body().get('[data-testid="override-item-source"]')
    expect(source.findAll('button').map((item) => item.text())).toEqual(['本地内容', '远程 URL'])
    await source.findAll('button')[1]!.trigger('click')
    await flushPromises()
    await body().get('[data-testid="override-item-name"]').setValue('远程 JS 脚本')
    await body().get('[data-testid="override-item-url"]').setValue('ftp://invalid.example/script.js')
    await body().get('[data-testid="override-item-save"]').trigger('click')
    await flushPromises()
    expect(body().find('[data-testid="override-item-error"]').text()).toContain('http://')

    // Save a valid remote JS override -> requires explicit SHA-256 preview confirmation
    await body().get('[data-testid="override-item-url"]').setValue('https://example.com/custom-rules.js')
    await body().get('[data-testid="override-item-save"]').trigger('click')
    await settle(400)

    const remoteJs = store.snapshot.value.override_library.find((item) => item.name === '远程 JS 脚本')
    expect(remoteJs).toBeDefined()
    expect(remoteJs!.needs_script_confirmation).toBe(true)
    expect(body().find(`[data-testid="override-unconfirmed-${remoteJs!.id}"]`).exists()).toBe(true)

    // Preview & approve remote JS script
    await body().get(`[data-testid="override-review-script-${remoteJs!.id}"]`).trigger('click')
    await settle(400)
    expect(body().find('[data-testid="override-item-preview-panel"]').exists()).toBe(true)
    expect(body().find('[data-testid="override-script-confirm-banner"]').exists()).toBe(true)
    expect(body().find('[data-testid="override-preview-sha"]').text()).toMatch(/SHA-256/i)

    await body().get('[data-testid="override-confirm-script-btn"]').trigger('click')
    await settle(400)
    const confirmed = store.snapshot.value.override_library.find((item) => item.id === remoteJs!.id)
    expect(confirmed?.needs_script_confirmation).toBe(false)
    expect(body().find(`[data-testid="override-unconfirmed-${remoteJs!.id}"]`).exists()).toBe(false)
  })

  it('R3: lists automatic snapshots, compares diff against current state, and performs reversible rollback', async () => {
    const { wrapper } = await mountApp()
    const store = storeOf(wrapper)

    // Saving visual rules automatically creates a workspace snapshot
    await runWithTimers(
      store.saveVisualRules([
        {
          id: 'vr-snap-1',
          enabled: true,
          scope: { kind: 'global' },
          rule_type: 'DOMAIN-SUFFIX',
          value: 'snap-v1.example',
          policy: 'DIRECT',
          no_resolve: false,
          note: 'v1',
        },
      ]),
    )
    await runWithTimers(
      store.saveVisualRules([
        {
          id: 'vr-snap-2',
          enabled: true,
          scope: { kind: 'global' },
          rule_type: 'DOMAIN-SUFFIX',
          value: 'snap-v2.example',
          policy: 'DIRECT',
          no_resolve: false,
          note: 'v2',
        },
      ]),
    )

    store.go('profiles')
    await flushPromises()
    await wrapper.get('[data-testid="profiles-more-trigger"]').trigger('click')
    await flushPromises()
    await wrapper.get('[data-testid="open-snapshots"]').trigger('click')
    await settleAsync(300)

    expect(body().find('[data-testid="snapshots-modal"]').exists()).toBe(true)
    const items = body().findAll('[data-testid^="snapshot-item-"]')
    expect(items.length).toBeGreaterThanOrEqual(1)
    const firstId = items[0]!.attributes('data-testid')!.replace('snapshot-item-', '')

    // Open diff panel
    await body().get(`[data-testid="snapshot-diff-${firstId}"]`).trigger('click')
    await settle(300)
    expect(body().find('[data-testid="snapshot-diff-panel"]').exists()).toBe(true)

    // Roll back reversibly (a pre-rollback backup snapshot is created)
    const countBefore = body().findAll('[data-testid^="snapshot-item-"]').length
    await body().get(`[data-testid="snapshot-more-${firstId}"]`).trigger('click')
    await flushPromises()
    await body().get(`[role="menu"] [data-testid="snapshot-rollback-${firstId}"]`).trigger('click')
    await flushPromises()
    await body().get('[data-testid="confirm-rollback-snapshot"]').trigger('click')
    await settle(400)

    const afterItems = body().findAll('[data-testid^="snapshot-item-"]')
    expect(afterItems.length).toBeGreaterThanOrEqual(countBefore)
    expect(body().find('[data-testid="snapshots-list"]').text()).toContain('回滚前备份')
  })

  it('R5: configures Wi-Fi scene automation, surfaces permission hints, shows Home badge, and adapts copy for iOS On-Demand', async () => {
    const { wrapper, backend } = await mountApp({ os: 'macos' })
    const store = storeOf(wrapper)
    // Wi-Fi scene automation lives on the Network page.
    store.openSettings('network')
    await settle(100)

    expect(wrapper.find('[data-testid="wifi-scene-section"]').exists()).toBe(true)
    // Off state keeps the section to a single switch row (R8)
    expect(wrapper.find('[data-testid="wifi-scene-action"]').exists()).toBe(false)

    // Enable scene first to reveal configuration and permission feedback
    await wrapper.get('[data-testid="wifi-scene-toggle"]').trigger('click')
    await settle(80)

    // Permission-denied boundary: shows permission hint and action button without false switching
    const deniedStatus: WifiSceneStatus = {
      ...store.wifiScene.value,
      enabled: true,
      permission: 'denied',
      current_ssid: null,
      active: false,
      active_ssid: null,
    }
    vi.spyOn(backend, 'wifiSceneStatus').mockResolvedValueOnce(deniedStatus)
    await store.refreshWifiSceneStatus()
    await flushPromises()
    expect(wrapper.find('[data-testid="wifi-scene-permission"]').exists()).toBe(true)
    expect(wrapper.find('[data-testid="wifi-scene-request-permission"]').exists()).toBe(true)

    // Grant permission, add a trusted SSID
    await store.requestWifiScenePermission(false)
    await flushPromises()
    await wrapper.get('[data-testid="wifi-ssid-input"]').setValue('Home-Gateway')
    await wrapper.get('[data-testid="wifi-ssid-add"]').trigger('click')
    await settle(80)
    expect(wrapper.find('[data-testid="wifi-ssid-list"]').text()).toContain('Home-Gateway')

    // Simulate active trusted Wi-Fi scene -> Home shows badge linking back to settings
    store.wifiScene.value = {
      ...store.wifiScene.value,
      enabled: true,
      trusted_ssids: ['Home-Gateway'],
      action: 'direct',
      current_ssid: 'Home-Gateway',
      active: true,
      active_ssid: 'Home-Gateway',
      overridden: false,
    }
    store.go('home')
    await flushPromises()
    const badge = wrapper.find('[data-testid="home-wifi-scene-badge"]')
    expect(badge.exists()).toBe(true)
    expect(badge.text()).toContain('Home-Gateway')
    await badge.trigger('click')
    await settle(60)
    expect(store.page.value).toBe('settings')
    expect(store.settingsTab.value).toBe('network')

    wrapper.unmount()

    // iOS platform displays On Demand guidance once enabled instead of desktop direct/disconnect segmented control
    const ios = await mountApp({ os: 'ios' }, 390)
    storeOf(ios.wrapper).openSettings('network')
    await settle(100)
    await ios.wrapper.get('[data-testid="wifi-scene-toggle"]').trigger('click')
    await settle(80)
    expect(ios.wrapper.find('[data-testid="wifi-scene-ios-note"]').exists()).toBe(true)
    expect(ios.wrapper.find('[data-testid="wifi-scene-ios-note"]').text()).toContain('断开 VPN，离开后自动恢复')
    expect(ios.wrapper.find('[data-testid="wifi-scene-action"]').exists()).toBe(false)
  })

  it('R6: handles WebDAV auto-sync keystore guard and two-way conflict resolution (keep_local and use_remote)', async () => {
    const { wrapper, backend } = await mountApp()
    const store = storeOf(wrapper)

    // Configure & test WebDAV account
    await runWithTimers(backend.setWebdav('https://dav.example.com/billow', 'alice', 'secret'))
    await runWithTimers(backend.testWebdav())
    store.openSettings('backup')
    await settle(300)

    expect(wrapper.find('[data-testid="webdav-auto-sync-section"]').exists()).toBe(true)

    // Failure boundary: no secure OS credential store refuses unattended encrypted auto-sync
    store.syncStatus.value = {
      ...store.syncStatus.value,
      enabled: true,
      encrypted: true,
      secret_store_available: false,
      secret_store_backend: 'unavailable',
      passphrase_stored: false,
    }
    await flushPromises()
    expect(wrapper.find('[data-testid="webdav-sync-no-keystore"]').exists()).toBe(true)

    // Inject two-way conflict -> Home banner jumps to backup conflict resolution modal
    const conflictState: SyncStatus = {
      ...store.syncStatus.value,
      enabled: true,
      encrypted: false,
      secret_store_available: true,
      secret_store_backend: 'keychain',
      phase: 'conflict',
      conflict: {
        detected_ms: Date.now(),
        remote_rev: 7,
        remote_device: 'Office-MacBook',
        remote_updated_ms: Date.now() - 60_000,
        remote_file: 'billow-sync-r7.json',
        remote_encrypted: false,
        remote_hash: 'abc123def4567890',
        local_hash: '9998887776665554',
      },
    }
    let currentSyncState: SyncStatus = conflictState
    vi.spyOn(backend, 'webdavSyncStatus').mockImplementation(async () => currentSyncState)
    store.syncStatus.value = conflictState
    store.go('home')
    await flushPromises()
    expect(wrapper.find('[data-testid="home-sync-conflict"]').exists()).toBe(true)
    await wrapper.get('[data-testid="home-sync-conflict-open"]').trigger('click')
    await settle(100)

    expect(store.page.value).toBe('settings')
    expect(store.settingsTab.value).toBe('backup')
    expect(wrapper.find('[data-testid="webdav-sync-conflict-banner"]').exists()).toBe(true)

    // Resolve with keep_local
    const resolveSpy = vi.spyOn(backend, 'resolveWebdavSyncConflict').mockImplementation(async (resolution) => {
      currentSyncState = {
        ...conflictState,
        phase: 'synced',
        conflict: null,
        last_synced_rev: resolution === 'keep_local' ? 8 : 7,
      }
      return currentSyncState
    })
    await wrapper.get('[data-testid="webdav-sync-open-conflict"]').trigger('click')
    await flushPromises()
    expect(body().find('[data-testid="webdav-sync-conflict-modal"]').exists()).toBe(true)
    expect(body().find('[data-testid="webdav-conflict-device"]').text()).toBe('Office-MacBook')
    await body().get('[data-testid="webdav-conflict-keep-local"]').trigger('click')
    await settle(120)
    expect(resolveSpy).toHaveBeenCalledWith('keep_local', null)
    expect(store.syncStatus.value.conflict).toBeNull()

    // Re-inject conflict and resolve with use_remote
    currentSyncState = conflictState
    store.syncStatus.value = conflictState
    await flushPromises()
    await wrapper.get('[data-testid="webdav-sync-open-conflict"]').trigger('click')
    await flushPromises()
    await body().get('[data-testid="webdav-conflict-use-remote"]').trigger('click')
    await settle(120)
    expect(resolveSpy).toHaveBeenCalledWith('use_remote', null)
    expect(store.syncStatus.value.conflict).toBeNull()
  })
})
