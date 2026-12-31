#!/usr/bin/env node
// UI acceptance screenshots of the Vite demo (no Tauri, no network).
//
//   npm run ui:shots -- --check           # the whole check: 18 desktop and 14 phone screens (RUNS)
//   npm run ui:shots -- --run before-x    # name the output folder
//   npm run ui:shots -- --only ios-light,macos-dark --screens home,connections
//   npm run ui:shots -- --url http://localhost:1420   # reuse a running `npm run dev`
//
// Options for a closer look at single screens:
//   --demo empty|many|long   # demo data shape, comma-separated (`?demo=`)
//   --lang en                # switch the UI language before shooting
//   --viewport 1024x700      # override the variant viewport
//   --offline                # keep the kernel stopped instead of connecting first
//   --bottom                 # scroll the page to the bottom before each shot
//   --dpr 1                  # device pixel ratio (1 = 100% scaling)
//   --density compact        # fix the interface density instead of automatic
//   --check                  # audit layout and exit 1 on findings
//   --no-shots               # audit without writing screenshots
//
// `--check` reports horizontal overflow, overlapping siblings, cards inside cards, cards without a
// hairline edge, more than one filled primary button, unequal title edges and touch targets below 44px.
// Frontend tests and the screens in RUNS together stay at 300 or fewer: replace one before adding one.
//
// Output: .ui-shots/<run>/<variant>-<screen>.png (the folder is git-ignored).
// Browser: playwright-core drives a local Chromium; it never downloads one.
// Set BILLOW_SHOTS_CHROME to an executable, otherwise the newest Playwright
// headless shell / Chromium in the Playwright cache is used, then Google Chrome.

import { existsSync, mkdirSync, readdirSync } from 'node:fs'
import { homedir, platform } from 'node:os'
import { dirname, join, resolve } from 'node:path'
import { fileURLToPath } from 'node:url'

const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), '..')

const VARIANTS = {
  'macos-light': { form: 'macos', theme: 'light' },
  'macos-dark': { form: 'macos', theme: 'dark' },
  'windows-light': { form: 'windows', theme: 'light' },
  'windows-dark': { form: 'windows', theme: 'dark' },
  'linux-light': { form: 'linux', theme: 'light' },
  'linux-dark': { form: 'linux', theme: 'dark' },
  'ios-light': { form: 'ios', theme: 'light' },
  'ios-dark': { form: 'ios', theme: 'dark' },
  'android-light': { form: 'android', theme: 'light' },
  'android-dark': { form: 'android', theme: 'dark' },
}

/** The whole check: one desktop and one phone, each with the screens that matter there. */
const RUNS = {
  'windows-light': [
    'home', 'proxies', 'proxies-fold', 'proxies-groups', 'proxies-display', 'profiles', 'profile-card-menu', 'custom-node-rows', 'connections',
    'conn-detail', 'logs', 'rules', 'visual-rules', 'resources', 'tools', 'network-check', 'traffic-return', 'settings',
  ],
  'ios-dark': [
    'home', 'home-long-node', 'home-groups', 'proxies', 'proxies-groups', 'profiles', 'connections',
    'conn-detail', 'logs-levels', 'rules', 'troubleshoot-fail', 'settings', 'pane-network', 'node-picker',
  ],
}

/** States of the tools, each on a fresh page with the demo flags it needs. */
const TOOL_STATES = {
  'traffic-return': 'traffic-busy',
  'troubleshoot-fail': 'diagnostics-fail',
  // The usual demo group has 22 nodes, fewer than the first screen has to hold.
  'proxies-fold': 'same-prefix',
  'proxies-groups': '',
  'home-groups': '',
  'custom-node-rows': '',
  'home-long-node': 'long',
  'logs-levels': 'many',
}

/** What must be on screen without scrolling (`--check`). */
const FIRST_SCREEN = {
  'network-check': ['leak-verdict'],
  'troubleshoot-fail': ['trouble-conclusion', 'trouble-start'],
}

/** What the default windows have to show without scrolling (`--check`, R2 and R3 of 2026-12-31). */
const FOLD = {
  '1280x800': { groups: 5, nodes: 24 },
  '390x844': { groups: 3, folded: 8 },
}
const HOME_CARDS = 3

/** What a tool shows in place of a `FIRST_SCREEN` element while nothing is connected. */
const OFFLINE_STAND_IN = {
  'leak-verdict': 'network-check-offline',
}

/** Screens that open from something only a profile, or only a running kernel, puts on the page. */
const NEEDS_PROFILE = ['node-picker', 'proxies-display', 'profile-card-menu']
const NEEDS_CONNECTION = ['conn-detail', ...Object.keys(TOOL_STATES)]

function isDesktopForm(form) {
  return form === 'macos' || form === 'windows' || form === 'linux'
}

function parseArgs(argv) {
  const args = { run: null, url: null, only: null, screens: null, port: 0, demo: null, lang: null, viewport: null, offline: false, bottom: false, dpr: null, density: null, check: false, shots: true }
  for (let index = 0; index < argv.length; index += 1) {
    const key = argv[index]
    const value = argv[index + 1]
    if (key === '--run') args.run = value
    else if (key === '--url') args.url = value
    else if (key === '--only') args.only = value.split(',').map((item) => item.trim()).filter(Boolean)
    else if (key === '--screens') args.screens = value.split(',').map((item) => item.trim()).filter(Boolean)
    else if (key === '--port') args.port = Number(value)
    else if (key === '--demo') args.demo = value
    else if (key === '--lang') args.lang = value
    else if (key === '--viewport') {
      const [width, height] = String(value).split('x').map(Number)
      if (!width || !height) throw new Error(`--viewport expects WIDTHxHEIGHT, got ${value}`)
      args.viewport = { width, height }
    } else if (key === '--dpr') args.dpr = Number(value)
    else if (key === '--density') args.density = value
    else if (key === '--no-shots') {
      args.shots = false
      continue
    } else if (key === '--offline' || key === '--bottom' || key === '--check') {
      args[key.slice(2)] = true
      continue
    }
    else if (key === '--help' || key === '-h') {
      console.log('Usage: node tool/ui-shots.mjs [--run name] [--url http://host:port] [--only v1,v2] [--screens s1,s2] [--demo empty,many,long] [--lang en] [--viewport 1024x700] [--offline] [--bottom] [--dpr 1] [--density compact] [--check] [--no-shots]')
      console.log(`Variants: ${Object.keys(VARIANTS).join(', ')}`)
      console.log(`Screens: ${Object.keys(SCREEN_ACTIONS).join(', ')}`)
      process.exit(0)
    } else continue
    index += 1
  }
  return args
}

function runName() {
  const now = new Date()
  const pad = (value) => String(value).padStart(2, '0')
  return `${now.getFullYear()}${pad(now.getMonth() + 1)}${pad(now.getDate())}-${pad(now.getHours())}${pad(now.getMinutes())}${pad(now.getSeconds())}`
}

/** A local Chromium: explicit override, Playwright cache (any revision), then system Chrome. */
function findBrowser() {
  const override = process.env.BILLOW_SHOTS_CHROME
  if (override) {
    if (!existsSync(override)) throw new Error(`BILLOW_SHOTS_CHROME does not exist: ${override}`)
    return override
  }
  const os = platform()
  const cacheRoots = [
    process.env.PLAYWRIGHT_BROWSERS_PATH,
    os === 'darwin' ? join(homedir(), 'Library', 'Caches', 'ms-playwright') : null,
    os === 'win32' ? join(process.env.LOCALAPPDATA ?? '', 'ms-playwright') : null,
    os === 'linux' ? join(homedir(), '.cache', 'ms-playwright') : null,
  ].filter(Boolean)
  const candidates = []
  for (const root of cacheRoots) {
    if (!existsSync(root)) continue
    const dirs = readdirSync(root)
      .filter((name) => /^chromium(_headless_shell)?-\d+$/.test(name))
      .sort((a, b) => Number(b.split('-').pop()) - Number(a.split('-').pop()))
    for (const dir of dirs) {
      const base = join(root, dir)
      for (const sub of readdirSync(base)) {
        const folder = join(base, sub)
        candidates.push(
          join(folder, 'chrome-headless-shell'),
          join(folder, 'chrome-headless-shell.exe'),
          join(folder, 'chrome'),
          join(folder, 'chrome.exe'),
          join(folder, 'Chromium.app', 'Contents', 'MacOS', 'Chromium'),
          join(folder, 'Google Chrome for Testing.app', 'Contents', 'MacOS', 'Google Chrome for Testing'),
        )
      }
    }
  }
  candidates.push(
    '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome',
    '/Applications/Chromium.app/Contents/MacOS/Chromium',
    '/usr/bin/google-chrome',
    '/usr/bin/chromium',
    '/usr/bin/chromium-browser',
    'C:\\Program Files\\Google\\Chrome\\Application\\chrome.exe',
  )
  const found = candidates.find((path) => existsSync(path))
  if (!found) {
    throw new Error('No local Chromium found. Install Chrome, run `npx playwright-core install chromium-headless-shell`, or set BILLOW_SHOTS_CHROME.')
  }
  return found
}

