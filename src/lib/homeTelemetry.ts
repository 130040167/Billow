import { canPickNode, createNodeIndex } from './format'
import { tr } from './i18n'
import type { Mode, NodeGroup } from './types'

export type NodeIndex = ReturnType<typeof createNodeIndex>

/** Ordered pickable groups with user-pinned groups first and GLOBAL promoted in global mode. */
export function orderPickableGroups(
  catalog: readonly NodeGroup[],
  mode: Mode | null | undefined,
  pinnedGroups: readonly string[],
): NodeGroup[] {
  const list = catalog.filter(
    (group) => canPickNode(group) && !group.hidden && (mode === 'global' || group.name !== 'GLOBAL'),
  )
  const byName = new Map(list.map((group) => [group.name, group]))
  const pinned: NodeGroup[] = []
  const pinnedSeen = new Set<string>()
  for (const name of pinnedGroups) {
    const match = byName.get(name)
    if (match && !pinnedSeen.has(name)) {
      pinned.push(match)
      pinnedSeen.add(name)
    }
  }
  const rest = list.filter((group) => !pinnedSeen.has(group.name))
  if (mode === 'global') {
    const globalGroup = rest.find((group) => group.name === 'GLOBAL')
    if (globalGroup) {
      return [...pinned, globalGroup, ...rest.filter((group) => group.name !== 'GLOBAL')]
    }
  }
  return [...pinned, ...rest]
}

/** Primary group featured on Home and mirrored in the desktop sidebar status card. */
export function pickPrimaryGroup(
  catalog: readonly NodeGroup[],
  mode: Mode | null | undefined,
  pinnedGroups: readonly string[],
): NodeGroup | null {
  const groups = orderPickableGroups(catalog, mode, pinnedGroups)
  if (!groups.length) return null
  if (mode === 'global') {
    return groups.find((group) => group.name === 'GLOBAL') ?? groups[0]!
  }
  if (pinnedGroups.includes(groups[0]!.name)) {
    return groups[0]!
  }
  return groups.find((group) => Boolean(group.now)) ?? groups[0]!
}

export interface PrimaryRouteSummary {
  group: NodeGroup | null
  hops: string[]
  exitLabel: string
  direct: boolean
}

/** Resolves the current primary exit node and hop chain for Home and Sidebar. */
export function resolvePrimaryRoute(
  catalog: readonly NodeGroup[],
  mode: Mode | null | undefined,
  pinnedGroups: readonly string[],
  nodeIndex: NodeIndex,
): PrimaryRouteSummary {
  if (mode === 'direct') {
    return { group: null, hops: [], exitLabel: tr('直连出站'), direct: true }
  }
  const group = pickPrimaryGroup(catalog, mode, pinnedGroups)
  if (!group) {
    return { group: null, hops: [], exitLabel: '', direct: false }
  }
  const chain = group.now ? nodeIndex.resolve(group.name) : []
  const hops = chain.length ? chain : group.now ? [group.now] : [group.name]
  const exitLabel = hops[hops.length - 1] ?? group.now ?? group.name
  return { group, hops, exitLabel, direct: false }
}

export function modeShortLabel(mode: Mode | null | undefined): string {
  if (mode === 'global') return tr('全局')
  if (mode === 'direct') return tr('直连')
  return tr('规则')
}

export interface TakeoverBadgeInput {
  connected: boolean
  kernelRunning: boolean
  serverMode: boolean
  lanOn: boolean
  isIos: boolean
  isAndroid: boolean
  packetTunnel: boolean
  vpn: boolean
  systemProxy: boolean
  tun: boolean
  mode: Mode | null | undefined
}

export interface TakeoverBadge {
  takenOver: boolean
  shortLabel: string
  modeAndTakeover: string
}

/** Compact mode + traffic-takeover summary for the desktop sidebar status card. */
export function resolveTakeoverBadge(input: TakeoverBadgeInput): TakeoverBadge {
  const modeLabel = modeShortLabel(input.mode)
  if (input.serverMode) {
    const scope = input.lanOn ? tr('局域网') : tr('本机')
    const shortLabel = input.tun ? `${scope} · TUN` : scope
    return {
      takenOver: input.connected,
      shortLabel,
      modeAndTakeover: `${modeLabel} · ${shortLabel}`,
    }
  }
  if (input.isIos || input.packetTunnel) {
    const takenOver = input.connected
    const shortLabel = takenOver ? 'VPN' : tr('未接管')
    return {
      takenOver,
      shortLabel,
      modeAndTakeover: `${modeLabel} · ${shortLabel}`,
    }
  }
  if (input.isAndroid) {
    const takenOver = input.vpn
    const shortLabel = takenOver ? 'VPN' : tr('未接管')
    return {
      takenOver,
      shortLabel,
      modeAndTakeover: `${modeLabel} · ${shortLabel}`,
    }
  }
  const active: string[] = []
  if (input.systemProxy) active.push(tr('系统代理'))
  if (input.tun) active.push('TUN')
  const takenOver = active.length > 0
  const shortLabel = takenOver ? active.join(' + ') : tr('未接管')
  return {
    takenOver,
    shortLabel,
    modeAndTakeover: `${modeLabel} · ${shortLabel}`,
  }
}
