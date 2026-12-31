import { describe, expect, it } from 'vitest'
import {
  csvEscape,
  delayText,
  delayTone,
  effectiveGroupDelay,
  redactSecretUrl,
  usagePercent,
} from './format'

describe('format', () => {

  it('classifies delays and always labels a failure in words', () => {
    expect(delayTone(80, false)).toBe('good')
    expect(delayTone(500, false)).toBe('fair')
    expect(delayTone(1500, false)).toBe('poor')
    expect(delayTone(null, true)).toBe('fail')
    expect(delayTone(null, false)).toBe('none')
    expect(delayText(null, true)).toBe('超时')
    expect(delayText(120, false)).toBe('120 ms')
    expect(delayText(null, false)).toBe('')
  })

  it('computes usage only when a positive total exists', () => {
    expect(usagePercent(50, 200)).toBe(25)
    expect(usagePercent(500, 200)).toBe(100)
    expect(usagePercent(10, 0)).toBeNull()
    expect(usagePercent(null, 100)).toBeNull()
  })
})

describe('parseSubscriptionInfo', () => {

  it('uses a measured nested group entry before the chained exit delay', () => {
    const node = (name: string, delay_ms: number | null, extra: Record<string, unknown> = {}) => ({
      name,
      node_type: 'ss',
      tags: [],
      delay_ms,
      failed: delay_ms == null && extra.failed === true,
      selected: false,
      ...extra,
    })
    const landing = {
      name: '自建落地',
      group_type: 'select',
      kind: 'manual' as const,
      now: '香港|exit-01',
      sort: 'default',
      icon: null,
      nodes: [
        node('香港|exit-01', 305, { dialer_proxy: '【AAA】 HK Hong Kong 01', selected: true }),
      ],
    }
    const available = {
      name: 'Available',
      group_type: 'select',
      kind: 'manual' as const,
      now: '自建落地',
      sort: 'default',
      icon: null,
      nodes: [node('自建落地', 48, { selected: true })],
    }

    expect(effectiveGroupDelay(available, [available, landing])).toEqual({
      delay: 48,
      failed: false,
      target: '香港|exit-01',
    })

    const untestedAvailable = {
      ...available,
      nodes: [node('自建落地', null, { selected: true })],
    }
    expect(effectiveGroupDelay(untestedAvailable, [untestedAvailable, landing])).toEqual({
      delay: 305,
      failed: false,
      target: '香港|exit-01',
    })
  })
})

describe('T7 format helpers (formatMbps, redactSecretUrl, csvEscape)', () => {

  it('redacts opaque base64 node schemes, malformed percent hashes, and unparseable URIs without leaking secrets', () => {
    const vmessPayload = 'eyJ2IjoiMiIsInBzIjoiSEsgMDEiLCJhZGQiOiIxLjIuMy40IiwicG9ydCI6IjQ0MyIsImlkIjoiMTExMTExMTEtMjIyMi0zMzMzLTQ0NDQtNTU1NTU1NTU1NTU1In0='
    const vmessRedacted = redactSecretUrl(`vmess://${vmessPayload}`)
    expect(vmessRedacted).toBe('vmess://•••')
    expect(vmessRedacted).not.toContain('eyJ2')
    expect(redactSecretUrl(`vmess://${vmessPayload}#HK%2001`)).toBe('vmess://•••#HK 01')

    const legacySsPayload = 'YWVzLTI1Ni1nY206c2VjcmV0cGFzc0AxLjIuMy40OjgzODg='
    const legacySsRedacted = redactSecretUrl(`ss://${legacySsPayload}#HK%20Legacy`)
    expect(legacySsRedacted).toBe('ss://•••#HK Legacy')
    expect(legacySsRedacted).not.toContain('YWVz')
    expect(redactSecretUrl(`ss://${legacySsPayload}`)).toBe('ss://•••')

    // SIP002 ss:// with userinfo@host keeps host while masking credentials.
    expect(redactSecretUrl('ss://YWVzLTI1Ni1nY206c2VjcmV0@1.2.3.4:8388#HK%2002')).toBe(
      'ss://•••@1.2.3.4:8388#HK 02',
    )

    const ssrPayload = 'MS4yLjMuNDo4Mzg4Om9yaWdpbjphZXMtMjU2LWNmYjpwbGFpbjpjMlZqY21WMA=='
    const ssrRedacted = redactSecretUrl(`ssr://${ssrPayload}`)
    expect(ssrRedacted).toBe('ssr://•••')
    expect(ssrRedacted).not.toContain('MS4y')

    // Malformed percent-encoding in hash must not throw into fallback or leak UUID/password.
    const badHash = redactSecretUrl('vless://secret-uuid-12345678@hk.example.com:443?security=tls#HK%ZZ')
    expect(badHash).toBe('vless://•••@hk.example.com:443#HK%ZZ')
    expect(badHash).not.toContain('secret')

    // Unparseable credential URIs entering catch must never expose raw credential prefixes or suffixes.
    const broken = redactSecretUrl('vless://secret-uuid-987654321@bad host:99999#HK')
    expect(broken).toBe('vless://•••')
    expect(broken).not.toContain('secret')
    expect(broken).not.toContain('99999')

    expect(redactSecretUrl('raw-opaque-secret-token-value-123456')).toBe('•••')
  })

  it('escapes CSV values and neutralizes spreadsheet formula injection', () => {
    expect(csvEscape('example.com')).toBe('example.com')
    expect(csvEscape('a,b"c')).toBe('"a,b""c"')
    expect(csvEscape('=SUM(A1:A2)')).toBe("'=SUM(A1:A2)")
    expect(csvEscape('+cmd|calc')).toBe("'+cmd|calc")
    expect(csvEscape('-1+1')).toBe("'-1+1")
    expect(csvEscape('@evil')).toBe("'@evil")
    expect(csvEscape(null)).toBe('')
  })
})