async function startVite(port) {
  const { createServer } = await import('vite')
  const server = await createServer({
    root: ROOT,
    logLevel: 'error',
    // A reload in the middle of a long matrix loses the active dialog and fixture.
    server: { port: port || 0, strictPort: false, host: '127.0.0.1', hmr: false, watch: null },
  })
  await server.listen()
  const address = server.httpServer?.address()
  const actualPort = typeof address === 'object' && address ? address.port : port
  return { url: `http://127.0.0.1:${actualPort}`, close: () => server.close() }
}

function pageUrl(base, form, demo) {
  const url = new URL(base)
  url.searchParams.set('platform', form)
  const flags = demo ? demo.split(',').map((item) => item.trim()).filter(Boolean) : []
  if (form === 'android') flags.unshift('android')
  if (form === 'ios') flags.unshift('ios')
  if (flags.length) url.searchParams.set('demo', flags.join(','))
  if (form === 'macos') url.searchParams.set('chrome', 'macos')
  if (form === 'windows') url.searchParams.set('chrome', 'windows')
  return url.toString()
}

function contextOptions(variant, args = {}) {
  const options = variantContextOptions(variant, args.lang)
  // `screen` follows the viewport, as with a maximized window; automatic density reads both.
  return {
    ...options,
    ...(args.viewport ? { viewport: args.viewport, screen: args.viewport } : {}),
    ...(args.dpr ? { deviceScaleFactor: args.dpr } : {}),
  }
}

function variantContextOptions(variant, lang) {
  const dark = variant.theme === 'dark'
  const base = { colorScheme: dark ? 'dark' : 'light', reducedMotion: 'reduce', locale: lang === 'en' ? 'en-US' : 'zh-CN' }
  if (isDesktopForm(variant.form)) {
    const mac = variant.form === 'macos'
    return {
      ...base,
      viewport: { width: 1280, height: 800 },
      deviceScaleFactor: 2,
      userAgent: mac
        ? 'Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0.0.0 Safari/537.36'
        : variant.form === 'linux'
          ? 'Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0.0.0 Safari/537.36'
          : 'Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0.0.0 Safari/537.36',
    }
  }
  const ios = variant.form === 'ios'
  return {
    ...base,
    viewport: { width: 390, height: 844 },
    deviceScaleFactor: 3,
    isMobile: true,
    hasTouch: true,
    userAgent: ios
      ? 'Mozilla/5.0 (iPhone; CPU iPhone OS 18_0 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Mobile/15E148'
      : 'Mozilla/5.0 (Linux; Android 15; Pixel 9) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0 Mobile Safari/537.36 wv',
  }
}

/** Run `fn(store)` against the mounted App's exposed store (dev builds expose the root instance). */
async function withStore(page, fn, arg) {
  return page.evaluate(
    async ({ source, value }) => {
      const app = document.getElementById('app')?.__vue_app__
      const store = app?._instance?.exposed?.store
      if (!store) throw new Error('App store is not reachable; is this the Vite demo?')
      // eslint-disable-next-line no-new-func
      const run = new Function('store', 'value', `return (${source})(store, value)`)
      return await run(store, value)
    },
    { source: fn.toString(), value: arg ?? null },
  )
}

/** Theme, platform form and the device safe areas the native shells would report. */
async function applyForm(page, variant) {
  await page.evaluate(({ theme, form }) => {
    const root = document.documentElement
    root.dataset.theme = theme
    root.dataset.platform = form
    if (form === 'ios') {
      root.setAttribute('data-ios', '')
      if (root.classList.contains('compact')) root.setAttribute('data-ios-compact', '')
      window.__billowInsets?.({ top: 47, right: 0, bottom: 34, left: 0, ime: 0 })
    } else if (form === 'android') {
      window.__billowInsets?.({ top: 24, right: 0, bottom: 24, left: 0, ime: 0 })
    }
  }, variant)
}

async function settle(page, ms = 450) {
  await page.waitForTimeout(ms)
}

async function resetOverlays(page) {
  await withStore(page, (store) => {
    store.exitIpSheetOpen.value = false
    store.dnsQueryOpen.value = false
    store.closeNetworkCheck()
    store.settingsTab.value = 'home'
    for (const toast of [...store.toasts.value]) store.dismissToast(toast.id)
  })
  await page.keyboard.press('Escape').catch(() => {})
  await settle(page, 200)
}

async function scrollTop(page) {
  await page.evaluate(() => {
    const main = document.querySelector('.main')
    if (main) main.scrollTop = 0
  })
}

async function scrollBottom(page) {
  await page.evaluate(() => {
    const main = document.querySelector('.main')
    if (main) main.scrollTop = main.scrollHeight
    for (const pane of document.querySelectorAll('.settings-detail, .settings-pane, .page-scroll')) {
      pane.scrollTop = pane.scrollHeight
    }
  })
}

/** Pages and open dialogs that scroll sideways (R10/R11), as short descriptions. */
async function horizontalOverflow(page) {
  return page.evaluate(() => {
    const found = []
    const targets = [
      ['main', document.querySelector('.main')],
      ['document', document.scrollingElement],
      ...[...document.querySelectorAll('.modal, .sheet, [role="dialog"]')].map((node) => ['dialog', node]),
    ]
    for (const [label, node] of targets) {
      if (!node) continue
      const style = getComputedStyle(node)
      if (style.overflowX === 'hidden' || style.overflowX === 'clip') continue
      if (node.scrollWidth - node.clientWidth > 1) {
        found.push(`${label}${node.className ? `.${String(node.className).split(' ').join('.')}` : ''} ${node.scrollWidth}>${node.clientWidth}`)
      }
    }
    return found
  })
}

