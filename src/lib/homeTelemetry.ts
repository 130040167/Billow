import { canPickNode } from './format'
import { tr } from './i18n'
import type { Mode, NodeGroup } from './types'

/** Ordered pickable groups: user-pinned > manual (select) > automatic strategy groups (GLOBAL promoted in global mode). */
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
  const manualRest = rest.filter((group) => group.kind === 'manual')
  const autoRest = rest.filter((group) => group.kind !== 'manual')
  if (mode === 'global') {
    const globalGroup = rest.find((group) => group.name === 'GLOBAL')
    if (globalGroup) {
      return [
        ...pinned,
        globalGroup,
        ...manualRest.filter((group) => group.name !== 'GLOBAL'),
        ...autoRest.filter((group) => group.name !== 'GLOBAL'),
      ]
    }
  }
  return [...pinned, ...manualRest, ...autoRest]
}

/** Primary group featured on Home. */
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

/** Mode and traffic takeover in short, for the tooltip of the sidebar status. */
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
