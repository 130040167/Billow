import { flushPromises, mount } from '@vue/test-utils'
import { afterEach, describe, expect, it } from 'vitest'
import { defineComponent, h, ref } from 'vue'
import PageHeader, { type PageTab } from './PageHeader.vue'

const TABS: PageTab[] = [
  { id: 'connections', label: '连接', count: 14 },
  { id: 'logs', label: '日志', alert: '有错误' },
  { id: 'traffic', label: '流量统计' },
]

afterEach(() => {
  document.body.innerHTML = ''
})

/** Owns the tab like a page does; `allow` stands in for a leave guard. */
function mountPage(start: string, allow: (id: string) => boolean = () => true) {
  const tab = ref(start)
  const wrapper = mount(
    defineComponent(() => () =>
      h(PageHeader, {
        title: '活动',
        tabs: TABS,
        tab: tab.value,
        panelId: 'activity-panel',
        'onUpdate:tab': (id: string) => {
          if (allow(id)) tab.value = id
        },
      })),
    { attachTo: document.body },
  )
  const tabs = () => wrapper.findAll<HTMLButtonElement>('[role="tab"]')
  return { wrapper, tab, tabs, focused: () => document.activeElement?.getAttribute('data-tab') }
}

describe('PageHeader', () => {
  it('names the page and exposes the tabs with one tab stop', () => {
    const { wrapper, tabs } = mountPage('logs')
    expect(wrapper.get('h1').text()).toBe('活动')
    expect(wrapper.get('[role="tablist"]').attributes('aria-label')).toBe('活动')
    expect(tabs().map((item) => item.attributes('aria-selected'))).toEqual(['false', 'true', 'false'])
    expect(tabs().map((item) => item.attributes('tabindex'))).toEqual(['-1', '0', '-1'])
    expect(tabs()[1]!.attributes('aria-controls')).toBe('activity-panel')
    expect(tabs()[1]!.attributes('id')).toBe('activity-panel-tab-logs')
  })

  it('shows a count and says what an attention dot means', () => {
    const { tabs } = mountPage('connections')
    expect(tabs()[0]!.get('.page-header-tab-count').text()).toBe('14')
    expect(tabs()[1]!.find('.page-header-tab-alert').attributes('aria-hidden')).toBe('true')
    expect(tabs()[1]!.text()).toContain('有错误')
    expect(tabs()[2]!.find('.page-header-tab-alert').exists()).toBe(false)
  })

  it('names the tab buttons by id unless a tab brings its own test id', () => {
    const wrapper = mount(PageHeader, {
      props: { title: '规则', tab: 'running', tabs: [{ id: 'running', label: '生效规则', testId: 'rules-tab-running' }, { id: 'sets', label: '规则集' }] },
    })
    expect(wrapper.findAll('[role="tab"]').map((item) => item.attributes('data-testid'))).toEqual(['rules-tab-running', 'page-tab-sets'])
  })

  it('switches with a click, the arrow keys, Home and End', async () => {
    const { tab, tabs, focused } = mountPage('connections')
    await tabs()[1]!.trigger('click')
    expect(tab.value).toBe('logs')
    for (const [key, expected] of [
      ['ArrowRight', 'traffic'],
      ['ArrowRight', 'connections'],
      ['ArrowLeft', 'traffic'],
      ['Home', 'connections'],
      ['End', 'traffic'],
    ] as const) {
      await tabs().find((item) => item.attributes('aria-selected') === 'true')!.trigger('keydown', { key })
      expect(tab.value, key).toBe(expected)
      expect(focused(), key).toBe(expected)
    }
  })

  it('stays on the current tab when the page refuses to leave it', async () => {
    const { tab, tabs } = mountPage('connections', () => false)
    await tabs()[2]!.trigger('click')
    expect(tab.value).toBe('connections')
    expect(tabs()[0]!.attributes('aria-selected')).toBe('true')
  })

  it('keeps a tab stop for an unknown selection and shows no bar for a single tab', () => {
    const unknown = mount(PageHeader, { props: { title: '规则', tabs: TABS, tab: 'gone' } })
    expect(unknown.findAll('[role="tab"]').map((item) => item.attributes('tabindex'))).toEqual(['0', '-1', '-1'])
    const single = mount(PageHeader, { props: { title: '规则', tabs: TABS.slice(0, 1), tab: 'connections' } })
    expect(single.find('[role="tablist"]').exists()).toBe(false)
  })

  it('searches, clears and answers the page search shortcut', async () => {
    const wrapper = mount(PageHeader, {
      attachTo: document.body,
      props: {
        title: '规则',
        search: 'abc',
        searchLabel: '搜索规则',
        searchCount: '2 / 8',
        'onUpdate:search': (value: string) => wrapper.setProps({ search: value }),
      },
    })
    const input = wrapper.get<HTMLInputElement>('input[data-page-search]')
    expect(input.attributes('aria-label')).toBe('搜索规则')
    expect(wrapper.get('.page-header-count').text()).toBe('2 / 8')
    await input.setValue('example')
    expect(wrapper.props('search')).toBe('example')
    await wrapper.get('button[aria-label="清除搜索"]').trigger('click')
    await flushPromises()
    expect(wrapper.props('search')).toBe('')
    expect(document.activeElement).toBe(input.element)
    expect(wrapper.find('button[aria-label="清除搜索"]').exists()).toBe(false)
    expect(mount(PageHeader, { props: { title: '首页' } }).find('input').exists()).toBe(false)
  })

  it('hands its title and actions to the phone back bar and takes them back without one', async () => {
    const host = document.createElement('div')
    document.body.appendChild(host)
    const shown = ref(true)
    const wrapper = mount(PageHeader, {
      attachTo: document.body,
      props: { title: '规则' },
      slots: { actions: '<button id="add">新建</button>' },
      global: { provide: { mobileBackBar: shown, mobileBackActions: ref(host) } },
    })
    await flushPromises()
    expect(wrapper.get('h1').classes()).toContain('sr-only')
    expect(host.querySelector('#add')).not.toBeNull()

    shown.value = false
    await flushPromises()
    expect(wrapper.get('h1').classes()).not.toContain('sr-only')
    expect(host.querySelector('#add')).toBeNull()
    expect(wrapper.element.querySelector('#add')).not.toBeNull()
  })
})
