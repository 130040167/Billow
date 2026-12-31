import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'
import { afterEach, describe, expect, it } from 'vitest'
import { applyLocale, tr } from './i18n'
import {
  PALETTE_LIST,
  PALETTE_META,
  paletteFaviconDataUrl,
} from './palettes'
import { PALETTES, normalizePalette } from './types'

const HEX_COLOR = /^#[0-9a-f]{6}$/i

function relativeLuminance(hex: string): number {
  const channels = hex
    .slice(1)
    .match(/.{2}/g)!
    .map((pair) => parseInt(pair, 16) / 255)
    .map((v) => (v <= 0.03928 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4))
  return 0.2126 * channels[0]! + 0.7152 * channels[1]! + 0.0722 * channels[2]!
}

function contrastRatio(a: string, b: string): number {
  const la = relativeLuminance(a)
  const lb = relativeLuminance(b)
  return (Math.max(la, lb) + 0.05) / (Math.min(la, lb) + 0.05)
}

function extractBlockTokens(css: string, selector: string): Record<string, string> {
  const escaped = selector.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')
  const match = css.match(new RegExp(`${escaped}\\s*\\{([^}]+)\\}`))
  if (!match) {
    throw new Error(`Missing CSS selector block: ${selector}`)
  }
  const tokens: Record<string, string> = {}
  for (const line of match[1]!.split('\n')) {
    const tokenMatch = line.match(/^\s*(--[a-z0-9-]+)\s*:\s*([^;]+);/i)
    if (tokenMatch) {
      tokens[tokenMatch[1]!] = tokenMatch[2]!.trim().toLowerCase()
    }
  }
  return tokens
}

