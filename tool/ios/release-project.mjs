// Turns the development XcodeGen project into the project of one release
// edition: its own packet tunnel, the widget, ids, version and App Group.
//
//   ruby tool/ios/configure-release-project.rb mihomo|rust
//
// The Ruby wrapper reads project.yml and calls this file, so the rules can be
// tested without macOS (.github/scripts/ios-release.test.mjs).
import { readFileSync, writeFileSync } from 'node:fs'
import { pathToFileURL } from 'node:url'

export const TUNNELS = { mihomo: 'BillowMihomo', rust: 'BillowRust' }
export const WIDGET = 'BillowWidget'
const GROUPS = 'com.apple.security.application-groups'

export function configureReleaseProject(source, { edition, hostId, productName, version, kernelVersion }) {
  const tunnelName = TUNNELS[edition]
  if (!tunnelName) throw new Error('Expected a Mihomo or Rust edition')
  const project = structuredClone(source)
  const { targets } = project
  const host = targets.billow_iOS
  const tunnel = targets[tunnelName]
  const widget = targets[WIDGET]
  const tunnelId = `${hostId}.${edition}`
  const groupId = host.entitlements.properties[GROUPS][0]

  for (const name of Object.values(TUNNELS)) if (name !== tunnelName) delete targets[name]
  host.dependencies = host.dependencies.filter((item) => !item.target || item.target in targets)

  host.info.properties.CFBundleDisplayName = productName
  host.settings.base.PRODUCT_NAME = productName
  host.settings.base.BILLOW_EDITION = edition
  tunnel.info.properties.BillowKernelVersion = kernelVersion

  const ids = [[host, hostId], [tunnel, tunnelId]]
  if (widget) {
    ids.push([widget, `${hostId}.widget`])
    Object.assign(widget.info.properties, {
      CFBundleDisplayName: productName,
      BillowEdition: edition,
      BillowTunnelBundleId: tunnelId,
    })
  }
  for (const [target, id] of ids) {
    Object.assign(target.settings.base, {
      PRODUCT_BUNDLE_IDENTIFIER: id,
      MARKETING_VERSION: version,
      CURRENT_PROJECT_VERSION: version,
      CODE_SIGNING_ALLOWED: 'NO',
    })
    target.info.properties.BillowAppGroup = groupId
    target.entitlements.properties[GROUPS] = [groupId]
  }
  return project
}

/** Ids, names and versions of an edition, from the files a release bumps. */
export function editionValues(edition, kernelVersion) {
  const read = (path) => JSON.parse(readFileSync(path, 'utf8'))
  const base = read('src-tauri/tauri.conf.json')
  const overlay = edition === 'rust' ? read('src-tauri/tauri.rust.conf.json') : base
  const { version } = edition === 'rust' ? read('src-tauri/tauri.rust.mobile.conf.json') : base
  return { edition, hostId: overlay.identifier, productName: overlay.productName, version, kernelVersion }
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const [edition, kernelVersion, output] = process.argv.slice(2)
  if (!TUNNELS[edition] || !kernelVersion || !output) {
    throw new Error('Usage: release-project.mjs <mihomo|rust> <kernel version> <output> < project.json')
  }
  const project = configureReleaseProject(JSON.parse(readFileSync(0, 'utf8')), editionValues(edition, kernelVersion))
  writeFileSync(output, JSON.stringify(project, null, 2))
}
