import { afterEach, describe, expect, it } from 'vitest'
import { applyLocale } from './i18n'
import {
  FAVORITE_NODES_STORAGE_KEY,
  HOME_PINNED_GROUPS_STORAGE_KEY,
  MAX_FAVORITES_PER_GROUP,
  MAX_FAVORITE_GROUPS,
  buildFrozenNodeOrder,
  normalizeFavoriteNodes,
  sortProxyNodes,
} from './proxyFilters'

afterEach(() => {
  localStorage.removeItem(FAVORITE_NODES_STORAGE_KEY)
  localStorage.removeItem(HOME_PINNED_GROUPS_STORAGE_KEY)
  applyLocale('zh-CN')
})

describe('favorite nodes persistence', () => {

  it('deduplicates, drops invalid entries, and enforces group/item caps', () => {
    const raw: Record<string, unknown> = {
      '': ['ignored'],
      BadType: 'not-an-array',
      Valid: ['A', 'A', '', 123, 'B'],
    }
    expect(normalizeFavoriteNodes(raw)).toEqual({ Valid: ['A', 'B'] })

    const bigList = Array.from({ length: MAX_FAVORITES_PER_GROUP + 25 }, (_, i) => `N-${i}`)
    const cappedItems = normalizeFavoriteNodes({ Group: bigList })
    expect(cappedItems.Group).toHaveLength(MAX_FAVORITES_PER_GROUP)

    const manyGroups: Record<string, string[]> = {}
    for (let i = 0; i < MAX_FAVORITE_GROUPS + 15; i += 1) {
      manyGroups[`G-${i}`] = ['N-1']
    }
    expect(Object.keys(normalizeFavoriteNodes(manyGroups))).toHaveLength(MAX_FAVORITE_GROUPS)
  })
})

describe('sortProxyNodes', () => {
  const sampleNodes = [
    { name: 'US-02', delay_ms: 180, failed: false },
    { name: 'HK-02', delay_ms: null, failed: false },
    { name: 'JP-01', delay_ms: 45, failed: false },
    { name: 'HK-01', delay_ms: null, failed: true },
    { name: 'SG-01', delay_ms: 45, failed: false },
  ]

  it('freezes delay-sorted order while testing and resumes live delay sorting once released', () => {
    const frozen = buildFrozenNodeOrder(
      sortProxyNodes(sampleNodes, { sort: 'delay' }),
    )
    expect([...frozen.keys()]).toEqual(['JP-01', 'SG-01', 'US-02', 'HK-02', 'HK-01'])

    // Live stream makes HK-01 fastest (10ms) and JP-01 failed, yet frozen order stays stable.
    const liveDelay = new Map([
      ['HK-01', { delay_ms: 10, failed: false }],
      ['JP-01', { delay_ms: null, failed: true }],
      ['SG-01', { delay_ms: 300, failed: false }],
      ['US-02', { delay_ms: 50, failed: false }],
      ['HK-02', { delay_ms: 25, failed: false }],
    ])

    const duringTest = sortProxyNodes(sampleNodes, {
      sort: 'delay',
      frozenOrder: frozen,
      getDelayState: (node) => liveDelay.get(node.name) ?? node,
    })
    expect(duringTest.map((n) => n.name)).toEqual(['JP-01', 'SG-01', 'US-02', 'HK-02', 'HK-01'])

    // Favorites remain pinned while preserving frozen order within each bucket, and unseen nodes append safely.
    const withNewAndFav = sortProxyNodes(
      [...sampleNodes, { name: 'TW-01', delay_ms: 5, failed: false }],
      {
        sort: 'delay',
        favorites: ['US-02'],
        frozenOrder: ['JP-01', 'SG-01', 'US-02', 'HK-02', 'HK-01'],
        getDelayState: (node) => liveDelay.get(node.name) ?? node,
      },
    )
    expect(withNewAndFav.map((n) => n.name)).toEqual(['US-02', 'JP-01', 'SG-01', 'HK-02', 'HK-01', 'TW-01'])

    // Once unfrozen, live latencies take effect immediately.
    const afterTest = sortProxyNodes(sampleNodes, {
      sort: 'delay',
      frozenOrder: null,
      getDelayState: (node) => liveDelay.get(node.name) ?? node,
    })
    expect(afterTest.map((n) => n.name)).toEqual(['HK-01', 'HK-02', 'US-02', 'SG-01', 'JP-01'])
  })
})
