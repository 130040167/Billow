import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import {
  createWebBackend,
  hasUrlDemoOverride,
  loginWebServer,
  logoutWebServer,
  normalizeNodeTest,
  probeWebServer,
  WebAuthError,
} from './backend'
import type { GeoUpdate } from './geo'

class FakeEventSource {
  static instances: FakeEventSource[] = []

  readonly url: string
  readonly init: EventSourceInit | undefined
  closed = false
  private readonly listeners = new Map<string, Set<EventListener>>()

  constructor(url: string, init?: EventSourceInit) {
    this.url = url
    this.init = init
    FakeEventSource.instances.push(this)
  }

  addEventListener(type: string, listener: EventListener) {
    let set = this.listeners.get(type)
    if (!set) {
      set = new Set()
      this.listeners.set(type, set)
    }
    set.add(listener)
  }

  removeEventListener(type: string, listener: EventListener) {
    const set = this.listeners.get(type)
    if (!set) return
    set.delete(listener)
    if (set.size === 0) this.listeners.delete(type)
  }

  emit(type: string, payload: unknown) {
    const data = typeof payload === 'string' ? payload : JSON.stringify(payload)
    const event = { type, data } as unknown as Event
    for (const fn of Array.from(this.listeners.get(type) ?? [])) {
      fn(event)
    }
  }

  listenerCount(type: string): number {
    return this.listeners.get(type)?.size ?? 0
  }

  close() {
    this.closed = true
  }
}

function jsonResponse(body: unknown, status = 200): Response {
  const text = body === undefined ? '' : JSON.stringify(body)
  return {
    ok: status >= 200 && status < 300,
    status,
    text: async () => text,
    json: async () => body,
  } as unknown as Response
}

const originalFetch = globalThis.fetch
const originalEventSource = globalThis.EventSource

function setSearch(search: string) {
  window.history.replaceState({}, '', search ? `/${search}` : '/')
}

beforeEach(() => {
  FakeEventSource.instances = []
  setSearch('')
  delete (window as unknown as Record<string, unknown>).__TAURI_INTERNALS__
  vi.stubGlobal('EventSource', FakeEventSource as unknown as typeof EventSource)
})

afterEach(() => {
  setSearch('')
  delete (window as unknown as Record<string, unknown>).__TAURI_INTERNALS__
  vi.stubGlobal('fetch', originalFetch)
  vi.stubGlobal('EventSource', originalEventSource)
  vi.restoreAllMocks()
})

describe('probeWebServer', () => {
  it('returns parsed server status when GET /api/auth/status responds with mode server', async () => {
    const fetchMock = vi.fn(async () =>
      jsonResponse({
        mode: 'server',
        auth_required: true,
        authenticated: false,
        version: '0.9.0',
        edition: 'rust',
        listen: '0.0.0.0:9090',
        host_os: 'linux',
        host_arch: 'aarch64',
      }),
    )
    vi.stubGlobal('fetch', fetchMock)

    const status = await probeWebServer()
    expect(status).toEqual({
      mode: 'server',
      auth_required: true,
      authenticated: false,
      version: '0.9.0',
      edition: 'rust',
      listen: '0.0.0.0:9090',
      host_os: 'linux',
      host_arch: 'aarch64',
    })
    expect(fetchMock).toHaveBeenCalledTimes(1)
    expect(fetchMock).toHaveBeenCalledWith(
      '/api/auth/status',
      expect.objectContaining({
        method: 'GET',
        credentials: 'same-origin',
      }),
    )
  })

  it('returns null when server responds with non-200, non-server mode, or network error', async () => {
    vi.stubGlobal('fetch', vi.fn(async () => jsonResponse({ error: 'not found' }, 404)))
    expect(await probeWebServer()).toBeNull()

    vi.stubGlobal('fetch', vi.fn(async () => jsonResponse({ mode: 'desktop' }, 200)))
    expect(await probeWebServer()).toBeNull()

    vi.stubGlobal('fetch', vi.fn(async () => { throw new TypeError('Failed to fetch') }))
    expect(await probeWebServer()).toBeNull()
  })

  it('never probes inside Tauri or when ?demo= / ?platform= URL flags are present', async () => {
    const fetchMock = vi.fn(async () => jsonResponse({ mode: 'server' }))
    vi.stubGlobal('fetch', fetchMock)

    ;(window as unknown as Record<string, unknown>).__TAURI_INTERNALS__ = {}
    expect(await probeWebServer()).toBeNull()
    expect(fetchMock).not.toHaveBeenCalled()
    delete (window as unknown as Record<string, unknown>).__TAURI_INTERNALS__

    setSearch('?demo=android')
    expect(hasUrlDemoOverride()).toBe(true)
    expect(await probeWebServer()).toBeNull()
    expect(fetchMock).not.toHaveBeenCalled()

    setSearch('?platform=macos')
    expect(hasUrlDemoOverride()).toBe(true)
    expect(await probeWebServer()).toBeNull()
    expect(fetchMock).not.toHaveBeenCalled()
  })
})