/** Layout findings on the current screen (see `--check`), plus the title's left edge. */
async function auditLayout(page) {
  return page.evaluate(() => {
    const found = []
    const root = document.documentElement
    const main = document.querySelector('.main')
    const visible = (el) => el.checkVisibility?.({ checkOpacity: false, checkVisibilityCSS: true }) !== false
    const name = (el) => `${el.tagName.toLowerCase()}${typeof el.className === 'string' && el.className ? `.${el.className.trim().split(/\s+/).slice(0, 2).join('.')}` : ''}`
    const roots = [main, ...document.querySelectorAll('.modal, .palette, .menu')].filter(Boolean)
    const small = new Set()
    for (const scope of roots) {
      for (const el of scope.querySelectorAll('*')) {
        if (el.closest('svg, .sr-only, .cm-editor') || !visible(el)) continue
        const style = getComputedStyle(el)
        const text = [...el.childNodes].some((node) => node.nodeType === 3 && node.data.trim())
        const size = parseFloat(style.fontSize)
        if (text && root.hasAttribute('data-low-dpi') && (size < 12 || size % 1)) small.add(`${name(el)} ${size}px`)
        // Single-line controls must not cut their label.
        // Last results stay on one line, clear of the chevron.
        if (el.matches('.srow-desc[data-testid$="-recent"]') && el.getBoundingClientRect().height > parseFloat(style.lineHeight) * 1.5) {
          found.push(`wrapped summary "${el.textContent.trim()}"`)
        }
        if (text && el.matches('.btn, .segment, .settings-tab, .settings-subtab, .nav-item-label, .home-row-sub[data-testid="exit-ip-query"], h1, h2') && el.scrollWidth - el.clientWidth > 1 && style.display !== 'inline') {
          found.push(`cut label ${name(el)} "${el.textContent.trim().slice(0, 20)}"`)
        }
        // Segment labels sit in a child span and spill evenly to both sides. The selected one is
        // bolder, so every option is measured as if it were selected.
        if (el.matches('.segmented')) {
          const segments = [...el.querySelectorAll('.segment')]
          const active = segments.filter((segment) => segment.classList.contains('active'))
          for (const segment of segments) {
            for (const other of segments) other.classList.toggle('active', other === segment)
            const frame = segment.getBoundingClientRect()
            const boxes = [...segment.children].map((child) => child.getBoundingClientRect())
            const spill = Math.max(...boxes.map((box) => Math.max(frame.left - box.left, box.right - frame.right)))
            if (spill > 0.5) found.push(`segment label "${segment.textContent.trim()}" spills ${spill.toFixed(1)}px`)
            const past = el.matches('.scrollable') ? 0 : segments.at(-1).getBoundingClientRect().right - el.getBoundingClientRect().right
            if (past > 0.5) found.push(`segments past ${name(el)} by ${past.toFixed(1)}px`)
          }
          for (const segment of segments) segment.classList.toggle('active', active.includes(segment))
        }
        if (!/flex|grid|block/.test(style.display)) continue
        const items = [...el.children].filter((child) => {
          const own = getComputedStyle(child)
          return !/absolute|fixed|sticky/.test(own.position) && own.display !== 'contents' && own.display !== 'inline'
            && own.visibility !== 'hidden' && parseFloat(own.marginTop) >= 0 && parseFloat(own.marginLeft) >= 0 && !child.matches('.sr-only') && visible(child)
        }).slice(0, 60)
        const boxes = items.map((child) => child.getBoundingClientRect())
        for (let i = 1; i < items.length; i += 1) {
          for (let j = 0; j < i; j += 1) {
            const [a, b] = [boxes[j], boxes[i]]
            if (!a.width || !a.height || !b.width || !b.height) continue
            const x = Math.min(a.right, b.right) - Math.max(a.left, b.left)
            const y = Math.min(a.bottom, b.bottom) - Math.max(a.top, b.top)
            if (x > 1.5 && y > 1.5) found.push(`overlap ${name(items[j])} / ${name(items[i])} ${Math.round(x)}x${Math.round(y)}`)
          }
        }
      }
    }
    // Content that sticks out of the panel is clipped by .main and never shows up as a scrollbar.
    if (main) {
      const edge = main.getBoundingClientRect().right
      for (const el of main.querySelectorAll('.page > *, .card, .sgroup-card, .page-toolbar > *, .page-header-actions > *')) {
        const box = el.getBoundingClientRect()
        if (box.width && visible(el) && box.right > edge + 1) found.push(`past panel ${name(el)} by ${Math.round(box.right - edge)}px`)
      }
    }
    for (const size of small) found.push(`small type ${size}`)
    // Only the layer on top counts: a dialog has its own primary button.
    const layer = [...document.querySelectorAll('.modal')].filter(visible).at(-1) ?? main
    if (layer) {
      const primary = [...layer.querySelectorAll('.btn.primary, .btn.danger')].filter((el) => visible(el) && el.getBoundingClientRect().width)
      if (primary.length > 1) found.push(`${primary.length} primary buttons: ${primary.map((el) => el.textContent.trim().slice(0, 12)).join(' / ')}`)
      const probe = document.createElement('i')
      probe.style.background = 'var(--card-bg)'
      root.append(probe)
      const fill = getComputedStyle(probe).backgroundColor
      probe.remove()
      const isCard = (el) => {
        const style = getComputedStyle(el)
        return style.backgroundColor === fill && parseFloat(style.borderTopLeftRadius) >= 8 && el.offsetWidth > 160 && el.offsetHeight > 60 && !el.matches('button, input, textarea, .menu, .popover, .segmented, .group-head')
      }
      const cards = [...layer.querySelectorAll('*')].filter((el) => el instanceof HTMLElement && visible(el) && isCard(el))
      for (const card of cards) {
        const outer = cards.find((other) => other !== card && other.contains(card))
        if (outer) found.push(`card ${name(card)} inside card ${name(outer)}`)
        // Floating layers keep their shadow; what sits in the page has a hairline edge instead.
        const own = getComputedStyle(card)
        if (layer !== main || /absolute|fixed/.test(own.position)) continue
        const clear = /^(transparent|rgba\(.*, 0\))$/
        if (!(parseFloat(own.borderTopWidth) > 0) || clear.test(own.borderTopColor)) found.push(`card ${name(card)} has no edge`)
        if (own.boxShadow !== 'none') found.push(`card ${name(card)} has a shadow`)
      }
    }
    // Blur is off while checking, as on devices that do not draw it: what floats has to cover the page by itself.
    const alpha = (color) => (color === 'transparent' ? 0 : Number(/^(?:rgba\(.*,|color\(.*\/)\s*([\d.]+)\)$/.exec(color)?.[1] ?? 1))
    const floating = '.modal, .menu, .menu-sheet-cancel, .palette, .select-popover, .proxy-filter-drawer:not(.sheet), .chain-detail, .vr-type-popover, .conn-columns-popover, '
      + '.mobile-nav-bar.visible, .is-scrolled .mobile-status-veil, .back-bar, .proxies-toolbar, .settings-subhead, .tabbar'
    for (const el of document.querySelectorAll(floating)) {
      const { backgroundColor } = getComputedStyle(el)
      if (visible(el) && el.getBoundingClientRect().height && alpha(backgroundColor) < 1) found.push(`${name(el)} lets the page show through: ${backgroundColor}`)
    }
    // Virtual rows render at exactly the pitch the script uses.
    for (const [selector, token] of [['.rule-row', '--rule-row-h'], ['.conn-table tbody tr:not(.v-spacer)', '--conn-row-h']]) {
      if (!root.hasAttribute('data-density')) break
      const want = parseFloat(getComputedStyle(root).getPropertyValue(token))
      for (const row of document.querySelectorAll(selector)) {
        const height = row.getBoundingClientRect().height
        if (Math.abs(height - want) > 0.6) { found.push(`${selector} ${height}px, expected ${want}px`); break }
      }
    }
    // The first-run welcome is centered on purpose; every other page shares one title edge.
    const title = main && [...main.querySelectorAll('h1')].find((el) => !el.matches('.sr-only, .home-welcome-title') && visible(el))
    return { found: [...new Set(found)], left: title ? Math.round(title.getBoundingClientRect().left * 10) / 10 : null }
  })
}

/**
 * Controls of the top layer that answer taps across less than 44px, measured with
 * `elementFromPoint` from their middle outwards, so transparent tap areas count
 * and a neighbour that covers them does not.
 */
async function auditTouch(page) {
  return page.evaluate(async () => {
    if (!matchMedia('(hover: none)').matches) return []
    const visible = (el) => el.checkVisibility?.({ checkOpacity: true, checkVisibilityCSS: true }) !== false
    const layer = [...document.querySelectorAll('.modal, .palette, .menu, .sheet, .proxy-filter-drawer')].filter(visible).at(-1) ?? document.querySelector('.shell')
    const controls = [...layer.querySelectorAll('button, a[href], select, summary, input, textarea, [role="button"], [role="switch"], [role="tab"]')]
    const found = new Map()
    const scrollers = [...document.querySelectorAll('*')].filter((el) => el.scrollTop || el.scrollLeft).map((el) => [el, el.scrollTop, el.scrollLeft])
    for (const el of controls) {
      const box = el.getBoundingClientRect()
      // One bar per day is as wide as the month allows; the figures are in the table below it.
      if (el.matches('.daily-bar')) continue
      if (!visible(el) || box.width < 2 || box.height < 2 || el.closest('.sr-only, .cm-editor, [aria-hidden="true"], [inert]')) continue
      const measure = () => {
        el.scrollIntoView({ block: 'center', inline: 'center', behavior: 'instant' })
        const { left, top, width, height } = el.getBoundingClientRect()
        const [x, y] = [left + width / 2, top + height / 2]
        const hit = (px, py) => {
          const at = document.elementFromPoint(px, py)
          // A row that opens on tap stands for the name in it, which is a button for the keyboard.
          return Boolean(at && (el.contains(at) || at.closest('label')?.control === el || el.closest('tr.openable')?.contains(at)))
        }
        // Covered in the middle, e.g. below a sticky bar; the layout check reports real overlaps.
        if (!hit(x, y)) return null
        const reach = (dx, dy) => {
          let step = 0
          while (step < 60 && hit(x + dx * (step + 0.5), y + dy * (step + 0.5))) step += 0.5
          return step
        }
        return [reach(-1, 0) + reach(1, 0), reach(0, -1) + reach(0, 1)]
      }
      // Half a pixel per side is lost to the edge itself.
      const enough = (size) => !size || (size[0] >= 43 && size[1] >= 43)
      let size = measure()
      if (enough(size)) continue
      // A live list may have moved its rows in the middle of it.
      await new Promise((resolve) => setTimeout(resolve, 250))
      if (!el.isConnected) continue
      size = measure()
      if (enough(size)) continue
      const [w, h] = size
      const id = el.dataset.testid ?? el.closest('[data-testid]')?.dataset.testid ?? ''
      const kind = `${el.tagName.toLowerCase()}.${String(el.className).trim().split(/\s+/).slice(0, 3).join('.')}${id ? ` [${id}]` : ''}`
      const label = (el.getAttribute('aria-label') ?? el.textContent ?? '').trim().slice(0, 16)
      const key = kind.replace(/[^\x20-\x7e][^\]]*|\d+/g, '')
      const entry = found.get(key) ?? { text: `tap area ${kind} "${label}" ${Math.round(w)}x${Math.round(h)}`, count: 0 }
      entry.count += 1
      found.set(key, entry)
    }
    for (const [el, top, left] of scrollers) { el.scrollTop = top; el.scrollLeft = left }
    return [...found.values()].map(({ text, count }) => (count > 1 ? `${text} (${count} alike)` : text))
  })
}

