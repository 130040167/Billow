<script setup lang="ts">
import { tr } from '../../lib/i18n'
import Modal from '../Modal.vue'

/** The one question asked before unsaved work is dropped; see `useUnsavedGuard`. */
withDefaults(
  defineProps<{
    open: boolean
    message: string
    title?: string
    discardLabel?: string
    keepTestId?: string
    discardTestId?: string
  }>(),
  { keepTestId: 'keep-editing' },
)
const emit = defineEmits<{ keep: []; discard: [] }>()
</script>

<template>
  <Modal :open="open" :title="title ?? tr('放弃未保存的修改？')" @close="emit('keep')">
    <p>{{ message }}</p>
    <template #footer>
      <button type="button" class="btn ghost" :data-testid="keepTestId" @click="emit('keep')">{{ tr('继续编辑') }}</button>
      <button type="button" class="btn danger" :data-testid="discardTestId" @click="emit('discard')">{{ discardLabel ?? tr('放弃修改') }}</button>
    </template>
  </Modal>
</template>
