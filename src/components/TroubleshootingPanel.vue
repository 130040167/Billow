<script lang="ts">
import { reactive } from 'vue'
import type { Store } from '../lib/store'
import type { Findings, Probe } from '../lib/troubleshooting'

interface Progress {
  /** Connection the findings were collected on; another one makes them outdated. */
  session: string
  /** What the user typed, and the domain the findings belong to. */
  input: string
  domain: string
  findings: Findings
  running: Probe | null
  /** The connection dropped during the run. */
  interrupted: boolean
  at: number
}

// Shared by every panel of a store, so results survive page jumps. Memory only:
// it holds domains and addresses.
const progress = new WeakMap<Store, Progress>()

function progressOf(store: Store): Progress {
  let state = progress.get(store)
  if (!state) {
    state = reactive<Progress>({ session: '', input: '', domain: '', findings: {}, running: null, interrupted: false, at: 0 })
    progress.set(store, state)
  }
  return state
}
</script>

<script setup lang="ts">
import { computed, onBeforeUnmount, ref, watch } from 'vue'
import { formatClock } from '../lib/format'
import { tr } from '../lib/i18n'
import { useStore } from '../lib/store'
import {
  assess,
  checkStatusLabel,
  connectionsOf,
  dnsFinding,
  hasConnectionFilter,
  routeFacts,
  serviceFinding,
  type CheckItem,
  type Conclusion,
  type FixId,
} from '../lib/troubleshooting'
import { isCancellation, isMeasured } from '../lib/toolResults'
import { parseDnsInput } from '../lib/types'
import { useServerMode } from '../lib/webSession'
import Icon from './Icon.vue'
import Menu, { type MenuItem } from './Menu.vue'
import ConnectButton from './network-check/ConnectButton.vue'
import { useRunFocus } from './network-check/keepFocus'

/**
 * Connection troubleshooting (R8): an optional address and one button. The answer
 * is one sentence first, then the cause with its way out; every single check stays
 * folded below. Kernel and takeover are judged from the live state, so a problem
 * there shows before anything runs. The checks never switch nodes or settings.
 */
const store = useStore()
const server = useServerMode()
const snap = store.snapshot
const state = progressOf(store)
const root = ref<HTMLElement | null>(null)
useRunFocus(root, () => state.running !== null)
const inputError = ref('')

const session = computed(() => JSON.stringify([
  store.connectionSessionId.value, snap.value.active_id, store.exitIpSignature.value, snap.value.kernel_running, snap.value.mode,
]))
const filtered = computed(() => hasConnectionFilter(store.connectionReturn.value)
  || store.diagnosticTarget.value?.kind === 'connection-search')
const canProbe = computed(() => snap.value.connected && snap.value.kernel_running && snap.value.packet_controller_ready !== false)
const hasFindings = computed(() => Object.keys(state.findings).length > 0)
const report = computed(() => assess({
  snap: snap.value,
  isIos: store.isIos.value,
  server: server.value,
  filtered: filtered.value,
  findings: state.findings,
  domain: state.domain,
  running: state.running,
  stale: hasFindings.value && state.session !== session.value,
}))

const conclusion = computed(() => report.value.conclusion)
const connected = computed(() => snap.value.connected)
/** Before the first run there is nothing to say, unless the live state already shows a problem. */
const answered = computed(() => conclusion.value.status !== 'todo' || !connected.value)
/** Whether it works, in a few words; the cause follows on its own line. */
const verdict = computed(() => {
  const { status, text } = conclusion.value
  if (status === 'fail') return tr('连接有问题')
  if (status === 'ok') return tr('连接正常')
  if (status === 'running') return tr('正在检查：{0}', { 0: report.value.items.find((item) => item.status === 'running')?.title ?? '' })
  return text
})
const cause = computed(() => (verdict.value === conclusion.value.text ? '' : conclusion.value.text))
const issues = computed(() => report.value.items.filter((item) => item.status === 'fail' || item.status === 'warn').length)
const detailsOpen = ref(false)
/** A page has one main button: once a cause is found, that is its way out. */
const fixLeads = computed(() => conclusion.value.status === 'fail' && Boolean(conclusion.value.fix))

