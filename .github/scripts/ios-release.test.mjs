import { test } from 'node:test'
import assert from 'node:assert/strict'
import { execFileSync, spawnSync } from 'node:child_process'
import { mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { fileURLToPath } from 'node:url'
import { configureReleaseProject, editionValues, TUNNELS, WIDGET } from '../../tool/ios/release-project.mjs'
import { INSTALLER_NOTES } from './release-notes.mjs'

const root = fileURLToPath(new URL('../../', import.meta.url))
const apple = 'src-tauri/gen/apple'
const read = (path) => readFileSync(join(root, path), 'utf8').replaceAll('\r\n', '\n')
const GROUPS = 'com.apple.security.application-groups'
const NETWORK = 'com.apple.developer.networking.networkextension'

/** The YAML subset project.yml uses: maps, lists, flow lists, block text and scalars. */
function parseYaml(text) {
  const lines = text.split('\n')
  let at = 0
  const indentOf = (line) => line.length - line.trimStart().length
  const skip = () => { while (at < lines.length && /^\s*(#.*)?$/.test(lines[at])) at += 1 }
  const scalar = (raw) => {
    const value = raw.replace(/\s+#.*$/, '').trim()
    if (/^".*"$/.test(value)) return JSON.parse(value)
    if (value === '{}') return {}
    if (/^\[.*\]$/.test(value)) return value.slice(1, -1).split(',').map(scalar)
    if (/^(true|false|YES|NO)$/.test(value)) return value === 'true' || value === 'YES'
    return /^-?\d+(\.\d+)?$/.test(value) ? Number(value) : value
  }
  const entry = (line) => /^("[^"]*"|[^\s:][^:]*(?:\[[^\]]*\])?):(?:\s+(.*))?$/.exec(line)
  function block(indent) {
    skip()
    const list = lines[at].trimStart().startsWith('- ')
    const result = list ? [] : {}
    for (skip(); at < lines.length && indentOf(lines[at]) === indent; skip()) {
      const line = lines[at].slice(indent)
      if (list) {
        if (!line.startsWith('- ')) break
        const item = line.slice(2)
        if (entry(item)) {
          // The first key of a map in a list stands behind the dash.
          lines[at] = ' '.repeat(indent + 2) + item
          result.push(block(indent + 2))
        } else {
          result.push(scalar(item))
          at += 1
        }
        continue
      }
      const found = entry(line)
      assert.ok(found, `Unsupported YAML in project.yml: ${line}`)
      const [, key, value] = found
      at += 1
      if (value === '|') {
        const body = []
        while (at < lines.length && (!lines[at].trim() || indentOf(lines[at]) > indent)) body.push(lines[at++].trim())
        result[key] = body.join('\n')
      } else if (value === undefined || value.startsWith('#')) {
        skip()
        const next = indentOf(lines[at])
        result[key] = block(next)
      } else {
        result[key] = scalar(value)
      }
    }
    return result
  }
  return block(0)
}

/** Keys with their string, bool or string-list values from the top level of a plist. */
function plist(path) {
  const values = {}
  const body = read(path).replace(/^[\s\S]*?<dict>/, '')
  for (const [, key, value] of body.matchAll(/^\t<key>([^<]+)<\/key>\n\t([\s\S]*?)(?=\n\t<key>|\n<\/dict>)/gm)) {
    values[key] = value.startsWith('<array>')
      ? [...value.matchAll(/<string>([^<]*)<\/string>/g)].map((match) => match[1])
      : /^<string>/.test(value) ? value.replace(/<\/?string>/g, '') : value
  }
  return values
}

/** `"key" = "value";` pairs of a strings file. */
function strings(path) {
  const pairs = [...read(path).matchAll(/^"((?:[^"\\]|\\.)*)" = "((?:[^"\\]|\\.)*)";$/gm)]
  assert.equal(new Set(pairs.map(([, key]) => key)).size, pairs.length, `${path} repeats a key`)
  return new Map(pairs.map(([, key, value]) => [key, value]))
}

const source = parseYaml(read(`${apple}/project.yml`))
const release = (edition) => configureReleaseProject(source, editionValues(edition, '9.9.9'))

test('the widget extension needs nothing but the App Group and runs wherever the app does', () => {
  const widget = source.targets[WIDGET]
  assert.equal(widget.type, 'app-extension')
  assert.deepEqual(widget.entitlements.properties, { [GROUPS]: ['group.app.billow.client'] })
  assert.deepEqual(plist(`${apple}/${widget.entitlements.path}`), widget.entitlements.properties)
  assert.equal(widget.info.properties.NSExtension.NSExtensionPointIdentifier, 'com.apple.widgetkit-extension')
  assert.match(read(`${apple}/${widget.info.path}`), /com\.apple\.widgetkit-extension/)

  assert.equal(source.options.deploymentTarget.iOS, '15.0')
  assert.ok(Number(widget.settings.base.IPHONEOS_DEPLOYMENT_TARGET) <= Number(source.options.deploymentTarget.iOS))
  assert.ok(source.targets.billow_iOS.dependencies.some((item) => item.target === WIDGET && item.embed))

  // Neither the Rust library nor host or tunnel code, and no id derived from its own.
  assert.ok(widget.dependencies.every((item) => item.sdk))
  assert.deepEqual(widget.sources.map((item) => item.path),
    ['widget-extension', 'network-extension/Shared/BillowSurfaces.swift', 'localization/widget'])
  const code = readdirSync(join(root, apple, 'widget-extension'))
    .filter((name) => name.endsWith('.swift')).map((name) => read(`${apple}/widget-extension/${name}`)).join('\n')
  assert.doesNotMatch(code, /_silgen_name|bundleIdentifier\s*\?\?|Bundle\.main\.bundleIdentifier|BillowVPNManager/)
  assert.doesNotMatch(code, /NETunnelProviderManager\(\)/, 'the widget must not create a VPN configuration')
  for (const version of ['16.0', '17.0', '18.0']) assert.ok(code.includes(`iOS ${version}, *`))
})

test('each edition ships its own tunnel and widget with matching ids, version and App Group', () => {
  const versions = { mihomo: 'src-tauri/tauri.conf.json', rust: 'src-tauri/tauri.rust.mobile.conf.json' }
  const hosts = { mihomo: 'app.billow.client', rust: 'app.billow.client.rust' }
  for (const [edition, tunnel] of Object.entries(TUNNELS)) {
    const { targets } = release(edition)
    const { version } = JSON.parse(read(versions[edition]))
    assert.deepEqual(Object.keys(targets).sort(), ['billow_iOS', tunnel, WIDGET].sort())
    assert.deepEqual(targets.billow_iOS.dependencies.filter((item) => item.target).map((item) => item.target).sort(),
      [tunnel, WIDGET].sort())
    const ids = { billow_iOS: hosts[edition], [tunnel]: `${hosts[edition]}.${edition}`, [WIDGET]: `${hosts[edition]}.widget` }
    for (const [name, id] of Object.entries(ids)) {
      const { settings: { base }, info, entitlements } = targets[name]
      assert.equal(base.PRODUCT_BUNDLE_IDENTIFIER, id)
      assert.equal(base.MARKETING_VERSION, version)
      assert.equal(base.CURRENT_PROJECT_VERSION, version)
      assert.equal(base.CODE_SIGNING_ALLOWED, 'NO')
      assert.equal(info.properties.BillowAppGroup, 'group.app.billow.client')
      assert.deepEqual(entitlements.properties[GROUPS], ['group.app.billow.client'])
      assert.deepEqual(entitlements.properties[NETWORK], name === WIDGET ? undefined : ['packet-tunnel-provider'])
    }
    assert.equal(targets[WIDGET].info.properties.BillowEdition, edition)
    assert.equal(targets[WIDGET].info.properties.BillowTunnelBundleId, ids[tunnel])
    assert.equal(targets[tunnel].info.properties.BillowKernelVersion, '9.9.9')
    assert.equal(targets.billow_iOS.settings.base.BILLOW_EDITION, edition)
  }
  assert.ok(source.targets.BillowMihomo && source.targets.BillowRust, 'the source project is not changed')
})

test('a source tree without the widget is configured like before', () => {
  const old = structuredClone(source)
  delete old.targets[WIDGET]
  old.targets.billow_iOS.dependencies = old.targets.billow_iOS.dependencies.filter((item) => item.target !== WIDGET)
  const { targets } = configureReleaseProject(old, editionValues('rust', '1.0.0'))
  assert.deepEqual(Object.keys(targets).sort(), ['BillowRust', 'billow_iOS'])
})

// On Windows a plain `bash` can be WSL, which does not see these paths.
const hasBash = process.platform !== 'win32' || Boolean(process.env.MSYSTEM)
test('the packer accepts exactly the extensions the source tree declares', { skip: !hasBash }, () => {
  const dir = mkdtempSync(join(tmpdir(), 'billow-ios-'))
  const unix = (path) => path.replaceAll('\\', '/')
  try {
    const check = (edition, project, names) => {
      const plugins = mkdtempSync(join(dir, 'plugins-'))
      for (const name of names) mkdirSync(join(plugins, `${name}.appex`))
      const file = join(dir, 'project.json')
      writeFileSync(file, JSON.stringify(project))
      return spawnSync('bash', ['tool/ios/release-ipa.sh', '--check-extensions', unix(file), unix(plugins)],
        { cwd: root, env: { ...process.env, BILLOW_EDITION: edition }, encoding: 'utf8' }).status === 0
    }
    const old = { targets: { billow_iOS: {}, BillowRust: {} } }
    assert.ok(check('rust', release('rust'), ['BillowRust', WIDGET]))
    assert.ok(check('mihomo', release('mihomo'), ['BillowMihomo', WIDGET]))
    assert.ok(!check('rust', release('rust'), ['BillowRust']), 'a missing widget is reported')
    assert.ok(!check('rust', release('rust'), ['BillowMihomo', WIDGET]))
    assert.ok(!check('rust', release('rust'), ['BillowRust', 'BillowMihomo', WIDGET]))
    assert.ok(check('rust', old, ['BillowRust']))
    assert.ok(!check('rust', old, ['BillowRust', WIDGET]))
    assert.ok(!check('rust', old, []))
  } finally {
    rmSync(dir, { recursive: true, force: true })
  }
})

test('the packer signs the widget with its own entitlements before the app', () => {
  const script = read('tool/ios/release-ipa.sh')
  const signing = [...script.matchAll(/codesign --force --sign - --entitlements "([^"]+)"/g)].map((match) => match[1])
  assert.equal(signing.length, 3)
  assert.match(signing[1], /widget-extension\/BillowWidget\.entitlements$/)
  assert.match(signing[2], /billow_iOS\.entitlements$/)
})

test('saved shortcuts keep their action, parameter, enum and entity names', () => {
  const code = read(`${apple}/network-extension/Host/BillowVPNIntents.swift`)
  const actions = Object.fromEntries([...code.matchAll(/struct (\w+): AppIntent \{([\s\S]*?)\n\}/g)]
    .map(([, name, body]) => [name, [...body.matchAll(/@Parameter\([^)]*\)\s+var (\w+): (\w+)/g)].map((item) => `${item[1]}: ${item[2]}`)]))
  assert.deepEqual(actions, {
    ToggleBillowVPNIntent: [],
    ConnectBillowVPNIntent: [],
    DisconnectBillowVPNIntent: [],
    BillowVPNStatusIntent: [],
    SetBillowModeIntent: ['mode: BillowModeAppEnum'],
    SwitchBillowProfileIntent: ['profile: BillowProfileEntity'],
    SelectBillowNodeIntent: ['group: BillowProxyGroupEntity', 'node: BillowProxyNodeEntity'],
  })
  assert.match(code, /enum BillowModeAppEnum: String, AppEnum \{\s+case rule\s+case global\s+case direct\n/)
  assert.deepEqual([...code.matchAll(/struct (\w+): AppEntity/g)].map((match) => match[1]),
    ['BillowProfileEntity', 'BillowProxyGroupEntity', 'BillowProxyNodeEntity'])
  // Entity ids: the profile id, the group name, and group + U+001F + node.
  assert.match(code, /BillowProfileEntity\(id: \$0\.id, name: \$0\.name\)/)
  assert.match(code, /BillowProxyGroupEntity\(id: \$0\.name, name: \$0\.name\)/)
  assert.match(code, /BillowProxyNodeEntity\(id: \$0\.id, group: \$0\.group, name: \$0\.name\)/)
  const store = read(`${apple}/network-extension/Shared/AppGroupStore.swift`)
  assert.match(store, /nodeIdSeparator = "\\u\{1f\}"/)
  assert.match(store, /"\\\(group\)\\\(nodeIdSeparator\)\\\(node\)"/)
})

test('App Intents, widgets and permission texts exist in English and Simplified Chinese', () => {
  const table = (folder, name, language) => strings(`${apple}/localization/${folder}/${language}.lproj/${name}.strings`)
  for (const [folder, name] of [['app', 'Localizable'], ['app', 'AppShortcuts'], ['app', 'InfoPlist'], ['widget', 'Localizable']]) {
    const [en, zh] = [table(folder, name, 'en'), table(folder, name, 'zh-Hans')]
    assert.ok(en.size > 0)
    assert.deepEqual([...zh.keys()], [...en.keys()], `${folder}/${name}`)
    for (const [key, value] of zh) {
      assert.match(value, /\p{Script=Han}/u, `${key} is not translated`)
      const slots = (text) => (text.match(/%(?:\d\$)?@|\$\{\w+\}/g) ?? []).map((slot) => slot.replace(/\d\$/, '')).sort()
      assert.deepEqual(slots(value), slots(key), key)
    }
  }

  const code = read(`${apple}/network-extension/Host/BillowVPNIntents.swift`)
  const [body, phrases] = code.split('struct BillowShortcutsProvider')
  const known = table('app', 'Localizable', 'en')
  // Interpolations are %@ in dialogs and ${name} in parameter summaries.
  const keyOf = (literal, summary) => summary
    ? literal.replace(/\\\(\\\.\$(\w+)\)/g, '${$1}')
    : literal.replace(/\\\((?:[^()]|\([^()]*\))*\)/g, '%@')
  const used = [
    ...body.matchAll(/(?:LocalizedStringResource|TypeDisplayRepresentation) = "([^"]+)"/g),
    ...body.matchAll(/(?:IntentDescription|IntentDialog|String\(localized:|@Parameter\(title:|Summary)\s?\(?"((?:[^"\\]|\\.)+)"/g),
    ...body.matchAll(/\.(?:rule|global|direct): "([^"]+)"/g),
    ...body.matchAll(/case \.\w+(?:\(let \w+\))?: return "((?:[^"\\]|\\.)+)"/g),
    ...body.matchAll(/dialog: (?:\w+ \? )?"((?:[^"\\]|\\.)+)"/g),
    ...body.matchAll(/dialog: \w+ \? "[^"]+" : "([^"]+)"/g),
  ].map((match) => keyOf(match[1], match[0].startsWith('Summary')))
  assert.ok(used.length > 40, `${used.length} texts found`)
  for (const key of used) assert.ok(known.has(key), `no translation for: ${key}`)
  for (const key of known.keys()) assert.ok(used.includes(key), `unused text: ${key}`)

  const spoken = [...phrases.matchAll(/^\s+"([^"]+)",$/gm)]
    .map(([, phrase]) => phrase.replace(/\\\(\.applicationName\)/g, '${applicationName}').replace(/\\\(\\\.\$(\w+)\)/g, '${$1}'))
  assert.deepEqual([...table('app', 'AppShortcuts', 'en').keys()], spoken)
  for (const value of table('app', 'AppShortcuts', 'zh-Hans').values()) assert.ok(value.includes('${applicationName}'))

  const widget = ['WidgetStatus', 'StatusWidget', 'ToggleControl'].map((name) => read(`${apple}/widget-extension/${name}.swift`)).join('\n')
  const shown = [
    ...widget.matchAll(/return "([A-Z][^"]+)"/g),
    ...widget.matchAll(/(?:Text|fact|description|LocalizedStringResource =|@Parameter\(title:)\s?\(?"([^"]+)"/g),
    ...widget.matchAll(/\? (?:Text\()?"([A-Z][^"]+)"/g),
    ...widget.matchAll(/ : "([A-Z][^"]+)"/g),
    ...widget.matchAll(/ \? "([A-Z][^"]+)" :/g),
  ].map((match) => match[1])
  const texts = table('widget', 'Localizable', 'en')
  for (const key of shown) assert.ok(texts.has(key), `no widget translation for: ${key}`)
  for (const key of texts.keys()) assert.ok(shown.includes(key), `unused widget text: ${key}`)
})

