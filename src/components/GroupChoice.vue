<script setup lang="ts">
import { computed } from 'vue'
import { tr } from '../lib/i18n'
import { choiceDetail, choiceTitle, type GroupChoice } from '../lib/ui/groupChoice'
import { splitNodeName } from '../lib/ui/nodeName'
import type { NodeGroup } from '../lib/types'
import NodeNameParts from './NodeNameParts.vue'

/**
 * What a proxy group uses, at the end of its row: the entry picked in it and, only when the
 * server does not answer, 超时. Styles are in components.css, shared by Home and the proxies page.
 */
const props = defineProps<{ group: NodeGroup; choice: GroupChoice; compact?: boolean }>()

/** On a phone the source tag in front, such as 【LOCAL】, would leave no room for the name itself. */
const tag = computed(() => (props.compact ? /^【[^】]*】\s*(?=\S)/.exec(props.choice.name)?.[0] ?? '' : ''))
const shown = computed(() => props.choice.name.slice(tag.value.length))
/** A long name gives way in the middle, so the number that tells alike lines apart stays. */
const parts = computed(() => splitNodeName(shown.value, / *\d{1,4}$/.exec(shown.value)?.index || shown.value.length))
/** Up to five Chinese characters or ten Latin ones are never cut. */
const short = computed(() => [...shown.value].reduce((units, char) => units + (char > '\u02ff' ? 2 : 1), 0) <= 10)
const detail = computed(() => choiceDetail(props.group, props.choice))
</script>

<template>
  <span class="group-choice" :class="{ short, failed: choice.failed }" :title="choiceTitle(group, choice)">
    <span v-if="tag" class="sr-only">{{ tag }}</span>
    <span class="group-choice-name"><NodeNameParts :parts="parts" /></span>
    <span v-if="choice.failed" class="group-choice-failed" data-testid="group-choice-failed">{{ tr('超时') }}</span>
    <span v-if="detail" class="sr-only">, {{ detail }}</span>
  </span>
</template>
