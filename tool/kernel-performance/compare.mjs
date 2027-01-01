#!/usr/bin/env node
// Standalone measurements. Release verification still uses benchmark.mjs and
// its pinned identities. Keep local diagnostics out of the shared reports.
import { execFile } from 'node:child_process'
import { createHash } from 'node:crypto'
import { readFile } from 'node:fs/promises'
import { join, resolve } from 'node:path'
import { fileURLToPath, pathToFileURL } from 'node:url'
import { parseArgs, promisify } from 'node:util'
import { writeAtomic } from '../kernel-compat/manifest.mjs'
import { CLI_PROFILES } from '../kernel-compat/runner.mjs'
import { measureActivity, measureDirection, measureSample } from './benchmark.mjs'
import { host, startFixture } from './loopback.mjs'
import { comparisonReport, validateSample } from './comparison-report.mjs'

const run = promisify(execFile)
const mib = 1024 ** 2
const defaultDir = fileURLToPath(new URL('./.cache/comparison/', import.meta.url))
const usage = `node tool/kernel-performance/compare.mjs [内核路径] [选项]
至少指定一个本地可执行文件，可同时指定多个
  --billow PATH          billow-kernel
  --mihomo PATH          mihomo
  --sing-box PATH        sing-box（需要 Clash API）
  --concord PATH         concord
  --concord-source PATH  另一份 concord，例如同版本源码构建
  --sing-box-rules merged|split|both   域名合并、逐条或配对对照，默认 merged
  --rounds N             轮数，默认 8
  --seconds N            每轮连续下载秒数，默认 8，范围 4 至 120
  --rules N              域名数，默认 20000
  --skip-bulk            跳过 64 MiB 补测
  --out DIR              输出目录，默认 tool/kernel-performance/.cache/comparison
运行前请确认二进制文件来源可信。仅使用回环地址，输出 report.md 和 results.json。`

export function singConfig({ mixed, controller, secret, upstream, alternate, rules, domainProbes }, split = false) {
  const domains = Array.from({ length: rules }, (_, i) => `benchmark-${i}.invalid`)
  const rule = (domain) => domainProbes ? { domain, action: 'route', outbound: 'alternate' } : { domain, action: 'reject' }
  return JSON.stringify({
    log: { level: 'warn' },
    inbounds: [{ type: 'mixed', listen: host, listen_port: mixed }],
    outbounds: [
      { type: 'http', tag: 'primary', server: host, server_port: upstream },
      { type: 'http', tag: 'alternate', server: host, server_port: alternate },
      { type: 'selector', tag: 'benchmark', outbounds: ['primary', 'alternate'], default: 'primary' },
    ],
    route: {
      rules: split ? domains.map((name) => rule([name])) : domains.length ? [rule(domains)] : [],
      final: 'benchmark',
    },
    experimental: { clash_api: { external_controller: `${host}:${controller}`, secret } },
  })
}

const concord = {
  name: 'Concord', identityArgs: ['--version'], pattern: /^v?(\d+\.\d+\.\d+[\w.+-]*)/m,
  runArgs: (dir, config) => ['run', '-d', dir, '-c', config],
}
const profiles = {
  billow: { ...CLI_PROFILES.rust, name: 'Billow Rust', pattern: CLI_PROFILES.rust.identityPattern },
  mihomo: { ...CLI_PROFILES.mihomo, name: 'Mihomo', pattern: CLI_PROFILES.mihomo.identityPattern },
  'sing-box': {
    name: 'sing-box', identityArgs: ['version'], pattern: /^sing-box version (\d+\.\d+\.\d+[\w.+-]*)/m,
    runArgs: (dir, config) => ['run', '-D', dir, '-c', config],
    configName: 'input.json',
    // This API acknowledges PUT /configs without applying the payload.
    reload: false,
  },
  concord,
  'concord-source': { ...concord, name: 'Concord 自编译' },
}

export function options(args) {
  const strings = [...Object.keys(profiles), 'rounds', 'rules', 'seconds', 'out', 'sing-box-rules']
  const { values } = parseArgs({ args, options: {
    ...Object.fromEntries(strings.map((key) => [key, { type: 'string' }])),
    'skip-bulk': { type: 'boolean' }, help: { type: 'boolean', short: 'h' },
  } })
  if (values.help) return null
  const ids = Object.keys(profiles).filter((key) => values[key])
  if (!ids.length) throw new Error('请指定至少一个内核路径，使用 --help 查看示例参数')
  const mode = values['sing-box-rules'] ?? 'merged'
  if (!['merged', 'split', 'both'].includes(mode) || (values['sing-box-rules'] && !values['sing-box'])) {
    throw new Error('--sing-box-rules 需要 --sing-box，取值为 merged、split 或 both')
  }
  const integer = (key, fallback, max, min = 1) => {
    const n = Number(values[key] ?? fallback)
    if (!Number.isInteger(n) || n < min || n > max) throw new Error(`--${key} 需要 ${min} 至 ${max} 的整数`)
    return n
  }
  return {
    inputs: ids.map((id) => ({ id, path: resolve(values[id]) })),
    mode, out: resolve(values.out ?? defaultDir),
    workload: {
      rounds: integer('rounds', 8, 30), rules: integer('rules', 20000, 100000),
      payloadBytes: 8 * mib, activityMs: integer('seconds', 8, 120, 4) * 1000, idleMs: 500, resourceIntervalMs: 750,
      domainProbes: true, multiSample: true, bypass: true,
      outageMs: 300, cycles: 3,
      network: {
        normal: { delayMs: 0, jitterMs: 0 },
        delay: { delayMs: 60, jitterMs: 0 },
        jitter: { delayMs: 60, jitterMs: 20 },
      },
      bulkBytes: values['skip-bulk'] ? 0 : 64 * mib,
    },
  }
}

