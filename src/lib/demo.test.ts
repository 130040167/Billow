import { afterEach, describe, expect, it, vi } from 'vitest'
import { demoOptionsFromUrl } from './backend'
import { createDemoBackend } from './demo'
import { createStore } from './store'
import { emptyKernelSettings } from './types'

afterEach(() => vi.useRealTimers())

describe('demo diagnostics that all fail', () => {
  it('is picked by ?demo=diagnostics-fail only', () => {
    expect(demoOptionsFromUrl('?demo=traffic,diagnostics-fail')).toMatchObject({ diagnostics: 'fail', traffic: 'history' })
    expect(demoOptionsFromUrl('?demo=traffic').diagnostics).toBeUndefined()
  })

  it('answers nothing over DNS, exit, services and leak checks while staying connected', async () => {
    vi.useFakeTimers()
    const backend = createDemoBackend({ diagnostics: 'fail' })
    const run = async <T>(task: Promise<T>) => {
      const settled = task.catch((error: Error) => error)
      await vi.advanceTimersByTimeAsync(4000)
      return settled
    }
    await run(backend.connect())
    expect((await backend.state(true)).connected).toBe(true)
    expect(await run(backend.dnsQuery('example.com', 'A'))).toMatchObject({ answers: [], status: null, error: expect.stringContaining('DNS 查询失败') })
    expect(await run(backend.dnsCompareQuery('example.com', 'A'))).toMatchObject({ direct: { status: null }, proxy: { status: null } })
    expect(await run(backend.exitIp())).toBeInstanceOf(Error)
    const services = await run(backend.serviceProbe(null, null))
    expect(services).toHaveLength(9)
    expect(services).toEqual(expect.not.arrayContaining([expect.not.objectContaining({ status: 'failed' })]))
    const leak = await run(backend.leakTest(null))
    expect(leak).toMatchObject({ dns: { status: 'incomplete' }, ipv6: { status: 'incomplete' }, webrtc: { status: 'incomplete' } })
  })
})

