import type { MenuInfo } from '../../components/Menu.vue'
import { autoTypeLabel, delayText, effectiveGroupDelay, isSmartGroup, type createNodeIndex } from '../format'
import { tr } from '../i18n'
import type { DelayKind, NodeGroup } from '../types'

/** Built-in exits read as words. */
const BUILTIN_EXITS: Record<string, string> = { DIRECT: '直连', REJECT: '拦截' }

export interface GroupChoiceSource {
  index: ReturnType<typeof createNodeIndex>
  results: Readonly<Record<string, { delay: number | null; failed: boolean; delay_kind?: DelayKind | null }>>
  times: Readonly<Record<string, number>>
  connected: boolean
}

export interface GroupChoice {
  /** The entry picked in this group, a group or a node; empty while there is none. */
  name: string
  /** The whole way from the pick to the server. */
  hops: string[]
  path: string
  /** The server at the end; empty when a Smart group chooses it per site. */
  exit: string
  /** What has a latency to measure; empty for direct and blocked traffic. */
  target: string
  delay: number | null
  delayKind: DelayKind | null
  /** The server does not answer. An untested one has not failed. */
  failed: boolean
  /** The result is from this connection or from a test in this session. */
  current: boolean
}

function exitName(name: string): string {
  const word = BUILTIN_EXITS[name]
  return word ? tr(word) : name
}

/** What a proxy group uses: the one reading behind the group rows of Home and of the proxies page. */
export function groupChoice(group: NodeGroup, { index, results, times, connected }: GroupChoiceSource): GroupChoice {
  const chain = group.now ? index.resolve(group.name) : []
  const hops = chain.length ? chain : group.now ? [group.now] : []
  const last = hops[hops.length - 1] ?? ''
  const state = effectiveGroupDelay(group, index, results)
  const { target } = state
  const measured = (name: string) => Boolean(name && (results[name] || times[name]))
  const current = Boolean(target) && (connected || measured(target) || measured(group.now))
  const live = results[target]
  const node = group.nodes.find((item) => item.name === target) ?? index.measured.get(target)
  return {
    name: exitName(group.now),
    hops,
    path: hops.map(exitName).join(' → '),
    exit: isSmartGroup(index.byName.get(last)) ? '' : exitName(last),
    target,
    delay: state.failed ? null : state.delay,
    delayKind: state.failed || state.delay == null ? null : (live ? live.delay_kind : node?.delay_kind) ?? null,
    failed: current && state.failed,
    current,
  }
}

/** The result in words: `109 ms`, `TCP 46 ms`, 超时 or 尚未测速. */
export function choiceDelayText(choice: GroupChoice): string {
  if (!choice.target) return ''
  const text = delayText(choice.delay, choice.failed)
  return text ? (choice.delayKind === 'tcping' ? `TCP ${text}` : text) : tr('尚未测速')
}

function exitText(group: NodeGroup, choice: GroupChoice): string {
  if (!choice.exit) return choice.name ? tr('按站点选择出口') : ''
  return tr(isSmartGroup(group) ? '最近常用：{0}' : '最终节点：{0}', { 0: choice.exit })
}

/** Tooltip of the row: the whole way, its latency and how an automatic group picks. */
export function choiceTitle(group: NodeGroup, choice: GroupChoice): string {
  return [choice.path, choiceDelayText(choice), autoTypeLabel(group)].filter(Boolean).join(' · ')
}

/** What the row leaves out, for screen readers. A failure is already part of the visible text. */
export function choiceDetail(group: NodeGroup, choice: GroupChoice): string {
  return [
    choice.exit === choice.name && !isSmartGroup(group) ? '' : exitText(group, choice),
    choice.failed ? '' : choiceDelayText(choice),
  ].filter(Boolean).join(', ')
}

/** The same facts as lines at the top of a group's menu. */
export function choiceInfo(group: NodeGroup, choice: GroupChoice): MenuInfo[] {
  if (!choice.name) return []
  const lines = [{ id: 'exit', text: [exitText(group, choice), choiceDelayText(choice)].filter(Boolean).join(' · ') }]
  // The row names the first hop and the line above the last one.
  if (choice.hops.length > 2 || (choice.hops.length > 1 && choice.hops[0] !== group.now)) {
    lines.push({ id: 'path', text: tr('完整链路：{0}', { 0: choice.path }) })
  }
  return lines
}
