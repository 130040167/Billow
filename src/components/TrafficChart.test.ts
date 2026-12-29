import { mount } from '@vue/test-utils'
import { afterEach, describe, expect, it } from 'vitest'
import { formatSpeed } from '../lib/format'
import TrafficChart from './TrafficChart.vue'

afterEach(() => {
  document.body.innerHTML = ''
})

/** Every on-curve point of a path: the M start and each C / L end point. */
function curvePoints(d: string): { x: number; y: number }[] {
  const points: { x: number; y: number }[] = []
  for (const segment of d.match(/[MLC][^MLCZ]*/g) ?? []) {
    const numbers = segment.slice(1).trim().split(/[\s,]+/).map(Number)
    points.push({ x: numbers[numbers.length - 2]!, y: numbers[numbers.length - 1]! })
  }
  return points
}

/** The accessible name, which carries the window's peak. */
function peakOf(wrapper: ReturnType<typeof mount>): string {
  return wrapper.get('.chart svg').attributes('aria-label')!
}

function zeros(count: number): number[] {
  return Array.from({ length: count }, () => 0)
}

describe('TrafficChart', () => {
  it('keeps the default linear chart: whole window, original padding and the peak in the header', () => {
    const down = [...zeros(57), 0, 256, 1024]
    const wrapper = mount(TrafficChart, { props: { up: zeros(60), down, height: 100 } })

    expect(wrapper.find('.chart-wrap').attributes('data-scale')).toBe('linear')
    expect(wrapper.find('.chart-wrap').classes()).not.toContain('soft')
    const points = curvePoints(wrapper.find('.chart-line.down').attributes('d')!)
    expect(points).toHaveLength(60)
    // Linear share of a 1 KB axis inside the original 5px top / 3px bottom padding.
    expect(points[59]!.y).toBeCloseTo(5, 1)
    expect(points[58]!.y).toBeCloseTo(97 - 0.25 * 92, 1)
    expect(points[0]!.y).toBeCloseTo(97, 1)
    expect(wrapper.find('.chart-head [data-testid="chart-peak"]').text()).toContain('1.00 KB/s')
  })

  it('spreads a young session over the full width, on a lifted sqrt scale', () => {
    // A sample from before the session sits in the window but is not drawn.
    const down = [9000, ...zeros(46), 9000, ...zeros(10), 5120, 20480]
    const wrapper = mount(TrafficChart, {
      props: { up: zeros(60), down, height: 100, scale: 'sqrt', samples: 12 },
    })

    expect(wrapper.find('.chart-wrap').attributes('data-scale')).toBe('sqrt')
    expect(wrapper.find('.chart-wrap').classes()).toContain('soft')
    const points = curvePoints(wrapper.find('.chart-line.down').attributes('d')!)
    expect(points).toHaveLength(12)
    expect(points[0]!.x).toBe(0)
    expect(points[11]!.x).toBe(600)
    // Zero sits on the lifted 16% baseline, not the bottom edge.
    const baseline = 94 - 0.16 * 88
    expect(points.slice(0, 9).every((point) => Math.abs(point.y - baseline) < 0.1)).toBe(true)
    // The newest point is exact: the highest, at the 6px top padding.
    expect(points[11]!.y).toBeCloseTo(6, 1)

    // The peak is spoken, not drawn over the curve.
    expect(wrapper.find('[data-testid="chart-peak"]').exists()).toBe(false)
    expect(peakOf(wrapper)).toContain('20.0 KB/s')
  })

  it('starts a fresh session as a level line at the live rate, never as a stub in the corner', () => {
    const wrapper = mount(TrafficChart, {
      props: { up: zeros(60), down: zeros(60), height: 64, scale: 'sqrt', samples: 0, live: { up: 40_000, down: 432_000 } },
    })
    const down = curvePoints(wrapper.find('.chart-line.down').attributes('d')!)
    expect(down[0]!.x).toBe(0)
    expect(down.at(-1)!.x).toBe(600)
    expect(new Set(down.map((point) => point.y)).size).toBe(1)
    expect(down[0]!.y).toBeLessThan(30)
    expect(wrapper.find('.chart-wrap').classes()).not.toContain('idle')
    expect(peakOf(wrapper)).toContain(`峰值 ${formatSpeed(432_000)}`)

    // Two samples: the line leads in level from the older one and ends at the newest.
    const two = mount(TrafficChart, {
      props: { up: zeros(60), down: [7777, ...zeros(57), 100_000, 200_000], height: 64, scale: 'sqrt', samples: 2, live: { up: 0, down: 900_000 } },
    })
    const points = curvePoints(two.find('.chart-line.down').attributes('d')!)
    expect(points).toHaveLength(8)
    expect(new Set(points.slice(0, 6).map((point) => point.y)).size).toBe(1)
    expect(points[7]!.y).toBeLessThan(points[0]!.y)
    expect(peakOf(two)).toContain(`峰值 ${formatSpeed(200_000)}`)
  })

  it('settles into the one-minute window once it is full', async () => {
    const wrapper = mount(TrafficChart, {
      props: { up: zeros(60), down: [...zeros(58), 1000, 2000], scale: 'sqrt', samples: 30 },
    })
    const count = () => curvePoints(wrapper.find('.chart-line.down').attributes('d')!).length
    expect(count()).toBe(30)
    await wrapper.setProps({ samples: 60 })
    expect(count()).toBe(60)
    await wrapper.setProps({ samples: 500 })
    expect(count()).toBe(60)
  })

  it('draws two plain curves with one flat fill, without guides or placeholder text', () => {
    const wrapper = mount(TrafficChart, {
      props: { up: zeros(60), down: [...zeros(58), 1000, 2000], height: 64, scale: 'sqrt', samples: 2 },
    })
    expect(wrapper.findAll('.chart-line')).toHaveLength(2)
    expect(wrapper.findAll('.chart-area')).toHaveLength(1)
    expect(wrapper.find('linearGradient').exists()).toBe(false)
    expect(wrapper.get('.chart').text()).toBe('')
    expect(wrapper.get('.chart-area.down').attributes('d')).toMatch(/L600,64\.0 L0,64\.0 Z$/)
  })

  it('hovers only the collected span, never invented seconds before connecting', async () => {
    const wrapper = mount(TrafficChart, {
      props: { up: zeros(60), down: [...zeros(58), 1000, 2000], height: 64, scale: 'sqrt', samples: 2 },
    })
    const chart = wrapper.find('.chart')
    ;(chart.element as HTMLElement).getBoundingClientRect = () =>
      ({ left: 0, top: 0, width: 300, height: 64, right: 300, bottom: 64, x: 0, y: 0, toJSON: () => ({}) }) as DOMRect
    // Pointer at the far left: the readout clamps to the oldest collected second.
    await chart.trigger('pointermove', { clientX: 0, pointerType: 'mouse' })
    const tooltip = wrapper.find('[data-testid="chart-tooltip"]')
    expect(tooltip.text()).toContain('1 秒前')
    expect(tooltip.text()).toContain(formatSpeed(1000))
  })

  it('draws idle as a quiet lifted line, never hugging the bottom', () => {
    const wrapper = mount(TrafficChart, {
      props: { up: zeros(60), down: zeros(60), height: 64, scale: 'sqrt', samples: 0, live: { up: 0, down: 0 } },
    })
    const points = curvePoints(wrapper.find('.chart-line.down').attributes('d')!)
    const baseline = 58 - 0.16 * 52
    expect(points.every((point) => Math.abs(point.y - baseline) < 0.1)).toBe(true)
    expect(wrapper.find('.chart-wrap').classes()).toContain('idle')
    expect(wrapper.find('[data-testid="chart-peak"]').exists()).toBe(false)
    expect(wrapper.get('.chart').text()).toBe('')
  })

  it('turns a lone 5 KB/s blip in an idle minute into a gentle hill, not a full-height spike', () => {
    const down = zeros(60)
    down[30] = 5 * 1024
    const wrapper = mount(TrafficChart, {
      props: { up: zeros(60), down, height: 100, scale: 'sqrt', samples: 60, live: { up: 0, down: 0 } },
    })
    const points = curvePoints(wrapper.find('.chart-line.down').attributes('d')!)
    expect(points).toHaveLength(60)
    const baseline = 94 - 0.16 * 88
    const top = Math.min(...points.map((point) => point.y))
    // The blip stays well under half the plot and its neighbours rise with it.
    expect(top).toBeCloseTo(points[30]!.y, 5)
    expect(top).toBeGreaterThan(94 - 0.45 * 88)
    expect(points[29]!.y).toBeLessThan(baseline - 1)
    expect(points[31]!.y).toBeLessThan(baseline - 1)
    // Quiet seconds sit on the lifted baseline, not the bottom edge.
    expect(points[0]!.y).toBeCloseTo(baseline, 1)
    // The spoken peak is the raw rate, not the eased one.
    expect(peakOf(wrapper)).toContain('峰值 5.00 KB/s')
  })

  it('takes the peak from the drawn window only', () => {
    const down = [9000, ...zeros(56), 100, 200, 300]
    const wrapper = mount(TrafficChart, {
      props: { up: zeros(60), down, height: 64, scale: 'sqrt', samples: 3 },
    })
    // The 9000 B/s sample from before the window is not the peak.
    expect(peakOf(wrapper)).toContain('峰值 300 B/s')
    expect(peakOf(wrapper)).not.toContain('KB/s')
  })

  it('shows the readout and cursor only during pointer inspection', async () => {
    const down = [...zeros(57), 2048, 4096, 8192]
    const wrapper = mount(TrafficChart, {
      props: { up: zeros(60), down, height: 82, scale: 'sqrt', samples: 3 },
    })
    const chart = wrapper.find('.chart')
    ;(chart.element as HTMLElement).getBoundingClientRect = () =>
      ({ left: 0, top: 0, width: 300, height: 82, right: 300, bottom: 82, x: 0, y: 0, toJSON: () => ({}) }) as DOMRect

    await chart.trigger('pointermove', { clientX: 300, pointerType: 'mouse' })
    expect(wrapper.find('[data-testid="chart-tooltip"]').exists()).toBe(true)
    expect(wrapper.find('.chart-cursor').exists()).toBe(true)

    await chart.trigger('pointerleave', { pointerType: 'mouse' })
    expect(wrapper.find('[data-testid="chart-tooltip"]').exists()).toBe(false)
  })
})