describe('T1 demo & store contracts (R6, R8, R9, R12)', () => {
  it('atomically restores all disabled rules in one call', async () => {
    const backend = createDemoBackend()
    await backend.connect()
    const initial = await backend.rules()
    const disableable = initial.rules.filter((r) => r.key).slice(0, 2)
    expect(disableable.length).toBeGreaterThanOrEqual(2)
    for (const r of disableable) {
      await backend.setRuleDisabled(r.key!, true)
    }
    const afterDisable = await backend.rules()
    expect(afterDisable.rules.filter((r) => r.disabled).length).toBe(2)

    const restored = await backend.restoreAllDisabledRules()
    expect(restored.rules.filter((r) => r.disabled)).toHaveLength(0)
  })

  it('scans installed desktop apps with cache and degrades cleanly on mobile', async () => {
    const desktop = createDemoBackend({ platform: 'desktop', os: 'macos' })
    const first = await desktop.listDesktopInstalledApps()
    expect(first.supported).toBe(true)
    expect(first.cached).toBe(false)
    expect(first.apps.some((a) => a.protected)).toBe(true)

    const second = await desktop.listDesktopInstalledApps()
    expect(second.cached).toBe(true)

    const refreshed = await desktop.listDesktopInstalledApps(true)
    expect(refreshed.cached).toBe(false)

    const android = createDemoBackend({ platform: 'android' })
    expect(await android.listDesktopInstalledApps()).toEqual({
      supported: false,
      reason: 'platform',
      cached: false,
      apps: [],
    })
  })

  it('validates visual providers, applies/removes curated packs with snapshot rollback, and rejects non-loopback empty secret', async () => {
    const backend = createDemoBackend()
    const packs = await backend.curatedRulePacks()
    expect(packs.map((p) => p.id)).toEqual(['adblock', 'ai', 'streaming', 'apple_microsoft', 'cn_direct'])

    await expect(
      backend.saveVisualProviders({
        next_rule_id: 1,
        next_proxy_id: 1,
        rule_providers: [
          {
            id: '',
            enabled: true,
            name: 'Broken',
            url: 'ftp://invalid.example/rules.yaml',
            behavior: 'domain',
            format: 'yaml',
            interval: 86400,
            policy: 'DIRECT',
            no_resolve: false,
            note: '',
          },
        ],
        proxy_providers: [],
      }),
    ).rejects.toThrow()

    const applied = await backend.applyCuratedRulePack('ai', 'PROXY', true)
    expect(applied.visual_providers.rule_providers).toHaveLength(1)

    const snaps = await backend.listSnapshots('workspace')
    const vpSnap = snaps.find((s) => s.trigger === 'visual_providers_save')
    expect(vpSnap).toBeTruthy()
    const rolled = await backend.rollbackSnapshot(vpSnap!.id)
    expect(rolled.visual_providers.rule_providers).toHaveLength(0)

    const badSettings = {
      ...emptyKernelSettings(),
      external_controller: {
        enabled: true,
        bind: '0.0.0.0',
        port: 9090,
        secret: '',
        cors_allow_origins: ['*'],
        cors_allow_private_network: true,
      },
    }
    const rejected = await backend.saveSettings(badSettings)
    expect(rejected.input_error).toContain('Secret')

    // ::1 bind is rejected to match internal controller IPv4 loopback reachability.
    const rejectedV6Loopback = await backend.saveSettings({
      ...emptyKernelSettings(),
      external_controller: {
        enabled: true,
        bind: '::1',
        port: 9090,
        secret: 'tok',
        cors_allow_origins: ['*'],
        cors_allow_private_network: true,
      },
    })
    expect(rejectedV6Loopback.input_error).toContain('127.0.0.1')

    // classical + mrs is rejected with clear error.
    await expect(
      backend.saveVisualProviders({
        next_rule_id: 1,
        next_proxy_id: 1,
        rule_providers: [
          {
            id: '',
            enabled: true,
            name: 'bad-classical-mrs',
            url: 'https://example.com/bad.mrs',
            behavior: 'classical',
            format: 'mrs',
            interval: 86400,
            policy: 'DIRECT',
            no_resolve: false,
            pack_id: null,
            note: '',
          },
        ],
        proxy_providers: [],
      }),
    ).rejects.toThrow(/MRS.*classical|classical.*MRS/i)

    // Backup export -> inspect -> restore preserves visual_providers and visual_provider_count.
    await backend.applyCuratedRulePack('ai', 'PROXY', true)
    await backend.setWebdav('https://dav.example.com/billow/', 'demo', 'secret')
    expect((await backend.testWebdav()).available).toBe(true)
    const remoteName = await backend.uploadBackup()
    const detail = await backend.inspectRemoteBackup(remoteName)
    expect(detail.visual_provider_count).toBe(1)

    const afterRemovePack = await backend.applyCuratedRulePack('ai', 'PROXY', false)
    expect(afterRemovePack.visual_providers.rule_providers).toHaveLength(0)

    const diff = await backend.diffRemoteBackup(remoteName)
    const vrCategory = diff.categories.find((c) => c.category === 'visual_rules')
    expect(vrCategory?.changed).toBe(true)

    const restoredBackup = await backend.restoreRemoteBackup(remoteName)
    expect(restoredBackup.visual_providers.rule_providers).toHaveLength(1)
    expect(restoredBackup.visual_providers.rule_providers[0]?.name).toBe('billow-pack-ai')
  })

  it('store.ensureNodeProbe enables node_probe once and short-circuits when already enabled', async () => {
    const backend = createDemoBackend()
    const spy = vi.spyOn(backend, 'saveSettings')
    const store = createStore(backend)
    await store.start()
    expect(store.snapshot.value.settings.node_probe).toBe(false)

    expect(await store.ensureNodeProbe()).toBe(true)
    expect(store.snapshot.value.settings.node_probe).toBe(true)
    expect(spy).toHaveBeenCalledTimes(1)

    // Calling again when already enabled is a no-op.
    expect(await store.ensureNodeProbe()).toBe(true)
    expect(spy).toHaveBeenCalledTimes(1)
  })

  it('supports R10 tcping/fallback delay_kind, batch bandwidth queue + cancel, and R11 multi-rule wifi scene in demo/store', async () => {
    const backend = createDemoBackend({ wifiCurrentSsid: 'OfficeWiFi', wifiPermission: 'granted' })
    const store = createStore(backend)
    await store.start()
    await store.connect()
    await store.ensureNodeProbe()

    // 1) TCPing test mode emits delay_kind = 'tcping' on node-test events and snapshot items.
    await store.saveSettings({
      test_mode: 'tcping',
      test_concurrency: 8,
      group_test_urls: { '节点选择': 'https://custom.example/204' },
    })
    expect(store.snapshot.value.settings.test_mode).toBe('tcping')
    expect(store.snapshot.value.settings.test_concurrency).toBe(8)
    expect(store.snapshot.value.settings.group_test_urls).toEqual({ '节点选择': 'https://custom.example/204' })

    const seenKinds: string[] = []
    const offNodeTest = await backend.onNodeTest((ev) => {
      if (ev.delay_kind) seenKinds.push(ev.delay_kind)
    })
    const tested = await backend.testAll()
    offNodeTest()
    expect(seenKinds.length).toBeGreaterThan(0)
    expect(seenKinds.every((k) => k === 'tcping')).toBe(true)
    const testedNodes = tested.node_catalog.flatMap((g) => g.nodes).filter((n) => n.delay_ms !== null)
    expect(testedNodes.some((n) => n.delay_kind === 'tcping')).toBe(true)

    // 2) Batch bandwidth queue via store streams progress and returns results sorted by avg_bps desc.
    const progressEvents: { completed: number; total: number; done: boolean }[] = []
    const offBatch = store.onBandwidthBatchProgress((ev) => {
      progressEvents.push({ completed: ev.completed, total: ev.total, done: ev.done })
    })
    const batchRes = await store.bandwidthTestBatch({
      nodes: ['香港 01', '日本 01', '新加坡 01'],
      maxBytes: 2 * 1024 * 1024,
      maxTotalBytes: 20 * 1024 * 1024,
    })
    offBatch()
    expect(batchRes.total).toBe(3)
    expect(batchRes.completed).toBe(3)
    expect(batchRes.cancelled).toBe(false)
    expect(batchRes.items[0]!.avg_bps).toBeGreaterThanOrEqual(batchRes.items[1]!.avg_bps)
    expect(batchRes.items[1]!.avg_bps).toBeGreaterThanOrEqual(batchRes.items[2]!.avg_bps)
    expect(progressEvents.some((e) => e.done)).toBe(true)

    // 3) R11 multi-rule Wi-Fi scene switches mode & group node on matching SSID and restores on disable/unmatch.
    const status = await store.saveWifiSceneSettings({
      enabled: true,
      trusted_ssids: [],
      action: 'direct',
      rules: [
        {
          id: 'office-rule',
          name: '公司规则',
          enabled: true,
          condition: 'wifi_ssid',
          ssids: ['OfficeWiFi'],
          actions: {
            mode: 'global',
            node_selections: [{ group: '节点选择', node: '日本 01' }],
            disconnect: false,
          },
        },
      ],
    })
    expect(status?.active).toBe(true)
    expect(status?.active_rule_id).toBe('office-rule')
    expect(status?.active_rule_name).toBe('公司规则')
    expect(status?.trusted_ssids).toEqual(['OfficeWiFi'])
    expect(status?.capabilities?.background_full_actions).toBe(true)
    expect(store.snapshot.value.mode).toBe('global')

    // Deleting the last rule by passing explicit `rules: []` while spreading stale
    // `trusted_ssids` must NOT resurrect `legacy-trusted-wifi`, and must restore prior mode.
    const cleared = await store.saveWifiSceneSettings({
      enabled: true,
      trusted_ssids: status?.trusted_ssids ?? ['OfficeWiFi'],
      action: 'direct',
      rules: [],
    })
    expect(cleared?.rules).toEqual([])
    expect(cleared?.trusted_ssids).toEqual([])
    expect(cleared?.active).toBe(false)
    expect(store.snapshot.value.mode).toBe('rule')
    store.stop()
  })
})