/** Cards of Home outside its alerts, and the proxy groups fully on screen. */
async function checkHome(page) {
  const { cards, groups } = await page.evaluate(() => {
    const probe = document.createElement('i')
    probe.style.background = 'var(--card-bg)'
    document.documentElement.append(probe)
    const fill = getComputedStyle(probe).backgroundColor
    probe.remove()
    const cards = [...document.querySelectorAll('.main .page.home *')].filter((el) => {
      if (!(el instanceof HTMLElement) || el.closest('.home-notices') || el.checkVisibility?.() === false) return false
      const style = getComputedStyle(el)
      return style.backgroundColor === fill && parseFloat(style.borderTopLeftRadius) >= 8 && el.offsetWidth > 100 && el.offsetHeight > 40
        && !el.closest('.segmented, .toggle, .home-power')
    })
    const fold = document.querySelector('.tabbar')?.getBoundingClientRect().top ?? window.innerHeight
    const rows = [...document.querySelectorAll('[data-testid="groups-card"] .list-row')].map((row) => row.getBoundingClientRect())
    return { cards: cards.length, groups: rows.filter((box) => box.height > 0 && box.top >= 0 && box.bottom <= fold + 1).length }
  })
  const { width, height } = page.viewportSize()
  const want = FOLD[`${width}x${height}`]?.groups
  return [
    ...(cards > HOME_CARDS ? [`${cards} cards, at most ${HOME_CARDS} expected`] : []),
    ...(want && groups < want ? [`${groups} proxy groups above the fold, at least ${want} expected`] : []),
  ]
}

/** The connect button, the modes and the switches stay where they are while connecting, disconnecting and changing the mode. */
async function checkHomeSteady(page) {
  const steps = [
    ['disconnecting', (store) => store.disconnect()],
    ['connecting', (store) => store.connect()],
    ['switching to global', (store) => store.setMode('global')],
    ['switching to direct', (store) => store.setMode('direct')],
    ['switching to rule', (store) => store.setMode('rule')],
  ]
  const found = []
  for (const [label, run] of steps) {
    // Sampled on the way too: a control that moves and comes back is just as easy to miss.
    await page.evaluate(() => {
      const read = () => Object.fromEntries([...document.querySelectorAll('[data-testid="power"], [data-testid="mode-segmented"], [data-testid="takeover-card"] [role="switch"]')]
        .map((el) => [el.dataset.testid ?? el.className, el.getBoundingClientRect()])
        .map(([id, box]) => [id, [box.left, box.top]]))
      const first = read()
      const moved = {}
      const sample = () => {
        const now = read()
        for (const [id, [left, top]] of Object.entries(first)) {
          const shift = now[id] ? Math.max(Math.abs(now[id][0] - left), Math.abs(now[id][1] - top)) : Infinity
          if (shift > 1) moved[id] = Math.max(moved[id] ?? 0, shift)
        }
      }
      const timer = setInterval(sample, 30)
      window.__steady = () => { clearInterval(timer); sample(); return { seen: Object.keys(first), moved: Object.entries(moved) } }
    })
    await withStore(page, run)
    await settle(page, 700)
    const { seen, moved } = await page.evaluate(() => window.__steady())
    for (const id of ['power', 'mode-segmented']) if (!seen.includes(id)) found.push(`missing ${id} before ${label}`)
    for (const [id, shift] of moved) found.push(shift === null || shift === Infinity ? `${id} disappears while ${label}` : `${id} moves ${Math.round(shift)}px while ${label}`)
  }
  await withStore(page, (store) => {
    for (const toast of [...store.toasts.value]) store.dismissToast(toast.id)
  })
  return found
}

/** Nodes of the first open group that are fully on screen. */
async function checkProxiesFold(page) {
  const { width, height } = page.viewportSize()
  const want = FOLD[`${width}x${height}`]?.nodes
  if (!want) return []
  const { shown, total } = await page.evaluate(() => {
    const grid = document.querySelector('.page.proxies .nodes')
    const nodes = [...(grid?.querySelectorAll('.node') ?? [])].map((node) => node.getBoundingClientRect())
    return { total: nodes.length, shown: nodes.filter((box) => box.top >= 0 && box.bottom <= window.innerHeight + 1).length }
  })
  return shown < want ? [`${shown} nodes above the fold (${total} rendered in the first group), at least ${want} expected`] : []
}

async function isWideShell(page) {
  return page.evaluate(() => !document.querySelector('.shell.compact'))
}

/** A page, or one of the names the store maps to a page and tab (`connections`, `rule-providers`, …). */
async function goToolPage(page, variant, target) {
  await withStore(page, (store, next) => store.go(next), target)
  await settle(page, 600)
}

/** Diagnostics is one page on every form; phones reach it from the top of Settings. */
async function openTools(page) {
  await withStore(page, (store) => store.go('diagnostics'))
  await page.waitForSelector('[data-testid="tool-grid"]', { timeout: 5000 })
}

const SCREEN_ACTIONS = {
  home: (page) => withStore(page, (store) => store.go('home')),
  proxies: (page) => withStore(page, (store) => store.go('proxies')),
  profiles: openSubscriptions,
  connections: (page, variant) => goToolPage(page, variant, 'connections'),
  logs: (page, variant) => goToolPage(page, variant, 'logs'),
  rules: (page, variant) => goToolPage(page, variant, 'rules'),
  settings: (page) => withStore(page, (store) => store.openSettings('home')),
  resources: (page, variant) => goToolPage(page, variant, 'rule-providers'),
  tools: openTools,
  'network-check': async (page) => {
    await withStore(page, (store) => store.go('home'))
    await withStore(page, (store) => store.openNetworkCheck('leak'))
    await settle(page, 900)
  },
  'pane-network': (page) => withStore(page, (store) => store.openSettings('network')),
  'visual-rules': async (page, variant) => {
    await goToolPage(page, variant, 'rules')
    await press(page, 'rules-tab-custom')
    await page.waitForSelector('[data-testid="visual-rules-modal"]', { timeout: 5000 })
    await settle(page, 400)
  },
  'node-picker': async (page) => {
    await withStore(page, (store) => store.go('home'))
    await openByClick(page, '[data-testid="hero-node-pill"]', '.modal')
  },
  'proxies-display': async (page, variant) => {
    await withStore(page, (store) => store.go('proxies'))
    await openDisplay(page, variant)
    if ((await isWideShell(page)) && !(await page.$('#proxy-display-filters'))) await press(page, 'toggle-filter-section')
  },
  'profile-card-menu': async (page) => {
    await openSubscriptions(page)
    await openByClick(page, '[data-menu-trigger]', '.menu')
  },
  'conn-detail': async (page, variant) => {
    await goToolPage(page, variant, 'connections')
    // Near the left edge: the middle of a row is the chain's own popover.
    // Wide windows show the detail beside the table, narrow ones in a drawer, phones in a sheet.
    await openByClick(page, '[data-testid="connection-row"]', '[data-testid="connection-inspector"], .modal', { x: 90, y: 14 })
  },
}

/** Two of the user's own nodes on their tab of the profiles page. */
async function openCustomNodes(page) {
  await withStore(page, async (store) => {
    if (!store.customNodes.value.nodes.length) {
      await store.importCustomNodes('trojan://secret@home.example.com:443#自建 01\nss://YWVzLTEyOC1nY206cGFzcw@vps.example.com:8388#自建 02', { kind: 'direct' })
    }
    for (const toast of [...store.toasts.value]) store.dismissToast(toast.id)
    store.go('profiles')
  })
  await press(page, 'profiles-tab-custom')
  await page.waitForSelector('[data-testid="custom-nodes-panel"]', { timeout: 5000 })
  await settle(page, 400)
}

/** A previous custom-nodes screen can leave the other tab selected. */
async function openSubscriptions(page) {
  await withStore(page, (store) => store.go('profiles'))
  await page.waitForSelector('.page.profiles', { timeout: 5000 })
  const tab = page.locator('[data-testid="profiles-tab-subscriptions"][aria-selected="false"]')
  if (await tab.isVisible()) await tab.click()
}

const byId = (id) => `[data-testid="${id}"]`

