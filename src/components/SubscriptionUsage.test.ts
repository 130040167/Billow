import { mount } from '@vue/test-utils'
import { afterEach, describe, expect, it, vi } from 'vitest'
import SubscriptionUsage from './SubscriptionUsage.vue'

afterEach(() => vi.useRealTimers())

describe('subscription usage', () => {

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
})