describe('loginWebServer & logoutWebServer', () => {
  it('posts credentials to /api/auth/login and resolves on 200 authenticated', async () => {
    const fetchMock = vi.fn(async () => jsonResponse({ authenticated: true }))
    vi.stubGlobal('fetch', fetchMock)

    await expect(loginWebServer('top-secret')).resolves.toBeUndefined()
    expect(fetchMock).toHaveBeenCalledWith(
      '/api/auth/login',
      expect.objectContaining({
        method: 'POST',
        credentials: 'same-origin',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ secret: 'top-secret' }),
      }),
    )
  })

  it('throws WebAuthError with HTTP status on 401 and 429 login failures', async () => {
    vi.stubGlobal('fetch', vi.fn(async () => jsonResponse({ error: 'invalid secret' }, 401)))
    await expect(loginWebServer('wrong')).rejects.toMatchObject({
      name: 'WebAuthError',
      status: 401,
      message: 'invalid secret',
    })

    vi.stubGlobal('fetch', vi.fn(async () => jsonResponse({ error: 'rate limited' }, 429)))
    await expect(loginWebServer('wrong')).rejects.toBeInstanceOf(WebAuthError)
    await expect(loginWebServer('wrong')).rejects.toMatchObject({
      status: 429,
      message: 'rate limited',
    })
  })

  it('posts to /api/auth/logout with same-origin credentials', async () => {
    const fetchMock = vi.fn(async () => jsonResponse({ authenticated: false }))
    vi.stubGlobal('fetch', fetchMock)

    await expect(logoutWebServer()).resolves.toBeUndefined()
    expect(fetchMock).toHaveBeenCalledWith(
      '/api/auth/logout',
      expect.objectContaining({
        method: 'POST',
        credentials: 'same-origin',
      }),
    )
  })
})