/** Click through the DOM: Playwright would scroll the element into view first. */
async function press(page, id, value) {
  const selector = value ? `${byId(id)} [data-value="${value}"]` : byId(id)
  await page.waitForSelector(selector, { timeout: 5000 })
  await page.evaluate((target) => document.querySelector(target).click(), selector)
  await settle(page, 300)
}

/** 显示 on the proxies page: a popover on desktop, a sheet on phones. */
async function openDisplay(page) {
  await press(page, (await isWideShell(page)) ? 'toggle-proxy-filters' : 'toggle-options')
  await page.waitForSelector(byId('proxy-view-switch'), { timeout: 5000 })
}

async function runTroubleshooting(page) {
  await withStore(page, (store) => store.openTroubleshooting({ start: true }))
  await page.waitForSelector(`${byId('trouble-conclusion')}:not([data-status="running"])`, { timeout: 15000 })
  await page.waitForSelector(byId('trouble-start'), { timeout: 15000 })
}

async function openTraffic(page, period, grouping) {
  await withStore(page, async (store, value) => {
    if (!store.app.value.traffic_insights) await store.setTrafficInsights(true)
    store.openTrafficStats(value)
    for (const toast of [...store.toasts.value]) store.dismissToast(toast.id)
  }, period)
  await press(page, 'traffic-grouping', grouping)
  await page.waitForSelector('.traffic-stats tr[data-key]', { timeout: 5000 })
  await settle(page, 400)
}

/** Clicks the fully visible row nearest to the middle of the page; returns its key. */
function openMiddleRow(page) {
  return page.evaluate(() => {
    const body = document.querySelector('.main').getBoundingClientRect()
    const level = [...document.querySelectorAll('[data-level]')].at(-1)
    const middle = body.top + body.height / 2
    const row = [...level.querySelectorAll('tr[data-key].openable')]
      .map((item) => [item, item.getBoundingClientRect()])
      .filter(([, box]) => box.top >= body.top && box.bottom <= body.bottom)
      .sort((a, b) => Math.abs(a[1].top - middle) - Math.abs(b[1].top - middle))[0]?.[0]
    row?.querySelector('button').click()
    return row?.dataset.key ?? null
  })
}

/** Every read of the insights finds a few more apps and domains, as while browsing goes on. */
function growTraffic(page) {
  return withStore(page, (store) => {
    const read = store.backend.trafficInsights.bind(store.backend)
    let extra = 0
    store.backend.trafficInsights = async (...args) => {
      const view = await read(...args)
      extra += 4
      const more = (rows) => [...rows, ...Array.from({ length: extra }, (_, index) => ({ ...rows[0], name: `new-${index}.example`, upload: 1000 + index, download: 1000 + index }))]
      return { ...view, apps: more(view.apps), domains: more(view.domains) }
    }
  })
}

/** A long ranking, a row, and back: the scroll position and the focus have to return (R3). */
async function checkTrafficReturn(page) {
  const found = []
  await growTraffic(page)
  const state = () => page.evaluate(() => ({
    top: document.querySelector('.main').scrollTop,
    focus: document.activeElement?.closest('tr')?.dataset.key ?? null,
    open: document.querySelectorAll('[data-testid="traffic-detail"]').length,
  }))
  for (const grouping of ['app', 'domain']) {
    await press(page, 'traffic-grouping', grouping)
    await press(page, 'traffic-show-all')
    for (const [index, share] of [0.25, 0.5, 0.8, 1].entries()) {
      // Every refresh makes the list longer, so the end is somewhere else each time.
      await page.evaluate((part) => {
        const body = document.querySelector('.main')
        body.scrollTop = Math.round((body.scrollHeight - body.clientHeight) * part)
      }, share)
      await settle(page, 200)
      const before = await state()
      const key = await openMiddleRow(page)
      await settle(page, 250)
      const inside = await state()
      const how = index % 2 ? 'back button' : 'Escape'
      if (index % 2) await press(page, 'traffic-back')
      else await page.keyboard.press('Escape')
      // What the timer does every ten seconds; it must not move the reader, not even at the very end.
      await page.evaluate(() => document.dispatchEvent(new Event('visibilitychange')))
      await settle(page, 400)
      const after = await state()
      const at = `${grouping} list at ${Math.round(before.top)}px, ${how}`
      if (!key || inside.open !== 1 || after.open !== 0) found.push(`traffic return: ${at}: the detail did not open and close`)
      else {
        if (Math.abs(after.top - before.top) >= 1) found.push(`traffic return: ${at}: scrolled to ${Math.round(after.top)}px`)
        if (after.focus !== key) found.push(`traffic return: ${at}: focus on ${after.focus ?? 'no row'} instead of ${key}`)
      }
    }
  }
  return found
}

/** A subscription as people have it: a few groups pick nodes, the services follow one of them. */
async function loadManyGroups(page) {
  await withStore(page, async (store) => {
    const long = '【LOCAL】🇭🇰 香港|hyperpool-relay-01 >nnc'
    const dead = '【LOCAL】🇯🇵 日本|hyperpool-relay-02 >nnc'
    const icon = (color, shape) => `data:image/svg+xml,${encodeURIComponent(`<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 48 48"><rect width="48" height="48" rx="11" fill="${color}"/>${shape}</svg>`)}`
    const dot = '<circle cx="24" cy="24" r="11" fill="#fff"/>'
    const play = '<path d="M18 13l18 11-18 11z" fill="#fff"/>'
    const box = '<rect x="13" y="13" width="22" height="22" rx="5" fill="#fff"/>'
    const plan = [
      ['Available', long, icon('#2f7cf6', dot)],
      ['klm', '🇭🇰 Hong Kong 08', icon('#f59e0b', box)],
      ['Telegram', 'Available', icon('#29a9eb', play)],
      ['YouTube', 'Available', icon('#ff0033', play)],
      ['Netflix', 'klm', icon('#b20710', box)],
      ['Disney', 'Available', icon('#113ccf', dot)],
      ['ChatGPT', 'klm', icon('#10a37f', dot)],
      ['Spotify', 'DIRECT', icon('#1db954', dot)],
      ['Apple', 'DIRECT', icon('#6e6e73', dot)],
      ['下载', dead, null],
      ['国际流媒体与游戏平台加速专用代理组 International', long, null],
      ['Advertising & Tracking Protection for Everything', dead, icon('#8b5cf6', box)],
      ['漏网之鱼', 'Available', icon('#0ea5e9', play)],
    ]
    const names = plan.map(([name]) => name)
    const servers = [long, dead, '🇭🇰 Hong Kong 08', ...Array.from({ length: 24 }, (_, index) => `【LOCAL】🇸🇬 新加坡|hyperpool-relay-${String(index + 3).padStart(2, '0')} >nnc`)]
    const read = store.backend.state.bind(store.backend)
    store.backend.state = async (...args) => {
      const state = await read(...args)
      const auto = state.node_catalog.find((group) => group.kind === 'auto')
      const node = (name, now) => ({
        name, node_type: names.includes(name) ? 'Selector' : name === 'DIRECT' ? 'direct' : 'vless', tags: [], selected: name === now,
        delay_ms: name === dead || name === 'DIRECT' || names.includes(name) ? null : 60 + servers.indexOf(name) * 37, failed: name === dead,
      })
      const groups = plan.map(([name, now, image]) => ({
        name, kind: 'manual', group_type: 'Selector', now, sort: 'default', pinnable: false, fixed: null, hidden: false, icon: image,
        nodes: [...names.slice(0, 2).filter((item) => item !== name), 'DIRECT', ...servers].map((item) => node(item, now)),
      }))
      groups.splice(2, 0, { ...auto, name: '自动选择', now: dead, fixed: dead, hidden: false, icon: null, nodes: servers.map((item) => node(item, dead)) })
      return { ...state, node_catalog: groups }
    }
    await store.refresh()
    for (const toast of [...store.toasts.value]) store.dismissToast(toast.id)
  })
  await settle(page, 300)
}

/**
 * Every folded group is one line: icon, name and pick, no latency, nothing covering anything. The name and the
 * pick both stay readable, and a pick that fails says so.
 */
