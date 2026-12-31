import { afterEach, describe, expect, it } from 'vitest'
import { applyLocale } from './i18n'
import { type VisualRule } from './types'
import {
  analyzeVisualRuleInput,
  findDuplicateVisualRule,
  parseBatchVisualRules,
  prepareVisualRuleCandidate,
  VISUAL_RULE_MAX_NOTE_LENGTH,
} from './visualRules'

afterEach(() => {
  applyLocale('zh-CN')
})

describe('analyzeVisualRuleInput smart normalization & suggestions', () => {
  it('extracts hostnames and IP hosts from pasted URLs', () => {
    const domainUrl = analyzeVisualRuleInput('DOMAIN-SUFFIX', 'https://api.openai.com/v1/chat?model=gpt')
    expect(domainUrl).toMatchObject({
      kind: 'url',
      suggestedType: 'DOMAIN-SUFFIX',
      suggestedValue: 'api.openai.com',
    })

    const ipv4Url = analyzeVisualRuleInput('DOMAIN-SUFFIX', 'http://192.168.1.5:8080/status')
    expect(ipv4Url).toMatchObject({
      kind: 'url',
      suggestedType: 'IP-CIDR',
      suggestedValue: '192.168.1.5/32',
      suggestedNoResolve: true,
    })

    const ipv6Url = analyzeVisualRuleInput('DOMAIN', 'https://[2001:db8::1]:443/api')
    expect(ipv6Url).toMatchObject({
      kind: 'url',
      suggestedType: 'IP-CIDR6',
      suggestedValue: '2001:db8::1/128',
      suggestedNoResolve: true,
    })
  })
})

describe('prepareVisualRuleCandidate backend-aligned validation', () => {

  it('enforces the backend-aligned 120-char note limit and rejects malformed inputs and same-scope duplicates', () => {
    const exact120 = '注'.repeat(VISUAL_RULE_MAX_NOTE_LENGTH)
    const okNote = prepareVisualRuleCandidate(
      {
        enabled: true,
        scope: { kind: 'global' },
        rule_type: 'DOMAIN-SUFFIX',
        value: 'example.com',
        policy: 'DIRECT',
        no_resolve: false,
        note: exact120,
      },
      [],
    )
    expect(okNote.error).toBeUndefined()
    expect(Array.from(okNote.rule!.note)).toHaveLength(120)

    const over120 = prepareVisualRuleCandidate(
      {
        enabled: true,
        scope: { kind: 'global' },
        rule_type: 'DOMAIN-SUFFIX',
        value: 'example.com',
        policy: 'DIRECT',
        no_resolve: false,
        note: `${exact120}超`,
      },
      [],
    )
    expect(over120.error).toMatchObject({ field: 'note' })

    expect(
      prepareVisualRuleCandidate(
        {
          enabled: true,
          scope: { kind: 'global' },
          rule_type: 'IP-CIDR',
          value: 'not-a-cidr',
          policy: 'DIRECT',
          no_resolve: true,
          note: '',
        },
        [],
      ).error?.message,
    ).toContain('IP-CIDR')

    expect(
      prepareVisualRuleCandidate(
        {
          enabled: true,
          scope: { kind: 'global' },
          rule_type: 'DOMAIN-REGEX',
          value: '[unclosed',
          policy: 'DIRECT',
          no_resolve: false,
          note: '',
        },
        [],
      ).error?.message,
    ).toContain('无效的正则表达式')

    const existing: VisualRule[] = [
      {
        id: 'vr1',
        enabled: true,
        scope: { kind: 'global' },
        rule_type: 'DOMAIN-SUFFIX',
        value: 'example.com',
        policy: 'DIRECT',
        no_resolve: false,
        note: '',
        position: 'prepend',
      },
    ]
    const dup = prepareVisualRuleCandidate(
      {
        enabled: true,
        scope: { kind: 'global' },
        rule_type: 'DOMAIN-SUFFIX',
        value: 'EXAMPLE.COM',
        policy: 'REJECT',
        no_resolve: false,
        note: '',
      },
      existing,
    )
    expect(dup.error?.field).toBe('value')

    // Different scope is allowed
    const profileScoped = prepareVisualRuleCandidate(
      {
        enabled: true,
        scope: { kind: 'profile', profile_id: 'p1' },
        rule_type: 'DOMAIN-SUFFIX',
        value: 'example.com',
        policy: 'REJECT',
        no_resolve: false,
        note: '',
      },
      existing,
    )
    expect(profileScoped.error).toBeUndefined()
  })
})

