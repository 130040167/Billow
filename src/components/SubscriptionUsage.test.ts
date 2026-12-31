import { mount } from '@vue/test-utils'
import { afterEach, describe, expect, it, vi } from 'vitest'
import SubscriptionUsage from './SubscriptionUsage.vue'

afterEach(() => vi.useRealTimers())

describe('subscription usage', () => {
  it('updates the expiry warning in place and clears the old countdown after a renewal', async () => {
    vi.useFakeTimers()
    const now = Math.floor(Date.now() / 1000)
    vi.setSystemTime(now * 1000)
    const profile = { used: 0, total: 1024, expire: now + 7 * 86400 + 1 }
    const wrapper = mount(SubscriptionUsage, { props: { profile } })
    const warning = () => wrapper.get('[data-testid="profile-expiry"]').attributes('data-status')
    expect(warning()).toBe('valid')
    await vi.advanceTimersByTimeAsync(1000)
    expect(warning()).toBe('expiring')
    await wrapper.setProps({ profile: { ...profile, expire: now + 10 } })
    await vi.advanceTimersByTimeAsync(9000)
    expect(warning()).toBe('expired')
    expect(wrapper.find('.usage-bar .danger').exists()).toBe(true)
    expect(vi.getTimerCount()).toBe(0)
    await wrapper.setProps({ profile: { ...profile, expire: now + 90 * 86400 } })
    expect(warning()).toBe('valid')
    wrapper.unmount()
    expect(vi.getTimerCount()).toBe(0)
  })

  it('names a low quota only where asked, next to the expiry', async () => {
    const distant = Math.floor(Date.now() / 1000) + 90 * 86400
    const wrapper = mount(SubscriptionUsage, {
      props: { profile: { used: 90, total: 100, expire: distant } },
      slots: { default: '<i>updated</i>' },
    })
    // Home has its own notice.
    expect(wrapper.find('[data-testid="profile-quota-low"]').exists()).toBe(false)
    expect(wrapper.find('[data-testid="profile-expiry"]').exists()).toBe(true)
    await wrapper.setProps({ quotaNotice: true })
    expect(wrapper.get('[data-testid="profile-quota-low"]').text()).toBe('流量不足 · 已用 90%')
    expect(wrapper.get('[data-testid="profile-expiry"]').attributes('data-status')).toBe('valid')
    await wrapper.setProps({ profile: { used: 84, total: 100, expire: distant } })
    expect(wrapper.find('[data-testid="profile-quota-low"]').exists()).toBe(false)
    expect(wrapper.find('i').exists()).toBe(false)
    // A row of a list names an expiry only once it is near.
    await wrapper.setProps({ nearExpiry: true })
    expect(wrapper.find('[data-testid="profile-expiry"]').exists()).toBe(false)
    await wrapper.setProps({ profile: { used: 84, total: 100, expire: Math.floor(Date.now() / 1000) + 5 * 86_400 } })
    expect(wrapper.get('[data-testid="profile-expiry"]').attributes('data-status')).toBe('expiring')
    // Without an expiry the caller's own line takes its place.
    await wrapper.setProps({ profile: { used: 84, total: 100, expire: null } })
    expect(wrapper.find('i').exists()).toBe(true)
    wrapper.unmount()
  })

  it('caps the meter, retains the actual numbers, and omits unavailable quotas', async () => {
    const wrapper = mount(SubscriptionUsage, { props: { profile: { used: 120, total: 100, expire: null } } })
    expect(wrapper.get('[role="progressbar"]').attributes('aria-valuenow')).toBe('100')
    expect(wrapper.get('.usage-text').text()).toMatch(/120.*100/)
    await wrapper.setProps({ profile: { used: 85, total: 100, expire: null } })
    expect(wrapper.find('.usage-bar .warn').exists()).toBe(true)
    await wrapper.setProps({ profile: { used: 0, total: 100, expire: null } })
    expect(wrapper.get('[role="progressbar"]').attributes('aria-valuenow')).toBe('0')
    await wrapper.setProps({ profile: { used: null, total: null, expire: null } })
    expect(wrapper.find('.usage').exists()).toBe(false)
    wrapper.unmount()
  })
})
