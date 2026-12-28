<script lang="ts">
import { inTauri } from '../lib/backend'
import { redactSecretUrl } from '../lib/format'
import { classifyQrContent } from '../lib/qrImport'

export interface ClipboardImportCandidate {
  kind: 'subscription' | 'install-link' | 'nodes'
  raw: string
  url: string
  preview: string
}

type ClipboardStoreLike = {
  backend?: {
    readSystemClipboard?: () => Promise<string>
  }
}

const dismissedClipboardByStore = new WeakMap<object, Set<string>>()

function dismissedSetFor(store: object): Set<string> {
  let set = dismissedClipboardByStore.get(store)
  if (!set) {
    set = new Set<string>()
    dismissedClipboardByStore.set(store, set)
  }
  return set
}

export function dismissClipboardImport(store: object, raw: string): void {
  const key = raw.trim()
  if (key) dismissedSetFor(store).add(key)
}

export function isClipboardImportDismissed(store: object, raw: string): boolean {
  const key = raw.trim()
  return Boolean(key && dismissedSetFor(store).has(key))
}

function formatNodesClipboardPreview(raw: string): string {
  const lines = raw
    .split(/\r?\n/)
    .map((line) => line.trim())
    .filter(Boolean)
  const first = lines[0] ?? ''
  if (first.includes('://')) {
    const redacted = redactSecretUrl(first)
    return lines.length > 1 ? `${redacted} (+${lines.length - 1})` : redacted
  }
  return '•••'
}

export async function readClipboardText(store: object, explicit = false): Promise<string> {
  const nativeRead = (store as ClipboardStoreLike).backend?.readSystemClipboard
  // Inside Tauri (macOS/iOS WKWebView, Windows/Linux desktop), native system clipboard reading
  // works reliably without Permissions API or WebKit's unprompted Paste popup.
  if (inTauri() && typeof nativeRead === 'function') {
    try {
      const native = await nativeRead()
      if (typeof native === 'string') return native
    } catch {
      /* fall through to Web Clipboard API when available (e.g. mobile without native clipboard) */
    }
  }
  if (typeof navigator !== 'undefined' && typeof navigator.clipboard?.readText === 'function') {
    if (explicit) {
      return await navigator.clipboard.readText()
    }
    try {
      // A read during navigation can open WebKit's Paste prompt before it rejects.
      // Outside Tauri, only auto-detect with an existing grant. Explicit paste stays available.
      const permission = await navigator.permissions?.query({ name: 'clipboard-read' as PermissionName })
      if (permission?.state === 'granted') {
        return await navigator.clipboard.readText()
      }
    } catch {
      return ''
    }
  }
  if (explicit && typeof nativeRead === 'function') {
    return await nativeRead()
  }
  return ''
}

export async function detectClipboardImport(
  store: object,
  existingSubscriptionUrls: readonly string[] = [],
  options?: { explicit?: boolean },
): Promise<ClipboardImportCandidate | null> {
  let raw = ''
  try {
    raw = await readClipboardText(store, Boolean(options?.explicit))
  } catch {
    return null
  }
  const trimmed = raw.trim()
  if (!trimmed || (!options?.explicit && isClipboardImportDismissed(store, trimmed))) return null
  const route = classifyQrContent(trimmed)
  if (route.kind === 'unsupported') return null
  if (route.kind === 'subscription') {
    if (existingSubscriptionUrls.some((existing) => existing.trim() === route.url)) {
      return null
    }
    return {
      kind: 'subscription',
      raw: trimmed,
      url: route.url,
      preview: redactSecretUrl(route.url),
    }
  }
  if (route.kind === 'install-link') {
    return {
      kind: 'install-link',
      raw: trimmed,
      url: route.url,
      preview: redactSecretUrl(route.url),
    }
  }
  return {
    kind: 'nodes',
    raw: trimmed,
    url: '',
    preview: formatNodesClipboardPreview(trimmed),
  }
}

export function parseCompositeKeywords(raw: string): string[] {
  return raw
    .split(/[\n,，]+/)
    .map((item) => item.trim())
    .filter(Boolean)
}
</script>

<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, ref, watch } from 'vue'
import { t, tr } from '../lib/i18n'
import { looksLikeCustomNodeInput } from '../lib/links'
import {
  canScanNativeQr,
  extractImageFromClipboardData,
  importQrFromCamera,
  importQrFromClipboard,
  importQrFromClipboardEvent,
  importQrFromImage,
  type QrImportOutcome,
} from '../lib/qrImport'
import { useStore } from '../lib/store'
import type { CompositeConfig, CompositeDedupStrategy } from '../lib/types'
import CustomNodeEditModal from './CustomNodeEditModal.vue'
import CustomNodeImportModal from './CustomNodeImportModal.vue'
import Icon from './Icon.vue'
import Modal from './Modal.vue'
import Segmented from './Segmented.vue'
import SelectField from './SelectField.vue'
import Toggle from './Toggle.vue'

/**
 * The one way in for new configurations: a link (subscription, billow:// /
 * clash:// install link or node share links, told apart automatically), a local
 * YAML file, a QR code, a composite, or the user's own nodes. Opened by `store.adding` from every entry point.
 */
defineProps<{ compact?: boolean }>()
const store = useStore()
const snap = computed(() => store.snapshot.value)

