<script setup lang="ts">
import { computed, nextTick, onMounted, ref } from 'vue'
import BrandMark from './BrandMark.vue'
import Icon from './Icon.vue'
import { loginWebServer, WebAuthError } from '../lib/backend'
import { applyLocale, locale, tr } from '../lib/i18n'
import type { WebServerStatus } from '../lib/types'

const props = defineProps<{
  serverStatus?: WebServerStatus | null
  reason?: string | null
  submit?: (secret: string) => Promise<void>
}>()

const emit = defineEmits<{
  authenticated: []
}>()

const secret = ref('')
const showSecret = ref(false)
const busy = ref(false)
const errorText = ref<string | null>(null)
const inputEl = ref<HTMLInputElement | null>(null)

const editionLabel = computed(() => {
  const raw = props.serverStatus?.edition?.trim()
  if (!raw) return ''
  if (raw.toLowerCase() === 'rust') return 'Rust'
  if (raw.toLowerCase() === 'mihomo') return 'Mihomo'
  return raw
})

const serverVersion = computed(() => {
  const version = props.serverStatus?.version?.trim()
  const edition = editionLabel.value
  if (!version && !edition) return ''
  const v = version ? (version.startsWith('v') ? version : `v${version}`) : ''
  return [v, edition].filter(Boolean).join(' · ')
})

const serverHost = computed(() => {
  const os = props.serverStatus?.host_os?.trim()
  const arch = props.serverStatus?.host_arch?.trim()
  return [os, arch].filter(Boolean).join(' / ')
})

const visibleError = computed(() => errorText.value ?? props.reason ?? null)

function toggleLocale() {
  applyLocale(locale.value === 'en' ? 'zh-CN' : 'en')
}

function formatLoginError(error: unknown): string {
  if (error instanceof WebAuthError) {
    if (error.status === 401) return tr('密码错误，请重试')
    if (error.status === 429) return tr('尝试次数过多，请稍后再试')
    return error.message ? tr(error.message) : tr('登录失败，请稍后重试')
  }
  if (error && typeof error === 'object' && 'status' in error) {
    const status = Number((error as { status?: unknown }).status)
    if (status === 401) return tr('密码错误，请重试')
    if (status === 429) return tr('尝试次数过多，请稍后再试')
  }
  if (error instanceof TypeError) {
    return tr('无法连接到服务器，请检查网络或服务状态')
  }
  if (error instanceof Error && error.message.trim()) {
    if (/failed to fetch|networkerror|load failed/i.test(error.message)) {
      return tr('无法连接到服务器，请检查网络或服务状态')
    }
    return tr(error.message)
  }
  return tr('登录失败，请稍后重试')
}

async function onSubmit() {
  if (busy.value) return
  const value = secret.value.trim()
  if (!value) {
    errorText.value = tr('请输入访问密码')
    inputEl.value?.focus()
    return
  }
  busy.value = true
  errorText.value = null
  try {
    const runner = props.submit ?? loginWebServer
    await runner(value)
    secret.value = ''
    emit('authenticated')
  } catch (error) {
    errorText.value = formatLoginError(error)
  } finally {
    busy.value = false
  }
  if (errorText.value) {
    // Wait for Vue to re-enable the input before focusing it for a retry.
    await nextTick()
    inputEl.value?.focus()
    inputEl.value?.select?.()
  }
}

onMounted(() => {
  inputEl.value?.focus()
})
</script>

<template>
  <div class="web-login-shell" data-testid="web-login-gate">
    <div class="web-login-top">
      <button
        type="button"
        class="web-login-lang"
        :aria-label="tr('切换语言')"
        data-testid="web-login-lang"
        @click="toggleLocale"
      >
        <Icon name="globe" :size="14" />
        <span>{{ locale === 'en' ? '中文' : 'EN' }}</span>
      </button>
    </div>

    <section class="web-login-card" aria-labelledby="web-login-title">
      <header class="web-login-head">
        <BrandMark size="xl" />
        <div class="web-login-titles">
          <h1 id="web-login-title">Billow</h1>
          <p class="web-login-subtitle">{{ tr('远程管理面板') }}</p>
        </div>
      </header>

      <form class="web-login-form" novalidate @submit.prevent="onSubmit">
        <div class="web-login-field">
          <label class="web-login-label" for="web-login-secret-input">{{ tr('访问密码') }}</label>
          <div class="web-login-input-wrap" :class="{ invalid: Boolean(errorText) }">
            <input
              id="web-login-secret-input"
              ref="inputEl"
              v-model="secret"
              :type="showSecret ? 'text' : 'password'"
              autocomplete="current-password"
              :disabled="busy"
              :aria-describedby="visibleError ? 'web-login-error' : undefined"
              :aria-invalid="Boolean(errorText) || undefined"
              data-testid="web-login-secret"
              @input="errorText = null"
            />
            <button
              type="button"
              class="web-login-eye"
              :aria-label="showSecret ? tr('隐藏密码') : tr('显示密码')"
              :aria-pressed="showSecret"
              :disabled="busy"
              data-testid="web-login-toggle-secret"
              @click="showSecret = !showSecret"
            >
              <Icon :name="showSecret ? 'eye-off' : 'eye'" :size="16" />
            </button>
          </div>
        </div>

        <div
          v-if="visibleError"
          id="web-login-error"
          class="web-login-error"
          role="alert"
          data-testid="web-login-error"
        >
          <Icon name="alert" :size="15" />
          <span>{{ visibleError }}</span>
        </div>

        <button
          type="submit"
          class="btn primary web-login-submit"
          :disabled="busy"
          :aria-busy="busy || undefined"
          data-testid="web-login-submit"
        >
          <span v-if="busy" class="spinner sm" aria-hidden="true" />
          <span>{{ busy ? tr('登录中…') : tr('登录') }}</span>
        </button>
      </form>

      <details v-if="serverVersion || serverHost" class="web-login-server" data-testid="web-login-server">
        <summary>{{ tr('服务器信息') }}</summary>
        <div class="web-login-info">
          <span v-if="serverVersion" class="web-login-badge" data-testid="web-login-version">{{ serverVersion }}</span>
          <span v-if="serverHost" class="web-login-badge" data-testid="web-login-host">{{ serverHost }}</span>
        </div>
      </details>
    </section>
  </div>