describe('palette metadata single source of truth', () => {
  afterEach(() => {
    applyLocale('zh-CN')
  })

  it('registers all 7 official palettes including newyear with sapphire as default and bilingual labels (R13)', () => {
    expect(PALETTES).toEqual(['sapphire', 'teal', 'indigo', 'terracotta', 'berry', 'graphite', 'newyear'])
    expect(PALETTE_LIST.map((item) => item.id)).toEqual(PALETTES)
    expect(normalizePalette('newyear')).toBe('newyear')
    expect(normalizePalette('unknown-theme')).toBe('sapphire')
    expect(normalizePalette(null)).toBe('sapphire')

    expect(PALETTE_META.newyear.name).toBe('新年')
    expect(tr(PALETTE_META.newyear.name)).toBe('新年')
    applyLocale('en')
    expect(tr(PALETTE_META.newyear.name)).toBe('New Year')

    for (const dark of [false, true]) {
      const favicon = decodeURIComponent(paletteFaviconDataUrl('newyear', dark))
      for (const stop of PALETTE_META.newyear[dark ? 'dark' : 'light'].brandTile) {
        expect(favicon).toContain(stop)
      }
    }
  })

  it('keeps text at 4.5:1 and focus rings at 3:1 for every palette in light and dark (R1, R13)', () => {
    const tokensCss = readFileSync(resolve(process.cwd(), 'src/styles/tokens.css'), 'utf8')
    const palettesCss = readFileSync(resolve(process.cwd(), 'src/styles/palettes.css'), 'utf8')
    const root = extractBlockTokens(tokensCss, ':root')
    // The ring is the solid accent; a translucent one would fall below 3:1.
    expect(root['--accent-ring']).toBe('var(--accent)')

    const over = (rgba: string, base: string) => {
      const [red, green, blue, alpha] = rgba.match(/[\d.]+/g)!.map(Number)
      const under = base.slice(1).match(/.{2}/g)!.map((pair) => parseInt(pair, 16))
      return `#${[red!, green!, blue!].map((channel, i) => Math.round(channel * alpha! + under[i]! * (1 - alpha!)).toString(16).padStart(2, '0')).join('')}`
    }
    for (const id of PALETTES) {
      for (const mode of ['light', 'dark'] as const) {
        const prefix = mode === 'light' ? ':root' : ":root[data-theme='dark']"
        const tokens = {
          ...root,
          ...(mode === 'dark' ? extractBlockTokens(tokensCss, prefix) : {}),
          ...(id === 'sapphire' ? {} : extractBlockTokens(palettesCss, `${prefix}[data-palette='${id}']`)),
        }
        expect(tokens['--accent-ring'], `${id}.${mode} ring`).toBe('var(--accent)')
        expect(
          contrastRatio(tokens['--on-accent']!, tokens['--accent']!),
          `${id}.${mode} --on-accent on --accent`,
        ).toBeGreaterThanOrEqual(4.5)
        const solid = ['--bg', '--chrome', '--surface', '--surface-2'].map((name) => [name, tokens[name]!] as const)
        const filled = solid.slice(0, 3).flatMap(([name, value]) =>
          ['--accent-soft', '--control-track', '--hover'].map((fill) => [`${fill} on ${name}`, over(tokens[fill]!, value)] as const))
        for (const [name, background] of [...solid, ...filled]) {
          for (const ink of ['--text', '--text-2', '--text-3', '--accent-ink']) {
            // Fills inside the sidebar use --text and --text-2; secondary gray stays on the plain sidebar.
            if (ink === '--text-3' && name.endsWith(' on --chrome')) continue
            expect(contrastRatio(tokens[ink]!, background), `${id}.${mode} ${ink} on ${name}`).toBeGreaterThanOrEqual(4.5)
          }
          expect(contrastRatio(tokens['--accent']!, background), `${id}.${mode} focus ring on ${name}`).toBeGreaterThanOrEqual(3)
        }
        // Tinted choices also sit on the second fill level, e.g. selected nodes.
        const share = Number(tokens['--accent-tint']!.match(/([\d.]+)%/)![1]) / 100
        const accent = tokens['--accent']!.slice(1).match(/.{2}/g)!.map((pair) => parseInt(pair, 16)).join(', ')
        for (const [name, fill] of [['--accent-soft', tokens['--accent-soft']!], ['--accent-tint', `rgba(${accent}, ${share})`]] as const) {
          for (const base of ['--surface', '--surface-2']) {
            const background = over(fill, tokens[base]!)
            for (const ink of ['--text', '--text-2', '--text-3', '--accent-ink']) {
              expect(contrastRatio(tokens[ink]!, background), `${id}.${mode} ${ink} on ${name} over ${base}`).toBeGreaterThanOrEqual(4.5)
            }
          }
        }
        // The active segment is a fill of its own in dark mode and the group color in light mode.
        const segment = tokens['--segment-active-bg']!
        expect(segment, `${id}.${mode} segment`).toMatch(HEX_COLOR)
        for (const ink of ['--text', '--accent-ink']) {
          expect(contrastRatio(tokens[ink]!, segment), `${id}.${mode} ${ink} on the active segment`).toBeGreaterThanOrEqual(4.5)
        }
        // Latency and states are plain text, so they sit right on the row: also hovered, selected or in a filled field.
        const rows = ['--bg', '--surface', '--surface-2'].flatMap((name) =>
          ['--accent-soft', '--control-track', '--hover'].map((fill) => [`${fill} on ${name}`, over(tokens[fill]!, tokens[name]!)] as const))
        for (const ink of ['--good-ink', '--fair-ink', '--poor-ink', '--text-3']) {
          for (const [name, background] of [...solid, ...rows]) {
            expect(contrastRatio(tokens[ink]!, background), `${id}.${mode} ${ink} on ${name}`).toBeGreaterThanOrEqual(4.5)
          }
        }
      }
    }
  })

  it('keeps Rust palette_tile_stops in src-tauri/src/lib.rs strictly synchronized with PALETTE_META brandTile stops', () => {
    const rustSource = readFileSync(resolve(process.cwd(), 'src-tauri/src/lib.rs'), 'utf8')
    const fnMatch = rustSource.match(/fn palette_tile_stops\([^)]*\)[^{]*\{([\s\S]*?)\n\}/)
    expect(fnMatch, 'palette_tile_stops function in src-tauri/src/lib.rs').toBeTruthy()
    const body = fnMatch![1]!

    const hexToRgbTuple = (hex: string) => {
      const [r, g, b] = hex
        .slice(1)
        .match(/.{2}/g)!
        .map((pair) => parseInt(pair, 16))
      return `[${r}.0, ${g}.0, ${b}.0]`
    }

    for (const id of PALETTES) {
      const rustKey = id === 'sapphire' ? '_' : `"${id}"`
      for (const dark of [false, true]) {
        const stops = PALETTE_META[id][dark ? 'dark' : 'light'].brandTile
        const expectedArray = `[${stops.map(hexToRgbTuple).join(', ')}]`
        const expectedArm = `(${rustKey}, ${dark}) => ${expectedArray},`
        expect(body, `${id}.${dark ? 'dark' : 'light'} Rust tile stops`).toContain(expectedArm)
      }
    }
  })
})
