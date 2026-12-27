<script setup lang="ts">
import { inject, nextTick, onBeforeUnmount, onMounted, ref, watch, type Ref } from 'vue'
import { tr } from '../../lib/i18n'
import Modal from '../Modal.vue'
import Icon from '../Icon.vue'

/**
 * The one place multi-field and list settings are edited: changes stay in the
 * dialog until 保存, closing with unsaved edits asks before discarding, and
 * Ctrl/⌘+S saves from any field.
 */
const props = withDefaults(
  defineProps<{
    title: string
    subtitle?: string
    open?: boolean
    dirty?: boolean
    saving?: boolean
    wide?: boolean
    saveLabel?: string
    saveTestid?: string
    cancelTestid?: string
  }>(),
  { open: true },
)
const emit = defineEmits<{ save: []; close: [] }>()

const discardOpen = ref(false)
const content = ref<HTMLElement | null>(null)
const pageError = inject<Ref<string | null> | null>('settingsSaveError', null)
const saveError = ref<string | null>(null)
let submitted = false

// The page alert sits behind the sheet. Keep a failed save next to the draft.
if (pageError) {
  watch(pageError, (message) => {
    if (!message || !submitted || !props.open) return
    saveError.value = message
    pageError.value = null
    submitted = false
    void nextTick(() => content.value?.querySelector('.editor-save-error')?.scrollIntoView({ block: 'nearest' }))
  }, { flush: 'sync' })
}

watch(
  () => props.open,
  (open) => {
    if (!open) discardOpen.value = false
    submitted = false
    saveError.value = null
  },
)

function beforeClose(): boolean {
  if (props.saving) return false
  if (!props.dirty) return true
  discardOpen.value = true
  return false
}

function requestClose() {
  if (beforeClose()) emit('close')
}

function keepEditing() {
  discardOpen.value = false
}

async function discardChanges() {
  discardOpen.value = false
  await nextTick()
  emit('close')
}

async function submit() {
  if (props.saving) return
  submitted = true
  saveError.value = null
  emit('save')
  await nextTick()
  if (!props.open) return
  const field = content.value?.querySelector<HTMLElement>('[aria-invalid="true"]')
  const error = content.value?.querySelector<HTMLElement>('.field-error[role="alert"]')
  if (field || error) submitted = false
  field?.focus({ preventScroll: true })
  error?.scrollIntoView({ block: 'nearest' })
}

function onKeydown(event: KeyboardEvent) {
  if (!props.open || discardOpen.value) return
  if ((event.ctrlKey || event.metaKey) && !event.altKey && event.key.toLowerCase() === 's') {
    event.preventDefault()
    event.stopPropagation()
    void submit()
  }
}
// The dialog is the top layer while open, so the shortcut works wherever focus is
// (fields, footer buttons or nothing focused at all).
onMounted(() => document.addEventListener('keydown', onKeydown, true))
onBeforeUnmount(() => document.removeEventListener('keydown', onKeydown, true))
</script>

<template>
  <Modal
    :open="open"
    :title="title"
    :subtitle="subtitle"
    :wide="wide"
    :before-close="beforeClose"
    @close="emit('close')"
  >
    <div ref="content" class="editor-dialog">
      <slot />
      <p v-if="saveError" class="field-error small editor-save-error" role="alert" data-testid="editor-save-error">
        <Icon name="alert" :size="14" /><span>{{ saveError }}</span>
      </p>
    </div>
    <template #footer>
      <div v-if="$slots['footer-start']" class="editor-dialog-start">
        <slot name="footer-start" />
      </div>
      <button type="button" class="btn ghost" :disabled="saving" :data-testid="cancelTestid ?? 'editor-cancel'" @click="requestClose">
        {{ tr('取消') }}
      </button>
      <button
        type="button"
        class="btn primary"
        :disabled="saving"
        :aria-busy="saving || undefined"
        :data-testid="saveTestid"
        @click="submit"
      >
        <span v-if="saving" class="spinner xs" aria-hidden="true" />
        {{ saveLabel ?? tr('保存') }}
      </button>
    </template>
  </Modal>

  <Modal :open="discardOpen" :title="tr('放弃未保存的修改？')" @close="keepEditing">
    <p class="small">{{ tr('关闭后，当前对「{0}」的修改不会保存。', { 0: title }) }}</p>
    <template #footer>
      <button type="button" class="btn ghost" data-testid="keep-editing" @click="keepEditing">{{ tr('继续编辑') }}</button>
      <button type="button" class="btn danger" data-testid="discard-edits" @click="discardChanges">{{ tr('放弃修改') }}</button>
    </template>
  </Modal>
</template>
