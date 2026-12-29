import { mount } from '@vue/test-utils'
import { nextTick, ref } from 'vue'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { createDemoBackend } from '../../lib/demo'
import { createStore } from '../../lib/store'
import { useUnsavedGuard } from './unsaved'

/** One editor on the 规则 page, driven through the real store. */
function setup() {
  const store = createStore(createDemoBackend())
  store.page.value = 'rules'
  const dirty = ref(false)
  const busy = ref(false)
  let guard!: ReturnType<typeof useUnsavedGuard>
  const wrapper = mount({
    setup() {
      guard = useUnsavedGuard(store, { dirty: () => dirty.value, busy: () => busy.value, discard: () => { dirty.value = false } })
      return () => null
    },
  })
  return { store, dirty, busy, guard, wrapper }
}

describe('useUnsavedGuard', () => {
  beforeEach(() => { vi.useFakeTimers() })
  afterEach(() => { vi.useRealTimers() })

  it('asks before a page change, a tab change and closing, and goes on once the work is given up', async () => {
    const { store, dirty, guard, wrapper } = setup()
    dirty.value = true
    store.setTab('rules', 'custom')
    expect(store.tabs.rules).toBe('running')
    expect(guard.asking.value).toBe(true)
    guard.keep()
    expect(guard.request()).toBe(false)
    guard.keep()

    store.go('home')
    expect(store.page.value).toBe('rules')
    expect(guard.asking.value).toBe(true)
    await guard.discard()
    expect(guard.asking.value).toBe(false)
    expect(store.page.value).toBe('home')

    wrapper.unmount()
    dirty.value = true
    store.go('rules')
    expect(store.page.value).toBe('rules')
  })

  it('lets a jump wait for the save: it goes on when saved and asks when the save failed', async () => {
    const { store, dirty, busy, guard } = setup()
    dirty.value = true
    busy.value = true
    store.go('home')
    expect(store.page.value).toBe('rules')
    expect(guard.asking.value).toBe(false)
    busy.value = false
    dirty.value = false
    await nextTick()
    vi.runAllTimers()
    expect(store.page.value).toBe('home')

    store.go('rules')
    dirty.value = true
    busy.value = true
    store.go('home')
    busy.value = false
    await nextTick()
    vi.runAllTimers()
    expect(store.page.value).toBe('rules')
    expect(guard.asking.value).toBe(true)
  })
})
