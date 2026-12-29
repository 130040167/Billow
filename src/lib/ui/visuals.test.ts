import { describe, expect, it } from 'vitest'
import { groupVisual, hostVisual, nodeVisual, ruleTone, withoutFlag } from './visuals'

describe('group, node and host marks', () => {
  it('reads a group by service, purpose, region and type, in that order', () => {
    expect(groupVisual('🤖 OpenAI', 'select').brand).toBe('openai')
    expect(groupVisual('YouTube', 'select')).toMatchObject({ brand: 'youtube', tone: 'pink' })
    expect(groupVisual('流媒体', 'select')).toMatchObject({ brand: null, glyph: 'play' })
    expect(groupVisual('漏网之鱼', 'select').glyph).toBe('filter')
    expect(groupVisual('香港节点', 'url-test').region).toBe('HK')
    expect(groupVisual('自动选择', 'url-test')).toMatchObject({ glyph: 'url-test', region: null, brand: null })
    expect(groupVisual('节点选择', 'select')).toMatchObject({ glyph: 'route', tone: 'accent' })
  })

  it('does not mistake words that merely contain a brand', () => {
    for (const name of ['Applied', 'Streaming Media', 'Proxies', 'Mainland']) expect(groupVisual(name).brand, name).toBeNull()
    expect(groupVisual('Mainland').tone).toBe('accent')
  })

  it('gives servers a flag, built-in policies a sign and the rest a globe', () => {
    expect(nodeVisual('🇯🇵 Tokyo 01')).toEqual({ region: 'JP' })
    expect(nodeVisual('DIRECT')).toMatchObject({ region: null, tone: 'good' })
    expect(nodeVisual('reject')).toMatchObject({ region: null, tone: 'poor' })
    expect(nodeVisual('constructor')).toMatchObject({ region: null, glyph: 'globe' })
  })

  it('drops only a leading flag that the mark already shows', () => {
    expect(withoutFlag('🇭🇰 香港 01')).toBe('香港 01')
    expect(withoutFlag('香港 🇭🇰 01')).toBe('香港 🇭🇰 01')
    expect(withoutFlag('🇭🇰')).toBe('🇭🇰')
    expect(withoutFlag('🇧🇷 Brazil 01')).toBe('🇧🇷 Brazil 01')
  })

  it('names a host by its service or site, never by an address digit', () => {
    expect(hostVisual('i.ytimg.com').brand).toBe('youtube')
    expect(hostVisual('pbs.twimg.com').brand).toBe('x')
    expect(hostVisual('notgoogle.example.com')).toMatchObject({ brand: null, letter: 'E' })
    expect(hostVisual('www.example.com.cn').letter).toBe('E')
    expect(hostVisual('registry.npmjs.org').letter).toBe('N')
    expect(hostVisual('1.1.1.1')).toMatchObject({ brand: null, letter: '#' })
    expect(hostVisual('2606:4700::1111').letter).toBe('#')
    expect(hostVisual('').letter).toBe('#')
  })

  it('colours rule types by what they look at', () => {
    expect(['DOMAIN-SUFFIX', 'RULE-SET', 'GEOIP', 'IP-CIDR6', 'PROCESS-NAME', 'AND', 'MATCH'].map(ruleTone))
      .toEqual(['accent', 'violet', 'cyan', 'cyan', 'amber', 'pink', 'neutral'])
  })
})
