<script setup lang="ts">
import LargeTitleHeader from '../components/LargeTitleHeader.vue'
import { tr } from '../lib/i18n'
import ToolsView from './ToolsView.vue'

/** Desktop page for the tools phones open from Settings → 诊断工具. */
defineProps<{ compact?: boolean }>()
</script>

<template>
  <div class="page diagnostics">
    <LargeTitleHeader :title="tr('诊断')" />
    <ToolsView />
  </div>
</template>
