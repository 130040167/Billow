<script setup lang="ts">
import Icon from '../../components/Icon.vue'
import { tailscalePathLabel } from '../../lib/tailscaleStage'
import type { TailscalePingResult } from '../../lib/types'

defineProps<{ result: TailscalePingResult | null; error: string; address?: string }>()
</script>

<template>
  <span v-if="result?.ok" class="tail-ping-result" role="status" data-testid="tailscale-ping-result">
    <Icon name="check" :size="14" />
    <span v-if="(result.resolved_ip || result.target) !== address" class="mono">{{ result.resolved_ip || result.target }}</span>
    <span>{{ tailscalePathLabel(result.path) }}</span>
    <span v-if="result.latency_ms != null" class="mono">{{ result.latency_ms }} ms</span>
  </span>
  <p v-else-if="error" class="field-error small tail-mt-6" role="alert" data-testid="tailscale-ping-error">
    <Icon name="alert" :size="13" /><span>{{ error }}</span>
  </p>
</template>
