import { statistics } from './evidence.mjs'

const mib = 1024 ** 2
const directions = ['download', 'upload']

function verified(pair) {
  return directions.every((key) => {
    const { transfer, probes } = pair[key]
    return transfer.ok && probes.length === 5 && probes.every((p) => p.ok)
  })
}

export function validateSample(sample, workload, reload) {
  if (sample.error || !sample.running) return ['内核运行失败']
  if (workload.bulk) {
    return sample.passes.length === 2 && sample.passes.every(verified) && sample.relayConnections === 24
      ? [] : ['大文件传输或探针失败']
  }
  const errors = []
  const { active, interruption, lifecycle } = sample
  if (workload.domainProbes) {
    const wanted = [...Array(Math.min(workload.rules, 3)).fill('alternate'), 'primary']
    if (sample.domains?.length !== wanted.length || sample.domains.some((p, i) =>
      !p.response.ok || p.response.exit !== wanted[i] || p.relayConnections !== 1)) errors.push('域名出口验证失败')
  }
  for (const key of Object.keys(workload.network)) {
    const pair = sample.network[key]
    if (!verified(pair) || pair.relayConnections !== 12) errors.push(`${key} 传输或探针失败`)
  }
  if (!active.requests || active.failures || active.deliveredBytes !== active.requests * workload.payloadBytes) {
    errors.push('连续下载失败')
  }
  const resources = [sample.startup.process, sample.largeStartup.process, sample.idle, active.before,
    ...active.samples, active.after, sample.settled, ...lifecycle.map((cycle) => cycle.after)]
  if (active.samples.length < (workload.multiSample ? 3 : 1) || active.after.cpuMs < active.before.cpuMs ||
      resources.some((r) => r.error || !Number.isFinite(r.cpuMs) || !(r.rssBytes > 0))) {
    errors.push('资源采样失败')
  }
  if (!interruption.cut || interruption.transfer.ok || interruption.during?.ok !== false ||
      !interruption.refusedConnections || !interruption.after?.ok) errors.push('中断或恢复失败')
  const usable = (action) => action?.expectedResponse && action.firstRequest.ok
  if (lifecycle.length !== workload.cycles || lifecycle.some((c) => !usable(c.selection) || !usable(c.reset))) {
    errors.push('出口切换或复位失败')
  }
  if (reload && lifecycle.some((c) => !usable(c.failedReload) || !usable(c.reload) ||
      !(c.restoreStatus >= 200 && c.restoreStatus < 300))) errors.push('重载或回滚失败')
  return errors
}

function probeP95(pairs) {
  const values = pairs.flatMap((pair) => directions.flatMap((d) =>
    pair[d].probes.filter((p) => p.overlapped).map((p) => p.firstByteMs)))
  return statistics(values)?.p95
}

