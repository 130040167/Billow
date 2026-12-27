import { flushPromises, mount } from '@vue/test-utils'
import { afterEach, describe, expect, it } from 'vitest'
import SelectField from './SelectField.vue'

afterEach(() => {
  document.body.innerHTML = ''
})

describe('SelectField', () => {
  it.each([false, true])('preserves distinguishing node numbers and full values during search (sheet %s)', async (sheet) => {
    const options = Array.from({ length: 12 }, (_, index) => ({
      value: 'node-' + index,
      label: '东京 · 用于测试长名称的相同前缀线路 - JP ' + String(index).padStart(2, '0'),
    }))
    const wrapper = mount(SelectField, {
      props: { modelValue: 'node-2', options, label: '绑定节点', nodeNames: true, sheet },
      attachTo: document.body,
    })
    const trigger = wrapper.get('button')
    expect(trigger.attributes('aria-label')).toContain(options[2]!.label)
    expect(trigger.get('.node-name-tail').text()).toContain('02')
    await trigger.trigger('click')
    await flushPromises()
    const search = document.querySelector<HTMLInputElement>('input[role="combobox"]')!
    search.value = 'JP 11'
    search.dispatchEvent(new Event('input'))
    await flushPromises()
    const match = document.querySelector<HTMLElement>('[role="option"]')!
    expect(match.textContent).toBe(options[11]!.label)
    expect(match.querySelector('mark')?.textContent).toBe('JP 11')
    search.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true, isComposing: true }))
    expect(wrapper.emitted('update:modelValue')).toBeUndefined()
    search.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true }))
    expect(wrapper.emitted('update:modelValue')).toEqual([['node-11']])
    wrapper.unmount()
  })

  it('finds options by hidden keywords without rendering them', async () => {
    const options = [
      { value: 'DOMAIN-SUFFIX', label: 'DOMAIN-SUFFIX', keywords: 'domainsuffix 域名后缀' },
      ...Array.from({ length: 9 }, (_, i) => ({ value: `o${i}`, label: `Option ${i}` })),
    ]
    const wrapper = mount(SelectField, { props: { modelValue: 'o0', options, label: '类型' }, attachTo: document.body })
    await wrapper.get('button').trigger('click')
    await flushPromises()
    expect(document.body.textContent).not.toContain('域名后缀')

    const search = document.querySelector<HTMLInputElement>('[data-testid="select-search"]')!
    for (const term of ['域名后缀', 'DomainSuffix']) {
      search.value = term
      search.dispatchEvent(new Event('input'))
      await flushPromises()
      const found = [...document.querySelectorAll<HTMLElement>('[role="option"]')]
      expect(found.map((el) => el.dataset.optionValue)).toEqual(['DOMAIN-SUFFIX'])
    }
    wrapper.unmount()
  })
})
