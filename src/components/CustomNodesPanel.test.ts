import { flushPromises, mount } from '@vue/test-utils'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { defineComponent, h, provide } from 'vue'
import { createDemoBackend } from '../lib/demo'
import { createStore, STORE } from '../lib/store'
import ProfilesView from '../views/ProfilesView.vue'
import AddProfileDialog from './AddProfileDialog.vue'

const cleanups: (() => void)[] = []
beforeEach(() => {
  vi.useFakeTimers({ toFake: ['Date', 'setTimeout', 'clearTimeout', 'setInterval', 'clearInterval'] })
})

afterEach(() => {
  cleanups.splice(0).forEach((stop) => stop())
  document.body.innerHTML = ''
  localStorage.clear()
  delete window.BillowQr
  delete window.__billowQrCallback
  vi.restoreAllMocks()
  vi.useRealTimers()
})

async function waitDemo(ms = 90) {
  await vi.advanceTimersByTimeAsync(ms)
  await flushPromises()
}

async function finishDemo<T>(operation: Promise<T>) {
  const [result] = await Promise.all([operation, waitDemo()])
  return result
}

async function setupProfiles(options?: { profiles?: boolean }) {
  const backend = createDemoBackend({ profiles: options?.profiles })
  const store = createStore(backend)
  await finishDemo(store.start())
  const Harness = defineComponent({
    setup() {
      provide(STORE, store)
      // App hosts the add dialog, where nodes are added by hand or imported.
      return () => [h(ProfilesView), h(AddProfileDialog)]
    },
  })
  const wrapper = mount(Harness, { attachTo: document.body })
  await flushPromises()
  cleanups.push(() => {
    wrapper.unmount()
    store.stop()
  })
  return { backend, store, wrapper }
}

function find<T extends HTMLElement = HTMLElement>(selector: string): T {
  const element = document.querySelector<T>(selector)
  if (!element) throw new Error(`missing ${selector}`)
  return element
}

async function setInput(selector: string, value: string) {
  const input = find<HTMLInputElement | HTMLTextAreaElement>(selector)
  input.value = value
  input.dispatchEvent(new Event('input', { bubbles: true }))
  input.dispatchEvent(new Event('change', { bubbles: true }))
  await flushPromises()
}

async function click(selector: string) {
  find(selector).click()
  await flushPromises()
}

async function openCustomNodesMoreItem(testId: string) {
  await click('[data-testid="custom-nodes-more"]')
  await click(`[data-testid="${testId}"]`)
}

async function openCustomNodeMenuItem(nodeId: string, testId: string) {
  await click(`[data-testid="custom-node-more-${nodeId}"]`)
  await click(`[data-testid="${testId}"]`)
}