function summarise(samples, workload) {
  const metrics = {}
  const main = samples.filter((s) => !s.bulk)
  const median = (values) => statistics(values)?.median
  const add = (key, fn) => { metrics[key] = median(main.map(fn)) }
  add('零域名启动 ms', (s) => s.startup.toUsableMs)
  add('加载域名启动 ms', (s) => s.largeStartup.toUsableMs)
  add('零域名工作集 MiB', (s) => s.startup.process.rssBytes / mib)
  add('空闲工作集 MiB', (s) => s.idle.rssBytes / mib)
  add('下载工作集 MiB', (s) => median(s.active.samples.map((p) => p.rssBytes / mib)))
  add('下载采样最大值 MiB', (s) => Math.max(...s.active.samples.map((p) => p.rssBytes / mib)))
  add('下载采样次数', (s) => s.active.samples.length)
  add('下载后工作集 MiB', (s) => s.settled.rssBytes / mib)
  add('CPU 毫秒/GiB', (s) => (s.active.after.cpuMs - s.active.before.cpuMs) * 1024 ** 3 / s.active.deliveredBytes)
  add('连续下载 Mbps', (s) => s.active.deliveredBytes * 8 / s.active.durationMs / 1000)
  add('测试端 Node CPU %', (s) => s.active.nodeCpuPercent)
  if (workload.domainProbes) {
    add('域名命中首字节 ms', (s) => median(s.domains.slice(0, -1).map((p) => p.response.firstByteMs)))
    add('域名未命中首字节 ms', (s) => s.domains.at(-1).response.firstByteMs)
  }
  add('恢复 ms', (s) => s.interruption.after.waitMs)
  const cycles = main.flatMap((s) => s.lifecycle)
  metrics['出口切换 ms'] = median(cycles.map((c) => c.selection.toUsableMs))
  metrics['配置重载 ms'] = median(cycles.map((c) => c.reload?.toUsableMs))
  function transfers(label, pairs) {
    metrics[`${label} 下载 Mbps`] = median(pairs.map((p) => p.download.transfer.effectiveMbps))
    metrics[`${label} 上传 Mbps`] = median(pairs.map((p) => p.upload.transfer.effectiveMbps))
    metrics[`${label} 并行首字节 P95 ms`] = probeP95(pairs)
  }
  for (const [key, label] of Object.entries({ normal: '无延迟', delay: '延迟', jitter: '抖动' })) {
    transfers(`8 MiB ${label}`, main.map((s) => s.network[key]))
  }
  if (workload.bulkBytes) {
    for (const rules of [workload.rules, 0]) {
      transfers(`64 MiB / ${rules} 域名`, samples.filter((s) => s.bulk && s.rules === rules).flatMap((s) => s.passes))
    }
  }
  return metrics
}

function roundRanges(runs, workload) {
  const rounds = Array.from({ length: workload.rounds }, (_, i) =>
    summarise(runs.filter((s) => s.round === i + 1), workload))
  return Object.fromEntries(Object.keys(rounds[0]).map((key) => [key, statistics(rounds.map((r) => r[key]))]))
}

function display(value, range) {
  if (!Number.isFinite(value)) return '—'
  const suffix = range?.count > 1 ? ` [${range.min.toFixed(1)}–${range.max.toFixed(1)}]` : ''
  return value.toFixed(1) + suffix
}

function bypassReport(controls, workload, node) {
  const lines = ['## 绕过内核的对照', '',
    '客户端直接连接同一个本地 HTTP 中继。客户端、中继、端点和哈希校验共用 Node.js 进程。结果接近对照时，无法区分内核和测试端瓶颈。', '',
    `| 指标 | Node.js ${node} |`, '|---|---:|']
  const row = (name, values) => {
    const range = statistics(values)
    lines.push(`| ${name} | ${display(range?.median, range)} |`)
  }
  for (const bulk of workload.bulkBytes ? [false, true] : [false]) {
    const pairs = controls.filter((p) => p.bulk === bulk)
    if (pairs.length !== workload.rounds || pairs.some((p, i) => p.round !== i + 1 || !verified(p) || p.relayConnections !== 12 ||
        (!bulk && (!p.active?.requests || p.active.failures || p.active.deliveredBytes !== p.active.requests * workload.payloadBytes)))) {
      return { ok: false, lines: ['## 绕过内核的对照', '', '对照校验失败，本次结果不可用于性能比较。'] }
    }
    const label = bulk ? '64 MiB' : '8 MiB'
    row(label + ' 下载 Mbps', pairs.map((p) => p.download.transfer.effectiveMbps))
    row(label + ' 上传 Mbps', pairs.map((p) => p.upload.transfer.effectiveMbps))
    if (!bulk) {
      row('连续下载 Mbps', pairs.map((p) => p.active.deliveredBytes * 8 / p.active.durationMs / 1000))
      row('测试端 Node CPU %', pairs.map((p) => p.active.nodeCpuPercent))
    }
  }
  return { ok: true, lines }
}