describe('createWebBackend', () => {
  it('posts RPC commands to /api/rpc/<cmd> and normalizes responses', async () => {
    const fetchMock = vi.fn(async (url: string) => {
      if (url === '/api/rpc/shell_state') {
        return jsonResponse({
          theme: 'dark',
          palette: 'teal',
          last_entry: 'proxies',
          language: 'en',
          locale: 'en',
          favorite_nodes: { Proxy: ['HK-01'] },
          home_pinned_groups: ['Proxy'],
          server_mode: true,
        })
      }
      if (url === '/api/rpc/set_outbound_mode') {
        return jsonResponse({ mode: 'global', connected: true, profiles: [] })
      }
      return jsonResponse({})
    })
    vi.stubGlobal('fetch', fetchMock)

    const backend = createWebBackend()
    expect(backend.live).toBe(true)

    const shell = await backend.shell()
    expect(shell).toMatchObject({
      theme: 'dark',
      palette: 'teal',
      last_entry: 'proxies',
      language: 'en',
      locale: 'en',
      server_mode: true,
    })
    expect(fetchMock).toHaveBeenCalledWith(
      '/api/rpc/shell_state',
      expect.objectContaining({
        method: 'POST',
        credentials: 'same-origin',
        body: '{}',
      }),
    )

    const snap = await backend.setMode('global')
    expect(snap.mode).toBe('global')
    expect(fetchMock).toHaveBeenCalledWith(
      '/api/rpc/set_outbound_mode',
      expect.objectContaining({
        method: 'POST',
        credentials: 'same-origin',
        body: JSON.stringify({ mode: 'global' }),
      }),
    )
  })

  it('triggers onUnauthorized on 401 and propagates non-401 server errors without triggering it', async () => {
    const onUnauthorized = vi.fn()
    const fetchMock = vi
      .fn()
      .mockResolvedValueOnce(jsonResponse({ error: 'unauthorized' }, 401))
      .mockResolvedValueOnce(jsonResponse({ error: 'kernel binary missing' }, 500))
    vi.stubGlobal('fetch', fetchMock)

    const backend = createWebBackend({ onUnauthorized })

    await expect(backend.shell()).rejects.toMatchObject({
      name: 'WebAuthError',
      status: 401,
      message: 'unauthorized',
    })
    expect(onUnauthorized).toHaveBeenCalledTimes(1)

    await expect(backend.connect()).rejects.toThrow('kernel binary missing')
    expect(onUnauthorized).toHaveBeenCalledTimes(1)
  })

  it('sends the speed test options and reads the three phases back', async () => {
    const fetchMock = vi.fn(async (_url: string, _init?: RequestInit) =>
      jsonResponse({
        url: 'https://speed.cloudflare.com/__down?bytes=7',
        bytes_received: 7,
        stop_reason: 'max_bytes',
        upload_error: 'http_500',
        idle_latency_ms: 12.5,
        total_bytes: 9,
      }),
    )
    vi.stubGlobal('fetch', fetchMock)
    const result = await createWebBackend().bandwidthTest({ sourceId: 'cloudflare', downloadOnly: true, maxBytes: 7 })
    expect(result).toMatchObject({ bytes_received: 7, upload: null, upload_error: 'http_500', idle_latency_ms: 12.5, jitter_ms: null })
    const [url, init] = fetchMock.mock.calls[0]!
    expect(url).toBe('/api/rpc/bandwidth_test')
    expect(JSON.parse(String(init!.body))).toMatchObject({ sourceId: 'cloudflare', downloadOnly: true, maxBytes: 7 })
  })

  it('names the speed test in both the start and the cancel request', async () => {
    const fetchMock = vi.fn(async (_url: string, _init?: RequestInit) => jsonResponse(true))
    vi.stubGlobal('fetch', fetchMock)
    const backend = createWebBackend()
    await backend.bandwidthTest({ runId: 1, testId: 'tab-a' })
    await backend.cancelBandwidthTest('tab-a')
    const sent = fetchMock.mock.calls.map(([url, init]) => [url, JSON.parse(String(init!.body))])
    expect(sent[0]).toEqual(['/api/rpc/bandwidth_test', expect.objectContaining({ runId: 1, testId: 'tab-a' })])
    expect(sent[1]).toEqual(['/api/rpc/cancel_bandwidth_test', { testId: 'tab-a' }])
  })

  it('multiplexes one ref-counted EventSource across SSE listeners and closes on last unsubscribe', async () => {
    const backend = createWebBackend()
    const snapshots: unknown[] = []
    const bwEvents: unknown[] = []
    const trayTargets: string[] = []

    const unsubChange = await backend.onChange((snap) => snapshots.push(snap))
    const unsubBw = await backend.onBandwidthTestProgress!((ev) => bwEvents.push(ev))
    const unsubTray = await backend.onTrayNavigate!((target) => trayTargets.push(target))

    expect(FakeEventSource.instances).toHaveLength(1)
    const es = FakeEventSource.instances[0]!
    expect(es.url).toBe('/api/events')
    expect(es.init).toEqual({ withCredentials: true })
    expect(es.closed).toBe(false)

    es.emit('profile-changed', { mode: 'rule', connected: true, profiles: [] })
    es.emit('bandwidth-test-progress', {
      run_id: 7,
      test_id: 'tab-a',
      node: 'HK-01',
      url: 'https://speed.cloudflare.com/__down',
      bytes_received: 1_048_576,
      max_bytes: 10_485_760,
      elapsed_ms: 500,
      max_duration_ms: 15_000,
      current_bps: 2_000_000,
      avg_bps: 1_800_000,
      peak_bps: 2_200_000,
      done: false,
      stop_reason: null,
    })
    es.emit('tray-navigate', JSON.stringify('logs'))

    expect(snapshots).toHaveLength(1)
    expect((snapshots[0] as { connected: boolean }).connected).toBe(true)
    expect(bwEvents).toHaveLength(1)
    expect((bwEvents[0] as { run_id: number; bytes_received: number })).toMatchObject({
      run_id: 7,
      test_id: 'tab-a',
      bytes_received: 1_048_576,
    })
    expect(trayTargets).toEqual(['logs'])

    unsubChange()
    expect(es.closed).toBe(false)
    expect(es.listenerCount('profile-changed')).toBe(0)

    unsubBw()
    expect(es.closed).toBe(false)

    // Idempotent extra unsubscribe does not break ref count.
    unsubBw()
    expect(es.closed).toBe(false)

    unsubTray()
    expect(es.closed).toBe(true)

    // Subscribing again opens a fresh EventSource.
    const unsubAgain = await backend.onChange(() => undefined)
    expect(FakeEventSource.instances).toHaveLength(2)
    expect(FakeEventSource.instances[1]!.closed).toBe(false)
    unsubAgain()
    expect(FakeEventSource.instances[1]!.closed).toBe(true)
  })

  it('forwards geo-update SSE events during upgradeGeo and cleans up when done', async () => {
    let resolveRpc!: (value: Response) => void
    const fetchMock = vi.fn(
      () =>
        new Promise<Response>((resolve) => {
          resolveRpc = resolve
        }),
    )
    vi.stubGlobal('fetch', fetchMock)

    const backend = createWebBackend()
    const updates: GeoUpdate[] = []
    const promise = backend.upgradeGeo(['geoip', 'geosite'], true, (item) => updates.push(item))

    // Wait a microtask so `listen('geo-update')` finishes before emitting.
    await Promise.resolve()
    expect(FakeEventSource.instances).toHaveLength(1)
    const es = FakeEventSource.instances[0]!

    const progressEvent: GeoUpdate = {
      file: {
        key: 'geoip',
        label: 'GeoIP',
        file: 'geoip.dat',
        exists: true,
        size: 4096,
        modified_ms: 1_700_000_000_000,
      },
      mirror: 'jsdelivr',
      error: null,
      sync: 'synced',
    }
    es.emit('geo-update', progressEvent)
    expect(updates).toEqual([progressEvent])

    resolveRpc(jsonResponse({ files: [progressEvent.file], results: [progressEvent], activation_failed: false }))
    const batch = await promise
    expect(batch).toEqual({ files: [progressEvent.file], results: [progressEvent], activation_failed: false })
    expect(fetchMock).toHaveBeenCalledWith(
      '/api/rpc/upgrade_geo',
      expect.objectContaining({
        method: 'POST',
        credentials: 'same-origin',
        body: JSON.stringify({ keys: ['geoip', 'geosite'], jsdelivrOnce: true }),
      }),
    )
    expect(es.closed).toBe(true)
  })
})

