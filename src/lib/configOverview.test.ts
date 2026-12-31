import { describe, expect, it } from 'vitest'
import { buildOverview } from './configOverview'
import type { ConfigOverview } from './types'

function overview(partial: Partial<ConfigOverview> = {}): ConfigOverview {
  return {
    effective: {},
    prepared: {},
    profile: {},
    counts: {},
    group_types: {},
    running: true,
    ...partial,
  }
}

const rowOf = (sections: ReturnType<typeof buildOverview>, path: string) =>
  sections.flatMap((section) => section.rows).find((row) => row.path === path)

describe('config overview', () => {
  it('names the last layer that changed each value', () => {
    const profile = { 'log-level': 'info', 'allow-lan': false, ipv6: true, dns: { enable: true, 'enhanced-mode': 'fake-ip' } }
    const prepared = { ...profile, 'log-level': 'debug' }
    const effective = { ...prepared, 'allow-lan': true }
    const sections = buildOverview(overview({ profile, prepared, effective }))

    expect(rowOf(sections, 'allow-lan')).toMatchObject({ value: '开启', source: 'billow', before: '关闭' })
    expect(rowOf(sections, 'log-level')).toMatchObject({ value: '调试', source: 'override', before: '信息' })
    expect(rowOf(sections, 'ipv6')).toMatchObject({ value: '开启', source: 'profile' })
    expect(rowOf(sections, 'dns.enhanced-mode')).toMatchObject({ value: 'Fake-IP', source: 'profile' })
    // Unset core options show the kernel default instead of disappearing.
    expect(rowOf(sections, 'unified-delay')).toMatchObject({ value: '关闭', source: 'default' })
  })
})
