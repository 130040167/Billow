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
import { computed, defineComponent, h, onBeforeUnmount, ref, watch } from 'vue'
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
import Modal from './Modal.vue'
import ConnectButton from './network-check/ConnectButton.vue'
import { useRunFocus } from './network-check/keepFocus'

/**
 * Connection troubleshooting (R8). Kernel and takeover are judged from the live
 * state as soon as it opens; one click then checks DNS, the exit and the
 * services. It never switches nodes or changes settings.
 */
const props = withDefaults(defineProps<{ embedded?: boolean }>(), { embedded: false })
const store = useStore()
const server = useServerMode()
const snap = store.snapshot
const state = progressOf(store)
const opened = ref(props.embedded)
const root = ref<HTMLElement | null>(null)

const PanelShell = defineComponent({
  setup(_, { slots }) {
    return () =>
      props.embedded
        ? h('div', { class: 'diag-embed-shell' }, [
            slots.default?.(),
            slots.footer ? h('footer', { class: 'diag-embed-footer' }, slots.footer()) : null,
          ])
        : h(
            Modal,
            {
              open: opened.value,
              title: tr('连接排障'),
              detent: 'medium',
              onClose: () => close(),
            },
            slots,
          )
  },
})
/** One button: connect, start or cancel. Beside the field on the page, in the footer of the dialog. */
const RunButton = defineComponent({
  setup: () => () => {
    if (state.running) {
      return h('button', { type: 'button', class: 'btn', 'data-run-button': '', 'data-testid': 'trouble-cancel', onClick: cancel }, [
        h(Icon, { name: 'stop', size: 14 }), tr('取消检查'),
      ])
    }
    if (!snap.value.connected) return h(ConnectButton, { 'data-testid': 'trouble-connect', onLeave: close })
    return h('button', {
      type: 'button', class: 'btn primary', 'data-run-button': '', 'data-testid': 'trouble-start', disabled: !canProbe.value, onClick: start,
    }, hasFindings.value ? tr('重新检查') : tr('开始检查'))
  },
})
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

/** Checks that have not run share one line. */
const listed = computed(() => report.value.items.filter((item) => item.status !== 'todo'))
const pending = computed(() => {
  // Before the first run the conclusion already names what is left to check.
  if (report.value.conclusion.status === 'todo' && canProbe.value) return ''
  const names = report.value.items.filter((item) => item.status === 'todo').map((item) => item.title).join(tr('、'))
  if (!names) return ''
  return canProbe.value ? tr('未检查：{0}', { 0: names }) : tr('需要先连接：{0}', { 0: names })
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
  if (ready || !opened.value || !state.running) return
  cancel()
  state.interrupted = true
})

function close() {
  cancel()
  if (!props.embedded) opened.value = false
}

// Consume the initial request after the async chunk has loaded, then subsequent
// requests from Home, Diagnostics, the command palette or the tray.
watch(
  store.troubleshootingRequest,
  (request) => {
    if (!request) return
    store.clearTroubleshooting()
    inputError.value = ''
    opened.value = true
    if (request.start) void start()
  },
  { immediate: true },
)

onBeforeUnmount(() => {
  if (opened.value) cancel()
})

// ── Follow-ups ──