type AddKind = 'url' | 'file' | 'qr' | 'composite' | 'node'
const KINDS = computed<{ id: AddKind; label: string }[]>(() => [
  { id: 'url', label: tr('链接') },
  { id: 'file', label: tr('文件') },
  { id: 'qr', label: tr('扫码') },
  { id: 'composite', label: tr('组合') },
  ...(store.customNodesVisible.value ? [{ id: 'node' as const, label: tr('节点') }] : []),
])

const addTab = ref<AddKind>('url')
const url = ref('')
const subAlias = ref('')
const subInterval = ref<number>(-1)
/** Optional fields stay folded until asked for, or while they hold a value. */
const subMoreOpen = ref(false)
const compositeMoreOpen = ref(false)
const blankOpen = ref(false)
const dragging = ref(false)
const addErrorCleared = ref(true)
const qrBusy = ref(false)
const qrError = ref<string | null>(null)
const nativeQrAvailable = ref(canScanNativeQr())
const showCameraScan = computed(() => nativeQrAvailable.value || store.isAndroid.value || store.isIos.value)
const showClipboardScan = computed(() => !store.isAndroid.value && !store.isIos.value)

const SUB_INTERVAL_OPTIONS = computed(() => [
  { value: -1, label: tr('默认') },
  { value: 0, label: tr('不自动更新') },
  { value: 6, label: tr('每 6 小时') },
  { value: 12, label: tr('每 12 小时') },
  { value: 24, label: tr('每天') },
  { value: 72, label: tr('每 3 天') },
  { value: 168, label: tr('每周') },
])

type BlankTemplateKind = 'blank' | 'standard'
const blankName = ref('')
const blankTemplate = ref<BlankTemplateKind>('blank')
const blankError = ref<string | null>(null)
const BLANK_TEMPLATE_OPTIONS = computed<{ id: BlankTemplateKind; label: string }[]>(() => [
  { id: 'blank', label: tr('空白配置') },
  { id: 'standard', label: tr('标准分流模板') },
])

function buildLocalTemplateYaml(kind: BlankTemplateKind): string {
  if (kind === 'standard') {
    return [
      'mixed-port: 7890',
      'allow-lan: false',
      'mode: rule',
      'log-level: info',
      'proxies: []',
      'proxy-groups:',
      '  - name: PROXY',
      '    type: select',
      '    proxies:',
      '      - DIRECT',
      'rules:',
      '  - GEOIP,LAN,DIRECT,no-resolve',
      '  - GEOIP,CN,DIRECT,no-resolve',
      '  - MATCH,PROXY',
      '',
    ].join('\n')
  }
  return ['mixed-port: 7890', 'mode: rule', 'proxies: []', 'proxy-groups: []', 'rules:', '  - MATCH,DIRECT', ''].join('\n')
}

const clipboardCandidate = ref<ClipboardImportCandidate | null>(null)
let clipboardSeq = 0

const clipboardLabel = computed(() => {
  const kind = clipboardCandidate.value?.kind
  if (kind === 'install-link') return tr('检测到剪贴板中的安装链接')
  if (kind === 'nodes') return tr('检测到剪贴板中的节点链接')
  return tr('检测到剪贴板中的订阅链接')
})

async function checkClipboardOnce() {
  const seq = ++clipboardSeq
  const existingUrls = snap.value.profiles
    .filter((item) => item.kind === 'subscription')
    .map((item) => item.source)
  const detected = await detectClipboardImport(store, existingUrls)
  if (seq !== clipboardSeq || !store.adding.value) return
  clipboardCandidate.value = detected
}

function dismissClipboardBanner() {
  if (clipboardCandidate.value) {
    dismissClipboardImport(store, clipboardCandidate.value.raw)
  }
  clipboardCandidate.value = null
}

async function importFromClipboardCandidate() {
  const candidate = clipboardCandidate.value
  if (!candidate) return
  dismissClipboardImport(store, candidate.raw)
  clipboardCandidate.value = null
  if (candidate.kind === 'nodes') {
    await handoffCustomNodeImport(candidate.raw)
    return
  }
  addTab.value = 'url'
  url.value = candidate.kind === 'install-link' ? candidate.raw : candidate.url
  await submitUrl()
}

function onDialogWindowFocus() {
  if (!store.adding.value) return
  void checkClipboardOnce()
}

function onDialogVisibilityChange() {
  if (typeof document !== 'undefined' && document.visibilityState === 'visible' && store.adding.value) {
    void checkClipboardOnce()
  }
}

let focusListenersBound = false
function bindFocusListeners() {
  if (focusListenersBound || typeof window === 'undefined') return
  focusListenersBound = true
  window.addEventListener('focus', onDialogWindowFocus)
  document.addEventListener('visibilitychange', onDialogVisibilityChange)
}

function unbindFocusListeners() {
  if (!focusListenersBound || typeof window === 'undefined') return
  focusListenersBound = false
  window.removeEventListener('focus', onDialogWindowFocus)
  document.removeEventListener('visibilitychange', onDialogVisibilityChange)
}

onBeforeUnmount(() => {
  clipboardSeq += 1
  unbindFocusListeners()
})

// Composite profile creation state (R8)
const compositeName = ref('')
const compositeMemberIds = ref<string[]>([])
const compositeIncludeCustom = ref(false)
const compositeIncludeKeywords = ref('')
const compositeExcludeKeywords = ref('')
const compositeDedup = ref<CompositeDedupStrategy>('prefix_source')
const compositeAutoResync = ref(true)
const compositeError = ref<string | null>(null)

