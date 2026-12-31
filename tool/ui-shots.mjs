#!/usr/bin/env node
// UI acceptance screenshots of the Vite demo (no Tauri, no network).
//
//   npm run ui:shots                      # all variants and screens
//   npm run ui:shots -- --run before-x    # name the output folder
//   npm run ui:shots -- --only ios-light,macos-dark,windows-light --screens home,connections,exit-ip
//   npm run ui:shots -- --url http://localhost:1420   # reuse a running `npm run dev`
//
// Boundary walks (R10/R11) add options on top of the variants and screens:
//   --demo empty|many|long   # demo data shape, comma-separated (`?demo=`)
//   --lang en                # switch the UI language before shooting
//   --viewport 1024x700      # override the variant viewport
//   --offline                # keep the kernel stopped instead of connecting first
//   --bottom                 # scroll the page to the bottom before each shot
//   --dpr 1                  # device pixel ratio (1 = 100% scaling)
//   --density compact        # fix the interface density instead of automatic
//   --check                  # audit layout and exit 1 on findings
//   --no-shots               # audit without writing screenshots
// Each run also prints pages or open dialogs that scroll horizontally. `--check` adds
// overlapping siblings, cards inside cards, more than one filled primary button, one shared title
// edge on desktop, 12px whole-pixel type on low-DPI desktops, and virtual rows that match their
// density, and page cards with one hairline edge and no shadow. Home is also held to three cards, the proxy groups
// that fit above the fold and controls that stay put while connecting or switching the mode; the proxies
// page to the nodes above the fold. Phones and tablets also report controls that answer taps across less than 44px. `--screens all` includes every
// settings pane, the common dialogs and the tool states below.
//
// Tool states (`--screens tool-states` for all of them) load their own demo data on a fresh
// page: tools-recent, traffic-month, traffic-detail, traffic-return,
// bandwidth-running, bandwidth-done, bandwidth-upload-fail, bandwidth-history, service-check,
// node-matrix, service-check-cancel, service-check-cancel-issues, node-matrix-cancel, leak-cancel,
// troubleshoot-cancel, tools-cancel, troubleshoot, troubleshoot-fail, service-check-fail, leak-fail, exit-ip-fail,
// proxies-long-names, proxies-fold, home-long-node, logs-levels.
// `traffic-return` also drills into a long ranking and back while a refresh adds rows, and with
// `--check` reports a lost scroll position or focus. `home-long-node` puts the longest node name and
// a TCP latency into the current-node row of a pinned group, at every window width and in both
// languages. `logs-levels` selects one and several levels on phones. `proxies-long-names` checks the columns per window width and density,
// that alike names stay distinguishable, and that hovering a card does not move its name.
// They need a connection, so `--offline` and `--demo empty` skip them, along with the menus
// and details of rows that are not there.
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

const SCREENS = [
  'home',
  'proxies',
  'profiles',
  'connections',
  'logs',
  'rules',
  'resources',
  'proxy-providers',
  'settings',
  'settings-sub',
  'tools',
  'network-check',
  'traffic-stats',
  'exit-ip',
  'tailscale',
]

/** Settings panes and dialogs on top of SCREENS; used by `--screens all`. */
const PANES = ['general', 'appearance', 'stats', 'proxy', 'tun', 'network', 'dns', 'nodes', 'kernel', 'backup', 'about']
const EXTRA_SCREENS = [
  ...PANES.map((pane) => `pane-${pane}`),
  'visual-rules',
  'node-picker',
  'dns-query',
  'bandwidth',
  'add-profile',
  'proxies-display',
  'proxies-menu',
  'profiles-menu',
  'profile-card-menu',
  'palette',
  'menu',
  'conn-detail',
  'connections-menu',
  'logs-menu',
  'resources-menu',
  'node-detail',
  'snapshots',
  'override-library',
  'webdav-backups',
  'backup-restore',
  'custom-nodes',
  'custom-node-import',
  'landing-rules',
]