/** Checks that have not run share one line. */
const listed = computed(() => report.value.items.filter((item) => item.status !== 'todo'))
const pending = computed(() => {
  // Before the first run the conclusion already names what is left to check.
  if (report.value.conclusion.status === 'todo' && canProbe.value) return ''
  const names = report.value.items.filter((item) => item.status === 'todo').map((item) => item.title).join(tr('、'))
  // Offline, the answer above already says that a connection comes first.
  return names ? tr('未检查：{0}', { 0: names }) : ''
})

// ── Run ──

/** Resolved when no domain is given: it has stable records everywhere. */
const SAMPLE_DOMAIN = 'example.com'
let generation = 0
let exitRequest: AbortController | undefined

async function check(step: Probe, target: string, current: () => boolean) {
  const { findings } = state
  if (step === 'dns') {
    const ipv4 = await store.dnsQuery(target, 'A')
    let found = dnsFinding(ipv4)
    let addresses = ipv4.answers.filter((answer) => answer.type === 'A')
    if (found === 'empty' && current()) {
      const ipv6 = await store.dnsQuery(target, 'AAAA')
      if (dnsFinding(ipv6, 'AAAA') === 'ok') {
        found = 'ok'
        addresses = ipv6.answers.filter((answer) => answer.type === 'AAAA')
      }
    }
    if (!current()) return
    findings.addresses = addresses.map((answer) => answer.value)
    findings.dns = found
  } else if (step === 'route') {
    // Polling away from the Connections page only carries the count, so ask for the rows.
    const live = await store.backend.state(true).catch(() => null)
    if (!current()) return
    const rows = connectionsOf(target, live?.connections ?? [], store.closedConnections.value)
    const latest = rows.open[0] ?? rows.closed[0]
    findings.recent = { open: rows.open.length, closed: rows.closed.length, unreadable: !live || Boolean(live.connections_error) }
    const needsRules = !latest && snap.value.mode === 'rule'
    const match = needsRules ? await store.matchRule({ target, resolve_dns: true }) : null
    if (!current()) return
    findings.routeFacts = routeFacts(snap.value, latest, match)
    findings.route = 'ok'
  } else if (step === 'exit') {
    exitRequest = new AbortController()
    const { ip } = await store.backend.exitIp(exitRequest.signal)
    if (!current()) return
    findings.exitIp = ip
    findings.exit = ip ? 'ok' : 'unknown'
  } else {
    const results = await store.serviceProbe(null, null, store.nextProbeRunId())
    if (!current()) return
    const measured = results.filter(isMeasured)
    findings.serviceTotal = measured.length
    findings.serviceIssues = measured.filter((row) => row.status !== 'available').map((row) => row.name)
    findings.services = serviceFinding(results)
  }
}

async function start() {
  if (state.running || !canProbe.value) return
  inputError.value = ''
  const parsed = parseDnsInput(state.input)
  if (parsed.problem && parsed.problem !== 'empty') {
    inputError.value = parsed.problem === 'ip' ? tr('这是 IP 地址，请输入域名') : tr('域名格式无效，例如 example.com')
    return
  }
  const domain = parsed.name ?? ''
  const run = ++generation
  const current = () => run === generation
  Object.assign(state, { session: session.value, input: domain, domain, findings: {}, interrupted: false, at: 0 })
  const steps: Probe[] = domain ? ['dns', 'route', 'exit', 'services'] : ['dns', 'exit', 'services']
  for (const step of steps) {
    state.running = step
    try {
      await check(step, domain || SAMPLE_DOMAIN, current)
    } catch (error) {
      const message = error instanceof Error ? error.message : String(error)
      if (current()) state.findings[step] = isCancellation(message) ? 'cancelled' : 'failed'
    }
    if (!current()) return
  }
  exitRequest = undefined
  state.running = null
  state.at = Date.now()
}

function cancel() {
  const step = state.running
  if (!step) return
  generation += 1
  if (step === 'services') void store.cancelServiceProbe()
  exitRequest?.abort()
  exitRequest = undefined
  state.findings[step] = 'cancelled'
  state.running = null
  state.at = Date.now()
}

watch(canProbe, (ready) => {
  if (ready || !state.running) return
  cancel()
  state.interrupted = true
})

// Consume the initial request after the async chunk has loaded, then subsequent
// requests from Home, Diagnostics, the command palette or the tray.
watch(
  store.troubleshootingRequest,
  (request) => {
    if (!request) return
    store.clearTroubleshooting()
    inputError.value = ''
    if (request.start) void start()
  },
  { immediate: true },
)