function readGroupLines(page, row, name) {
  return page.evaluate(([row, name]) => {
    const found = []
    const rows = [...document.querySelectorAll(row)].filter((el) => el.getBoundingClientRect().height)
    const fold = document.querySelector('.tabbar')?.getBoundingClientRect().top ?? window.innerHeight
    const shown = (el) => {
      if (el.closest('.sr-only')) return false
      for (let at = el; at; at = at.parentElement) if (getComputedStyle(at).opacity === '0' || getComputedStyle(at).clipPath !== 'none') return false
      return el.getBoundingClientRect().width > 0
    }
    const heights = new Set()
    let failed = 0
    for (const el of rows) {
      const title = el.querySelector(name)
      const label = title.textContent.trim().slice(0, 12)
      const box = el.getBoundingClientRect()
      heights.add(Math.round(box.height))
      if (box.height > 58) found.push(`"${label}" is ${Math.round(box.height)}px high`)
      const texts = []
      const walker = document.createTreeWalker(el, NodeFilter.SHOW_TEXT)
      while (walker.nextNode()) {
        const node = walker.currentNode
        if (!node.data.trim() || !shown(node.parentElement) || node.parentElement.closest('.menu, svg, .flag-emoji-text')) continue
        const range = document.createRange()
        range.selectNodeContents(node)
        texts.push([node.data, range.getBoundingClientRect()])
      }
      const middle = box.top + box.height / 2
      if (texts.some(([, at]) => at.top > middle || at.bottom < middle)) found.push(`"${label}" has more than one line`)
      const words = texts.map(([text]) => text).join(' ')
      if (/\d\s*ms\b|→|\+\d/.test(words)) found.push(`"${label}" shows a latency or a path: ${words}`)
      const pick = el.querySelector('.group-choice')
      if (!pick) { found.push(`"${label}" shows no pick`); continue }
      const parts = [title, ...[...pick.children].filter(shown), ...[...el.querySelectorAll('.plain-tag, .icon-btn, .group-chevron')].filter(shown)].map((part) => part.getBoundingClientRect())
      parts.forEach((a, index) => parts.slice(0, index).forEach((b) => {
        if (Math.min(a.right, b.right) - Math.max(a.left, b.left) > 0.5) found.push(`"${label}" has overlapping parts`)
      }))
      for (const [what, part] of [['name', title], ['pick', pick.querySelector('.group-choice-name') ?? pick]]) {
        // A flag and two Chinese characters, or four without one, are the least that still tells names apart.
        const cut = [part, ...part.querySelectorAll('span')].some((piece) => piece.scrollWidth > piece.clientWidth + 1 && getComputedStyle(piece).overflowX === 'hidden')
        if (cut && part.getBoundingClientRect().width < 56) found.push(`the ${what} of "${label}" has ${Math.round(part.getBoundingClientRect().width)}px`)
      }
      if (pick.querySelector('.group-choice-failed')) failed += 1
    }
    if (heights.size > 1) found.push(`different heights: ${[...heights].join(', ')}px`)
    return { found, failed, count: rows.length, visible: rows.filter((el) => el.getBoundingClientRect().top >= 0 && el.getBoundingClientRect().bottom <= fold + 1).length }
  }, [row, name])
}

const GROUP_LINES = {
  proxies: ['[data-group-card]:not(.open) .group-head', '.group-name strong'],
  home: ['[data-testid="groups-card"] .list-row', '.list-row-title'],
}

/** The one-line groups of a page at every window width and in both languages. */
async function checkGroupLines(page, variant, where) {
  await loadManyGroups(page)
  await withStore(page, (store, target) => store.go(target), where)
  await settle(page, 400)
  if (where === 'proxies') {
    await openDisplay(page)
    await press(page, 'toggle-show-auto-groups')
    if (await isWideShell(page)) await page.keyboard.press('Escape')
    else await press(page, 'close-proxy-filters')
    // Fold them all.
    for (let left = 20; left > 0 && await page.$('[data-group-card].open .group-toggle'); left -= 1) {
      await page.evaluate(() => document.querySelector('[data-group-card].open .group-toggle').click())
      await settle(page, 80)
    }
  } else if (await page.$(byId('home-groups-expand'))) await press(page, 'home-groups-expand')
  await page.mouse.move(1, 1)
  const found = []
  const original = page.viewportSize()
  const language = await withStore(page, (store) => store.language.value)
  for (const lang of ['zh-CN', 'en']) {
    await withStore(page, async (store, value) => {
      await store.setLanguage(value)
      for (const toast of [...store.toasts.value]) store.dismissToast(toast.id)
    }, lang)
    for (const [width, height] of [[360, 800], [390, 844], [768, 1024], [1024, 768], [1280, 800]]) {
      await page.setViewportSize({ width, height })
      await scrollTop(page)
      await settle(page, 250)
      const at = `${lang} ${width}px`
      const lines = await readGroupLines(page, ...GROUP_LINES[where])
      found.push(...lines.found.map((item) => `${at}: ${item}`))
      if (lines.count < 12) found.push(`${at}: only ${lines.count} groups`)
      if (lines.failed !== 3) found.push(`${at}: ${lines.failed} groups say that their node fails, 3 expected`)
      const want = where === 'proxies' && FOLD[`${width}x${height}`]?.folded
      if (want && lines.visible < want) found.push(`${at}: ${lines.visible} folded groups above the fold, at least ${want} expected`)
      for (const item of await horizontalOverflow(page)) found.push(`${at}: ${item}`)
      if (await page.evaluate(() => matchMedia('(hover: none)').matches)) continue
      // The pick makes room for the buttons that hovering or the keyboard brings up.
      const row = page.locator(GROUP_LINES[where][0]).first()
      for (const state of ['hovered', 'focused']) {
        if (state === 'hovered') await row.hover({ position: { x: 60, y: 20 } })
        else {
          await page.mouse.move(1, 1)
          await row.locator('button').first().focus()
          await page.keyboard.press('Tab')
        }
        await settle(page, 250)
        found.push(...(await readGroupLines(page, ...GROUP_LINES[where])).found.map((item) => `${at} ${state}: ${item}`))
        const buttons = await row.evaluate((el) => [...(el.closest('.list-row') ?? el).querySelectorAll('.icon-btn')].filter((button) => getComputedStyle(button).opacity === '1').length)
        if (!buttons) found.push(`${at} ${state}: no buttons`)
      }
      await page.evaluate(() => document.activeElement?.blur())
      await page.mouse.move(1, 1)
    }
  }
  await withStore(page, (store, value) => store.setLanguage(value), language)
  await page.setViewportSize(original)
  // The next screens expect their first group open.
  await page.evaluate(() => { for (const key of ['proxy-open', 'proxy-show-auto-groups']) localStorage.removeItem(`billow:${key}`) })
  await settle(page, 300)
  return found
}

/**
 * Route, address, state and rules share the second line of a custom node: the address gives way first, then the route.
 * On the first line a name is whole where it fits; where it does not, its start keeps 4em or all of a shorter one.
 */
async function checkCustomNodeRows(page) {
  await withStore(page, async (store) => {
    const link = (host, name) => `trojan://secret@${host}:443#${encodeURIComponent(name)}`
    const group = '一个名字特别长的订阅代理组用于测试截断 International Relay'
    await store.importCustomNodes([link('9.142.9.172', 'webshare'), link('hyperpods-hk.124.example.com', 'nnc-replace'), link('2001-678-12ac-2301.ipv6.example.com', '🇭🇰 香港|nnr'), link('198.51.100.7', 'US-hyperpods.example.com'), link('198.51.100.8', '🇭🇰 香港 高速专线中转备用节点')].join('\n'), { kind: 'profile_group', group: null })
    await store.importCustomNodes(link('158.51.112.3', 'long-route'), { kind: 'profile_group', group })
    await store.importCustomNodes(link('203.0.113.9', 'missing-front'), { kind: 'custom_node', id: 'gone-with-a-long-identifier' })
  })
  await openCustomNodes(page)
  const found = []
  const original = page.viewportSize()
  const language = await withStore(page, (store) => store.language.value)
  for (const lang of ['zh-CN', 'en']) {
    await withStore(page, async (store, value) => {
      await store.setLanguage(value)
      for (const toast of [...store.toasts.value]) store.dismissToast(toast.id)
    }, lang)
    for (const width of [360, 390, 768, 1280]) {
      await page.setViewportSize({ width, height: original.height })
      await settle(page, 250)
      const problems = await page.evaluate(() => {
        const problems = []
        const rows = [...document.querySelectorAll('.custom-node-meta-main')]
        if (rows.length < 7) problems.push(`only ${rows.length} rows`)
        /** The text as drawn: cut off by every box around it that cuts. */
        const ink = (el, row) => {
          let [left, right] = [Infinity, -Infinity]
          const walker = document.createTreeWalker(el, NodeFilter.SHOW_TEXT)
          while (walker.nextNode()) {
            const node = walker.currentNode
            if (!node.data.trim() || node.parentElement.closest('.sr-only')) continue
            const range = document.createRange()
            range.selectNodeContents(node)
            let { left: from, right: to } = range.getBoundingClientRect()
            for (let at = node.parentElement; at !== row; at = at.parentElement) {
              // Inline boxes do not cut, whatever their overflow says.
              if (getComputedStyle(at).overflowX === 'visible' || getComputedStyle(at).display === 'inline') continue
              const box = at.getBoundingClientRect()
              from = Math.max(from, box.left)
              to = Math.min(to, box.right)
            }
            left = Math.min(left, from)
            right = Math.max(right, to)
          }
          return { left, right }
        }
        for (const row of rows) {
          const label = row.closest('li').querySelector('.custom-node-name').textContent.trim()
          const parts = [...row.children].map((el) => ink(el, row)).filter((part) => part.right - part.left > 0.5)
          for (let index = 1; index < parts.length; index += 1) {
            const over = parts[index - 1].right - parts[index].left
            if (over > 0.5) problems.push(`"${label}": texts overlap by ${Math.round(over)}px`)
          }
          const route = row.querySelector('.custom-route-trigger')
          const address = row.querySelector('.custom-node-endpoint')
          const cut = route.scrollWidth > route.clientWidth + 1
          if (cut && address && address.getBoundingClientRect().width > 1) problems.push(`"${label}": the route is cut before the address`)
          const name = row.closest('li').querySelector('.custom-node-name')
          const [head, tail] = ['.node-name-head', '.node-name-tail'].map((part) => name.querySelector(part))
          const lost = (el) => (el ? el.scrollWidth - el.clientWidth : 0)
          const line = name.parentElement
          const free = line.getBoundingClientRect().right - line.lastElementChild.getBoundingClientRect().right
          if ((lost(head) > 1 || lost(tail) > 1) && free > 1) problems.push(`"${label}": the name is cut with ${Math.round(free)}px to spare`)
          if (head.clientWidth < Math.min(parseFloat(getComputedStyle(name).fontSize) * 4, head.scrollWidth) - 1) problems.push(`"${label}": the start of the name is cut to ${head.clientWidth}px`)
        }
        return problems
      })
      found.push(...problems.map((item) => `${lang} ${width}px: ${item}`))
    }
  }
  await withStore(page, (store, value) => store.setLanguage(value), language)
  await page.setViewportSize(original)
  await settle(page, 300)
  return found
}

