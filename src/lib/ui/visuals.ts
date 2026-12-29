import type { BrandId } from './brandLogos'
import { classifyNodeRegion, getNodeRegionMeta, type NodeRegionId } from '../proxyFilters'

/** Tint family of an icon tile; each maps to a `.tone-*` rule in base.css. */
export type Tone = 'accent' | 'violet' | 'pink' | 'cyan' | 'amber' | 'good' | 'poor' | 'neutral'

export interface GroupVisual {
  glyph: string
  tone: Tone
  /** Set when the group is about one region, e.g. 「香港节点」. */
  region: NodeRegionId | null
  /** Set when the group is about one well-known service, which then shows its logo. */
  brand: BrandId | null
}

/** Word matches, so 「Applied」 is not Apple. The first match wins. */
const BRANDS: readonly (readonly [RegExp, BrandId])[] = [
  [/openai|chat\s*gpt|(^|[^a-z])gpt/i, 'openai'],
  [/claude|anthropic/i, 'claude'],
  [/gemini/i, 'gemini'],
  [/copilot/i, 'copilot'],
  [/telegram|电报|(^|[^a-z])tg([^a-z]|$)/i, 'telegram'],
  [/youtube|油管/i, 'youtube'],
  [/netflix|奈飞|网飞/i, 'netflix'],
  [/spotify/i, 'spotify'],
  [/tik\s*tok|抖音/i, 'tiktok'],
  [/bilibili|哔哩|b\s*站/i, 'bilibili'],
  [/github/i, 'github'],
  [/google|谷歌/i, 'google'],
  [/(^|[^a-z])apple([^a-z]|$|tv|music)|icloud|苹果/i, 'apple'],
  [/microsoft|onedrive|微软|(^|[^a-z])bing([^a-z]|$)/i, 'microsoft'],
  [/(^|[^a-z])steam([^a-z]|$)/i, 'steam'],
  [/discord/i, 'discord'],
  [/twitter|推特|(^|[^a-z])x\.com/i, 'x'],
  [/facebook|(^|[^a-z])meta([^a-z]|$)/i, 'facebook'],
  [/instagram/i, 'instagram'],
  [/whatsapp/i, 'whatsapp'],
  [/twitch/i, 'twitch'],
  [/playstation|(^|[^a-z])psn?([^a-z]|$)/i, 'playstation'],
  [/paypal/i, 'paypal'],
  [/emby/i, 'emby'],
  [/cloudflare/i, 'cloudflare'],
  [/(^|[^a-z])hbo/i, 'hbo'],
  [/speed\s*test/i, 'speedtest'],
  [/reddit/i, 'reddit'],
]

/** What a group is for, read from its name. The first match wins. */
const PURPOSES: readonly { test: RegExp; glyph: string; tone: Tone }[] = [
  { test: /openai|chat\s*gpt|claude|gemini|copilot|人工智能|(^|[^a-z])ai([^a-z]|$)/i, glyph: 'sparkles', tone: 'violet' },
  { test: /流媒体|媒体|影音|视频|音乐|哔哩|netflix|youtube|disney|hbo|spotify|tiktok|bilibili|emby|stream|media/i, glyph: 'play', tone: 'pink' },
  { test: /电报|社交|telegram|discord|whatsapp|twitter|facebook|instagram|social/i, glyph: 'message', tone: 'cyan' },
  { test: /游戏|steam|epic|playstation|xbox|nintendo|gam(e|ing)/i, glyph: 'gamepad', tone: 'amber' },
  { test: /广告|拦截|净化|隐私|劫持|reject|ad\s*block|privacy/i, glyph: 'shield', tone: 'poor' },
  { test: /漏网|兜底|其他|其它|final|(^|[^a-z])(match|others?)([^a-z]|$)/i, glyph: 'filter', tone: 'amber' },
  { test: /国内|直连|大陆|中国|direct|china|domestic|(^|[^a-z])cn([^a-z]|$)/i, glyph: 'home', tone: 'good' },
  { test: /private|(^|[^a-z])lan([^a-z]|$)|局域网|私有/i, glyph: 'network', tone: 'neutral' },
  { test: /苹果|微软|谷歌|apple|icloud|microsoft|onedrive|google|github/i, glyph: 'apps', tone: 'cyan' },
]

/** Otherwise the way it picks a node tells groups apart. */
const TYPES: Readonly<Record<string, { glyph: string; tone: Tone }>> = {
  'url-test': { glyph: 'url-test', tone: 'cyan' },
  urltest: { glyph: 'url-test', tone: 'cyan' },
  fallback: { glyph: 'fallback', tone: 'amber' },
  'load-balance': { glyph: 'load-balance', tone: 'violet' },
  loadbalance: { glyph: 'load-balance', tone: 'violet' },
  smart: { glyph: 'sparkles', tone: 'violet' },
  relay: { glyph: 'layers', tone: 'cyan' },
}

const cache = new Map<string, GroupVisual>()

export function groupVisual(name: string, type = ''): GroupVisual {
  const key = `${type}\0${name}`
  const known = cache.get(key)
  if (known) return known
  const region = classifyNodeRegion(name)
  const found = PURPOSES.find((item) => item.test.test(name)) ?? TYPES[type.trim().toLowerCase()] ?? { glyph: 'route', tone: 'accent' as const }
  const visual: GroupVisual = { glyph: found.glyph, tone: found.tone, region: region === 'OTHER' ? null : region, brand: BRANDS.find(([test]) => test.test(name))?.[1] ?? null }
  cache.set(key, visual)
  return visual
}

