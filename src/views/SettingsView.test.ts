import { flushPromises, mount } from '@vue/test-utils'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { createDemoBackend } from '../lib/demo'
import { SETTINGS_INDEX } from '../lib/settings/catalog'
import { createStore, STORE } from '../lib/store'
import SettingsView from './SettingsView.vue'

afterEach(() => {
  document.body.innerHTML = ''
  localStorage.clear()
})

describe('settings after the site-wide reduction (2026-12-28, R7)', () => {

  it('finds, opens and highlights every one of the 110 indexed settings from search on some platform', async () => {
    expect(SETTINGS_INDEX).toHaveLength(110)
    const reached = new Set<string>()
    for (const [name, options, compact] of [
      ['Windows', { os: 'windows' }, false],
      ['macOS', { os: 'macos' }, false],
      ['Linux', { os: 'linux' }, false],
      ['iOS', { os: 'ios' }, true],
      ['Android', { platform: 'android' }, true],
    ] as const) {
      const store = createStore(createDemoBackend(options as Parameters<typeof createDemoBackend>[0]))
      const wrapper = mount(SettingsView, { attachTo: document.body, props: { compact }, global: { provide: { [STORE]: store, openShortcuts: vi.fn() } } })
      try {
        store.start()
        await flushPromises()
        // Collecting memory is offered at the debug log level only.
        if (name === 'Linux') await store.saveSettings({ log_level: 'debug' })
        for (const entry of SETTINGS_INDEX) {
          store.settingsTab.value = compact ? 'home' : 'general'
          await flushPromises()
          await wrapper.get('[data-testid="settings-search"]').setValue(entry.title())
          const result = wrapper.find(`[data-result="${entry.id}"]`)
          if (!result.exists()) continue
          document.querySelectorAll('.srow-flash').forEach((row) => row.classList.remove('srow-flash'))
          await result.trigger('click')
          if (entry.opensNetworkCheck) {
            expect(store.networkCheck.value?.tab, entry.id).toBe(entry.opensNetworkCheck)
            store.networkCheck.value = null
            reached.add(entry.id)
            continue
          }
          await flushPromises()
          await new Promise((resolve) => requestAnimationFrame(resolve))
          await flushPromises()
          const row = wrapper.find('.srow-flash')
          expect(row.exists(), `${name}: ${entry.id}`).toBe(true)
          // A row waiting for another switch points at that switch; Mihomo has no device list, so its page stands in.
          expect([entry.id, entry.requires?.setting, ...(entry.id === 'tailscale-peers' ? ['tailscale'] : [])], `${name}: ${entry.id}`).toContain(row.attributes('data-setting'))
          for (let fold = row.element.closest('details'); fold; fold = fold.parentElement?.closest('details') ?? null) {
            expect(fold.open, `${name}: ${entry.id}`).toBe(true)
          }
          reached.add(entry.id)
        }
      } finally {
        wrapper.unmount()
        store.stop()
      }
    }
    expect(SETTINGS_INDEX.map((entry) => entry.id).filter((id) => !reached.has(id))).toEqual([])
  }, 60_000)
})