const HOME_WIDTHS = [[360, 800], [600, 800], [768, 1024], [1024, 768], [1280, 800]]

/** The current-node row with a long name and a TCP latency: nothing covers anything, and touch screens show no hover buttons. */
async function checkHomeNodeRow(page) {
  const found = []
  const original = page.viewportSize()
  const language = await withStore(page, (store) => store.language.value)
  await withStore(page, async (store) => {
    const { name } = store.nodeCatalog.value.find((group) => group.kind === 'manual')
    const groups = store.nodeIndex.value.byName
    const longest = groups.get(name).nodes.filter((node) => !groups.has(node.name)).sort((a, b) => b.name.length - a.name.length)[0].name
    await store.selectNode(name, longest)
    if (!store.isHomeGroupPinned(name)) store.toggleHomePinnedGroup(name)
    store.testResults.value = { ...store.testResults.value, [longest]: { delay: 1234, failed: false, delay_kind: 'tcping' } }
    store.go('home')
  })
  const touch = await page.evaluate(() => matchMedia('(hover: none)').matches)
  for (const lang of ['zh-CN', 'en']) {
    await withStore(page, async (store, value) => {
      await store.setLanguage(value)
      for (const toast of [...store.toasts.value]) store.dismissToast(toast.id)
    }, lang)
    for (const [width, height] of HOME_WIDTHS) {
      await page.setViewportSize({ width, height })
      await page.mouse.move(1, 1)
      await settle(page, 300)
      for (const state of touch ? ['at rest'] : ['at rest', 'hovered', 'focused']) {
        if (state === 'hovered') await page.hover('.home-node')
        if (state === 'focused') {
          await page.mouse.move(1, 1)
          await page.focus('.home-node')
          await page.keyboard.press('Tab')
        }
        await settle(page, 300)
        const { missing, clashes, buttons, gaps } = await page.evaluate(() => {
          const row = document.querySelector('.home-node-row')
          const shown = (el) => {
            for (let at = el; at && at !== row; at = at.parentElement) {
              const style = getComputedStyle(at)
              if (style.opacity === '0' || style.display === 'none' || style.visibility === 'hidden' || style.clipPath !== 'none') return false
            }
            return el.getBoundingClientRect().width > 2
          }
          /** The text itself, cut off where its box cuts it. */
          const ink = (el) => {
            const box = el.getBoundingClientRect()
            const range = document.createRange()
            range.selectNodeContents(el)
            const text = range.getBoundingClientRect()
            return { left: Math.max(box.left, text.left), right: Math.min(box.right, text.right), top: box.top, bottom: box.bottom }
          }
          const texts = ['.chain-exit', '.home-node-delay'].map((selector) => [selector, row?.querySelector(selector)])
          const parts = [
            ...texts.filter(([, el]) => el && shown(el)).map(([id, el]) => [id, ink(el)]),
            ...[...(row?.querySelectorAll('.icon-btn') ?? [])].filter(shown).map((el) => [el.dataset.testid, el.getBoundingClientRect()]),
          ]
          const clashes = parts.flatMap(([id, a], index) => parts.slice(0, index).flatMap(([other, b]) => {
            const x = Math.min(a.right, b.right) - Math.max(a.left, b.left)
            const y = Math.min(a.bottom, b.bottom) - Math.max(a.top, b.top)
            return x > 0.5 && y > 0.5 ? [`${other} / ${id} by ${Math.round(x)}px`] : []
          }))
          return {
            missing: texts.filter(([, el]) => !el || !shown(el)).map(([id]) => id),
            clashes,
            buttons: parts.map(([id]) => id).filter((id) => /^(home-retest-primary|pin-group-)/.test(id)),
            gaps: [...document.querySelectorAll('.home-takeover-cell')].map((cell) =>
              cell.querySelector('.toggle').getBoundingClientRect().left - ink(cell.querySelector('.home-takeover-label')).right),
          }
        })
        const at = `current node ${lang} ${width}px ${state}`
        for (const id of missing) found.push(`${at}: ${id} is not shown`)
        for (const clash of clashes) found.push(`${at}: overlap ${clash}`)
        if (touch && buttons.length) found.push(`${at}: hover buttons on a touch screen: ${buttons.join(', ')}`)
        if (state === 'hovered' && width >= 1024 && buttons.length < 2) found.push(`${at}: hovering does not offer the retest and the pin`)
        for (const gap of gaps) if (gap < 8) found.push(`${at}: ${gap.toFixed(1)}px between a switch and its name`)
      }
      for (const item of await horizontalOverflow(page)) found.push(`current node ${lang} ${width}px: ${item}`)
    }
  }
  await withStore(page, (store, value) => store.setLanguage(value), language)
  await page.setViewportSize(original)
  await page.mouse.move(1, 1)
  await page.evaluate(() => document.activeElement?.blur())
  await settle(page, 300)
  return found
}

/** The level buttons of the logs with one to three levels chosen and a four-digit count, in both languages. */
async function checkLogLevels(page) {
  const found = []
  if (await isWideShell(page)) return found
  const original = page.viewportSize()
  const language = await withStore(page, (store) => store.language.value)
  for (const lang of ['zh-CN', 'en']) {
    await withStore(page, (store, value) => store.setLanguage(value), lang)
    for (const width of [360, original.width]) {
      await page.setViewportSize({ width, height: original.height })
      await settle(page, 200)
      for (const levels of [['debug'], ['warning'], ['info', 'warning'], ['info', 'warning', 'error']]) {
        await press(page, 'log-levels', 'all')
        for (const level of levels) {
          await press(page, 'toggle-log-filters')
          await press(page, `log-level-${level}`)
        }
        const problems = await page.evaluate(() => {
          const row = document.querySelector('.log-levels')
          const issues = row.querySelector('[data-value="issues"]')
          const label = [...issues.childNodes].find((node) => node.nodeType === 3 && node.data.trim())
          const before = label.data
          label.data = `${before.trim().replace(/\s*\d+$/, '')} 1999`
          const edge = row.getBoundingClientRect().right
          const button = row.querySelector('.log-level-menu')
          const box = button.getBoundingClientRect()
          const problems = []
          // Fonts differ a little between devices, so touching the edge is already too much.
          if (edge - box.right < 4) problems.push(`the level button ends ${(edge - box.right).toFixed(1)}px before the edge`)
          if (button.scrollWidth > button.clientWidth) problems.push('the level button cuts its label')
          if (issues.scrollWidth > issues.clientWidth) problems.push('the warnings button cuts its label')
          if (box.left < issues.getBoundingClientRect().right) problems.push('the level button overlaps the presets')
          if (!button.classList.contains('active')) problems.push('the level button does not show that levels are chosen')
          label.data = before
          return problems
        })
        for (const problem of problems) found.push(`log levels ${lang} ${width}px ${levels.join('+')}: ${problem}`)
      }
    }
  }
  await withStore(page, (store, value) => store.setLanguage(value), language)
  await page.setViewportSize(original)
  await settle(page, 200)
  return found
}

