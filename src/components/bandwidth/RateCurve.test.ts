import { mount } from '@vue/test-utils'
import { describe, expect, it } from 'vitest'
import RateCurve, { type RateSample } from './RateCurve.vue'

const download: RateSample[] = [
  { at: 0.01, elapsedMs: 100, bps: 10 },
  { at: 0.02, elapsedMs: 150, bps: 15 },
  { at: 0.04, elapsedMs: 300, bps: 20 },
]

const xCoordinates = (points: string) => points.split(' ').map((pair) => Number(pair.split(',')[0]))

describe('RateCurve', () => {
  it('keeps live progress stable and fits the finished curve to the sampled time span', async () => {
    const wrapper = mount(RateCurve, { props: { download, upload: null, running: true } })
    const points = () => xCoordinates(wrapper.get('polyline').attributes('points')!)
    expect(points()).toEqual([6, 12, 24])
    await wrapper.setProps({ running: false })
    expect(points()).toEqual([0, 150, 600])
    expect(wrapper.find('figcaption').exists()).toBe(false)
  })

  it('does not draw a rate over an interval that was never sampled', async () => {
    const first = download[0]!
    const wrapper = mount(RateCurve, { props: { download: [first], upload: [], running: false } })
    expect(wrapper.find('svg').exists()).toBe(false)
    await wrapper.setProps({ download: [first, first] })
    expect(wrapper.find('svg').exists()).toBe(false)
    await wrapper.setProps({ download })
    expect(xCoordinates(wrapper.get('polyline').attributes('points')!).at(-1)).toBe(600)
    expect(wrapper.find('.split').exists()).toBe(false)
    await wrapper.setProps({ upload: download })
    expect(wrapper.find('.split').exists()).toBe(true)
    expect(wrapper.findAll('polyline')).toHaveLength(2)
  })
})