async function identify({ id, path }, mode) {
  const profile = profiles[id]
  const sha256 = createHash('sha256').update(await readFile(path)).digest('hex')
  const { stdout, stderr } = await run(path, profile.identityArgs, { windowsHide: true, timeout: 10000 })
  const match = profile.pattern.exec(`${stdout}\n${stderr}`)
  if (!match) throw new Error(`无法识别 ${id} 的版本，请检查内核类型`)
  const version = match[1].replace(/^v/, '')
  const base = { id, path, profile, version, sha256, name: profile.name }
  if (id !== 'sing-box') return [base]
  return (mode === 'both' ? ['merged', 'split'] : [mode]).map((style) => ({
    ...base, id: `sing-box-${style}`, name: style === 'merged' ? 'sing-box 合并' : 'sing-box 逐条',
    profile: { ...profile, configText: (config) => singConfig(config, style === 'split') },
  }))
}

// Rotate the engines, keeping paired sing-box configurations adjacent.
export function roundOrder(groups, round) {
  const start = (round - 1) % groups.length
  return [...groups.slice(start), ...groups.slice(0, start)]
    .flatMap((group) => round % 2 ? group : [...group].reverse())
}

export async function measureBypass(fixture, workload, bulk, round) {
  const { primary } = fixture
  const before = primary.counters.connections
  const pair = { bulk, round }
  for (const direction of round % 2 ? ['download', 'upload'] : ['upload', 'download']) {
    pair[direction] = await measureDirection(primary.port, fixture, direction)
  }
  pair.relayConnections = primary.counters.connections - before
  if (!bulk) {
    const resources = () => ({ rssBytes: process.memoryUsage.rss() })
    pair.active = await measureActivity(primary.port, fixture, resources, workload.activityMs, workload.resourceIntervalMs)
  }
  return pair
}

async function collect(report, groups, bulk) {
  const w = report.workload
  const fixture = await startFixture(bulk ? w.bulkBytes : w.payloadBytes, bulk ? 0 : w.rules)
  try {
    report[bulk ? 'bulkSha256' : 'payloadSha256'] = fixture.payloadSha256
    for (let round = 1; round <= w.rounds; round++) {
      const bypass = async () => report.controls.push(await measureBypass(fixture, w, bulk, round))
      if (round % 2) await bypass()
      for (const engine of roundOrder(groups, round)) {
        const sizes = round % 2 ? [0, w.rules] : [w.rules, 0]
        for (const rules of bulk ? sizes : [w.rules]) {
          const workload = bulk ? { bulk: true, rules, idleMs: 250, domainProbes: true } : w
          console.error(`${round}/${w.rounds} ${engine.name} v${engine.version} · ${rules} 域名 · ${bulk ? 64 : 8} MiB`)
          const sample = await measureSample(engine, fixture, workload, round)
          const failures = validateSample(sample, workload, engine.profile.reload !== false)
          if (failures.length) console.error(engine.id, failures, sample.error ?? '')
          report.samples.push({ ...sample, bulk, rules, failures })
        }
      }
      if (!(round % 2)) await bypass()
    }
  } finally {
    await fixture.close()
  }
}

async function main() {
  const args = options(process.argv.slice(2))
  if (!args) return console.log(usage)
  const groups = []
  for (const input of args.inputs) groups.push(await identify(input, args.mode))
  const report = {
    format: 'billow-kernel-comparison-v2', platform: process.platform, arch: process.arch, node: process.version,
    engines: groups.flat().map(({ id, name, version, sha256 }) => ({ id, name, version, sha256 })),
    workload: args.workload, samples: [], controls: [],
  }
  await collect(report, groups, false)
  if (args.workload.bulkBytes) await collect(report, groups, true)
  const { markdown, json, ok } = comparisonReport(report)
  await writeAtomic(join(args.out, 'results.json'), json)
  await writeAtomic(join(args.out, 'report.md'), markdown)
  console.log(markdown)
  if (!ok) process.exitCode = 1
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  main().catch((error) => {
    console.error(error.message)
    process.exitCode = 1
  })
}