describe('demo scenarios for node retests, unused groups and custom rule hits (R8–R10)', () => {
  const connected = async (options?: Parameters<typeof createDemoBackend>[0]) => {
    vi.useFakeTimers()
    const backend = createDemoBackend(options)
    const connecting = backend.connect()
    await vi.advanceTimersByTimeAsync(700)
    await connecting
    return backend
  }
  const groupNodes = async (backend: ReturnType<typeof createDemoBackend>, group: string) =>
    (await backend.state()).node_catalog.find((item) => item.name === group)!.nodes

  it('reads the scenarios from the URL', () => {
    expect(demoOptionsFromUrl('?demo=test-flaky,custom-rule')).toMatchObject({ nodeTest: 'flaky', customRule: true })
    expect(demoOptionsFromUrl('?demo=test-timeout')).toMatchObject({ nodeTest: 'timeout', customRule: false })
    expect(demoOptionsFromUrl('?demo=1').nodeTest).toBeUndefined()
  })

  it('keeps first failures pending and reports every node once', async () => {
    const backend = await connected({ nodeTest: 'flaky' })
    const events: { node: string; failed: boolean; tested: number; total: number }[] = []
    await backend.onNodeTest((event) => events.push(event))
    const running = backend.testAll()
    await vi.runAllTimersAsync()
    await running

    expect(new Set(events.map((event) => event.node)).size).toBe(events.length)
    expect(events.map((event) => event.tested)).toEqual(events.map((_, index) => index + 1))
    expect(events.at(-1)!.tested).toBe(events[0]!.total)
    // Whatever fails for good is only known after the retest.
    const firstFailure = events.findIndex((event) => event.failed)
    expect(firstFailure).toBeGreaterThan(events.length / 2)
    expect(events.filter((event) => !event.failed).length).toBeGreaterThan(events.length / 2)
  })

  it('stops during the retest without another event', async () => {
    const backend = await connected({ nodeTest: 'flaky' })
    const events: { tested: number; total: number }[] = []
    await backend.onNodeTest((event) => events.push(event))
    const running = backend.testAll()
    await vi.advanceTimersByTimeAsync(70 * (await groupNodes(backend, '自动选择')).length)
    const seen = events.length
    expect(await backend.cancelNodeTest()).toBe(true)
    await vi.runAllTimersAsync()
    await running
    expect(events).toHaveLength(seen)
    expect(seen).toBeLessThan(events[0]!.total)
  })

  it('fails every node in the timeout scenario', async () => {
    const backend = await connected({ nodeTest: 'timeout' })
    const running = backend.testAll()
    await vi.runAllTimersAsync()
    await running
    expect((await groupNodes(backend, '自动选择')).every((node) => node.failed)).toBe(true)
  })

  it('knows the groups that no rule leads to', async () => {
    const backend = await connected()
    expect(await backend.groupUsage('节点选择')).toBe('used')
    expect(await backend.groupUsage('故障转移')).toBe('unused')
    expect(await backend.groupUsage('没有这个组')).toBe('unknown')
    const switching = backend.setMode('global')
    await vi.advanceTimersByTimeAsync(700)
    await switching
    expect(await backend.groupUsage('故障转移')).toBe('unknown')
  })

  it('offers a connection that a custom rule decided', async () => {
    const backend = await connected({ customRule: true })
    const rows = (await backend.state()).connections
    const hit = rows.find((row) => row.host === 'api.github.com')!
    expect(hit).toMatchObject({ rule: 'DomainSuffix', rule_payload: 'github.com' })
    const trace = (row: typeof hit) =>
      backend.matchCustomRule({ rule: row.rule, rule_payload: row.rule_payload, policy: row.chains.at(-1) })
    expect(await trace(hit)).toBe('vr1')
    expect(await backend.matchCustomRule({ rule: 'DomainSuffix', rule_payload: 'github.com', policy: 'DIRECT' })).toBeNull()
    expect(await backend.matchCustomRule({ rule: 'Match', rule_payload: '' })).toBeNull()
  })
})