/** States of the tools, each on a fresh page with the demo flags it needs. */
const TOOL_STATES = {
  'tools-recent': '',
  'traffic-month': 'traffic',
  'traffic-detail': 'traffic',
  'traffic-return': 'traffic-busy',
  'bandwidth-running': 'bandwidth-slow',
  'bandwidth-done': '',
  'bandwidth-upload-fail': 'bandwidth-upload-fail',
  'bandwidth-history': '',
  'service-check': '',
  'node-matrix': '',
  'service-check-cancel': '',
  'service-check-cancel-issues': '',
  'node-matrix-cancel': '',
  'leak-cancel': '',
  'troubleshoot-cancel': '',
  'tools-cancel': '',
  troubleshoot: '',
  'troubleshoot-fail': 'diagnostics-fail',
  'service-check-fail': 'diagnostics-fail',
  'leak-fail': 'diagnostics-fail',
  'exit-ip-fail': 'diagnostics-fail',
  'proxies-long-names': 'same-prefix',
  // The usual demo group has 22 nodes, fewer than the first screen has to hold.
  'proxies-fold': 'same-prefix',
  'home-long-node': 'long',
  'logs-levels': 'many',
}

/** What must be on screen without scrolling (`--check`). */
const FIRST_SCREEN = {
  bandwidth: ['bandwidth-target', 'bandwidth-start'],
  'bandwidth-running': ['bandwidth-phase', 'bandwidth-stop', 'bandwidth-download-rate'],
  'bandwidth-done': ['bandwidth-target', 'bandwidth-start', 'bandwidth-download-rate', 'bandwidth-upload-rate'],
  'network-check': ['leak-verdict'],
  'troubleshoot-fail': ['trouble-conclusion', 'trouble-start'],
  'service-check-cancel': ['network-check-summary', 'network-check-continue'],
  'leak-cancel': ['leak-verdict'],
  'troubleshoot-cancel': ['trouble-conclusion', 'trouble-start'],
}

/** What the default windows have to show without scrolling (`--check`, R2 and R3 of 2026-12-31). */
const FOLD = {
  '1280x800': { groups: 5, nodes: 24 },
  '390x844': { groups: 3 },
}
const HOME_CARDS = 3

/** What a tool shows in place of a `FIRST_SCREEN` element while nothing is connected. */
const OFFLINE_STAND_IN = {
  'leak-verdict': 'network-check-offline',
  'bandwidth-start': 'bandwidth-resolve',
}

