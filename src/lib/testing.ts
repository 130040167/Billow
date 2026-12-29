import { flushPromises, type VueWrapper } from '@vue/test-utils'
import { vi } from 'vitest'
import type { Backend } from './backend'
import { resolveTarget } from './navigation'
import type { Store } from './store'
import type { Snapshot } from './types'

/**
 * Put part of the backend state in place for a test, in the store and in every later poll.
 * Writing `store.snapshot` alone lasts only until the one-second poll reads the backend again.
 * Returns a function that lets the backend answer for itself again.
 */
export function holdState(backend: Backend, store: Store, patch: Partial<Snapshot>): () => void {
  const read = backend.state
  backend.state = async (...args) => ({ ...(await read.apply(backend, args)), ...patch })
  store.snapshot.value = { ...store.snapshot.value, ...patch }
  return () => {
    backend.state = read
  }
}

/** In-page tab ids whose test id differs from the shared `page-tab-<id>`. */
const TAB_TEST_IDS: Record<string, string> = {
  running: 'rules-tab-running',
  custom: 'rules-tab-custom',
  sets: 'rules-tab-sets',
  subscriptions: 'profiles-tab-subscriptions',
  overrides: 'profiles-tab-overrides',
  providers: 'profiles-tab-providers',
  nodes: 'profiles-tab-custom',
  connections: 'page-tab-connections',
  logs: 'page-tab-logs',
  traffic: 'page-tab-traffic',
}

/**
 * Go somewhere the way a desktop user does: the sidebar entry, then the in-page tab.
 * Takes every name `resolveTarget` takes, e.g. `logs` for Activity > Logs.
 */
export async function openPlace(wrapper: VueWrapper, target: string) {
  const place = resolveTarget(target)
  await wrapper.get(`.sidebar [data-page="${place.page}"]`).trigger('click')
  await flushPromises()
  const testId = place.tab && TAB_TEST_IDS[place.tab]
  if (testId) await wrapper.get(`.main [data-testid="${testId}"]`).trigger('click')
  // Some tabs load their content on first use.
  await vi.dynamicImportSettled()
  await flushPromises()
}