Object.assign(SCREEN_ACTIONS, {
  'home-long-node': checkHomeNodeRow,
  'custom-node-rows': checkCustomNodeRows,
  'proxies-groups': (page, variant) => checkGroupLines(page, variant, 'proxies'),
  'home-groups': (page, variant) => checkGroupLines(page, variant, 'home'),
  'logs-levels': async (page, variant) => {
    await goToolPage(page, variant, 'logs')
    return checkLogLevels(page)
  },
  'proxies-fold': async (page) => {
    await withStore(page, (store) => store.go('proxies'))
    await page.waitForSelector('.page.proxies .node', { timeout: 5000 })
    await settle(page, 400)
    return checkProxiesFold(page)
  },
  'traffic-return': async (page) => {
    await openTraffic(page, 'month', 'app')
    return checkTrafficReturn(page)
  },
  'troubleshoot-fail': runTroubleshooting,
})

/** Elements of `FIRST_SCREEN` that are missing or below the fold. */
async function belowFold(page, ids) {
  return page.evaluate((wanted) => wanted.flatMap((id) => {
    const el = document.querySelector(`[data-testid="${id}"]`)
    if (!el) return [`missing ${id}`]
    const box = el.getBoundingClientRect()
    const frame = (el.closest('.modal-body') ?? el.closest('.modal') ?? document.documentElement).getBoundingClientRect()
    return box.top < frame.top - 1 || box.bottom > frame.bottom + 1 ? [`${id} needs scrolling`] : []
  }), ids)
}

async function openByClick(page, trigger, opened, position) {
  await page.waitForSelector(trigger, { timeout: 5000 })
  await page.locator(trigger).first().click(position ? { position } : {})
  await page.waitForSelector(opened, { timeout: 5000 })
  await settle(page, 400)
}

async function shootVariant(browser, baseUrl, name, variant, screens, outDir, args = {}) {
  const context = await browser.newContext(contextOptions(variant, args))
  const page = await context.newPage()
  const localOrigin = new URL(baseUrl).origin
  await page.route(/^https?:\/\//i, (route) => {
    const url = route.request().url()
    if (url.startsWith(localOrigin)) return route.continue()
    return route.abort()
  })
  if (args.density) await page.addInitScript((value) => localStorage.setItem('billow.density', value), args.density)
  const errors = []
  page.on('pageerror', (error) => errors.push(error.message))
  const load = async (demo) => {
    await page.goto(pageUrl(baseUrl, variant.form, demo), { waitUntil: 'domcontentloaded', timeout: 60000 })
    await page.waitForSelector('.shell .main', { timeout: 20000 })
    if (args.check) await page.addStyleTag({ content: '*, *::before, *::after { backdrop-filter: none !important; -webkit-backdrop-filter: none !important }' })
    await settle(page, 600)
    await withStore(page, async (store, { theme, lang, offline }) => {
      await store.setTheme?.(theme)
      if (lang) await store.setLanguage?.(lang)
      if (!offline && !store.snapshot.value.connected) await store.connect()
    }, { theme: variant.theme, lang: args.lang, offline: Boolean(args.offline) })
    await settle(page, 1800)
  }
  await load(args.demo)
  // Only what the run asked for is skipped: a connect that fails still shows up as findings.
  const empty = Boolean(args.demo?.split(',').includes('empty'))
  let used = false
  const written = []
  const overflow = []
  const lefts = new Map()
  for (const screen of screens) {
    const state = TOOL_STATES[screen]
    if ((args.offline || empty) && NEEDS_CONNECTION.includes(screen)) {
      console.warn(`${screen} needs a connection; skipped`)
      continue
    }
    if (empty && NEEDS_PROFILE.includes(screen)) {
      console.warn(`${screen} needs a profile; skipped`)
      continue
    }
    // Tool states start without earlier results and leave none for the next screen.
    if (state !== undefined || used) {
      await page.evaluate(() => {
        for (const key of Object.keys(localStorage)) if (key.startsWith('billow:tool-results:')) localStorage.removeItem(key)
      })
      // Both flags name the nodes and `long` wins; this screen is about its own names.
      const demo = state === 'same-prefix' ? args.demo?.split(',').filter((flag) => flag !== 'long').join(',') : args.demo
      await load([demo, state].filter(Boolean).join(','))
    }
    used = state !== undefined
    await resetOverlays(page)
    await applyForm(page, variant)
    let reported
    try {
      reported = await SCREEN_ACTIONS[screen](page, variant)
    } catch (error) {
      if (!args.check) throw error
      // One screen that does not open is a finding; the others still get checked.
      overflow.push(`${screen}: did not open: ${String(error?.message ?? error).split('\n')[0]}`)
      used = true
      continue
    }
    if (args.check && Array.isArray(reported)) overflow.push(...reported.map((item) => `${screen}: ${item}`))
    await scrollTop(page)
    await settle(page)
    if (args.bottom) {
      await scrollBottom(page)
      await settle(page, 250)
    }
    if (args.shots) {
      const file = join(outDir, `${name}-${screen}.png`)
      await page.screenshot({ path: file })
      written.push(file)
    }
    if (args.check) {
      const { found, left } = await auditLayout(page)
      const firstScreen = (FIRST_SCREEN[screen] ?? []).map((id) => (args.offline || empty ? OFFLINE_STAND_IN[id] ?? id : id))
      for (const item of [...found, ...await belowFold(page, firstScreen), ...await auditTouch(page)]) overflow.push(`${screen}: ${item}`)
      // The demo needs a profile and a connection for these.
      if (screen === 'home' && !args.offline && !empty) {
        // The tap area check leaves the page scrolled.
        await scrollTop(page)
        overflow.push(...[...await checkHome(page), ...await checkHomeSteady(page)].map((item) => `${screen}: ${item}`))
      }
      if (left != null && isDesktopForm(variant.form)) lefts.set(left, [...(lefts.get(left) ?? []), screen])
    }
    for (const item of await horizontalOverflow(page)) overflow.push(`${screen}: ${item}`)
  }
  await context.close()
  if (lefts.size > 1) overflow.push(`title edge differs: ${[...lefts].map(([left, names]) => `${left}px ${names.join('/')}`).join('; ')}`)
  if (errors.length) console.warn(`[${name}] page errors:\n  ${errors.join('\n  ')}`)
  if (overflow.length) console.warn(`[${name}] layout findings:\n  ${overflow.join('\n  ')}`)
  return { written, findings: errors.length + overflow.length }
}

async function main() {
  const args = parseArgs(process.argv.slice(2))
  const variants = (args.only ?? Object.keys(RUNS)).filter((name) => {
    if (!VARIANTS[name]) console.warn(`Unknown variant ${name}; skipped`)
    return Boolean(VARIANTS[name])
  })
  const screensOf = (name) => ((args.screens?.includes('all') ? null : args.screens) ?? RUNS[name] ?? RUNS[isDesktopForm(VARIANTS[name].form) ? 'windows-light' : 'ios-dark']).filter((screen) => {
    if (!SCREEN_ACTIONS[screen]) console.warn(`Unknown screen ${screen}; skipped`)
    return Boolean(SCREEN_ACTIONS[screen])
  })
  const outDir = join(ROOT, '.ui-shots', args.run ?? runName())
  if (args.shots) mkdirSync(outDir, { recursive: true })

  const { chromium } = await import('playwright-core')
  const executablePath = findBrowser()
  const server = args.url ? null : await startVite(args.port)
  const baseUrl = args.url ?? server.url
  const browser = await chromium.launch({ executablePath, headless: true })
  let count = 0
  let findings = 0
  try {
    for (const name of variants) {
      const screens = screensOf(name)
      const result = await shootVariant(browser, baseUrl, name, VARIANTS[name], screens, outDir, args)
      count += result.written.length
      findings += result.findings
      console.log(`${name}: ${screens.length} screens, ${result.written.length} screenshots`)
    }
  } finally {
    await browser.close()
    await server?.close()
  }
  if (args.shots) console.log(`Wrote ${count} screenshots to ${outDir}`)
  if (args.check) {
    console.log(findings ? `Layout check: ${findings} findings` : 'Layout check passed')
    if (findings) process.exitCode = 1
  }
}

main().catch((error) => {
  console.error(error instanceof Error ? error.message : error)
  process.exit(1)
})
