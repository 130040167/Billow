import { flushPromises, mount } from '@vue/test-utils'
import { afterEach, describe, expect, it, vi } from 'vitest'
import type { DnsQueryResult, DnsQueryType } from '../lib/types'
import DnsQueryDialog from './DnsQueryDialog.vue'

afterEach(() => {
  vi.useRealTimers()
  document.body.innerHTML = ''
})

function body() {
  return document.body
}

function find(selector: string) {
  return body().querySelector<HTMLElement>(selector)
}

async function typeName(value: string) {
  const input = find('[data-testid="dns-query-name"]') as HTMLInputElement
  input.value = value
  input.dispatchEvent(new Event('input', { bubbles: true }))
  await flushPromises()
}

async function submit() {
  find('[data-testid="dns-query-form"]')!.dispatchEvent(new Event('submit', { bubbles: true, cancelable: true }))
  await flushPromises()
}

function mountDialog(props: { running: boolean; query: (name: string, qtype: DnsQueryType) => Promise<DnsQueryResult> }) {
  return mount(DnsQueryDialog, { attachTo: body(), props })
}

describe('DnsQueryDialog', () => {

  it('shows the kernel reason and status code when no record comes back', async () => {
    const query = vi.fn(async () => ({
      name: 'missing.example',
      qtype: 'A',
      status: 3,
      answers: [],
      elapsed_ms: 12,
      error: '没有找到记录（NXDOMAIN）',
    }))
    mountDialog({ running: true, query })
    await flushPromises()
    await typeName('missing.example')
    await submit()

    expect(find('[data-testid="dns-query-error"]')!.textContent).toContain('没有找到记录（NXDOMAIN）')
    expect(find('[data-testid="dns-query-meta"]')!.textContent).toContain('状态码 3 (NXDOMAIN)')
    expect(body().querySelectorAll('[data-testid="dns-query-answer"]')).toHaveLength(0)
  })

})