describe('traffic RPCs on billow-server', () => {
  it('posts the detail request and normalizes the shared view', async () => {
    const fetchMock = vi.fn(async (_url: string, _init?: RequestInit) =>
      jsonResponse({ enabled: true, kind: 'domain', name: 'a.com', links_since: '2026-12-20', folded_kinds: ['domain'], upload: 1, daily: [], apps: [{ name: 'curl', upload: 1 }] }),
    )
    vi.stubGlobal('fetch', fetchMock)
    const view = await createWebBackend().trafficDetail('domain', 'a.com', '2026-12-19')
    const [url, init] = fetchMock.mock.calls[0]!
    expect(url).toBe('/api/rpc/traffic_detail')
    expect(JSON.parse(String(init?.body))).toEqual({ kind: 'domain', name: 'a.com', from: '2026-12-19', to: null })
    expect(view).toMatchObject({ kind: 'domain', links_since: '2026-12-20', folded_kinds: ['domain'], download: 0, nodes: [] })
    expect(view.apps[0]).toEqual({ name: 'curl', upload: 1, download: 0, proxy: 0, direct: 0 })
  })

  it('wires T1 RPCs (restore_all_disabled_rules, list_desktop_installed_apps, visual providers, curated packs)', async () => {
    const fetchMock = vi
      .fn()
      .mockResolvedValueOnce(jsonResponse({ rules: [], error: null }))
      .mockResolvedValueOnce(
        jsonResponse({
          supported: true,
          cached: false,
          apps: [{ name: 'Firefox', process_name: 'firefox', path: '/usr/bin/firefox', protected: false }],
        }),
      )
      .mockResolvedValueOnce(
        jsonResponse([
          {
            id: 'ai',
            name: 'AI 服务',
            default_policy: 'PROXY',
            providers: [{ name: 'billow-pack-ai', url: 'https://example.com/ai.mrs', behavior: 'domain', format: 'mrs' }],
          },
        ]),
      )
      .mockResolvedValueOnce(jsonResponse({ profiles: [], visual_providers: { next_rule_id: 2, next_proxy_id: 1, rule_providers: [], proxy_providers: [] } }))
      .mockResolvedValueOnce(jsonResponse({ profiles: [], visual_providers: { next_rule_id: 2, next_proxy_id: 1, rule_providers: [{ id: 'vrp1', name: 'billow-pack-ai', url: 'https://example.com/ai.mrs', behavior: 'domain', format: 'mrs', policy: 'PROXY', pack_id: 'ai' }], proxy_providers: [] } }))
    vi.stubGlobal('fetch', fetchMock)

    const backend = createWebBackend()
    const restored = await backend.restoreAllDisabledRules()
    expect(restored).toEqual({ rules: [], disabled: [], error: null })

    const apps = await backend.listDesktopInstalledApps(true)
    expect(apps).toMatchObject({ supported: true, cached: false, apps: [{ name: 'Firefox', process_name: 'firefox' }] })

    const packs = await backend.curatedRulePacks()
    expect(packs).toHaveLength(1)
    expect(packs[0]?.id).toBe('ai')

    await backend.saveVisualProviders({ next_rule_id: 1, next_proxy_id: 1, rule_providers: [], proxy_providers: [] })
    const applied = await backend.applyCuratedRulePack('ai', 'PROXY', true)
    expect(applied.visual_providers.rule_providers).toHaveLength(1)

    const calls = fetchMock.mock.calls.map(([url, init]) => [url, JSON.parse(String(init?.body))])
    expect(calls).toEqual([
      ['/api/rpc/restore_all_disabled_rules', {}],
      ['/api/rpc/list_desktop_installed_apps', { forceRefresh: true }],
      ['/api/rpc/curated_rule_packs', {}],
      ['/api/rpc/save_visual_providers', { state: { next_rule_id: 1, next_proxy_id: 1, rule_providers: [], proxy_providers: [] } }],
      ['/api/rpc/apply_curated_rule_pack', { packId: 'ai', policy: 'PROXY', enabled: true }],
    ])

    // Web mode readSystemClipboard never leaks remote server clipboard.
    expect(await backend.readSystemClipboard()).toBe('')
    expect(fetchMock).toHaveBeenCalledTimes(5)

    // normalizeBackupDetail preserves visual_provider_count across web RPC.
    fetchMock.mockResolvedValueOnce(
      jsonResponse({
        name: 'billow-backup.json',
        encrypted: false,
        app_version: '0.1.91',
        platform: 'linux',
        device: 'srv',
        created_ms: 1_700_000_000_000,
        size: 1024,
        profiles: [],
        override_count: 1,
        visual_rule_count: 2,
        visual_provider_count: 3,
        custom_node_count: 4,
      }),
    )
    const detail = await backend.inspectBackupText('{}')
    expect(detail).toMatchObject({
      override_count: 1,
      visual_rule_count: 2,
      visual_provider_count: 3,
      custom_node_count: 4,
    })
  })

  it('wires R10 batch bandwidth RPCs, SSE progress, and node-test delay_kind normalization', async () => {
    const fetchMock = vi
      .fn()
      .mockResolvedValueOnce(
        jsonResponse({
          batch_id: 'batch-1',
          url: 'https://speed.cloudflare.com/__down',
          total: 2,
          completed: 2,
          total_bytes: 4_000_000,
          cancelled: false,
          budget_exhausted: false,
          items: [
            { node: 'JP-01', status: 'done', avg_bps: 12_000_000, peak_bps: 15_000_000, bytes_received: 2_000_000, elapsed_ms: 160 },
            { node: 'HK-01', status: 'done', avg_bps: 8_000_000, peak_bps: 9_000_000, bytes_received: 2_000_000, elapsed_ms: 250 },
          ],
        }),
      )
      .mockResolvedValueOnce(jsonResponse(true))
    vi.stubGlobal('fetch', fetchMock)

    const backend = createWebBackend()
    const batchEvents: unknown[] = []
    const unsub = await backend.onBandwidthBatchProgress!((ev) => batchEvents.push(ev))
    const es = FakeEventSource.instances[FakeEventSource.instances.length - 1]!
    es.emit('bandwidth-batch-progress', {
      run_id: 5,
      batch_id: 'batch-1',
      completed: 1,
      total: 2,
      current_node: 'JP-01',
      current_bps: 12_000_000,
      total_bytes: 2_000_000,
      max_total_bytes: 200_000_000,
      done: false,
      cancelled: false,
    })
    expect(batchEvents).toHaveLength(1)
    expect(batchEvents[0]).toMatchObject({ batch_id: 'batch-1', current_node: 'JP-01', completed: 1, total: 2 })

    const res = await backend.bandwidthTestBatch!({
      nodes: ['HK-01', 'JP-01'],
      batchId: 'batch-1',
      maxBytes: 2_000_000,
      maxTotalBytes: 20_000_000,
    })
    expect(res.items.map((i) => i.node)).toEqual(['JP-01', 'HK-01'])
    expect(await backend.cancelBandwidthTestBatch!('batch-1')).toBe(true)
    unsub()

    const calls = fetchMock.mock.calls.map(([url, init]) => [url, JSON.parse(String(init?.body))])
    expect(calls[0]).toEqual([
      '/api/rpc/bandwidth_test_batch',
      expect.objectContaining({
        nodes: ['HK-01', 'JP-01'],
        batchId: 'batch-1',
        maxBytes: 2_000_000,
        maxTotalBytes: 20_000_000,
      }),
    ])
    expect(calls[1]).toEqual(['/api/rpc/cancel_bandwidth_test_batch', { batchId: 'batch-1' }])

    expect(normalizeNodeTest({ node: 'HK-01', delay: 38, failed: false, tested: 1, total: 2, delay_kind: 'tcping' })).toMatchObject({
      node: 'HK-01',
      delay: 38,
      delay_kind: 'tcping',
    })
    expect(normalizeNodeTest({ node: 'HK-01', delay: null, failed: true, tested: 2, total: 2, delay_kind: 'tcping' }).delay_kind).toBeUndefined()
  })
})

