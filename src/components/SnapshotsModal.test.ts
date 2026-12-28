import { DOMWrapper, flushPromises, mount } from '@vue/test-utils'
import { afterEach, describe, expect, it } from 'vitest'
import { createDemoBackend } from '../lib/demo'
import { applyLocale } from '../lib/i18n'
import { createStore, STORE } from '../lib/store'
import type { SnapshotMeta } from '../lib/types'
import SnapshotsModal from './SnapshotsModal.vue'

const cleanups: Array<() => void> = []
afterEach(() => {
  cleanups.splice(0).forEach((stop) => stop())
  document.body.innerHTML = ''
  applyLocale('zh-CN')
})

const body = () => new DOMWrapper(document.body)

function meta(id: string, patch: Partial<SnapshotMeta>): SnapshotMeta {
  return {
    id,
    created_ms: Date.now(),
    trigger: 'manual_checkpoint',
    scope: { kind: 'workspace' },
    content_sha256: id,
    byte_size: 65,
    proxy_count: 3,
    rule_count: 2,
    summary: '',
    ...patch,
  }
}

async function open(snapshots?: SnapshotMeta[], locale: 'zh-CN' | 'en' = 'zh-CN') {
  const backend = createDemoBackend({ os: 'windows' })
  if (snapshots) backend.listSnapshots = async () => snapshots
  const store = createStore(backend)
  await store.start()
  applyLocale(locale)
  const wrapper = mount(SnapshotsModal, {
    attachTo: document.body,
    props: { open: false },
    global: { provide: { [STORE]: store } },
  })
  cleanups.push(() => {
    wrapper.unmount()
    store.stop()
  })
  await wrapper.setProps({ open: true })
  await flushPromises()
}

describe('SnapshotsModal', () => {
  it('translates the backend summary, keeps a note as written and says each count once', async () => {
    const scope = { kind: 'profile', profile_id: 'p1', profile_name: 'Work' } as const
    await open([
      meta('auto', { trigger: 'override_save', summary: '1 条覆写 · 2 条规则' }),
      meta('providers', { trigger: 'visual_providers_save', summary: '1 条覆写 · 2 条规则 · 4 项提供者' }),
      meta('sync', { trigger: 'auto_sync_pull', proxy_count: 40, summary: '3 份配置 · 1 条覆写 · 2 条规则' }),
      meta('restore', { trigger: 'auto_sync_pull', proxy_count: 40, summary: 'Before restore' }),
      meta('rollback', { trigger: 'manual_rollback', proxy_count: 40, summary: '回滚前工作区状态' }),
      meta('note', { proxy_count: 40, summary: '升级前' }),
      meta('profile', { scope, proxy_count: 19, rule_count: 12, summary: 'Work · 19 节点' }),
    ], 'en')
    const line = (id: string) => body().get(`[data-testid="snapshot-item-${id}"] .snap-card-meta`).findAll('span').map((el) => el.text())
    expect(line('auto')).toEqual(['Overrides 1 · Rules 2', '65 B'])
    expect(line('providers')).toEqual(['Overrides 1 · Rules 2 · Providers 4', '65 B'])
    expect(line('sync')).toEqual(['Profiles 3 · Overrides 1 · Rules 2', '40 nodes', '65 B'])
    expect(line('restore')).toEqual(['Before restore', '40 nodes', '2 rules', '65 B'])
    expect(line('rollback')).toEqual(['Workspace before rollback', '40 nodes', '2 rules', '65 B'])
    expect(line('note')).toEqual(['升级前', '40 nodes', '2 rules', '65 B'])
    expect(line('profile')).toEqual(['19 nodes', '12 rules', '65 B'])
  })

  it('shows the summary and node count of a snapshot taken before a sync in Chinese', async () => {
    await open([meta('sync', { trigger: 'auto_sync_pull', proxy_count: 40, summary: '3 份配置 · 1 条覆写 · 2 条规则' })])
    const line = body().get('[data-testid="snapshot-item-sync"] .snap-card-meta').findAll('span').map((el) => el.text())
    expect(line).toEqual(['3 份配置 · 1 条覆写 · 2 条规则', '40 节点', '65 B'])
  })

  it('keeps the note field while a kept note is emptied after reopening the form', async () => {
    await open()
    const openForm = async () => {
      await body().get('[data-testid="snapshots-create-checkpoint-toggle"]').trigger('click')
      await flushPromises()
    }
    await openForm()
    await body().get('[data-testid="snapshot-checkpoint-add-note"]').trigger('click')
    await body().get('[data-testid="snapshot-checkpoint-note"]').setValue('升级前')
    await body().get('[data-testid="snapshot-checkpoint-form"] .icon-btn').trigger('click')
    await flushPromises()
    expect(body().find('[data-testid="snapshot-checkpoint-form"]').exists()).toBe(false)
    await openForm()
    const field = body().get('[data-testid="snapshot-checkpoint-note"]')
    ;(field.element as HTMLInputElement).focus()
    await field.setValue('')
    expect(body().find('[data-testid="snapshot-checkpoint-note"]').exists()).toBe(true)
    expect(document.activeElement).toBe(field.element)
  })
})
