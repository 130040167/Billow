import { describe, expect, it } from 'vitest'
import { orderPickableGroups, pickPrimaryGroup } from './homeTelemetry'
import type { NodeGroup } from './types'

function makeGroup(
  name: string,
  kind: 'manual' | 'auto',
  opts: Partial<NodeGroup> = {},
): NodeGroup {
  return {
    name,
    kind,
    now: opts.now ?? '香港 01',
    sort: 'default',
    nodes: [],
    group_type: kind === 'manual' ? 'Selector' : 'URLTest',
    icon: null,
    pinnable: opts.pinnable ?? true,
    hidden: opts.hidden ?? false,
    ...opts,
  }
}

describe('homeTelemetry orderPickableGroups & pickPrimaryGroup', () => {
  const catalog: NodeGroup[] = [
    makeGroup('自动选择', 'auto', { group_type: 'URLTest', pinnable: true }),
    makeGroup('故障转移', 'auto', { group_type: 'Fallback', pinnable: true }),
    makeGroup('负载均衡', 'auto', { group_type: 'LoadBalance', pinnable: false }),
    makeGroup('节点选择', 'manual', { group_type: 'Selector' }),
    makeGroup('流媒体', 'manual', { group_type: 'Selector' }),
    makeGroup('OpenAI', 'manual', { group_type: 'Selector' }),
    makeGroup('隐藏组', 'manual', { hidden: true }),
    makeGroup('GLOBAL', 'manual', { group_type: 'Selector', now: '节点选择' }),
  ]

  it('orders pinned > manual > auto strategy groups and hides GLOBAL outside global mode', () => {
    const defaultOrdered = orderPickableGroups(catalog, 'rule', [])
    expect(defaultOrdered.map((g) => g.name)).toEqual([
      '节点选择',
      '流媒体',
      'OpenAI',
      '自动选择',
      '故障转移',
    ])

    // Pinning an auto group and a manual group puts pinned first in exact pinned order.
    const pinnedOrdered = orderPickableGroups(catalog, 'rule', ['故障转移', 'OpenAI'])
    expect(pinnedOrdered.map((g) => g.name)).toEqual([
      '故障转移',
      'OpenAI',
      '节点选择',
      '流媒体',
      '自动选择',
    ])
  })

  it('promotes GLOBAL in global mode while keeping manual groups ahead of auto groups', () => {
    const globalOrdered = orderPickableGroups(catalog, 'global', [])
    expect(globalOrdered.map((g) => g.name)).toEqual([
      'GLOBAL',
      '节点选择',
      '流媒体',
      'OpenAI',
      '自动选择',
      '故障转移',
    ])

    const globalWithPinned = orderPickableGroups(catalog, 'global', ['流媒体'])
    expect(globalWithPinned.map((g) => g.name)).toEqual([
      '流媒体',
      'GLOBAL',
      '节点选择',
      'OpenAI',
      '自动选择',
      '故障转移',
    ])
  })

  it('pickPrimaryGroup selects first manual group by default, pinned when pinned, and GLOBAL in global mode', () => {
    expect(pickPrimaryGroup(catalog, 'rule', [])?.name).toBe('节点选择')
    expect(pickPrimaryGroup(catalog, 'rule', ['OpenAI'])?.name).toBe('OpenAI')
    expect(pickPrimaryGroup(catalog, 'global', ['OpenAI'])?.name).toBe('GLOBAL')
  })
})
