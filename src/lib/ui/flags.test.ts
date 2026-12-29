import { describe, expect, it } from 'vitest'
import { mount } from '@vue/test-utils'
import FlagText from '../../components/FlagText.vue'
import { countryCodeToFlag, flagAssetUrl, splitFlagSegments } from './flags'

describe('flag emoji rendering helpers', () => {
  it('maps ISO alpha-2 codes to regional-indicator emoji', () => {
    expect(countryCodeToFlag('SG')).toBe('🇸🇬')
    expect(countryCodeToFlag('jp')).toBe('')
  })

  it('resolves bundled 4x3 flag assets without a network request', () => {
    for (const code of ['hk', 'sg', 'jp', 'us']) {
      expect(flagAssetUrl(code)).toMatch(/^data:image\/svg\+xml|\.svg/)
    }
    expect(flagAssetUrl('zz')).toBeNull()
  })

  it('splits flag emoji from surrounding node name text', () => {
    expect(splitFlagSegments('【AAA】🇭🇰 香港 | 🇸🇬 新加坡')).toEqual([
      { type: 'text', text: '【AAA】' },
      { type: 'flag', code: 'hk', text: '🇭🇰' },
      { type: 'text', text: ' 香港 | ' },
      { type: 'flag', code: 'sg', text: '🇸🇬' },
      { type: 'text', text: ' 新加坡' },
    ])
  })

  it('keeps unsupported regional-indicator pairs as plain text', () => {
    expect(splitFlagSegments('x 🇦🇦 y')).toEqual([
      { type: 'text', text: 'x 🇦🇦 y' },
    ])
  })

  it('renders vector flag images while preserving the emoji text and label', () => {
    const wrapper = mount(FlagText, { props: { text: '🇸🇬 新加坡 01' } })
    expect(wrapper.element.textContent).toBe('🇸🇬 新加坡 01')
    expect(wrapper.get('.flag-emoji').attributes('aria-label')).toBe('🇸🇬')
    expect(wrapper.get('.flag-emoji-image').attributes('src')).toMatch(
      /^data:image\/svg\+xml|\.svg/,
    )
    expect(wrapper.text()).toContain('新加坡 01')
  })
})