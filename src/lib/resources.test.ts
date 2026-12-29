import { flushPromises } from '@vue/test-utils'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { createDemoBackend } from './demo'
import { createUpdateGate, isInlineSet, useResources, type CustomSets } from './resources'
import { createStore, type Store } from './store'

const stores: Store[] = []

afterEach(() => {
  stores.splice(0).forEach((store) => store.stop())
  localStorage.clear()
  vi.restoreAllMocks()
})

async function setup() {
  const backend = createDemoBackend()
  const store = createStore(backend)
  stores.push(store)
  store.start()
  await flushPromises()
  await store.connect()
  const resources = useResources(store)
  const close = resources.view()
  await vi.waitFor(() => expect(resources.rows.value.length).toBeGreaterThan(0))
  await resources.loadGeo()
  return { backend, store, resources, close }
}

/** Calls that finish when the test says so. */
function held() {
  const open: { name: string; finish: () => void; fail: (reason: string) => void }[] = []
  return {
    open,
    names: () => open.map((item) => item.name),
    call: (name: string) =>
      new Promise<void>((resolve, reject) => {
        const leave = () => open.splice(open.findIndex((item) => item.name === name), 1)
        open.push({
          name,
          finish: () => { leave(); resolve() },
          fail: (reason) => { leave(); reject(new Error(reason)) },
        })
      }),
  }
}

const ruleSet = (patch: Partial<CustomSets['rule']> = {}): CustomSets['rule'] => ({
  id: '', enabled: true, name: 'mine', url: 'https://example.com/mine.mrs', behavior: 'domain', format: 'mrs',
  interval: 86400, policy: 'DIRECT', no_resolve: false, pack_id: null, note: '', ...patch,
})
const proxySet = (patch: Partial<CustomSets['proxy']> = {}): CustomSets['proxy'] => ({
  id: '', enabled: true, name: 'backup', url: 'https://example.com/backup.yaml', interval: 3600,
  health_check_enable: true, health_check_url: 'https://www.gstatic.com/generate_204', health_check_interval: 300,
  filter: '', exclude_filter: '', override_prefix: '', target_groups: [], note: '', ...patch,
})

describe('createUpdateGate', () => {
  it('lets sets run together, GEO only alone, and newer sets wait for a running GEO update', async () => {
    const gate = createUpdateGate()
    const jobs = held()
    void gate.forSets(() => jobs.call('proxy'))
    void gate.forSets(() => jobs.call('rule'))
    void gate.forGeo(() => jobs.call('geo'))
    await flushPromises()
    expect(jobs.names()).toEqual(['proxy', 'rule'])
    jobs.open[0]!.finish()
    await flushPromises()
    expect(jobs.names()).toEqual(['rule'])
    jobs.open[0]!.finish()
    await flushPromises()
    expect(jobs.names()).toEqual(['geo'])
    void gate.forSets(() => jobs.call('later'))
    await flushPromises()
    expect(jobs.names()).toEqual(['geo'])
    jobs.open[0]!.finish()
    await flushPromises()
    expect(jobs.names()).toEqual(['later'])
  })

  it('goes on after a failed job and stops waiting for requests that died with the kernel', async () => {
    const gate = createUpdateGate()
    const jobs = held()
    const failing = gate.forSets(() => jobs.call('bad'))
    void gate.forGeo(() => jobs.call('geo'))
    jobs.open[0]!.fail('timeout')
    await expect(failing).rejects.toThrow('timeout')
    await flushPromises()
    expect(jobs.names()).toEqual(['geo'])
    jobs.open[0]!.finish()
    void gate.forSets(() => jobs.call('stuck'))
    void gate.forGeo(() => jobs.call('geo again'))
    await flushPromises()
    expect(jobs.names()).toEqual(['stuck'])
    gate.dropSets()
    await flushPromises()
    expect(jobs.names()).toEqual(['stuck', 'geo again'])
  })
})