const compositeMemberCandidates = computed(() =>
  snap.value.profiles.filter((item) => item.kind !== 'composite'),
)

const DEDUP_OPTIONS = computed(() => [
  { value: 'prefix_source', label: tr('添加来源前缀') },
  { value: 'append_index', label: tr('追加序号') },
  { value: 'keep_first', label: tr('仅保留首个') },
])

function resetCompositeForm() {
  compositeName.value = ''
  compositeMemberIds.value = []
  compositeIncludeCustom.value = false
  compositeIncludeKeywords.value = ''
  compositeExcludeKeywords.value = ''
  compositeDedup.value = 'prefix_source'
  compositeAutoResync.value = true
  compositeError.value = null
}

function pruneCompositeMemberIds(): string[] {
  const validIds = new Set(compositeMemberCandidates.value.map((item) => item.id))
  const next = compositeMemberIds.value.filter((id) => validIds.has(id))
  if (next.length !== compositeMemberIds.value.length) {
    compositeMemberIds.value = next
  }
  return next
}

function toggleCompositeMember(id: string) {
  compositeError.value = null
  const idx = compositeMemberIds.value.indexOf(id)
  if (idx >= 0) {
    compositeMemberIds.value = compositeMemberIds.value.filter((item) => item !== id)
  } else {
    compositeMemberIds.value = [...compositeMemberIds.value, id]
  }
}

async function submitComposite() {
  if (store.busy['composite:save']) return
  const validMemberIds = pruneCompositeMemberIds()
  const cleanName = compositeName.value.trim()
  if (!cleanName) {
    compositeError.value = tr('请填写配置名称')
    return
  }
  if (validMemberIds.length === 0 && !compositeIncludeCustom.value) {
    compositeError.value = tr('选择成员配置')
    return
  }
  compositeError.value = null
  const config: CompositeConfig = {
    member_ids: [...validMemberIds],
    include_custom_nodes: compositeIncludeCustom.value,
    include_keywords: parseCompositeKeywords(compositeIncludeKeywords.value),
    exclude_keywords: parseCompositeKeywords(compositeExcludeKeywords.value),
    dedup: compositeDedup.value,
    auto_resync: compositeAutoResync.value,
  }
  const before = snap.value.profiles.length
  const res = await store.saveCompositeProfile({ name: cleanName, config })
  if (!res) {
    compositeError.value = store.lastRunError.value ?? tr('操作没有完成')
    return
  }
  resetCompositeForm()
  close()
  const added = snap.value.profiles[snap.value.profiles.length - 1]
  if (snap.value.profiles.length > before && !snap.value.active_id && added) {
    void store.enable(added.id)
  }
}

watch(
  () => store.adding.value,
  (open) => {
    if (open) {
      nativeQrAvailable.value = canScanNativeQr()
      addErrorCleared.value = true
      qrError.value = null
      compositeError.value = null
      blankError.value = null
      pruneCompositeMemberIds()
      subMoreOpen.value = Boolean(subAlias.value.trim()) || subInterval.value >= 0
      compositeMoreOpen.value = Boolean(
        compositeIncludeKeywords.value || compositeExcludeKeywords.value ||
        compositeDedup.value !== 'prefix_source' || !compositeAutoResync.value,
      )
      blankOpen.value = Boolean(blankName.value.trim())
      if (!KINDS.value.some((kind) => kind.id === addTab.value)) addTab.value = 'url'
      dragging.value = false
      bindFocusListeners()
      void checkClipboardOnce()
    } else {
      clipboardSeq += 1
      clipboardCandidate.value = null
      unbindFocusListeners()
    }
  },
  { immediate: true },
)

watch(addTab, () => {
  addErrorCleared.value = true
  qrError.value = null
  compositeError.value = null
  blankError.value = null
  dragging.value = false
})