test('a control that cannot connect explains itself in every size and never claims a connection', () => {
  const control = read(`${apple}/widget-extension/ToggleControl.swift`)
  assert.match(control, /Text\(entry\.controlText\(isOn: isOn\)\)/)
  assert.match(control, /\.controlWidgetStatus\(entry\.controlText\(isOn: isOn\)\)/)
  assert.match(control, /return isConnected \? "Connected" : "Connecting"/)
  const problems = [...control.matchAll(/case \.\w+: return "([^"]+)"/g)].map((match) => match[1])
  const cases = /enum WidgetProblem[^{]*\{([\s\S]*?)\n\n    \/\/\/ Status codes/.exec(read(`${apple}/network-extension/Shared/BillowSurfaces.swift`))[1]
  assert.equal(problems.length, cases.match(/^    case /gm).length)
  const zh = strings(`${apple}/localization/widget/zh-Hans.lproj/Localizable.strings`)
  for (const text of problems) {
    assert.match(text, /Open Billow/)
    assert.match(zh.get(text), /请打开 Billow/)
  }
})

test('a failed start leaves its reason in a file of its own until the tunnel starts again', () => {
  const shared = read(`${apple}/network-extension/Shared/BillowSurfaces.swift`)
  const record = /struct WidgetStartFailure[^{]*\{([\s\S]*?)\n\}/.exec(shared)[1]
  // The kind and the time only: system errors can name servers.
  assert.deepEqual([...record.matchAll(/^    var (\w+: \w+)$/gm)].map((match) => match[1]), ['reason: WidgetProblem', 'at: Date'])
  assert.match(record, /"widget-failure"/)

  const tunnel = read(`${apple}/widget-extension/WidgetTunnel.swift`)
  assert.doesNotMatch(tunnel, /WidgetSharedState\([^)]*\)\.write|"status\//, 'the files of the app and the tunnel are read only')
  // Saving, loading, starting and waiting are all covered, and the reason is kept before the cleanup.
  assert.match(tunnel, /do \{[\s\S]*?status == \.disconnecting[\s\S]*?try await manager\.saveToPreferences\(\)[\s\S]*?loadFromPreferences\(\)[\s\S]*?startVPNTunnel\(\)[\s\S]*?waitUntilConnected[\s\S]*?\} catch \{[\s\S]*?record\(error\)[\s\S]*?stopVPNTunnel/)
  assert.ok(Number(/startLimit: TimeInterval = (\d+)/.exec(tunnel)[1]) <= 20, 'the system ends an intent after about 30 seconds')
  const body = (name) => new RegExp(`private static func ${name}\\([^)]*\\) async throws \\{([\\s\\S]*?)\\n    \\}\\n`).exec(tunnel)[1]
  // Waiting for the last stop can use up the limit; nothing is saved or started after that.
  assert.match(body('connect'), /status == \.disconnecting, Date\(\) < deadline \{[\s\S]*?\n            \}\n(?:\s*\/\/.*\n)*\s*guard Date\(\) < deadline else \{ throw WidgetProblem\.timeout \}\n[\s\S]*?saveToPreferences\(\)[\s\S]*?startVPNTunnel\(\)/)
  // A disconnect on request leaves no reason of an earlier start behind.
  assert.match(body('disconnect'), /WidgetStartFailure\.clear\(root: root, edition: WidgetEnvironment\.edition\)[\s\S]*?stopVPNTunnel\(\)/)
  assert.match(tunnel, /hasProfile == false \{ throw WidgetProblem\.noProfile \}/)

  for (const name of ['RustExtension/RustTunnelProvider', 'MihomoExtension/MihomoTunnelProvider']) {
    const start = /private func start\(([\s\S]*?)eng\.start\(/.exec(read(`${apple}/network-extension/${name}.swift`))[1]
    assert.match(start, /WidgetStartFailure\.clear\(root: store\.rootURL, edition: BillowEngineIdentity\.engine\)/, name)
  }
  const intents = read(`${apple}/network-extension/Host/BillowVPNIntents.swift`)
  assert.match(intents, /if BillowSurfaces\.isPermissionError\(error\) \{\s+self = \.permission/)
  assert.doesNotMatch(intents, /domain == NEVPNErrorDomain/)
})

test('widgets link to pages the app accepts and read the files the app writes', () => {
  const rust = read('src-tauri/src/lib.rs')
  const pages = /const LINK_PAGES: \[&str; \d+\] = \[([^\]]+)\]/.exec(rust)[1].match(/\w+/g)
  const widget = read(`${apple}/widget-extension/WidgetStatus.swift`)
  const links = [...widget.matchAll(/URL\(string: "([^"]+)"\)/g)].map((match) => match[1])
  assert.ok(links.length >= 3)
  for (const link of links) assert.ok(pages.includes(link.replace(/^billow:\/\/open\//, '')), link)

  // The JSON names of the Rust struct are the Swift properties.
  const camel = (name) => name.replace(/_(\w)/g, (_, letter) => letter.toUpperCase())
  const fields = (text) => [...text.matchAll(/^\s+(?:pub |var )(\w+):/gm)].map((match) => camel(match[1]))
  const state = /pub struct WidgetState \{([\s\S]*?)\n\}/.exec(read('src-tauri/src/ios_vpn.rs'))[1]
  const shared = read(`${apple}/network-extension/Shared/BillowSurfaces.swift`)
  const swift = shared.slice(shared.indexOf('    var profile: String?'), shared.indexOf('    static func url'))
  assert.deepEqual(fields(swift).filter((name) => name !== 'tunnelId'), fields(state))

  // The keys the widget keeps are the ones the host writes for identity.
  const layout = read(`${apple}/network-extension/Shared/AppGroupStore.swift`)
  const identity = ['groupKey', 'versionKey', 'extensionKey'].map((name) => new RegExp(`${name} = "(\\w+)"`).exec(layout)[1])
  const kept = /identityKeys: Set<String> = \[([^\]]+)\]/.exec(read(`${apple}/widget-extension/WidgetTunnel.swift`))[1].match(/\w+/g)
  assert.deepEqual(kept, identity)
})

test('main CI compiles the iOS code and the release notes explain the extra extension', () => {
  const ci = read('.github/workflows/ci.yml')
  assert.match(ci, /verify-host-sources\.sh --types-only/)
  assert.match(ci, /-scheme BillowWidget/)
  assert.match(INSTALLER_NOTES, /BillowWidget\.appex/)
})

test('the YAML reader agrees with a full parser when one is installed', (t) => {
  const code = 'import json,sys,yaml; print(json.dumps(yaml.safe_load(open(sys.argv[1], encoding="utf8"))))'
  let expected
  for (const python of ['python3', 'python']) {
    try {
      expected ??= JSON.parse(execFileSync(python, ['-c', code, join(root, apple, 'project.yml')], { encoding: 'utf8', stdio: ['ignore', 'pipe', 'ignore'] }))
    } catch { /* not installed */ }
  }
  if (!expected) return t.skip('PyYAML is not installed')
  const scripts = (project) => {
    for (const target of Object.values(project.targets)) for (const item of target.preBuildScripts ?? []) item.script = item.script.replace(/\s+/g, ' ').trim()
    return project
  }
  assert.deepEqual(scripts(structuredClone(source)), scripts(expected))
})
