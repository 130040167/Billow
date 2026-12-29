import { nextTick, onBeforeUnmount, ref, watch } from 'vue'
import type { Store } from '../../lib/store'

/**
 * Keeps an editor's unsaved work: closing it, changing the tab or the page, and a
 * jump from the tray all go through `request`, which asks first while there is
 * something to lose. Pair it with `UnsavedDialog`.
 */
export function useUnsavedGuard(
  store: Pick<Store, 'registerLeaveGuard'>,
  options: {
    dirty: () => boolean
    /** A save is on its way: whoever wants to leave waits for it. */
    busy?: () => boolean
    /** Drop the draft and close the editor. */
    discard: () => void
  },
) {
  const asking = ref(false)
  let proceed: (() => void) | undefined
  let stopWaiting: (() => void) | undefined

  /** True when nothing would be lost. Otherwise asks, and runs `next` once the user lets go. */
  function request(next?: () => void): boolean {
    if (options.busy?.()) {
      if (next) afterSave(next)
      return false
    }
    if (!options.dirty()) return true
    proceed = next
    asking.value = true
    return false
  }

  /** A saved editor closes itself, so the jump goes on; a failed save still has something to lose. */
  function afterSave(next: () => void) {
    stopWaiting?.()
    stopWaiting = watch(
      () => Boolean(options.busy?.()),
      (busy) => {
        if (busy) return
        stopWaiting?.()
        // One task later the editor has seen the result of its save.
        setTimeout(() => {
          if (mounted && request(next)) next()
        })
      },
    )
  }

  function keep() {
    asking.value = false
    proceed = undefined
  }

  async function discard() {
    const next = proceed
    keep()
    // The question closes before the editor, so focus returns in the reverse order it was taken.
    await nextTick()
    options.discard()
    await nextTick()
    next?.()
  }

  let mounted = true
  const unregister = store.registerLeaveGuard(request)
  onBeforeUnmount(() => {
    mounted = false
    unregister()
  })
  return { asking, request, keep, discard }
}
