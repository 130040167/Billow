import { readdirSync, readFileSync } from 'node:fs'
import { join } from 'node:path'
import { describe, expect, it } from 'vitest'
import { PALETTE_META } from './lib/palettes'
import { PALETTES } from './lib/types'

const texts = new Map<string, string>()
/** Most checks look at the same sheets and components; each file is read from disk once. */
function read(path: string): string {
  let text = texts.get(path)
  if (text === undefined) {
    text = readFileSync(path, 'utf8')
    texts.set(path, text)
  }
  return text
}

const tree = readdirSync(__dirname, { recursive: true, withFileTypes: true })
  .filter((entry) => entry.isFile() && !entry.name.endsWith('.test.ts'))
  .map((entry) => join(entry.parentPath, entry.name))
function sourceFiles(dir: string, exts: readonly string[]): string[] {
  return tree.filter((path) => path.startsWith(dir) && exts.some((ext) => path.endsWith(ext)))
}

const PAGE_SHEETS = ['shared', 'home', 'proxies', 'profiles', 'rules', 'activity', 'settings', 'diagnostics'] as const

function vueFiles(dir: string): string[] {
  return sourceFiles(dir, ['.vue'])
}

/** Selector of every style rule (descending into @media / @supports, skipping @keyframes), split on top-level commas. */
function styleRuleSelectors(css: string): string[] {
  const out: string[] = []
  const stack: Array<'rule' | 'group' | 'keyframes'> = []
  let prelude = ''
  for (const ch of css) {
    if (ch === '{') {
      const head = prelude.trim()
      const inKeyframes = stack.includes('keyframes')
      if (head.startsWith('@')) {
        stack.push(/^@(-webkit-)?keyframes/.test(head) ? 'keyframes' : 'group')
      } else {
        if (!inKeyframes && stack[stack.length - 1] !== 'rule') out.push(...splitTopLevel(head))
        stack.push('rule')
      }
      prelude = ''
    } else if (ch === '}') {
      stack.pop()
      prelude = ''
    } else if (ch === ';') {
      prelude = ''
    } else {
      prelude += ch
    }
  }
  expect(stack, 'balanced braces').toEqual([])
  return out
}

function splitTopLevel(selectorList: string): string[] {
  const parts: string[] = []
  let level = 0
  let current = ''
  for (const ch of selectorList) {
    if (ch === '(') level += 1
    if (ch === ')') level -= 1
    if (ch === ',' && level === 0) {
      parts.push(current.trim().replace(/\s+/g, ' '))
      current = ''
    } else {
      current += ch
    }
  }
  if (current.trim()) parts.push(current.trim().replace(/\s+/g, ' '))
  return parts
}

