import { computed, inject, onBeforeUnmount, provide, ref, shallowRef, type InjectionKey, type Ref, type ShallowRef } from 'vue'

/**
 * 配置 and 规则 have one `PageHeader` for all their tabs. The open tab hands its search field to
 * it and teleports its buttons there with `TabActions`.
 */
export interface TabSearch {
  query: Ref<string>
  placeholder: () => string
  label?: () => string
  testId?: string
  /** Matches while something is filtered, e.g. "3 / 12". */
  count?: () => string | undefined
  /** Nothing to search yet. */
  hidden?: () => boolean
}

interface TabHeader {
  search: ShallowRef<TabSearch | null>
  actions: Ref<HTMLElement | null>
}

const TAB_HEADER: InjectionKey<TabHeader> = Symbol('tab-header')

/**
 * Call in the page; spread `searchProps` on the header and put `actions` on an element in its
 * actions slot. `own` is the search of a tab the page renders itself.
 */
export function provideTabHeader(own: () => TabSearch | null = () => null) {
  const search = shallowRef<TabSearch | null>(null)
  const actions = ref<HTMLElement | null>(null)
  provide(TAB_HEADER, { search, actions })
  const shown = computed(() => {
    const current = search.value ?? own()
    return current && !current.hidden?.() ? current : null
  })
  return {
    actions,
    /** Props and listener for `PageHeader`. */
    searchProps: computed(() => ({
      search: shown.value?.query.value,
      searchPlaceholder: shown.value?.placeholder(),
      searchLabel: shown.value?.label?.(),
      searchTestId: shown.value?.testId,
      searchCount: shown.value?.count?.(),
      'onUpdate:search': (value: string) => {
        if (shown.value) shown.value.query.value = value
      },
    })),
  }
}

/** False outside such a page, e.g. in a dialog, which then shows a field of its own. */
export function useTabSearch(tab: TabSearch): boolean {
  const header = inject(TAB_HEADER, null)
  if (!header) return false
  header.search.value = tab
  onBeforeUnmount(() => {
    // The next tab may have registered already.
    if (header.search.value === tab) header.search.value = null
  })
  return true
}

export function useTabActionsHost(): Ref<HTMLElement | null> {
  return inject(TAB_HEADER, null)?.actions ?? ref(null)
}