// Failed runs invalidate that entire column. Keep their counts and diagnostics
// separate from the expected connection errors during the outage.
export function comparisonReport(report) {
  const { engines, workload, samples, controls = [] } = report
  const bypass = workload.bypass ? bypassReport(controls, workload, report.node) : { ok: true, lines: [] }
  const expected = workload.rounds * (workload.bulkBytes ? 3 : 1)
  const summary = engines.map((engine) => {
    const runs = samples.filter((s) => s.engine === engine.id)
    const passed = runs.filter((s) => !s.failures.length).length
    const complete = Array.from({ length: workload.rounds }, (_, i) => i + 1).every((round) => {
      const batch = runs.filter((s) => s.round === round)
      return batch.some((s) => !s.bulk) && (!workload.bulkBytes ||
        [0, workload.rules].every((rules) => batch.some((s) => s.bulk && s.rules === rules)))
    })
    const ok = bypass.ok && complete && runs.length === expected && passed === expected
    return { id: engine.id, passed, expected, ok, metrics: ok ? summarise(runs, workload) : {},
      ranges: ok && workload.rounds > 1 ? roundRanges(runs, workload) : {} }
  })
  const ok = summary.every((entry) => entry.ok)
  const lines = [
    '# Billow 内核回环对比',
    '',
    `${report.platform} ${report.arch} · ${workload.rounds} 轮 · ${workload.rules} 个精确域名 · HTTP CONNECT → HTTP 出口`,
    '',
    '本报告适用于本机回环回归测试。未覆盖 TUN、UDP、加密代理或公网，不能据此给内核综合排名。',
    '吞吐和资源测试使用回环 IP，走默认出口。域名命中测试单独验证备用出口。零域名对照单独标注。',
    '除 P95 外显示中位数，方括号为各轮指标的最小值和最大值，不是置信区间。仅一轮时省略范围。',
    `连续下载至少 ${workload.activityMs / 1000} 秒。CPU 毫秒/GiB 只计内核，Node CPU 以单核为 100%。工作集采样最大值可能低于真实峰值。`,
    '单向延迟 60 ms，抖动场景为 60 ± 20 ms。并行首字节仅统计与载荷重叠的上下行探针。',
    '“—”表示不适用或无有效数据。sing-box 跳过配置重载。任一组失败时不展示该列的性能数字。',
    '',
    `| 指标 | ${engines.map((e) => `${e.name} v${e.version}`).join(' | ')} |`,
    `|---|${'---:|'.repeat(engines.length)}`,
    `| 通过组数 | ${summary.map((e) => `${e.passed}/${expected}`).join(' | ')} |`,
  ]
  const keys = Object.keys(summary.find((e) => e.ok)?.metrics ?? {})
  for (const key of keys) {
    const values = summary.map(({ metrics, ranges }) => display(metrics[key], ranges[key]))
    lines.push(`| ${key} | ${values.join(' | ')} |`)
  }
  if (bypass.lines.length) lines.push('', ...bypass.lines)
  lines.push('', '## 可执行文件 SHA-256', '')
  for (const e of engines) lines.push(`- ${e.name} v${e.version} · \`${e.sha256}\``)
  if (!ok) {
    lines.push('', '## 未通过的测试', '')
    for (const s of samples.filter((s) => s.failures.length)) {
      lines.push(`- ${s.engine} 第 ${s.round} 轮，${s.bulk ? 64 : 8} MiB，${s.rules} 个域名，${s.failures.join('、')}`)
    }
  }
  // Process errors may include absolute paths, user names or command output.
  // Only fixed labels and numeric telemetry belong in shareable files.
  const shared = {
    format: report.format, platform: report.platform, arch: report.arch, node: report.node,
    engines: engines.map(({ id, name, version, sha256 }) => ({ id, name, version, sha256 })),
    workload, payloadSha256: report.payloadSha256, bulkSha256: report.bulkSha256,
    controls, samples, ok, summary,
  }
  const json = JSON.stringify(shared, (key, value) => {
    if (['at', 'pid', 'threads', 'stderr', 'connectionStatus'].includes(key)) return undefined
    if (key === 'error' && value) return true
    return value
  }, 2)
  return { ok, markdown: lines.join('\n') + '\n', json: json + '\n' }
}
