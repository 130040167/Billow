import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { effectScope, type EffectScope } from 'vue'
import { useLongPress, type LongPressOptions } from './longPress'

let scope: EffectScope
const opened = vi.fn<(row: string) => void>()

function setup(options?: LongPressOptions) {
  return scope.run(() => useLongPress(opened, options))!
}

function pointer(init: { x?: number; y?: number; button?: number; type?: string; target?: Element } = {}): PointerEvent {
  return {
    clientX: init.x ?? 50,
    clientY: init.y ?? 100,
    button: init.button ?? 0,
    pointerType: init.type ?? 'touch',
    target: init.target ?? document.createElement('div'),
  } as unknown as PointerEvent
}

describe('useLongPress', () => {
  beforeEach(() => {
    vi.useFakeTimers()
    scope = effectScope()
    opened.mockReset()
  })
  afterEach(() => {
    scope.stop()
    vi.useRealTimers()
  })

  it('fires once after 480ms with the pressed row', () => {
    const press = setup()
    press.start(pointer(), 'a')
    vi.advanceTimersByTime(479)
    expect(opened).not.toHaveBeenCalled()
    vi.advanceTimersByTime(1)
    expect(opened).toHaveBeenCalledExactlyOnceWith('a')
    vi.advanceTimersByTime(2000)
    expect(opened).toHaveBeenCalledOnce()
  })

  it('swallows the one click that ends a long press, however long it was held', () => {
    const press = setup()
    press.start(pointer(), 'a')
    vi.advanceTimersByTime(3000)
    press.end()
    expect(press.consumeClick()).toBe(true)
    expect(press.consumeClick()).toBe(false)
  })
})
