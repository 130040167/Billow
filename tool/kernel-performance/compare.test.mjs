import assert from 'node:assert/strict'
import { test } from 'node:test'
import { configText, linuxCpuMs } from './benchmark.mjs'
import { measureBypass, options, roundOrder, singConfig } from './compare.mjs'
import { requestThrough, startFixture } from './loopback.mjs'
import { comparisonReport, validateSample } from './comparison-report.mjs'

test('accepts individual kernels and rejects ambiguous workloads before spawning anything', () => {
  const args = options(['--billow', 'bin with spaces/kernel', '--skip-bulk'])
  assert.equal(args.workload.rounds, 8)
  assert.equal(args.workload.rules, 20000)
  assert.equal(args.workload.bulkBytes, 0)
  assert.equal(args.workload.activityMs, 8000)
  assert.throws(() => options(['--billow', 'bin', '--seconds', '3']), /seconds/)
  assert.equal(args.inputs.length, 1)
  assert.throws(() => options([]), /内核/)
  assert.throws(() => options(['--billow', 'bin', '--rules', '0']), /rules/)
  assert.throws(() => options(['--concord', 'bin', '--rounds', '1.5']), /rounds/)
  assert.throws(() => options(['--mihomo', 'bin', '--sing-box-rules', 'both']), /sing-box/)
  assert.throws(() => options(['--sing-box', 'bin', '--sing-box-rules', 'other']), /sing-box/)
})

test('sing-box merges exactly the same reject domains and leaves the zero-rule control empty', () => {
  const settings = { mixed: 12345, controller: 12346, upstream: 12347, alternate: 12348, secret: 'test', rules: 20000 }
  const merged = JSON.parse(singConfig(settings))
  const split = JSON.parse(singConfig(settings, true))
  assert.equal(merged.route.rules.length, 1)
  assert.equal(split.route.rules.length, 20000)
  assert.equal(merged.route.rules[0].action, 'reject')
  assert(split.route.rules.every((r) => r.action === 'reject' && r.domain.length === 1))
  assert.deepEqual(merged.route.rules[0].domain, split.route.rules.flatMap((r) => r.domain))
  const yamlDomains = Array.from(configText(settings).matchAll(/DOMAIN,([^,]+),REJECT/g), (m) => m[1])
  assert.deepEqual(merged.route.rules[0].domain, yamlDomains)
  assert.equal(new Set(merged.route.rules[0].domain).size, settings.rules)
  assert.equal(merged.route.final, 'benchmark')
  assert.deepEqual(merged.outbounds, split.outbounds)
  assert.equal(merged.inbounds[0].listen, '127.0.0.1')
  assert.equal(merged.experimental.clash_api.external_controller, '127.0.0.1:12346')
  for (const flag of [false, true]) assert.deepEqual(JSON.parse(singConfig({ ...settings, rules: 0 }, flag)).route.rules, [])
})

test('rotation keeps paired configurations together and reverses their order', () => {
  const groups = [['a'], ['merged', 'split'], ['b']]
  assert.deepEqual(roundOrder(groups, 1), ['a', 'merged', 'split', 'b'])
  assert.deepEqual(roundOrder(groups, 2), ['split', 'merged', 'b', 'a'])
  assert.deepEqual(roundOrder(groups, 3), ['b', 'a', 'merged', 'split'])
  assert.deepEqual(roundOrder(groups, 4), ['a', 'split', 'merged', 'b'])
})

const workload = options(['--sing-box', 'bin', '--rounds', '1', '--skip-bulk']).workload
const engine = { id: 'sing-box-merged', name: 'sing-box 合并', version: '1.14.13', sha256: 'a'.repeat(64) }

function sample() {
  const usage = { rssBytes: 10 * 1024 ** 2, cpuMs: 20, pid: 123456, at: 'private' }
  const startup = { toUsableMs: 80, process: usage }
  const action = { expectedResponse: true, firstRequest: { ok: true }, toUsableMs: 5 }
  const direction = {
    transfer: { ok: true, effectiveMbps: 800 },
    probes: Array.from({ length: 5 }, (_, i) => ({ ok: true, overlapped: i < 4, elapsedMs: 90, firstByteMs: i + 1 })),
  }
  const pair = { download: direction, upload: direction, relayConnections: 12 }
  return {
    engine: engine.id, round: 1, running: true, startup, largeStartup: startup,
    idle: usage, settled: usage, network: { normal: pair, delay: pair, jitter: pair },
    domains: ['alternate', 'alternate', 'alternate', 'primary'].map((exit) =>
      ({ relayConnections: 1, response: { ok: true, exit, firstByteMs: 9 } })),
    active: { before: usage, samples: [usage, usage, usage], after: { ...usage, cpuMs: 120 },
      requests: 128, failures: 0, deliveredBytes: 1024 ** 3, durationMs: 8000, nodeCpuPercent: 90 },
    interruption: { cut: true, refusedConnections: 1, transfer: { ok: false }, during: { ok: false }, after: { ok: true, waitMs: 8 } },
    lifecycle: Array.from({ length: 3 }, () => ({ selection: action, reset: action, after: usage })),
    failures: [],
  }
}

function control(s, bulk = false) {
  return { ...s.network.normal, bulk, round: s.round, active: s.active }
}

