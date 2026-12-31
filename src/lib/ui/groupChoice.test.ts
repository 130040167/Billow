import { afterEach, describe, expect, it } from 'vitest'
import { createNodeIndex } from '../format'
import { applyLocale } from '../i18n'
import type { NodeGroup, NodeItem } from '../types'
import { choiceDetail, choiceInfo, choiceTitle, groupChoice, type GroupChoiceSource } from './groupChoice'

function node(name: string, extra: Partial<NodeItem> = {}): NodeItem {
  return { name, node_type: 'vless', tags: [], selected: false, delay_ms: null, failed: false, ...extra } as NodeItem
}
function group(name: string, now: string, nodes: NodeItem[], extra: Partial<NodeGroup> = {}): NodeGroup {
  return { name, kind: 'manual', group_type: 'Selector', now, sort: 'default', pinnable: false, fixed: null, hidden: false, icon: null, nodes, ...extra } as NodeGroup
}
function read(target: string, catalog: NodeGroup[], source: Partial<GroupChoiceSource> = {}) {
  const own = catalog.find((item) => item.name === target)!
  const choice = groupChoice(own, { index: createNodeIndex(catalog), results: {}, times: {}, connected: true, ...source })
  return { own, choice, title: choiceTitle(own, choice), info: choiceInfo(own, choice).map((line) => line.text), detail: choiceDetail(own, choice) }
}

afterEach(() => applyLocale('zh-CN'))

describe('groupChoice', () => {
  const available = (extra: Partial<NodeItem> = {}) => group('Available', '香港 01', [node('香港 01', { delay_ms: 109, ...extra })])

  it('names the direct pick and leaves the way behind it to the tooltip and the menu', () => {
    const follower = read('YouTube', [available(), group('YouTube', 'Available', [node('Available')])])
    expect(follower.choice).toMatchObject({ name: 'Available', exit: '香港 01', failed: false })
    expect(follower.title).toBe('Available → 香港 01 · 109 ms')
    expect(follower.info).toEqual(['最终节点：香港 01 · 109 ms'])
    expect(follower.detail).toBe('最终节点：香港 01, 109 ms')

    const picker = read('Available', [available()])
    expect(picker.choice.name).toBe('香港 01')
    expect(picker.detail).toBe('109 ms')
  })

  it('fails only on a failed test of the server in use, never on a missing one', () => {
    const follower = (server: NodeItem, source?: Partial<GroupChoiceSource>) =>
      read('YouTube', [group('Available', '香港 01', [server]), group('YouTube', 'Available', [node('Available')])], source)
    expect(follower(node('香港 01', { failed: true })).choice.failed).toBe(true)
    expect(follower(node('香港 01', { failed: true })).info).toEqual(['最终节点：香港 01 · 超时'])
    expect(follower(node('香港 01')).choice.failed).toBe(false)
    expect(follower(node('香港 01')).info).toEqual(['最终节点：香港 01 · 尚未测速'])
    // A live result replaces the one in the snapshot.
    expect(follower(node('香港 01', { failed: true }), { results: { '香港 01': { delay: 46, failed: false, delay_kind: 'tcping' } } }).title)
      .toBe('Available → 香港 01 · TCP 46 ms')
    // While disconnected an old failure says nothing, one from this session does.
    expect(follower(node('香港 01', { failed: true }), { connected: false }).choice.failed).toBe(false)
    expect(follower(node('香港 01', { failed: true }), { connected: false, times: { '香港 01': 1 } }).choice.failed).toBe(true)
  })
})