describe('SettingsView & panes (T7)', () => {

  it('shows Windows background service controls in TunPane only on Windows and supports install/repair/restart/uninstall (R4)', async () => {
    // Non-Windows (macOS): completely hidden from TunPane and settings search.
    const macBackend = createDemoBackend({ os: 'macos' })
    const macStore = createStore(macBackend)
    const macWrapper = mount(SettingsView, {
      attachTo: document.body,
      props: { compact: false },
      global: { provide: { [STORE]: macStore } },
    })
    try {
      macStore.start()
      await flushPromises()
      await macWrapper.get('[data-testid="settings-search"]').setValue('后台服务')
      expect(macWrapper.find('[data-result="win-service"]').exists()).toBe(false)
      await macWrapper.get('[data-testid="settings-search"]').setValue('')
      await macWrapper.get('[data-testid="open-tun"]').trigger('click')
      await flushPromises()
      expect(macWrapper.find('[data-testid="win-service-row"]').exists()).toBe(false)
    } finally {
      macWrapper.unmount()
      macStore.stop()
    }

    // Windows: shows service status and lifecycle buttons.
    const winBackend = createDemoBackend({ os: 'windows', winServiceState: 'needs_repair' })
    const repairSpy = vi.spyOn(winBackend, 'repairWinService')
    const restartSpy = vi.spyOn(winBackend, 'restartWinService')
    const uninstallSpy = vi.spyOn(winBackend, 'uninstallWinService')
    const installSpy = vi.spyOn(winBackend, 'installWinService')
    const winStore = createStore(winBackend)
    const winWrapper = mount(SettingsView, {
      attachTo: document.body,
      props: { compact: false },
      global: { provide: { [STORE]: winStore } },
    })
    try {
      winStore.start()
      await flushPromises()
      winStore.settingsTab.value = 'tun'
      await flushPromises()

      const row = winWrapper.get('[data-testid="win-service-row"]')
      expect(row.attributes('data-setting')).toBe('win-service')
      expect(row.text()).toContain('需要修复')
      expect(winWrapper.get('[data-testid="win-service-repair-hint"]').text()).toContain('当前服务版本为')
      expect(winWrapper.find('[data-testid="win-service-meta"]').exists()).toBe(true)

      // Policy/binary needs_repair with matching versions must not quote identical versions as a mismatch.
      winStore.winService.value = {
        ...winStore.winService.value!,
        state: 'needs_repair',
        installed_version: winStore.winService.value!.expected_version,
        detail: '服务配置校验失败，请重新修复',
      }
      await flushPromises()
      const genericRepairHint = winWrapper.get('[data-testid="win-service-repair-hint"]').text()
      expect(genericRepairHint).not.toContain('当前服务版本为')
      expect(genericRepairHint).toContain('修复服务')

      await winWrapper.get('[data-testid="win-service-repair"]').trigger('click')
      await vi.waitFor(() => {
        expect(repairSpy).toHaveBeenCalledTimes(1)
        expect(winStore.busy.winService).toBeFalsy()
        expect(winWrapper.get('[data-testid="win-service-row"]').text()).toContain('运行中')
      })

      // Healthy running state hides raw service metadata and exposes 1 primary button + overflow menu.
      expect(winWrapper.find('[data-testid="win-service-meta"]').exists()).toBe(false)
      expect(winWrapper.find('[data-testid="win-service-uninstall"]').exists()).toBe(false)
      expect(winWrapper.find('[data-testid="win-service-more"]').exists()).toBe(true)

      await winWrapper.get('[data-testid="win-service-restart"]').trigger('click')
      await vi.waitFor(() => {
        expect(restartSpy).toHaveBeenCalledTimes(1)
        expect(winStore.busy.winService).toBeFalsy()
      })

      // Uninstall lives inside the overflow menu.
      await winWrapper.get('[data-testid="win-service-more"]').trigger('click')
      await flushPromises()
      expect(winWrapper.find('[data-testid="win-service-repair"]').exists()).toBe(true)
      expect(winWrapper.find('[data-testid="win-service-refresh"]').exists()).toBe(true)
      await winWrapper.get('[data-testid="win-service-uninstall"]').trigger('click')
      await vi.waitFor(() => {
        expect(uninstallSpy).toHaveBeenCalledTimes(1)
        expect(winStore.busy.winService).toBeFalsy()
        expect(winWrapper.get('[data-testid="win-service-row"]').text()).toContain('未安装')
      })

      await winWrapper.get('[data-testid="win-service-install"]').trigger('click')
      await vi.waitFor(() => {
        expect(installSpy).toHaveBeenCalledTimes(1)
        expect(winStore.busy.winService).toBeFalsy()
        expect(winWrapper.get('[data-testid="win-service-row"]').text()).toContain('运行中')
      })
    } finally {
      winWrapper.unmount()
      winStore.stop()
    }
  })

  it('supports Wi-Fi scene automation, permission prompts, iOS On-Demand info, and LAN proxy QR code modal in NetworkPane (R5, R7)', async () => {
    // Desktop: permission denied -> request permission -> add current Wi-Fi -> toggle enabled & switch action -> LAN QR modal.
    const backend = createDemoBackend({
      os: 'macos',
      wifiCurrentSsid: 'Home-5G',
      wifiPermission: 'denied',
    })
    const permSpy = vi.spyOn(backend, 'requestWifiScenePermission')
    const store = createStore(backend)
    const wrapper = mount(SettingsView, {
      attachTo: document.body,
      props: { compact: false },
      global: { provide: { [STORE]: store } },
    })
    try {
      store.start()
      await flushPromises()
      // Wi-Fi scene automation is on the Network page.
      await wrapper.get('[data-testid="open-network"]').trigger('click')
      await flushPromises()

      // Default disabled state collapses to a single master switch row without action/permission/SSID blocks.
      expect(wrapper.find('[data-testid="wifi-scene-row"]').exists()).toBe(true)
      expect(wrapper.find('[data-testid="wifi-scene-action-row"]').exists()).toBe(false)
      expect(wrapper.find('[data-testid="wifi-scene-permission"]').exists()).toBe(false)
      expect(wrapper.find('[data-testid="wifi-scene-ssids"]').exists()).toBe(false)

      // Enable Wi-Fi scene automation to expand compact configuration & permission banner.
      await wrapper.get('[data-testid="wifi-scene-toggle"]').trigger('click')
      await flushPromises()

      // Permission denied banner + request button.
      expect(wrapper.find('[data-testid="wifi-scene-permission"]').exists()).toBe(true)
      await wrapper.get('[data-testid="wifi-scene-request-permission"]').trigger('click')
      await flushPromises()
      expect(permSpy).toHaveBeenCalledWith(true)
      expect(wrapper.find('[data-testid="wifi-scene-permission"]').exists()).toBe(false)
      expect(wrapper.get('[data-testid="wifi-current-ssid"]').text()).toContain('Home-5G')

      // Add current Wi-Fi and another manual SSID, then change action.
      await wrapper.get('[data-testid="wifi-scene-add-current"]').trigger('click')
      await flushPromises()
      expect(wrapper.find('[data-testid="wifi-ssid-item"][data-ssid="Home-5G"]').exists()).toBe(true)
      expect(wrapper.get('[data-testid="wifi-scene-active"]').text()).toContain('Home-5G')
      expect(wrapper.find('[data-testid="wifi-scene-add-current"]').exists()).toBe(false)
      await wrapper.get('[data-testid="wifi-ssid-input"]').setValue('Home-5G')
      expect(wrapper.get('[data-testid="wifi-ssid-add"]').attributes('disabled')).toBeDefined()

      await wrapper.get('[data-testid="wifi-ssid-input"]').setValue('Office-WiFi')
      await wrapper.get('[data-testid="wifi-ssid-add"]').trigger('submit')
      await flushPromises()
      expect(wrapper.find('[data-testid="wifi-ssid-item"][data-ssid="Office-WiFi"]').exists()).toBe(true)

      // Submitting via Enter while a previous save is in flight must preserve ssidDraft instead of silently dropping it.
      store.busy.wifiScene = true
      await flushPromises()
      const ssidInput = wrapper.get('[data-testid="wifi-ssid-input"]')
      await ssidInput.setValue('Pending-WiFi')
      await wrapper.get('.wifi-ssid-form').trigger('submit')
      await flushPromises()
      expect((ssidInput.element as HTMLInputElement).value).toBe('Pending-WiFi')
      delete store.busy.wifiScene
      await flushPromises()
      await wrapper.get('.wifi-ssid-form').trigger('submit')
      await flushPromises()
      expect(wrapper.find('[data-testid="wifi-ssid-item"][data-ssid="Pending-WiFi"]').exists()).toBe(true)

      await wrapper.get('[data-testid="wifi-scene-action"] [data-value="disconnect"]').trigger('click')
      await flushPromises()
      expect(store.wifiScene.value.action).toBe('disconnect')

      // Remove manual SSID.
      await wrapper.get('[data-testid="wifi-ssid-remove"][data-ssid="Office-WiFi"]').trigger('click')
      await flushPromises()
      expect(wrapper.find('[data-testid="wifi-ssid-item"][data-ssid="Office-WiFi"]').exists()).toBe(false)

      // Turning off collapses back to single row and shows saved rule count badge.
      await wrapper.get('[data-testid="wifi-scene-toggle"]').trigger('click')
      await flushPromises()
      expect(wrapper.find('[data-testid="wifi-scene-ssids"]').exists()).toBe(false)
      expect(wrapper.get('[data-testid="wifi-scene-row"]').text()).toContain('已保存 1 条规则')

      // Enable allow_lan and open LAN proxy QR code modal on the same page.
      await wrapper.get('[data-setting="allow-lan"] [role="switch"]').trigger('click')
      await vi.waitFor(() => {
        expect(wrapper.find('[data-testid="lan-qr-open"]').exists()).toBe(true)
      })
      const accessRow = wrapper.get('[data-testid="open-lan-access"]')
      expect(accessRow.get('.srow-desc').text()).toContain('无需密码')
      const copyLink = vi.spyOn(store, 'copyText').mockResolvedValue(true)
      await wrapper.get('[data-testid="lan-qr-open"]').trigger('click')
      await vi.waitFor(() => {
        expect(document.body.querySelector('[data-testid="lan-qr-modal"]')).not.toBeNull()
        expect(document.body.querySelector('[data-testid="lan-qr-svg"] svg')).not.toBeNull()
      })
      expect(document.body.querySelector('[data-testid="lan-qr-uri"]')?.textContent).toMatch(/^http:\/\/.+:\d+$/)
      document.body.querySelector<HTMLButtonElement>('[data-testid="lan-qr-copy"]')!.click()
      expect(copyLink).toHaveBeenCalledWith(document.body.querySelector('[data-testid="lan-qr-uri"]')!.textContent, expect.any(String))

      // Switch QR scheme to SOCKS5 and confirm URI updates.
      document.body.querySelector<HTMLElement>('[data-testid="lan-qr-scheme"] [data-value="socks5"]')?.click()
      await vi.waitFor(() => {
        expect(document.body.querySelector('[data-testid="lan-qr-uri"]')?.textContent).toMatch(/^socks5:\/\/.+:\d+$/)
      })
    } finally {
      wrapper.unmount()
      store.stop()
    }

    // iOS: collapsed when off; once enabled, hides desktop/Android action toggle and displays On Demand note.
    const iosBackend = createDemoBackend({ os: 'ios' })
    const iosStore = createStore(iosBackend)
    const iosWrapper = mount(SettingsView, {
      attachTo: document.body,
      props: { compact: true },
      global: { provide: { [STORE]: iosStore } },
    })
    try {
      iosStore.start()
      await flushPromises()
      await iosWrapper.get('[data-testid="open-network"]').trigger('click')
      await flushPromises()
      expect(iosWrapper.find('[data-testid="wifi-scene-ios-note"]').exists()).toBe(false)
      await iosWrapper.get('[data-testid="wifi-scene-toggle"]').trigger('click')
      await flushPromises()
      expect(iosWrapper.find('[data-testid="wifi-scene-action-row"]').exists()).toBe(false)
      expect(iosWrapper.get('[data-testid="wifi-scene-ios-note"]').text()).toContain('断开 VPN，离开后自动恢复')
    } finally {
      iosWrapper.unmount()
      iosStore.stop()
    }
  })

  it('asks before turning on the Kill Switch and mentions the Linux TUN reload (R5)', async () => {
    const backend = createDemoBackend({ os: 'linux' })
    const store = createStore(backend)
    const wrapper = mount(SettingsView, { attachTo: document.body, props: { compact: false }, global: { provide: { [STORE]: store } } })
    try {
      store.start()
      await flushPromises()
      // Desktop takeover only blocks while TUN is on, so turn it on first.
      await store.setTun(true)
      await flushPromises()
      store.openSettings('tun', 'kill-switch')
      await new Promise((resolve) => requestAnimationFrame(resolve))
      await flushPromises()
      const row = wrapper.get('[data-testid="kill-switch-setting"]')
      expect(row.attributes('data-supported')).toBe('true')
      expect(row.text()).toContain('仅在 TUN 模式接管时生效')
      const set = vi.spyOn(backend, 'setKillSwitch')
      await wrapper.get('[data-testid="kill-switch-toggle"]').trigger('click')
      await flushPromises()
      expect(set).not.toHaveBeenCalled()
      const confirm = document.body.querySelector('[data-testid="kill-switch-confirm"]')!
      expect(confirm.textContent).toContain('阻断全部网络连接')
      expect(document.body.querySelector('[data-testid="kill-switch-linux-reload"]')?.textContent).toContain('重新加载正在运行的 TUN')
      document.body.querySelector<HTMLButtonElement>('[data-testid="kill-switch-confirm-enable"]')!.click()
      await new Promise((resolve) => setTimeout(resolve, 200))
      await flushPromises()
      expect(set).toHaveBeenCalledWith(true, false)
      expect(wrapper.get('[data-testid="kill-switch-toggle"]').attributes('aria-checked')).toBe('true')
      expect(wrapper.find('[data-testid="kill-switch-lan-toggle"]').exists()).toBe(true)
      // What a safety switch still lets through stays spelled out, once.
      expect(wrapper.get('[data-testid="kill-switch-lan-setting"]').text()).toContain('阻断期间仍可访问打印机、NAS 等局域网设备')
      expect(row.text()).not.toContain('打印机')

      // Turning it off needs no confirmation.
      await wrapper.get('[data-testid="kill-switch-toggle"]').trigger('click')
      await new Promise((resolve) => setTimeout(resolve, 200))
      await flushPromises()
      expect(set).toHaveBeenLastCalledWith(false, null)
      expect(wrapper.get('[data-testid="kill-switch-toggle"]').attributes('aria-checked')).toBe('false')
    } finally {
      wrapper.unmount()
      store.stop()
    }
  })

  it('shows a failed settings save next to the pane and clears it after the next successful save (R9)', async () => {
    const backend = createDemoBackend()
    const store = createStore(backend)
    const wrapper = mount(SettingsView, { props: { compact: false }, global: { provide: { [STORE]: store } } })
    try {
      store.start()
      await flushPromises()
      store.openSettings('network')
      await flushPromises()
      expect(wrapper.find('[data-testid="settings-save-error"]').exists()).toBe(false)

      const original = backend.saveSettings.bind(backend)
      backend.saveSettings = async () => {
        throw new Error('端口 7890 已被占用')
      }
      const failed = store.saveSettings({ allow_lan: true })
      expect(store.busy.settings).toBe(true)
      await failed
      await flushPromises()
      expect(store.busy.settings).toBeFalsy()
      const error = wrapper.get('[data-testid="settings-save-error"]')
      expect(error.attributes('role')).toBe('alert')
      expect(error.text()).toContain('端口 7890 已被占用')

      backend.saveSettings = original
      await store.saveSettings({ allow_lan: false })
      await flushPromises()
      expect(wrapper.find('[data-testid="settings-save-error"]').exists()).toBe(false)

      backend.saveSettings = async () => {
        throw new Error('写入失败')
      }
      await store.saveSettings({ allow_lan: true })
      await flushPromises()
      await wrapper.get('[data-testid="settings-save-error-dismiss"]').trigger('click')
      expect(wrapper.find('[data-testid="settings-save-error"]').exists()).toBe(false)
    } finally {
      wrapper.unmount()
      store.stop()
    }
  })

  it('enforces R12 external controller LAN secret validation and copies Zashboard link in KernelPane', async () => {
    const backend = createDemoBackend({ os: 'macos' })
    const store = createStore(backend)
    const copySpy = vi.spyOn(store, 'copyText').mockResolvedValue(true)
    const wrapper = mount(SettingsView, {
      attachTo: document.body,
      props: { compact: false },
      global: { provide: { [STORE]: store } },
    })
    try {
      store.start()
      await flushPromises()
      await wrapper.get('[data-testid="open-kernel"]').trigger('click')
      await flushPromises()

      // Default off.
      expect(wrapper.find('[data-testid="external-controller-editor"]').exists()).toBe(false)
      await wrapper.get('[data-testid="external-controller-toggle"]').trigger('click')
      await vi.waitFor(() => {
        expect(wrapper.find('[data-testid="external-controller-editor"]').exists()).toBe(true)
        expect(store.busy.settings).toBeFalsy()
      })

      // Switching to 0.0.0.0 without Secret shows LAN warning and blocks saving with empty secret.
      await wrapper.get('[data-testid="external-controller-bind"] [data-value="0.0.0.0"]').trigger('click')
      await flushPromises()
      expect(wrapper.find('[data-testid="external-controller-lan-warning"]').exists()).toBe(true)
      await wrapper.get('[data-testid="external-controller-save"]').trigger('click')
      await flushPromises()
      expect(wrapper.get('[data-testid="external-controller-error"]').text()).toContain('Secret')

      // Generate secret, save, and copy Zashboard quick-connect link.
      await wrapper.get('[data-testid="external-controller-generate-secret"]').trigger('click')
      await wrapper.get('[data-testid="external-controller-save"]').trigger('click')
      await vi.waitFor(() => {
        expect(store.snapshot.value.settings.external_controller?.bind).toBe('0.0.0.0')
        expect(store.snapshot.value.settings.external_controller?.secret.length).toBeGreaterThan(0)
      })

      await wrapper.get('[data-testid="external-controller-copy-zashboard"]').trigger('click')
      expect(copySpy).toHaveBeenCalledWith(expect.stringContaining('board.zash.run.place'), expect.any(String))
    } finally {
      wrapper.unmount()
      store.stop()
    }
  })
})
