import type { Backend } from './backend'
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
