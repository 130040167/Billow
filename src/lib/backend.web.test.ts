import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import {
  createWebBackend,
  loginWebServer,
} from './backend'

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
