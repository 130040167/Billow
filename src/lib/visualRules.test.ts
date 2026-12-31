import { afterEach, describe, expect, it } from 'vitest'
import { createDemoBackend } from './demo'
import { applyLocale } from './i18n'
import { VISUAL_RULE_TYPES, type VisualRule } from './types'
import {
  analyzeVisualRuleInput,
  buildRulePrefill,
  buildLocalVisualRulesPreview,
  findDuplicateVisualRule,
  getVisualRuleGroups,
  getVisualRulePolicyTone,
  getVisualRuleTypeMeta,
  parseBatchVisualRules,
  prepareVisualRuleCandidate,
  splitVisualRulesPreview,
  VISUAL_RULE_MAX_NOTE_LENGTH,
} from './visualRules'

afterEach(() => {
  applyLocale('zh-CN')
})

describe('visualRules metadata & grouping', () => {
  it('covers all 16 VisualRuleType values across scenario groups with localized descriptions', () => {
    const groups = getVisualRuleGroups()
    expect(groups.map((g) => g.id)).toEqual(['domain', 'ip_geo', 'app_net', 'ruleset'])

    const allTypes = groups.flatMap((g) => g.types.map((t) => t.type))
    expect(allTypes).toHaveLength(VISUAL_RULE_TYPES.length)
    expect(new Set(allTypes)).toEqual(new Set(VISUAL_RULE_TYPES))

    expect(getVisualRuleTypeMeta('DOMAIN-SUFFIX').description).toBe('匹配主域名及全部子域名')
    // Hints name the type in config syntax, not by a translated name.
    expect(analyzeVisualRuleInput('DOMAIN', '10.0.0.1')).toMatchObject({
      reason: '检测到 IPv4 地址，建议切换为「IP-CIDR」：10.0.0.1/32',
      actionLabel: '改为 IP-CIDR',
    })

    // English descriptions contain zero CJK
    applyLocale('en')
    for (const group of getVisualRuleGroups()) {
      expect(group.label).not.toMatch(/[\u3400-\u9fff]/)
      for (const meta of group.types) {
        expect(meta.description).not.toMatch(/[\u3400-\u9fff]/)
      }
    }
    expect(getVisualRuleTypeMeta('DOMAIN-SUFFIX').description).toBe('Matches the domain and all subdomains')
    expect(analyzeVisualRuleInput('DOMAIN', '10.0.0.1')?.actionLabel).toBe('Use IP-CIDR')
  })

  it('computes semantic policy tones cleanly', () => {
    expect(getVisualRulePolicyTone('DIRECT')).toBe('direct')
    expect(getVisualRulePolicyTone('REJECT')).toBe('reject')
    expect(getVisualRulePolicyTone('REJECT-DROP')).toBe('reject')
    expect(getVisualRulePolicyTone('PASS')).toBe('neutral')
    expect(getVisualRulePolicyTone('节点选择')).toBe('proxy')
    expect(getVisualRulePolicyTone('MissingGroup', true)).toBe('warn')
  })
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

  it('suggests IP-CIDR, IP-CIDR6, IP-ASN, wildcard, and standard rule line splits', () => {
    expect(analyzeVisualRuleInput('DOMAIN-SUFFIX', '192.168.1.10')).toMatchObject({
      kind: 'ipv4',
      suggestedType: 'IP-CIDR',
      suggestedValue: '192.168.1.10/32',
      suggestedNoResolve: true,
    })

    expect(analyzeVisualRuleInput('IP-CIDR', '10.0.0.1')).toMatchObject({
      kind: 'ipv4',
      suggestedType: 'IP-CIDR',
      suggestedValue: '10.0.0.1/32',
    })

    expect(analyzeVisualRuleInput('DOMAIN-SUFFIX', '2001:db8::/32')).toMatchObject({
      kind: 'ipv6',
      suggestedType: 'IP-CIDR6',
      suggestedValue: '2001:db8::/32',
    })

    expect(analyzeVisualRuleInput('DOMAIN-SUFFIX', 'AS13335')).toMatchObject({
      kind: 'asn',
      suggestedType: 'IP-ASN',
      suggestedValue: '13335',
    })

    expect(analyzeVisualRuleInput('IP-ASN', 'as15169')).toMatchObject({
      kind: 'asn',
      suggestedType: 'IP-ASN',
      suggestedValue: '15169',
    })

    expect(analyzeVisualRuleInput('DOMAIN-SUFFIX', '*.example.com')).toMatchObject({
      kind: 'wildcard',
      suggestedType: 'DOMAIN-SUFFIX',
      suggestedValue: 'example.com',
    })

    expect(analyzeVisualRuleInput('DOMAIN', '*.example.com')).toMatchObject({
      kind: 'wildcard',
      suggestedType: 'DOMAIN-WILDCARD',
      suggestedValue: '*.example.com',
    })

    expect(analyzeVisualRuleInput('DOMAIN-SUFFIX', '- DOMAIN-KEYWORD,adservice,REJECT')).toMatchObject({
      kind: 'standard-line',
      suggestedType: 'DOMAIN-KEYWORD',
      suggestedValue: 'adservice',
      suggestedPolicy: 'REJECT',
    })

    expect(analyzeVisualRuleInput('DOMAIN-SUFFIX', 'openai.com')).toBeNull()
  })
})

