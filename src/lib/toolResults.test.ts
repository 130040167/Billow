import { afterEach, describe, expect, it, vi } from 'vitest'
import {
  addBandwidthResult,
  bandwidthHistory,
  bandwidthUnit,
  checkedServices,
  lastLeakCheck,
  serviceChecks,
  trafficPreferences,
} from './toolResults'
import { normalizeBandwidthTestResult, type BandwidthStopReason } from './types'

const KEY = 'billow:tool-results:traffic-preferences'
const DEFAULTS = { period: 'day', grouping: 'node' }

afterEach(() => {
  vi.unstubAllGlobals()
  trafficPreferences.clear()
  bandwidthHistory.clear()
  bandwidthUnit.clear()
  serviceChecks.clear()
  checkedServices.clear()
  lastLeakCheck.clear()
  localStorage.clear()
})

describe('tool result storage', () => {

  it('falls back on damaged, foreign and newer entries, field by field where possible', () => {
    for (const text of ['{broken', 'null', '[]', '{"data":{"period":"week"}}', '{"version":2,"data":{"period":"week"}}']) {
      localStorage.setItem(KEY, text)
      expect(trafficPreferences.read(), text).toEqual(DEFAULTS)
    }
    localStorage.setItem(KEY, '{"version":1,"data":{"period":"week","grouping":"toString","from":"2020-01-01"}}')
    expect(trafficPreferences.read()).toEqual({ period: 'week', grouping: 'node' })
  })
})

describe('speed test history', () => {
  const run = (url = 'https://speed.cloudflare.com/__down?bytes=1', stop: BandwidthStopReason = 'max_bytes') => ({
    node: '日本 01',
    label: '日本 01',
    source_id: 'cloudflare',
    download_only: false,
    max_bytes: 1024,
    max_duration_ms: 10_000,
    result: normalizeBandwidthTestResult({
      url,
      bytes_received: 700,
      avg_bps: 1000,
      stop_reason: stop,
      upload: { bytes_sent: 300, avg_bps: 500 },
      idle_latency_ms: 12.5,
    }),
  })

  it('never stores the query, fragment or credentials of an address', () => {
    addBandwidthResult(run('https://user:pw@files.example.com:8443/a.bin?token=secret#part'), 1)
    expect(bandwidthHistory.read()[0]!.result.url).toBe('https://files.example.com:8443/a.bin')
    expect(JSON.stringify({ ...localStorage })).not.toMatch(/secret|part|user|pw/)
  })
})
