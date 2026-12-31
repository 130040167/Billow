import { flushPromises, mount } from '@vue/test-utils'
import { afterEach, describe, expect, it } from 'vitest'
import { nextTick } from 'vue'
import { applyLocale } from '../lib/i18n'
import Menu, { type MenuItem } from './Menu.vue'

const items: MenuItem[] = [
  { id: 'edit', label: '编辑信息', icon: 'edit' },
  { id: 'copy', label: '复制链接', icon: 'copy' },
  { id: 'test', label: '测试', icon: 'zap', disabled: true, reason: '连接后可测速' },
  { id: 'delete', label: '删除', icon: 'trash', danger: true },
]

async function settle() {
  await flushPromises()
  await nextTick()
  await flushPromises()
}

function press(target: EventTarget, key: string, shiftKey = false) {
  target.dispatchEvent(new KeyboardEvent('keydown', { key, shiftKey, bubbles: true, cancelable: true }))
}

function mountMenu() {
  const trigger = document.createElement('button')
  trigger.textContent = '更多操作'
  document.body.appendChild(trigger)
  trigger.focus()
  const wrapper = mount(Menu, { attachTo: document.body, props: { items, label: '配置操作' } })
  return { wrapper, trigger }
}

afterEach(() => {
  document.body.innerHTML = ''
  document.documentElement.classList.remove('compact')
  applyLocale('zh-CN')
})

describe('Menu', () => {

  it('moves with ArrowUp/Down and Home/End', async () => {
    const { wrapper } = mountMenu()
    await settle()
    press(document.activeElement ?? document, 'ArrowDown')
    expect(document.activeElement?.getAttribute('data-menu-item')).toBe('copy')
    press(document.activeElement ?? document, 'End')
    expect(document.activeElement?.getAttribute('data-menu-item')).toBe('delete')
    press(document.activeElement ?? document, 'ArrowDown')
    expect(document.activeElement?.getAttribute('data-menu-item')).toBe('edit')
    press(document.activeElement ?? document, 'ArrowUp')
    expect(document.activeElement?.getAttribute('data-menu-item')).toBe('delete')
    press(document.activeElement ?? document, 'Home')
    expect(document.activeElement?.getAttribute('data-menu-item')).toBe('edit')
    wrapper.unmount()
  })
})
