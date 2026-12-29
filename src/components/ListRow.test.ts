import { mount } from '@vue/test-utils'
import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'
import { describe, expect, it } from 'vitest'
import GroupedList from './GroupedList.vue'
import ListRow from './ListRow.vue'

describe('ListRow', () => {
  it('renders a plain fact without a button', async () => {
    const wrapper = mount(ListRow, { props: { title: '订阅余量', subtitle: '共 200 GB', value: '113.6 GB', icon: 'layers' } })
    expect(wrapper.find('button').exists()).toBe(false)
    expect(wrapper.get('.list-row-title').text()).toBe('订阅余量')
    expect(wrapper.get('.list-row-subtitle').text()).toBe('共 200 GB')
    expect(wrapper.get('.list-row-value').text()).toBe('113.6 GB')
    expect(wrapper.get('.list-row-icon').attributes('aria-hidden')).toBe('true')
    await wrapper.trigger('click')
    expect(wrapper.emitted('click')).toBeUndefined()
  })

  it('uses a native button when actionable, so Enter and Space work, with a chevron only for navigation', async () => {
    const nav = mount(ListRow, { props: { title: '自动选择', nav: true } })
    expect(nav.get('button').attributes('type')).toBe('button')
    expect(nav.find('.list-row-chevron').exists()).toBe(true)
    await nav.get('button').trigger('click')
    expect(nav.emitted('click')).toHaveLength(1)
    const clickable = mount(ListRow, { props: { title: '自动选择', clickable: true } })
    expect(clickable.find('.list-row-chevron').exists()).toBe(false)
  })

  it('marks the current choice with more than color', () => {
    const wrapper = mount(ListRow, { props: { title: '香港 01', clickable: true, selected: true } })
    expect(wrapper.classes()).toContain('selected')
    expect(wrapper.get('button').attributes('aria-current')).toBe('true')
    expect(wrapper.find('.list-row-check').exists()).toBe(true)
    // The hover fill has to lose against the tint of the current choice.
    const css = readFileSync(resolve(process.cwd(), 'src/styles/components.css'), 'utf8')
    expect(css).toMatch(/\.list-row\.selected:has\(> button\.list-row-hit:is\(:hover, :active\):not\(:disabled\)\) \{\s*background: var\(--accent-soft\)/)
  })

  it('does nothing while disabled', async () => {
    const wrapper = mount(ListRow, { props: { title: '自动选择', nav: true, disabled: true } })
    expect(wrapper.get('button').attributes('disabled')).toBeDefined()
    await wrapper.get('button').trigger('click')
    expect(wrapper.emitted('click')).toBeUndefined()
    expect(mount(ListRow, { props: { title: '自动选择', disabled: true } }).get('.list-row-hit').attributes('aria-disabled')).toBe('true')
  })

  it('keeps actions outside the row button, so they never open the row', async () => {
    const wrapper = mount(ListRow, {
      props: { title: '流媒体', nav: true },
      slots: { reveal: '<button id="test">测速</button>', actions: '<button id="more">更多</button>' },
    })
    expect(wrapper.find('button button').exists()).toBe(false)
    await wrapper.get('#test').trigger('click')
    await wrapper.get('#more').trigger('click')
    expect(wrapper.emitted('click')).toBeUndefined()
    expect(wrapper.get('.list-row-reveal').find('#more').exists()).toBe(false)
  })

  it('hides revealed actions only where a pointer can hover', () => {
    const css = readFileSync(resolve(process.cwd(), 'src/styles/components.css'), 'utf8')
    const hidden = [...css.matchAll(/([^{}]*\.list-row-reveal[^{}]*)\{[^}]*opacity: 0/g)]
    expect(hidden).toHaveLength(1)
    expect(css).toMatch(/@media not all and \(hover: none\) \{\s*html:not\(\.compact\) \.list-row:not\(:hover, :focus-within\) \.list-row-reveal/)
  })
})

describe('GroupedList', () => {
  it('labels the group by its caption and shows the action and the note', () => {
    const wrapper = mount(GroupedList, {
      props: { title: '常用代理组', footnote: '最多 6 组' },
      slots: { default: '<div class="list-row">a</div>', action: '<button>测速</button>' },
    })
    expect(wrapper.attributes('aria-labelledby')).toBe(wrapper.get('h2').attributes('id'))
    expect(wrapper.get('h2').text()).toBe('常用代理组')
    expect(wrapper.get('.grouped-list-action').text()).toBe('测速')
    expect(wrapper.get('.grouped-list-foot').text()).toBe('最多 6 组')
    const plain = mount(GroupedList)
    expect(plain.find('header').exists()).toBe(false)
    expect(plain.attributes('aria-labelledby')).toBeUndefined()
  })
})
