import { daysLeft, isInfoNode, parseSubscriptionInfo, usagePercent, type SubscriptionInfo } from './format'
import { tr } from './i18n'
import type { ProfileItem } from './types'

/** Removes leading provider tags like `【AAA】` or `[VIP]` from pseudo-node info text. */
export function stripInfoPrefix(name: string): string {
  return name.replace(/^\s*[【\[][^】\]]*[】\]]\s*/, '').trim() || name
}

/**
 * Fallback quota parsed from subscription info pseudo-nodes when the HTTP
 * `subscription-userinfo` header is absent. Shared by HomeView and ProfilesView
 * so the active subscription displays identical quota data across pages.
 */
export function parseInfoNodeQuota(
  profile: Pick<ProfileItem, 'used' | 'total' | 'expire'> | null | undefined,
  catalog: readonly { nodes: readonly { name: string }[] }[],
): SubscriptionInfo | null {
  if (!profile) return null
  if (usagePercent(profile.used, profile.total) != null || profile.expire) return null
  const seen = new Set<string>()
  const texts: string[] = []
  for (const group of catalog) {
    for (const node of group.nodes) {
      if (!isInfoNode(node.name)) continue
      const text = stripInfoPrefix(node.name)
      if (!seen.has(text)) {
        seen.add(text)
        texts.push(text)
      }
    }
  }
  if (!texts.length) return null
  const parsed = parseSubscriptionInfo(texts)
  if (!parsed.usage && !parsed.remaining && !parsed.expire && !parsed.resetDays) return null
  return parsed
}

/** End of the plan in Unix seconds, from the subscription header or a parsed info node date. */
export function resolveProfileExpireSeconds(
  profile: Pick<ProfileItem, 'expire'> | null | undefined,
  infoQuota: SubscriptionInfo | null,
): number | null {
  if (profile?.expire) return profile.expire
  const date = /(\d{4})\D(\d{1,2})\D(\d{1,2})/.exec(infoQuota?.expire?.value ?? '')
  return date ? new Date(Number(date[1]), Number(date[2]) - 1, Number(date[3]) + 1).getTime() / 1000 : null
}

/** Whether a subscription expires within `thresholdDays` (default 7). */
export function isProfileExpiringSoon(
  expireSeconds: number | null,
  now = Date.now(),
  thresholdDays = 7,
): boolean {
  return expireSeconds != null && daysLeft(expireSeconds, now) <= thresholdDays
}

export function resetDaysText(days: number): string {
  if (days <= 0) return tr('今天重置')
  if (days === 1) return tr('明天重置')
  return tr('{0} 天后重置', { 0: days })
}

export function lowQuotaMessage(percent: number | null): string | null {
  if (percent == null || percent < 85) return null
  if (percent >= 100) return tr('流量已用完')
  return tr('流量不足 · 已用 {0}%', { 0: Math.floor(percent) })
}
