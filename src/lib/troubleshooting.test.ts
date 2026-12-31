import { describe, expect, it } from 'vitest'
import { emptySnapshot, type ConnectionRow, type NodeGroup, type RuleMatchResult, type Snapshot } from './types'
import {
  assess,
  dnsFinding,
  routeFacts,
  serviceFinding,
  type CheckId,
  type Findings,
} from './troubleshooting'

const snap: Snapshot = { ...emptySnapshot(), connected: true, kernel_running: true, system_proxy: true, mode: 'rule' }
const good: Findings = { dns: 'ok', addresses: ['192.0.2.1'], exit: 'ok', exitIp: '192.0.2.9', services: 'ok', serviceTotal: 9, serviceIssues: [] }

function judge(live: Partial<Snapshot> = {}, findings: Findings = {}, extra: Partial<Parameters<typeof assess>[0]> = {}) {
  const report = assess({
    snap: { ...snap, ...live }, isIos: false, server: false, filtered: false, findings, domain: '', running: null, stale: false, ...extra,
  })
  return { ...report, item: (id: CheckId) => report.items.find((row) => row.id === id)! }
}

function connection(host: string, over: Partial<ConnectionRow> = {}): ConnectionRow {
  return {
    id: host, host, outbound: '', network: 'tcp', conn_type: '', destination: '', source: '', process: '',
    rule: 'DomainSuffix', rule_payload: 'secret.test', chains: ['Tokyo', 'Proxy'], upload: 0, download: 0, start: '2026-01-01T00:00:00Z', ...over,
  }
}

const catalog = [
  { name: 'Proxy', kind: 'manual', now: 'Auto', nodes: [] },
  { name: 'Auto', kind: 'auto', now: 'Tokyo', nodes: [] },
  { name: 'Loop', kind: 'manual', now: 'Loop', nodes: [] },
] as unknown as NodeGroup[]

const match = (proxy: string, uncertain = 0) => ({
  matched: { row_index: 0, rule_key: null, kind: 'DomainSuffix', payload: 'secret.test', proxy, sub_rule: null },
  preceding_uncertain: Array(uncertain).fill({}),
} as unknown as RuleMatchResult)

describe('troubleshooting evidence', () => {

  it('tells DNS refusal, missing names, missing records and failed services apart', () => {
    const answer = { name: 'example.test', qtype: 'A', status: 0, answers: [], error: null, elapsed_ms: 8 }
    expect(dnsFinding(answer)).toBe('empty')
    expect(dnsFinding({ ...answer, error: '没有找到 A 记录' })).toBe('empty')
    expect(dnsFinding({ ...answer, status: 3 })).toBe('missing')
    expect(dnsFinding({ ...answer, status: 5 })).toBe('failed')
    expect(dnsFinding({ ...answer, status: null, error: 'timeout' })).toBe('failed')
    expect(dnsFinding({ ...answer, answers: [{ type: 'A', value: '192.0.2.1', ttl: 60 }] })).toBe('ok')
    expect(serviceFinding([])).toBe('unknown')
    const row = (status: 'available' | 'failed', reason: string | null) => ({ id: 'a', name: 'a', region: null, elapsed_ms: 0, status, reason })
    expect(serviceFinding([row('failed', 'cancelled')])).toBe('cancelled')
    expect(serviceFinding([row('available', null), row('failed', 'cancelled')])).toBe('cancelled')
    expect(serviceFinding([row('failed', 'timeout'), row('failed', 'cancelled')])).toBe('partial')
    expect(serviceFinding([{ id: 'a', name: 'a', region: null, elapsed_ms: 0, status: 'failed', reason: 'timeout' }])).toBe('failed')
  })
})

describe('troubleshooting conclusion', () => {
  it('names the cause before its consequences', () => {
    expect(judge({}, { ...good, dns: 'failed', exit: 'failed', services: 'failed' }).conclusion.text).toContain('当前节点不可用')
    expect(judge({}, { ...good, dns: 'failed' }).conclusion.text).toContain('DNS 设置')
    expect(judge({}, { ...good, services: 'failed' }).conclusion.text).toContain('更换节点')
    expect(judge({ kernel_running: false }, { ...good, exit: 'failed' }).conclusion.text).toContain('内核未运行')
    expect(judge({ mode: 'direct' }, good).conclusion.text).toContain('直连模式')
    expect(judge({ tun: true }, good).conclusion).toMatchObject({ status: 'ok', text: '未发现问题' })
  })

  it('never puts the domain, address, rule or node into the safe wording', () => {
    const domain = 'secret.test'
    const facts = routeFacts(snap, connection(domain), null)
    for (const findings of [
      { ...good, route: 'ok', routeFacts: facts, recent: { open: 1, closed: 0, unreadable: false } },
      { ...good, route: 'ok', routeFacts: { ...facts, verdict: 'reject' } },
      { ...good, route: 'ok', routeFacts: { ...facts, verdict: 'direct' } },
      { ...good, route: 'ok', routeFacts: { ...facts, source: 'rules', uncertain: 2 } },
      { ...good, dns: 'missing' },
      { ...good, dns: 'empty' },
    ] as Findings[]) {
      const { items, conclusion } = judge({}, findings, { domain })
      const safe = [conclusion, ...items].map((row) => row.safe).join('\n')
      expect(safe).not.toMatch(/secret|192\.0|Tokyo|Proxy|DOMAIN-SUFFIX/)
    }
  })
})

describe('route of a domain', () => {

  it('trusts a real connection over the rule list', () => {
    const live = { ...snap, node_catalog: catalog }
    expect(routeFacts(live, connection('secret.test'), match('DIRECT'))).toMatchObject({ source: 'connection', via: ['Proxy', 'Tokyo'], verdict: 'proxy' })
    expect(routeFacts(live, undefined, match('Proxy', 2))).toMatchObject({ source: 'rules', via: ['Proxy', 'Auto', 'Tokyo'], uncertain: 2 })
    expect(routeFacts(live, undefined, match('REJECT-DROP')).verdict).toBe('reject')
    expect(routeFacts(live, undefined, null)).toMatchObject({ source: 'none', verdict: 'unknown' })
    expect(routeFacts({ ...live, mode: 'direct' }, undefined, null).verdict).toBe('direct')
  })
})