onBeforeUnmount(() => {
  cancel()
})

// ── Follow-ups ──

function visit(navigate: () => void) {
  cancel()
  navigate()
}

function showConnections() {
  if (filtered.value) {
    store.connectionReturn.value = null
    if (store.diagnosticTarget.value?.kind === 'connection-search') store.diagnosticTarget.value = null
  }
  visit(() => (state.domain && state.findings.recent ? store.openConnectionSearch(state.domain) : store.go('connections')))
}

const FIXES: Record<FixId, { label: () => string; run: () => void }> = {
  logs: { label: () => tr('查看日志'), run: () => visit(() => store.go('logs')) },
  tun: { label: () => tr('TUN 设置'), run: () => visit(() => store.openSettings('tun')) },
  apps: { label: () => tr('应用分流'), run: () => visit(() => store.go('apps')) },
  mode: { label: () => tr('切换模式'), run: () => visit(() => store.go('home')) },
  nodes: { label: () => tr('更换节点'), run: () => visit(() => store.go('proxies')) },
  dns: { label: () => tr('DNS 设置'), run: () => visit(() => store.openSettings('dns')) },
  'dns-query': { label: () => tr('查询其他记录'), run: () => visit(() => store.openDnsQuery(state.domain)) },
  connections: { label: () => (filtered.value ? tr('清除筛选并查看连接') : tr('查看活动连接')), run: showConnections },
  rules: {
    label: () => tr('查看规则'),
    run: () => visit(() => (state.domain ? store.openRuleMatch({ target: state.domain }) : store.go('rules'))),
  },
  services: { label: () => tr('查看各项服务'), run: () => visit(() => store.openNetworkCheck('services')) },
}

/** `cancelled` keeps the neutral base style of the conclusion and the rows. */
const ICONS: Record<Conclusion['status'], string> = { ok: 'check-circle', fail: 'alert', warn: 'alert', unknown: 'help', cancelled: 'info', todo: 'clock', running: 'clock' }

function copy() {
  const lines = report.value.items.map((item) => [item.title, checkStatusLabel(item.status), item.safe].filter(Boolean).join(' · '))
  void store.copyText([report.value.conclusion.safe, ...lines].join('\n'), tr('已复制脱敏排障摘要'))
}

/** The next step stays in the row of a problem; looking around after a passed check goes to the menu. */
function inline(item: CheckItem): boolean {
  if (!item.fix || item.fix === report.value.conclusion.fix || item.status === 'ok') return false
  return item.fix !== 'connections' || filtered.value
}
const moreOpen = ref(false)
const moreAnchor = ref<HTMLElement | null>(null)
const moreItems = computed<MenuItem[]>(() => [
  ...listed.value
    .filter((item) => item.fix && item.fix !== report.value.conclusion.fix && !inline(item))
    .map((item) => ({ id: item.fix!, label: FIXES[item.fix!].label(), testId: `trouble-${item.fix}` })),
  { id: 'copy', label: tr('复制脱敏摘要'), icon: 'copy', testId: 'trouble-copy' },
])
function onMore(item: MenuItem) {
  moreOpen.value = false
  if (item.id === 'copy') copy()
  else FIXES[item.id as FixId].run()
}
</script>