/** Screens that open from something only a profile, or only a running kernel, puts on the page. */
const NEEDS_PROFILE = ['node-picker', 'proxies-display', 'proxies-menu', 'profile-card-menu', 'node-detail']
const NEEDS_CONNECTION = ['conn-detail', 'connections-menu', ...Object.keys(TOOL_STATES)]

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
      console.log(`Screens: ${SCREENS.join(', ')}\nWith --screens all: ${EXTRA_SCREENS.join(', ')}\nWith --screens all or tool-states: ${Object.keys(TOOL_STATES).join(', ')}`)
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
  'settings-sub': (page) => withStore(page, (store) => store.openSettings('network')),
  resources: (page, variant) => goToolPage(page, variant, 'rule-providers'),
  'proxy-providers': (page, variant) => goToolPage(page, variant, 'proxy-providers'),
  tools: openTools,
  'network-check': async (page) => {
    await withStore(page, (store) => store.go('home'))
    await withStore(page, (store) => store.openNetworkCheck('leak'))
    await settle(page, 900)
  },
  'traffic-stats': async (page) => {
    await withStore(page, (store) => store.openTrafficStats())
    await settle(page, 600)
  },
  'exit-ip': async (page) => {
    await withStore(page, (store) => store.go('home'))
    await withStore(page, (store) => store.openExitIpSheet())
    await settle(page, 900)
  },
  tailscale: (page) => withStore(page, async (store) => {
    await store.setTailscaleFeatureEnabled(true, { silent: true })
    store.openSettings('tailscale')
  }),
  ...Object.fromEntries(PANES.map((pane) => [
    `pane-${pane}`,
    (page) => withStore(page, (store, id) => store.openSettings(id), pane),
  ])),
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
  'dns-query': async (page) => {
    await withStore(page, (store) => store.go('home'))
    await withStore(page, (store) => store.openDnsQuery())
    await settle(page, 600)
  },
  bandwidth: async (page) => {
    await withStore(page, (store) => store.go('home'))
    await withStore(page, (store) => store.openBandwidthTest())
    await settle(page, 600)
  },
  'add-profile': async (page) => {
    await openSubscriptions(page)
    await openByClick(page, '[data-testid="add-profile"]', '.modal')
  },
  'proxies-display': async (page, variant) => {
    await withStore(page, (store) => store.go('proxies'))
    await openDisplay(page, variant)
    if ((await isWideShell(page)) && !(await page.$('#proxy-display-filters'))) await press(page, 'toggle-filter-section')
  },
  'proxies-menu': async (page) => {
    await withStore(page, (store) => store.go('proxies'))
    await openByClick(page, '[data-testid="proxies-more-trigger"]', '.menu')
  },
  'profiles-menu': async (page) => {
    await openSubscriptions(page)
    await openByClick(page, '[data-testid="profiles-more-trigger"]', '.menu')
  },
  'profile-card-menu': async (page) => {
    await openSubscriptions(page)
    await openByClick(page, '[data-menu-trigger]', '.menu')
  },
  palette: async (page) => {
    await withStore(page, (store) => store.go('home'))
    await page.keyboard.press('ControlOrMeta+k')
    await settle(page, 400)
  },
  menu: async (page, variant) => {
    await goToolPage(page, variant, 'rules')
    await openByClick(page, '[data-testid="page-toolbar-more"]', '.menu')
  },
  'connections-menu': async (page, variant) => {
    await goToolPage(page, variant, 'connections')
    await openByClick(page, '[data-testid="page-toolbar-more"]', '.menu')
  },
  'logs-menu': async (page, variant) => {
    await goToolPage(page, variant, 'logs')
    await openByClick(page, '[data-testid="page-toolbar-more"]', '.menu')
  },
  'resources-menu': async (page, variant) => {
    await goToolPage(page, variant, 'rule-providers')
    await openByClick(page, '[data-testid="page-toolbar-more"]', '.menu')
  },
  'node-detail': async (page) => {
    await withStore(page, (store) => store.go('proxies'))
    // The keyboard opens the same actions on desktop and phones; numbered names are real nodes, not groups.
    await page.waitForSelector('[data-node$="01"] .node-select', { timeout: 5000 })
    await page.locator('[data-node$="01"] .node-select').first().press('Shift+F10')
    await page.locator('[data-testid="node-detail-share"], [data-testid="mobile-sheet-detail"]').first().click()
    await page.waitForSelector('.modal', { timeout: 5000 })
    await settle(page, 500)
  },
  snapshots: async (page) => {
    await seedOverrides(page)
    await openProfilesMenuItem(page, 'open-snapshots', 'snapshots-list')
    // The diff opens inside its row.
    await page.evaluate(() => document.querySelector('[data-testid^="snapshot-diff-"]').click())
    await settle(page, 500)
  },
  'override-library': async (page) => {
    await seedOverrides(page)
    await openSubscriptions(page)
    await press(page, 'profiles-tab-overrides')
    await page.waitForSelector('[data-testid="override-library-list"]', { timeout: 5000 })
    await settle(page, 400)
  },
  'webdav-backups': async (page) => {
    await openWebdavBackups(page)
  },
  'backup-restore': async (page) => {
    await openWebdavBackups(page)
    await page.evaluate(() => document.querySelector('[data-testid="webdav-restore"]').click())
    await page.waitForSelector('.modal', { timeout: 5000 })
    await settle(page, 600)
  },
  // These come last: the seeded nodes add a tab to the profiles page.
  'custom-nodes': openCustomNodes,
  'custom-node-import': async (page) => {
    await openCustomNodes(page)
    await openByClick(page, '[data-testid="open-custom-import"]', '.modal')
  },
  'landing-rules': async (page) => {
    await openCustomNodes(page)
    await openByClick(page, '[data-testid="custom-nodes-more"]', '.menu')
    await page.evaluate(() => document.querySelector('[data-testid="open-landing-rules"]').click())
    await page.waitForSelector('[data-testid="landing-rules-save"]', { timeout: 5000 })
    await settle(page, 500)
  },
  'conn-detail': async (page, variant) => {
    await goToolPage(page, variant, 'connections')
    // Near the left edge: the middle of a row is the chain's own popover.
    // Wide windows show the detail beside the table, narrow ones in a drawer, phones in a sheet.
    await openByClick(page, '[data-testid="connection-row"]', '[data-testid="connection-inspector"], .modal', { x: 90, y: 14 })
  },
}

