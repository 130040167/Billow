import { describe, expect, it, vi } from 'vitest'
import { createAppUpdater, type AppUpdate, type UpdateDriver } from './appUpdate'

function deferred<T>() {
  let resolve!: (value: T) => void
  const promise = new Promise<T>((done) => { resolve = done })
  return { promise, resolve }
}

function setup() {
  const offer: AppUpdate = {
    version: '0.2.0', body: 'A new release', kind: 'desktop',
    download: vi.fn(async (progress) => {
      progress({ event: 'Started', data: { contentLength: 100 } })
      progress({ event: 'Progress', data: { chunkLength: 100 } })
    }),
    install: vi.fn(async () => {}), close: vi.fn(async () => {}),
  }
  const driver: UpdateDriver = {
    check: vi.fn(async () => offer), beforeInstall: vi.fn(async () => {}), restart: vi.fn(async () => {}),
  }
  return { offer, driver, update: createAppUpdater(driver) }
}

describe('application updates', () => {

  it('downloads before disconnecting, then installs and offers restart', async () => {
    const { update, driver, offer } = setup()
    await update.check()
    const installing = update.install()
    expect(update.needsAction.value).toBe(false)
    await Promise.all([installing, update.install()])
    expect(offer.download).toHaveBeenCalledTimes(1)
    expect(vi.mocked(offer.download).mock.invocationCallOrder[0]).toBeLessThan(vi.mocked(driver.beforeInstall).mock.invocationCallOrder[0]!)
    expect(vi.mocked(driver.beforeInstall).mock.invocationCallOrder[0]).toBeLessThan(vi.mocked(offer.install).mock.invocationCallOrder[0]!)
    expect(update.downloaded.value).toBe(100)
    expect(update.status.value).toBe('ready')
    expect(update.needsAction.value).toBe(true)
    expect(offer.close).toHaveBeenCalledTimes(1)
    expect(driver.restart).not.toHaveBeenCalled()
    await update.restart()
    expect(driver.restart).toHaveBeenCalledTimes(1)
  })

  it('does not install if download verification or proxy cleanup fails, and allows retry', async () => {
    const { update, driver, offer } = setup()
    await update.check()
    vi.mocked(offer.download).mockRejectedValueOnce(new Error('Invalid signature'))
    await update.install()
    expect(update.error.value).toContain('Invalid signature')
    expect(update.needsAction.value).toBe(true)
    expect(driver.beforeInstall).not.toHaveBeenCalled()
    expect(offer.install).not.toHaveBeenCalled()
    vi.mocked(driver.beforeInstall).mockRejectedValueOnce(new Error('Proxy still active'))
    await update.install()
    expect(offer.install).not.toHaveBeenCalled()
    await update.install()
    expect(update.status.value).toBe('ready')
  })

  it('does not install a download that finishes after stop', async () => {
    const { update, offer } = setup()
    await update.check()
    const pending = deferred<void>()
    vi.mocked(offer.download).mockReturnValue(pending.promise)
    const installing = update.install()
    update.stop()
    expect(offer.close).not.toHaveBeenCalled()
    pending.resolve()
    await installing
    expect(offer.install).not.toHaveBeenCalled()
    expect(offer.close).toHaveBeenCalledTimes(1)
  })
})
