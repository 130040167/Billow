// node docs/images/ui-soft-native-2026-12-29/shoot.mjs
import { chromium } from 'playwright-core'
import { dirname, join } from 'node:path'
import { fileURLToPath, pathToFileURL } from 'node:url'

const dir = dirname(fileURLToPath(import.meta.url))
const page = pathToFileURL(join(dir, 'preview.html')).href
const browser = await chromium.launch({ channel: 'chrome' })
for (const [name, theme, width, height] of [
  ['home', 'light', 1280, 800],
  ['home', 'dark', 1280, 800],
  ['proxies', 'light', 1280, 800],
  ['activity', 'light', 1280, 800],
  ['phone', 'light', 390, 844],
]) {
  const tab = await browser.newPage({ viewport: { width, height }, deviceScaleFactor: 2 })
  await tab.goto(`${page}?page=${name}&theme=${theme}`)
  await tab.screenshot({ path: join(dir, `${name}-${theme}.png`) })
  await tab.close()
}
await browser.close()
