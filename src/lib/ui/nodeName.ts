import { highlightTokens, type HighlightPart } from '../search'

/** Widest tail, in half-width units: past this the start of a name would have no room left. */
const TAIL_MAX = 24
const SEPARATOR = /[\s|丨·/_\-]/
const graphemes = typeof Intl.Segmenter === 'function' ? new Intl.Segmenter(undefined, { granularity: 'grapheme' }) : null

function commonSuffix(a: string, b: string): number {
  let length = 0
  while (length < a.length && length < b.length && a[a.length - 1 - length] === b[b.length - 1 - length]) length += 1
  return length
}

/** Compare similar names once per group. Only the displayed text may be shortened. */
export function nodeNameLayout(names: readonly string[]) {
  const alike = new Map<string, string[]>()
  for (const name of names) {
    // Compare similar beginnings up to the first number. Matching a few initial
    // characters alone can hide the same line number in two different regions.
    const key = name.slice(0, 12).replace(/\d.*$/u, '')
    const list = alike.get(key)
    if (list) list.push(name)
    else alike.set(key, [name])
  }
  // Sorted from their ends, the names with the longest common ending are neighbours.
  const shared = new Map<string, number>()
  for (const list of alike.values()) {
    const sorted = list.map((name) => [[...name].reverse().join(''), name] as const).sort((a, b) => (a[0] < b[0] ? -1 : 1))
    sorted.forEach(([, name], index) => {
      const around = [sorted[index - 1]?.[1], sorted[index + 1]?.[1]]
      shared.set(name, Math.max(0, ...around.map((other) => (other === undefined || other === name ? 0 : commonSuffix(name, other)))))
    })
  }
  const cache = new Map<string, number>()
  // Keep the distinguishing word and as much context as fits in `fill` half-width units.
  function tail(name: string, fill = 10, layout: 'card' | 'default' = 'default') {
    const key = `${fill}:${name}`
    const distinct = name.length - (shared.get(name) ?? 0) - 1
    let cut = cache.get(key)
    if (cut === undefined) {
      cut = tailStart(name, distinct, fill)
      cache.set(key, cut)
    }
    // On a single-line card, a wholly shared suffix would crowd out the part that differs.
    return layout === 'card' && cut > distinct ? name.length : cut
  }

  // On a narrow tile, omit a repeated description after the distinguishing word.
  // Keep the whole word, including shared digits such as the 1 in lines 11 and 21.
  function compact(name: string): string {
    let end = name.length - (shared.get(name) ?? 0)
    if (end <= 0 || name.length < 16) return name
    while (end < name.length && !SEPARATOR.test(name[end]!)) end += 1
    return name.length - end > 6 ? name.slice(0, end) : name
  }
  return { tail, compact }
}

export function nodeNameTails(names: readonly string[]) {
  return nodeNameLayout(names).tail
}

function tailStart(name: string, distinct: number, fill: number): number {
  const parts = graphemes ? [...graphemes.segment(name)].map((part) => part.segment) : [...name]
  const search = (target: number): number | null => {
    let start = name.length
    let units = 0
    let cut: number | null = null
    let atWord = false
    for (let index = parts.length - 1; index >= 0; index -= 1) {
      const part = parts[index]!
      start -= part.length
      units += /^[\u0020-\u02ff]$/.test(part) ? 1 : 2
      if (units > TAIL_MAX) break
      if (start > target) continue
      const word = start === 0 || (SEPARATOR.test(parts[index - 1]!) && !SEPARATOR.test(part))
      if (cut === null || (word && (!atWord || units <= fill))) {
        cut = start
        atWord = word
      }
      if (atWord && units > fill) break
    }
    return cut
  }
  const cut = search(distinct) ?? search(name.length - 1) ?? name.length
  // Nothing left to shorten before the tail.
  return cut || name.length
}

export type NameParts = Record<'head' | 'tail', HighlightPart[]> & { omitted?: string }

export function splitNodeName(name: string, cut = tailStart(name, name.length - 1, 10), search = ''): NameParts {
  const parts: NameParts = { head: [], tail: [] }
  let start = 0
  for (const part of highlightTokens(name, search)) {
    const end = start + part.text.length
    // A match stays in one piece: it moves to the tail as a whole.
    const at = part.hit && end > cut ? 0 : Math.min(Math.max(cut - start, 0), part.text.length)
    if (at > 0) parts.head.push({ text: part.text.slice(0, at), hit: part.hit })
    if (at < part.text.length) parts.tail.push({ text: part.text.slice(at), hit: part.hit })
    start = end
  }
  return parts
}