describe('updates across the two pages', () => {
  it('starts GEO only after the sets of both pages are done, even when they were started apart', async () => {
    const { backend, resources } = await setup()
    const jobs = held()
    vi.spyOn(backend, 'providerAction').mockImplementation((kind, name) => jobs.call(`${kind}:${name}`))
    const upgrade = vi.spyOn(backend, 'upgradeGeo')

    // 配置 · 代理集, then the user moves on to 规则 · 规则集.
    const proxies = resources.updateAll('proxy')
    const rules = resources.updateAll('rule', { geo: true })
    await flushPromises()
    expect(jobs.names().some((name) => name.startsWith('proxy:'))).toBe(true)
    expect(jobs.names().some((name) => name.startsWith('rule:'))).toBe(true)

    while (jobs.names().some((name) => name.startsWith('rule:'))) {
      jobs.open.find((item) => item.name.startsWith('rule:'))!.finish()
      await flushPromises()
    }
    await vi.waitFor(() => expect(resources.geoBusy.value).toBe(true))
    expect(upgrade).not.toHaveBeenCalled()

    while (jobs.open.length) {
      jobs.open[0]!.finish()
      await flushPromises()
    }
    await Promise.all([proxies, rules])
    expect(upgrade).toHaveBeenCalledTimes(1)
    expect(resources.failedCount('rule')).toBe(0)
  })

  it('keeps a single set waiting while GEO reloads the kernel', async () => {
    const { backend, resources } = await setup()
    const jobs = held()
    const files = await backend.geoFiles()
    vi.spyOn(backend, 'upgradeGeo').mockImplementation(async () => {
      await jobs.call('geo')
      return { files, results: [], activation_failed: false }
    })
    const action = vi.spyOn(backend, 'providerAction').mockResolvedValue()
    void resources.updateGeo(['geoip'])
    await flushPromises()
    const row = resources.rowsOf('proxy').find((item) => !isInlineSet(item))!
    const one = resources.runOne(row, 'update')
    await flushPromises()
    expect(action).not.toHaveBeenCalled()
    jobs.open[0]!.finish()
    expect(await one).toBe(true)
    expect(action).toHaveBeenCalledTimes(1)
  })

  it('finishes with its page closed, reports the failures and retries only those', async () => {
    const { backend, resources, close } = await setup()
    const targets = resources.rowsOf('proxy').filter((row) => !isInlineSet(row))
    const action = vi.spyOn(backend, 'providerAction').mockResolvedValue()
    action.mockRejectedValueOnce(new Error('upstream timeout'))
    const run = resources.updateAll('proxy')
    close()
    await run
    expect(action).toHaveBeenCalledTimes(targets.length)
    expect(resources.runs.proxy.reported).toBe(true)
    expect(resources.failedRows('proxy').map((row) => resources.progressOf(row)!.reason)).toEqual(['upstream timeout'])
    await resources.updateAll('proxy', { onlyFailed: true })
    expect(action).toHaveBeenCalledTimes(targets.length + 1)
    expect(resources.runs.proxy.reported).toBe(false)
  })

  it('drops rows, progress and late answers when the kernel stops', async () => {
    const { backend, store, resources } = await setup()
    const jobs = held()
    vi.spyOn(backend, 'providerAction').mockImplementation((kind, name) => jobs.call(`${kind}:${name}`))
    const run = resources.updateAll('proxy')
    await flushPromises()
    await store.disconnect()
    await flushPromises()
    expect(resources.rows.value).toEqual([])
    expect(resources.runs.proxy.active).toBe(false)
    jobs.open.slice().forEach((item) => item.fail('stopped'))
    await run
    expect(resources.failedCount('proxy')).toBe(0)
  })
})

describe('custom sets', () => {
  it('saves both kinds at the same time without losing either', async () => {
    const { store, resources } = await setup()
    const results = await Promise.all([
      resources.saveCustom('proxy', null, proxySet()),
      resources.saveCustom('rule', null, ruleSet()),
      resources.applyPack('ai', 'DIRECT', true),
    ])
    expect(results).toEqual([null, null, true])
    const saved = store.snapshot.value.visual_providers
    expect(saved.proxy_providers.map((item) => item.name)).toEqual(['backup'])
    expect(saved.rule_providers.map((item) => item.name)).toContain('mine')
    expect(saved.rule_providers.some((item) => item.pack_id === 'ai')).toBe(true)
  })

  it('builds on what is saved now, not on the page it was opened from', async () => {
    const { backend, store, resources } = await setup()
    await resources.saveCustom('rule', null, ruleSet())
    const base = { ...store.snapshot.value.visual_providers.rule_providers[0]! }
    // Meanwhile another window turns the set off and adds one of the other kind.
    const now = (await backend.state()).visual_providers
    await backend.saveVisualProviders({
      ...now,
      rule_providers: now.rule_providers.map((item) => ({ ...item, enabled: false })),
      proxy_providers: [proxySet()],
    })
    expect(await resources.saveCustom('rule', base, { ...base, policy: 'REJECT' })).toBeNull()
    const saved = store.snapshot.value.visual_providers
    expect(saved.rule_providers[0]).toMatchObject({ id: base.id, policy: 'REJECT', enabled: false })
    expect(saved.proxy_providers).toHaveLength(1)
  })

  it('adds an edited set again when it was deleted meanwhile, and refuses a name that is taken', async () => {
    const { store, resources } = await setup()
    await resources.saveCustom('proxy', null, proxySet())
    const base = { ...store.snapshot.value.visual_providers.proxy_providers[0]! }
    await resources.removeCustom('proxy', base.id)
    expect(await resources.saveCustom('proxy', base, { ...base, note: 'kept' })).toBeNull()
    expect(store.snapshot.value.visual_providers.proxy_providers.map((item) => item.note)).toEqual(['kept'])
    expect(await resources.saveCustom('proxy', null, proxySet({ name: 'BACKUP' }))).toContain('已存在')
    expect(store.snapshot.value.visual_providers.proxy_providers).toHaveLength(1)
  })
})
