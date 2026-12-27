import { defineComponent, h } from 'vue'
import { mount } from '@vue/test-utils'
import { afterEach, describe, expect, it } from 'vitest'
import { useColumnResize } from './columns'

function table() {
  let columns!: ReturnType<typeof useColumnResize>
  const wrapper = mount(defineComponent({
    setup() {
      columns = useColumnResize('example', [
        { id: 'type', defaultWidth: 148, minWidth: 80, maxWidth: 260 },
        { id: 'policy', defaultWidth: 136, minWidth: 72, maxWidth: 380 },
      ], { measure: () => ({ type: 116, policy: 78 }) })
      return () => h('div')
    },
  }))
  const drag = (id: string, delta: number) => {
    columns.startResize(id, new MouseEvent('pointerdown', { clientX: 100 }))
    window.dispatchEvent(new MouseEvent('mousemove', { clientX: 100 + delta }))
    window.dispatchEvent(new MouseEvent('mouseup'))
  }
  return { ...columns, drag, unmount: () => wrapper.unmount() }
}

afterEach(() => localStorage.removeItem('billow:cols:example'))

describe('fluid table dividers', () => {
  it('leaves the layout fluid when the pointer is released without a drag', () => {
    const view = table()
    view.drag('type', 0)
    expect(view.customized.value).toBe(false)
    expect(localStorage.getItem('billow:cols:example')).toBeNull()
    view.unmount()
  })

  it('tracks the displayed width on the first drag and releases measured neighbours on reset after reopening', () => {
    const view = table()
    view.drag('type', 40)
    expect(view.widths).toEqual({ type: 156, policy: 78 })
    view.unmount()

    const reopened = table()
    expect(reopened.widths).toEqual({ type: 156, policy: 78 })
    reopened.resetColumn('type')
    expect(reopened.customized.value).toBe(false)
    expect(reopened.widths).toEqual({ type: 148, policy: 136 })
    expect(localStorage.getItem('billow:cols:example')).toBeNull()
    reopened.unmount()
  })

  it('keeps independently resized columns and still reads widths stored by earlier versions', () => {
    localStorage.setItem('billow:cols:example', JSON.stringify({ type: 174, policy: 120 }))
    const view = table()
    view.resetColumn('type')
    expect(view.customized.value).toBe(true)
    expect(view.widths).toEqual({ type: 148, policy: 120 })
    view.drag('type', 40)
    view.resetColumn('policy')
    expect(view.widths).toEqual({ type: 188, policy: 136 })
    view.resetColumn('type')
    expect(view.customized.value).toBe(false)
    view.unmount()
  })
})
