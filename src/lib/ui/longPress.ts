import { onScopeDispose } from 'vue'

const HOLD_MS = 480
const MOVE_TOLERANCE_PX = 10
/** The click of the same touch arrives right after it lifts. */
const SUPPRESS_CLICK_MS = 350

export interface LongPressOptions {
  /** Checked on every press, e.g. touch layouts only. */
  enabled?: () => boolean
  /** Presses that start on these elements belong to them, e.g. buttons inside a row. */
  ignore?: string
}

/**
 * Long press for a list of rows: one instance serves all of them, `target` names the pressed one.
 *
 *   @pointerdown="press.start($event, row)" @pointermove="press.move"
 *   @pointerup="press.end" @pointercancel="press.end" @pointerleave="press.end"
 *   @click="press.consumeClick() || open(row)"
 *
 * Must be called in a component's setup or another effect scope, which clears the timers when it ends.
 */
export function useLongPress<T>(onLongPress: (target: T) => void, options: LongPressOptions = {}) {
  let holdTimer: ReturnType<typeof setTimeout> | null = null
  let suppressTimer: ReturnType<typeof setTimeout> | null = null
  let origin: { x: number; y: number } | null = null
  let suppressClick = false

  function stopHold() {
    if (holdTimer !== null) clearTimeout(holdTimer)
    holdTimer = null
    origin = null
  }

  function resetSuppress() {
    if (suppressTimer !== null) clearTimeout(suppressTimer)
    suppressTimer = null
    suppressClick = false
  }

  function cancel() {
    stopHold()
    resetSuppress()
  }

  function start(event: PointerEvent, target: T) {
    if (options.enabled && !options.enabled()) return
    if (event.button !== 0 && event.pointerType !== 'touch') return
    if (options.ignore && (event.target as Element | null)?.closest?.(options.ignore)) return
    cancel()
    origin = { x: event.clientX, y: event.clientY }
    holdTimer = setTimeout(() => {
      stopHold()
      onLongPress(target)
      // Last, so a handler that calls cancel() still does not get the click.
      suppressClick = true
    }, HOLD_MS)
  }

  function move(event: PointerEvent) {
    if (origin && Math.hypot(event.clientX - origin.x, event.clientY - origin.y) > MOVE_TOLERANCE_PX) stopHold()
  }

  /** The press lifted, left the row or was taken over by scrolling. */
  function end() {
    stopHold()
    if (!suppressClick) return
    if (suppressTimer !== null) clearTimeout(suppressTimer)
    suppressTimer = setTimeout(resetSuppress, SUPPRESS_CLICK_MS)
  }

  /** True once for the click that ends a long press; the row must ignore that click. */
  function consumeClick(): boolean {
    if (!suppressClick) return false
    resetSuppress()
    return true
  }

  onScopeDispose(cancel)

  return { start, move, end, consumeClick, cancel }
}
