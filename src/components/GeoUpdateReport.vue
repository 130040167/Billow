<script setup lang="ts">
import { tr } from '../lib/i18n'

defineProps<{
  prefix: 'geo' | 'geo-modal'
  report: string
  activationFailed: boolean
  retrySource: string
  disabled: boolean
}>()

defineEmits<{ edit: []; retry: [jsdelivrOnce: boolean] }>()
</script>

<template>
  <div
    class="geo-results small"
    role="status"
    :class="{ 'is-failed': retrySource || activationFailed }"
    :data-testid="`${prefix}-${retrySource ? 'error' : 'report'}`"
  >
    <strong>{{ report }}</strong>
    <p v-if="activationFailed">{{ tr('文件已下载，同步或重载失败。请重新连接。') }}</p>
    <template v-if="retrySource">
      <p>{{ tr('按当前设置重试') }} · {{ retrySource }}</p>
      <div class="geo-alert-actions">
        <button type="button" class="btn ghost sm" :data-testid="`${prefix}-edit`" @click="$emit('edit')">{{ tr('编辑地址') }}</button>
        <button type="button" class="btn ghost sm" :disabled="disabled" :data-testid="`${prefix}-switch-jsdelivr`" @click="$emit('retry', true)">{{ tr('仅本次用 jsDelivr 重试') }}</button>
        <button type="button" class="btn primary sm" :disabled="disabled" :data-testid="`${prefix}-retry`" @click="$emit('retry', false)">{{ tr('重试失败项') }}</button>
      </div>
    </template>
  </div>
</template>
