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

  it('does not fire when the press lifts early, and lets its click through', () => {
    const press = setup()
    press.start(pointer(), 'a')
    vi.advanceTimersByTime(300)
    press.end()
    expect(press.consumeClick()).toBe(false)
    vi.advanceTimersByTime(1000)
    expect(opened).not.toHaveBeenCalled()
  })

  it('tolerates 10px of movement and cancels beyond it', () => {
    const press = setup()
    press.start(pointer({ x: 50, y: 100 }), 'a')
    press.move(pointer({ x: 56, y: 108 }))
    vi.advanceTimersByTime(480)
    expect(opened).toHaveBeenCalledOnce()

    press.start(pointer({ x: 50, y: 100 }), 'b')
    press.move(pointer({ x: 50, y: 111 }))
    // Moving back does not revive it.
    press.move(pointer({ x: 50, y: 100 }))
    vi.advanceTimersByTime(1000)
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

  it('takes taps again 350ms after release and on the next press', () => {
    const press = setup()
    press.start(pointer(), 'a')
    vi.advanceTimersByTime(480)
    press.end()
    vi.advanceTimersByTime(349)
    // pointerup is followed by pointerleave; the window restarts instead of ending early.
    press.end()
    vi.advanceTimersByTime(349)
    expect(press.consumeClick()).toBe(true)

    press.start(pointer(), 'a')
    vi.advanceTimersByTime(480)
    press.end()
    vi.advanceTimersByTime(350)
    expect(press.consumeClick()).toBe(false)

    press.start(pointer(), 'a')
    vi.advanceTimersByTime(480)
    press.end()
    press.start(pointer(), 'b')
    press.end()
    expect(press.consumeClick()).toBe(false)
  })

  it('ignores disabled layouts, secondary mouse buttons and presses on inner controls', () => {
    let touch = false
    const press = setup({ enabled: () => touch, ignore: '.more' })
    press.start(pointer(), 'a')
    vi.advanceTimersByTime(1000)
    touch = true
    press.start(pointer({ button: 2, type: 'mouse' }), 'a')
    vi.advanceTimersByTime(1000)
    const more = document.createElement('button')
    more.className = 'more'
    const icon = more.appendChild(document.createElement('i'))
    press.start(pointer({ target: icon }), 'a')
    vi.advanceTimersByTime(1000)
    expect(opened).not.toHaveBeenCalled()
    press.start(pointer(), 'a')
    vi.advanceTimersByTime(480)
    expect(opened).toHaveBeenCalledOnce()
  })

  it('clears a running press and the click window when the component unmounts', () => {
    const press = setup()
    press.start(pointer(), 'a')
    scope.stop()
    expect(vi.getTimerCount()).toBe(0)
    vi.advanceTimersByTime(1000)
    expect(opened).not.toHaveBeenCalled()

    scope = effectScope()
    const again = setup()
    again.start(pointer(), 'a')
    vi.advanceTimersByTime(480)
    again.end()
    scope.stop()
    expect(vi.getTimerCount()).toBe(0)
  })
})