type LinkKind = 'empty' | 'subscription' | 'install' | 'nodes' | 'unknown'
/** What the typed link turns into, so one field serves subscriptions, install links and node links. */
const linkKind = computed<LinkKind>(() => {
  const value = url.value.trim()
  if (!value) return 'empty'
  if (/^(billow|clash):\/\//i.test(value)) return 'install'
  if (looksLikeCustomNodeInput(value)) return 'nodes'
  if (/^https?:\/\//i.test(value)) return 'subscription'
  return 'unknown'
})
const urlLooksLikeNode = computed(() => linkKind.value === 'nodes')
const linkHint = computed(() => {
  switch (linkKind.value) {
    case 'subscription':
      return tr('识别为订阅链接：添加后会下载订阅内容，并读取流量与到期信息。')
    case 'install':
      return tr('识别为导入链接：确认后添加其中的订阅。')
    case 'unknown':
      return tr('请输入以 http:// 或 https:// 开头的订阅链接，或节点分享链接。')
    default:
      return tr('粘贴机场订阅链接，或 vless:// 等节点分享链接，会自动识别类型。')
  }
})

function close() {
  store.adding.value = false
}

/** The user's own nodes: filled in by hand, or a batch of share links. */
const nodeDialog = ref<'form' | 'import' | null>(null)

async function openNodeDialog(kind: 'form' | 'import') {
  close()
  store.go('profiles')
  // Focus returns to the button behind this dialog first, so the next one hands it back there.
  await nextTick()
  nodeDialog.value = kind
}

async function handoffCustomNodeImport(raw = url.value) {
  const value = raw.trim()
  if (!value) return
  if (!store.customNodesVisible.value) {
    await store.setCustomNodesFeatureEnabled(true)
  }
  store.customNodeImportRequest.value = value
  url.value = ''
  close()
  store.go('profiles')
}

async function submitUrl() {
  const value = url.value.trim()
  if (!value || store.busy.add) return
  qrError.value = null
  if (/^(billow|clash):\/\//i.test(value)) {
    addErrorCleared.value = false
    const res = await store.stageInstallLink(value)
    if (res?.pending_url) {
      url.value = ''
      close()
    }
    return
  }
  if (looksLikeCustomNodeInput(value)) {
    await handoffCustomNodeImport(value)
    return
  }
  addErrorCleared.value = false
  const prevIds = new Set(snap.value.profiles.map((item) => item.id))
  const before = snap.value.profiles.length
  const alias = subAlias.value.trim()
  const interval = subInterval.value
  await store.addSubscription(value)
  if (snap.value.profiles.length > before) {
    const added =
      snap.value.profiles.find((item) => !prevIds.has(item.id)) ??
      snap.value.profiles[snap.value.profiles.length - 1]
    if (added) {
      if (alias) await store.rename(added.id, alias)
      if (interval >= 0) await store.setInterval(added.id, interval)
    }
    url.value = ''
    subAlias.value = ''
    subInterval.value = -1
    close()
    store.toast(
      tr('已添加订阅，点击即可启用'),
      'success',
      store.page.value !== 'profiles' ? { label: tr('查看配置'), onClick: () => store.go('profiles') } : undefined,
    )
    if (!snap.value.active_id && added) void store.enable(added.id)
  }
}

async function submitBlankLocal() {
  if (store.busy.add) return
  const cleanName = blankName.value.trim()
  if (!cleanName) {
    blankError.value = tr('请填写配置名称')
    return
  }
  blankError.value = null
  addErrorCleared.value = false
  const prevIds = new Set(snap.value.profiles.map((item) => item.id))
  const before = snap.value.profiles.length
  await store.addLocal(cleanName, buildLocalTemplateYaml(blankTemplate.value))
  if (snap.value.profiles.length > before) {
    const added =
      snap.value.profiles.find((item) => !prevIds.has(item.id)) ??
      snap.value.profiles[snap.value.profiles.length - 1]
    blankName.value = ''
    blankTemplate.value = 'blank'
    close()
    store.toast(
      tr('已创建本地配置 {0}', { 0: cleanName }),
      'success',
      store.page.value !== 'profiles' ? { label: tr('查看配置'), onClick: () => store.go('profiles') } : undefined,
    )
    if (!snap.value.active_id && added) void store.enable(added.id)
  } else if (snap.value.input_error) {
    blankError.value = tr(snap.value.input_error)
  }
}

function formatQrOutcomeError(outcome: Exclude<QrImportOutcome, { status: 'ok' }>): string | null {
  switch (outcome.status) {
    case 'cancelled':
      return null
    case 'denied':
      return outcome.source === 'camera'
        ? tr('未获得相机权限，请在系统设置中允许访问相机，或改为从图片识别')
        : tr('无法读取剪贴板图片，请直接粘贴截图或选择本地图片')
    case 'unavailable':
      return outcome.source === 'camera'
        ? tr('当前设备不支持相机扫码，请改为从图片识别')
        : tr('无法读取剪贴板图片，请直接粘贴截图或选择本地图片')
    case 'not_found':
      if (outcome.source === 'clipboard') {
        return store.isMac.value
          ? tr('剪贴板中没有图片，也可直接按 ⌘V 粘贴截图')
          : tr('剪贴板中没有图片，也可直接按 Ctrl+V 粘贴截图')
      }
      return tr('图片中未识别到二维码')
    case 'too_large':
      return tr('图片体积超过限制，请选择更小的二维码图片')
    case 'unsupported':
      return outcome.reason === 'invalid_install_link'
        ? tr('二维码中的导入链接格式无效')
        : tr('二维码内容不是受支持的订阅链接或节点分享链接')
    case 'error':
      return tr('二维码识别失败：{0}', { 0: outcome.message || tr('操作没有完成') })
  }
}

async function handleQrOutcome(outcome: QrImportOutcome) {
  if (outcome.status !== 'ok') {
    const message = formatQrOutcomeError(outcome)
    if (message) qrError.value = message
    return
  }
  qrError.value = null
  if (outcome.route.kind === 'nodes') {
    await handoffCustomNodeImport(outcome.route.raw)
    return
  }
  const installLink =
    outcome.route.kind === 'install-link'
      ? outcome.route.raw
      : `billow://install-config?url=${encodeURIComponent(outcome.route.url)}`
  addErrorCleared.value = true
  const res = await store.stageInstallLink(installLink)
  if (res?.pending_url) {
    url.value = ''
    close()
  } else if (res?.input_error) {
    qrError.value = tr(res.input_error)
  }
}

async function runQr(task: () => Promise<QrImportOutcome | null>) {
  if (qrBusy.value) return
  qrBusy.value = true
  qrError.value = null
  try {
    const outcome = await task()
    if (outcome) await handleQrOutcome(outcome)
  } finally {
    qrBusy.value = false
  }
}

function scanCamera() {
  void runQr(importQrFromCamera)
}

function scanClipboard() {
  void runQr(importQrFromClipboard)
}

function scanImageFile(file: File) {
  void runQr(() => importQrFromImage(file))
}

function onQrFile(event: Event) {
  const input = event.target as HTMLInputElement
  const file = input.files?.[0]
  input.value = ''
  if (file) scanImageFile(file)
}

function onPaste(event: ClipboardEvent) {
  if (qrBusy.value) return
  if (!extractImageFromClipboardData(event.clipboardData)) return
  event.preventDefault()
  void runQr(() => importQrFromClipboardEvent(event))
}

async function pasteUrl() {
  try {
    const text = await readClipboardText(store, true)
    if (text && text.trim()) {
      url.value = text.trim()
      addErrorCleared.value = true
    } else {
      store.toast(tr('剪贴板为空'), 'info')
    }
  } catch {
    store.toast(tr('无法读取剪贴板，请手动粘贴'), 'error')
  }
}

async function addFile(file: File | undefined) {
  if (!file) return
  addErrorCleared.value = false
  const before = snap.value.profiles.length
  await store.addLocal(file.name.replace(/\.(ya?ml|txt)$/i, ''), await file.text())
  if (snap.value.profiles.length > before) {
    close()
    store.toast(
      tr('已导入 {0}', { 0: file.name }),
      'success',
      store.page.value !== 'profiles' ? { label: tr('查看配置'), onClick: () => store.go('profiles') } : undefined,
    )
    const added = snap.value.profiles[snap.value.profiles.length - 1]
    if (!snap.value.active_id && added) void store.enable(added.id)
  }
}

function onFile(event: Event) {
  const input = event.target as HTMLInputElement
  void addFile(input.files?.[0])
  input.value = ''
}

/** Dropped images are read as QR codes, anything else as a YAML file, whichever section is showing. */
function onDrop(event: DragEvent) {
  dragging.value = false
  const file = event.dataTransfer?.files?.[0]
  if (!file) return
  if (file.type.startsWith('image/')) {
    scanImageFile(file)
    return
  }
  void addFile(file)
}

function onDragLeave(event: DragEvent) {
  const current = event.currentTarget as HTMLElement | null
  const next = event.relatedTarget as Node | null
  if (!next || !current?.contains(next)) dragging.value = false
}
</script>

<template>
  <Modal :open="store.adding.value" :title="tr('添加配置')" detent="auto" @close="close">
    <div
      class="add-profile"
      :class="{ 'drop-over': dragging }"
      data-testid="add-profile-dialog"
      @dragover.prevent="dragging = true"
      @dragleave="onDragLeave"
      @drop.prevent="onDrop"
      @paste="onPaste"
    >
      <Segmented
        v-model="addTab"
        :options="KINDS"
        block
        scrollable
        :label="tr('添加方式')"
        data-testid="add-profile-kind"
      />

      <div
        v-if="clipboardCandidate"
        class="clipboard-banner"
        role="status"
        data-testid="add-clipboard-banner"
      >
        <div class="clipboard-banner-text min0">
          <strong class="small">{{ clipboardLabel }}</strong>
          <span class="muted small mono ellipsis" data-testid="add-clipboard-preview">{{ clipboardCandidate.preview }}</span>
        </div>
        <div class="clipboard-banner-actions">
          <button
            type="button"
            class="btn tonal sm"
            :disabled="store.busy.add"
            data-testid="add-clipboard-import"
            @click="importFromClipboardCandidate"
          >
            {{ tr('一键导入') }}
          </button>
          <button
            type="button"
            class="btn ghost sm"
            data-testid="add-clipboard-dismiss"
            @click="dismissClipboardBanner"
          >
            {{ tr('忽略') }}
          </button>
        </div>
      </div>

      <form v-if="addTab === 'url'" id="add-url-form" class="add-section" data-testid="add-url" novalidate @submit.prevent="submitUrl">
        <div class="add-input-row">
          <!-- Phones open the sheet without the keyboard; paste or tap the field to type. -->
          <input
            v-model="url"
            class="input"
            type="text"
            inputmode="url"
            enterkeyhint="go"
            :aria-label="tr('订阅或节点分享链接')"
            :placeholder="tr('订阅或节点分享链接')"
            autocomplete="off"
            spellcheck="false"
            :autofocus="!compact"
            :aria-invalid="snap.input_error && !addErrorCleared ? 'true' : undefined"
            :aria-describedby="urlLooksLikeNode ? 'add-node-help' : 'add-url-help'"
            data-testid="add-url-input"
            @input="addErrorCleared = true; qrError = null"
          />
          <button type="button" class="btn ghost sm" :title="tr('从剪贴板粘贴')" data-testid="paste-url" @click="pasteUrl">
            {{ tr('粘贴') }}
          </button>
        </div>
        <p
          v-if="!urlLooksLikeNode"
          id="add-url-help"
          class="add-help"
          :class="{ 'sr-only': linkKind === 'empty' }"
          :data-link-kind="linkKind"
          data-testid="add-url-kind"
        >
          {{ linkHint }}
        </p>
        <p v-else id="add-node-help" class="add-help" data-testid="add-node-detected" role="status">
          {{
            store.customNodesVisible.value
              ? tr('这不是订阅地址，将转入自建节点导入并自动预填内容。')
              : tr('将自动启用自建节点功能，并转入导入预填内容。')
          }}
        </p>
        <p v-if="snap.input_error && !addErrorCleared" class="field-error add-error" role="alert">
          <Icon name="alert" :size="13" />
          <span>{{ tr(snap.input_error) }}</span>
        </p>
        <details
          v-if="!urlLooksLikeNode && linkKind !== 'install'"
          class="add-fold"
          :open="subMoreOpen || undefined"
          data-testid="add-sub-more"
          @toggle="subMoreOpen = ($event.target as HTMLDetailsElement).open"
        >
          <summary><Icon name="chevron-right" :size="14" />{{ tr('更多选项') }}</summary>
          <div class="add-fold-body">
            <label class="field">
              <span>{{ tr('配置别名') }}</span>
              <input
                v-model="subAlias"
                type="text"
                maxlength="80"
                :placeholder="tr('留空使用订阅默认名称')"
                autocomplete="off"
                data-testid="add-sub-alias"
              />
            </label>
            <div class="add-row">
              <span>{{ tr('自动更新') }}</span>
              <SelectField
                :model-value="subInterval"
                :options="SUB_INTERVAL_OPTIONS"
                :sheet="compact"
                size="sm"
                :label="tr('自动更新')"
                class="add-select"
                data-testid="add-sub-interval"
                @update:model-value="(value) => { subInterval = Number(value) }"
              />
            </div>
          </div>
        </details>
        <button type="submit" hidden aria-hidden="true" tabindex="-1" />
      </form>

      <div v-else-if="addTab === 'file'" class="add-section" data-testid="add-file">
        <label class="dropzone add-dropzone" :class="{ over: dragging }">
          <strong>{{ compact ? tr('选择 YAML 配置文件') : tr('拖入 YAML 配置文件') }}</strong>
          <span class="muted small">{{ compact ? tr('支持 .yaml / .yml / .txt 文件') : tr('或点击选择文件') }}</span>
          <input type="file" accept=".yaml,.yml,.txt,text/yaml" class="sr-only" data-testid="add-file-input" @change="onFile" />
        </label>
        <p v-if="snap.input_error && !addErrorCleared" class="field-error add-error" role="alert">
          <Icon name="alert" :size="13" />
          <span>{{ tr(snap.input_error) }}</span>
        </p>

        <details
          class="add-fold"
          :open="blankOpen || undefined"
          data-testid="add-blank-fold"
          @toggle="blankOpen = ($event.target as HTMLDetailsElement).open"
        >
          <summary><Icon name="chevron-right" :size="14" />{{ tr('新建本地配置') }}</summary>
          <form id="add-blank-form" class="add-fold-body" data-testid="add-blank-profile" novalidate @submit.prevent="submitBlankLocal">
            <label class="field">
              <span>{{ tr('配置名称') }}</span>
              <input
                v-model="blankName"
                type="text"
                maxlength="80"
                :placeholder="tr('例如：自定义配置')"
                autocomplete="off"
                :aria-invalid="blankError ? 'true' : undefined"
                data-testid="blank-profile-name"
                @input="blankError = null"
              />
            </label>
            <p v-if="blankError" class="field-error add-error" role="alert" data-testid="blank-profile-error">
              <Icon name="alert" :size="13" />
              <span>{{ blankError }}</span>
            </p>
            <div class="add-row">
              <span>{{ tr('初始模板') }}</span>
              <Segmented
                v-model="blankTemplate"
                :options="BLANK_TEMPLATE_OPTIONS"
                size="sm"
                :label="tr('初始模板')"
                data-testid="blank-profile-template"
              />
            </div>
            <button type="submit" hidden aria-hidden="true" tabindex="-1" />
          </form>
        </details>
      </div>

      <div v-else-if="addTab === 'qr'" class="add-section" data-testid="add-qr-actions">
        <div class="add-list">
          <button
            v-if="showCameraScan"
            type="button"
            class="add-list-row"
            :disabled="qrBusy"
            data-testid="add-qr-camera"
            @click="scanCamera"
          >
            <span class="grow">{{ tr('相机扫码') }}</span>
            <Icon name="chevron-right" :size="16" />
          </button>
          <label class="add-list-row" :class="{ disabled: qrBusy }" data-testid="add-qr-image">
            <span class="grow">{{ tr('从图片识别') }}</span>
            <Icon name="chevron-right" :size="16" />
            <input
              type="file"
              accept="image/*"
              class="sr-only"
              :disabled="qrBusy"
              data-testid="add-qr-file"
              @change="onQrFile"
            />
          </label>
          <button
            v-if="showClipboardScan"
            type="button"
            class="add-list-row"
            :disabled="qrBusy"
            :title="tr('从剪贴板识别二维码')"
            data-testid="add-qr-clipboard"
            @click="scanClipboard"
          >
            <span class="grow">{{ tr('粘贴二维码截图') }}</span>
            <Icon name="chevron-right" :size="16" />
          </button>
        </div>
        <p v-if="qrBusy" class="add-help" data-testid="add-qr-busy" aria-live="polite">
          <span class="spinner xs" aria-hidden="true" /> {{ tr('正在识别二维码…') }}
        </p>
      </div>

      <div v-else-if="addTab === 'node'" class="add-section" data-testid="add-node">
        <div class="add-list">
          <button type="button" class="add-list-row" data-testid="add-custom-node-manual" @click="openNodeDialog('form')">
            <span class="grow">{{ tr('手动添加') }}</span>
            <Icon name="chevron-right" :size="16" />
          </button>
          <button type="button" class="add-list-row" data-testid="add-custom-node-entry" @click="openNodeDialog('import')">
            <span class="grow">{{ t('customNodes.import') }}</span>
            <Icon name="chevron-right" :size="16" />
          </button>
        </div>
      </div>

      <form v-else id="add-composite-form" class="add-section" data-testid="add-composite" novalidate @submit.prevent="submitComposite">
        <label class="field">
          <span>{{ tr('名称') }}</span>
          <input
            v-model="compositeName"
            type="text"
            maxlength="80"
            :placeholder="tr('组合配置')"
            autocomplete="off"
            data-testid="composite-name-input"
            @input="compositeError = null"
          />
        </label>

        <div class="field">
          <span>{{ tr('选择成员配置') }}</span>
          <div v-if="compositeMemberCandidates.length" class="composite-member-list" data-testid="composite-members">
            <label
              v-for="item in compositeMemberCandidates"
              :key="item.id"
              class="composite-member-row"
            >
              <input
                type="checkbox"
                :checked="compositeMemberIds.includes(item.id)"
                :data-testid="`composite-member-${item.id}`"
                @change="toggleCompositeMember(item.id)"
              />
              <span class="grow min0 ellipsis">{{ item.name }}</span>
              <span class="muted small">{{ tr('{0} 节点', { 0: item.proxy_count }) }}</span>
            </label>
          </div>
          <p v-else class="muted small">{{ tr('还没有配置') }}</p>
        </div>
        <div class="add-row">
          <span>
            {{ tr('纳入启用的自建节点') }}
            <span v-if="store.enabledCustomNodes.value.length" class="muted">({{ store.enabledCustomNodes.value.length }})</span>
          </span>
          <Toggle
            :model-value="compositeIncludeCustom"
            :label="tr('纳入启用的自建节点')"
            data-testid="composite-include-custom"
            @update:model-value="(on) => { compositeIncludeCustom = on; compositeError = null }"
          />
        </div>

        <details
          class="add-fold"
          :open="compositeMoreOpen || undefined"
          data-testid="composite-more"
          @toggle="compositeMoreOpen = ($event.target as HTMLDetailsElement).open"
        >
          <summary><Icon name="chevron-right" :size="14" />{{ tr('更多选项') }}</summary>
          <div class="add-fold-body">
            <label class="field">
              <span>{{ tr('包含关键词（逗号或换行分隔）') }}</span>
              <input
                v-model="compositeIncludeKeywords"
                type="text"
                placeholder="HK, JP, SG"
                spellcheck="false"
                data-testid="composite-include-keywords"
                @input="compositeError = null"
              />
            </label>
            <label class="field">
              <span>{{ tr('排除关键词（逗号或换行分隔）') }}</span>
              <input
                v-model="compositeExcludeKeywords"
                type="text"
                placeholder="expire, traffic"
                spellcheck="false"
                data-testid="composite-exclude-keywords"
                @input="compositeError = null"
              />
            </label>
            <div class="add-row">
              <span>{{ tr('重名节点去重策略') }}</span>
              <SelectField
                :model-value="compositeDedup"
                :options="DEDUP_OPTIONS"
                :sheet="compact"
                size="sm"
                :label="tr('重名节点去重策略')"
                class="add-select"
                data-testid="composite-dedup"
                @update:model-value="(value) => { compositeDedup = value as CompositeDedupStrategy }"
              />
            </div>
            <div class="add-row">
              <span>{{ tr('成员订阅刷新后自动重新合成') }}</span>
              <Toggle
                :model-value="compositeAutoResync"
                :label="tr('成员订阅刷新后自动重新合成')"
                data-testid="composite-auto-resync"
                @update:model-value="(on) => { compositeAutoResync = on }"
              />
            </div>
          </div>
        </details>

        <p v-if="compositeError" class="field-error add-error" role="alert" data-testid="composite-error">
          <Icon name="alert" :size="13" />
          <span>{{ tr(compositeError) }}</span>
        </p>
        <button type="submit" hidden aria-hidden="true" tabindex="-1" />
      </form>

      <p v-if="qrError" class="field-error add-error" role="alert" data-testid="add-qr-error">
        <Icon name="alert" :size="13" />
        <span>{{ qrError }}</span>
      </p>
    </div>

    <!-- Picking a file, a scan or a node dialog acts at once; only forms need a button. -->
    <template v-if="addTab === 'url' || addTab === 'composite' || (addTab === 'file' && blankOpen)" #footer>
      <button type="button" class="btn ghost" @click="close">{{ tr('取消') }}</button>
      <button
        v-if="addTab === 'url'"
        type="submit"
        form="add-url-form"
        class="btn primary"
        :disabled="!url.trim() || store.busy.add"
        :data-testid="urlLooksLikeNode ? 'add-to-custom-nodes' : 'add-submit'"
        @click.prevent="submitUrl"
      >
        <span v-if="store.busy.add" class="spinner sm" />
        <template v-if="urlLooksLikeNode">{{ store.customNodesVisible.value ? tr('转入自建节点导入') : tr('启用并导入自建节点') }}</template>
        <template v-else>{{ linkKind === 'install' ? tr('导入订阅') : tr('添加订阅') }}</template>
      </button>
      <button
        v-else-if="addTab === 'file'"
        type="submit"
        form="add-blank-form"
        class="btn primary"
        :disabled="store.busy.add"
        data-testid="blank-profile-submit"
        @click.prevent="submitBlankLocal"
      >
        {{ tr('新建本地配置') }}
      </button>
      <button
        v-else
        type="submit"
        form="add-composite-form"
        class="btn primary"
        :disabled="store.busy['composite:save']"
        data-testid="composite-submit"
        @click.prevent="submitComposite"
      >
        <span v-if="store.busy['composite:save']" class="spinner sm" aria-hidden="true" />
        {{ tr('创建组合配置') }}
      </button>
    </template>
  </Modal>

  <CustomNodeEditModal :open="nodeDialog === 'form'" :node="null" :compact="compact" @close="nodeDialog = null" />
  <CustomNodeImportModal
    :open="nodeDialog === 'import'"
    initial-text=""
    :compact="compact"
    @close="nodeDialog = null"
    @switch-to-form="nodeDialog = 'form'"
  />
</template>

<style scoped>
.add-profile,
.add-section,
.add-fold-body {
  display: flex;
  flex-direction: column;
  gap: 14px;
}

.add-profile {
  border-radius: var(--radius-control);
  transition: box-shadow var(--dur-fast) var(--ease);
}

.add-profile.drop-over {
  box-shadow: 0 0 0 2px var(--accent), 0 0 0 6px var(--accent-soft);
}

/* Prevent .segmented.block .segment { width: 100% } from forcing each segment to full track width in flex scrollable mode. */
.add-profile :deep(.segmented.scrollable.block .segment) {
  width: auto;
}
/* Phone sheets: tighter segments keep every kind visible in longer languages (R10). */
@media (max-width: 480px) {
  .add-profile :deep(.segmented.scrollable.block .segment) {
    padding: 0 8px;
  }
}

.add-input-row {
  display: flex;
  align-items: center;
  gap: 8px;
  min-width: 0;
}

.add-input-row .input {
  flex: 1;
}

.add-input-row .btn {
  flex: none;
}

.add-help {
  display: flex;
  align-items: center;
  gap: 6px;
  margin: 0;
  font-size: var(--type-caption);
  line-height: 1.45;
  color: var(--text-3);
}

.add-error {
  margin: 0;
  font-size: var(--type-footnote);
}

.add-fold > summary {
  display: flex;
  align-items: center;
  gap: 4px;
  width: fit-content;
  min-height: var(--control-h-sm);
  border-radius: 6px;
  color: var(--text-2);
  font-size: var(--type-footnote);
  font-weight: 560;
  list-style: none;
  cursor: pointer;
}

.add-fold > summary::-webkit-details-marker {
  display: none;
}

.add-fold > summary > .icon {
  transition: transform var(--dur-fast) var(--ease);
}

.add-fold[open] > summary > .icon {
  transform: rotate(90deg);
}

.add-fold-body {
  padding-top: 8px;
}

.add-row {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
  min-height: var(--control-h);
  font-size: var(--type-footnote);
}

.add-select {
  min-width: 132px;
  max-width: 55%;
}

.add-dropzone {
  padding: 30px 18px;
}

.add-list-row {
  display: flex;
  align-items: center;
  gap: 12px;
  width: 100%;
  min-height: 48px;
  padding: 8px 4px;
  color: var(--text);
  font-size: var(--type-body);
  text-align: left;
  cursor: pointer;
  transition: background-color var(--dur-fast) var(--ease);
}

.add-list-row + .add-list-row {
  border-top: 1px solid var(--separator);
}

.add-list-row > .icon {
  flex: none;
  color: var(--text-3);
}

.add-list-row:hover:not(:disabled, .disabled) {
  background-color: var(--hover);
}

.add-list-row:disabled,
.add-list-row.disabled {
  opacity: 0.5;
  cursor: default;
}

.add-list-row:focus-within,
.add-list-row:focus-visible {
  outline: 2px solid var(--accent-ring);
  outline-offset: -2px;
}

.clipboard-banner {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
  padding: 10px 12px;
  border-radius: var(--radius-control);
  background: var(--accent-tint);
}

.clipboard-banner-text {
  display: flex;
  flex: 1 1 180px;
  flex-direction: column;
  gap: 2px;
}

.clipboard-banner-actions {
  display: flex;
  align-items: center;
  gap: 6px;
  flex: none;
}

.composite-member-list {
  display: flex;
  flex-direction: column;
  max-height: 170px;
  overflow-y: auto;
}

.composite-member-row {
  display: flex;
  align-items: center;
  gap: 8px;
  min-height: var(--control-h-sm);
  font-size: var(--type-footnote);
  cursor: pointer;
}

/* The shared field style is for text inputs. */
.composite-member-row input {
  flex: none;
  height: auto;
}

:global(.compact .add-fold > summary),
:global(.compact .composite-member-row),
:global(.compact .add-input-row .btn.sm) {
  min-height: var(--touch-min);
}

@media (prefers-reduced-motion: reduce) {
  .add-profile,
  .add-fold > summary > .icon,
  .add-list-row {
    transition: none;
  }
}
</style>