describe('prepareVisualRuleCandidate backend-aligned validation', () => {
  it('normalizes valid URLs, bare IPs, ASNs, ports, and builtin policies', () => {
    const urlRule = prepareVisualRuleCandidate(
      {
        enabled: true,
        scope: { kind: 'global' },
        rule_type: 'DOMAIN-SUFFIX',
        value: 'https://OpenAI.com/v1',
        policy: 'direct',
        no_resolve: true,
        note: '  AI\u0007 note  ',
      },
      [],
    )
    expect(urlRule.error).toBeUndefined()
    expect(urlRule.rule).toMatchObject({
      rule_type: 'DOMAIN-SUFFIX',
      value: 'openai.com',
      policy: 'DIRECT',
      no_resolve: false,
      note: 'AI note',
      position: 'prepend',
    })

    const ipRule = prepareVisualRuleCandidate(
      {
        enabled: true,
        scope: { kind: 'global' },
        rule_type: 'IP-CIDR',
        value: '192.168.1.9',
        policy: 'DIRECT',
        no_resolve: true,
        note: '',
      },
      [],
    )
    expect(ipRule.rule?.value).toBe('192.168.1.9/32')

    const asnRule = prepareVisualRuleCandidate(
      {
        enabled: true,
        scope: { kind: 'global' },
        rule_type: 'IP-ASN',
        value: 'AS13335',
        policy: 'DIRECT',
        no_resolve: true,
        note: '',
      },
      [],
    )
    expect(asnRule.rule?.value).toBe('13335')

    const portRule = prepareVisualRuleCandidate(
      {
        enabled: true,
        scope: { kind: 'global' },
        rule_type: 'DST-PORT',
        value: '80 / 443 / 8000-8080',
        policy: 'DIRECT',
        no_resolve: false,
        note: '',
      },
      [],
    )
    expect(portRule.rule?.value).toBe('80/443/8000-8080')
  })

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

describe('preview splitting & profile-before-global ordering', () => {
  it('splits backend preview into prepend and before_match sections and matches demo backend ordering', async () => {
    const backend = createDemoBackend()
    const rules: VisualRule[] = [
      {
        id: 'g1',
        enabled: true,
        scope: { kind: 'global' },
        rule_type: 'DOMAIN-SUFFIX',
        value: 'global-first.example',
        policy: 'DIRECT',
        no_resolve: false,
        note: '',
        position: 'prepend',
      },
      {
        id: 'p1-bm',
        enabled: true,
        scope: { kind: 'profile', profile_id: 'p1' },
        rule_type: 'DOMAIN-SUFFIX',
        value: 'profile-fallback.example',
        policy: 'DIRECT',
        no_resolve: false,
        note: '',
        position: 'before_match',
      },
      {
        id: 'p1-pre',
        enabled: true,
        scope: { kind: 'profile', profile_id: 'p1' },
        rule_type: 'DOMAIN-SUFFIX',
        value: 'profile-first.example',
        policy: 'DIRECT',
        no_resolve: false,
        note: '',
        position: 'prepend',
      },
      {
        id: 'g-bm',
        enabled: true,
        scope: { kind: 'global' },
        rule_type: 'DOMAIN-SUFFIX',
        value: 'global-fallback.example',
        policy: 'DIRECT',
        no_resolve: false,
        note: '',
        position: 'before_match',
      },
    ]

    const demoPreview = await backend.previewVisualRules('p1', rules)
    expect(demoPreview.lines).toEqual([
      'DOMAIN-SUFFIX,profile-fallback.example,DIRECT',
      'DOMAIN-SUFFIX,profile-first.example,DIRECT',
      'DOMAIN-SUFFIX,global-first.example,DIRECT',
      'DOMAIN-SUFFIX,global-fallback.example,DIRECT',
    ])
    expect(demoPreview.before_match_lines).toEqual([
      'DOMAIN-SUFFIX,profile-fallback.example,DIRECT',
      'DOMAIN-SUFFIX,global-fallback.example,DIRECT',
    ])

    const split = splitVisualRulesPreview(demoPreview)
    expect(split.prependLines).toEqual([
      'DOMAIN-SUFFIX,profile-first.example,DIRECT',
      'DOMAIN-SUFFIX,global-first.example,DIRECT',
    ])
    expect(split.beforeMatchLines).toEqual([
      'DOMAIN-SUFFIX,profile-fallback.example,DIRECT',
      'DOMAIN-SUFFIX,global-fallback.example,DIRECT',
    ])

    const local = buildLocalVisualRulesPreview(rules, 'p1')
    expect(local).toEqual(split)
  })
})

describe('buildRulePrefill', () => {
  it('prefers the host, then the address with its mask, then the process', () => {
    const all = { host: 'api.example.com', ip: '1.2.3.4', process: 'curl' }
    expect(buildRulePrefill(all, 'PROXY')).toMatchObject({ rule_type: 'DOMAIN-SUFFIX', value: 'api.example.com', no_resolve: false })
    expect(buildRulePrefill({ ...all, host: '' }, 'PROXY')).toMatchObject({ rule_type: 'IP-CIDR', value: '1.2.3.4/32', no_resolve: true })
    expect(buildRulePrefill({ ip: 'fd00::1' }, null)).toMatchObject({ rule_type: 'IP-CIDR6', value: 'fd00::1/128' })
    expect(buildRulePrefill({ ip: '10.0.0.0/8' }, null).value).toBe('10.0.0.0/8')
    expect(buildRulePrefill({ process: 'curl' }, null)).toMatchObject({ rule_type: 'PROCESS-NAME', value: 'curl', no_resolve: false })
  })

  it('proposes the opposite of the policy in effect', () => {
    const policy = (current: string | null, group: string | null = '节点选择') => buildRulePrefill({ host: 'a.com', policy: current }, group).policy
    expect(policy('DIRECT')).toBe('节点选择')
    expect(policy('流媒体')).toBe('DIRECT')
    for (const blocked of ['REJECT', 'REJECT-DROP', null]) expect(policy(blocked), String(blocked)).toBe('节点选择')
    expect(policy('DIRECT', null)).toBe('DIRECT')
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

  it('ignores disabled rules, the edited rule and other types', () => {
    expect(findDuplicateVisualRule([rule('g', { enabled: false })], rule(''), 'p1')).toBeNull()
    expect(findDuplicateVisualRule([rule('g')], rule('g'), 'p1', 'g')).toBeNull()
    expect(findDuplicateVisualRule([rule('g', { rule_type: 'DOMAIN' })], rule(''), 'p1')).toBeNull()
  })

  it.each([
    ['DOMAIN-SUFFIX', '+.Example.com', 'example.com.'],
    ['IP-CIDR', '10.1.2.3/8', '10.0.0.0/8'],
    ['IP-CIDR', '1.1.1.1', '1.1.1.1/32'],
    ['IP-CIDR6', '2001:DB8:0:0::1/32', '2001:db8::/32'],
    ['IP-ASN', 'AS13335', '13335'],
  ] as const)('sees %s %s and %s as the same value', (rule_type, stored, typed) => {
    expect(findDuplicateVisualRule([rule('g', { rule_type, value: stored })], rule('', { rule_type, value: typed }), null)?.id).toBe('g')
  })

  it('keeps different networks apart', () => {
    const stored = [rule('g', { rule_type: 'IP-CIDR', value: '10.0.0.0/8' })]
    expect(findDuplicateVisualRule(stored, rule('', { rule_type: 'IP-CIDR', value: '10.0.0.0/9' }), null)).toBeNull()
    expect(findDuplicateVisualRule(stored, rule('', { rule_type: 'IP-CIDR', value: '11.0.0.0/8' }), null)).toBeNull()
  })

  it('names the existing rule when saving would repeat it', () => {
    const result = prepareVisualRuleCandidate(rule(''), [rule('g')])
    expect(result).toMatchObject({ error: { field: 'value', duplicateId: 'g' } })
  })
})
