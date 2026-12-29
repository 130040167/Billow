import { mount } from '@vue/test-utils'
import { describe, expect, it } from 'vitest'
import ToolResult from './ToolResult.vue'

describe('ToolResult', () => {
  it('lets only the front of a long address shrink, so its end and the time stay readable', () => {
    const address = '2001:db8:85a3:1234:5678:8a2e:370:7334'
    const wrapper = mount(ToolResult, { props: { recent: { text: `${address} · 5 分钟前`, address, tag: null } } })
    expect(wrapper.text()).toBe(`${address} · 5 分钟前`)
    expect(wrapper.attributes('title')).toBe(address)
    const [head, tail, time] = wrapper.findAll('.tool-result > span')
    expect(head!.classes()).toContain('tool-result-head')
    expect(tail!.text()).toBe('70:7334')
    expect(time!.text()).toBe('· 5 分钟前')
  })

  it('shows short addresses and other results as they are', () => {
    for (const recent of [
      { text: '1.2.3.4 · 刚刚', address: '1.2.3.4', tag: null },
      { text: '7/9 可用 · 5 分钟前', tag: null },
    ]) {
      const wrapper = mount(ToolResult, { props: { recent } })
      expect(wrapper.text()).toBe(recent.text)
      expect(wrapper.find('.tool-result-head').exists()).toBe(false)
    }
  })
})
