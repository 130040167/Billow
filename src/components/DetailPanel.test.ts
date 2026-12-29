import { flushPromises, mount } from '@vue/test-utils'
import { afterEach, describe, expect, it } from 'vitest'
import DetailPanel from './DetailPanel.vue'
import Modal from './Modal.vue'

function button(id: string): HTMLButtonElement {
  const element = document.createElement('button')
  element.id = id
  document.body.appendChild(element)
  return element
}

function press(key: string, target: EventTarget = document.activeElement ?? document) {
  const event = new KeyboardEvent('keydown', { key, bubbles: true, cancelable: true })
  target.dispatchEvent(event)
  return event
}

function mountPanel(props: Record<string, unknown> = {}) {
  const wrapper = mount(DetailPanel, {
    attachTo: document.body,
    props: { title: 'www.youtube.com', subtitle: '2 分钟', open: false, onClose: () => wrapper.setProps({ open: false }), ...props },
    slots: { default: '<button id="inside">查看规则</button>', footer: '<button id="disconnect">断开</button>' },
  })
  return wrapper
}

afterEach(() => {
  document.body.innerHTML = ''
})

describe('DetailPanel beside the list', () => {
  it('opens as a labelled panel that leaves the list usable', async () => {
    const list = button('row')
    const wrapper = mountPanel()
    expect(document.querySelector('aside')).toBeNull()
    list.focus()
    await wrapper.setProps({ open: true })
    await flushPromises()
    const panel = document.querySelector<HTMLElement>('aside')!
    expect(document.getElementById(panel.getAttribute('aria-labelledby')!)!.textContent).toBe('www.youtube.com')
    expect(panel.textContent).toContain('断开')
    expect(document.activeElement).toBe(panel)
    expect(list.hasAttribute('inert')).toBe(false)
    expect(document.querySelector('[role="dialog"]')).toBeNull()
    wrapper.unmount()
  })

  it('closes on Escape and on its button and returns focus to the row', async () => {
    const row = button('row')
    const wrapper = mountPanel()
    for (const close of [() => press('Escape'), () => document.querySelector<HTMLElement>('[data-testid="detail-panel-close"]')!.click()]) {
      row.focus()
      await wrapper.setProps({ open: true })
      await flushPromises()
      document.getElementById('inside')!.focus()
      close()
      await flushPromises()
      expect(wrapper.props('open')).toBe(false)
      expect(document.activeElement).toBe(row)
    }
    expect(press('Escape').defaultPrevented).toBe(false)
    expect(wrapper.emitted('close')).toHaveLength(2)
    wrapper.unmount()
  })

  it('returns to the last row picked while it was open, or stays there when focus never left it', async () => {
    const first = button('first')
    const second = button('second')
    const wrapper = mountPanel()
    first.focus()
    await wrapper.setProps({ open: true })
    await flushPromises()
    second.focus()
    await wrapper.setProps({ title: 'api.github.com' })
    expect(document.activeElement).toBe(second)
    document.getElementById('inside')!.focus()
    press('Escape')
    await flushPromises()
    expect(document.activeElement).toBe(second)

    await wrapper.setProps({ open: true })
    await flushPromises()
    first.focus()
    press('Escape')
    await flushPromises()
    expect(document.activeElement).toBe(first)
    wrapper.unmount()
  })

  it('asks the page for a target when the row has scrolled out of a virtual list', async () => {
    const row = button('row')
    const list = button('list')
    const wrapper = mountPanel({ returnFocus: () => list })
    row.focus()
    await wrapper.setProps({ open: true })
    await flushPromises()
    row.remove()
    press('Escape')
    await flushPromises()
    expect(document.activeElement).toBe(list)
    wrapper.unmount()
  })

  it('leaves Escape to a dialog on top and to whoever handled it first', async () => {
    const wrapper = mountPanel({ open: true })
    await flushPromises()
    const dialog = mount(Modal, { attachTo: document.body, props: { title: '断开连接' } })
    await flushPromises()
    press('Escape')
    expect(dialog.emitted('close')).toHaveLength(1)
    expect(wrapper.emitted('close')).toBeUndefined()
    dialog.unmount()

    const inside = document.getElementById('inside')!
    inside.addEventListener('keydown', (event) => event.preventDefault())
    press('Escape', inside)
    expect(wrapper.emitted('close')).toBeUndefined()
    wrapper.unmount()
  })

  it('restores focus when the page removes it', async () => {
    const row = button('row')
    row.focus()
    const wrapper = mountPanel({ open: true })
    await flushPromises()
    wrapper.unmount()
    await flushPromises()
    expect(document.activeElement).toBe(row)
  })
})

describe('DetailPanel on phones', () => {
  it('opens as a bottom sheet with the same content, closes on Escape and returns focus', async () => {
    const row = button('row')
    const wrapper = mountPanel({ compact: true })
    row.focus()
    await wrapper.setProps({ open: true })
    await flushPromises()
    const sheet = document.querySelector<HTMLElement>('[role="dialog"]')!
    expect(sheet.classList.contains('detent-medium')).toBe(true)
    expect(sheet.querySelector('.modal-foot')!.textContent).toContain('断开')
    expect(document.querySelector('aside')).toBeNull()
    press('Escape')
    await flushPromises()
    expect(wrapper.emitted('close')).toHaveLength(1)
    expect(document.activeElement).toBe(row)
    wrapper.unmount()
  })
})
