import { readdirSync, readFileSync } from 'node:fs'
import { join } from 'node:path'
import { describe, expect, it } from 'vitest'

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
    for (const selector of ['.modal', '.palette', '.menu-sheet-cancel', '.menu.sheet', '.select-popover', '.chain-detail']) {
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
      { label: 'gradient fill token', pattern: /--(hero-ambient|primary-gradient)\b/ },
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

describe('restrained surfaces (R7, R9)', () => {
  const css = sourceFiles(join(__dirname, 'styles'), ['.css']).map((file) => read(file)).join('\n')
  const bodiesOf = (selector: string) =>
    [...css.matchAll(/([^{}]+)\{([^{}]*)\}/g)]
      .filter(([, head]) => head!.split(',').some((part) => part.trim().endsWith(selector)))
      .map(([, , body]) => body!)

  it('gives page cards one quiet edge that darkens in high-contrast modes, while overlays keep their shadow', () => {
    const tokens = read(join(__dirname, 'styles', 'tokens.css')).replace(/\/\*[\s\S]*?\*\//g, '')
    // Declared once, so every theme shares the hairline and none brings a shadow back; only high contrast redefines the edge.
    const declared = (token: string) => [...tokens.matchAll(new RegExp(`${token}:\\s*([^;]+);`, 'g'))].map((match) => match[1])
    expect(declared('--card-border-subtle')).toEqual(['var(--border)', 'var(--border-strong)'])
    for (const token of ['--card-highlight', '--card-shadow']) expect(declared(token), token).toEqual([])
    expect(tokens).toMatch(/@media \(prefers-contrast: more\), \(forced-colors: active\) \{\s*:root:root:root \{\s*--card-border: var\(--border-strong\);\s*--card-border-subtle: var\(--border-strong\);/)

    for (const selector of ['.card', '.sgroup-card', '.grouped-list-body', '.detail-panel', '.tool-shortcut']) {
      const bodies = bodiesOf(selector).filter((body) => /background:\s*var\(--(card-bg|surface)\)/.test(body))
      expect(bodies.length, selector).toBeGreaterThan(0)
      for (const body of bodies) {
        expect(body, selector).toMatch(/border:\s*1px solid var\(--card-border-subtle\);/)
        expect(body, selector).not.toMatch(/box-shadow:(?!\s*none)/)
      }
    }

    // Whatever else is drawn as a card, in a stylesheet or a component, has the same edge.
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
})