test('uses Linux user and system ticks even with spaces and parentheses in comm', () => {
  assert.equal(linuxCpuMs('1 (name ) demo) S 1 2 3 4 5 6 7 8 9 10 125 50 900', 250), 700)
  assert.throws(() => linuxCpuMs('malformed', 100))
})

test('domain routes match in both config formats and probes include a miss with no external DNS', async (t) => {
  const fixture = await startFixture(1024, 3)
  t.after(() => fixture.close())
  const options = { rules: 3, domainProbes: true }
  assert.match(configText(options), /DOMAIN,benchmark-2.invalid,alternate/)
  for (const split of [true, false]) {
    assert(JSON.parse(singConfig(options, split)).route.rules.every((rule) => rule.outbound === 'alternate'))
  }
  assert.equal(fixture.domainProbes.length, 4)
  for (const { authority, wantedExit } of fixture.domainProbes) {
    const res = await requestThrough(fixture[wantedExit].port, { ...fixture, authority }, { wantedExit })
    assert(res.ok)
  }
  const bypass = await measureBypass(fixture, workload, true, 1)
  assert.equal(bypass.relayConnections, 12)
  assert(bypass.download.transfer.ok && bypass.upload.transfer.ok)
})

test('reports round ranges and rejects failed bypass, wrong exit or a single RSS sample', () => {
  const a = sample()
  const b = { ...sample(), round: 2 }
  b.active.after.cpuMs = 220
  const report = { engines: [engine], workload: { ...workload, rounds: 2 }, samples: [a, b], controls: [control(a), control(b)] }
  const result = comparisonReport(report)
  assert(result.ok)
  assert.match(result.markdown, /150\.0 \[100\.0–200\.0\]/)
  assert.match(result.markdown, /绕过内核/)
  report.controls[0].relayConnections = 11
  const failed = comparisonReport(report)
  assert(!failed.ok)
  assert.doesNotMatch(failed.markdown, /150\.0/)
  a.domains[0].response.exit = 'primary'
  a.active.samples.length = 1
  const errors = validateSample(a, workload, false)
  assert(errors.includes('域名出口验证失败'))
  assert(errors.includes('资源采样失败'))
})

test('reports versioned columns, actual overlapped first bytes and CPU cost without inventing reloads', () => {
  const s = sample()
  assert.deepEqual(validateSample(s, workload, false), [])
  assert.match(validateSample(s, workload, true).join(), /重载/)
  const result = comparisonReport({ engines: [engine], workload, samples: [s], controls: [control(s)] })
  assert(result.ok)
  assert.match(result.markdown, /sing-box 合并 v1\.14\.13/)
  assert.match(result.markdown, /CPU 毫秒\/GiB \| 100\.0/)
  assert.match(result.markdown, /配置重载 ms \| —/)
  assert.match(result.markdown, /并行首字节 P95 ms \| 4\.0/)
  assert.doesNotMatch(result.json, /private|123456/)
})

test('rejects failed probes, resource errors, missing verified outages and incomplete bulk runs', () => {
  const s = sample()
  s.idle = { error: 'private path' }
  s.network.normal.download.probes[4].ok = false
  s.interruption.after.ok = false
  const failures = validateSample(s, workload, false)
  assert(failures.includes('资源采样失败'))
  assert(failures.includes('中断或恢复失败'))
  assert(failures.includes('normal 传输或探针失败'))
  const bulk = { running: true, passes: [sample().network.normal], relayConnections: 24 }
  assert(validateSample(bulk, { bulk: true }).length)
  bulk.passes.push(sample().network.normal)
  assert.deepEqual(validateSample(bulk, { bulk: true }), [])
  bulk.relayConnections--
  assert(validateSample(bulk, { bulk: true }).length)
})

test('separates large transfers with and without domain rules', () => {
  const bulk = (rules, speed) => {
    const pair = sample().network.normal
    pair.download.transfer.effectiveMbps = speed
    return { engine: engine.id, round: 1, bulk: true, rules, passes: [pair, pair], failures: [] }
  }
  const report = {
    engines: [engine], workload: { ...workload, bulkBytes: 64 * 1024 ** 2 },
    samples: [sample(), bulk(0, 900), bulk(20000, 700)], controls: [control(sample()), control(sample(), true)],
  }
  const result = comparisonReport(report)
  assert(result.ok)
  assert.match(result.markdown, /64 MiB \/ 0 域名 下载 Mbps \| 900\.0/)
  assert.match(result.markdown, /64 MiB \/ 20000 域名 下载 Mbps \| 700\.0/)
  report.samples.pop()
  assert.equal(comparisonReport(report).ok, false)
})

test('a failing column stays blank and diagnostics cannot leak into shared reports', () => {
  const s = { engine: engine.id, round: 1, error: 'private path', cleanup: { stderr: 'private logs' } }
  s.failures = validateSample(s, workload, false)
  const result = comparisonReport({
    hostname: 'private host', engines: [{ ...engine, path: 'private path' }], workload, samples: [s],
  })
  assert.equal(result.ok, false)
  assert.match(result.markdown, /0\/1/)
  assert.match(result.markdown, /内核运行失败/)
  assert.doesNotMatch(result.markdown + result.json, /private/)
  assert.deepEqual(JSON.parse(result.json).summary[0].metrics, {})
})