describe('CustomNodesPanel & ProfilesView integration (R1–R7, R9)', () => {

  it('removes persistent quick-import bar and batch-imports share links with partial error isolation (including anytls://)', async () => {
    const { store } = await setupProfiles()

    // Persistent quick-import bar is removed in favor of unified Add modal & drag-and-drop
    expect(document.querySelector('form.quick-import')).toBeNull()

    // Staged custom-node import request auto-opens the import modal with live preview
    store.customNodeImportRequest.value = 'anytls://secret-pass@any.example.com:443?sni=any.example.com#AnyTLS-US'
    await flushPromises()

    expect(find('[data-testid="custom-import-preview"]').textContent).toContain('AnyTLS-US')

    // Multi-line batch input in the modal textarea isolates malformed lines while importing valid nodes
    await setInput(
      '[data-testid="custom-node-import-input"]',
      [
        'anytls://secret-pass@any.example.com:443?sni=any.example.com#AnyTLS-US',
        'not-a-valid-uri-line',
        'vless://11111111-1111-1111-1111-111111111111@vless.example.com:443?security=tls&sni=vless.example.com#VLESS-JP',
      ].join('\n'),
    )
    await waitDemo(160)

    expect(find('[data-testid="custom-import-preview"]').textContent).toContain('AnyTLS-US')
    expect(find('[data-testid="custom-import-preview"]').textContent).toContain('VLESS-JP')
    expect(find('[data-testid="custom-import-errors"]').textContent).toContain('1')

    await click('[data-testid="custom-node-import-confirm"]')
    await waitDemo()

    expect(store.customNodes.value.nodes.map((n) => n.name)).toEqual(['AnyTLS-US', 'VLESS-JP'])
    expect(store.customNodes.value.nodes[0]?.protocol).toBe('anytls')
    const panel = find('[data-testid="custom-nodes-panel"]')
    expect(panel.textContent).toContain('AnyTLS-US')
    expect(panel.textContent).toContain('ANYTLS')
    expect(panel.textContent).toContain('通过当前订阅中转')
  })

  it('rejects chain proxy cycles and surfaces an inline error without closing the modal', async () => {
    const { store } = await setupProfiles()

    await finishDemo(store.importCustomNodes(
      [
        'socks5://1.1.1.1:1080#Hop-A',
        'socks5://2.2.2.2:1080#Hop-B',
      ].join('\n'),
      { kind: 'direct' },
    ))

    const [nodeA, nodeB] = store.customNodes.value.nodes
    expect(nodeA).toBeTruthy()
    expect(nodeB).toBeTruthy()

    // Chain A -> B succeeds
    await finishDemo(store.saveCustomNode({
      id: nodeA!.id,
      name: nodeA!.name,
      enabled: true,
      note: '',
      dialer: { kind: 'custom_node', id: nodeB!.id },
      raw_yaml: nodeA!.raw_yaml,
    }))
    expect(find('[data-testid="custom-nodes-panel"]').textContent).toContain('经自建节点「Hop-B」中转')

    // Now edit B -> A via card overflow menu & modal; backend must reject the cycle and keep modal open with error
    await openCustomNodeMenuItem(nodeB!.id, `edit-custom-node-${nodeB!.id}`)
    const dialerTrigger = find('[data-testid="custom-node-dialer"] button')
    dialerTrigger.click()
    await flushPromises()
    const options = [...document.querySelectorAll<HTMLElement>('[role="option"]')]
    const hopAOption = options.find((el) => el.textContent?.includes('Hop-A'))
    expect(hopAOption).toBeTruthy()
    hopAOption!.click()
    await flushPromises()

    await click('[data-testid="custom-node-save"]')
    await waitDemo()

    const errorEl = find('[data-testid="custom-node-edit-error"]')
    expect(errorEl.textContent).toContain('循环')
    // Modal stays open and B remains direct
    expect(store.customNodes.value.nodes.find((n) => n.id === nodeB!.id)?.dialer.kind).toBe('direct')
  })

  it('configures AI preset and custom domain landing rules in LandingRulesModal', async () => {
    const { store } = await setupProfiles()
    await finishDemo(store.importCustomNodes('socks5://1.2.3.4:1080#Landing-US', { kind: 'profile_group', group: null }))

    await openCustomNodesMoreItem('open-landing-rules')
    await click('[data-testid="landing-preset-ai"]')
    await setInput('[data-testid="landing-domain-input"]', 'api.custom-ai.example')
    await click('[data-testid="landing-domain-add"]')
    await click('[data-testid="landing-rules-save"]')
    await waitDemo()

    const rules = store.customNodes.value.rules
    expect(store.customNodes.value.rules_enabled).toBe(true)
    expect(rules.some((r) => r.rule.kind === 'preset' && r.rule.id === 'ai')).toBe(true)
    expect(rules.some((r) => r.rule.kind === 'domain' && r.rule.pattern === 'api.custom-ai.example')).toBe(true)
  })

  it('warns about affected chained nodes and landing rules before disabling or deleting a referenced node, and preserves missing dialer in edit modal (R1, R3)', async () => {
    const { store } = await setupProfiles()
    await finishDemo(store.importCustomNodes(
      [
        'socks5://1.1.1.1:1080#Exit-A',
        'socks5://2.2.2.2:1080#Relay-B',
      ].join('\n'),
      { kind: 'direct' },
    ))

    const [exitA, relayB] = store.customNodes.value.nodes
    // Exit-A chains through Relay-B, and a landing rule also targets Relay-B
    await finishDemo(store.saveCustomNode({
      id: exitA!.id,
      name: exitA!.name,
      enabled: true,
      note: '',
      dialer: { kind: 'custom_node', id: relayB!.id },
      raw_yaml: exitA!.raw_yaml,
    }))
    await finishDemo(store.saveLandingRules(true, [
      { id: '', enabled: true, rule: { kind: 'domain', pattern: 'openai.com' }, target: { kind: 'custom_node', id: relayB!.id } },
    ]))

    // Disabling Relay-B prompts with impacted chained node and landing rule
    await click(`[data-testid="toggle-custom-node-${relayB!.id}"]`)
    const disableImpact = find('[data-testid="disable-custom-node-impact"]')
    expect(disableImpact.textContent).toContain('Exit-A')
    expect(disableImpact.textContent).toContain('openai.com')
    await click('[data-testid="confirm-disable-custom-node"]')
    await waitDemo()
    expect(store.customNodes.value.nodes.find((n) => n.id === relayB!.id)?.enabled).toBe(false)
    expect(find('.custom-hop-warning').textContent).toContain('前置已停用')

    // Deleting Relay-B via card overflow menu prompts with impacted chained node and landing rule
    await openCustomNodeMenuItem(relayB!.id, `delete-custom-node-${relayB!.id}`)
    const deleteImpact = find('[data-testid="delete-custom-node-impact"]')
    expect(deleteImpact.textContent).toContain('Exit-A')
    expect(deleteImpact.textContent).toContain('openai.com')
    await click('[data-testid="confirm-delete-custom-node"]')
    await waitDemo()
    expect(store.customNodes.value.nodes.some((n) => n.id === relayB!.id)).toBe(false)
    expect(find('.custom-hop-warning').textContent).toContain('前置已删除')

    // Editing Exit-A preserves the deleted dialer label instead of showing 未选择 and displays a warning
    await openCustomNodeMenuItem(exitA!.id, `edit-custom-node-${exitA!.id}`)
    expect(find('[data-testid="custom-node-dialer"] button').textContent).toContain('已删除')
    expect(find('[data-testid="custom-node-dialer-warning"]').textContent).toContain('已删除')
  })

  it('T7: edits VLESS Reality node via 9-protocol visual form while losslessly preserving extension YAML keys', async () => {
    const { store } = await setupProfiles()
    const vlessYaml = [
      'name: VLESS-Reality-JP',
      'type: vless',
      'server: jp.example.com',
      'port: 443',
      'uuid: 11111111-1111-1111-1111-111111111111',
      'flow: xtls-rprx-vision',
      'tls: true',
      'servername: www.microsoft.com',
      'client-fingerprint: chrome',
      'reality-opts:',
      '  public-key: pubkey123',
      '  short-id: abcd',
      '  support-x25519mlkem768: true',
      'tfo: true',
      'smux:',
      '  enabled: true',
    ].join('\n')

    await finishDemo(store.saveCustomNode({
      name: 'VLESS-Reality-JP',
      enabled: true,
      note: '',
      dialer: { kind: 'direct' },
      raw_yaml: vlessYaml,
    }))
    // Preserve exact indented YAML (matching Rust backend output; demo stripDialerFromYaml trims indentation)
    store.snapshot.value = {
      ...store.snapshot.value,
      custom_nodes: {
        ...store.snapshot.value.custom_nodes,
        nodes: store.snapshot.value.custom_nodes.nodes.map((n) =>
          n.name === 'VLESS-Reality-JP' ? { ...n, raw_yaml: vlessYaml } : n,
        ),
      },
    }
    await flushPromises()
    const node = store.customNodes.value.nodes[0]!
    const saveSpy = vi.spyOn(store, 'saveCustomNode')
    await openCustomNodeMenuItem(node.id, `edit-custom-node-${node.id}`)

    expect(find<HTMLInputElement>('[data-testid="custom-node-uuid"]').value).toBe('11111111-1111-1111-1111-111111111111')
    expect(find<HTMLInputElement>('[data-testid="custom-node-sni"]').value).toBe('www.microsoft.com')
    expect(find<HTMLInputElement>('[data-testid="custom-node-reality-public-key"]').value).toBe('pubkey123')
    expect(find('[data-testid="custom-node-extra-keys-hint"]').textContent).toContain('3')

    await setInput('[data-testid="custom-node-sni"]', 'cdn.microsoft.com')
    await click('[data-testid="custom-node-save"]')
    await waitDemo()

    const submittedYaml = saveSpy.mock.calls.at(-1)?.[0]?.raw_yaml ?? ''
    expect(submittedYaml).toContain('servername: cdn.microsoft.com')
    expect(submittedYaml).toContain('public-key: pubkey123')
    expect(submittedYaml).toContain('support-x25519mlkem768: true')
    expect(submittedYaml).toContain('tfo: true')
    expect(submittedYaml).toContain('smux:')
    saveSpy.mockRestore()
  })
})