describe('design system & stylesheet guards', () => {
  it('never follow a bare :global() with more selector text in Vue scoped styles', () => {
    const offenders = vueFiles(join(__dirname))
      .flatMap((file) =>
        read(file)
          .split('\n')
          .map((line, index) => ({ file, line: index + 1, text: line }))
          .filter(({ text }) => /:global\([^)]*\)\s*[^\s,{]/.test(text)),
      )
      .map(({ file, line, text }) => `${file}:${line} ${text.trim()}`)
    expect(offenders).toEqual([])
  })

  it('covers the page with opaque overlays and bars in every theme and palette, without relying on blur', () => {
    const tokens = read(join(__dirname, 'styles', 'tokens.css'))
    const palettes = read(join(__dirname, 'styles', 'palettes.css'))
    // An overlay is as opaque as the surface of its theme, which every theme and palette gives as a plain hex colour.
    expect(`${tokens}${palettes}`.match(/--overlay-surface:[^;]*;/g)).toEqual(['--overlay-surface: var(--surface);'])
    for (const token of ['--surface', '--bg', '--tabbar-bg']) {
      const values = [...`${tokens}${palettes}`.matchAll(new RegExp(`(?<![\\w-])${token}:\\s*([^;]+);`, 'g'))].map((match) => match[1]!)
      expect(values.length, token).toBeGreaterThanOrEqual(3)
      for (const value of values) expect(value, token).toMatch(/^#[0-9a-f]{6}$/i)
    }
    // Some Android webviews support backdrop-filter on paper only, so nothing uses it.
    const sheets = [...sourceFiles(join(__dirname, 'styles'), ['.css']), ...vueFiles(__dirname)].map((file) => read(file)).join('\n').replace(/\/\*[\s\S]*?\*\//g, '')
    expect(sheets).not.toMatch(/backdrop-filter|var\(--(glass|overlay-glass|surface-solid)/)
    for (const selector of ['.modal', '.palette', '.menu-sheet-cancel', '.menu.sheet', '.select-popover', '.chain-detail', '.quick-picker', '.side-quick-popover', '.floating-menu']) {
      expect(sheets, selector).toMatch(new RegExp(`\\n${selector.replaceAll('.', '\\.')} \\{[^}]*background: var\\(--overlay-surface\\);`))
    }
    for (const selector of ['.mobile-nav-bar', '.compact .back-bar', '.page.proxies .proxies-toolbar']) {
      expect(sheets, selector).toMatch(new RegExp(`\\n${selector.replaceAll('.', '\\.')} \\{[^}]*background: var\\(--bg\\);`))
    }
  })

  it('enforces end-to-end cross-view convergence, balanced stylesheets, and zero undefined CSS token drift', () => {
    const allStylesheets = [
      'styles/tokens.css',
      'styles/palettes.css',
      'styles/base.css',
      'styles/views.css',
      'styles/components.css',
      ...PAGE_SHEETS.map((name) => `styles/views/${name}.css`),
    ]
    for (const rel of allStylesheets) {
      const css = read(join(__dirname, rel)).replace(/\/\*[\s\S]*?\*\//g, '')
      const selectors = styleRuleSelectors(css)
      if (rel !== 'styles/views.css') {
        expect(selectors.length, `${rel} parses cleanly`).toBeGreaterThan(0)
      }
    }

    // Cross-view convergence invariants: unified Home focal control center, aligned virtualization rows, valid BackupSection danger tokens.
    const homeVue = read(join(__dirname, 'views', 'HomeView.vue'))
    expect(homeVue).toContain('home-control-center')
    expect(homeVue).toContain('home-telemetry')
    expect(homeVue).not.toContain('home-mobile-soft.css')

    expect(read(join(__dirname, 'styles', 'views', 'rules.css'))).toMatch(/\.rule-row\s*\{[^}]*height:\s*var\(--rule-row-h\);/)
    expect(read(join(__dirname, 'styles', 'views', 'settings.css'))).toMatch(/\.app-row\s*\{[^}]*height:\s*72px;/)

    const backupVue = read(join(__dirname, 'components', 'BackupSection.vue'))
    const base = read(join(__dirname, 'styles', 'base.css'))
    expect(backupVue).toMatch(/class="field-error[^"]*" role="alert" data-testid="webdav-sync-error"/)
    expect(base).toMatch(/\.field-error\s*\{[^}]*color:\s*var\(--poor-ink\);/)

    // Ban all deleted mobile-soft patches, legacy hero glows, and undefined danger tokens across all non-test source files.
    const bannedPatterns: Array<{ label: string; pattern: RegExp }> = [
      { label: 'mobile-soft reference', pattern: /mobile-soft/i },
      { label: 'home-mobile-soft reference', pattern: /home-mobile-soft/i },
      { label: 'mobileSoft branch', pattern: /\bmobileSoft\b/ },
      { label: '.home-soft selector', pattern: /\.home-soft\b/ },
      { label: '--soft-card token', pattern: /--soft-card\b/ },
      { label: '--soft-blur token', pattern: /--soft-blur\b/ },
      { label: '--bad-soft token', pattern: /--bad-soft\b/ },
      { label: '--bad-ink token', pattern: /--bad-ink\b/ },
      { label: '--table-column token (vertical table gridlines removed in R1)', pattern: /--table-column\b/ },
      { label: 'var(--hero-glow)', pattern: /var\(--hero-glow\)/ },
      { label: 'var(--hero-wash)', pattern: /var\(--hero-wash\)/ },
      { label: '--ambient-canvas token (decorative canvas gradient removed in R1)', pattern: /--ambient-canvas\b/ },
      { label: 'group shadow token', pattern: /--card-elevation\b/ },
      { label: 'gradient fill token', pattern: /--primary-gradient\b/ },
    ]
    const allSources = sourceFiles(__dirname, ['.css', '.vue', '.ts'])
    const bannedHits: string[] = []
    const definedTokens = new Set<string>()
    for (const file of allSources) {
      const text = read(file)
      for (const { label, pattern } of bannedPatterns) {
        if (pattern.test(text)) bannedHits.push(`${file}: ${label}`)
      }
      for (const match of text.matchAll(/(--[a-z0-9-]+)\s*:/gi)) definedTokens.add(match[1]!)
      for (const match of text.matchAll(/['"](--[a-z0-9-]+)['"]\s*:/gi)) definedTokens.add(match[1]!)
      for (const match of text.matchAll(/setProperty\(\s*['"](--[a-z0-9-]+)['"]/gi)) definedTokens.add(match[1]!)
    }
    expect(bannedHits, 'zero legacy patch or undefined token references').toEqual([])

    // Every var(--token) without a fallback in CSS and Vue files must resolve to a defined custom property.
    const undefinedRefs: string[] = []
    for (const file of sourceFiles(__dirname, ['.css', '.vue'])) {
      const text = read(file)
      for (const match of text.matchAll(/var\(\s*(--[a-z0-9-]+)(\s*,[^)]+)?\)/gi)) {
        const token = match[1]!
        const hasFallback = Boolean(match[2])
        if (!hasFallback && !definedTokens.has(token)) {
          undefinedRefs.push(`${file}: var(${token})`)
        }
      }
    }
    expect(undefinedRefs, 'all non-fallback CSS custom properties are defined').toEqual([])
  })
})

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

function mixHex(fg: string, pct: number, bg: string): string {
  const a = fg.slice(1).match(/.{2}/g)!.map((pair) => parseInt(pair, 16))
  const b = bg.slice(1).match(/.{2}/g)!.map((pair) => parseInt(pair, 16))
  const ratio = pct / 100
  return `#${[0, 1, 2].map((i) => Math.round(a[i]! * ratio + b[i]! * (1 - ratio)).toString(16).padStart(2, '0')).join('')}`
}

function extractBlockTokens(css: string, selector: string): Record<string, string> {
  const escaped = selector.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')
  const match = css.match(new RegExp(`${escaped}\\s*\\{([^}]+)\\}`))
  expect(match, `CSS block for ${selector}`).toBeTruthy()
  const tokens: Record<string, string> = {}
  for (const line of match![1]!.split('\n')) {
    const tokenMatch = line.match(/^\s*(--[a-z0-9-]+)\s*:\s*([^;]+);/i)
    if (tokenMatch) tokens[tokenMatch[1]!] = tokenMatch[2]!.trim().toLowerCase()
  }
  return tokens
}

describe('modern native elevation, atmosphere tokens & reduced motion (R1)', () => {
  const css = sourceFiles(join(__dirname, 'styles'), ['.css']).map((file) => read(file)).join('\n')
  const bodiesOf = (selector: string) =>
    [...css.matchAll(/([^{}]+)\{([^{}]*)\}/g)]
      .filter(([, head]) => head!.split(',').some((part) => part.trim().endsWith(selector)))
      .map(([, , body]) => body!)

  it('provides tokenized card borders and restrained elevation while suppressing nested modal card shadows', () => {
    const tokens = read(join(__dirname, 'styles', 'tokens.css')).replace(/\/\*[\s\S]*?\*\//g, '')
    const declared = (token: string) => [...tokens.matchAll(new RegExp(`(?<![\\w-])${token}:\\s*([^;]+);`, 'g'))].map((match) => match[1]!.trim())

    // Card hairline border is shared across themes and darkened in high-contrast modes, where shadows flatten.
    expect(declared('--card-border-subtle')).toEqual(['var(--border)', 'var(--border-strong)'])
    expect(tokens).toMatch(/@media \(prefers-contrast: more\), \(forced-colors: active\) \{\s*:root:root:root \{\s*--card-border: var\(--border-strong\);\s*--card-border-subtle: var\(--border-strong\);\s*--card-highlight: none;\s*--card-shadow: none;/)

    // Restrained elevation tokens exist in light, system dark, explicit dark, and high-contrast reset.
    for (const token of ['--card-highlight', '--card-shadow', '--card-shadow-hover']) {
      const vals = declared(token)
      expect(vals.length, token).toBe(4)
      expect(vals[3], `${token} high-contrast`).toBe('none')
    }

    // Connection-state atmosphere tokens are declared for idle, sysproxy, TUN and bare kernel states.
    for (const token of [
      '--hero-state-accent',
      '--hero-state-tint',
      '--hero-state-idle-accent',
      '--hero-state-idle-tint',
      '--hero-state-proxy-accent',
      '--hero-state-proxy-tint',
      '--hero-state-tun-accent',
      '--hero-state-tun-tint',
      '--hero-state-bare-accent',
      '--hero-state-bare-tint',
    ]) {
      expect(declared(token).length, token).toBeGreaterThanOrEqual(1)
    }

    // Primary surface cards carry both the subtle hairline border and tokenized elevation.
    for (const selector of ['.card', '.sgroup-card', '.grouped-list-body', '.detail-panel', '.side-status']) {
      const bodies = bodiesOf(selector).filter((body) => /background:\s*var\(--(card-bg|surface)\)/.test(body))
      expect(bodies.length, selector).toBeGreaterThan(0)
      for (const body of bodies) {
        expect(body, selector).toMatch(/border:\s*1px solid var\(--card-border-subtle\);/)
        expect(body, selector).toMatch(/box-shadow:\s*var\(--card-(highlight|shadow)\);/)
      }
    }
    for (const selector of ['.tool-shortcut']) {
      const bodies = bodiesOf(selector).filter((body) => /background:\s*var\(--(card-bg|surface)\)/.test(body))
      expect(bodies.length, selector).toBeGreaterThan(0)
      for (const body of bodies) {
        expect(body, selector).toMatch(/border:\s*1px solid var\(--card-border-subtle\);/)
      }
    }

    // Nested cards inside modals keep a flat inset surface without stacking shadows.
    const base = read(join(__dirname, 'styles', 'base.css'))
    expect(base).toMatch(/\.modal :is\(\.card, \.sgroup-card\)\s*\{[^}]*background:\s*var\(--surface-2\);[^}]*box-shadow:\s*none;/)

    // Whatever else is drawn as a card, in a stylesheet or a component, keeps the subtle hairline border.
    const inCard = ['.rule-scroll', '.page.proxies .group.open .group-head']
    let cards = 0
    for (const file of sourceFiles(join(__dirname), ['.css', '.vue'])) {
      const text = read(file)
      const styles = file.endsWith('.vue') ? [...text.matchAll(/<style[^>]*>([\s\S]*?)<\/style>/g)].map(([, style]) => style).join('\n') : text
      for (const [, head, body] of styles.replace(/\/\*[\s\S]*?\*\//g, '').matchAll(/([^{}]+)\{([^{}]*)\}/g)) {
        if (!/background(-color)?:\s*var\(--(card-bg|surface)\)/.test(body!) || !/border-radius:[^;]*var\(--radius-card\)/.test(body!)) continue
        const name = head!.trim().replace(/\s+/g, ' ')
        if (inCard.includes(name)) continue
        cards += 1
        expect(body, `${file}: ${name}`).toMatch(/border:\s*1px solid var\(--card-border-subtle\);/)
      }
    }
    expect(cards).toBeGreaterThan(15)
  })

  it('synchronizes --grad-a/--grad-b with PALETTE_META and keeps WCAG >= 4.5:1 on connection-state tints across all 7 palettes (R1, R13)', () => {
    const tokensCss = read(join(__dirname, 'styles', 'tokens.css'))
    const palettesCss = read(join(__dirname, 'styles', 'palettes.css'))
    const homeCss = read(join(__dirname, 'styles', 'views', 'home.css'))
    const rootLight = extractBlockTokens(tokensCss, ':root')
    const rootDark = extractBlockTokens(tokensCss, ":root[data-theme='dark']")
    const mediaDark = extractBlockTokens(tokensCss, ":root:not([data-theme='light'])")

    expect(PALETTES).toContain('newyear')
    expect(PALETTES).toHaveLength(7)
    expect(palettesCss).toMatch(/\.palette-picker\s*\{[^}]*grid-template-columns:\s*repeat\(7,\s*minmax\(0,\s*1fr\)\);/)
    expect(palettesCss).toMatch(/@media \(max-width:\s*680px\)\s*\{\s*\.palette-picker\s*\{\s*grid-template-columns:\s*repeat\(4,\s*minmax\(0,\s*1fr\)\);/)
    expect(palettesCss).toMatch(/@container main \(max-width:\s*625px\)\s*\{\s*\.palette-picker\s*\{\s*grid-template-columns:\s*repeat\(4,\s*minmax\(0,\s*1fr\)\);/)
    expect(homeCss).toMatch(/:root\[data-palette='newyear'\]\s*\.home-hero-card/)
    expect(homeCss).toMatch(/:root\[data-palette='newyear'\]\s*\.home-hero-card:is\(\.state-idle,\s*\.state-proxy,\s*\.state-tun\)::before/)

    expect([rootLight['--grad-a'], rootLight['--grad-b']]).toEqual(PALETTE_META.sapphire.light.grad)
    expect([rootDark['--grad-a'], rootDark['--grad-b']]).toEqual(PALETTE_META.sapphire.dark.grad)
    expect([mediaDark['--grad-a'], mediaDark['--grad-b']]).toEqual(PALETTE_META.sapphire.dark.grad)

    for (const id of PALETTES) {
      for (const mode of ['light', 'dark'] as const) {
        const prefix = mode === 'light' ? ':root' : ":root[data-theme='dark']"
        const tokens = {
          ...rootLight,
          ...(mode === 'dark' ? rootDark : {}),
          ...(id === 'sapphire' ? {} : extractBlockTokens(palettesCss, `${prefix}[data-palette='${id}']`)),
        }
        expect([tokens['--grad-a'], tokens['--grad-b']], `${id}.${mode} --grad-a/--grad-b`).toEqual(PALETTE_META[id][mode].grad)
        if (id !== 'sapphire' && mode === 'dark') {
          const mediaPalette = extractBlockTokens(palettesCss, `:root:not([data-theme='light'])[data-palette='${id}']`)
          expect([mediaPalette['--grad-a'], mediaPalette['--grad-b']], `${id}.media-dark --grad-a/--grad-b`).toEqual(PALETTE_META[id].dark.grad)
        }

        const resolveTint = (tokenName: string) => {
          const expr = tokens[tokenName]!
          const match = expr.match(/color-mix\(in srgb,\s*var\((--[a-z0-9-]+)\)\s*([\d.]+)%,\s*var\((--[a-z0-9-]+)\)\)/)
          expect(match, `${id}.${mode} ${tokenName}`).toBeTruthy()
          return mixHex(tokens[match![1]!]!, Number(match![2]!), tokens[match![3]!]!)
        }

        for (const tintToken of ['--hero-state-proxy-tint', '--hero-state-tun-tint', '--hero-state-bare-tint']) {
          const surface = resolveTint(tintToken)
          for (const ink of ['--text', '--text-2', '--text-3', '--accent-ink', '--good-ink', '--fair-ink', '--poor-ink']) {
            expect(contrastRatio(tokens[ink]!, surface), `${id}.${mode} ${ink} on ${tintToken}`).toBeGreaterThanOrEqual(4.5)
          }
        }
      }
    }
  })

  it('enforces tabular numerals for numeric figures and prefers-reduced-motion degradation in base.css', () => {
    const base = read(join(__dirname, 'styles', 'base.css'))
    expect(base).toMatch(/\.tabular\s*\{[^}]*font-variant-numeric:\s*tabular-nums;/)
    expect(base).toMatch(/@media \(prefers-reduced-motion: reduce\)\s*\{[\s\S]*animation-duration:\s*0\.001ms !important;[\s\S]*transition-duration:\s*0\.001ms !important;/)
  })
})
