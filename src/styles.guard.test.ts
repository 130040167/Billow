import { existsSync, readdirSync, readFileSync } from 'node:fs'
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

function vueFiles(dir: string): string[] {
  return sourceFiles(dir, ['.vue'])
}

/** Whether a declaration block draws an outer shadow. Inset hairlines and tokens set to `none` do not count. */
function hasOuterShadow(body: string, tokens: string): boolean {
  return [...body.matchAll(/(?:^|[;\s])box-shadow:\s*([^;]+)/g)].some(([, value]) =>
    splitTopLevel(value!).some((layer) => {
      const token = layer.match(/^var\((--[\w-]+)\)$/)?.[1]
      const values = token ? [...tokens.matchAll(new RegExp(`${token}:\\s*([^;]+);`, 'g'))].map((match) => match[1]!) : [layer]
      return values.some((item) => !/^(none|0|inset\b.*)$/.test(item.trim()))
    }),
  )
}

/** Whether a declaration block draws a visible border on all sides. */
function hasBorder(body: string): boolean {
  return [...body.matchAll(/(?:^|[;\s])border:\s*([^;]+)/g)].some(([, value]) => !/^(0|none)$|\btransparent$/.test(value!.trim()))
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

  it('imports the 4 unified design system stylesheets in src/main.ts and removes mobile-soft.css, home-mobile-soft.css, plus all 6 legacy sheets', () => {
    const main = read(join(__dirname, 'main.ts'))
    const imports = [...main.matchAll(/import '\.\/(styles[^']*)'/g)].map((match) => match[1])
    expect(imports).toEqual([
      'styles/tokens.css',
      'styles/palettes.css',
      'styles/base.css',
      'styles/views.css',
    ])

    const viewsCss = read(join(__dirname, 'styles', 'views.css'))
    const viewImports = [...viewsCss.matchAll(/@import\s+['"]([^'"]+)['"]\s*;/g)].map((match) => match[1])
    expect(viewImports).toEqual([
      './views/home.css',
      './views/proxies-profiles.css',
      './views/tools.css',
      './views/settings.css',
      './views/diagnostics.css',
    ])

    for (const legacy of [
      'styles.css',
      'styles/redesign.css',
      'styles/v5.css',
      'styles/native.css',
      'styles/home.css',
      'styles/settings.css',
      'styles/mobile-soft.css',
      'styles/views/home-mobile-soft.css',
    ]) {
      expect(existsSync(join(__dirname, legacy)), `${legacy} should be removed`).toBe(false)
    }
  })

  it('preserves warning border styling on .sync-conflict-box, removes nested borders on status/QR boxes, and removes rainbow .cat-icon tiles', () => {
    const settingsCss = read(join(__dirname, 'styles', 'views', 'settings.css'))
    expect(settingsCss).toMatch(/\.sync-status-card,\s*\.sync-conflict-box,\s*\.lan-qr-card\s*\{[^}]*border:\s*0;/)
    expect(settingsCss).toMatch(/\.sync-conflict-box\s*\{[^}]*border-color:/)
    expect(settingsCss).not.toMatch(/\.cat-icon\.(blue|amber|violet|green|orange|indigo|teal)\b/)
  })

  it('uses --ime-lift instead of raw --native-ime for mobile keyboard lift in base.css', () => {
    const base = read(join(__dirname, 'styles', 'base.css'))
    expect(base).toContain('var(--ime-lift, 0px)')
    expect(base).not.toContain('var(--native-ime')
  })

  it('keeps shared component, shell, modal detent, menu, and exit-first ChainPath invariants in base.css', () => {
    const base = read(join(__dirname, 'styles', 'base.css'))

    // Scrollable segmented rows scroll sideways instead of clipping on narrow screens.
    expect(base).toMatch(/\.segmented\.scrollable[^{]*\{[^}]*overflow-x:\s*auto/)

    // Menus & mobile action sheets.
    expect(base).toMatch(/\.menu\.sheet\s*\{[^}]*position:\s*fixed/)
    expect(base).toContain('.menu-sheet-backdrop')
    expect(base).toContain('.menu-sheet-cancel')
    expect(base).toContain('.menu-trigger-dot')
    expect(base).toContain('.menu-trigger-badge')
    expect(base).toMatch(/\.menu\s*\{[^}]*max-width:\s*var\(--menu-max-w,\s*min\(260px,\s*calc\(100vw - 16px\)\)\)/)
    expect(base).toMatch(/\.menu\s*\{[^}]*--menu-shift-x/)

    // High-opacity mobile tabbar (no bleed-through) + collapsing large title bar.
    expect(base).toMatch(/\.compact\s+\.tabbar\s*\{[^}]*background:\s*var\(--tabbar-bg\)/)
    expect(base).toMatch(/\.mobile-nav-bar\.visible\s*\{/)

    // Modal sheet detents, grabber, and single --safe-bottom padding (not on .modal itself).
    expect(base).toContain('.modal.detent-auto')
    expect(base).toContain('.modal.detent-medium')
    expect(base).toContain('.modal.detent-tall')
    expect(base).toContain('.modal-grabber')
    expect(base).toMatch(/\.modal:not\(\.has-footer\)\s+\.modal-body\s*\{[^}]*var\(--safe-bottom\)/)

    // Exit-first ChainPath: no shrink-floor inversion (min-width: 2.5em), teleported detail above modals, and non-wrapping role badges.
    expect(base).not.toContain('min-width: 2.5em')
    expect(base).toMatch(/\.chain-exit\s*\{[^}]*flex:\s*1 1 auto;[^}]*min-width:\s*0;/)
    expect(base).toMatch(/\.chain-step-role\s*\{[^}]*white-space:\s*nowrap;/)
    expect(base).toMatch(/\.chain-detail\s*\{[^}]*z-index:\s*var\(--z-select,\s*150\)/)
    const chainPathVue = read(join(__dirname, 'components', 'ChainPath.vue'))
    expect(chainPathVue).toContain('<Teleport to="body">')

    // Reduced-motion opt-out.
    expect(base).toMatch(/@media \(prefers-reduced-motion: reduce\)/)
  })

  it('enforces the unified modern flagship visual system across all 5 platforms, floating frosted dock, and scroll-list perf guards', () => {
    const tokens = read(join(__dirname, 'styles', 'tokens.css'))
    const base = read(join(__dirname, 'styles', 'base.css'))
    const proxiesProfiles = read(join(__dirname, 'styles', 'views', 'proxies-profiles.css'))
    const tools = read(join(__dirname, 'styles', 'views', 'tools.css'))
    const diagnostics = read(join(__dirname, 'styles', 'views', 'diagnostics.css'))

    // Every target platform has dedicated typography/ergonomic adaptation rules while sharing one visual language.
    for (const platform of ['ios', 'macos', 'android', 'windows', 'linux']) {
      expect(tokens, `tokens.css ${platform}`).toContain(`[data-platform='${platform}']`)
      expect(base, `base.css ${platform}`).toContain(`[data-platform='${platform}']`)
    }

    // Overlays support a solid fallback. The canvas and ordinary cards are plain fills.
    expect(tokens).toContain('--card-bg: var(--surface);')
    expect(tokens).toContain('--overlay-surface:')
    expect(tokens).toContain('--tabbar-solid:')
    expect(tokens).toMatch(/@supports not \(\(backdrop-filter/)
    expect(base).toMatch(/\.shell\s*\{[^}]*background:\s*var\(--bg\);/)
    expect(base).toMatch(/\.shell\.compact\s*\{[^}]*background:\s*var\(--bg\);/)
    for (const selector of ['card', 'bento-card', 'sgroup-card', 'list-card', 'table-card', 'log-card']) {
      expect(base).not.toMatch(new RegExp('\\.' + selector + '\\b[^{}]*\\{[^}]*backdrop-filter:'))
    }
    // Frameless minimalist tables and logs: no outer --table-frame border, no vertical column lines,
    // sticky header with subtle bottom divider, horizontal row lines, and preserved resize/scroll mechanics (R1).
    const tableFrameBlockStart = tools.indexOf('.page > .table-card')
    expect(tableFrameBlockStart).toBeGreaterThan(-1)
    const tableFrameBlock = tools.slice(tableFrameBlockStart, tools.indexOf('}', tableFrameBlockStart))
    for (const selector of ['.table-card', '.rule-scroll', '.log-card', '.conn-list-scroll']) {
      expect(tableFrameBlock, selector).toContain(selector)
    }
    expect(tableFrameBlock).toContain('border: 1px solid var(--card-border-subtle);')
    expect(tableFrameBlock).toContain('box-shadow: none;')
    expect(tableFrameBlock).not.toContain('--table-frame')
    for (const selector of ['.table th', '.rule-head', '.table td', '.rule-row', '.log-line']) {
      const start = tools.indexOf('\n' + selector + ' {')
      expect(start, selector).toBeGreaterThan(-1)
      const block = tools.slice(start, tools.indexOf('}', start))
      if (selector.endsWith('th') || selector === '.rule-head') {
        expect(block, selector).toMatch(/border-bottom: 1px solid var\(--(separator|table-row)\)/)
        expect(block, selector).toContain('background: var(--table-head)')
        expect(block, selector).toContain('position: sticky')
      } else {
        expect(block, selector).toMatch(/border-bottom: 1px solid var\(--(separator|table-row)\)/)
      }
    }
    expect(diagnostics).toMatch(/\.report-table,[^{}]*\{[^}]*border:\s*0;/)
    expect(diagnostics).not.toContain('var(--table-frame)')
    expect(diagnostics).not.toContain('border-inline-start')
    expect(tools).not.toContain('var(--table-frame)')
    expect(tools).not.toContain('border-inline-start')
    expect(tools).not.toContain('border-inline:')
    expect(tools).not.toContain('--divider-height')
    // Keep table column resize handles and horizontal scroll containers intact.
    expect(tools).toContain('.col-resizer')
    expect(tools).toContain('.resizable-table.custom-cols')
    expect(tools).toContain('.rule-scroll.custom-cols')
    expect(tools).toMatch(/\.table-card\s*\{[^}]*overflow:\s*auto;/)
    expect(base).toMatch(/\.sgroup-card > [^{}]*::before\s*\{[^}]*background: var\(--separator\)/)

    // Unified desktop & mobile radii ergonomics in tokens.css.
    expect(tokens).toContain('--radius-control: 10px;')
    expect(tokens).toContain('--radius-card: 16px;')
    expect(tokens).toContain('--radius-panel: 18px;')
    expect(tokens).toContain('--radius-control: 12px;')
    expect(tokens).toContain('--radius-card: 20px;')
    expect(tokens).toContain('--radius-panel: 22px;')
    expect(tokens).toContain('--radius-sheet: 26px;')

    // Unified floating frosted 4-tab mobile dock with exact clearance and keyboard hide rule.
    expect(tokens).toMatch(/--dock-gap:\s*10px/)
    expect(tokens).toMatch(/--dock-clearance:\s*calc\(var\(--tabbar-h\) \+ var\(--safe-bottom\) \+ var\(--dock-gap\)/)
    expect(base).toMatch(/\.compact \.tabbar\s*\{[^}]*left:\s*calc\(12px \+ var\(--safe-left\)\);[^}]*right:\s*calc\(12px \+ var\(--safe-right\)\)/)
    expect(base).toMatch(/\.compact \.tabbar\s*\{[^}]*bottom:\s*calc\(var\(--dock-gap\) \+ var\(--safe-bottom\)\)/)
    expect(base).toMatch(/\.compact \.tabbar\s*\{[^}]*border-radius:\s*24px;[^}]*background:\s*var\(--tabbar-bg\)/)
    expect(base).toMatch(/\.compact \.page\s*\{[^}]*padding-bottom:\s*calc\(var\(--dock-clearance\)/)
    expect(base).toMatch(/html\[data-keyboard\] \.compact \.tabbar\s*\{[^}]*display:\s*none/)

    // Sidebar selection, desktop workspace, switch geometry and plain row icons.
    expect(base).toMatch(/\.nav-item\.active\s*\{[^}]*background:\s*var\(--accent-soft\)/)
    expect(base).toMatch(/\.shell:not\(\.compact\) \.main\s*\{[^}]*border-radius:\s*var\(--workspace-radius\)/)
    expect(base).toMatch(/\.toggle\s*\{[^}]*width:\s*var\(--toggle-w\);[^}]*height:\s*var\(--toggle-h\);/)
    expect(base).toMatch(/\.icon-pill,\s*\.srow-icon,\s*\.list-row-icon\s*\{/)
    expect(base).toMatch(/\.modal\s*\{[^}]*background:\s*var\(--overlay-surface\)/)
    expect(base).toMatch(/\.palette\s*\{[^}]*background:\s*var\(--overlay-surface\)/)

    // Wispy --hero-glow washes are removed from base and harmonized secondary sheets.
    expect(base).not.toContain('var(--hero-glow)')
    expect(proxiesProfiles).not.toContain('var(--hero-glow)')
    expect(diagnostics).not.toContain('var(--hero-glow)')
    // Scrolling tool lists avoid compositor backdrop-filter overhead.
    expect(tools).not.toContain('backdrop-filter')

    // Ensure every stylesheet selector parses with balanced braces.
    expect(styleRuleSelectors(tokens.replace(/\/\*[\s\S]*?\*\//g, '')).length).toBeGreaterThan(10)
    expect(styleRuleSelectors(base.replace(/\/\*[\s\S]*?\*\//g, '')).length).toBeGreaterThan(50)
  })

  it('prevents dark-mode blocks in tokens.css from shadowing the @supports not backdrop-filter solid fallback', () => {
    const tokens = read(join(__dirname, 'styles', 'tokens.css'))
    const fallbackAliases = ['--overlay-surface', '--tabbar-bg', '--glass', '--sidebar-bg']

    const supportsBlock = tokens.match(
      /@supports not \(\(backdrop-filter: blur\(1px\)\) or \(-webkit-backdrop-filter: blur\(1px\)\)\)\s*\{\s*:root\s*\{([^}]+)\}\s*\}/,
    )
    expect(supportsBlock, '@supports not fallback block').not.toBeNull()
    for (const token of fallbackAliases) {
      expect(supportsBlock![1], `@supports not overrides ${token}`).toMatch(new RegExp(`^\\s*${token}\\s*:`, 'm'))
    }

    // Higher-specificity dark-mode selectors must only override underlying --*-glass/--*-solid tokens,
    // never redeclaring the public alias tokens that @supports not flips on :root.
    for (const selector of [":root:not([data-theme='light'])", ":root[data-theme='dark']"]) {
      const escaped = selector.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')
      const block = tokens.match(new RegExp(`${escaped}\\s*\\{([^}]+)\\}`))
      expect(block, `dark block ${selector}`).not.toBeNull()
      for (const token of fallbackAliases) {
        expect(block![1], `${selector} must not shadow @supports not fallback for ${token}`).not.toMatch(
          new RegExp(`^\\s*${token}\\s*:`, 'm'),
        )
      }
    }
  })

  it('keeps AppsView rows right-aligned with truncating .app-text and locks mobile horizontal scrolling', () => {
    const base = read(join(__dirname, 'styles', 'base.css'))
    const tools = read(join(__dirname, 'styles', 'views', 'tools.css'))

    // Mobile shell locks horizontal scrolling while preserving sticky positioning via overflow-x: clip.
    expect(base).toMatch(/\.compact \.main\s*\{[^}]*overflow-x:\s*hidden;[^}]*overscroll-behavior-x:\s*none;[^}]*touch-action:\s*pan-y;/)
    expect(base).toMatch(/\.compact \.page\s*\{[^}]*overflow-x:\s*clip;/)
    expect(base).toMatch(/\.segmented\.scrollable\s*\{[^}]*touch-action:\s*pan-x pan-y;/)

    // AppsView .app-text grows and truncates cleanly while .check-box stays pinned to the right.
    expect(tools).toMatch(/\.app-text\s*\{[^}]*flex:\s*1 1 auto;[^}]*min-width:\s*0;[^}]*overflow:\s*hidden;/)
    expect(tools).toMatch(/\.app-text\s*>\s*\.ellipsis\s*\{[^}]*display:\s*block;/)
    expect(tools).toMatch(/\.check-box\s*\{[^}]*flex:\s*none;[^}]*margin-left:\s*auto;/)
  })

  it('enforces end-to-end cross-view convergence, balanced stylesheets, and zero undefined CSS token drift', () => {
    const allStylesheets = [
      'styles/tokens.css',
      'styles/palettes.css',
      'styles/base.css',
      'styles/views.css',
      'styles/views/home.css',
      'styles/views/proxies-profiles.css',
      'styles/views/tools.css',
      'styles/views/settings.css',
      'styles/views/diagnostics.css',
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

    const toolsCss = read(join(__dirname, 'styles', 'views', 'tools.css'))
    expect(toolsCss).toMatch(/\.rule-row\s*\{[^}]*height:\s*var\(--rule-row-h\);/)
    expect(toolsCss).toMatch(/\.app-row\s*\{[^}]*height:\s*72px;/)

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

  it('sizes shared controls from density tokens and floors literal small type', () => {
    const base = read(join(__dirname, 'styles', 'base.css'))
    const rule = (selector: string) => {
      const start = base.indexOf(`\n${selector} {`)
      expect(start, selector).toBeGreaterThan(-1)
      return base.slice(start, base.indexOf('}', start))
    }
    for (const [selector, token] of [
      ['.btn', 'control-h'],
      ['.btn.sm', 'control-h-sm'],
      ['.field input,\n.field select,\n.input,\n.age-input', 'input-h'],
      ['.search', 'search-h'],
      ['.segment', 'segment-h'],
      ['.toggle', 'toggle-h'],
      ['.nav-item', 'nav-item-h'],
      ['.srow', 'row-min-h'],
      ['.list-row', 'row-min-h'],
    ] as const) {
      expect(rule(selector), selector).toContain(`height: var(--${token})`)
    }
    expect(rule('.card,\n.bento-card')).toContain('padding: var(--card-pad)')

    // Literal sizes below 12px go through --font-min; fractional ones need a token to round.
    const literals = [...base.matchAll(/font-size:\s*([\d.]+)px/g)].map((match) => Number(match[1]))
    expect(literals.filter((size) => size < 12 || !Number.isInteger(size))).toEqual([])
  })

  it('floors small type and sizes page-owned controls from density tokens in components and views', () => {
    const files = [
      ...sourceFiles(join(__dirname, 'components'), ['.vue']),
      ...sourceFiles(join(__dirname, 'views'), ['.vue']),
      ...sourceFiles(join(__dirname, 'styles', 'views'), ['.css']),
    ]
    // Below 12px goes through max(var(--font-min), Npx); fractional sizes need a token that rounds on low-DPI screens.
    const literals = files.flatMap((file) =>
      [...read(file).matchAll(/font-size:\s*([\d.]+)px/g)]
        .filter((match) => Number(match[1]) < 12 || !Number.isInteger(Number(match[1])))
        .map((match) => `${file}: ${match[0]}`),
    )
    expect(literals).toEqual([])

    const sheet = (...path: string[]) => read(join(__dirname, ...path))
    const tools = sheet('styles', 'views', 'tools.css')
    const settings = sheet('styles', 'views', 'settings.css')
    const nodes = sheet('styles', 'views', 'proxies-profiles.css')
    const proxies = sheet('views', 'ProxiesView.vue')
    for (const [css, selector, token] of [
      [tools, '.rule-row', 'rule-row-h'],
      [tools, '.rule-head', 'control-h'],
      [tools, '.table.virtual tbody tr', 'conn-row-h'],
      [settings, '.settings-tab', 'tab-h'],
      [settings, '.settings-search', 'search-h'],
      [settings, '.srow-input', 'input-h-sm'],
      [nodes, '.profiles-search', 'search-h'],
      [nodes, '.profiles-tab', 'control-h-sm'],
      [nodes, '.custom-node-search', 'search-h'],
      [proxies, '.page.proxies .proxies-toolbar .options-btn', 'control-h'],
      [sheet('styles', 'base.css'), '.icon-btn', 'icon-btn'],
      [proxies, '.compact .page.proxies .head-actions .menu-trigger', 'touch-min'],
    ] as const) {
      const start = css.indexOf(`\n${selector} {`)
      expect(start, selector).toBeGreaterThan(-1)
      expect(css.slice(start, css.indexOf('}', start)), selector).toContain(`height: var(--${token})`)
    }
  })

  it('lays wide pages out from the panel width with one left edge', () => {
    const base = read(join(__dirname, 'styles', 'base.css'))
    const settings = read(join(__dirname, 'styles', 'views', 'settings.css'))
    // Phones have fixed bars inside the shell, so only the desktop panel is a container.
    expect(base).toMatch(/\.shell:not\(\.compact\) \.main \{\s*container: main \/ inline-size;/)
    expect(base).toMatch(/\n\.page \{[^}]*margin: 0;/)
    expect(base).not.toMatch(/margin-inline: auto;\s*\}\s*\/\* Desktop Sidebar/)
    expect(base).not.toMatch(/max-width: (1380|1040|1680|960)px;/)
    expect(settings).not.toContain('max-width: 780px')
    expect(settings).toMatch(/@container main \(min-width: 1200px\)/)
  })

  it('audits control labels for cut text in tool/ui-shots.mjs', () => {
    const uiShots = read(join(__dirname, '..', 'tool', 'ui-shots.mjs'))
    expect(uiShots).toMatch(/el\.matches\('\.btn, \.segment, [^']*\.nav-item-label/)
  })

  it('scopes AppearancePane .palette-label rules under .palette-chip so CommandPalette rows stay left-aligned', () => {
    const palettesCss = read(join(__dirname, 'styles', 'palettes.css'))
    const settingsCss = read(join(__dirname, 'styles', 'views', 'settings.css'))
    const baseCss = read(join(__dirname, 'styles', 'base.css'))
    expect(palettesCss).not.toMatch(/^\.palette-label\s*\{/m)
    expect(settingsCss).not.toMatch(/^\.palette-label\s*\{/m)
    expect(palettesCss).toMatch(/\.palette-chip\s+\.palette-label\s*\{/)
    expect(baseCss).toMatch(/\.palette-option\s+\.palette-label\s*\{[^}]*text-align:\s*left;/s)
  })

  it('keeps tool/ui-shots.mjs covering all desktop/mobile light & dark variants and core screens', () => {
    const uiShots = read(join(__dirname, '..', 'tool', 'ui-shots.mjs'))
    for (const variant of [
      'macos-light',
      'macos-dark',
      'windows-light',
      'windows-dark',
      'ios-light',
      'ios-dark',
      'android-light',
      'android-dark',
    ]) {
      expect(uiShots, `variant ${variant}`).toContain(`'${variant}'`)
    }
    for (const screen of [
      'home',
      'proxies',
      'profiles',
      'connections',
      'logs',
      'rules',
      'resources',
      'settings',
      'settings-sub',
      'tools',
      'network-check',
      'traffic-stats',
      'exit-ip',
    ]) {
      expect(uiShots, `screen ${screen}`).toContain(`'${screen}'`)
    }
    // `tools` is the Diagnostics page itself on desktop, not a stand-in.
    expect(uiShots).toMatch(/tools: openTools,/)
    expect(uiShots).toMatch(/desktop \? store\.go\('diagnostics'\) : store\.openSettings\('tools'\)/)
  })
})

describe('restrained surfaces (R7, R9)', () => {
  const css = sourceFiles(join(__dirname, 'styles'), ['.css']).map((file) => read(file)).join('\n')
  const bodiesOf = (selector: string) =>
    [...css.matchAll(/([^{}]+)\{([^{}]*)\}/g)]
      .filter(([, head]) => head!.split(',').some((part) => part.trim().endsWith(selector)))
      .map(([, , body]) => body!)

  it('fills icon tiles only through the shared tone families', () => {
    for (const tile of ['.icon-tile', '.node-mark-glyph', '.group-mark', '.host-mark', '.home-info-icon', '.profile-mark', '.rule-chip']) {
      const bodies = bodiesOf(tile)
      expect(bodies.length, tile).toBeGreaterThan(0)
      for (const body of bodies) {
        for (const [, value] of body.matchAll(/(?:^|[;\s])background:\s*([^;]+)/g)) expect(value, tile).toBe('var(--tone-bg)')
      }
    }
    for (const icon of ['.icon-pill', '.srow-icon', '.list-row-icon', '.sub-icon', '.group-icon']) {
      // Pages may drop a decorative icon altogether, so a missing rule is fine.
      for (const body of bodiesOf(icon)) expect(body, icon).not.toMatch(/(^|[;\s])(background|border|box-shadow):/)
    }
  })

  it('keeps informational counts and tags as plain text', () => {
    for (const text of ['.plain-tag', '.count-pill', '.srow-badge', '.menu-badge', '.select-trigger-hint', '.chain-step-role', '.custom-proto-chip', '.diag-region-pill', '.chain-more', '.chain-relay-badge', '.chain-count']) {
      const bodies = bodiesOf(text)
      expect(bodies.length, text).toBeGreaterThan(0)
      for (const body of bodies) expect(body, text).not.toMatch(/(^|[;\s])(background|border):/)
    }
  })

  it('leaves figures, protocols and progress words unboxed in every stylesheet, whatever the load order', () => {
    const rules = [css, ...vueFiles(__dirname).flatMap((file) =>
      [...read(file).matchAll(/<style[^>]*>([\s\S]*?)<\/style>/g)].map((match) => match[1]!))]
      .flatMap((sheet) => [...sheet.replace(/\/\*[\s\S]*?\*\//g, '').matchAll(/([^{};]+)\{([^{}]*)\}/g)])
    // Any state or tone of the class counts, e.g. `.node-type.strategy` or `.chip-btn.active .proxy-quick-count`.
    for (const name of [
      'node-type', 'delay', 'home-node-delay', 'home-group-delay', 'node-picker-delay-static', 'node-picker-node-test', 'custom-node-delay', 'node-rank',
      'proxy-quick-count', 'dns-history-count', 'search-match-count', 'custom-stat-pill',
      'node-picker-state', 'node-switching-state', 'profile-sheet-state', 'apps-saving',
      'reset-scope li', 'custom-error-source', 'backup-banner', 'web-login-badge',
      'chain-more', 'chain-relay-badge', 'chain-count', 'chain-trigger',
    ]) {
      const target = new RegExp(`\\.${name}(\\.[\\w-]+)*\\)?$`)
      const own = rules.filter(([, head]) => head!.split(',').some((part) => target.test(part.trim())))
      expect(own.length, name).toBeGreaterThan(0)
      for (const [, head, body] of own) {
        for (const [, value] of body!.matchAll(/(?:^|[;\s])(?:background(?:-color)?|border|box-shadow):\s*([^;]+)/g)) {
          expect(value!.trim(), head!.trim()).toMatch(/^(transparent|none|0)$/)
        }
      }
    }
  })

  it('badges only what needs attention', () => {
    // Accent badges are reserved for something left to do: an update, unsaved or not yet applied changes.
    const actionable = ["tr('更新')", "tr('待添加')", "tr('未保存')"]
    const decorative = sourceFiles(__dirname, ['.vue']).flatMap((file) =>
      [...read(file).matchAll(/<span\b[^\n]*? class="tag(?: [^"]*)?"[^\n]*/g)]
        .map(([line]) => line)
        .filter((line) => !/class="tag[^"]*\b(warn|danger)\b/.test(line) && !actionable.some((text) => line.includes(text)))
        .map((line) => `${file}: ${line}`))
    expect(decorative).toEqual([])
    // The picker names the current node in its list only; the row that repeated it above the list stays gone.
    expect(css).not.toMatch(/\.(node-picker-(summary|chain|open)|hide-failed-chip)\b/)
  })

  it('sizes the phone resource filter by its labels so none spills out of its segment', () => {
    const tools = read(join(__dirname, 'styles', 'views', 'tools.css'))
    expect(tools).toMatch(/\.compact \.res-toolbar \.segmented\.block\s*\{[^}]*grid-auto-columns:\s*minmax\(max-content, 1fr\)/)
  })

  it('leaves the profiles header on one line at every desktop width', () => {
    expect(css).not.toMatch(/\.page\.profiles \.page-head[^{}]*\{[^{}]*flex-(wrap: wrap|basis: 100%)/)
  })

  it('enforces R1 frameless tables, zero vertical gridlines, zero nested card frames, unified borders, and clean dividers', () => {
    const base = read(join(__dirname, 'styles', 'base.css'))
    const home = read(join(__dirname, 'styles', 'views', 'home.css'))
    const tools = read(join(__dirname, 'styles', 'views', 'tools.css'))
    const diagnostics = read(join(__dirname, 'styles', 'views', 'diagnostics.css'))
    const trafficRanking = read(join(__dirname, 'components', 'traffic', 'TrafficRanking.vue'))
    const nodeMatrix = read(join(__dirname, 'components', 'network-check', 'NodeMatrix.vue'))
    const overrideLibrary = read(join(__dirname, 'components', 'OverrideLibraryModal.vue'))

    // Zero vertical column borders across all tables and logs.
    for (const [label, sheet] of [
      ['tools.css', tools],
      ['diagnostics.css', diagnostics],
      ['TrafficRanking.vue', trafficRanking],
      ['NodeMatrix.vue', nodeMatrix],
    ] as const) {
      expect(sheet, `${label} must not draw vertical column lines`).not.toMatch(/border-inline(?:-start)?\s*:/)
    }

    // Traffic ranking, diagnostic matrix, and modal lists drop heavy --table-frame outer borders.
    expect(trafficRanking).toMatch(/\.traffic-table\s*\{[^}]*border:\s*0;/)
    expect(trafficRanking).not.toContain('--table-frame')
    expect(nodeMatrix).toMatch(/\.matrix-scroll\s*\{[^}]*border:\s*0;/)
    expect(nodeMatrix).not.toContain('--table-frame')
    expect(overrideLibrary).toMatch(/\.ov-list\s*\{[^}]*border:\s*0;/)
    expect(overrideLibrary).not.toContain('--table-frame')

    // Zero box-in-box nesting across cards, grouped sections, modals, and proxy groups.
    expect(base).toMatch(/:is\(\.card, \.bento-card, \.sgroup-card, \.modal\) :is\(\.card, \.bento-card, \.sgroup-card\)\s*\{[^}]*border:\s*0;[^}]*box-shadow:\s*none;/s)
    expect(base).toMatch(/\.node-picker-list\s*\{[^}]*border:\s*0;/)
    expect(base).not.toContain('var(--table-frame)')

    expect(home).not.toContain('var(--table-frame)')

    // Diagnostics service list uses top dividers (no dangling bottom border on last row).
    expect(diagnostics).toMatch(/\.diag-service-card\s*\{[^}]*border-top:\s*1px solid var\(--separator\);/)
    expect(diagnostics).not.toMatch(/\.diag-service-card\s*\{[^}]*border-bottom:/)
    expect(diagnostics).toMatch(/\.diag-service-card:first-child\s*\{[^}]*border-top:\s*0;/)

    // Unified single-column and multi-column provider list horizontal dividers.
    expect(tools).toMatch(/\.provider-list > \.provider \+ \.provider,[^{}]*\{[^}]*border-top:\s*1px solid var\(--separator\);/)
    expect(tools).toMatch(/\.provider-list\.multi > \.provider:nth-child\(-n \+ 2\)\s*\{\s*border-top:\s*0;\s*\}/)
    expect(tools).toMatch(/\.provider-list\.multi > \.provider:nth-child\(-n \+ 3\)\s*\{\s*border-top:\s*0;\s*\}/)
  })

  // Everything that holds page content on the canvas. Overlays (menus, dialogs, popovers) keep an edge or a shadow.
  const CONTENT_CARDS = [
    'card', 'bento-card', 'sgroup-card', 'list-card', 'table-card', 'log-card', 'provider-card', 'geo-card',
    'home-connect', 'home-hero-card', 'home-telemetry-card', 'home-groups', 'home-list', 'home-welcome',
    'group-tile', 'home-info-card', 'profile', 'custom-node-card', 'custom-nodes-entry',
    'sk-card', 'sk-list', 'sk-detail', 'side-status', 'conn', 'conn-agg-card', 'diag-stage', 'node',
  ]
  const isContentCard = (head: string) =>
    splitTopLevel(head).some((selector) => {
      const subject = selector.replace(/::?[\w-]+(\([^()]*(\([^()]*\))*[^()]*\))?/g, '').split(/[\s>+~]+/).pop() ?? ''
      return !/::(before|after)$/.test(selector) && CONTENT_CARDS.some((name) => subject.split('.').includes(name))
    })

  it('uses subtle 1px borders without outer shadows on content cards and never combines border with shadow', () => {
    const tokens = read(join(__dirname, 'styles', 'tokens.css'))
    const base = read(join(__dirname, 'styles', 'base.css')).replace(/\/\*[\s\S]*?\*\//g, '')
    const home = read(join(__dirname, 'styles', 'views', 'home.css')).replace(/\/\*[\s\S]*?\*\//g, '')
    const sheets = [
      ...sourceFiles(join(__dirname, 'styles'), ['.css']).map((file) => [file, read(file)] as const),
      ...vueFiles(__dirname).flatMap((file) =>
        [...read(file).matchAll(/<style[^>]*>([\s\S]*?)<\/style>/g)].map((match) => [file, match[1]!] as const)),
    ]

    // The check itself tells a framed card from a flat one, a divider and an overlay.
    expect(isContentCard('.page > .card:where(:not(.group))')).toBe(true)
    expect(isContentCard('.shell:not(.compact) .home-groups')).toBe(true)
    expect(isContentCard('.card .menu')).toBe(false)
    expect(hasOuterShadow('box-shadow: 0 1px 2px rgba(0, 0, 0, 0.2);', tokens)).toBe(true)
    expect(hasOuterShadow('box-shadow: var(--shadow-sm);', tokens)).toBe(true)
    expect(hasOuterShadow('box-shadow: inset 0 1px var(--separator);', tokens)).toBe(false)
    expect(hasBorder('border: 1px solid var(--card-border);')).toBe(true)
    expect(hasBorder('border: 0;')).toBe(false)

    const framed = sheets.flatMap(([file, sheet]) => {
      const drawn = new Map<string, { border: boolean; shadow: boolean }>()
      for (const [, head, body] of sheet.replace(/\/\*[\s\S]*?\*\//g, '').matchAll(/([^{};]+)\{([^{}]*)\}/g)) {
        if (!isContentCard(head!.trim())) continue
        // Split rules for one selector count together.
        for (const selector of splitTopLevel(head!)) {
          const seen = drawn.get(selector) ?? { border: false, shadow: false }
          seen.border ||= hasBorder(body!)
          seen.shadow ||= hasOuterShadow(body!, tokens)
          drawn.set(selector, seen)
        }
      }
      return [...drawn].filter(([, seen]) => seen.border && seen.shadow).map(([selector]) => `${file}: ${selector}`)
    })
    expect(framed).toEqual([])

    // Content cards in base.css and home.css never carry outer shadows (subtle 1px border only, R1).
    let checked = 0
    for (const [, head, body] of `${base}\n${home}`.matchAll(/([^{};]+)\{([^{}]*)\}/g)) {
      if (!isContentCard(head!.trim())) continue
      checked += 1
      expect(hasOuterShadow(body!, tokens), `${head!.trim()} shadow`).toBe(false)
    }
    expect(checked).toBeGreaterThan(10)
    expect(base).toMatch(/\.card,\s*\.bento-card\s*\{[^}]*border:\s*1px solid var\(--card-border-subtle\);/s)
    expect(base).toMatch(/\.sgroup-card\s*\{[^}]*border:\s*1px solid var\(--card-border-subtle\);/s)
    expect(sheets.filter(([, sheet]) => sheet.includes('--card-shadow')).map(([file]) => file)).toEqual([])
  })

  it('keeps the sidebar status shadow-free and edges on overlays, fields and focus', () => {
    const base = read(join(__dirname, 'styles', 'base.css'))
    const rule = (selector: string) => {
      const start = base.indexOf(`\n${selector} {`)
      expect(start, selector).toBeGreaterThan(-1)
      return base.slice(start, base.indexOf('}', start))
    }
    expect(rule('.side-status')).toContain('border: 1px solid var(--card-border-subtle);')
    expect(rule('.side-status')).not.toContain('box-shadow:')
    for (const overlay of ['.menu', '.modal', '.select-popover']) {
      expect(rule(overlay), overlay).toContain('box-shadow: var(--shadow-lg)')
    }
    // Search fields read by fill: white on the canvas, tinted on a white panel, and ringed when focused.
    expect(rule('.search')).toContain('background: var(--surface);')
    expect(rule(':is(.modal, .card, .sgroup-card, .menu, .select-popover) .search')).toContain('background: var(--control-track);')
    expect(rule('.search:focus-within')).toMatch(/border-color: var\(--accent\);\s*box-shadow: 0 0 0 3px var\(--accent-soft\);/)
    expect(rule('.field input:focus,\n.field select:focus,\n.input:focus,\n.age-input:focus')).toContain('box-shadow: 0 0 0 3px var(--accent-soft)')
  })

  it('gives small controls a 44px tap area on phones, in pages and dialogs alike', () => {
    const base = read(join(__dirname, 'styles', 'base.css'))
    const [, controls, body] = base.match(/:where\(\.compact\) :where\(([^)]*)\)::after \{([^}]*)\}/)!
    expect(controls!.split(', ')).toEqual(['.btn', '.icon-btn', '.link-btn', '.chip-btn', 'summary'])
    expect(body).toContain('inset: min(0px, calc((100% - var(--touch-min)) / 2)) 0;')
    // Dialogs live outside the shell, so the platform rules hang on the root.
    expect(base).toContain(":root[data-platform='android'].compact :is(.field input, .field select, .input, .input-group input)")
    expect(base).not.toContain(":root[data-platform='android'] .compact")
  })

  it('draws segmented controls as text only', () => {
    expect(read(join(__dirname, 'components', 'Segmented.vue'))).not.toContain('<Icon')
  })
})