/** One local and one remote override, bound to the active profile, so the library and the snapshots have content. */
async function seedOverrides(page) {
  await withStore(page, async (store) => {
    if (!store.snapshot.value.override_library.length) {
      const base = { language: 'yaml', user_agent: '', interval_hours: 0, enabled: true }
      await store.saveOverrideItem({ ...base, name: '公司内网分流', source_kind: 'local', global: true, url: '', content: '+rules:\n  - DOMAIN-SUFFIX,corp.example,DIRECT\n' })
      await store.saveOverrideItem({ ...base, name: '远程 DNS 优化', source_kind: 'remote', global: false, url: 'https://example.com/dns.yaml', content: 'dns:\n  enable: true\n' })
      const bound = store.snapshot.value.override_library.find((item) => !item.global)
      await store.setProfileOverrides(store.snapshot.value.active_id, [bound.id])
    }
    for (const toast of [...store.toasts.value]) store.dismissToast(toast.id)
  })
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

async function openProfilesMenuItem(page, item, opened) {
  await openSubscriptions(page)
  await openByClick(page, '[data-testid="profiles-more-trigger"]', '.menu')
  await page.evaluate((id) => document.querySelector(`[data-testid="${id}"]`).click(), item)
  await page.waitForSelector(`[data-testid="${opened}"]`, { timeout: 5000 })
  await settle(page, 500)
}

/** A verified WebDAV account with one cloud backup. */
async function openWebdavBackups(page) {
  await withStore(page, (store) => store.openSettings('backup'))
  await settle(page, 400)
  if (!(await page.$('[data-testid="webdav-summary"]'))) {
    await page.fill('[data-testid="webdav-url"]', 'https://dav.example.com/billow')
    await page.fill('[data-testid="webdav-username"]', 'demo')
    await page.fill('[data-testid="webdav-password"]', 'demo')
    await page.getByTestId('webdav-test').click({ timeout: 5000 })
    // The account summary appears while the first backup list is loading.
    // Wait for upload to be actionable before creating the demo backup.
    await page.getByTestId('webdav-upload').click({ timeout: 5000 })
  }
  await page.waitForSelector('[data-testid="webdav-restore"]', { timeout: 5000 })
  await settle(page, 400)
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

async function chooseProxyView(page, _variant, view) {
  await openDisplay(page)
  await press(page, 'proxy-view-switch', view)
  if (await isWideShell(page)) await page.keyboard.press('Escape')
  else await press(page, 'close-proxy-filters')
  await settle(page, 400)
}

async function runSpeedTest(page) {
  await withStore(page, (store) => store.openBandwidthTest({ start: true }))
  await page.waitForSelector(byId('bandwidth-status'), { timeout: 15000 })
}

async function runServiceCheck(page) {
  await withStore(page, (store) => store.openNetworkCheck('services'))
  await page.waitForSelector(byId('network-check-summary'), { timeout: 15000 })
}

async function runLeakCheck(page) {
  await withStore(page, (store) => store.openNetworkCheck('leak'))
  await page.waitForSelector(byId('leak-meta'), { timeout: 15000 })
}

async function runTroubleshooting(page) {
  await withStore(page, (store) => store.openTroubleshooting({ start: true }))
  await page.waitForSelector(`${byId('trouble-conclusion')}:not([data-status="running"])`, { timeout: 15000 })
  await page.waitForSelector(byId('trouble-start'), { timeout: 15000 })
}

/** Press `button` as soon as the result `at` (a service or leak item) arrives, so every run stops at the same place. */
function cancelAt(page, at, button) {
  return withStore(page, (store, value) => {
    const stop = (id) => {
      if (id !== value.at) return
      offs.forEach((off) => off())
      document.querySelector(value.button).click()
    }
    const offs = [store.onServiceProbeItem((event) => stop(event.result.id)), store.onLeakTestItem((event) => stop(event.phase))]
  }, { at, button: byId(button) })
}

/** An exit that can use the first services, so that a cancelled check has found no problem. */
async function useCleanExit(page) {
  await withStore(page, async (store) => {
    const group = store.nodeCatalog.value.find((item) => item.kind === 'manual' && item.now)
    const node = group?.nodes.find((item) => /日本|Japan|JP/.test(item.name))
    if (!node) throw new Error('The demo has no Japan node')
    await store.selectNode(group.name, node.name)
    for (const toast of [...store.toasts.value]) store.dismissToast(toast.id)
  })
}

async function cancelServiceCheck(page) {
  await cancelAt(page, 'gemini', 'network-check-cancel')
  await runServiceCheck(page)
}

async function cancelLeakCheck(page) {
  await cancelAt(page, 'dns', 'network-check-cancel')
  await runLeakCheck(page)
}

async function leaveCancelled(page) {
  await useCleanExit(page)
  await cancelServiceCheck(page)
  await withStore(page, (store) => store.closeNetworkCheck())
  await settle(page, 300)
  await cancelLeakCheck(page)
  await withStore(page, (store) => store.closeNetworkCheck())
  await settle(page, 300)
}

async function openMatrix(page) {
  await withStore(page, async (store) => {
    await store.saveSettings({ node_probe: true })
    const group = store.nodeCatalog.value.find((item) => item.kind === 'manual')
    const nodes = group.nodes.map((node) => node.name).filter((name) => /\d/.test(name)).slice(0, 5)
    store.openNetworkCheck('services', { nodes, label: group.name })
    for (const toast of [...store.toasts.value]) store.dismissToast(toast.id)
  })
  await page.waitForSelector(byId('network-check-summary'), { timeout: 15000 })
}

/** One result per tool on the current exit, then another exit so that they are outdated. */
async function leaveResults(page) {
  await runSpeedTest(page)
  await withStore(page, (store) => store.closeBandwidthTest())
  await runServiceCheck(page)
  await runLeakCheck(page)
  await withStore(page, async (store) => {
    store.closeNetworkCheck()
    const group = store.nodeCatalog.value.find((item) => item.kind === 'manual' && item.now)
    const other = group?.nodes.find((node) => node.name !== group.now && node.node_type !== 'direct')
    if (other) await store.selectNode(group.name, other.name)
    for (const toast of [...store.toasts.value]) store.dismissToast(toast.id)
  })
  await settle(page, 600)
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
    const max = await page.evaluate(() => {
      const body = document.querySelector('.main')
      return body.scrollHeight - body.clientHeight
    })
    for (const [index, share] of [0.25, 0.5, 0.8, 1].entries()) {
      await page.evaluate((top) => { document.querySelector('.main').scrollTop = top }, Math.round(max * share))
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

/** The cards of the long group on screen: what their names show, and the room the names have. */
function readNodeCards(page) {
  return page.evaluate(() => {
    const grid = document.querySelector('[data-group-card="节点选择"] .nodes')
    const shown = (piece, title) => {
      const box = piece.getBoundingClientRect()
      const walker = document.createTreeWalker(piece, NodeFilter.SHOW_TEXT)
      let text = ''
      while (walker.nextNode()) {
        const node = walker.currentNode
        for (let index = 0; index < node.length; index += 1) {
          const range = document.createRange()
          range.setStart(node, index)
          range.setEnd(node, index + 1)
          const rect = range.getBoundingClientRect()
          if (rect.right <= Math.min(box.right, title.right) + 0.5 && rect.bottom <= Math.min(box.bottom, title.bottom) + 2) text += node.data[index]
        }
      }
      return text
    }
    return {
      columns: getComputedStyle(grid).gridTemplateColumns.split(' ').length,
      cards: [...grid.querySelectorAll('.node')].filter((card) => card.dataset.node.includes('实验性')).map((card) => {
        const pieces = [...card.querySelectorAll('.node-name-head, .node-name-tail')]
        const label = card.querySelector('.node-name')
        const title = label.getBoundingClientRect()
        const bounds = card.getBoundingClientRect()
        const stacked = grid.classList.contains('stacked')
        const dense = grid.classList.contains('dense')
        // Stacked names sit between the flag on the left and the card's own padding on the right.
        const own = getComputedStyle(stacked ? label : card)
        const inset = parseFloat(stacked ? own.left : own.paddingLeft) + parseFloat(stacked ? own.right : own.paddingRight)
        const delay = card.querySelector('.delay:not(.untested)')
        const delayRange = document.createRange()
        if (delay) delayRange.selectNodeContents(delay)
        const controls = card.querySelectorAll('.node-meta, .delay, .node-fav, .node-more, .node-insecure, .node-open-auto')
        const overlap = [...controls].some((control) => {
          const box = control.getBoundingClientRect()
          return Math.min(title.right, box.right) - Math.max(title.left, box.left) > 0.5
            && Math.min(title.bottom, box.bottom) - Math.max(title.top, box.top) > 0.5
        })
        return {
          name: card.dataset.node,
          text: pieces.map((piece) => shown(piece, title)).join(''),
          provider: card.querySelector('.node-provider')?.textContent,
          dense,
          overlap,
          outside: title.left < bounds.left || title.right > bounds.right || title.top < bounds.top || title.bottom > bounds.bottom,
          lines: Math.round(title.height / parseFloat(getComputedStyle(label).lineHeight)),
          measured: Boolean(delay),
          wrappedDelay: Boolean(delay && delayRange.getClientRects().length > 1),
          stacked,
          lost: Math.round(card.clientWidth - inset - title.width),
        }
      }),
    }
  })
}

/** Read both ends of the long fixture, including the pair that only differs past line two. */
async function checkNodeNames(page, at, stacked, measured = false) {
  const { cards } = await readNodeCards(page)
  await page.evaluate(() => {
    const grid = document.querySelector('[data-group-card="节点选择"] .nodes')
    const style = getComputedStyle(grid)
    const cols = style.gridTemplateColumns.split(' ').length
    const stride = parseFloat(style.getPropertyValue('--node-height')) + parseFloat(style.rowGap)
    const main = grid.closest('.main')
    main.scrollTop += grid.getBoundingClientRect().top - main.getBoundingClientRect().top + Math.floor(88 / cols) * stride
  })
  await settle(page, 150)
  cards.push(...(await readNodeCards(page)).cards)
  await scrollTop(page)
  await settle(page, 150)
  const found = []
  if (new Set(cards.map((card) => card.name)).size < 10) found.push(`long names: ${at}: only ${cards.length} cards`)
  if (cards.filter((card) => card.name.includes('Dedicated Line')).length < 2) found.push(`long names: ${at}: missing the longest pair`)
  if (measured && !cards.some((card) => card.measured)) found.push(`long names: ${at}: missing latency results`)
  const seen = new Map()
  const sources = new Map(await withStore(page, (store) =>
    store.snapshot.value.node_catalog.find((group) => group.name === '节点选择').nodes
      .filter((node) => node.provider_name).map((node) => [node.name, node.provider_name])))
  if (!sources.size) found.push(`long names: ${at}: no provider data to check`)
  for (const card of cards) {
    if (seen.has(card.text) && seen.get(card.text) !== card.name) found.push(`long names: ${at}: "${seen.get(card.text)}" and "${card.name}" both read "${card.text}"`)
    seen.set(card.text, card.name)
    if (card.stacked !== stacked || card.overlap || card.outside || card.wrappedDelay || !card.text || card.lines !== 1) found.push(`long names: ${at}: invalid layout ${JSON.stringify(card)}`)
    if (stacked && card.lost > 1) found.push(`long names: ${at}: hidden buttons take ${card.lost}px from "${card.name}"`)
    if (stacked && card.text.match(/\d+/)?.[0] !== card.name.match(/\d+/)[0]) found.push(`long names: ${at}: missing number of "${card.name}"`)
    if (card.provider !== (card.dense && card.measured ? undefined : sources.get(card.name))) found.push(`long names: ${at}: incorrect provider on "${card.name}"`)
  }
  return found.slice(0, 5)
}

/** Hovering or tabbing into a card shows its buttons and leaves the name where it was. */
async function checkNodeHover(page, at) {
  const found = []
  const names = (await readNodeCards(page)).cards.slice(0, 40).filter((_, index) => index % 13 === 0).map((card) => card.name)
  const state = (name) => page.evaluate((value) => {
    const card = document.querySelector(`[data-group-card="节点选择"] [data-node="${value}"]`)
    const boxes = [...card.querySelectorAll('.node-name-head, .node-name-tail, .node-meta')].map((piece) => {
      const box = piece.getBoundingClientRect()
      const parent = card.getBoundingClientRect()
      return [box.left - parent.left, box.top - parent.top, box.width, box.height].map((side) => Math.round(side * 10) / 10)
    })
    // A touch screen has 收藏 behind the ··· button.
    const shown = document.querySelector('.page.proxies.touch-device') ? '.delay, .node-more' : '.node-fav, .delay'
    const buttons = [...card.querySelectorAll(shown)].map((button) => {
      const box = button.getBoundingClientRect()
      const hit = document.elementFromPoint(box.left + box.width / 2, box.top + box.height / 2)
      return { opacity: Number(getComputedStyle(button).opacity), left: box.left, right: box.right, hit: button.contains(hit) }
    })
    return { boxes: JSON.stringify(boxes), buttons }
  }, name)
  const touch = await page.evaluate(() => Boolean(document.querySelector('.page.proxies.touch-device')))
  const usable = ({ buttons }) => buttons.length === 2 && buttons.every((button) => (touch ? button.opacity > 0.5 : button.opacity === 1) && button.hit) && buttons[0].right <= buttons[1].left + 0.5
  for (const name of names) {
    const card = page.locator(`[data-group-card="节点选择"] [data-node="${name}"]`)
    await card.scrollIntoViewIfNeeded()
    await page.mouse.move(2, 2)
    await settle(page, 200)
    const idle = await state(name)
    if (touch) {
      if (!usable(idle)) found.push(`long names: ${at}: touch device buttons of "${name}" not reachable without hover ${JSON.stringify(idle.buttons)}`)
      continue
    }
    if (idle.buttons.some((button) => button.opacity > 0)) found.push(`long names: ${at}: buttons of "${name}" show without hover`)
    await card.hover({ position: { x: 60, y: 20 } })
    await settle(page, 250)
    const hovered = await state(name)
    if (hovered.boxes !== idle.boxes) found.push(`long names: ${at}: hover moves "${name}" ${idle.boxes} > ${hovered.boxes}`)
    if (!usable(hovered)) found.push(`long names: ${at}: hover does not offer the buttons of "${name}" ${JSON.stringify(hovered.buttons)}`)
    await page.mouse.move(2, 2)
    await card.locator('.node-select').focus()
    await page.keyboard.press('Tab')
    await settle(page, 250)
    const focused = await page.evaluate(() => document.activeElement?.className ?? '')
    const tabbed = await state(name)
    if (!focused.includes('node-fav') || !usable(tabbed) || tabbed.boxes !== idle.boxes) found.push(`long names: ${at}: Tab does not reach the buttons of "${name}" in place`)
    await page.evaluate(() => document.activeElement?.blur())
  }
  return found
}

/** Columns per window width and density (sidebar open), then names, hover and locating the current node. */
async function checkLongNames(page, variant) {
  const found = []
  const tested = async () => {
    await withStore(page, async (store) => {
      await store.testGroup('节点选择')
      for (const toast of [...store.toasts.value]) store.dismissToast(toast.id)
    })
    await settle(page, 300)
    found.push(...await checkNodeNames(page, 'after latency test', true, true))
  }
  if (!(await isWideShell(page))) {
    found.push(...await checkNodeNames(page, 'phone list', true))
    await chooseProxyView(page, variant, 'dense')
    const { columns } = await readNodeCards(page)
    if (columns !== 2) found.push(`long names: phone grid has ${columns} columns instead of 2`)
    found.push(...await checkNodeNames(page, 'phone grid', true))
    const name = (await readNodeCards(page)).cards[0].name
    const favorite = () => withStore(page, (store, node) => store.toggleFavoriteNode('节点选择', node), name)
    await favorite()
    await tested()
    const tile = page.locator(`[data-group-card="节点选择"] [data-node="${name}"]`)
    await tile.scrollIntoViewIfNeeded()
    const reachable = await tile.evaluate((card) =>
      ['.node-name', '.delay', '.node-more'].every((selector) => {
        const item = card.querySelector(selector)
        if (!item) return false
        const box = item.getBoundingClientRect()
        const target = document.elementFromPoint(box.left + box.width / 2, box.top + box.height / 2)
        return box.width > 0 && item.contains(target)
      }))
    if (!reachable) found.push('long names: cannot reach a tested favourite and its actions in the phone grid')
    await favorite()
    await chooseProxyView(page, variant, 'card')
    found.push(...await checkNodeNames(page, 'phone list after latency test', true, true))
    return found
  }
  const original = page.viewportSize()
  const density = await page.evaluate(() => document.documentElement.dataset.density ?? '')
  for (const [width, height, want] of [[860, 680, [1, 3]], [1040, 720, [2, 3]], [1280, 800, [4, 4]], [1920, 1080, [5, 12]]]) {
    await page.setViewportSize({ width, height })
    await settle(page, 300)
    for (const tier of ['compact', 'standard', 'comfortable']) {
      await page.evaluate((value) => { document.documentElement.dataset.density = value }, tier)
      await settle(page, 200)
      const { columns } = await readNodeCards(page)
      const at = `${width}px ${tier}`
      if (columns < want[0] || columns > want[1]) found.push(`long names: ${at}: ${columns} columns, expected ${want[0] === want[1] ? want[0] : want.join(' to ')}`)
      found.push(...await checkNodeNames(page, at, true))
    }
    found.push(...await checkNodeHover(page, `${width}px`))
    // A windowed grid has to scroll by the new number of columns.
    await withStore(page, (store) => store.selectNode('节点选择', '英国 02'))
    await scrollTop(page)
    await press(page, 'locate-active-node')
    await settle(page, 700)
    const located = await page.evaluate(() => {
      const box = document.querySelector('[data-group-card="节点选择"] [data-node="英国 02"]')?.getBoundingClientRect()
      return Boolean(box && box.top > 0 && box.bottom < window.innerHeight)
    })
    if (!located) found.push(`long names: ${width}px: locating the current node does not show it`)
    await scrollTop(page)
    await settle(page, 200)
  }
  await page.setViewportSize(original)
  await page.evaluate((value) => {
    if (value) document.documentElement.dataset.density = value
    else delete document.documentElement.dataset.density
  }, density)
  await chooseProxyView(page, variant, 'list')
  found.push(...await checkNodeNames(page, 'list', false), ...await checkNodeHover(page, 'list'))
  await chooseProxyView(page, variant, 'card')
  await tested()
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
  'logs-levels': async (page, variant) => {
    await goToolPage(page, variant, 'logs')
    return checkLogLevels(page)
  },
  'proxies-long-names': async (page, variant) => {
    await withStore(page, (store) => store.go('proxies'))
    await page.waitForSelector('[data-group-card="节点选择"] .node', { timeout: 5000 })
    await settle(page, 400)
    return checkLongNames(page, variant)
  },
  'proxies-fold': async (page) => {
    await withStore(page, (store) => store.go('proxies'))
    await page.waitForSelector('.page.proxies .node', { timeout: 5000 })
    await settle(page, 400)
    return checkProxiesFold(page)
  },
  'tools-recent': async (page, variant) => {
    await leaveResults(page)
    await openTools(page, variant)
  },
  'traffic-month': (page) => openTraffic(page, 'month', 'app'),
  'traffic-detail': async (page) => {
    await openTraffic(page, 'month', 'app')
    await page.evaluate(() => document.querySelector('.traffic-stats tr[data-key].openable button').click())
    await page.waitForSelector(byId('traffic-detail'), { timeout: 5000 })
    await settle(page, 500)
  },
  'traffic-return': async (page) => {
    await openTraffic(page, 'month', 'app')
    return checkTrafficReturn(page)
  },
  'bandwidth-running': async (page) => {
    await withStore(page, (store) => store.openBandwidthTest({ start: true }))
    await settle(page, 2800)
  },
  'bandwidth-done': runSpeedTest,
  'bandwidth-upload-fail': runSpeedTest,
  'bandwidth-history': async (page) => {
    for (let run = 0; run < 2; run += 1) {
      await runSpeedTest(page)
      await withStore(page, (store) => store.closeBandwidthTest())
      await settle(page, 300)
    }
    await withStore(page, (store) => store.openBandwidthTest())
    await press(page, 'bandwidth-open-history')
  },
  'service-check': runServiceCheck,
  'node-matrix': openMatrix,
  'service-check-cancel': async (page) => {
    await useCleanExit(page)
    await cancelServiceCheck(page)
  },
  'service-check-cancel-issues': cancelServiceCheck,
  'node-matrix-cancel': async (page) => {
    await cancelAt(page, 'netflix', 'network-check-cancel')
    await openMatrix(page)
    // Five nodes on three slots: the last ones never started and must not read as failed.
    const queued = await page.evaluate(() => [...document.querySelectorAll('[data-testid="network-check-node"]')]
      .filter((row) => [...row.querySelectorAll('[data-service]')].every((cell) => cell.dataset.status === 'cancelled')).length)
    const failed = await page.$(byId('network-check-retest-failed'))
    return [
      ...(queued === 2 ? [] : [`node matrix cancel: ${queued} queued nodes read as cancelled instead of 2`]),
      ...(failed ? ['node matrix cancel: cancelled services count as failed'] : []),
    ]
  },
  'leak-cancel': cancelLeakCheck,
  'troubleshoot-cancel': async (page) => {
    await cancelAt(page, 'gemini', 'trouble-cancel')
    await runTroubleshooting(page)
  },
  'tools-cancel': async (page, variant) => {
    await leaveCancelled(page)
    await openTools(page, variant)
  },
  troubleshoot: runTroubleshooting,
  'troubleshoot-fail': runTroubleshooting,
  'service-check-fail': runServiceCheck,
  'leak-fail': runLeakCheck,
  'exit-ip-fail': async (page) => {
    await withStore(page, (store) => store.openExitIpSheet())
    await page.waitForSelector(byId('exit-ip-sheet-error'), { timeout: 5000 })
  },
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
  const variants = (args.only ?? Object.keys(VARIANTS)).filter((name) => {
    if (!VARIANTS[name]) console.warn(`Unknown variant ${name}; skipped`)
    return Boolean(VARIANTS[name])
  })
  const wanted = args.screens?.includes('all') ? [...SCREENS, ...EXTRA_SCREENS, ...Object.keys(TOOL_STATES)]
    : (args.screens ?? SCREENS).flatMap((name) => (name === 'tool-states' ? Object.keys(TOOL_STATES) : [name]))
  const screens = wanted.filter((name) => {
    if (!SCREEN_ACTIONS[name]) console.warn(`Unknown screen ${name}; skipped`)
    return Boolean(SCREEN_ACTIONS[name])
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
