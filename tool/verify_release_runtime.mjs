import { readdir } from 'node:fs/promises'
import { execFileSync } from 'node:child_process'
import { resolve } from 'node:path'
import { pathToFileURL } from 'node:url'
import { edition } from './release_edition.mjs'

async function walkRelative(dir, prefix = '') {
  const entries = await readdir(dir, { withFileTypes: true })
  const out = []
  for (const entry of entries) {
    const rel = prefix ? `${prefix}/${entry.name}` : entry.name
    if (entry.isDirectory()) {
      out.push(...await walkRelative(new URL(`${entry.name}/`, dir), rel))
    } else {
      out.push(rel)
    }
  }
  return out
}

export function verifyReleaseRuntime({ edition: targetEdition, paths, isApk = false }) {
  const forbidden = paths.filter(path => /(?:^|[/\\])windivert/i.test(path) || /\.sys$/i.test(path))
  if (forbidden.length > 0) {
    throw new Error(`Forbidden kernel driver artifact(s) found for ${targetEdition}: ${forbidden.join(', ')}`)
  }
  const mihomo = paths.some(path => isApk ? /^lib\/[^/]+\/libmihomo\.so$/.test(path) : path === 'kernel.br')
  const rust = paths.some(path => isApk ? /^lib\/[^/]+\/libbillow_kernel\.so$/.test(path) : /^billow-kernel(?:\.exe)?$/.test(path))
  if (targetEdition === 'development' || mihomo !== (targetEdition === 'mihomo') || rust !== (targetEdition === 'rust')) {
    throw new Error(`Unexpected kernel contents for ${targetEdition} (Mihomo: ${mihomo}, Rust: ${rust})`)
  }
  if (!isApk) {
    const cliBinaries = paths.filter(path => /^billow(?:\.com)?$/.test(path))
    const hasCliMeta = paths.includes('billow-cli.json')
    if (cliBinaries.length !== 1 || !hasCliMeta) {
      throw new Error(
        `Unexpected billow-cli bundle contents for ${targetEdition} (binaries: ${cliBinaries.join(', ') || 'none'}, metadata: ${hasCliMeta})`,
      )
    }
  }
}

const isMain = process.argv[1] && import.meta.url === pathToFileURL(resolve(process.argv[1])).href
if (isMain) {
  const apk = process.argv[2]
  const paths = apk
    ? execFileSync('unzip', ['-Z1', apk], { encoding: 'utf8' }).split(/\r?\n/).filter(Boolean)
    : await walkRelative(new URL('../src-tauri/resources/runtime/', import.meta.url))
  verifyReleaseRuntime({ edition, paths, isApk: Boolean(apk) })
}