describe('group usage and custom rule RPCs on billow-server (R9, R10)', () => {
  beforeEach(() => vi.stubGlobal('EventSource', FakeEventSource))
  afterEach(() => {
    vi.unstubAllGlobals()
    globalThis.fetch = originalFetch
  })

  it('sends the argument names of the server and normalizes the answers', async () => {
    const answers: unknown[] = ['unused', 'surprise', 'vr1', null]
    const calls: [string, unknown][] = []
    globalThis.fetch = vi.fn(async (url: RequestInfo | URL, init?: RequestInit) => {
      calls.push([String(url), JSON.parse(String(init?.body))])
      return jsonResponse(answers.shift())
    }) as typeof fetch
    const backend = createWebBackend()

    expect(await backend.groupUsage('Proxy')).toBe('unused')
    expect(await backend.groupUsage('Proxy')).toBe('unknown')
    expect(await backend.matchCustomRule({ rule: 'DomainSuffix', rule_payload: 'a.com', policy: 'Proxy' })).toBe('vr1')
    expect(await backend.matchCustomRule({ rule: 'Match', rule_payload: '' })).toBeNull()
    expect(calls).toEqual([
      ['/api/rpc/group_usage', { group: 'Proxy' }],
      ['/api/rpc/group_usage', { group: 'Proxy' }],
      ['/api/rpc/match_custom_rule', { rule: 'DomainSuffix', rulePayload: 'a.com', policy: 'Proxy' }],
      ['/api/rpc/match_custom_rule', { rule: 'Match', rulePayload: '', policy: null }],
    ])
  })
})
