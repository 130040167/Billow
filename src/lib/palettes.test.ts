import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'
import { describe, expect, it } from 'vitest'
import {
  getPaletteMeta,
  getPlatformSurfaceBg,
  NEUTRAL_DARK,
  NEUTRAL_LIGHT,
  PALETTE_LIST,
  PALETTE_META,
  paletteFaviconDataUrl,
  type PaletteToneMeta,
} from './palettes'
import { PALETTES, type PalettePreference } from './types'
import { UI_PLATFORMS } from './ui/platform'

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

function extractBrandTileStops(brandTileValue: string | undefined, label: string): string[] {
  expect(brandTileValue, `${label} --brand-tile`).toBeTruthy()
  const stops = brandTileValue!.match(/#[0-9a-f]{6}/gi) ?? []
  expect(stops, `${label} --brand-tile stops`).toHaveLength(3)
  return stops.map((hex) => hex.toLowerCase())
}

function assertTokensMatchMeta(tokens: Record<string, string>, meta: PaletteToneMeta, label: string) {
  expect(tokens['--bg'], `${label} --bg`).toBe(meta.bg.toLowerCase())
  expect(tokens['--chrome'], `${label} --chrome`).toBe(meta.chrome.toLowerCase())
  expect(tokens['--surface'], `${label} --surface`).toBe(meta.surface.toLowerCase())
  expect(tokens['--accent'], `${label} --accent`).toBe(meta.accent.toLowerCase())
  expect(tokens['--on-accent'], `${label} --on-accent`).toBe(meta.onAccent.toLowerCase())
  expect(tokens['--text'], `${label} --text`).toBe(meta.text.toLowerCase())
  expect(extractBrandTileStops(tokens['--brand-tile'], label), `${label} brandTile stops`).toEqual(
    meta.brandTile.map((hex) => hex.toLowerCase()),
  )
  assertGradMatchesMeta(tokens, meta, label)
}

function assertGradMatchesMeta(tokens: Record<string, string>, meta: PaletteToneMeta, label: string) {
  expect(tokens['--grad-a'], `${label} --grad-a`).toBe(meta.grad[0].toLowerCase())
  expect(tokens['--grad-b'], `${label} --grad-b`).toBe(meta.grad[1].toLowerCase())
}

describe('palette metadata single source of truth', () => {
  it('defines complete light and dark metadata for all 6 palettes in canonical order', () => {
    expect(Object.keys(PALETTE_META)).toEqual([...PALETTES])
    expect(PALETTE_LIST.map((item) => item.id)).toEqual([...PALETTES])

    for (const id of PALETTES) {
      const meta = PALETTE_META[id]
      expect(meta.id).toBe(id)
      expect(meta.name.trim().length).toBeGreaterThan(0)
      for (const mode of ['light', 'dark'] as const) {
        const tone = meta[mode]
        for (const key of ['bg', 'chrome', 'surface', 'accent', 'onAccent', 'text'] as const) {
          expect(tone[key], `${id}.${mode}.${key}`).toMatch(HEX_COLOR)
        }
        expect(tone.brandTile, `${id}.${mode}.brandTile`).toHaveLength(3)
        for (const stop of tone.brandTile) {
          expect(stop, `${id}.${mode}.brandTile stop`).toMatch(HEX_COLOR)
        }
        expect(tone.grad, `${id}.${mode}.grad`).toHaveLength(2)
        for (const stop of tone.grad) {
          expect(stop, `${id}.${mode}.grad stop`).toMatch(HEX_COLOR)
        }
        expect(tone.grad[0], `${id}.${mode}.grad distinct stops`).not.toBe(tone.grad[1])
      }
    }

    // Default sapphire gradient stays within Apple's crisp system blue family.
    expect(PALETTE_META.sapphire.light.grad).toEqual(['#2997ff', '#0071e3'])
    expect(getPaletteMeta('indigo')).toBe(PALETTE_META.indigo)
    expect(getPaletteMeta('unknown')).toBe(PALETTE_META.sapphire)
    expect(getPaletteMeta(null)).toBe(PALETTE_META.sapphire)
  })

  it('satisfies contrast and surface luminance hierarchy constraints across all 12 light/dark combinations', () => {
    for (const id of PALETTES) {
      const meta = PALETTE_META[id]

      // Light mode (crisp porcelain & cool slate): chrome < bg < surface
      const lightChrome = relativeLuminance(meta.light.chrome)
      const lightBg = relativeLuminance(meta.light.bg)
      const lightSurface = relativeLuminance(meta.light.surface)
      expect(lightChrome, `${id}.light chrome < bg`).toBeLessThan(lightBg)
      expect(lightBg, `${id}.light bg < surface`).toBeLessThan(lightSurface)
      expect(lightBg, `${id}.light bg luminance`).toBeGreaterThan(0.88)

      // Dark mode (deep cool obsidian): bg <= chrome < surface, grouped cards lift off the canvas
      const darkChrome = relativeLuminance(meta.dark.chrome)
      const darkBg = relativeLuminance(meta.dark.bg)
      const darkSurface = relativeLuminance(meta.dark.surface)
      expect(darkBg, `${id}.dark bg <= chrome`).toBeLessThanOrEqual(darkChrome)
      expect(darkChrome, `${id}.dark chrome < surface`).toBeLessThan(darkSurface)
      expect(darkBg, `${id}.dark bg luminance`).toBeLessThan(0.01)
      expect(darkSurface, `${id}.dark surface luminance`).toBeLessThan(0.05)

      // Neutral surfaces: palettes never tint the canvas or cards (cool slate-charcoal stays neutral across all palettes)
      for (const mode of ['light', 'dark'] as const) {
        const tone = meta[mode]
        const neutral = mode === 'light' ? NEUTRAL_LIGHT : NEUTRAL_DARK
        for (const surfaceKey of ['bg', 'chrome', 'surface'] as const) {
          const rgb = tone[surfaceKey]
            .slice(1)
            .match(/.{2}/g)!
            .map((pair) => parseInt(pair, 16))
          const spread = Math.max(...rgb) - Math.min(...rgb)
          expect(spread, `${id}.${mode}.${surfaceKey} RGB cast spread`).toBeLessThanOrEqual(14)
          if (mode === 'light') {
            expect(rgb[2]!, `${id}.light.${surfaceKey} avoids warm-yellow cast`).toBeGreaterThanOrEqual(
              Math.max(rgb[0]!, rgb[1]!),
            )
          }
          expect(tone[surfaceKey], `${id}.${mode} shares neutral ${surfaceKey}`).toBe(neutral[surfaceKey])
        }
        expect(contrastRatio(tone.accent, tone.onAccent), `${id}.${mode} accent/onAccent`).toBeGreaterThanOrEqual(4.5)
        expect(contrastRatio(tone.accent, tone.surface), `${id}.${mode} accent/surface`).toBeGreaterThanOrEqual(3.0)
        expect(contrastRatio(tone.text, tone.bg), `${id}.${mode} text/bg`).toBeGreaterThanOrEqual(10.0)
        expect(contrastRatio(tone.text, tone.surface), `${id}.${mode} text/surface`).toBeGreaterThanOrEqual(10.0)
      }
    }
  })

  it('stays strictly synchronized with tokens.css (neutral + sapphire) and palettes.css (accents only)', () => {
    const tokensCss = readFileSync(resolve(process.cwd(), 'src/styles/tokens.css'), 'utf8')
    const palettesCss = readFileSync(resolve(process.cwd(), 'src/styles/palettes.css'), 'utf8')

    // Default palette (sapphire) and neutral surfaces live in tokens.css
    assertTokensMatchMeta(extractBlockTokens(tokensCss, ':root'), PALETTE_META.sapphire.light, 'sapphire.light')
    assertTokensMatchMeta(extractBlockTokens(tokensCss, ":root:not([data-theme='light'])"), PALETTE_META.sapphire.dark, 'sapphire.dark (media)')
    assertTokensMatchMeta(extractBlockTokens(tokensCss, ":root[data-theme='dark']"), PALETTE_META.sapphire.dark, 'sapphire.dark (explicit)')

    // Alternate 5 palettes only override accent/tint tokens in palettes.css
    const alternatePalettes: Exclude<PalettePreference, 'sapphire'>[] = ['teal', 'indigo', 'terracotta', 'berry', 'graphite']
    const assertAccentOnly = (tokens: Record<string, string>, meta: PaletteToneMeta, label: string) => {
      expect(tokens['--accent'], `${label} --accent`).toBe(meta.accent.toLowerCase())
      expect(tokens['--on-accent'], `${label} --on-accent`).toBe(meta.onAccent.toLowerCase())
      expect(extractBrandTileStops(tokens['--brand-tile'], label), `${label} brandTile stops`).toEqual(
        meta.brandTile.map((hex) => hex.toLowerCase()),
      )
      assertGradMatchesMeta(tokens, meta, label)
      for (const name of Object.keys(tokens)) {
        expect(name, `${label} overrides only accent/tint tokens`).toMatch(/^--(accent|on-accent|brand-tile|grad-[ab]$|data-up|data-down|tint-)/)
      }
    }
    for (const id of alternatePalettes) {
      assertAccentOnly(extractBlockTokens(palettesCss, `:root[data-palette='${id}']`), PALETTE_META[id].light, `${id}.light`)
      assertAccentOnly(
        extractBlockTokens(palettesCss, `:root:not([data-theme='light'])[data-palette='${id}']`),
        PALETTE_META[id].dark,
        `${id}.dark (media)`,
      )
      assertAccentOnly(
        extractBlockTokens(palettesCss, `:root[data-theme='dark'][data-palette='${id}']`),
        PALETTE_META[id].dark,
        `${id}.dark (explicit)`,
      )
    }
  })

  it('keeps tokens.css the only token source and meets WCAG AA for --text-3 and danger buttons', () => {
    const tokensCss = readFileSync(resolve(process.cwd(), 'src/styles/tokens.css'), 'utf8')
    const palettesCss = readFileSync(resolve(process.cwd(), 'src/styles/palettes.css'), 'utf8')
    const baseCss = readFileSync(resolve(process.cwd(), 'src/styles/base.css'), 'utf8')
    const viewsCss = readFileSync(resolve(process.cwd(), 'src/styles/views.css'), 'utf8')
    const componentsCss = readFileSync(resolve(process.cwd(), 'src/styles/components.css'), 'utf8')
    const pageSheets = ['shared', 'home', 'proxies', 'profiles', 'rules', 'activity', 'settings', 'diagnostics']
      .map((name) => [`views/${name}.css`, readFileSync(resolve(process.cwd(), `src/styles/views/${name}.css`), 'utf8')] as const)
    const pageCss = (name: string) => pageSheets.find(([label]) => label === `views/${name}.css`)![1]

    // No other stylesheet redefines the base tokens.
    const baseTokens = /^\s*--(bg|chrome|surface|surface-2|sunken|text|text-2|text-3|border|font|mono|radius-[a-z]+|space-\d|text-(xs|sm|md|base|lg|xl|2xl|3xl)|control-h(-sm)?|input-h(-sm)?|toggle-[whk][a-z]*|rule-row-h|conn-row-h|menu-item-h|tab-h|group-gap|tighten|node-min|profile-min|content-max|font-min|dur-[a-z]+|ease|shadow-(sm|md|lg)|good|fair|poor)\s*:/m
    for (const [label, css] of [
      ['palettes.css', palettesCss],
      ['base.css', baseCss],
      ['views.css', viewsCss],
      ['components.css', componentsCss],
      ...pageSheets,
    ] as const) {
      expect(css, `${label} must not define base tokens`).not.toMatch(baseTokens)
    }

    const blocks: Array<{ label: string; tokens: Record<string, string> }> = [
      { label: 'light', tokens: extractBlockTokens(tokensCss, ':root') },
      { label: 'dark (media)', tokens: extractBlockTokens(tokensCss, ":root:not([data-theme='light'])") },
      { label: 'dark (explicit)', tokens: extractBlockTokens(tokensCss, ":root[data-theme='dark']") },
    ]
    for (const { label, tokens } of blocks) {
      const text3 = tokens['--text-3']!
      expect(text3, `${label} --text-3`).toMatch(HEX_COLOR)
      expect(contrastRatio(text3, tokens['--bg']!), `${label} text-3/bg`).toBeGreaterThanOrEqual(4.5)
      expect(contrastRatio(text3, tokens['--surface']!), `${label} text-3/surface`).toBeGreaterThanOrEqual(4.5)
      expect(contrastRatio(text3, tokens['--surface-2']!), `${label} text-3/surface-2`).toBeGreaterThanOrEqual(4.5)
      expect(contrastRatio(tokens['--danger-bg']!, '#ffffff'), `${label} danger contrast`).toBeGreaterThanOrEqual(4.5)
      expect(contrastRatio(tokens['--danger-hover']!, '#ffffff'), `${label} danger-hover contrast`).toBeGreaterThanOrEqual(4.5)
    }

    // Tokens of earlier looks are absent from every stylesheet.
    const allViewSheets = [
      ['tokens.css', tokensCss],
      ['palettes.css', palettesCss],
      ['base.css', baseCss],
      ['views.css', viewsCss],
      ['components.css', componentsCss],
      ...pageSheets,
    ] as const
    for (const token of [
      '--brand-gradient',
      '--orb-fill-off',
      '--orb-shadow-off',
      '--hero-stage-off',
      '--radius-dock',
      '--bg-glow',
      '--soft-card',
      '--soft-blur',
      '--bad-soft',
      '--bad-ink',
      '--card-elevation',
      '--hero-ambient',
      '--hero-glow',
      '--hero-wash',
      '--primary-gradient',
      '--primary-shadow',
    ]) {
      for (const [label, css] of allViewSheets) {
        expect(css, `${label} ${token}`).not.toContain(token)
      }
    }

    // Contrast, focus, reduced-motion, and layout invariants.
    expect(baseCss).toMatch(/\.toggle\.on \.toggle-knob\s*\{[^}]*background:\s*var\(--on-accent\)/)
    expect(baseCss).toContain('@keyframes reduced-pulse')
    expect(pageCss('profiles')).not.toMatch(/\.profile:focus\s*\{/)
    // Rows draw their own ring inside the group, which clips them.
    expect(componentsCss).toMatch(/\.list-row-hit:focus-visible::after\s*\{[^}]*outline:\s*2px solid var\(--accent-ring\)/)
    expect(pageCss('activity')).not.toMatch(/\.conn-list \.conn\s*\{[^}]*(?<!min-)height:\s*92px/)
    const homeCss = pageCss('home')
    // Home card order comes from the template; wide windows render the Bento cockpit grid over groups + data strip.
    expect(homeCss.replace(/@container main[^{]*\{(?:[^{}]|\{[^{}]*\})*\}/g, '')).not.toMatch(/display:\s*contents/)
    expect(homeCss).not.toMatch(/(^|[;{\s])order:/m)
    expect(homeCss).toContain('.home-connect')
    expect(homeCss).toContain('.home-hero-card')
    expect(homeCss).toContain('.home-telemetry-card')
    expect(homeCss).toContain('.home-info-grid')
  })

  it('keeps unified translucent glass secondary text AA-readable and feeds palette gradients to appearance previews', () => {
    const tokensCss = readFileSync(resolve(process.cwd(), 'src/styles/tokens.css'), 'utf8')
    const palettesCss = readFileSync(resolve(process.cwd(), 'src/styles/palettes.css'), 'utf8')
    const light = extractBlockTokens(tokensCss, ':root')
    const dark = extractBlockTokens(tokensCss, ":root[data-theme='dark']")
    const darkMedia = extractBlockTokens(tokensCss, ":root:not([data-theme='light'])")
    expect(darkMedia['--text-3']).toBe(dark['--text-3'])
    // Fills inside groups (Apple systemGray6 / systemGray5 light & dark).
    expect(light['--surface-2']).toBe('#f2f2f7')
    expect(light['--sunken']).toBe('#e5e5ea')
    expect(dark['--surface-2']).toBe('#2c2c2e')
    expect(dark['--sunken']).toBe('#3a3a3c')

    // Tinted fills under secondary text.
    for (const bg of ['#ffffff', '#edf3fa', '#eceef8']) {
      expect(contrastRatio(light['--text-3']!, bg), `light text-3 on ${bg}`).toBeGreaterThanOrEqual(4.5)
      expect(contrastRatio(light['--text-2']!, bg), `light text-2 on ${bg}`).toBeGreaterThanOrEqual(7)
    }
    // Light & dark semantic status pills and tinted icon pills stay AA-readable over composited soft fills on --surface and --bg.
    const compositeRgba = (rgba: string, bgHex: string) => {
      const match = rgba.match(/rgba\(\s*(\d+)\s*,\s*(\d+)\s*,\s*(\d+)\s*,\s*([0-9.]+)\s*\)/i)
      expect(match, `valid rgba ${rgba}`).not.toBeNull()
      const fg = [Number(match![1]), Number(match![2]), Number(match![3])]
      const alpha = Number(match![4])
      const bg = bgHex.slice(1).match(/.{2}/g)!.map((p) => parseInt(p, 16))
      return `#${[0, 1, 2].map((i) => Math.round(fg[i]! * alpha + bg[i]! * (1 - alpha)).toString(16).padStart(2, '0')).join('')}`
    }
    const semanticPairs = [
      ['--good-ink', '--good-soft'],
      ['--fair-ink', '--fair-soft'],
      ['--poor-ink', '--poor-soft'],
      ['--tint-violet-ink', '--tint-violet'],
      ['--tint-amber-ink', '--tint-amber'],
      ['--tint-cyan-ink', '--tint-cyan'],
      ['--tint-blue-ink', '--tint-blue'],
      ['--tint-pink-ink', '--tint-pink'],
    ] as const
    for (const [modeLabel, toneTokens] of [
      ['light', light],
      ['dark', dark],
    ] as const) {
      for (const [inkKey, softKey] of semanticPairs) {
        for (const baseHex of [toneTokens['--surface']!, toneTokens['--bg']!]) {
          const surface = compositeRgba(toneTokens[softKey]!, baseHex)
          expect(
            contrastRatio(toneTokens[inkKey]!, surface),
            `${modeLabel} ${inkKey} on ${softKey} over ${baseHex}`,
          ).toBeGreaterThanOrEqual(4.5)
        }
      }
    }

    // All 6 palettes' --accent-ink meets WCAG AA on composited --accent-soft and directly over --surface/--bg in light & dark.
    for (const id of PALETTES) {
      const lightPalette = id === 'sapphire' ? light : { ...light, ...extractBlockTokens(palettesCss, `:root[data-palette='${id}']`) }
      const darkPalette =
        id === 'sapphire' ? dark : { ...dark, ...extractBlockTokens(palettesCss, `:root[data-theme='dark'][data-palette='${id}']`) }
      for (const [modeLabel, toneTokens] of [
        ['light', lightPalette],
        ['dark', darkPalette],
      ] as const) {
        for (const baseHex of [toneTokens['--surface']!, toneTokens['--bg']!]) {
          const softSurface = compositeRgba(toneTokens['--accent-soft']!, baseHex)
          expect(
            contrastRatio(toneTokens['--accent-ink']!, softSurface),
            `${id}.${modeLabel} --accent-ink on --accent-soft over ${baseHex}`,
          ).toBeGreaterThanOrEqual(4.5)
          expect(
            contrastRatio(toneTokens['--accent-ink']!, baseHex),
            `${id}.${modeLabel} --accent-ink on ${baseHex}`,
          ).toBeGreaterThanOrEqual(4.5)
        }
      }
    }

    for (const bg of ['#0b0b0d', '#1c1c1e', '#2c2c2e']) {
      expect(contrastRatio(dark['--text-3']!, bg), `dark text-3 on ${bg}`).toBeGreaterThanOrEqual(4.5)
      expect(contrastRatio(dark['--text-2']!, bg), `dark text-2 on ${bg}`).toBeGreaterThanOrEqual(7)
    }

    // System dark (@media prefers-color-scheme: dark) and explicit dark ([data-theme='dark']) stay in exact token parity.
    expect(darkMedia, 'tokens.css root dark media vs explicit').toEqual(dark)
    for (const id of ['teal', 'indigo', 'terracotta', 'berry', 'graphite'] as const) {
      expect(
        extractBlockTokens(palettesCss, `:root:not([data-theme='light'])[data-palette='${id}']`),
        `palettes.css ${id} dark media vs explicit`,
      ).toEqual(extractBlockTokens(palettesCss, `:root[data-theme='dark'][data-palette='${id}']`))
    }

    // The appearance preview feeds each palette's light/dark gradient & brand stops to unified desktop + mobile previews.
    const appearancePane = readFileSync(resolve(process.cwd(), 'src/views/settings/AppearancePane.vue'), 'utf8')
    for (const binding of [
      "'--pv-grad-a': item.grad[0]",
      "'--pv-grad-b': item.grad[1]",
      "'--pv-dark-grad-a': item.darkGrad[0]",
      "'--pv-dark-grad-b': item.darkGrad[1]",
      "'--pv-brand-a': item.brandTile[0]",
      "'--pv-brand-c': item.brandTile[2]",
      "'--pv-dark-brand-a': item.darkBrandTile[0]",
      "'--pv-dark-brand-c': item.darkBrandTile[2]",
    ]) {
      expect(appearancePane, binding).toContain(binding)
    }
    expect(palettesCss).toContain('var(--pv-grad-a)')
    expect(palettesCss).toContain('var(--pv-grad-b)')
    expect(palettesCss).toContain('var(--pv-dark-grad-a)')
    expect(palettesCss).toContain('var(--pv-dark-grad-b)')
    expect(palettesCss).toContain('var(--pv-brand-a')
    expect(palettesCss).toContain('var(--pv-dark-brand-a')
  })

  it('generates distinct theme-aware SVG favicon data URLs matching each palette brandTile stops', () => {
    for (const mode of ['light', 'dark'] as const) {
      const dark = mode === 'dark'
      const seen = new Set<string>()
      for (const id of PALETTES) {
        const uri = paletteFaviconDataUrl(id, dark)
        expect(uri, `${id}.${mode} prefix`).toMatch(/^data:image\/svg\+xml,/)
        const decoded = decodeURIComponent(uri.slice('data:image/svg+xml,'.length))
        expect(decoded).toContain('viewBox="0 0 64 64"')
        expect(decoded).toContain('rx="14"')
        expect(decoded).toContain('fill="#FFFFFF"')
        for (const stop of PALETTE_META[id][mode].brandTile) {
          expect(decoded.toLowerCase(), `${id}.${mode} stop ${stop}`).toContain(stop.toLowerCase())
        }
        seen.add(uri)
      }
      expect(seen.size, `${mode} distinct favicons across 6 palettes`).toBe(PALETTES.length)
    }
    // Light and dark favicons differ for the same palette; unknown falls back to sapphire.
    expect(paletteFaviconDataUrl('sapphire', false)).not.toBe(paletteFaviconDataUrl('sapphire', true))
    expect(paletteFaviconDataUrl('unknown', false)).toBe(paletteFaviconDataUrl('sapphire', false))
  })

  it('shares one canvas on every platform, down to the web theme color and the iOS default fill', () => {
    const tokensCss = readFileSync(resolve(process.cwd(), 'src/styles/tokens.css'), 'utf8')
    // Unified Apple Porcelain light and Apple Graphite dark neutral palette.
    expect(NEUTRAL_LIGHT).toEqual({ bg: '#f5f5f7', chrome: '#e9e9ee', surface: '#ffffff', text: '#1d1d1f' })
    expect(NEUTRAL_DARK).toEqual({ bg: '#0b0b0d', chrome: '#141416', surface: '#1c1c1e', text: '#f5f5f7' })

    for (const platform of [...UI_PLATFORMS, 'unknown', null]) {
      expect(getPlatformSurfaceBg(platform, false), `${platform} light`).toBe(NEUTRAL_LIGHT.bg)
      expect(getPlatformSurfaceBg(platform, true), `${platform} dark`).toBe(NEUTRAL_DARK.bg)
    }
    // A platform block may set the native font only, so it cannot bring another canvas back.
    const platformBlocks = [...tokensCss.matchAll(/([^{}]*\[data-(?:platform|ios)[^{}]*)\{([^{}]*)\}/g)]
    expect(platformBlocks.length).toBeGreaterThanOrEqual(UI_PLATFORMS.length)
    for (const [, head, body] of platformBlocks) {
      expect(body, head!.trim()).not.toMatch(/--(bg|chrome|surface|surface-2|sunken|text|text-2|text-3|card-bg|radius-[a-z]+)\s*:/)
    }

    const html = readFileSync(resolve(process.cwd(), 'index.html'), 'utf8')
    expect(html).toContain(`content="${NEUTRAL_LIGHT.bg}" media="(prefers-color-scheme: light)"`)
    expect(html).toContain(`content="${NEUTRAL_DARK.bg}" media="(prefers-color-scheme: dark)"`)
    const swift = readFileSync(resolve(process.cwd(), 'src-tauri/gen/apple/network-extension/Host/BillowMobileBridge.swift'), 'utf8')
    for (const hex of [NEUTRAL_LIGHT.bg, NEUTRAL_DARK.bg]) {
      const [red, green, blue] = hex.slice(1).match(/.{2}/g)!.map((pair) => parseInt(pair, 16))
      expect(swift, hex).toContain(`UIColor(red: ${red}.0 / 255.0, green: ${green}.0 / 255.0, blue: ${blue}.0 / 255.0, alpha: 1)`)
    }
  })

  it('separates borderless groups from the canvas and the canvas from the sidebar', () => {
    expect(contrastRatio(NEUTRAL_LIGHT.bg, NEUTRAL_LIGHT.surface)).toBeGreaterThanOrEqual(1.08)
    expect(contrastRatio(NEUTRAL_DARK.bg, NEUTRAL_DARK.surface)).toBeGreaterThanOrEqual(1.12)
    expect(contrastRatio(NEUTRAL_LIGHT.chrome, NEUTRAL_LIGHT.bg)).toBeGreaterThanOrEqual(1.07)
  })

  it('keeps text at 4.5:1 and focus rings at 3:1 for every palette in light and dark (R1)', () => {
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