</template>

<style scoped>
.web-login-shell {
  position: relative;
  display: flex;
  height: 100%;
  height: 100dvh;
  overflow-y: auto;
  overscroll-behavior: contain;
  padding: calc(var(--safe-top) + 56px) max(24px, var(--safe-right)) calc(var(--safe-bottom) + 48px) max(24px, var(--safe-left));
  color: var(--text);
}

.web-login-top {
  position: absolute;
  top: calc(var(--safe-top) + 8px);
  right: calc(var(--safe-right) + 12px);
}

.web-login-lang {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  gap: 6px;
  min-height: var(--touch-min);
  padding: 0 12px;
  border-radius: var(--radius-control);
  color: var(--text-2);
  font-size: var(--text-sm);
  font-weight: 560;
}

.web-login-lang:hover {
  background: var(--hover);
  color: var(--text);
}

.web-login-card {
  width: min(100%, 328px);
  margin: auto;
  display: flex;
  flex-direction: column;
  gap: var(--space-5);
}

.web-login-head {
  display: flex;
  flex-direction: column;
  align-items: center;
  text-align: center;
  gap: var(--space-3);
}

.web-login-titles {
  display: flex;
  flex-direction: column;
  gap: 4px;
}

.web-login-titles h1 {
  margin: 0;
  font-size: var(--text-2xl);
  font-weight: 700;
  letter-spacing: -0.025em;
  line-height: var(--leading-tight);
  color: var(--text);
}

.web-login-subtitle {
  margin: 0;
  font-size: var(--text-md);
  color: var(--text-3);
}

.web-login-server {
  text-align: center;
  font-size: var(--text-sm);
  color: var(--text-3);
}

.web-login-server summary {
  width: fit-content;
  margin: 0 auto;
  padding: 12px;
  cursor: pointer;
}

.web-login-server summary:hover {
  color: var(--text);
}

.web-login-info {
  display: flex;
  flex-wrap: wrap;
  justify-content: center;
  gap: 4px 12px;
}

.web-login-badge {
  font-size: var(--text-xs);
  overflow-wrap: anywhere;
  font-family: var(--mono);
  color: var(--text-3);
}

.web-login-form {
  display: flex;
  flex-direction: column;
  gap: var(--space-4);
}

.web-login-field {
  display: flex;
  flex-direction: column;
  gap: 7px;
}

.web-login-label {
  font-size: var(--text-sm);
  font-weight: 560;
  color: var(--text-2);
}

.web-login-input-wrap {
  display: flex;
  align-items: center;
  gap: 8px;
  height: 44px;
  padding-inline-start: 12px;
  border-radius: var(--radius-control);
  background: var(--surface);
  border: 1px solid var(--border-input);
  transition: border-color var(--dur-fast) var(--ease), box-shadow var(--dur-fast) var(--ease);
}

.web-login-input-wrap:focus-within {
  border-color: var(--accent);
  box-shadow: 0 0 0 3px var(--accent-ring);
}

.web-login-input-wrap.invalid {
  border-color: var(--poor);
}

.web-login-input-wrap input {
  flex: 1 1 auto;
  min-width: 0;
  height: 100%;
  border: 0;
  background: transparent;
  color: var(--text);
  font-size: max(16px, var(--text-base));
  outline: none;
}

.web-login-eye {
  display: grid;
  place-items: center;
  width: var(--touch-min);
  height: 100%;
  border: 0;
  border-radius: var(--radius-sm);
  background: transparent;
  color: var(--text-3);
  cursor: pointer;
  transition: background var(--dur-fast) var(--ease), color var(--dur-fast) var(--ease);
}

.web-login-eye:hover:not(:disabled) {
  background: var(--hover);
  color: var(--text);
}

.web-login-error {
  display: flex;
  align-items: flex-start;
  gap: 8px;
  overflow-wrap: anywhere;
  color: var(--poor-ink);
  font-size: var(--text-sm);
  line-height: var(--leading-normal);
}

.web-login-error :deep(.icon) {
  margin-top: 1px;
}

.web-login-submit {
  width: 100%;
  height: 44px;
  justify-content: center;
  font-size: var(--text-base);
  font-weight: 600;
  border-radius: var(--radius-control);
}

@media (max-height: 480px) {
  .web-login-shell {
    padding-block: calc(var(--safe-top) + 16px) calc(var(--safe-bottom) + 12px);
  }
  .web-login-card {
    gap: var(--space-3);
  }
  .web-login-head {
    flex-direction: row;
    justify-content: center;
    text-align: left;
  }
  .web-login-form {
    gap: var(--space-3);
  }
}

@media (max-height: 480px) and (max-width: 540px) {
  .web-login-shell {
    padding-top: calc(var(--safe-top) + 52px);
  }
}
</style>
