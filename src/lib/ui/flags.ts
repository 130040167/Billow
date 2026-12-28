/**
 * Regional-indicator flag emoji parsing and offline vector assets.
 *
 * Windows does not ship color flag glyphs in Segoe UI Emoji and renders
 * regional-indicator pairs as two letters (for example `sg` / `jp` / `us`).
 * Render those pairs with bundled 4x3 flag SVGs instead, while keeping the
 * original emoji as accessible text for copy/search/tests.
 */
export type FlagTextSegment =
  | { type: 'text'; text: string }
  | { type: 'flag'; text: string; code: string }

const FLAG_MODULES = import.meta.glob('/node_modules/flag-icons/flags/4x3/??.svg', {
  eager: true,
  query: '?url',
  import: 'default',
}) as Record<string, string>

const FLAG_URL_BY_CODE = new Map<string, string>()
for (const [path, url] of Object.entries(FLAG_MODULES)) {
  const match = /\/([a-z]{2})\.svg$/.exec(path)
  if (match) FLAG_URL_BY_CODE.set(match[1], url)
}

const REGIONAL_INDICATOR_START = 0x1f1e6
const REGIONAL_INDICATOR_END = 0x1f1ff
const LETTER_A = 65

export function flagAssetUrl(code: string | null | undefined): string | null {
  if (!code || !/^[a-z]{2}$/i.test(code)) return null
  return FLAG_URL_BY_CODE.get(code.toLowerCase()) ?? null
}

/** Convert an ISO 3166 alpha-2 code (for example `SG`) to flag emoji. */
export function countryCodeToFlag(code: string | null | undefined): string {
  if (!code || !/^[A-Z]{2}$/.test(code)) return ''
  return String.fromCodePoint(...[...code].map((letter) => REGIONAL_INDICATOR_START + letter.charCodeAt(0) - LETTER_A))
}

/** Split text into plain runs and regional-indicator flag emoji with bundled assets. */
export function splitFlagSegments(input: string): FlagTextSegment[] {
  const segments: FlagTextSegment[] = []
  let plain = ''
  let index = 0

  const flushPlain = () => {
    if (!plain) return
    segments.push({ type: 'text', text: plain })
    plain = ''
  }

  while (index < input.length) {
    const first = input.codePointAt(index)
    if (
      first != null &&
      first >= REGIONAL_INDICATOR_START &&
      first <= REGIONAL_INDICATOR_END
    ) {
      const firstLength = first > 0xffff ? 2 : 1
      const second = input.codePointAt(index + firstLength)
      if (
        second != null &&
        second >= REGIONAL_INDICATOR_START &&
        second <= REGIONAL_INDICATOR_END
      ) {
        const secondLength = second > 0xffff ? 2 : 1
        const code = String.fromCharCode(
          LETTER_A + first - REGIONAL_INDICATOR_START,
          LETTER_A + second - REGIONAL_INDICATOR_START,
        )
        if (flagAssetUrl(code)) {
          flushPlain()
          segments.push({
            type: 'flag',
            text: input.slice(index, index + firstLength + secondLength),
            code: code.toLowerCase(),
          })
          index += firstLength + secondLength
          continue
        }
      }
    }

    if (first == null) break
    const character = String.fromCodePoint(first)
    plain += character
    index += character.length
  }

  flushPlain()
  return segments
}