const BUILTIN: Readonly<Record<string, { glyph: string; tone: Tone }>> = {
  DIRECT: { glyph: 'arrow-right', tone: 'good' },
  REJECT: { glyph: 'x', tone: 'poor' },
  'REJECT-DROP': { glyph: 'x', tone: 'poor' },
  PASS: { glyph: 'arrow-right', tone: 'neutral' },
  COMPATIBLE: { glyph: 'arrow-right', tone: 'neutral' },
}

export type NodeVisual = { region: NodeRegionId } | { region: null; glyph: string; tone: Tone }

const nodeCache = new Map<string, NodeVisual>()

/** The mark in front of a server: its region's flag, a sign for built-in policies, or a globe. */
export function nodeVisual(name: string): NodeVisual {
  let visual = nodeCache.get(name)
  if (!visual) {
    const builtin = Object.hasOwn(BUILTIN, name.toUpperCase()) ? BUILTIN[name.toUpperCase()]! : null
    const region = builtin ? 'OTHER' : classifyNodeRegion(name)
    visual = region !== 'OTHER' ? { region } : { region: null, ...(builtin ?? { glyph: 'globe', tone: 'neutral' as const }) }
    // Subscriptions change names over time; start over instead of growing without bound.
    if (nodeCache.size > 5000) nodeCache.clear()
    nodeCache.set(name, visual)
  }
  return visual
}

/** A leading flag emoji repeats the drawn flag beside it (and reads as two letters on Windows). */
export function withoutFlag(name: string): string {
  const visual = nodeVisual(name)
  if (!visual.region) return name
  const { flag } = getNodeRegionMeta(visual.region)
  return name.startsWith(flag) ? name.slice(flag.length).trimStart() || name : name
}

/** Sites whose own name does not say which service they serve. */
const HOST_BRANDS: readonly (readonly [RegExp, BrandId])[] = [
  [/(^|\.)(twimg|twitter|x)\.com$|(^|\.)t\.co$/, 'x'],
  [/(^|\.)(ytimg|googlevideo|youtube|youtu)\./, 'youtube'],
  [/(^|\.)(gstatic|googleapis|google)\./, 'google'],
  [/(^|\.)(apple|icloud|mzstatic|cdn-apple)\./, 'apple'],
  [/(^|\.)(nflx[a-z]*|netflix)\./, 'netflix'],
  [/(^|\.)(bilibili|bilivideo|hdslb)\./, 'bilibili'],
  [/(^|\.)(github|githubusercontent|githubassets)\./, 'github'],
  [/(^|\.)(openai|chatgpt|oaistatic|oaiusercontent)\./, 'openai'],
  [/(^|\.)(claude|anthropic)\./, 'claude'],
  [/(^|\.)(microsoft|windowsupdate|live|office|office365|bing|msftconnecttest)\./, 'microsoft'],
  [/(^|\.)(telegram|t)\.(org|me)$/, 'telegram'],
  [/(^|\.)(fbcdn|facebook)\./, 'facebook'],
  [/(^|\.)(cdninstagram|instagram)\./, 'instagram'],
  [/(^|\.)whatsapp\./, 'whatsapp'],
  [/(^|\.)(steampowered|steamcommunity|steamstatic|steamcontent)\./, 'steam'],
  [/(^|\.)(discord|discordapp)\./, 'discord'],
  [/(^|\.)(spotify|scdn)\./, 'spotify'],
  [/(^|\.)(tiktok|tiktokcdn|tiktokv)\./, 'tiktok'],
  [/(^|\.)(twitch|ttvnw)\./, 'twitch'],
  [/(^|\.)(reddit|redd|redditstatic|redditmedia)\./, 'reddit'],
  [/(^|\.)cloudflare\./, 'cloudflare'],
  [/(^|\.)paypal\./, 'paypal'],
  [/(^|\.)(ookla|speedtest)\./, 'speedtest'],
]
const HOST_TONES: readonly Tone[] = ['accent', 'violet', 'cyan', 'good', 'amber', 'pink']
const SECOND_LEVEL = /^(com|net|org|edu|gov|co|ac)$/

export interface HostVisual { brand: BrandId | null; letter: string; tone: Tone }

const hostCache = new Map<string, HostVisual>()

export function hostVisual(host: string): HostVisual {
  let visual = hostCache.get(host)
  if (!visual) {
    const name = host.toLowerCase()
    const address = /^[\d.]+$/.test(name) || name.includes(':')
    const labels = name.split('.').filter(Boolean)
    // example.com and a.example.com.cn are both "example".
    const at = labels.length > 2 && SECOND_LEVEL.test(labels[labels.length - 2]!) ? labels.length - 3 : Math.max(0, labels.length - 2)
    const site = labels[at] ?? ''
    let hash = 0
    for (let index = 0; index < site.length; index += 1) hash = (hash * 31 + site.charCodeAt(index)) >>> 0
    visual = {
      brand: address ? null : HOST_BRANDS.find(([test]) => test.test(name))?.[1] ?? null,
      letter: address || !site ? '#' : site[0]!.toUpperCase(),
      tone: address || !site ? 'neutral' : HOST_TONES[hash % HOST_TONES.length]!,
    }
    if (hostCache.size > 5000) hostCache.clear()
    hostCache.set(host, visual)
  }
  return visual
}

/** Colour family of a rule type: what it looks at. */
export function ruleTone(kind: string): Tone {
  const key = kind.toUpperCase()
  if (key.startsWith('RULE-SET') || key.startsWith('SUB-RULE')) return 'violet'
  if (key.startsWith('DOMAIN') || key === 'GEOSITE') return 'accent'
  if (/IP|ASN/.test(key)) return 'cyan'
  if (/PROCESS|UID/.test(key)) return 'amber'
  if (/^(AND|OR|NOT)$/.test(key)) return 'pink'
  return 'neutral'
}

export interface LatencySpread { good: number; fair: number; poor: number; failed: number; untested: number }
