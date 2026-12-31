import { afterEach, describe, expect, it } from 'vitest'
import {
  periodSpan,
  planComparison,
} from './trafficPeriods'

const zone = process.env.TZ
afterEach(() => {
  if (zone === undefined) delete process.env.TZ
  else process.env.TZ = zone
})

describe('traffic comparison', () => {
  const context = { today: '2026-12-24', hour: 14, oldest: '2026-09-26', recordedSince: '2026-10-01' }

  it('compares running weeks and months through yesterday with as many days', () => {
    expect(planComparison('week', periodSpan('week', '2026-12-24'), context)).toEqual({
      basis: 'days',
      current: { from: '2026-12-21', to: '2026-12-23' },
      previous: { from: '2026-12-14', to: '2026-12-16' },
      untilHour: null,
    })
    expect(planComparison('month', periodSpan('month', '2026-12-24'), context)).toMatchObject({
      current: { from: '2026-12-01', to: '2026-12-23' },
      previous: { from: '2026-11-01', to: '2026-11-23' },
    })
    // On a Monday the week has no finished day yet.
    expect(planComparison('week', periodSpan('week', '2026-12-21'), { ...context, today: '2026-12-21' })).toBe('just-started')
    // February cannot supply 30 days for the end of March.
    expect(planComparison('month', periodSpan('month', '2027-03-31'), {
      today: '2027-03-31', hour: 9, oldest: '2027-01-01', recordedSince: '2027-01-02',
    })).toBe('length')
  })
})