describe('parseBatchVisualRules multi-line import', () => {
  it('parses domains, URLs, IP/CIDR, ASN, wildcards, and standard rules while reporting duplicates and invalid lines', () => {
    const existing: VisualRule[] = [
      {
        id: 'vr1',
        enabled: true,
        scope: { kind: 'global' },
        rule_type: 'DOMAIN-SUFFIX',
        value: 'existing.example.com',
        policy: 'DIRECT',
        no_resolve: false,
        note: '',
        position: 'prepend',
      },
    ]

    const input = [
      '# comment line',
      '',
      'openai.com',
      'https://claude.ai/chat?tab=1',
      '192.168.0.0/16',
      '8.8.8.8',
      '2001:db8::/32',
      'AS13335',
      '*.cdn.example.net',
      '- DOMAIN-KEYWORD,adservice,REJECT',
      'IP-CIDR,1.1.1.0/24,DIRECT,no-resolve',
      'existing.example.com',
      'openai.com',
      'MATCH,DIRECT',
      'not a valid rule line',
      'IP-CIDR,999.999.0.0/16,DIRECT',
    ].join('\n')

    const parsed = parseBatchVisualRules(input, {
      defaultPolicy: '节点选择',
      scope: { kind: 'global' },
      position: 'before_match',
      existingRules: existing,
    })

    expect(parsed.items.map((i) => [i.rule.rule_type, i.rule.value, i.rule.policy, i.rule.no_resolve, i.rule.position])).toEqual([
      ['DOMAIN-SUFFIX', 'openai.com', '节点选择', false, 'before_match'],
      ['DOMAIN-SUFFIX', 'claude.ai', '节点选择', false, 'before_match'],
      ['IP-CIDR', '192.168.0.0/16', '节点选择', true, 'before_match'],
      ['IP-CIDR', '8.8.8.8/32', '节点选择', true, 'before_match'],
      ['IP-CIDR6', '2001:db8::/32', '节点选择', true, 'before_match'],
      ['IP-ASN', '13335', '节点选择', true, 'before_match'],
      ['DOMAIN-WILDCARD', '*.cdn.example.net', '节点选择', false, 'before_match'],
      ['DOMAIN-KEYWORD', 'adservice', 'REJECT', false, 'before_match'],
      ['IP-CIDR', '1.1.1.0/24', 'DIRECT', true, 'before_match'],
    ])

    expect(parsed.duplicates).toHaveLength(2)
    expect(parsed.duplicates.map((d) => d.lineNumber)).toEqual([12, 13])
    expect(parsed.invalid).toHaveLength(3)
    expect(parsed.invalid.map((inv) => inv.lineNumber)).toEqual([14, 15, 16])
  })
})

describe('findDuplicateVisualRule (R10)', () => {
  const rule = (id: string, patch: Partial<VisualRule> = {}): VisualRule => ({
    id,
    enabled: true,
    scope: { kind: 'global' },
    rule_type: 'DOMAIN-SUFFIX',
    value: 'example.com',
    policy: 'DIRECT',
    no_resolve: false,
    note: '',
    ...patch,
  })
  const inProfile = (profile_id: string) => ({ scope: { kind: 'profile', profile_id } }) as Partial<VisualRule>

  it('checks the global rules and the current profile, own scope first', () => {
    const rules = [rule('g'), rule('p', inProfile('p1')), rule('other', inProfile('p2'))]
    expect(findDuplicateVisualRule(rules, rule(''), 'p1')?.id).toBe('g')
    expect(findDuplicateVisualRule(rules, rule('', inProfile('p1')), 'p1')?.id).toBe('p')
    expect(findDuplicateVisualRule(rules.slice(1), rule(''), 'p1')?.id).toBe('p')
    expect(findDuplicateVisualRule(rules.slice(0, 1), rule('', inProfile('p1')), 'p1')?.id).toBe('g')
    // Rules of a profile that is not in use do not touch this traffic.
    expect(findDuplicateVisualRule(rules.slice(2), rule(''), 'p1')).toBeNull()
  })
})
