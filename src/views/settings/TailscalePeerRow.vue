<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import Icon from '../../components/Icon.vue'
import { tr } from '../../lib/i18n'
import { useStore } from '../../lib/store'
import { cleanDnsName, tailscalePathLabel } from '../../lib/tailscaleStage'
import type { TailscalePeerStatus } from '../../lib/types'

const props = defineProps<{
  peer: TailscalePeerStatus
  query: string
  routes: readonly string[]
  routingEnabled: boolean
  editable: boolean
  busy: boolean
  changingExit: boolean
  pingBusy: boolean
  pinging: boolean
}>()

const emit = defineEmits<{
  ping: []
  toggleExit: []
  toggleRoute: [route: string]
}>()

const store = useStore()
const dnsName = computed(() => cleanDnsName(props.peer.dns_name))
const moreAddresses = computed(() => props.peer.ips.slice(1))
const expandable = computed(() => Boolean(dnsName.value || moreAddresses.value.length || props.peer.advertised_routes.length))
const expanded = ref(false)

// Reveal the address or route that matched, even when it is not the first IP.
watch(() => props.query, (query) => {
  const needle = query.trim().toLowerCase()
  const alreadyVisible = [props.peer.name, props.peer.ips[0]].some((part) => part?.toLowerCase().includes(needle))
  expanded.value = Boolean(needle) && !alreadyVisible
    && [dnsName.value, ...moreAddresses.value, ...props.peer.advertised_routes]
      .some((part) => part.toLowerCase().includes(needle))
}, { immediate: true })
</script>

<template>
  <div
    class="srow tail-peer-row"
    :class="{ offline: !peer.online }"
    :data-peer="peer.name"
    data-testid="tailscale-peer-row"
  >
    <component
      :is="expandable ? 'button' : 'div'"
      :type="expandable ? 'button' : undefined"
      class="tail-peer-head"
      :aria-expanded="expandable ? expanded : undefined"
      @click="expandable && (expanded = !expanded)"
    >
      <span class="tail-peer-name">{{ peer.name }}</span>
      <slot name="path">
        <span class="small muted" data-testid="tailscale-peer-path">
          {{ peer.online ? tailscalePathLabel(peer.path) : tr('离线') }}
        </span>
        <span v-if="peer.online && peer.rtt_ms != null" class="muted small mono">{{ peer.rtt_ms }} ms</span>
      </slot>
      <span v-if="peer.is_active_exit" class="tail-pill tone-good">{{ tr('当前出口') }}</span>
      <span v-else-if="peer.is_exit_node && !editable" class="tail-pill">{{ tr('可用出口') }}</span>
      <Icon v-if="expandable" :name="expanded ? 'chevron-down' : 'chevron-right'" :size="13" />
    </component>

    <button
      v-if="peer.ips[0]"
      type="button"
      class="tail-address mono"
      :title="tr('复制 IP')"
      :aria-label="tr('复制 IP') + ' ' + peer.ips[0]"
      data-testid="tailscale-copy-ip"
      @click="store.copyText(peer.ips[0], tr('已复制设备 IP'))"
    >
      <span>{{ peer.ips[0] }}</span>
      <Icon name="copy" :size="11" />
    </button>
    <div class="tail-peer-actions">
      <button
        type="button"
        class="btn ghost sm"
        :disabled="pingBusy"
        :aria-label="tr('测通') + ' ' + peer.name"
        :data-peer-ping="peer.name"
        data-testid="tailscale-ping-peer"
        @click="emit('ping')"
      >
        <span v-if="pinging" class="spinner xs" aria-hidden="true" />
        <span>{{ tr('测通') }}</span>
      </button>
      <button
        v-if="peer.is_exit_node && editable"
        type="button"
        class="btn sm"
        :class="peer.is_active_exit ? 'ghost' : 'tonal'"
        :disabled="changingExit || busy"
        :aria-label="(peer.is_active_exit ? tr('取消出口') : tr('设为出口')) + ' ' + peer.name"
        :aria-pressed="peer.is_active_exit"
        :data-peer-exit="peer.name"
        data-testid="tailscale-set-exit"
        @click="emit('toggleExit')"
      >
        {{ peer.is_active_exit ? tr('取消出口') : tr('设为出口') }}
      </button>
    </div>
    <slot />
    <div v-if="expanded && expandable" class="tail-chips tail-peer-addresses">
      <button
        v-for="ip in moreAddresses"
        :key="ip"
        type="button"
        class="tail-address mono"
        :title="tr('复制 IP')"
        :aria-label="tr('复制 IP') + ' ' + ip"
        data-testid="tailscale-copy-ip"
        @click="store.copyText(ip, tr('已复制设备 IP'))"
      >
        <span>{{ ip }}</span>
        <Icon name="copy" :size="11" />
      </button>
      <button
        v-if="dnsName"
        type="button"
        class="tail-address mono"
        :title="tr('复制 MagicDNS 域名')"
        :aria-label="tr('复制 MagicDNS 域名') + ' ' + dnsName"
        data-testid="tailscale-copy-dns"
        @click="store.copyText(dnsName, tr('已复制 MagicDNS 域名'))"
      >
        <span>{{ dnsName }}</span>
        <Icon name="copy" :size="11" />
      </button>
      <button
        v-for="cidr in peer.advertised_routes"
        :key="cidr"
        type="button"
        class="tail-subnet-chip mono"
        :class="{ active: routingEnabled && routes.includes(cidr) }"
        :aria-pressed="routingEnabled && routes.includes(cidr)"
        :disabled="busy || !routingEnabled"
        :title="routingEnabled ? tr('点击切换是否加入托管分流') : tr('开启托管分流后可一键勾选')"
        @click="emit('toggleRoute', cidr)"
      >
        <Icon :name="routingEnabled && routes.includes(cidr) ? 'check' : 'route'" :size="13" />
        <span>{{ cidr }}</span>
      </button>
    </div>
  </div>
</template>
