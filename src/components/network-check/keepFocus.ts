import { nextTick, watch, type Ref } from 'vue'

/**
 * Starting and ending a run swaps or disables buttons, which would drop the keyboard focus
 * out of the dialog or the page section. It moves to the button that stops the run and back to where it was.
 * A focus that is still on a usable control is left alone.
 */
export function useRunFocus(root: Ref<HTMLElement | null>, running: () => boolean) {
  let origin: HTMLElement | null = null
  const lost = (el: Element | null) => !el || el === document.body || !el.isConnected || el.matches(':disabled')

  watch(running, async (on) => {
    // Before the update: the element that is about to go.
    const before = document.activeElement as HTMLElement | null
    if (on) origin = before
    await nextTick()
    if (!lost(document.activeElement)) return
    const dialog = root.value?.closest<HTMLElement>('.modal')
    // A dialog always holds the focus; a page section only takes back what it had.
    if (!dialog && (!before || before === document.body)) return
    const scope = dialog ?? root.value
    const back = !on && origin && scope?.contains(origin) && !lost(origin) ? origin : null
    const target = back ?? scope?.querySelector<HTMLElement>('[data-run-button]:not(:disabled)')
    target?.focus({ preventScroll: true })
  })
}