function visit(navigate: () => void) {
  close()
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
/** Beside the run button in both layouts. */
const MoreMenu = defineComponent({
  setup: () => () => h('div', { ref: moreAnchor, class: 'menu-anchor' }, [
    h('button', {
      type: 'button', class: 'icon-btn menu-trigger', 'aria-haspopup': 'menu', 'aria-expanded': moreOpen.value,
      'aria-label': tr('更多操作'), title: tr('更多操作'), 'data-testid': 'trouble-more', onClick: () => { moreOpen.value = !moreOpen.value },
    }, h(Icon, { name: 'more', size: 16 })),
    h(Menu, {
      open: moreOpen.value, items: moreItems.value, label: tr('更多操作'), anchor: moreAnchor.value,
      onSelect: onMore, onClose: () => { moreOpen.value = false },
    }),
  ]),
})
</script>

<template>
  <PanelShell>
    <div ref="root" class="checks" :class="{ embedded }" data-testid="troubleshooting">
      <div class="conclusion" :class="report.conclusion.status" :data-status="report.conclusion.status" role="status" data-testid="trouble-conclusion">
        <span v-if="state.running" class="spinner sm" aria-hidden="true" />
        <Icon v-else :name="ICONS[report.conclusion.status]" :size="18" />
        <div class="min0">
          <strong>{{ report.conclusion.text }}</strong>
          <p v-if="state.interrupted" class="small" data-testid="trouble-interrupted">{{ tr('连接中途断开，检查已停止，已完成的结果保留在下方') }}</p>
          <p v-else-if="state.at && !state.running" class="small muted">{{ tr('检查于 {0}', { 0: formatClock(state.at) }) }}</p>
          <button
            v-if="report.conclusion.fix"
            class="link-btn small next"
            type="button"
            :data-testid="`trouble-${report.conclusion.fix}`"
            @click="FIXES[report.conclusion.fix].run()"
          >{{ FIXES[report.conclusion.fix].label() }}</button>
        </div>
      </div>

      <form :class="{ inline: embedded }" @submit.prevent="start">
        <label class="sr-only" for="trouble-domain">{{ tr('无法访问的域名（可选）') }}</label>
        <input
          id="trouble-domain" v-model="state.input" class="input" type="text" inputmode="url" autocomplete="off" autocapitalize="none" spellcheck="false"
          :placeholder="tr('无法访问的域名（可选）')" :disabled="!!state.running" :aria-invalid="inputError ? 'true' : undefined" data-testid="trouble-domain"
          :aria-describedby="inputError ? 'trouble-domain-error' : undefined"
          @input="inputError = ''"
        />
        <template v-if="embedded"><RunButton /><MoreMenu /></template>
        <p v-if="inputError" id="trouble-domain-error" class="field-error small" role="alert" data-testid="trouble-domain-error"><Icon name="alert" :size="13" /> {{ inputError }}</p>
      </form>

      <ul>
        <li v-for="item in listed" :key="item.id" :class="item.status" :data-check="item.id" :data-status="item.status">
          <span v-if="item.status === 'running'" class="spinner xs mark" aria-hidden="true" />
          <Icon v-else :name="ICONS[item.status]" :size="15" class="mark" :title="checkStatusLabel(item.status)" />
          <strong>{{ item.title }}</strong>
          <span :class="!item.text || item.status === 'running' ? 'small state' : 'sr-only'">{{ checkStatusLabel(item.status) }}</span>
          <p v-if="item.text && item.status !== 'running'" class="small">{{ item.text }}</p>
          <button v-if="item.fix && inline(item)" class="link-btn small" type="button" :data-testid="`trouble-${item.fix}`" @click="FIXES[item.fix].run()">
            {{ FIXES[item.fix].label() }}
          </button>
        </li>
      </ul>
      <p v-if="pending" class="small muted" data-testid="trouble-pending">{{ pending }}</p>
    </div>
    <template v-if="!embedded" #footer>
      <MoreMenu />
      <RunButton />
    </template>
  </PanelShell>
</template>

<style scoped>
.checks {
  container-type: inline-size;
  display: grid;
  gap: 14px;
  min-width: 0;
  overflow-wrap: anywhere;
}
/* On the page the finding stays close to its action on wide windows. */
.checks.embedded {
  max-width: 760px;
}
.checks p {
  margin: 0;
}
.conclusion {
  display: flex;
  gap: 9px;
  align-items: flex-start;
}
.conclusion .icon,
.conclusion .spinner {
  flex: none;
  margin-top: 2px;
}
.conclusion strong {
  display: block;
  text-wrap: balance;
  font-size: var(--text-lg);
  font-weight: 620;
  line-height: 1.4;
}
.conclusion p {
  margin-top: 4px;
}
.checks form {
  display: grid;
  gap: 6px;
  min-width: 0;
}
.checks form .input {
  width: 100%;
  min-width: 0;
}
.checks form.inline {
  grid-template-columns: minmax(0, 420px) auto auto;
  align-items: center;
  justify-content: start;
}
.checks form.inline .field-error {
  grid-column: 1 / -1;
}
.next {
  margin-top: 6px;
}
.checks ul {
  margin: 0;
  padding: 0;
  list-style: none;
}
.checks li {
  display: grid;
  grid-template-columns: 15px minmax(0, 1fr) auto;
  gap: 2px 8px;
  align-items: center;
  min-height: 36px;
  padding: 7px 0;
}
.mark {
  color: var(--text-3);
}
.checks li strong {
  font-weight: 560;
}
.state,
.checks li p {
  color: var(--text-2);
}
.checks li p {
  grid-column: 2 / -1;
  grid-row: 2;
}
.fail .icon {
  color: var(--poor-ink);
}
.warn .icon,
.unknown .icon {
  color: var(--fair-ink);
}
.ok .icon {
  color: var(--good-ink);
}
.checks li .link-btn {
  grid-area: 1 / 3;
  max-width: min(40vw, 180px);
  min-height: 32px;
  margin-block: -6px;
  font-size: var(--text-sm);
  text-align: right;
}
/* With room to spare, name and finding share a line. */
@container (min-width: 560px) {
  .checks li {
    grid-template-columns: 15px 7em minmax(0, 1fr) auto;
  }
  .checks li p {
    grid-area: 1 / 3;
  }
  .checks li .state {
    grid-column: 3 / -1;
  }
  .checks li .link-btn {
    grid-area: 1 / 4;
  }
}
@media (pointer: coarse), (max-width: 759px) {
  .checks li {
    padding-block: 10px;
  }
  .checks li .link-btn {
    min-height: var(--touch-min);
    margin-block: -9px;
  }
}
</style>