<template>
  <div ref="root" class="trouble" data-testid="troubleshooting">
    <!-- Without a connection there is nothing to check yet; the answer below says so and connects. -->
    <form v-if="connected" class="trouble-form" @submit.prevent="start">
      <label class="sr-only" for="trouble-domain">{{ tr('打不开的网址（可选）') }}</label>
      <input
        id="trouble-domain" v-model="state.input" class="input" type="text" inputmode="url" autocomplete="off" autocapitalize="none" spellcheck="false"
        :placeholder="tr('打不开的网址（可选）')" :disabled="!!state.running" :aria-invalid="inputError ? 'true' : undefined" data-testid="trouble-domain"
        :aria-describedby="inputError ? 'trouble-domain-error' : undefined"
        @input="inputError = ''"
      />
      <button v-if="state.running" type="button" class="btn" data-run-button data-testid="trouble-cancel" @click="cancel">{{ tr('取消检查') }}</button>
      <button v-else type="submit" class="btn" :class="{ primary: !fixLeads }" data-run-button data-testid="trouble-start" :disabled="!canProbe">
        {{ hasFindings ? tr('重新检查') : tr('开始检查') }}
      </button>
      <p v-if="inputError" id="trouble-domain-error" class="field-error small" role="alert" data-testid="trouble-domain-error"><Icon name="alert" :size="13" /> {{ inputError }}</p>
    </form>

    <div v-if="answered" class="trouble-answer" :class="conclusion.status" :data-status="conclusion.status" data-testid="trouble-conclusion">
      <span v-if="state.running" class="spinner sm" aria-hidden="true" />
      <Icon v-else :name="ICONS[conclusion.status]" :size="20" class="mark" />
      <div class="trouble-answer-main">
        <div role="status">
          <strong>{{ verdict }}</strong>
          <p v-if="cause" class="trouble-cause">{{ cause }}</p>
        </div>
        <p v-if="state.interrupted" class="small" data-testid="trouble-interrupted">{{ tr('连接中途断开，检查已停止，已完成的结果保留在下方') }}</p>
        <p v-else-if="state.at && !state.running" class="small muted">{{ tr('检查于 {0}', { 0: formatClock(state.at) }) }}</p>
        <div v-if="!connected || conclusion.fix" class="trouble-fixes">
          <ConnectButton v-if="!connected" data-testid="trouble-connect" />
          <button v-else-if="conclusion.fix === 'tun'" type="button" class="btn primary" :disabled="store.busy.proxy" data-testid="trouble-system-proxy" @click="store.setSystemProxy(true)">
            {{ tr('开启系统代理') }}
          </button>
          <button
            v-if="conclusion.fix"
            type="button"
            class="btn"
            :class="{ primary: fixLeads && connected && conclusion.fix !== 'tun' }"
            :data-testid="`trouble-${conclusion.fix}`"
            @click="FIXES[conclusion.fix].run()"
          >{{ FIXES[conclusion.fix].label() }}</button>
        </div>
      </div>
      <div v-if="!state.running" ref="moreAnchor" class="menu-anchor">
        <button
          type="button" class="icon-btn menu-trigger" aria-haspopup="menu" :aria-expanded="moreOpen" :aria-label="tr('更多操作')" :title="tr('更多操作')"
          data-testid="trouble-more" @click="moreOpen = !moreOpen"
        ><Icon name="more" :size="16" /></button>
        <Menu :open="moreOpen" :items="moreItems" :label="tr('更多操作')" :anchor="moreAnchor" @select="onMore" @close="moreOpen = false" />
      </div>
    </div>

    <details v-if="answered" class="trouble-details" :open="detailsOpen" data-testid="trouble-details" @toggle="detailsOpen = ($event.target as HTMLDetailsElement).open">
      <summary>
        <span class="grow">{{ tr('检查详情') }}</span>
        <span v-if="issues" class="small muted">{{ tr('{0} 项有问题', { 0: issues }) }}</span>
        <Icon name="chevron-right" :size="16" class="trouble-chevron" />
      </summary>
      <ul>
        <li v-for="item in listed" :key="item.id" :class="item.status" :data-check="item.id" :data-status="item.status">
          <span v-if="item.status === 'running'" class="spinner xs mark" aria-hidden="true" />
          <Icon v-else :name="ICONS[item.status]" :size="16" class="mark" :title="checkStatusLabel(item.status)" />
          <span class="trouble-check">{{ item.title }}</span>
          <span :class="!item.text || item.status === 'running' ? 'small state' : 'sr-only'">{{ checkStatusLabel(item.status) }}</span>
          <p v-if="item.text && item.status !== 'running'" class="small">{{ item.text }}</p>
          <button v-if="item.fix && inline(item)" class="link-btn small" type="button" :data-testid="`trouble-${item.fix}`" @click="FIXES[item.fix].run()">
            {{ FIXES[item.fix].label() }}
          </button>
        </li>
      </ul>
      <p v-if="pending" class="small muted trouble-pending" data-testid="trouble-pending">{{ pending }}</p>
    </details>
  </div>
</template>

