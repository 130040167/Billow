import { flushPromises, mount } from '@vue/test-utils'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { defineComponent, h, provide } from 'vue'
import HotkeySection from './HotkeySection.vue'
import { createDemoBackend } from '../lib/demo'
import { createStore, STORE } from '../lib/store'
import type { Backend } from '../lib/backend'

const cleanups: (() => void)[] = []
afterEach(() => {
  cleanups.splice(0).forEach((stop) => stop())
  document.body.innerHTML = ''
  vi.useRealTimers()
})

async function setup(backend: Backend = createDemoBackend()) {
  const store = createStore(backend)
  const Harness = defineComponent({
    setup() {
      provide(STORE, store)
      return () => h(HotkeySection)
    },
  })
  const wrapper = mount(Harness, { attachTo: document.body })
  await flushPromises()
  cleanups.push(() => {
    wrapper.unmount()
    store.stop()
  })
  return { store, backend }
}

function find<T extends HTMLElement = HTMLElement>(selector: string): T {
  const element = document.querySelector<T>(selector)
  if (!element) throw new Error(`missing ${selector}`)
  return element
}

async function click(testid: string) {
  find(`[data-testid="${testid}"]`).click()
  await flushPromises()
}

/** Press a combination while a row is recording; `window` owns the capture listener. */
async function press(init: KeyboardEventInit & { key?: string }) {
  window.dispatchEvent(new KeyboardEvent('keydown', { bubbles: true, cancelable: true, ...init }))
  await flushPromises()
}

const CTRL_ALT_P = { key: 'p', code: 'KeyP', ctrlKey: true, altKey: true }

describe('HotkeySection', () => {

  it('refuses a combination another action already uses and keeps both rows unchanged', async () => {
    await setup()
    await click('hotkey-record-proxy')
    await press(CTRL_ALT_P)

    await click('hotkey-record-connect')
    await press(CTRL_ALT_P)

    const error = find('[data-testid="hotkey-error"]').textContent ?? ''
    expect(error).toContain('已绑定给')
    expect(error).toContain('系统代理')
    expect(find('[data-testid="hotkey-combo-connect"]').textContent).toBe('未绑定')
    expect(find('[data-testid="hotkey-combo-proxy"]').textContent).toBe('Ctrl + Alt + P')
  })
})

