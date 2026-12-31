import { ref } from 'vue'
import { describe, expect, it } from 'vitest'
import { useDynamicVirtualList } from './dynamicVirtual'

function makeContainer(clientHeight = 320, scrollTop = 0, scrollHeight = 0) {
  const el = document.createElement('div')
  Object.defineProperty(el, 'clientHeight', { value: clientHeight, configurable: true })
  Object.defineProperty(el, 'scrollHeight', {
    get: () => scrollHeight,
    set: (v: number) => {
      scrollHeight = v
    },
    configurable: true,
  })
  el.scrollTop = scrollTop
  return el
}

describe('useDynamicVirtualList', () => {

  it('preserves visual scroll anchor when not following (history reading)', () => {
    const count = ref(100)
    const list = useDynamicVirtualList(count, { estimateHeight: 32, overscan: 3 })
    const el = makeContainer(320, 640)
    list.measure(el)
    expect(list.scrollTop.value).toBe(640)

    // Row 5 is strictly above scrollTop (5 * 32 = 160 < 640): growing by +48 shifts scrollTop by +48
    const deltaAbove = list.setItemHeight(5, 80, el, { follow: false })
    expect(deltaAbove).toBe(48)
    expect(list.scrollTop.value).toBe(688)
    expect(el.scrollTop).toBe(688)

    // Row 25 is below scrollTop: growing does NOT push scrollTop away from reading position
    const deltaBelow = list.setItemHeight(25, 96, el, { follow: false })
    expect(deltaBelow).toBe(64)
    expect(list.scrollTop.value).toBe(688)
    expect(el.scrollTop).toBe(688)
  })

  it('prunes evicted keys during setItemHeight when ring buffer stays at fixed count', () => {
    const baseKey = ref(0)
    const count = ref(10)
    const list = useDynamicVirtualList(count, {
      estimateHeight: 32,
      overscan: 2,
      keyOf: (index) => baseKey.value + index,
    })

    // Measure key=0 as 96px, then rotate keys past the 2048 pruning threshold with fixed count=10
    list.setItemHeight(0, 96)
    expect(list.heightOf(0)).toBe(96)
    for (let step = 1; step <= 2060; step++) {
      baseKey.value = step
      list.setItemHeight(0, 64)
    }
    // Current live key (2060) retains its measured height
    expect(list.heightOf(0)).toBe(64)
    // Evicted key (0) was pruned and falls back to estimateHeight (32)
    baseKey.value = 0
    expect(list.heightOf(0)).toBe(32)
  })
})
