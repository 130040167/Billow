import assert from 'node:assert/strict'
import { test } from 'node:test'
import { compareRuleSnapshot } from './t25-differential.mjs'

const rules = (size) => [
  { index: 0, type: 'RuleSet', payload: 'rp', proxy: 'DIRECT', size, extra: { hitCount: 0, lastHit: '' } },
  { index: 1, type: 'Match', payload: '', proxy: 'Sel', size: -1, extra: { hitCount: 0, lastHit: '' } },
]
const response = (rows, status = 200) => ({ status, body: JSON.stringify({ rules: rows }) })

test('reports the one-entry RuleSet size difference separately from equal results', () => {
  const rust = response(rules(1))
  const known = compareRuleSnapshot(response(rules(-1)), rust)
  assert.equal(known.equal, false)
  assert.equal(known.knownDivergence, true)
  const identical = compareRuleSnapshot(rust, rust)
  assert.equal(identical.equal, true)
  assert.equal(identical.knownDivergence, false)
})

test('does not excuse unrelated rule changes, errors or missing hit statistics', () => {
  const unexpected = (left, right) => {
    const result = compareRuleSnapshot(left, right)
    assert.equal(result.equal, false)
    assert.equal(result.knownDivergence, false)
  }
  const mihomo = response(rules(-1))
  const rust = response(rules(1))
  for (const bad of [response([]), response([null]), response(rules(1), 500), { status: 200, body: 'bad' }]) {
    unexpected(mihomo, bad)
    unexpected(bad, bad)
  }
  unexpected(response(rules(-1), 500), rust)
  unexpected(response(rules(0)), rust)
  unexpected(mihomo, response(rules(-1)))
  unexpected(mihomo, response(rules(2)))
  unexpected(mihomo, response(rules(1).reverse()))
  for (const change of [
    { proxy: 'REJECT' }, { payload: 'other' }, { type: 'Domain' },
    { extra: {} }, { extra: { hitCount: 0 } }, { extra: { hitCount: '0', lastHit: '' } },
  ]) {
    for (const i of [0, 1]) {
      const modified = rules(1)
      Object.assign(modified[i], change)
      unexpected(mihomo, response(modified))
    }
  }
})
