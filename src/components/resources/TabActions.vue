<script setup lang="ts">
import { useTabActionsHost } from './tabHeader'

/** Buttons of the open tab, shown in the page header (in the back bar on phones). */
defineProps<{ /** Keep them where they are, e.g. in an empty page. */ inline?: boolean }>()
const host = useTabActionsHost()
</script>

<template>
  <Teleport :to="host ?? 'body'" :disabled="inline || !host"><slot /></Teleport>
</template>
