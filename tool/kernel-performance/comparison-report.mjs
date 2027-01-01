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
  for (const key of Object.keys(workload.network)) {
    const pair = sample.network[key]
    if (!verified(pair) || pair.relayConnections !== 12) errors.push(`${key} 传输或探针失败`)
  }
  if (!active.requests || active.failures || active.deliveredBytes !== active.requests * workload.payloadBytes) {
    errors.push('连续下载失败')
  }
  const resources = [sample.startup.process, sample.largeStartup.process, sample.idle, active.before,
    ...active.samples, active.after, sample.settled, ...lifecycle.map((cycle) => cycle.after)]
  if (!active.samples.length || resources.some((r) => r.error || !Number.isFinite(r.cpuMs) || !(r.rssBytes > 0))) {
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
  metrics['下载工作集 MiB'] = median(main.flatMap((s) => s.active.samples.map((p) => p.rssBytes / mib)))
  add('下载后工作集 MiB', (s) => s.settled.rssBytes / mib)
  add('CPU 毫秒/GiB', (s) => (s.active.after.cpuMs - s.active.before.cpuMs) * 1024 ** 3 / s.active.deliveredBytes)
  add('连续下载 Mbps', (s) => s.active.deliveredBytes * 8 / s.active.durationMs / 1000)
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

// Failed runs invalidate that entire column. Keep their counts and diagnostics
// separate from the expected connection errors during the outage.
export function comparisonReport(report) {
  const { engines, workload, samples } = report
  const expected = workload.rounds * (workload.bulkBytes ? 3 : 1)
  const summary = engines.map((engine) => {
    const runs = samples.filter((s) => s.engine === engine.id)
    const passed = runs.filter((s) => !s.failures.length).length
    const complete = runs.filter((s) => !s.bulk).length === workload.rounds &&
      (!workload.bulkBytes || [0, workload.rules].every((rules) =>
        runs.filter((s) => s.bulk && s.rules === rules).length === workload.rounds))
    const ok = complete && runs.length === expected && passed === expected
    return { id: engine.id, passed, expected, ok, metrics: ok ? summarise(runs, workload) : {} }
  })
  const ok = summary.every((entry) => entry.ok)
  const lines = [
    '# Billow 内核回环对比',
    '',
    `${report.platform} ${report.arch} · ${workload.rounds} 轮 · ${workload.rules} 个精确域名 · HTTP CONNECT → HTTP 出口`,
    '',
    '主测试加载全部域名，目标为回环 IP，走默认出口。零域名对照单独标注。除 P95 外均取中位数。',
    '单向延迟 60 ms，抖动场景为 60 ± 20 ms。CPU 仅计内核进程。首字节仅统计与载荷重叠的上下行探针。',
    '“—”表示不适用或无有效数据。sing-box 跳过配置重载。任一组失败时不展示该列的性能数字。',
    '',
    `| 指标 | ${engines.map((e) => `${e.name} v${e.version}`).join(' | ')} |`,
    `|---|${'---:|'.repeat(engines.length)}`,
    `| 通过组数 | ${summary.map((e) => `${e.passed}/${expected}`).join(' | ')} |`,
  ]
  const keys = Object.keys(summary.find((e) => e.ok)?.metrics ?? {})
  for (const key of keys) {
    const values = summary.map(({ metrics }) => metrics[key]?.toFixed(1) ?? '—')
    lines.push(`| ${key} | ${values.join(' | ')} |`)
  }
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
    samples, ok, summary,
  }
  const json = JSON.stringify(shared, (key, value) => {
    if (['at', 'pid', 'threads', 'stderr', 'connectionStatus'].includes(key)) return undefined
    if (key === 'error' && value) return true
    return value
  }, 2)
  return { ok, markdown: lines.join('\n') + '\n', json: json + '\n' }
}