<style scoped>
.trouble {
  container-type: inline-size;
  min-width: 0;
  overflow-wrap: anywhere;
}
.trouble p {
  margin: 0;
}
.trouble-form {
  display: grid;
  grid-template-columns: minmax(0, 1fr) auto;
  gap: 8px 10px;
  padding: 16px var(--row-pad-x);
}
.trouble-form .input {
  width: 100%;
  min-width: 0;
}
.trouble-form .btn {
  min-width: 104px;
}
.trouble-form .field-error {
  grid-column: 1 / -1;
}
.trouble-answer {
  display: flex;
  align-items: flex-start;
  gap: 12px;
  padding: 18px var(--row-pad-x);
}
.trouble-form + .trouble-answer {
  border-top: 1px solid var(--separator);
}
.trouble-answer > .mark,
.trouble-answer > .spinner {
  flex: none;
  margin-top: 2px;
}
.trouble-answer-main {
  display: grid;
  flex: 1 1 0;
  gap: 4px;
  min-width: 0;
}
.trouble-answer strong {
  display: block;
  font-size: var(--text-lg);
  font-weight: 620;
  line-height: 1.4;
  text-wrap: pretty;
}
.trouble-cause {
  color: var(--text-2);
  line-height: 1.5;
  text-wrap: pretty;
}
.trouble-fixes {
  display: flex;
  flex-wrap: wrap;
  gap: 8px;
  margin-top: 10px;
}
.trouble-answer > .menu-anchor {
  flex: none;
  margin: -4px -8px 0 0;
}
.mark {
  color: var(--text-3);
}
.fail > .mark {
  color: var(--poor-ink);
}
:is(.warn, .unknown) > .mark {
  color: var(--fair-ink);
}
.ok > .mark {
  color: var(--good-ink);
}
.trouble-details {
  border-top: 1px solid var(--separator);
}
.trouble-details summary {
  display: flex;
  align-items: center;
  gap: 10px;
  min-height: var(--row-min-h);
  padding: 8px var(--row-pad-x);
  cursor: pointer;
  list-style: none;
}
.trouble-details summary::-webkit-details-marker {
  display: none;
}
.trouble-details summary:hover {
  background: var(--hover);
}
.trouble-details summary:focus-visible {
  outline-offset: -3px;
  border-radius: var(--radius-card);
}
.trouble-chevron {
  flex: none;
  color: var(--text-4);
  transition: transform var(--dur-base) var(--ease);
}
.trouble-details[open] .trouble-chevron {
  transform: rotate(90deg);
}
.trouble-details ul {
  margin: 0;
  padding: 0 var(--row-pad-x) 10px;
  list-style: none;
}
.trouble-details li {
  display: grid;
  grid-template-columns: 16px minmax(0, 1fr) auto;
  gap: 2px 12px;
  align-items: center;
  min-height: 38px;
  padding: 7px 0;
}
.state,
.trouble-details li p {
  color: var(--text-3);
}
.trouble-details li p {
  grid-column: 2 / -1;
  grid-row: 2;
}
.trouble-details li .link-btn {
  grid-area: 1 / 3;
  max-width: min(40vw, 180px);
  min-height: 32px;
  margin-block: -6px;
  font-size: var(--text-sm);
  text-align: right;
}
.trouble-pending {
  padding: 0 var(--row-pad-x) 14px calc(var(--row-pad-x) + 28px);
}
/* With room to spare, name and finding share a line. */
@container (min-width: 560px) {
  .trouble-details li {
    grid-template-columns: 16px 8.5em minmax(0, 1fr) auto;
  }
  .trouble-details li p {
    grid-area: 1 / 3;
  }
  .trouble-details li .state {
    grid-column: 3 / -1;
  }
  .trouble-details li .link-btn {
    grid-area: 1 / 4;
  }
}
/* Phones give the address and the button a line each. */
@container (max-width: 480px) {
  .trouble-form {
    grid-template-columns: minmax(0, 1fr);
  }
  .trouble-form .input,
  .trouble .btn {
    min-height: var(--touch-min);
  }
  .trouble-fixes .btn {
    flex: 1 1 auto;
  }
}
@media (pointer: coarse), (max-width: 759px) {
  .trouble-details li {
    padding-block: 10px;
  }
  .trouble-details li .link-btn {
    min-height: var(--touch-min);
    margin-block: -9px;
  }
}
@media (prefers-reduced-motion: reduce) {
  .trouble-chevron {
    transition: none;
  }
}
</style>
